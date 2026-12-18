//! 单实例保护（定案 M3）：Unix 在运行时目录的锁文件上 flock；Windows 用命名互斥量（规格 §5）。
//! 拿不到锁说明已有实例在运行：放弃启动，不碰 socket 文件（Unix）或管道（Windows）。

use std::fmt;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::fs::{File, OpenOptions};
#[cfg(unix)]
use std::io;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;

use super::paths;

#[derive(Debug, PartialEq, Eq)]
pub enum LockError {
    /// 已有实例在运行。附它的 socket 路径；Windows 上附管道名。
    AlreadyRunning(PathBuf),
    Io(String),
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LockError::AlreadyRunning(path) => write!(
                f,
                "已有 ResGuard 实例在运行（{}），不重复启动",
                path.display()
            ),
            LockError::Io(message) => write!(f, "{message}"),
        }
    }
}

/// 持有锁的句柄。丢弃即释放锁；`socket_path()` 是之后应当绑定的路径（Unix=socket 文件、Windows=管道名）。
#[derive(Debug)]
pub struct InstanceLock {
    /// 只为持锁而活着：句柄不关，flock 就在，丢弃即释放。没有读它的地方，所以带下划线。
    #[cfg(unix)]
    _file: File,
    #[cfg(windows)]
    _handle: HandleBox,
    socket_path: PathBuf,
}

impl InstanceLock {
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }
}

/// 裸句柄的 RAII 收口：丢弃即 CloseHandle。
#[cfg(windows)]
struct HandleBox(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: 互斥量句柄不绑定线程，CloseHandle 可以在任何线程上调用。
#[cfg(windows)]
unsafe impl Send for HandleBox {}

#[cfg(windows)]
impl fmt::Debug for HandleBox {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 句柄值只是诊断信息：按整数打印，不解引用
        f.debug_struct("HandleBox")
            .field("handle", &(self.0 as usize))
            .finish()
    }
}

#[cfg(windows)]
impl Drop for HandleBox {
    fn drop(&mut self) {
        // SAFETY: 每个句柄只在这里关一次。
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

/// 拿锁并清场。失败时不碰 socket 文件。
#[cfg(unix)]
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

/// Windows：命名互斥量做单实例保护（规格 §5）。`Global\` 前缀统一会话命名空间——
/// 服务（会话 0，默认全局命名空间）与用户会话（默认会话内）不加前缀会互不可见、双实例并存。
/// 已核实：内核对象的 Global 前缀只需特权的是文件映射与符号链接，互斥量不需要。
#[cfg(windows)]
pub fn acquire_windows() -> Result<InstanceLock, LockError> {
    use windows_sys::Win32::Foundation::{GetLastError, WAIT_ABANDONED};
    use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};

    let base = paths::windows_only::runtime_base();
    let system = paths::windows_only::is_system_instance();
    let sid_part = if system {
        "system".to_owned()
    } else {
        paths::windows_only::own_sid().map_err(LockError::Io)?
    };
    let pipe = if system {
        std::path::PathBuf::from(paths::windows_only::system_pipe_name())
    } else {
        std::path::PathBuf::from(paths::windows_only::user_pipe_name().map_err(LockError::Io)?)
    };
    let mutex_name = wide(&format!("Global\\{base}-instance-{sid_part}"));
    // SAFETY: mutex_name 是本函数构造的以 NUL 结尾的宽字符串；句柄由 HandleBox 收口。
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    if handle.is_null() {
        return Err(LockError::Io(format!("CreateMutexW 失败：{}", unsafe {
            GetLastError()
        })));
    }
    // SAFETY: handle 是刚创建的互斥量句柄；0 超时 = 立即返回。
    let wait = unsafe { WaitForSingleObject(handle, 0) };
    if wait != 0 && wait != WAIT_ABANDONED {
        drop(HandleBox(handle));
        return Err(LockError::AlreadyRunning(pipe));
    }
    // WAIT_ABANDONED：持有者崩溃，内核已把所有权交给我们，视为获得（规格 §5）。
    Ok(InstanceLock {
        _handle: HandleBox(handle),
        socket_path: pipe,
    })
}

/// str → 以 NUL 结尾的宽字符串（CreateMutexW 的入参要 NUL 结尾）。
#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(all(test, unix))]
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

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::daemon::paths::{RUNTIME_BASE_ENV, RUNTIME_ENV_LOCK};

    /// 互斥量的所有权按线程算——同一个线程重入会成功，所以「第二个实例」要在另一个线程上拿。
    fn acquire_on_another_thread() -> Result<InstanceLock, LockError> {
        std::thread::spawn(acquire_windows)
            .join()
            .expect("拿锁的线程不该 panic")
    }

    #[test]
    fn the_mutex_is_exclusive_within_the_base_and_freed_on_drop() {
        // 进程内环境变量是全局的：与 paths.rs 的基名测试共用一把锁排队
        let _serialized = RUNTIME_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::set_var(
            RUNTIME_BASE_ENV,
            format!("resguard-test-lock-{}", std::process::id()),
        );
        let first = acquire_windows().unwrap();
        let again = acquire_on_another_thread().unwrap_err();
        match &again {
            LockError::AlreadyRunning(path) => {
                assert_eq!(path, first.socket_path(), "报告的是既有实例的管道名")
            }
            other => panic!("应为 AlreadyRunning，实际 {other:?}"),
        }
        drop(first);
        assert!(acquire_on_another_thread().is_ok(), "句柄关闭后可以再拿");
        std::env::remove_var(RUNTIME_BASE_ENV);
    }
}
