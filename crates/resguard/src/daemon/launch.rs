//! `resguard daemon` 的装配（架构说明 §5）：读配置 → 拿单实例锁 → 每秒一拍，直到退出触发
//! （unix：SIGTERM/SIGINT；Windows：Ctrl+C / Ctrl+Break / 服务停止请求，规格 §5）。
//!
//! 这里只做接线。规则都在各自的模块里：控制与存储在 `DaemonCore`，监听在 `serve`，单实例在 `lock`，配置文件在 `config_file`。

use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

#[cfg(unix)]
use tokio::signal::unix::{signal, Signal, SignalKind};
#[cfg(windows)]
use tokio::signal::windows::{ctrl_break, ctrl_c, CtrlBreak, CtrlC};
use tokio::sync::mpsc;

use resguard_api::{proto::Backend, router::api_router, web};
use resguard_core::{collector, config, time::now_ms};

use super::{
    config_file::{self, describe_source, is_root, Source, Unusable},
    core::{DaemonCore, Event, Parts},
    instance::InstanceMeta,
    lock::{self, InstanceLock, LockError},
    paths, serve,
    shared::DaemonShared,
};

/// 启动失败、或服务意外中断时的退出码。systemd 看到非零退出码就按 `Restart=` 重启。
pub const EXIT_FAILURE: u8 = 1;
/// 一拍多久（架构说明 §5：每秒一拍）。
const TICK: Duration = Duration::from_secs(1);
/// HTTP 起不来时多久试一次。
const HTTP_RETRY: Duration = Duration::from_secs(10);
/// 文件监听事件的去抖窗口（`config::reload::WATCH_DEBOUNCE_MS` 换成 `Duration`）。
const WATCH_QUIET: Duration = Duration::from_millis(config::reload::WATCH_DEBOUNCE_MS as u64);

/// `resguard daemon [--config PATH]`。
pub fn daemon(config_path: Option<PathBuf>) -> ExitCode {
    ExitCode::from(daemon_code(config_path))
}

/// 同上，但返回数值退出码（0 = 正常退出，`EXIT_FAILURE` = 启动失败或服务意外中断）。
/// Windows 服务入口用它把退出码带进 `ServiceExitCode`：SCM 据此区分正常停止与故障退出（规格 §5）。
pub fn daemon_code(config_path: Option<PathBuf>) -> u8 {
    let mut env = config_file::Env::from_env();
    if is_root() {
        // 系统实例（总览 D-19）不做项目级查找：root 的 cwd 可能落在任意目录，不加载来路不明的项目配置
        env.cwd = None;
    }
    let started = match start(config_path.as_deref(), &env) {
        Ok(ready) => ready,
        Err(error) => return failed(error),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return failed(format!("建不了 tokio 运行时：{error}")),
    };
    runtime.block_on(serve_until_signal(started))
}

fn failed(error: impl fmt::Display) -> u8 {
    eprintln!("resguard: 无法启动：{error}");
    EXIT_FAILURE
}

/// 服务开始之前准备好的一切。
struct Ready {
    shared: Arc<DaemonShared>,
    /// socket 路径。绑定放在 `serve_local` 里：tokio 的监听器只能在运行时里建。
    socket: PathBuf,
    /// HTTP 的监听地址。配置重载不会改它（`api.http_listen` 要重启才生效）。
    listen: String,
    /// 启动时的事件，服务开始后第一个打到 stderr。
    events: Vec<Event>,
    /// 启动时读的那个配置文件；用的是默认值时为 `None`（没有文件可监听，SIGHUP 也无从读起）。
    config_file: Option<PathBuf>,
    /// 一直持有到进程结束：丢弃即放开单实例锁。
    _lock: InstanceLock,
}

