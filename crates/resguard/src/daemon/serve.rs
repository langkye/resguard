//! 监听（规格 §5.1）：Unix 上 Unix socket 常驻，Windows 上命名管道常驻；HTTP 可开关。
//! 两者共用同一个路由与 `Backend`，跑在同一个单线程运行时上。

use std::io;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::watch;

#[cfg(windows)]
use tokio::net::windows::named_pipe::NamedPipeServer;
#[cfg(windows)]
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

use resguard_core::time::now_ms;

use super::shared::DaemonShared;

/// socket 文件的权限。socket 上的 API 不鉴权，连得上就能改目标：只让本用户连（总览 D-17）。
#[cfg(unix)]
const SOCKET_MODE: u32 = 0o600;
/// 等待连接的队列长度。
#[cfg(unix)]
const BACKLOG: libc::c_int = 128;

/// 在 `path` 上服务，直到将来被丢弃（收到退出信号，或运行时关闭）；丢弃时删掉 socket 文件（总览 D-17）。
/// **只能在运行时里调用**（原因见 `bind`）。
#[cfg(unix)]
pub async fn serve_unix(path: &Path, router: Router) -> io::Result<()> {
    let listener = bind(path)?;
    let _socket_file = SocketFile(listener.local_addr()?.as_pathname().map(Path::to_path_buf));
    axum::serve(listener, router).await
}

/// 以 0600 绑定 Unix socket，返回 tokio 的监听器。
///
/// tokio 的 `UnixListener` 只能由标准库的监听器经 `from_std` 转过来，而 `from_std` 离开运行时会 panic，
/// 并且要求监听器已经是非阻塞的——所以绑定只能发生在运行时里。
#[cfg(unix)]
fn bind(path: &Path) -> io::Result<UnixListener> {
    // SAFETY: 描述符由 bind_raw 新建，随后交给标准库的监听器，由它负责关闭。
    let listener = unsafe { std::os::unix::net::UnixListener::from_raw_fd(bind_raw(path)?) };
    listener.set_nonblocking(true)?;
    UnixListener::from_std(listener)
}

/// 建 socket 并绑定、监听，返回描述符。任何一步出错都先收尾再返回：描述符关掉，绑定建出的 socket 文件删掉。
///
/// 顺序是建 socket → 设 close-on-exec → 绑定 → 改权限 → 开始监听。不能用 `std::net::UnixListener::bind`：
/// 它一返回别人就能连，改权限就晚了；这里先改权限再监听，监听之前谁也连不上（实测 ECONNREFUSED）。
///
/// 权限改的是路径，不是描述符。macOS 上对 socket 描述符调 `fchmod` 一律 EINVAL，绑定前后都一样，
/// 绑定建出的文件是 0777 去掉 umask（常见 755）；按路径 `chmod` 在 macOS 与 Linux 上都行。
#[cfg(unix)]
unsafe fn bind_raw(path: &Path) -> io::Result<RawFd> {
    let fd: RawFd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // 绑定成功过，这个位置上的文件就是我们建出来的
    let mut created = false;
    let bound = unix_addr(path).and_then(|(addr, length)| {
        // 子进程不该继承监听 socket：worker 与 holder 是 exec 出来的，close-on-exec 随之生效
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::bind(
            fd,
            &addr as *const libc::sockaddr_un as *const libc::sockaddr,
            length,
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        created = true;
        Ok(())
    });
    let ready = bound.and_then(|()| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(SOCKET_MODE))?;
        if libc::listen(fd, BACKLOG) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    });
    if let Err(error) = ready {
        libc::close(fd);
        // 没走到监听就删掉它，不留一个没人管的 socket。
        // 绑定就没成功（地址已被占用、路径不合法）：那里的东西不是我们的，不动
        if created {
            let _ = std::fs::remove_file(path);
        }
        return Err(error);
    }
    Ok(fd)
}

