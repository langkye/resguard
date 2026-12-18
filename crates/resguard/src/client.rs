//! API 客户端：CLI 与 TUI 都走它（架构说明 §1：HTTP 服务可以关，TUI 不依赖它）。
//! Unix 经 Unix socket，Windows 经命名管道（规格 §4）。每个请求新建一条连接、读完即关——
//! 服务端没有需要续用的连接状态。

use std::ffi::OsStr;
use std::fmt;
use std::io;
#[cfg(unix)]
use std::io::BufReader;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

use resguard_api::http1;
use resguard_api::info::RuntimeInfo;
use resguard_api::proto::*;

use crate::daemon::paths;

/// 单次请求的读写超时。守护进程卡住时，命令行不该跟着卡住。
const TIMEOUT: Duration = Duration::from_secs(5);
/// busy 重试每段等待的毫秒数（`WaitNamedPipeW` 的 nTimeOut）。
#[cfg(windows)]
const BUSY_WAIT_MS: u32 = 1000;

#[derive(Debug, PartialEq)]
pub enum ClientError {
    /// 没有可连的 socket/管道，或连不上。
    Connect(String),
    /// 连上了，但读写失败或超时。
    Io(String),
    /// 服务端的应答不是合法的 HTTP/1.1。
    Protocol(String),
    /// 服务端返回了 4xx / 5xx，附错误体。
    Api(ErrorBody),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Connect(message)
            | ClientError::Io(message)
            | ClientError::Protocol(message) => write!(f, "{message}"),
            ClientError::Api(body) => {
                if body.field.is_empty() {
                    write!(f, "{}", body.message)
                } else {
                    write!(f, "{}：{}", body.field, body.message)
                }
            }
        }
    }
}

impl std::error::Error for ClientError {}

#[derive(Debug)]
pub struct Client {
    path: PathBuf,
}

impl Client {
    /// Unix：按 `paths::client_candidates` 的顺序找在监听的 socket。
    #[cfg(unix)]
    pub fn connect(xdg_runtime_dir: Option<&OsStr>) -> Result<Client, ClientError> {
        Self::connect_any(&paths::client_candidates(xdg_runtime_dir))
    }

    /// Windows：先用户实例管道，再系统实例管道（规格 §4）。`xdg_runtime_dir` 是 Unix 参数，忽略。
    #[cfg(windows)]
    pub fn connect(xdg_runtime_dir: Option<&OsStr>) -> Result<Client, ClientError> {
        let _ = xdg_runtime_dir;
        Self::connect_any(&paths::windows_only::client_candidates())
    }

    /// Unix：连上 `candidates` 里第一个在监听的 socket。探测用的连接是先连一下再断开。
    #[cfg(unix)]
    pub fn connect_any(candidates: &[PathBuf]) -> Result<Client, ClientError> {
        candidates
            .iter()
            .find(|path| UnixStream::connect(path).is_ok())
            .map(|path| Client { path: path.clone() })
            .ok_or_else(|| {
                ClientError::Connect(format!(
                    "连不上守护进程（尝试过 {}）。守护进程没在运行？",
                    candidates
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join("、")
                ))
            })
    }

    /// Windows：连上 `candidates` 里第一个在监听的管道。探测语义对齐 unix connect：
    /// `ERROR_PIPE_BUSY` 也算在监听（忙＝正被别的客户端服务＝活着），只是此刻连不上。
    #[cfg(windows)]
    pub fn connect_any(candidates: &[PathBuf]) -> Result<Client, ClientError> {
        let found = pipe_runtime()?.block_on(async {
            let mut found = None;
            for path in candidates {
                if probe_listening(path).await {
                    found = Some(path.clone());
                    break;
                }
            }
            found
        });
        found.map(|path| Client { path }).ok_or_else(|| {
            ClientError::Connect(format!(
                "连不上守护进程（尝试过 {}）。守护进程没在运行？",
                candidates
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("、")
            ))
        })
    }

    #[cfg(unix)]
    pub fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<http1::Response, ClientError> {
        let mut stream = UnixStream::connect(&self.path)
            .map_err(|e| ClientError::Connect(format!("连不上 {}：{e}", self.path.display())))?;
        stream.set_read_timeout(Some(TIMEOUT)).map_err(io_error)?;
        stream.set_write_timeout(Some(TIMEOUT)).map_err(io_error)?;
        http1::write_request(&mut stream, method, path, body).map_err(io_error)?;
        http1::read_response(&mut BufReader::new(stream)).map_err(io_error)
    }