/// 启动阶段的错误。都发生在服务开始之前：带着原因退出。
#[derive(Debug)]
enum StartError {
    /// 找到了配置文件，但它读不了或不合法。
    Config(Unusable),
    /// `store.path` 以 `~` 开头，但环境里没有可展开它的目录。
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
    let (config, config_file, initial, write_to) =
        match config_file::resolve(config_path, env).map_err(StartError::Config)? {
            Source::File {
                path,
                bytes,
                config,
            } => {
                // 零配置直启时「到底用了哪份配置」要看启动信息才知道：明说
                eprintln!("resguard: 使用配置文件 {}", path.display());
                // 启动时读的这个文件：监听它所在的目录，运行时修改也写回它
                let write_to = Some(path.clone());
                (config, Some(path), Some(bytes), write_to)
            }
            Source::Defaults => {
                eprintln!(
                "resguard: 没有找到配置文件，全部使用默认值（文件放在哪里见 README「配置」一节）"
            );
                (
                    config::Config::default(),
                    None,
                    None,
                    config_file::write_target(env, is_root()),
                )
            }
        };
    // 先拿锁，再做别的（定案 M3）：同一实例已在运行时不留下任何痕迹
    // 运行时位置：unix 是运行时目录（socket 在里面）；Windows 是命名管道命名空间（规格 §5）
    #[cfg(unix)]
    let (runtime_dir, runtime_dir_is_fallback) = {
        let xdg_runtime_dir = std::env::var_os("XDG_RUNTIME_DIR");
        let is_fallback = xdg_runtime_dir
            .as_deref()
            .filter(|dir| !dir.is_empty())
            .is_none();
        (paths::runtime_dir(xdg_runtime_dir.as_deref()), is_fallback)
    };
    #[cfg(windows)]
    let (runtime_dir, runtime_dir_is_fallback) = (PathBuf::from(r"\\.\pipe\"), false);
    // 先拿锁，再做别的（定案 M3）：同一实例已在运行时不留下任何痕迹
    #[cfg(unix)]
    let instance = {
        // 已裁定：daemon 自动创建运行时目录的末级（0700）；$XDG_RUNTIME_DIR 没设（回退 /run）时不建——/run 由系统提供
        paths::ensure_runtime_dir(&runtime_dir, !runtime_dir_is_fallback)
            .map_err(StartError::Io)?;
        lock::acquire(&runtime_dir).map_err(StartError::Lock)?
    };
    // Windows 没有运行时目录：命名互斥量即运行时位置（规格 §5）
    #[cfg(windows)]
    let instance = lock::acquire_windows().map_err(StartError::Lock)?;
    let store_path = resolve_store_path(
        &config.store.path,
        config_file.as_deref(),
        env.home.as_deref(),
    )?;
    let program = std::env::current_exe()
        .map_err(|error| StartError::Io(format!("找不到自己的可执行文件路径：{error}")))?;
    let listen = config.api.http_listen.clone();
    let started_at = now_ms();
    let (mut core, events) = DaemonCore::new(Parts {
        collector: collector::platform(),
        program,
        config,
        config_path: write_to,
        store_path: store_path.clone(),
        now_ms: started_at,
    });
    if let Some(bytes) = &initial {
        core.prime_reload(bytes);
    }
    let socket = instance.socket_path().to_path_buf();
    // `GET /api/info` ③ 组的装配事实：这里全部知道，定格一份
    let meta = InstanceMeta {
        started_at_ms: started_at,
        cwd: std::env::current_dir().ok(),
        runtime_dir: runtime_dir.clone(),
        runtime_dir_is_fallback,
        socket: socket.clone(),
        config_path: config_file.clone(),
        config_source: describe_source(config_path.is_some(), config_file.as_deref(), env),
        data_dir: store_path.parent().unwrap_or(&store_path).to_path_buf(),
    };
    let shared = DaemonShared::new(core, meta).into_shared();
    warn_foreign_instances(&socket);
    Ok(Ready {
        shared,
        socket,
        listen,
        events,
        config_file,
        _lock: instance,
    })
}

/// `store.path` 的三种形态落成实际路径（规格 §5.1）：绝对原样；`~` 开头展开到 HOME；
/// 相对路径相对「提供这份配置的文件所在目录」——仓库自带的 conf/resguard.toml 写
/// `../var/data/history.db`，从任何 cwd 启动都落在仓库根的 var/data 下。
/// 相对形态 join 出的结果再做一次词汇归约：`conf/../var/data` 这类段不进实例信息，
/// 磁盘落点不变（两条字符串指向同一个文件）。
fn resolve_store_path(
    raw: &str,
    config_file: Option<&Path>,
    home: Option<&OsStr>,
) -> Result<PathBuf, StartError> {
    let expanded = config::expand_path(raw, home).ok_or(StartError::NoHome)?;
    if expanded.is_absolute() {
        return Ok(expanded);
    }
    let base = config_file.and_then(Path::parent).ok_or_else(|| {
        StartError::Io("store.path 是相对路径，但启动时没有配置文件可作基准".to_owned())
    })?;
    Ok(normalize_lexically(&base.join(expanded)))
}

/// 词汇上归约路径里的 `.` 与 `..` 段：`.` 略去，`..` 弹掉前一个普通名字段。只重排
/// 字符串，不碰文件系统（库文件可能尚不存在，也不解析符号链接）。相对路径开头
/// 无处可弹的 `..` 原样保留；绝对路径里根之上的 `..` 略去（`/..` 就是 `/`）。
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut reduced = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(reduced.components().next_back(), Some(Component::Normal(_))) {
                    reduced.pop();
                } else if !reduced.has_root() {
                    reduced.push("..");
                }
            }
            other => reduced.push(other.as_os_str()),
        }
    }
    reduced
}