/// socket 路径 → 绑定用的地址与长度。长度按 `sun_path` 的起始位置 + 1 + 路径字节数算，和标准库一致。
#[cfg(unix)]
fn unix_addr(path: &Path) -> io::Result<(libc::sockaddr_un, libc::socklen_t)> {
    let bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() }; // SAFETY: 全零是 sockaddr_un 的合法初值
    let capacity = addr.sun_path.len();
    if bytes.contains(&0) || bytes.len() >= capacity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "socket 路径不合法或过长（最多 {} 字节）：{}",
                capacity - 1,
                path.display()
            ),
        ));
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    // SAFETY: bytes 是合法的字节切片，长度已经确认放得进 sun_path。
    unsafe {
        std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            addr.sun_path.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    let length = std::mem::offset_of!(libc::sockaddr_un, sun_path) + 1 + bytes.len();
    // macOS 从结构体自己的 sun_len 读长度；Linux 没有这个字段
    #[cfg(target_os = "macos")]
    {
        addr.sun_len = length as u8;
    }
    Ok((addr, length as libc::socklen_t))
}

/// 丢弃时删掉 socket 文件。
#[cfg(unix)]
struct SocketFile(Option<PathBuf>);

#[cfg(unix)]
impl Drop for SocketFile {
    fn drop(&mut self) {
        let Some(path) = &self.0 else { return };
        if let Err(e) = std::fs::remove_file(path) {
            eprintln!("resguard: 删除 socket 文件失败，{}：{e}", path.display());
        }
    }
}

/// 平台统一入口：Unix=Unix socket，Windows=命名管道（规格 §2 的交接点）。
#[cfg(unix)]
pub async fn serve_local(path: PathBuf, router: Router) -> io::Result<()> {
    serve_unix(&path, router).await
}

/// 平台统一入口：Unix=Unix socket，Windows=命名管道（规格 §2 的交接点）。
#[cfg(windows)]
pub async fn serve_local(path: PathBuf, router: Router) -> io::Result<()> {
    serve_pipe(path, router).await
}

/// Windows：命名管道上服务 API（规格 §4）。axum 0.8.9 的 Listener 只有 Tcp/Unix 实现——
/// 自写适配器：accept 前先建下一个实例（官方推荐模式）。
#[cfg(windows)]
pub async fn serve_pipe(name: PathBuf, router: Router) -> io::Result<()> {
    let listener = PipeListener::new(name)?;
    axum::serve(listener, router).await
}

/// 命名管道监听器：accept 之间常备一个待连接的实例。
#[cfg(windows)]
struct PipeListener {
    name: PathBuf,
    /// 备用的下一个实例：accept 之间常备一个（官方推荐模式）。
    server: Option<NamedPipeServer>,
}

#[cfg(windows)]
impl PipeListener {
    /// 首实例带 first_pipe_instance(true)：名字被占（别的实例在跑）时在创建处报错。
    fn new(name: PathBuf) -> io::Result<Self> {
        let server = make_instance(&name, true)?;
        Ok(Self {
            name,
            server: Some(server),
        })
    }

