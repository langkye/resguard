//! Windows 服务化（规格 §5）：install | uninstall | start | stop | run。
//! 对齐 packaging/resguard.service 的语义：Restart=always（failure actions，延迟 2 秒）、
//! 停止上限 10 秒（TimeoutStopSec=10）。以 LocalSystem 运行 = 系统实例。

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

// `ServiceAction` 在本文件有两个来源：windows-service 的故障恢复动作（下面叫 `FailureAction`）
// 与 CLI 的子命令动作（`crate::cli::ServiceAction`）。
use windows_service::service::{
    ServiceAccess, ServiceAction as FailureAction, ServiceActionType, ServiceControl,
    ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceFailureActions,
    ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState, ServiceStatus,
    ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{service_dispatcher, Error};

use crate::cli::ServiceAction;
use crate::daemon::{config_file, event_source, launch, log};

/// SCM 里的服务名。
pub const SERVICE_NAME: &str = "resguard";
/// failure actions 的重启延迟（对齐 systemd RestartSec=2，规格 D10）。
const RESTART_DELAY: Duration = Duration::from_secs(2);
/// 失败计数多久清零。
const FAILURE_RESET_PERIOD: Duration = Duration::from_secs(24 * 3600);
/// 停止等上限（对齐 TimeoutStopSec=10）。
const STOP_WAIT: Duration = Duration::from_secs(10);
/// `service run` 经 SCM 调起时用的配置（install 时就定死在 binPath 里）。
static SERVICE_CONFIG: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// `resguard service <action>` 的处理入口（main.rs 分派）。
pub fn handle(action: ServiceAction) -> ExitCode {
    let result = match action {
        ServiceAction::Install { config } => install(config),
        ServiceAction::Uninstall => uninstall(),
        ServiceAction::Start => start(),
        ServiceAction::Stop => stop(),
        ServiceAction::Run { config } => return run(config),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("resguard: {message}");
            ExitCode::from(launch::EXIT_FAILURE)
        }
    }
}

/// 服务操作报错必须可诊断：windows-service 的 Display 只有一句
/// 「IO error in winapi call」，OS 层原因挂在 `source()` 链上——不拼出来，
/// CI 与真机都只能瞎猜是哪一步、什么权限问题。step 标明是哪一步 SCM 调用。
fn service_error(step: &str, error: Error) -> String {
    let mut message = format!("服务操作失败（{step}）：{error}");
    let mut cause = std::error::Error::source(&error);
    while let Some(error) = cause {
        message.push_str(&format!("：{error}"));
        cause = error.source();
    }
    message
}

/// 预检配置（规格 D12）：默认 `%ProgramData%\resguard\config.toml`；读文件 → 解析
/// （`config::parse` 内含 validate，Windows 的维持拒启规则一并生效）——失败拒绝安装并给出原因。
fn check_config(config: Option<&PathBuf>) -> Result<PathBuf, String> {
    let path = match config {
        Some(path) => path.clone(),
        None => config_file::Env::from_env().system_config,
    };
    if !path.is_absolute() {
        // %ProgramData% 没设时 Env 给出空相对路径：没有可检查的文件，如实报，不猜
        return Err(
            "没有可用的系统级配置路径（%ProgramData% 未设置），请用 --config 指一份配置文件".into(),
        );
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("读不了配置文件 {}：{error}", path.display()))?;
    if let Err(error) = resguard_core::config::parse(&text) {
        return Err(format!("配置文件 {} 不可用：{error}", path.display()));
    }
    Ok(path)
}

