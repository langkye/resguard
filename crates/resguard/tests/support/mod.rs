//! 集成测试共用的脚手架：拉起一个真的 `resguard daemon`，经本地通道与它对话。
//! 运行时位置、配置、库文件、stderr 日志都在测试自己的隔离面里（unix：临时目录 + XDG_RUNTIME_DIR；
//! windows：独占的对象基名 + RESGUARD_RUNTIME_BASE），不碰机器上真实的那些，也不占默认的 7788 端口。

// 每个测试文件只用到这里的一部分。
#![allow(dead_code)]

use std::cell::RefCell;
use std::io::BufReader;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use resguard::client::{Client, ClientError};
#[cfg(windows)]
use resguard::daemon::paths::RUNTIME_BASE_ENV;
use resguard_api::http1;
use resguard_api::proto::{EventDto, StatusResponse};

/// 控制与内存维持都关掉：守护进程只采样，最省机器。不需要负载子进程的测试用它。
pub const QUIET: &str = "[control]\nenabled = false\n[memory]\nenabled = false\n";
/// 真的拉起一个 worker：目标 90%、上限 1 个。除非机器本来就快满载，否则第一个成功采样之后就有 worker。
pub const ONE_WORKER: &str =
    "[control]\ntarget_cpu = 90.0\nmax_workers = 1\n[memory]\nenabled = false\n";

/// 一个在跑的守护进程，连同它的临时目录。字段顺序有意如此：先结束进程，再清目录。
pub struct Daemon {
    /// `Child::try_wait` 要 `&mut`，而探测闭包借走的是整个 `&self`：包一层，`&self` 的方法里也查得到子进程状态。
    child: RefCell<Child>,
    pub root: PathBuf,
    pub config_path: PathBuf,
    /// 本实例的本地通道地址：unix 是 socket 文件路径；windows 是它的命名管道。
    pub socket: PathBuf,
    /// 拉起它时注入的运行时隔离（再起一个实例撞同一个位置时要原样复用）。
    pub runtime_env: RuntimeEnv,
    stderr: PathBuf,
    _dir: tempfile::TempDir,
}

/// 运行时隔离注入：unix=`XDG_RUNTIME_DIR` 指向目录；windows=`RESGUARD_RUNTIME_BASE` 指向对象基名。
#[derive(Clone)]
pub struct RuntimeEnv {
    pub key: &'static str,
    pub value: String,
}

impl RuntimeEnv {
    #[cfg(unix)]
    pub fn for_dir(dir: &Path) -> Self {
        Self {
            key: "XDG_RUNTIME_DIR",
            value: dir.display().to_string(),
        }
    }

    /// windows：一个独占的对象基名（同一测试进程可能同时跑多个守护进程，序号区分）。
    #[cfg(windows)]
    pub fn unique() -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            key: RUNTIME_BASE_ENV,
            value: format!("resguard-test-{}-{}", std::process::id(), sequence),
        }
    }
}

impl Daemon {
    /// 用 `sections` 起一个守护进程，等它拿出第一个成功采样。HTTP 关着，地址是默认值。
    pub fn start(sections: &str) -> Self {
        Self::launch(sections, "[api]\nhttp_enabled = false\n")
    }

    /// 同上，但把 HTTP 的监听地址指定成 `listen`（开关仍是关的）：要开 HTTP 的测试用它。
    /// **不要传默认的 7788**：开发机上那上面可能正跑着真的守护进程。用 `free_address()` 让内核挑端口。
    pub fn start_with_http(sections: &str, listen: &str) -> Self {
        Self::launch(
            sections,
            &format!("[api]\nhttp_enabled = false\nhttp_listen = \"{listen}\"\n"),
        )
    }