    /// Windows：管道上的一条同步请求（规格 §4）。短命单线程运行时 + 超时。
    /// 应答解析走 `take_response`，与 Unix 同一套解析规则。
    #[cfg(windows)]
    pub fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&str>,
    ) -> Result<http1::Response, ClientError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let runtime = pipe_runtime()?;
        runtime.block_on(async {
            let mut stream = match open_client(&self.path).await {
                Ok(stream) => stream,
                Err(error) => {
                    return Err(ClientError::Connect(format!(
                        "连不上 {}：{error}",
                        self.path.display()
                    )))
                }
            };
            let mut request_bytes = Vec::new();
            http1::write_request(&mut request_bytes, method, path, body).map_err(io_error)?;
            let answer = tokio::time::timeout(TIMEOUT, async {
                stream.write_all(&request_bytes).await.map_err(io_error)?;
                stream.flush().await.map_err(io_error)?;
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    if let Some(response) = http1::take_response(&mut buffer).map_err(io_error)? {
                        return Ok(response);
                    }
                    let n = stream.read(&mut chunk).await.map_err(io_error)?;
                    if n == 0 {
                        return Err(ClientError::Protocol("连接在应答完成前关闭".into()));
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                }
            })
            .await;
            match answer {
                Ok(result) => result,
                Err(_) => Err(ClientError::Io("应答超时".into())),
            }
        })
    }

    pub fn status(&self) -> Result<StatusResponse, ClientError> {
        self.get_json("/api/status")
    }

    /// 运行时信息（`GET /api/info`）。旧版守护进程没有这个端点：404 带着错误体回来，
    /// `ClientError::Api` 的 `code` 是 `not_found`，渲染端据此说明「版本过旧」。
    pub fn info(&self) -> Result<RuntimeInfo, ClientError> {
        self.get_json("/api/info")
    }

    pub fn history(
        &self,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
    ) -> Result<Vec<HistoryPointDto>, ClientError> {
        let query = [("from", from_ms), ("to", to_ms)]
            .into_iter()
            .filter_map(|(name, value)| value.map(|value| format!("{name}={value}")))
            .collect::<Vec<_>>()
            .join("&");
        let separator = if query.is_empty() { "" } else { "?" };
        self.get_json(&format!("/api/history{separator}{query}"))
    }

    pub fn events(&self, limit: Option<u32>) -> Result<Vec<EventDto>, ClientError> {
        match limit {
            Some(limit) => self.get_json(&format!("/api/events?limit={limit}")),
            None => self.get_json("/api/events"),
        }
    }

    pub fn control(&self, patch: &ControlPatch) -> Result<ControlView, ClientError> {
        self.send_json("PUT", "/api/control", patch)
    }

    pub fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError> {
        self.send_json("PUT", "/api/http", patch)
    }

    pub fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError> {
        self.send_json("PUT", "/api/memory", patch)
    }

    pub fn set_schedule(&self, patch: &SchedulePatch) -> Result<ScheduleView, ClientError> {
        self.send_json("PUT", "/api/schedule", patch)
    }

    pub fn cleanup(&self, body: &CleanupBody) -> Result<CleanupView, ClientError> {
        self.send_json("POST", "/api/cleanup", body)
    }

    fn get_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        decode(self.request("GET", path, None)?)
    }

    fn send_json<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: &impl serde::Serialize,
    ) -> Result<T, ClientError> {
        let text = serde_json::to_string(body)
            .map_err(|e| ClientError::Protocol(format!("请求体编码失败：{e}")))?;
        decode(self.request(method, path, Some(&text))?)
    }
}

/// 4xx / 5xx 变成错误体；其余按 `T` 解码。
fn decode<T: serde::de::DeserializeOwned>(response: http1::Response) -> Result<T, ClientError> {
    if response.status >= 400 {
        return match serde_json::from_slice::<ErrorBody>(&response.body) {
            Ok(body) => Err(ClientError::Api(body)),
            // 没有错误体的应答：把原文带上，不要把它当成一次成功的空应答
            Err(_) => Err(ClientError::Protocol(format!(
                "HTTP {}：{}",
                response.status,
                String::from_utf8_lossy(&response.body)
            ))),
        };
    }
    serde_json::from_slice(&response.body).map_err(|e| {
        ClientError::Protocol(format!(
            "HTTP {} 的应答不是预期的 JSON：{e}",
            response.status
        ))
    })
}

/// 编解码层的 `InvalidData`（不是 HTTP、分块）算协议错误；超时、断连算 IO 错误。
fn io_error(e: io::Error) -> ClientError {
    if e.kind() == io::ErrorKind::InvalidData {
        ClientError::Protocol(e.to_string())
    } else {
        ClientError::Io(e.to_string())
    }
}

