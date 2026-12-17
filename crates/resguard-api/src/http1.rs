//! 极简 HTTP/1.1 编解码：一个请求、一个应答，`Connection: close`。服务端是 axum；这里是客户端一侧
//! （写请求、读应答）和测试里的假服务端一侧（读请求、写应答）。不分块、不压缩、不续用连接。

use std::io::{self, BufRead, Read, Write};

/// 正文上限：异常的对端不能把本进程的内存撑爆。
pub const MAX_BODY_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// 一个完整的应答：状态码、响应头与正文。给要看响应头的调用方（网页的测试）。
#[derive(Debug, PartialEq, Eq)]
pub struct Message {
    pub status: u16,
    /// 响应头的名字已转成小写，值已去掉首尾空白。
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Message {
    /// 第一个叫 `name` 的响应头的值。`name` 不分大小写。
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// `body` 为 `None` 时不带正文，也不带 `Content-Type`。
pub fn write_request(
    writer: &mut impl Write,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> io::Result<()> {
    let text = body.unwrap_or("");
    let content_type = if body.is_some() {
        "Content-Type: application/json\r\n"
    } else {
        ""
    };
    write!(writer, "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{content_type}Content-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len())
}

pub fn read_request(reader: &mut impl BufRead) -> io::Result<Request> {
    let head = read_head(&mut *reader)?;
    let body = read_body(&mut *reader, &head)?;
    let mut parts = head.start.split(' ');
    let (method, path) = match (parts.next(), parts.next(), parts.next()) {
        (Some(method), Some(path), Some("HTTP/1.1" | "HTTP/1.0")) => {
            (method.to_string(), path.to_string())
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("不是 HTTP 请求行：{}", head.start),
            ))
        }
    };
    Ok(Request {
        method,
        path,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

pub fn read_message(reader: &mut impl BufRead) -> io::Result<Message> {
    let head = read_head(&mut *reader)?;
    let status = parse_status(&head.start)?;
    let body = read_body(&mut *reader, &head)?;
    Ok(Message {
        status,
        headers: head.headers,
        body,
    })
}

pub fn read_response(reader: &mut impl BufRead) -> io::Result<Response> {
    let message = read_message(reader)?;
    Ok(Response {
        status: message.status,
        body: message.body,
    })
}

/// 从缓冲里取一条完整应答，已消费的字节从 buffer 移除。`Ok(None)` = 还不完整，需要更多字节。
/// 与 `read_response` 同一套解析规则（内部 read_head/read_body 直接复用，跑在 Cursor 上）。
/// 起始行/响应头读到一半是 EOF 类错误，在这里视为不完整；残缺（语法坏）仍是错误。
/// 带 Content-Length 的应答若正文字节数不足声明值同样视为不完整（read_body 对短正文不报错，
/// 得靠声明值核账）——给 Windows 管道客户端的读循环用（规格 §4）。
pub fn take_response(buffer: &mut Vec<u8>) -> io::Result<Option<Response>> {
    let mut cursor = io::Cursor::new(&buffer[..]);
    match read_message(&mut cursor) {
        Ok(message) => {
            let declared = message
                .headers
                .iter()
                .find(|(name, _)| name == "content-length")
                .and_then(|(_, value)| value.parse::<u64>().ok());
            if declared.is_some_and(|length| (message.body.len() as u64) < length) {
                return Ok(None);
            }
            let consumed = cursor.position() as usize;
            buffer.drain(..consumed);
            Ok(Some(Response {
                status: message.status,
                body: message.body,
            }))
        }
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error),
    }
}

/// 测试里的假服务端用：写一个 JSON 应答。
pub fn write_response(writer: &mut impl Write, status: u16, body: &[u8]) -> io::Result<()> {
    write!(writer, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
    writer.write_all(body)
}

/// 状态行 `HTTP/1.1 200 OK` 的第二段。
fn parse_status(start: &str) -> io::Result<u16> {
    start
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("不是 HTTP 状态行：{start}"),
            )
        })
}

/// 起始行与响应头（名字小写、值已修剪）。
struct Head {
    start: String,
    headers: Vec<(String, String)>,
}

impl Head {
    fn content_length(&self) -> Option<u64> {
        self.headers
            .iter()
            .find(|(name, _)| name == "content-length")
            .and_then(|(_, value)| value.parse().ok())
    }
}

fn read_head(reader: &mut impl BufRead) -> io::Result<Head> {
    let mut start = String::new();
    reader.read_line(&mut start)?;
    // 读到内容但没有行尾：对端中途断了
    if !start.ends_with('\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "对端没有发完整的起始行",
        ));
    }
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" {
            return Ok(Head {
                start: start.trim_end().to_string(),
                headers,
            });
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "不支持分块传输（chunked）",
            ));
        }
        headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
    }
}