fn install(config: Option<PathBuf>) -> Result<(), String> {
    // 1. 预检配置（规格 D12）：不带病上岗
    let path = check_config(config.as_ref())?;
    // 2. 建服务（LocalSystem 即系统实例，规格 §5）。binPath 由 windows-service 组装并转义
    let executable =
        std::env::current_exe().map_err(|error| format!("找不到自己的可执行文件路径：{error}"))?;
    // 3. 注册经典事件源（Application 日志，EventMessageFile 指向本可执行文件）：
    //    ReportEventW 写的事件要渲染得出来，源先得在注册表里。放在建服务之前——
    //    注册失败就什么都不装；注册是无副作用的单键写入，建服务失败留下的空键无害，
    //    uninstall 重跑会一并清掉
    event_source::register(&executable)?;
    let info = ServiceInfo {
        name: SERVICE_NAME.into(),
        display_name: "ResGuard".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: executable.clone(),
        launch_arguments: vec![
            OsString::from("service"),
            OsString::from("run"),
            OsString::from("--config"),
            path.as_os_str().to_os_string(),
        ],
        dependencies: Vec::new(),
        account_name: None,
        account_password: None,
    };
    let manager = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )
    .map_err(|error| service_error("打开服务控制管理器", error))?;
    let created = manager
        .create_service(
            &info,
            // failure actions 用 SC_ACTION_RESTART 时句柄必须带 SERVICE_START
            // （ChangeServiceConfig2 文档明文要求；缺了就是 os error 5）
            ServiceAccess::QUERY_STATUS | ServiceAccess::CHANGE_CONFIG | ServiceAccess::START,
        )
        .map_err(|error| service_error("创建服务", error))?;
    // 3. failure actions（对齐 systemd Restart=always/RestartSec=2，规格 D10）
    created
        .update_failure_actions(ServiceFailureActions {
            reset_period: ServiceFailureResetPeriod::After(FAILURE_RESET_PERIOD),
            reboot_msg: None,
            command: None,
            actions: Some(vec![FailureAction {
                action_type: ServiceActionType::Restart,
                delay: RESTART_DELAY,
            }]),
        })
        .map_err(|error| service_error("更新故障恢复动作", error))?;
    eprintln!(
        "resguard: 服务已安装（{SERVICE_NAME}，启动类型：自动，可执行文件 {}，配置 {}，事件源 ResGuard 已注册）",
        executable.display(),
        path.display()
    );
    Ok(())
}

fn uninstall() -> Result<(), String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| service_error("打开服务控制管理器", error))?;
    let service = manager
        .open_service(SERVICE_NAME, ServiceAccess::DELETE)
        .map_err(|error| service_error("打开服务", error))?;
    service
        .delete()
        .map_err(|error| service_error("标记删除", error))?;
    // 事件源注册一并清掉（install 时注册的）；键本就不在不算错
    event_source::unregister()?;
    // SCM 的删除是标记删除：正在运行的实例停止后才真正消失
    eprintln!(
        "resguard: 服务已卸载（标记删除；正在运行的实例停止后真正消失；事件源 ResGuard 已注销）"
    );
    Ok(())
}

fn start() -> Result<(), String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| service_error("打开服务控制管理器", error))?;
    let service = manager
        .open_service(SERVICE_NAME, ServiceAccess::START)
        .map_err(|error| service_error("打开服务", error))?;
    let arguments: [&str; 0] = [];
    service
        .start(&arguments)
        .map_err(|error| service_error("启动服务", error))?;
    eprintln!("resguard: 服务已启动（{SERVICE_NAME}）");
    Ok(())
}