    /// 取出已连接的实例；没有就等连接。返回前先建好下一个实例。
    async fn take_connected(&mut self) -> (NamedPipeServer, PathBuf) {
        let mut server = self.server.take().expect("accept 之间必须有实例");
        loop {
            match server.connect().await {
                Ok(()) => break,
                // ERROR_PIPE_CONNECTED(535) / ERROR_NO_DATA(232)：客户端已先连上。
                // tokio 的 connect() 通常已按已连接处理；这里防御性再认一次。
                Err(error)
                    if error.raw_os_error() == Some(535) || error.raw_os_error() == Some(232) =>
                {
                    break;
                }
                Err(error) => {
                    eprintln!("resguard: 管道实例异常（{error}），重建");
                    server = match make_instance(&self.name, false) {
                        Ok(replacement) => replacement,
                        Err(rebuild) => {
                            eprintln!("resguard: 重建管道实例失败：{rebuild}");
                            // 对齐 serve.rs 的 accept 重试语义：小睡后重试
                            tokio::time::sleep(Duration::from_secs(1)).await;
                            continue;
                        }
                    };
                }
            }
        }
        loop {
            match make_instance(&self.name, false) {
                Ok(next) => {
                    self.server = Some(next);
                    break;
                }
                Err(error) => {
                    eprintln!("resguard: 预建下一个管道实例失败：{error}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
        (server, self.name.clone())
    }
}

/// axum 的 Listener 实现（trait 签名按 axum 0.8.9 核实：type Io/Addr + accept + local_addr）。
#[cfg(windows)]
impl axum::serve::Listener for PipeListener {
    type Io = NamedPipeServer;
    type Addr = PathBuf;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        self.take_connected().await
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        Ok(self.name.clone())
    }
}

/// 建一个带显式 DACL 的管道实例（规格 §4：SDDL 白名单 + REJECT_REMOTE_CLIENTS）。
#[cfg(windows)]
fn make_instance(name: &Path, first: bool) -> io::Result<NamedPipeServer> {
    use tokio::net::windows::named_pipe::ServerOptions;

    let sddl = sddl_for_current_instance();
    let security = sddl_attributes(&sddl)?;
    let descriptor = security.lpSecurityDescriptor;
    // SAFETY: name 是合法的管道名；attrs 指向刚转换出的 SECURITY_ATTRIBUTES——
    // 内核在建对象时已取走描述符内容，本调用返回后即由 LocalFree 归还。
    let result = unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .max_instances(64)
            .create_with_security_attributes_raw(
                name,
                &security as *const SECURITY_ATTRIBUTES as *mut core::ffi::c_void,
            )
    };
    // SAFETY: descriptor 由 ConvertStringSecurityDescriptorToSecurityDescriptorW 分配。
    unsafe { windows_sys::Win32::Foundation::LocalFree(descriptor as _) };
    result
}

/// 本实例的 SDDL：系统实例 SYSTEM+Administrators；用户实例 owner SID+SYSTEM+Administrators（规格 §4）。
#[cfg(windows)]
fn sddl_for_current_instance() -> String {
    if super::paths::windows_only::is_system_instance() {
        "D:P(A;;GA;;;SY)(A;;GA;;;BA)".to_owned()
    } else {
        let sid = super::paths::windows_only::own_sid().expect("用户实例必须有 SID");
        format!("D:P(A;;GA;;;{sid})(A;;GA;;;SY)(A;;GA;;;BA)")
    }
}

/// SDDL → `SECURITY_ATTRIBUTES`（ConvertStringSecurityDescriptorToSecurityDescriptorW）。
#[cfg(windows)]
fn sddl_attributes(sddl: &str) -> io::Result<SECURITY_ATTRIBUTES> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };

    let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let mut descriptor: windows_sys::Win32::Security::PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let mut size = 0u32;
    // SAFETY: wide 是本函数构造的以 NUL 结尾的宽字符串；输出指针与长度都指向本函数栈上的变量。
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            &mut size,
        )
    } == 0
    {
        return Err(io::Error::other(format!("SDDL 解析失败：{}", unsafe {
            GetLastError()
        })));
    }
    Ok(SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    })
}

/// 绑定 HTTP 的监听地址。要在运行时里调用（`TcpListener::from_std` 的要求）。
fn bind_http(listen: &str) -> io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind(listen)?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// 按「应有状态」启停 HTTP，直到 `wanted` 的发送端被丢弃（守护进程退出）。
///
/// - 变成开：绑定并开始服务，回报「开始监听」。绑定失败（多半是端口被占用）只报一次，之后每隔 `retry` 再试；
///   试成功之前面板上显示的是「开着，但没在监听」。
/// - 变成关：服务随即停止（进行中的请求断开），回报「已停止」。
pub async fn supervise_http(
    mut wanted: watch::Receiver<bool>,
    listen: &str,
    router: Router,
    shared: Arc<DaemonShared>,
    retry: Duration,
) {
    let mut failure_reported = false;
    loop {
        if !*wanted.borrow_and_update() {
            if wanted.changed().await.is_err() {
                return;
            }
            continue;
        }
        match bind_http(listen) {
            Ok(listener) => {
                failure_reported = false;
                shared.lock().report_listening(true, now_ms());
                tokio::select! {
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    served = axum::serve(listener, router.clone()) => {
                        // 走到这里说明监听器出了致命错误（一般的 accept 错误 axum 自己重试）
                        let reason = match served {
                            Ok(()) => "监听器关闭".to_owned(),
                            Err(error) => error.to_string(),
                        };
                        shared.lock().report_http_failure(&format!("HTTP 服务意外停止：{reason}"), now_ms());
                        tokio::time::sleep(retry).await;
                    }
                }
                shared.lock().report_listening(false, now_ms());
            }
            Err(error) => {
                if !failure_reported {
                    failure_reported = true;
                    shared
                        .lock()
                        .report_http_failure(&error.to_string(), now_ms());
                }
                tokio::select! {
                    changed = wanted.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep(retry) => {}
                }
            }
        }
    }
}

