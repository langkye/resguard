//! 测试夹具：在后台线程里起一个路由（单线程 tokio 运行时 + 回环端口），发一个请求，读回整个应答。

use std::io::BufReader;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;

use crate::http1;
use crate::proto::{
    ApiError, Backend, CleanupBody, CleanupView, ControlPatch, ControlView, EventDto,
    HistoryPointDto, HttpPatch, HttpView, MemoryPatch, MemoryView, SchedulePatch, ScheduleView,
    StatusResponse,
};

/// 只会答状态的后端：给只读端点的路由层测试用（`/metrics` 的处理器只该问 `status()`）。
pub fn fixed_backend(status: StatusResponse) -> Arc<dyn Backend> {
    struct Fixed(StatusResponse);
    impl Backend for Fixed {
        fn status(&self) -> StatusResponse {
            self.0.clone()
        }
        fn info(&self) -> crate::info::RuntimeInfo {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
        fn history(
            &self,
            _: Option<i64>,
            _: Option<i64>,
        ) -> Result<Vec<HistoryPointDto>, ApiError> {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
        fn events(&self, _: Option<u32>) -> Result<Vec<EventDto>, ApiError> {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
        fn control(&self, _: &ControlPatch) -> Result<ControlView, ApiError> {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
        fn set_http(&self, _: &HttpPatch) -> Result<HttpView, ApiError> {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
        fn set_memory(&self, _: &MemoryPatch) -> Result<MemoryView, ApiError> {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
        fn set_schedule(&self, _: &SchedulePatch) -> Result<ScheduleView, ApiError> {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
        fn cleanup(&self, _: &CleanupBody) -> Result<CleanupView, ApiError> {
            unreachable!("fixed 后端只服务只读状态端点的测试")
        }
    }
    Arc::new(Fixed(status))
}

/// 起一个路由，发一个请求（`body` 为 `None` 时不带正文），读回整个应答。读超时 5 秒。
pub fn call(router: Router, method: &str, path: &str, body: Option<&str>) -> http1::Message {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    // tokio 不收阻塞模式的套接字：交给他之前先设成非阻塞
    listener.set_nonblocking(true).unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                axum::serve(tokio::net::TcpListener::from_std(listener).unwrap(), router)
                    .await
                    .unwrap();
            });
    });
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    http1::write_request(&mut stream, method, path, body).unwrap();
    http1::read_message(&mut BufReader::new(stream)).unwrap()
}