/// 别的实例还在运行（定案 M3）：只告警，不拒绝启动。
/// 两个实例各按各的目标调同一台机器的 CPU，会互相拉扯。
fn warn_foreign_instances(own_socket: &Path) {
    let others = foreign_instances(own_socket);
    if !others.is_empty() {
        let listed = others
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join("、");
        eprintln!("resguard: 另外还有 ResGuard 实例在运行（{listed}）。它们会各自调同一台机器的 CPU，建议只留一个。");
    }
}

/// unix：扫别的运行时目录里的 socket 文件。
#[cfg(unix)]
fn foreign_instances(own_socket: &Path) -> Vec<PathBuf> {
    paths::foreign_instances(own_socket)
}

/// Windows：扫 `\\.\pipe\` 里同基名的其他管道，再用与客户端同一条路径试连——
/// 连不上的（实例已退出）不算在运行。
#[cfg(windows)]
fn foreign_instances(own_socket: &Path) -> Vec<PathBuf> {
    paths::windows_only::other_pipes(own_socket)
        .into_iter()
        .filter(|pipe| paths::windows_only::pipe_is_listening(pipe))
        .collect()
}

/// 平台提供的信号面（规格 §5「关停源由平台提供」）。各平台的流要 `&mut` 才能收，放进结构体。
struct Signals {
    #[cfg(unix)]
    hangup: Signal,
    #[cfg(unix)]
    terminate: Signal,
    #[cfg(unix)]
    interrupt: Signal,
    #[cfg(windows)]
    ctrl_c: CtrlC,
    #[cfg(windows)]
    ctrl_break: CtrlBreak,
    #[cfg(windows)]
    service_stop: mpsc::UnboundedReceiver<()>,
}

impl Signals {
    /// 只能在运行时里调用。
    fn install() -> io::Result<Self> {
        #[cfg(unix)]
        {
            Ok(Self {
                hangup: signal(SignalKind::hangup())?,
                terminate: signal(SignalKind::terminate())?,
                interrupt: signal(SignalKind::interrupt())?,
            })
        }
        #[cfg(windows)]
        {
            // sender 先于 install 就位的场景（service_main 的真实顺序，产品 bug 修复）：通道已建好，
            // 这里只取 receiver。没人取过 sender（前台模式）则现建一对。重复 install（仅测试场景）
            // receiver 已被取走：兜底一个没人收的通道，行为同旧版——Ctrl+C / Ctrl+Break 仍然有效
            let _ = ensure_stop_channel();
            let service_stop = SERVICE_STOP_RX
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
                .unwrap_or_else(|| mpsc::unbounded_channel().1);
            Ok(Self {
                ctrl_c: ctrl_c()?,
                ctrl_break: ctrl_break()?,
                service_stop,
            })
        }
    }
}

/// 主循环要响应的信号事件。重载与退出分开，主循环才好在同一次 select 里各走各路。
/// `Reload` 只在 unix 分支由 SIGHUP 构造（Windows 没有这个信号，但主循环的 match 是共用的）：
#[derive(Debug)]
enum SignalEvent {
    #[cfg_attr(not(unix), allow(dead_code))]
    Reload,
    Stop,
}