    /// 库文件路径与 `api` 一节由这里统一给出，`sections` 接在后面。
    fn launch(sections: &str, api: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let text = format!(
            "[store]\npath = \"{}\"\n{api}{}",
            toml_path(&dir.path().join("history.db")),
            sections
        );
        std::fs::write(dir.path().join("config.toml"), text).unwrap();
        let stderr = dir.path().join("stderr.log");
        // unix：每个实例一个独立运行时目录；windows：每个实例一个独占的对象基名（对齐 tempdir 的隔离意图）
        #[cfg(unix)]
        let runtime_env = RuntimeEnv::for_dir(dir.path());
        #[cfg(windows)]
        let runtime_env = RuntimeEnv::unique();
        #[cfg(unix)]
        let socket = dir.path().join("resguard.sock");
        // 测试进程与被测守护进程同用户：SID 相同，直接按名字算出它的管道
        #[cfg(windows)]
        let socket = pipe_name(&runtime_env.value);
        let child = spawn(
            &dir.path().join("config.toml"),
            runtime_env.clone(),
            Stdio::from(std::fs::File::create(&stderr).unwrap()),
        );
        let daemon = Self {
            child: RefCell::new(child),
            root: dir.path().to_path_buf(),
            config_path: dir.path().join("config.toml"),
            socket,
            runtime_env,
            stderr,
            _dir: dir,
        };
        daemon.wait_for(|status| status.snapshot.is_some(), "拿出第一个成功采样");
        daemon
    }

    /// 连上它的 socket。
    pub fn client(&self) -> Result<Client, ClientError> {
        Client::connect_any(std::slice::from_ref(&self.socket))
    }

    /// 最新的状态；连不上（还没起好，或已经退出）是 `None`。
    pub fn status(&self) -> Option<StatusResponse> {
        self.client().ok()?.status().ok()
    }

    /// 反复查 `/api/status`，直到 `accept` 认可；最多 10 秒。
    pub fn wait_for(&self, accept: impl Fn(&StatusResponse) -> bool, what: &str) -> StatusResponse {
        self.poll(what, || self.status().filter(|status| accept(status)))
    }

