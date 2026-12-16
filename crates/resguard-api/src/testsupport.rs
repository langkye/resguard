//! 测试夹具：在后台线程里起一个路由（单线程 tokio 运行时 + 回环端口），发一个请求，读回整个应答。

use std::io::BufReader;
use std::net::TcpStream;
use std::time::Duration;

use axum::Router;

use crate::http1;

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
