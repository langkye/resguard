//! 单实例保护（定案 M3）：先在运行时目录的锁文件上 flock，拿到锁之后才创建或清理 socket 文件。
//! 拿不到锁说明这个目录已有实例在运行：放弃启动，不碰 socket 文件。

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use super::paths;

#[derive(Debug, PartialEq, Eq)]
pub enum LockError {
    /// 这个目录里已有实例在运行。附它的 socket 路径。
    AlreadyRunning(PathBuf),
    Io(String),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::AlreadyRunning(path) => write!(
                f,
                "运行时目录里已有 ResGuard 实例在运行（{}），不重复启动",
                path.display()
            ),
            LockError::Io(message) => write!(f, "{message}"),
        }
    }
}

/// 持有锁的句柄。丢弃即释放锁；`socket_path()` 是之后应当绑定的路径。
#[derive(Debug)]
pub struct InstanceLock {
    /// 只为持锁而活着：句柄不关，flock 就在，丢弃即释放。没有读它的地方，所以带下划线。
    _file: File,
    socket_path: PathBuf,
}

impl InstanceLock {
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }
}

/// 拿锁并清场。失败时不碰 socket 文件。
pub fn acquire(runtime_dir: &Path) -> Result<InstanceLock, LockError> {
    let lock_path = paths::lock_path(runtime_dir);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| {
            LockError::Io(format!(
                "无法打开锁文件 {}：{e}（运行时目录由系统提供；macOS 上请设置 XDG_RUNTIME_DIR）",
                lock_path.display()
            ))
        })?;
    // SAFETY: 描述符是刚打开的有效文件；flock 只作用于它。
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::EWOULDBLOCK) => {
                Err(LockError::AlreadyRunning(paths::socket_path(runtime_dir)))
            }
            _ => Err(LockError::Io(format!(
                "无法加锁 {}：{error}",
                lock_path.display()
            ))),
        };
    }
    let socket_path = paths::socket_path(runtime_dir);
    // 拿到了锁却还有人在这个 socket 上监听：对方不守锁（例如旧版本留下的实例）。不接管，放弃启动。
    if paths::listening([socket_path.clone()]).len() == 1 {
        return Err(LockError::AlreadyRunning(socket_path));
    }
    // 没有人在听：残留的 socket 文件清掉，绑定的时候会重新创建
    std::fs::remove_file(&socket_path)
        .or_else(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(e)
            }
        })
        .map_err(|e| {
            LockError::Io(format!(
                "无法清理残留的 socket {}：{e}",
                socket_path.display()
            ))
        })?;
    Ok(InstanceLock {
        _file: file,
        socket_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「释放之后可以再拿」要等一等。同一进程里别的线程如果正处在 spawn 的 fork 与 exec 之间，
    /// 那个子进程此刻继承着刚丢弃的锁文件或监听套接字（exec 时才关）：flock 仍被占着，socket 仍连得上。
    /// 真实运行碰不上这个窗口：daemon 在启动之初、拉起任何子进程之前拿锁（Task 33）。
    /// 只对 `AlreadyRunning` 重试，别的错误照常立刻返回。
    fn acquire_once_released(dir: &Path) -> Result<InstanceLock, LockError> {
        let deadline = std::time::Instant::now() + RELEASE_WAIT;
        loop {
            let result = acquire(dir);
            if !matches!(result, Err(LockError::AlreadyRunning(_)))
                || std::time::Instant::now() >= deadline
            {
                return result;
            }
            std::thread::sleep(RELEASE_POLL);
        }
    }

    /// 等描述符真正释放的上限与间隔：继承窗口只是一次 spawn 的 fork→exec，通常几毫秒
    const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);
    const RELEASE_POLL: std::time::Duration = std::time::Duration::from_millis(5);

    #[test]
    fn a_stale_socket_file_is_removed_once_the_lock_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("resguard.sock"), b"stale").unwrap();
        let lock = acquire(dir.path()).unwrap();
        assert!(
            !lock.socket_path().exists(),
            "残留文件已清掉，等绑定的时候再建"
        );
        assert!(dir.path().join("resguard.lock").exists());
    }

    #[test]
    fn the_lock_is_exclusive_per_directory_and_freed_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let lock = acquire(dir.path()).unwrap();
        assert_eq!(
            acquire(dir.path()).unwrap_err(),
            LockError::AlreadyRunning(paths::socket_path(dir.path()))
        );
        drop(lock);
        assert!(
            acquire_once_released(dir.path()).is_ok(),
            "释放之后可以再拿"
        );
    }

    #[test]
    fn a_live_listener_that_does_not_hold_the_lock_blocks_startup_and_keeps_its_socket() {
        let dir = tempfile::tempdir().unwrap();
        let socket = paths::socket_path(dir.path());
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert_eq!(
            acquire(dir.path()).unwrap_err(),
            LockError::AlreadyRunning(socket.clone())
        );
        assert!(socket.exists(), "别人的 socket 文件不动");
        drop(listener);
        assert!(
            acquire_once_released(dir.path()).is_ok(),
            "监听者走了之后可以启动"
        );
    }

    #[test]
    fn a_missing_lock_directory_is_reported_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let error = acquire(&dir.path().join("nope")).unwrap_err();
        assert!(
            matches!(error, LockError::Io(_)),
            "不替用户新建目录：运行时目录应当由系统提供，实际 {error:?}"
        );
    }
}