/// 有 `Content-Length` 就读那么多；没有就读到对端关闭为止（`Connection: close`）。都受 `MAX_BODY_BYTES` 约束。
fn read_body(reader: &mut impl Read, head: &Head) -> io::Result<Vec<u8>> {
    let limit = match head.content_length() {
        Some(length) if length > MAX_BODY_BYTES => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("正文过大：{length} 字节"),
            ))
        }
        Some(length) => length,
        None => MAX_BODY_BYTES,
    };
    let mut body = Vec::new();
    (&mut *reader).take(limit).read_to_end(&mut body)?;
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `head` 是完整的起始行与响应头，以空行（`\r\n\r\n`）结尾；后面直接跟正文。
    fn message(head: &str, body: &str) -> Vec<u8> {
        format!("{head}{body}").into_bytes()
    }

    #[test]
    fn a_request_is_one_http11_message() {
        let mut bytes = Vec::new();
        write_request(
            &mut bytes,
            "PUT",
            "/api/control",
            Some(r#"{"target_cpu":45}"#),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            "PUT /api/control HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 17\r\nConnection: close\r\n\r\n{\"target_cpu\":45}"
        );
        let mut bytes = Vec::new();
        write_request(&mut bytes, "POST", "/api/cleanup", None).unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), "POST /api/cleanup HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }

    #[test]
    fn a_request_round_trips() {
        let mut bytes = Vec::new();
        write_request(&mut bytes, "PUT", "/api/http", Some(r#"{"enabled":false}"#)).unwrap();
        assert_eq!(
            read_request(&mut bytes.as_slice()).unwrap(),
            Request {
                method: "PUT".into(),
                path: "/api/http".into(),
                body: r#"{"enabled":false}"#.into()
            }
        );
    }

    #[test]
    fn a_response_is_read_by_content_length() {
        let bytes = message(
            "HTTP/1.1 200 OK\r\nContent-Length: 17\r\n\r\n",
            r#"{"enabled":false}"#,
        );
        assert_eq!(
            read_response(&mut bytes.as_slice()).unwrap(),
            Response {
                status: 200,
                body: br#"{"enabled":false}"#.to_vec()
            }
        );
    }

    #[test]
    fn a_response_without_content_length_is_read_to_the_end() {
        let bytes = message("HTTP/1.1 200 OK\r\n\r\n", "hello");
        assert_eq!(
            read_response(&mut bytes.as_slice()).unwrap(),
            Response {
                status: 200,
                body: b"hello".to_vec()
            }
        );
    }

    #[test]
    fn a_message_keeps_the_headers() {
        let bytes = message("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nX-Content-Type-Options: nosniff\r\nContent-Length: 2\r\n\r\n", "ok");
        let read = read_message(&mut bytes.as_slice()).unwrap();
        assert_eq!((read.status, read.body.clone()), (200, b"ok".to_vec()));
        // 名字一律小写、值去掉首尾空白；查的时候不分大小写
        assert_eq!(read.header("content-type"), Some("text/html"));
        assert_eq!(read.header("Content-Type"), Some("text/html"));
        assert_eq!(read.header("cache-control"), None);
    }

    #[test]
    fn a_chunked_response_is_rejected_instead_of_misread() {
        let bytes = message(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            "5\r\nhello\r\n0\r\n\r\n",
        );
        assert!(read_response(&mut bytes.as_slice())
            .unwrap_err()
            .to_string()
            .contains("分块"));
    }

    #[test]
    fn a_truncated_or_empty_answer_is_an_error_not_an_empty_success() {
        let mut truncated: &[u8] = b"HTTP/1.1 200 O";
        assert!(read_response(&mut truncated).is_err());
        let mut empty: &[u8] = b"";
        assert!(read_response(&mut empty).is_err());
    }

    #[test]
    fn a_written_response_round_trips() {
        let mut bytes = Vec::new();
        write_response(&mut bytes, 503, br#"{"code":"store_unavailable"}"#).unwrap();
        assert_eq!(
            read_response(&mut bytes.as_slice()).unwrap(),
            Response {
                status: 503,
                body: br#"{"code":"store_unavailable"}"#.to_vec()
            }
        );
    }

    #[test]
    fn a_buffered_response_is_taken_when_complete() {
        let mut buffer = message("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n", "hi");
        let taken = take_response(&mut buffer).unwrap().unwrap();
        assert_eq!(taken.status, 200);
        assert_eq!(taken.body, b"hi");
        assert!(buffer.is_empty(), "已消费的字节要移除");
    }

    #[test]
    fn an_incomplete_buffered_response_asks_for_more() {
        let full = message("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n", "hi");
        let mut buffer = full[..full.len() - 1].to_vec();
        assert!(
            take_response(&mut buffer).unwrap().is_none(),
            "差一个字节：不完整"
        );
        buffer.extend_from_slice(&full[full.len() - 1..]);
        assert!(take_response(&mut buffer).unwrap().is_some());
    }

    #[test]
    fn a_garbage_buffered_response_is_an_error_not_a_wait() {
        let mut buffer = b"not http at all\r\n\r\n".to_vec();
        assert!(
            take_response(&mut buffer).is_err(),
            "语法坏是错误，不是等待"
        );
    }
}