    /// 每 50 毫秒问一次，直到 `probe` 返回 `Some`；最多 10 秒。
    /// 子进程退出就立刻带着退出状态与 stderr 失败，不等 10 秒；到时仍没成，也带着 stderr 失败。
    pub fn poll<T>(&self, what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(value) = probe() {
                return value;
            }
            if let Some(status) = self.child.borrow_mut().try_wait().expect("查询子进程状态")
            {
                panic!(
                    "没能{what}：子进程已退出（{status}）。stderr：\n{}",
                    self.stderr_text()
                );
            }
            assert!(
                Instant::now() < deadline,
                "10 秒内没能{what}。stderr：\n{}",
                self.stderr_text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 让它退出并等退出完成。unix=SIGTERM；Windows=CTRL_BREAK_EVENT（进程组，规格 §8/D11）。
    /// 返回 (退出码, 从发停止到退出的用时)。
    pub fn stop(&mut self) -> (Option<i32>, Duration) {
        let started = Instant::now();
        #[cfg(unix)]
        self.send(libc::SIGTERM);
        #[cfg(windows)]
        self.generate_ctrl_break();
        (self.wait_exit(), started.elapsed())
    }

    /// 发信号，等它退出，返回 (退出码, 从发信号到退出的用时)。
    #[cfg(unix)]
    pub fn signal(&mut self, signal: libc::c_int) -> (Option<i32>, Duration) {
        let started = Instant::now();
        self.send(signal);
        (self.wait_exit(), started.elapsed())
    }

    /// 发 SIGHUP，不等它退出。
    #[cfg(unix)]
    pub fn hang_up(&self) {
        self.send(libc::SIGHUP);
    }

    /// 让它退出（SIGTERM），再用同一份配置与运行时位置拉起一个新的，返回旧进程的退出码。
    /// 新进程的 stderr 接在同一个文件后面。
    #[cfg(unix)]
    pub fn restart(&mut self) -> Option<i32> {
        let (code, _) = self.signal(libc::SIGTERM);
        let stderr = std::fs::OpenOptions::new()
            .append(true)
            .open(&self.stderr)
            .unwrap();
        *self.child.borrow_mut() = spawn(
            &self.config_path,
            self.runtime_env.clone(),
            Stdio::from(stderr),
        );
        code
    }

    /// 它的 stderr（写进了一个文件）。
    pub fn stderr_text(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    /// 以「打补丁」的方式改配置文件：把 `patch` 里的表合并进当前文件（表内按键合并，键没提到的保留），
    /// 其余部分原样不动。脚手架统一给出的库文件路径、HTTP 开关与内存开关因此不会被整份覆写冲掉，
    /// 重载也就不会把它们送回默认值。`patch` 本身不是合法 TOML 的（有的用例就是要喂非法内容），原文写入。
    /// `via_rename` 为真时走编辑器那种「写临时文件再改名」的保存方式。
    pub fn write_config(&self, patch: &str, via_rename: bool) {
        let merged = match patch.parse::<toml_edit::DocumentMut>() {
            Ok(patch_doc) => {
                let mut doc = std::fs::read_to_string(&self.config_path)
                    .ok()
                    .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
                    .unwrap_or_default();
                for (key, item) in patch_doc.iter() {
                    let merged_into_table = item.as_table().is_some()
                        && doc
                            .get_mut(key)
                            .is_some_and(|existing| match existing.as_table_mut() {
                                Some(table) => {
                                    for (name, value) in item.as_table().unwrap().iter() {
                                        table.insert(name, value.clone());
                                    }
                                    true
                                }
                                None => false,
                            });
                    if !merged_into_table {
                        doc.insert(key, item.clone());
                    }
                }
                doc.to_string()
            }
            Err(_) => patch.to_string(),
        };
        if via_rename {
            let tmp = self.config_path.with_extension("toml.tmp");
            std::fs::write(&tmp, merged).unwrap();
            std::fs::rename(&tmp, &self.config_path).unwrap();
        } else {
            std::fs::write(&self.config_path, merged).unwrap();
        }
    }

    /// 等一条 `accept` 认可的事件出现，返回它。事件新的在前，所以先看到的是最新的那条。
    pub fn wait_for_event(&self, accept: impl Fn(&EventDto) -> bool, what: &str) -> EventDto {
        self.poll(what, || {
            self.client()
                .ok()?
                .events(None)
                .ok()?
                .into_iter()
                .find(|event| accept(event))
        })
    }

    /// 事件里「配置已重载」的条数。
    pub fn reloads(&self) -> usize {
        self.client()
            .unwrap()
            .events(None)
            .unwrap()
            .iter()
            .filter(|event| event.message == "配置已重载")
            .count()
    }

    #[cfg(unix)]
    fn send(&self, signal: libc::c_int) {
        // SAFETY: pid 是本测试拉起的子进程；信号由调用方指定。
        assert_eq!(
            unsafe { libc::kill(self.child.borrow().id() as libc::pid_t, signal) },
            0,
            "发信号失败：{}",
            std::io::Error::last_os_error()
        );
    }

    /// Windows：向本测试拉起的进程组发 CTRL_BREAK（规格 §8/D11）。子进程以新进程组拉起，
    /// 事件不会波及测试进程自己。
    #[cfg(windows)]
    fn generate_ctrl_break(&mut self) {
        use windows_sys::Win32::System::Console::{GenerateConsoleCtrlEvent, CTRL_BREAK_EVENT};
        // SAFETY: 只向本测试拉起的进程组发事件；子进程与测试进程共用一个控制台。
        assert_ne!(
            unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, self.child.borrow().id(),) },
            0,
            "发 CTRL_BREAK 失败：{}",
            std::io::Error::last_os_error()
        );
    }

    /// 等它退出（最多 10 秒），返回退出码。到时不退就强杀并失败。
    fn wait_exit(&mut self) -> Option<i32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = self.child.borrow_mut().try_wait().expect("查询子进程状态")
            {
                break status;
            }
            if Instant::now() >= deadline {
                let stderr = self.stderr_text();
                ensure_dead(&mut self.child.borrow_mut());
                panic!("10 秒内没有退出。stderr：\n{stderr}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        status.code()
    }
}

impl Drop for Daemon {
    /// 测试失败时不留下还在跑的守护进程。
    fn drop(&mut self) {
        ensure_dead(&mut self.child.borrow_mut());
    }
}

/// 结束子进程（如果它还活着）。
pub fn ensure_dead(child: &mut Child) {
    if child.try_wait().expect("查询子进程状态").is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// `resguard daemon --config PATH`。运行时隔离经环境变量注入：
/// unix=`XDG_RUNTIME_DIR`；windows=`RESGUARD_RUNTIME_BASE` + 新进程组（CTRL_BREAK 停止的前提，规格 §8/D11）。
pub fn spawn(config_path: &Path, runtime_env: RuntimeEnv, stderr: Stdio) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_resguard"));
    command
        .args(["daemon", "--config"])
        .arg(config_path)
        .env(runtime_env.key, runtime_env.value)
        .stdout(Stdio::null())
        .stderr(stderr);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP;
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn().expect("拉起 resguard daemon")
}

/// windows：从运行时基名算出本实例的命名管道（测试进程与守护进程同用户：SID 相同）。
#[cfg(windows)]
pub fn pipe_name(base: &str) -> PathBuf {
    use resguard::daemon::paths::windows_only;
    let sid = windows_only::own_sid().expect("拿自己的 SID");
    PathBuf::from(format!("\\\\.\\pipe\\{}-{sid}", base))
}

/// 一个现在空着的回环地址：让内核挑一个端口，再放开。
pub fn free_address() -> String {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string()
}

/// 跑一次 `resguard <args…>`，对准 `daemon` 的运行时隔离面：经命令行改运行时开关的测试用它。
/// unix 注入它的 `XDG_RUNTIME_DIR`；windows 注入它的 `RESGUARD_RUNTIME_BASE`（对象基名）——
/// 两边都靠它算出同一个本地通道位置，CLI 才连得上这个守护进程。
pub fn cli(daemon: &Daemon, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(args)
        .env(daemon.runtime_env.key, &daemon.runtime_env.value)
        .output()
        .expect("启动 resguard")
}

/// 本机路径写进 TOML 基本字符串：Windows 的 `\` 是转义序列，统一用 `/` 形式
/// （两平台的文件系统与 SQLite 都认正斜杠）。
pub fn toml_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// 连上 HTTP 发一个不带正文的请求，读回整个应答（状态码、响应头、正文）。
/// 读超时 2 秒；连不上、超时或应答不完整都是 `None`。
pub fn http_request(listen: &str, method: &str, path: &str) -> Option<http1::Message> {
    let mut stream = TcpStream::connect(listen).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    http1::write_request(&mut stream, method, path, None).ok()?;
    let mut reader = BufReader::new(stream);
    http1::read_message(&mut reader).ok()
}

// —— Windows 通道测试（windows_channel.rs）用的独立配置与一次性进程 ——

/// 一份独立配置，连同它的临时目录（目录随结构体存活）。
#[cfg(windows)]
pub struct StandaloneConfig {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

#[cfg(windows)]
impl StandaloneConfig {
    /// 维持全关的最小合法配置。
    pub fn minimal() -> Self {
        Self::with_sections("[control]\nenabled = false\n[memory]\nenabled = false\n")
    }

    /// control.enabled = true 的拒启配置（Windows 平台规则，规格 §7）。
    pub fn with_control_enabled() -> Self {
        Self::with_sections("[control]\nenabled = true\n[memory]\nenabled = false\n")
    }

    fn with_sections(sections: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            format!(
                "[store]\npath = \"{}\"\n{sections}",
                toml_path(&dir.path().join("history.db"))
            ),
        )
        .unwrap();
        Self { _dir: dir, path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// 起一次注定拒启的 daemon（独立隔离）：等它退出，确认没有成功，返回 stderr 全文。
#[cfg(windows)]
pub fn spawn_refused(config_path: &Path) -> String {
    let child = spawn(config_path, RuntimeEnv::unique(), Stdio::piped());
    let mut child = child;
    let status = child.wait().expect("等守护进程退出");
    let mut stderr = String::new();
    use std::io::Read;
    child
        .stderr
        .take()
        .expect("stderr 已接通")
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(
        status.code(),
        Some(1),
        "拒启的退出码是 1。stderr：\n{stderr}"
    );
    stderr
}

/// 跑一次 `resguard worker --role cpu`（第二步起是真实路径；`.output()` 的 stdin 一关即退），
/// 等它退出。返回 (退出码, stderr)。
#[cfg(windows)]
pub fn run_worker_to_exit() -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(["worker", "--role", "cpu"])
        .output()
        .expect("拉起 resguard worker");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}
