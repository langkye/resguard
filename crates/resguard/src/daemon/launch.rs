//! `resguard daemon` 的装配（架构说明 §5）：读配置 → 拿单实例锁 → 每秒一拍，直到 SIGTERM / SIGINT。
//!
//! 这里只做接线。规则都在各自的模块里：控制与存储在 `DaemonCore`，监听在 `serve`，单实例在 `lock`，配置文件在 `config_file`。

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::signal::unix::{Signal, SignalKind, signal};

use resguard_api::{proto::Backend, router::api_router};
use resguard_core::{collector, config, time::now_ms};

use super::{
    config_file::{self, Source, Unusable},
    core::{DaemonCore, Event, Parts},
    lock::{self, InstanceLock, LockError},
    paths,
    serve,
    shared::DaemonShared,
};

/// 启动失败、或服务意外中断时的退出码。systemd 看到非零退出码就按 `Restart=` 重启。
pub const EXIT_FAILURE: u8 = 1;
/// 一拍多久（架构说明 §5：每秒一拍）。
const TICK: Duration = Duration::from_secs(1);
/// HTTP 起不来时多久试一次。
const HTTP_RETRY: Duration = Duration::from_secs(10);

/// `resguard daemon [--config PATH]`。
pub fn daemon(config_path: Option<PathBuf>) -> ExitCode {
    let started = match start(config_path.as_deref(), &config_file::Env::from_env()) {
        Ok(ready) => ready,
        Err(error) => return failed(error),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => return failed(format!("建不了 tokio 运行时：{error}")),
    };
    runtime.block_on(serve_until_signal(started))
}

fn failed(error: impl fmt::Display) -> ExitCode {
    eprintln!("resguard: 无法启动：{error}");
    ExitCode::from(EXIT_FAILURE)
}

/// 服务开始之前准备好的一切。
struct Ready {
    shared: Arc<DaemonShared>,
    /// socket 路径。绑定放在 `serve_unix` 里：tokio 的监听器只能在运行时里建。
    socket: PathBuf,
    /// HTTP 的监听地址。配置重载不会改它（`api.http_listen` 要重启才生效）。
    listen: String,
    /// 启动时的事件，服务开始后第一个打到 stderr。
    events: Vec<Event>,
    /// 一直持有到进程结束：丢弃即放开单实例锁。
    _lock: InstanceLock,
}

/// 启动阶段的错误。都发生在服务开始之前：带着原因退出。
#[derive(Debug)]
enum StartError {
    /// 找到了配置文件，但它读不了或不合法。
    Config(Unusable),
    /// `store.path` 以 `~` 开头，但环境里没有 `HOME`。
    NoHome,
    Lock(LockError),
    Io(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::Config(unusable) => write!(f, "{unusable}"),
            StartError::NoHome => write!(f, "store.path 以 ~ 开头，但环境里没有 HOME"),
            StartError::Lock(error) => write!(f, "{error}"),
            StartError::Io(message) => write!(f, "{message}"),
        }
    }
}

fn start(config_path: Option<&Path>, env: &config_file::Env) -> Result<Ready, StartError> {
    let (config, write_to, initial) = match config_file::resolve(config_path, env).map_err(StartError::Config)? {
        // 写回的就是启动时读的这个文件：符号链接也算它（Task 24 写的时候跟到真正的文件）
        Source::File { path, bytes, config } => (config, Some(path), Some(bytes)),
        Source::Defaults => {
            eprintln!("resguard: 没有找到配置文件，全部使用默认值（文件放在哪里见 README「配置」一节）");
            (config::Config::default(), config_file::write_target(env, is_root()), None)
        }
    };
    // 先拿锁，再做别的（定案 M3）：同一目录已有实例时不留下任何痕迹
    let runtime_dir = paths::runtime_dir(std::env::var_os("XDG_RUNTIME_DIR").as_deref());
    let instance = lock::acquire(&runtime_dir).map_err(StartError::Lock)?;
    let store_path = config::expand_path(&config.store.path, env.home.as_deref()).ok_or(StartError::NoHome)?;
    let program = std::env::current_exe().map_err(|error| StartError::Io(format!("找不到自己的可执行文件路径：{error}")))?;
    let listen = config.api.http_listen.clone();
    let (mut core, events) = DaemonCore::new(Parts {
        collector: collector::platform(),
        program,
        config,
        config_path: write_to,
        store_path,
        now_ms: now_ms(),
    });
    if let Some(bytes) = &initial {
        core.prime_reload(bytes);
    }
    let socket = instance.socket_path().to_path_buf();
    let shared = DaemonShared::new(core).into_shared();
    warn_foreign_instances(&socket);
    Ok(Ready { shared, socket, listen, events, _lock: instance })
}