// 用例经由 testsupport 的 parts 拉起假负载程序并探测 Unix socket——unix 专属
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufReader, Read, Write};
    use std::net::TcpStream;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(unix)]
    use std::os::unix::net::UnixStream;

    use resguard_api::proto::{HttpPatch, Patch};
    use resguard_api::{http1, router::api_router};

    use crate::daemon::core::{DaemonCore, Event};
    use crate::daemon::testsupport::{low_memory, parts, wait_until, FakeCollector};

    /// 一个真的 `DaemonCore`（假采集器、假负载程序）连同它的临时目录。
    /// 字段顺序有意如此：`shared` 先销毁，子进程先被结束，目录再被清掉。
    struct Harness {
        shared: Arc<DaemonShared>,
        _dir: tempfile::TempDir,
        now_ms: i64,
    }

    impl Harness {
        fn new() -> Self {
            let collector = FakeCollector::steady(low_memory());
            let dir = tempfile::tempdir().unwrap();
            let (core, _) = DaemonCore::new(parts(&collector, dir.path()));
            let instance = crate::daemon::instance::InstanceMeta {
                started_at_ms: 0,
                cwd: None,
                runtime_dir: dir.path().to_path_buf(),
                runtime_dir_is_fallback: false,
                socket: dir.path().join("resguard.sock"),
                config_path: None,
                config_source: "内置默认值",
                data_dir: dir.path().to_path_buf(),
            };
            Self {
                shared: DaemonShared::new(core, instance).into_shared(),
                _dir: dir,
                now_ms: 0,
            }
        }

        /// 反复走拍（假时钟每次 1 秒，真实等待 20 毫秒），直到 `accept` 认可这一拍的事件；最多 5 秒。
        /// 返回那一拍的事件；超时返回最后一拍的事件，让断言把内容打出来。
        fn tick_until(&mut self, accept: impl Fn(&[Event]) -> bool) -> Vec<Event> {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                self.now_ms += 1_000;
                let events = self.shared.tick(self.now_ms);
                if accept(&events) || std::time::Instant::now() > deadline {
                    return events;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// 在后台线程的单线程运行时里跑 `supervise_http`（重试间隔 100 毫秒）。`wanted` 的发送端被丢弃时它自己退出。
    fn supervisor(
        wanted: watch::Receiver<bool>,
        listen: &str,
        shared: Arc<DaemonShared>,
    ) -> std::thread::JoinHandle<()> {
        let router = api_router(shared.clone());
        let listen = listen.to_owned();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(supervise_http(
                    wanted,
                    &listen,
                    router,
                    shared,
                    Duration::from_millis(100),
                ));
        })
    }

    /// 一个现在空着的回环地址：让内核挑一个端口，再放开。
    fn free_address() -> String {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        probe.local_addr().unwrap().to_string()
    }

    /// 在接通的流上发一个 GET，返回应答的 JSON。读超时或应答不是 200 都是 `None`。
    fn get_on(stream: impl Read + Write, target: &str) -> Option<serde_json::Value> {
        let mut stream = stream;
        http1::write_request(&mut stream, "GET", target, None).ok()?;
        let response = http1::read_response(&mut BufReader::new(stream)).ok()?;
        (response.status == 200)
            .then(|| serde_json::from_slice(&response.body).ok())
            .flatten()
    }

    /// 连上 HTTP 发一个 GET；读超时 2 秒。
    fn get_http(listen: &str) -> Option<serde_json::Value> {
        let stream = TcpStream::connect(listen).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        get_on(stream, "/api/status")
    }

    #[test]
    fn http_follows_the_switch_and_reports_whether_it_is_really_listening() {
        let mut harness = Harness::new();
        let (wanted_tx, wanted_rx) = watch::channel(false);
        let listen = free_address();
        let supervisor = supervisor(wanted_rx, &listen, Arc::clone(&harness.shared));
        assert!(get_http(&listen).is_none(), "开关是关的：不该有人在监听");
        // 开：先监听上，再回报
        wanted_tx.send(true).unwrap();
        wait_until(|| get_http(&listen).is_some());
        let events = harness.tick_until(|events| {
            events
                .iter()
                .any(|event| event.message.contains("HTTP 开始监听"))
        });
        assert!(harness.shared.lock().status().http.listening, "{events:?}");
        // 关：端口随即放开，记一条「已停止」
        wanted_tx.send(false).unwrap();
        wait_until(|| get_http(&listen).is_none());
        let events = harness.tick_until(|events| {
            events
                .iter()
                .any(|event| event.message.contains("HTTP 已停止监听"))
        });
        assert!(!harness.shared.lock().status().http.listening, "{events:?}");
        // 再开：又监听上
        wanted_tx.send(true).unwrap();
        wait_until(|| get_http(&listen).is_some());
        // 发送端被丢弃（守护进程退出）：supervise_http 结束，端口放开
        drop(wanted_tx);
        supervisor.join().unwrap();
        assert!(get_http(&listen).is_none());
    }

    #[test]
    fn an_occupied_port_is_reported_once_and_retried_until_it_is_free() {
        let mut harness = Harness::new();
        // 先把这个端口占住
        let squatter = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let listen = squatter.local_addr().unwrap().to_string();
        let (wanted_tx, wanted_rx) = watch::channel(true);
        let supervisor = supervisor(wanted_rx, &listen, Arc::clone(&harness.shared));
        let events = harness.tick_until(|events| events.iter().any(|event| event.kind == "error"));
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(events[0].message.contains("HTTP 起不来"), "{events:?}");
        // 面板上看得出问题：开关是开着的（这里直接驱动开关，修改照常写回配置文件），但没在监听
        harness
            .shared
            .lock()
            .set_http(
                &HttpPatch {
                    enabled: Patch::Set(Some(true)),
                },
                harness.now_ms,
            )
            .unwrap();
        let _ = harness.tick_until(|events| !events.is_empty());
        let status = harness.shared.lock().status();
        assert_eq!((status.http.enabled, status.http.listening), (true, false));
        // 每 100 毫秒重试一次；同一轮失败只报一次
        std::thread::sleep(Duration::from_millis(350));
        harness.now_ms += 1_000;
        assert!(
            harness.shared.tick(harness.now_ms).is_empty(),
            "重试不重复报"
        );
        // 端口放开了：下一次重试就监听上
        drop(squatter);
        wait_until(|| get_http(&listen).is_some());
        drop(wanted_tx);
        supervisor.join().unwrap();
    }

    /// 连上 Unix socket 发一个 GET；读超时 2 秒。
    #[cfg(unix)]
    fn get_unix(path: &Path) -> Option<serde_json::Value> {
        let stream = UnixStream::connect(path).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
        get_on(stream, "/api/status")
    }

    #[cfg(unix)]
    #[test]
    fn the_unix_socket_is_private_serves_the_api_and_is_removed_on_exit() {
        let dir = tempfile::tempdir().unwrap();
        let harness = Harness::new();
        let router = api_router(harness.shared.clone());
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let probe = dir.path().join("resguard.sock");
        let path = probe.clone();
        let served = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
                tokio::select! {
                    result = serve_unix(&path, router) => panic!("serve_unix 不该自己返回：{result:?}"),
                    _ = stop_rx => {}
                }
            });
        });
        wait_until(|| get_unix(&probe).is_some());
        assert_eq!(
            std::fs::metadata(&probe).unwrap().permissions().mode() & 0o777,
            0o600,
            "只有本用户能连"
        );
        let _ = stop_tx.send(());
        served.join().unwrap();
        assert!(!probe.exists(), "退出时删掉 socket 文件（总览 D-17）");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_does_not_fit_the_socket_address_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let long = dir.path().join("x".repeat(200));
        let error = unix_addr(&long).unwrap_err();
        assert!(error.to_string().contains("过长"), "{error}");
        let inner = dir.path().join("a\0b");
        assert!(unix_addr(&inner).is_err(), "路径里不能有 NUL");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_already_taken_by_another_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resguard.sock");
        std::fs::write(&path, "别人的文件").unwrap();
        let harness = Harness::new();
        let router = api_router(harness.shared.clone());
        // 要在运行时里调用（`from_std` 的要求）
        let error = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(serve_unix(&path, router))
            .expect_err("地址已被占用");
        assert_eq!(error.kind(), std::io::ErrorKind::AddrInUse, "{error}");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "别人的文件",
            "绑定失败：那个位置上的文件不是我们建的，不动它"
        );
    }
}