fn stop() -> Result<(), String> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .map_err(|error| service_error("打开服务控制管理器", error))?;
    let service = manager
        .open_service(
            SERVICE_NAME,
            ServiceAccess::STOP | ServiceAccess::QUERY_STATUS,
        )
        .map_err(|error| service_error("打开服务", error))?;
    service
        .stop()
        .map_err(|error| service_error("请求停止", error))?;
    // 等它真的停下来（对齐 TimeoutStopSec=10）
    let deadline = std::time::Instant::now() + STOP_WAIT;
    loop {
        let status = service
            .query_status()
            .map_err(|error| service_error("查询状态", error))?;
        if status.current_state == ServiceState::Stopped {
            eprintln!("resguard: 服务已停止（{SERVICE_NAME}）");
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!(
                "停止请求已发出，但 {} 秒内没有停下来（当前状态 {:?}）",
                STOP_WAIT.as_secs(),
                status.current_state
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// 服务进程入口（SCM 经 binPath 调起）：先置服务模式日志，再进 SCM 分发。
/// dispatch 会阻塞本线程直到服务停止；返回值只在「不是以服务方式启动」时才用得上。
fn run(config: Option<PathBuf>) -> ExitCode {
    let _ = SERVICE_CONFIG.set(config);
    log::enable_service_mode();
    match service_dispatcher::start(SERVICE_NAME, ffi_service_main) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!(
                "resguard: 不是以服务方式启动的（{error}）；这个入口由服务控制管理器调起，\
                 前台运行请用 `resguard daemon`"
            );
            ExitCode::from(launch::EXIT_FAILURE)
        }
    }
}

// SCM 的入口桩：把 service_main 桥接进 SCM 的调用约定
windows_service::define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    // 停止请求经这里发给守护进程主循环（launch::next_signal 消费）
    let stop_sender = launch::service_stop_sender();
    let status_handle =
        match service_control_handler::register(SERVICE_NAME, move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                let _ = stop_sender.send(());
                ServiceControlHandlerResult::NoError
            }
            // SCM 会轮询 Interrogate：必须接受并回报当前状态
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }) {
            Ok(handle) => handle,
            Err(error) => {
                eprintln!("resguard: 注册不了服务控制处理器：{error}");
                return;
            }
        };
    // 报 Running 后走前台主路径（launch::daemon 原样复用）：读配置、拿锁、每秒一拍，
    // 直到退出触发（服务停止/Ctrl+C）——热重载只靠文件监听（Windows 没有 SIGHUP，规格 D8）
    report(
        &status_handle,
        ServiceState::Running,
        ServiceControlAccept::empty(),
    );
    report(
        &status_handle,
        ServiceState::Running,
        ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
    );
    let config = SERVICE_CONFIG.get().cloned().flatten();
    let exit = launch::daemon_code(config);
    // daemon 返回 → 报 Stopped；失败的退出码带进 ServiceExitCode，SCM 看得见。
    // `process_id` 只在查询时有意义，回报时给 None。
    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: if exit == 0 {
            ServiceExitCode::NO_ERROR
        } else {
            ServiceExitCode::ServiceSpecific(u32::from(exit))
        },
        checkpoint: 0,
        wait_hint: STOP_WAIT,
        process_id: None,
    });
}

/// 向 SCM 回报一次状态；报不出去只影响 SCM 的观感，不拦主流程。
fn report(status_handle: &ServiceStatusHandle, state: ServiceState, accept: ServiceControlAccept) {
    let _ = status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accept,
        exit_code: ServiceExitCode::NO_ERROR,
        checkpoint: 0,
        wait_hint: STOP_WAIT,
        process_id: None,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_refuses_a_maintenance_enabled_config() {
        // 预检不真装服务：坏配置直接拒（Windows 的维持拒启规则经 config::parse 生效）
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[control]\nenabled = true\n").unwrap();
        let error = check_config(Some(&path)).unwrap_err();
        assert!(error.contains("control.enabled"), "{error}");
    }

    #[test]
    fn install_refuses_a_malformed_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[control]\ntarget_cpu = 999\n").unwrap();
        let error = check_config(Some(&path)).unwrap_err();
        assert!(error.contains("不可用"), "{error}");
    }

    #[test]
    fn a_missing_config_file_is_refused_instead_of_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nope.toml");
        let error = check_config(Some(&path)).unwrap_err();
        assert!(error.contains("读不了配置文件"), "{error}");
    }

    #[test]
    fn service_error_surfaces_the_step_and_the_os_cause() {
        // windows-service 的 Display 只有一句「IO error in winapi call」；报错必须
        // 带上步骤名和 source 链里的 OS 层原因，否则 CI/真机都没法定位
        let error = Error::Winapi(std::io::Error::from_raw_os_error(5));
        let message = service_error("创建服务", error);
        assert!(message.contains("服务操作失败（创建服务）"), "{message}");
        assert!(message.contains("IO error in winapi call"), "{message}");
        assert!(message.contains("os error 5"), "{message}");
    }
}