/// 等下一个信号事件（一个 `&mut` 借用收齐本平台全部信号源）。
/// Windows 没有 SIGHUP：重载只靠文件监听，这里只出 `Stop`（规格 D8）。
async fn next_signal(signals: &mut Signals) -> SignalEvent {
    #[cfg(unix)]
    {
        tokio::select! {
            _ = signals.hangup.recv() => SignalEvent::Reload,
            _ = signals.terminate.recv() => SignalEvent::Stop,
            _ = signals.interrupt.recv() => SignalEvent::Stop,
        }
    }
    #[cfg(windows)]
    {
        tokio::select! {
            _ = signals.ctrl_c.recv() => SignalEvent::Stop,
            _ = signals.ctrl_break.recv() => SignalEvent::Stop,
            // 服务停止（SCM 处理器经 service_stop_sender 发来，Task 10）
            Some(()) = signals.service_stop.recv() => SignalEvent::Stop,
        }
    }
}

/// SCM 停止处理器（Task 10）往这里发「请退出」，`next_signal` 消费它。
#[cfg(windows)]
static SERVICE_STOP: std::sync::OnceLock<mpsc::UnboundedSender<()>> = std::sync::OnceLock::new();

/// 停止通道的 receiver 暂存：sender 先于 `Signals::install` 就位时（service_main 的真实顺序），
/// receiver 等在这里被 install 取走。`UnboundedReceiver` 不是 Sync，装不进 OnceLock，用互斥锁。
#[cfg(windows)]
static SERVICE_STOP_RX: std::sync::Mutex<Option<mpsc::UnboundedReceiver<()>>> =
    std::sync::Mutex::new(None);

/// 幂等就位停止通道：sender 进 `SERVICE_STOP`（SCM 停止处理器取），receiver 进 `SERVICE_STOP_RX`
///（`Signals::install` 取走消费）。修产品 bug（CI run 50321707406 红转绿实证）：以前 sender 先取
/// 会把「没人收的通道」锁进 SERVICE_STOP，install 的 set 静默失败，SCM 停止信号进黑洞。
/// 两步在同一把锁里做，并发建对不会 sender/receiver 错配。
#[cfg(windows)]
fn ensure_stop_channel() -> mpsc::UnboundedSender<()> {
    if let Some(sender) = SERVICE_STOP.get() {
        return sender.clone();
    }
    let mut rx_slot = SERVICE_STOP_RX
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(sender) = SERVICE_STOP.get() {
        return sender.clone();
    }
    let (sender, receiver) = mpsc::unbounded_channel();
    *rx_slot = Some(receiver);
    let _ = SERVICE_STOP.set(sender.clone());
    sender
}

/// 服务代码里的停止处理器要用它发信号。service_main 在注册停止处理器之前就要 sender（真实顺序），
/// 这里就地把通道建好：发出去的每条消息都有 receiver 收（`Signals::install` 稍后取走）。
#[cfg(windows)]
pub fn service_stop_sender() -> mpsc::UnboundedSender<()> {
    ensure_stop_channel()
}

/// 主循环：每秒一拍；HTTP 按应有状态启停；本地通道常驻；SIGHUP 与文件监听重载配置（Windows 只有后者）。
/// 退出触发到了就走退出流程。返回数值退出码（见 `daemon_code`）。
async fn serve_until_signal(ready: Ready) -> u8 {
    // 只借不拆：`ready` 要整体活到函数结束，单实例锁才不会在服务中途被放开
    let Ready {
        shared,
        socket,
        listen,
        events,
        config_file,
        ..
    } = &ready;
    DaemonShared::print(events);
    let mut signals = match Signals::install() {
        Ok(signals) => signals,
        Err(error) => return failed(format!("注册不了信号处理：{error}")),
    };
    // 文件监听在它自己的线程里（notify 的回调是同步的），经这个通道叫醒运行时。句柄留着：丢弃即停止监听
    let (reload_tx, mut reload_rx) = mpsc::unbounded_channel::<()>();
    let _watcher = watch_config(config_file.as_deref(), move || {
        let _ = reload_tx.send(());
    });
    // 两个路由（架构说明 §6）：本地通道上只有 API；网页连 API 一起走 HTTP
    // 计划写成 `Arc::clone(shared)`：泛型推断处不做 unsize 强转，还是得经 `shared.clone()`
    let backend: Arc<dyn Backend> = shared.clone();
    let local = serve::serve_local(socket.clone(), api_router(Arc::clone(&backend)));
    tokio::pin!(local);
    let http = serve::supervise_http(
        shared.http_wanted(),
        listen,
        web::http_router(backend),
        Arc::clone(shared),
        HTTP_RETRY,
    );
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
            // 两条路都落到 reload：内容没变不重载，非法配置保留旧配置（都在 reload_config 里）
            event = next_signal(&mut signals) => match event {
                SignalEvent::Reload => reload(shared, config_file.as_deref()),
                SignalEvent::Stop => break None,
            },
            Some(()) = reload_rx.recv() => reload(shared, config_file.as_deref()),
            // 两个服务自己返回都是意外的（一般的 accept 错误 axum 自己重试）。
            // 没有它们守护进程就失控了：退出，交给 systemd/服务管理器重启
            served = &mut local => break Some(format!("本地通道服务意外停止：{}", stopped(served))),
            _ = &mut http => break Some("HTTP 启停循环意外结束".to_owned()),
        }
    };

    // 退出流程（架构说明 §5）：结束全部子进程 → 落盘，目标 2 秒内。
    // 函数返回时两个服务的 Future 被丢弃，socket/管道随之关闭（unix 的 socket 文件一并删除）；最后才放开单实例锁。
    let events = shared.shutdown(now_ms());
    DaemonShared::print(&events);
    match failure {
        None => 0,
        Some(reason) => {
            eprintln!("resguard: {reason}");
            EXIT_FAILURE
        }
    }
}