/// 以 root 运行的是系统实例（总览 D-19）：没有配置文件时，运行时修改写到系统级位置。
fn is_root() -> bool {
    // SAFETY: geteuid 只读进程自己的有效用户号，不碰内存，哪儿都能调。
    let euid = unsafe { libc::geteuid() };
    euid == 0
}

/// 别的运行时目录里还有实例在运行（定案 M3）：只告警，不拒绝启动。
/// 两个实例各按各的目标调同一台机器的 CPU，会互相拉扯。
fn warn_foreign_instances(own_socket: &Path) {
    let others = paths::foreign_instances(own_socket);
    if !others.is_empty() {
        let listed = others.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("、");
        eprintln!("resguard: 另外的运行时目录里还有 ResGuard 实例在运行（{listed}）。它们会各自调同一台机器的 CPU，建议只留一个。");
    }
}

/// 要处理的信号。`Signal` 的 `recv` 要 `&mut`，放进结构体免得在主循环里到处借用。
struct Signals {
    terminate: Signal,
    interrupt: Signal,
}

impl Signals {
    /// 只能在运行时里调用。
    fn install() -> io::Result<Self> {
        Ok(Self { terminate: signal(SignalKind::terminate())?, interrupt: signal(SignalKind::interrupt())? })
    }
}

/// 主循环：每秒一拍；HTTP 按应有状态启停；Unix socket 常驻。SIGTERM / SIGINT 到了就走退出流程。
async fn serve_until_signal(ready: Ready) -> ExitCode {
    // 只借不拆：`ready` 要整体活到函数结束，单实例锁才不会在服务中途被放开
    let Ready { shared, socket, listen, events, .. } = &ready;
    DaemonShared::print(events);
    let mut signals = match Signals::install() {
        Ok(signals) => signals,
        Err(error) => return failed(format!("注册不了信号处理：{error}")),
    };
    let backend: Arc<dyn Backend> = shared.clone();
    let router = api_router(backend);
    let unix = serve::serve_unix(socket, router.clone());
    tokio::pin!(unix);
    let http = serve::supervise_http(shared.http_wanted(), listen, router, Arc::clone(shared), HTTP_RETRY);
    tokio::pin!(http);
    let mut ticker = tokio::time::interval(TICK);
    // 一拍要是拖过了一秒，下一拍顺延，不追着补拍
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    let failure = loop {
        tokio::select! {
            _ = ticker.tick() => {
                let events = shared.tick(now_ms());
                DaemonShared::print(&events);
            }
            _ = signals.terminate.recv() => break None,
            _ = signals.interrupt.recv() => break None,
            // 两个服务自己返回都是意外的（一般的 accept 错误 axum 自己重试）。
            // 没有它们守护进程就失控了：退出，交给 systemd 重启
            served = &mut unix => break Some(format!("Unix socket 服务意外停止：{}", stopped(served))),
            _ = &mut http => break Some("HTTP 启停循环意外结束".to_owned()),
        }
    };

    // 退出流程（架构说明 §5）：结束全部子进程 → 落盘，目标 2 秒内。
    // 函数返回时两个服务的 Future 被丢弃，socket 文件随之删除；最后才放开单实例锁。
    let events = shared.shutdown(now_ms());
    DaemonShared::print(&events);
    match failure {
        None => ExitCode::SUCCESS,
        Some(reason) => {
            eprintln!("resguard: {reason}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn stopped(served: io::Result<()>) -> String {
    match served {
        Ok(()) => "监听器关闭".to_owned(),
        Err(error) => error.to_string(),
    }
}
