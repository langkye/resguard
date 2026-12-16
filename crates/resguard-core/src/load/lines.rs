//! 把一个按行输出的输入端变成通道：读线程阻塞在读上，调用方用 `recv_timeout` / `try_recv` 取行。

use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{Receiver, Sender};

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Data(String),
    /// 输入端关闭或读出错。对子进程的 stdin 来说就是"父进程不在了"。
    Eof,
}

pub fn spawn_line_reader(input: impl Read + Send + 'static) -> Receiver<Line> {
    let (tx, rx): (Sender<Line>, Receiver<Line>) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(input);
        let mut text = String::new();
        loop {
            text.clear();
            let line = match reader.read_line(&mut text) {
                Ok(0) | Err(_) => break,
                Ok(_) => Line::Data(text.trim_end().to_string()),
            };
            if tx.send(line).is_err() {
                // 接收端已经不在：没有可通知的对象
                return;
            }
        }
        // 读到末尾或读出错，对调用方是一回事：输入端不会再有行了
        drop(tx.send(Line::Eof));
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(rx: &Receiver<Line>) -> Line {
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .expect("2 秒内应读到一行")
    }

    #[test]
    fn lines_are_delivered_trimmed_and_eof_is_signalled() {
        let rx = spawn_line_reader(std::io::Cursor::new("a\nbb\n\nccc"));
        assert_eq!(next(&rx), Line::Data("a".into()));
        assert_eq!(next(&rx), Line::Data("bb".into()));
        assert_eq!(next(&rx), Line::Data(String::new()));
        assert_eq!(
            next(&rx),
            Line::Data("ccc".into()),
            "没有换行结尾的最后一行也要交出来"
        );
        assert_eq!(next(&rx), Line::Eof);
    }

    struct Broken;

    impl std::io::Read for Broken {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("boom"))
        }
    }

    #[test]
    fn a_read_error_is_reported_as_eof() {
        let rx = spawn_line_reader(Broken);
        assert_eq!(next(&rx), Line::Eof);
    }
}