/// Windows 命名管道客户端的短命单线程运行时：管道 API 要运行时上下文，而客户端调用面
/// 是同步的（CLI 主线程、测试线程）。`enable_all`：`request` 的超时要时间驱动，
/// 探测只要 IO 驱动，两处共用这一个。
#[cfg(windows)]
fn pipe_runtime() -> Result<tokio::runtime::Runtime, ClientError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| ClientError::Io(format!("建不了 tokio 运行时：{e}")))
}

/// 探测：管道此刻在不在监听。`ERROR_PIPE_BUSY` 也算在——服务端在 accept 之间只常备
/// 一个待连接实例，忙＝正被别的客户端服务＝活着（对齐 unix connect：连得上即在监听）。
#[cfg(windows)]
async fn probe_listening(path: &std::path::Path) -> bool {
    match tokio::net::windows::named_pipe::ClientOptions::new().open(path) {
        Ok(_probe) => true, // 探测句柄即弃，服务端按客户端断开处理
        Err(error) => {
            error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32)
        }
    }
}

/// 同步包装：客户端探测与守护进程启动段的 foreign-instance 探测共用这一条路径。
#[cfg(windows)]
pub(crate) fn pipe_is_listening(path: &std::path::Path) -> bool {
    match pipe_runtime() {
        Ok(runtime) => runtime.block_on(probe_listening(path)),
        Err(_) => false, // 建不了运行时＝探测不了＝按「连不上」算
    }
}