fn stopped(served: io::Result<()>) -> String {
    match served {
        Ok(()) => "监听器关闭".to_owned(),
        Err(error) => error.to_string(),
    }
}

/// 监听配置文件所在的目录，变化平息之后叫一次 `on_change`。
/// 没有配置文件，或监听起不来时返回 `None`：SIGHUP 仍然可以重载。
fn watch_config(
    config_file: Option<&Path>,
    on_change: impl Fn() + Send + 'static,
) -> Option<config::watch::Watcher> {
    let path = config_file?;
    match config::watch::spawn(path.to_path_buf(), WATCH_QUIET, on_change) {
        Ok(watcher) => Some(watcher),
        Err(error) => {
            // Windows 没有 SIGHUP：监听起不来就只能重启进程重载（规格 D8）
            #[cfg(unix)]
            let hint = "改完配置后用 SIGHUP 重载";
            #[cfg(windows)]
            let hint = "改完配置后重启进程重载";
            eprintln!(
                "resguard: 监听不了配置文件所在的目录（{}）：{error}。{hint}",
                path.display()
            );
            None
        }
    }
}

/// SIGHUP 与文件监听都落到这里（L3）：读文件，交给 `reload_config`——内容没变不重载，非法配置保留旧配置。
fn reload(shared: &DaemonShared, config_file: Option<&Path>) {
    let Some(path) = config_file else {
        eprintln!(
            "resguard: 收到重载请求，但启动时没有配置文件（用的是默认值）：写好文件后重启才生效"
        );
        return;
    };
    match std::fs::read(path) {
        Ok(bytes) => shared.reload_config(&bytes, now_ms()),
        Err(error) => eprintln!(
            "resguard: 读不了配置文件 {}，继续用旧配置：{error}",
            path.display()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_store_paths_resolve_against_the_config_files_directory() {
        // 绝对路径基准按平台各给一个真实形态的例子（`/repo` 在 Windows 上不是绝对路径）
        #[cfg(unix)]
        {
            assert_eq!(
                resolve_store_path("/tmp/a.db", None, None).unwrap(),
                PathBuf::from("/tmp/a.db")
            );
            // join 之后做词汇归约：`conf/../var/data` 不再带 `..` 段（不做 canonicalize：
            // 库文件可能尚不存在，也不解析符号链接；两条字符串指向同一个文件）
            assert_eq!(
                resolve_store_path(
                    "../var/data/history.db",
                    Some(Path::new("/repo/conf/resguard.toml")),
                    None
                )
                .unwrap(),
                PathBuf::from("/repo/var/data/history.db")
            );
        }
        #[cfg(windows)]
        {
            assert_eq!(
                resolve_store_path("C:\\tmp\\a.db", None, None).unwrap(),
                PathBuf::from("C:\\tmp\\a.db")
            );
            // 词汇归约同 unix：join 之后 `conf\..\var\data` 不带 `..` 段
            assert_eq!(
                resolve_store_path(
                    "../var/data/history.db",
                    Some(Path::new("C:\\repo\\conf\\resguard.toml")),
                    None
                )
                .unwrap(),
                PathBuf::from("C:\\repo\\var\\data\\history.db")
            );
        }
        // `~` 展开按平台各给一个真实形态的家目录（Windows 上 `/home/u/x.db` 不是绝对路径）
        #[cfg(unix)]
        assert_eq!(
            resolve_store_path("~/x.db", None, Some(std::ffi::OsStr::new("/home/u"))).unwrap(),
            PathBuf::from("/home/u/x.db")
        );
        // 相对形态 join 之后做词汇归约：结果里不再有 `..` 段（不做 canonicalize，也不解析符号链接）
        assert_eq!(
            resolve_store_path(
                "../var/data/history.db",
                Some(Path::new("/repo/conf/resguard.toml")),
                None
            )
            .unwrap(),
            PathBuf::from("/repo/var/data/history.db")
        );
        #[cfg(windows)]
        assert_eq!(
            resolve_store_path("~/x.db", None, Some(std::ffi::OsStr::new("C:\\Users\\u"))).unwrap(),
            PathBuf::from("C:\\Users\\u\\x.db")
        );
        assert!(
            resolve_store_path("x.db", None, None).is_err(),
            "相对路径而没有配置文件可作基准：报错，不猜 cwd"
        );
    }

    #[test]
    fn lexical_reduction_pops_double_dots_beyond_the_config_directory() {
        // 连续 `..`：先弹出配置目录，再弹出仓库根，弹过头停在根上
        assert_eq!(
            resolve_store_path(
                "../../var/data/history.db",
                Some(Path::new("/repo/conf/resguard.toml")),
                None
            )
            .unwrap(),
            PathBuf::from("/var/data/history.db")
        );
        assert_eq!(
            resolve_store_path(
                "../../../history.db",
                Some(Path::new("/repo/conf/resguard.toml")),
                None
            )
            .unwrap(),
            PathBuf::from("/history.db")
        );
    }

    #[test]
    fn lexical_reduction_collapses_dot_segments() {
        assert_eq!(
            resolve_store_path(
                "./var/./data/history.db",
                Some(Path::new("/repo/conf/resguard.toml")),
                None
            )
            .unwrap(),
            PathBuf::from("/repo/conf/var/data/history.db")
        );
        // 归约自身还吃掉路径开头的 `./` 与多余的斜杠
        assert_eq!(
            normalize_lexically(Path::new("./a/./b//")),
            PathBuf::from("a/b")
        );
    }

    #[test]
    fn lexical_reduction_keeps_leading_double_dots_of_relative_paths() {
        // 相对路径开头的 `..` 无处可弹：原样保留，不能吞掉
        assert_eq!(
            normalize_lexically(Path::new("../..")),
            PathBuf::from("../..")
        );
        assert_eq!(
            normalize_lexically(Path::new("../a/../b")),
            PathBuf::from("../b")
        );
    }

    #[test]
    fn lexical_reduction_keeps_clean_paths_unchanged() {
        assert_eq!(
            resolve_store_path(
                "var/data/history.db",
                Some(Path::new("/repo/conf/resguard.toml")),
                None
            )
            .unwrap(),
            PathBuf::from("/repo/conf/var/data/history.db")
        );
        assert_eq!(
            normalize_lexically(Path::new("/repo/var/data/history.db")),
            PathBuf::from("/repo/var/data/history.db")
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// 服务停止通道发一次「请退出」，`next_signal` 在超时内给出 Stop。
    /// 按 service_main 的真实顺序测（CI run 50290560071 实证的产品 bug）：先取 sender
    ///（注册 SCM 停止处理器）再进 daemon 的 `Signals::install`。旧测试反着装（install 先行），
    /// 恰好把 OnceLock 孤儿通道 bug 掩盖掉了——生产里停止信号发得进来才算数。
    #[test]
    fn service_stop_reaches_the_signal_source_when_sender_taken_before_install() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let sender = service_stop_sender();
                let mut signals = Signals::install().unwrap();
                sender.send(()).unwrap();
                let event =
                    tokio::time::timeout(Duration::from_millis(100), next_signal(&mut signals))
                        .await
                        .expect("服务停止应触发信号源（sender 先于 install 的生产顺序）");
                assert!(matches!(event, SignalEvent::Stop), "{event:?}");
            });
    }
}