/// 打开管道客户端：busy 时按官方模式 `WaitNamedPipeW` 等服务端把待连接实例挂回来再试，
/// 到 `TIMEOUT` 仍 busy 才算连不上（unix 的 socket 有内核积压，同型代码没有这个窗口）。
#[cfg(windows)]
async fn open_client(
    path: &std::path::Path,
) -> io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

    let deadline = Instant::now() + TIMEOUT;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new().open(path) {
            Ok(client) => return Ok(client),
            Err(error)
                if error.raw_os_error()
                    == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32) =>
            {
                if Instant::now() >= deadline {
                    return Err(error);
                }
                // 阻塞调用，但专用短命运行时里没有别的任务可冻；返回值不看，
                // 等没等到下一轮 open 自会给出答案，整体由 deadline 兜底。
                // SAFETY: wide 是以 NUL 结尾的管道名，WaitNamedPipeW 只读它。
                unsafe { WaitNamedPipeW(wide.as_ptr(), BUSY_WAIT_MS) };
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::{BufReader, ErrorKind, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::Receiver;

    /// 假的守护进程：接受一个连接，读走请求，写回 `respond`。
    struct FakeServer {
        _dir: tempfile::TempDir,
        path: PathBuf,
        request: Receiver<http1::Request>,
    }

    impl FakeServer {
        fn start(respond: String) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("resguard.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let (tx, request) = std::sync::mpsc::channel();
            std::thread::spawn(move || loop {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let request = match http1::read_request(&mut reader) {
                    Ok(request) => request,
                    // 客户端找 socket 时先连一下再断开（connect_any 的探测）：这种连接上没有请求，等下一条
                    Err(e) if e.kind() == ErrorKind::UnexpectedEof => continue,
                    Err(e) => panic!("假服务端读不了请求：{e}"),
                };
                let _ = tx.send(request);
                let _ = stream.write_all(respond.as_bytes());
                return;
            });
            Self {
                _dir: dir,
                path,
                request,
            }
        }

        fn client(&self) -> Client {
            Client::connect_any(std::slice::from_ref(&self.path)).unwrap()
        }

        fn request(&self) -> http1::Request {
            self.request.recv_timeout(Duration::from_secs(5)).unwrap()
        }
    }

    fn answer(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn schedule_put_sends_only_the_switch_and_decodes_the_view() {
        let expected = ScheduleView {
            enabled: false,
            trigger: "every 2h".into(),
            ..Default::default()
        };
        let server =
            FakeServer::start(answer("200 OK", &serde_json::to_string(&expected).unwrap()));
        assert_eq!(
            server
                .client()
                .set_schedule(&SchedulePatch {
                    enabled: Patch::Set(Some(false))
                })
                .unwrap(),
            expected
        );
        assert_eq!(
            server.request(),
            http1::Request {
                method: "PUT".into(),
                path: "/api/schedule".into(),
                body: r#"{"enabled":false}"#.into()
            }
        );
    }

    #[test]
    fn a_put_sends_json_and_decodes_the_view() {
        let server = FakeServer::start(answer(
            "200 OK",
            r#"{"enabled":false,"listen":"127.0.0.1:7788","listening":false,"overridden":true}"#,
        ));
        let view = server
            .client()
            .set_http(&HttpPatch {
                enabled: Patch::Set(Some(false)),
            })
            .unwrap();
        assert_eq!(
            view,
            HttpView {
                enabled: false,
                listen: "127.0.0.1:7788".into(),
                listening: false,
                overridden: true
            }
        );
        assert_eq!(
            server.request(),
            http1::Request {
                method: "PUT".into(),
                path: "/api/http".into(),
                body: r#"{"enabled":false}"#.into()
            }
        );
    }

    #[test]
    fn a_memory_put_sends_json_and_decodes_the_view() {
        let server = FakeServer::start(answer(
            "200 OK",
            r#"{"enabled":false,"target_percent":40.0,"deadband_percent":3.0,"safety_floor_percent":12.0,"phase":"normal","held_bytes":0,"held_target_bytes":0,"holder_alive":false,"holder_pid":null,"suspended":false}"#,
        ));
        let view = server
            .client()
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(Some(false)),
                target_percent: Patch::Keep,
            })
            .unwrap();
        assert!(!view.enabled);
        assert_eq!(
            server.request(),
            http1::Request {
                method: "PUT".into(),
                path: "/api/memory".into(),
                body: r#"{"enabled":false}"#.into()
            }
        );
    }

    #[test]
    fn an_error_status_comes_back_as_the_error_body() {
        let server = FakeServer::start(answer(
            "400 Bad Request",
            r#"{"code":"invalid_request","message":"必须在 1–99 之间","field":"control.target_cpu"}"#,
        ));
        let error = server
            .client()
            .control(&ControlPatch::default())
            .unwrap_err();
        assert_eq!(
            error,
            ClientError::Api(ErrorBody {
                code: "invalid_request".into(),
                message: "必须在 1–99 之间".into(),
                field: "control.target_cpu".into()
            })
        );
    }

    #[test]
    fn queries_and_bodies_follow_the_api_shapes() {
        let server = FakeServer::start(answer("200 OK", "[]"));
        assert_eq!(
            server.client().history(Some(1_000), None).unwrap(),
            Vec::new()
        );
        assert_eq!(server.request().path, "/api/history?from=1000");

        let server = FakeServer::start(answer("200 OK", "[]"));
        assert_eq!(server.client().events(None).unwrap(), Vec::new());
        assert_eq!(
            server.request(),
            http1::Request {
                method: "GET".into(),
                path: "/api/events".into(),
                body: String::new()
            }
        );

        let server = FakeServer::start(answer(
            "200 OK",
            r#"{"older_than_days":7,"samples_1m":0,"events":0}"#,
        ));
        server.client().cleanup(&CleanupBody::default()).unwrap();
        assert_eq!(
            server.request().body,
            "{}",
            "不带参数的清理：请求体是空对象"
        );
    }

    #[test]
    fn info_gets_the_runtime_info_and_a_404_keeps_the_error_body() {
        // 新版守护进程：应答按 RuntimeInfo 解码
        let mut expected = RuntimeInfo::default();
        expected.instance.pid = 7;
        let server =
            FakeServer::start(answer("200 OK", &serde_json::to_string(&expected).unwrap()));
        assert_eq!(server.client().info().unwrap().instance.pid, 7);
        assert_eq!(server.request().path, "/api/info");
        // 旧版守护进程：404 带错误体 → ClientError::Api，code 是 not_found（渲染端据此说「版本过旧」）
        let server = FakeServer::start(answer(
            "404 Not Found",
            r#"{"code":"not_found","message":"没有这个路径"}"#,
        ));
        assert_eq!(
            server.client().info().unwrap_err(),
            ClientError::Api(ErrorBody {
                code: "not_found".into(),
                message: "没有这个路径".into(),
                field: String::new()
            })
        );
    }

    #[test]
    fn no_listener_is_a_connect_error_that_lists_the_candidates() {
        let error = Client::connect_any(&[
            PathBuf::from("/nonexistent/a.sock"),
            PathBuf::from("/nonexistent/b.sock"),
        ])
        .unwrap_err();
        assert_eq!(error, ClientError::Connect("连不上守护进程（尝试过 /nonexistent/a.sock、/nonexistent/b.sock）。守护进程没在运行？".into()));
    }

    #[test]
    fn a_garbage_answer_is_a_protocol_error() {
        let server = FakeServer::start("才不是 HTTP\r\n\r\n".to_string());
        assert_eq!(
            server.client().status(),
            Err(ClientError::Protocol(
                "不是 HTTP 状态行：才不是 HTTP".into()
            ))
        );
    }
}
