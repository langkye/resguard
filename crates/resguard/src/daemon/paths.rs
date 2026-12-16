//! 运行时目录与 socket 路径（规格 §5.1）：`$XDG_RUNTIME_DIR/resguard.sock`，回退 `/run/resguard.sock`。
//! 锁文件与 socket 同目录（定案 M3）。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub const SOCKET_NAME: &str = "resguard.sock";
pub const LOCK_NAME: &str = "resguard.lock";
/// 没有 `$XDG_RUNTIME_DIR`（通常是 root 起的系统实例）时的回退目录。
pub const FALLBACK_RUNTIME_DIR: &str = "/run";
/// 各用户运行时目录的上级目录：用来看别的运行时目录里有没有实例。
const USER_RUNTIME_PARENT: &str = "/run/user";

/// socket 与锁文件所在的目录。`$XDG_RUNTIME_DIR` 设了但为空，按没设处理。
pub fn runtime_dir(xdg_runtime_dir: Option<&OsStr>) -> PathBuf {
    match xdg_runtime_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(FALLBACK_RUNTIME_DIR),
    }
}

pub fn socket_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(SOCKET_NAME)
}

pub fn lock_path(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join(LOCK_NAME)
}

/// 客户端依次尝试的 socket：先用户运行时目录，再回退目录。
pub fn client_candidates(xdg_runtime_dir: Option<&OsStr>) -> Vec<PathBuf> {
    let user = xdg_runtime_dir
        .filter(|dir| !dir.is_empty())
        .map(|dir| PathBuf::from(dir).join(SOCKET_NAME));
    user.into_iter()
        .chain(Some(PathBuf::from(FALLBACK_RUNTIME_DIR).join(SOCKET_NAME)))
        .collect()
}

/// 本实例之外可能出现的 socket：回退目录里的，以及各用户运行时目录里的。
pub fn other_sockets(own_socket: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![PathBuf::from(FALLBACK_RUNTIME_DIR).join(SOCKET_NAME)];
    if let Ok(entries) = std::fs::read_dir(USER_RUNTIME_PARENT) {
        candidates.extend(
            entries
                .flatten()
                .map(|entry| entry.path().join(SOCKET_NAME)),
        );
    }
    candidates
        .into_iter()
        .filter(|path| path != own_socket)
        .collect()
}

/// 这些 socket 里正在监听的那些。连得上就是在监听；残留的 socket 文件连不上，不算。
pub fn listening(sockets: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    sockets
        .into_iter()
        .filter(|path| std::os::unix::net::UnixStream::connect(path).is_ok())
        .collect()
}

/// 别的运行时目录里正在运行的实例（定案 M3 第 3 点：只探测，不拒绝启动）。
pub fn foreign_instances(own_socket: &Path) -> Vec<PathBuf> {
    listening(other_sockets(own_socket))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_runtime_dir_wins_and_run_is_the_fallback() {
        assert_eq!(
            runtime_dir(Some(OsStr::new("/run/user/1000"))),
            PathBuf::from("/run/user/1000")
        );
        assert_eq!(runtime_dir(None), PathBuf::from("/run"));
        assert_eq!(
            socket_path(Path::new("/run/user/1000")),
            PathBuf::from("/run/user/1000/resguard.sock")
        );
        assert_eq!(
            lock_path(Path::new("/run")),
            PathBuf::from("/run/resguard.lock")
        );
    }

    #[test]
    fn an_empty_variable_counts_as_unset() {
        assert_eq!(runtime_dir(Some(OsStr::new(""))), PathBuf::from("/run"));
        assert_eq!(
            client_candidates(Some(OsStr::new(""))),
            vec![PathBuf::from("/run/resguard.sock")]
        );
    }

    #[test]
    fn clients_try_the_user_socket_before_the_system_one() {
        assert_eq!(
            client_candidates(Some(OsStr::new("/run/user/1000"))),
            vec![
                PathBuf::from("/run/user/1000/resguard.sock"),
                PathBuf::from("/run/resguard.sock")
            ]
        );
    }

    #[test]
    fn the_own_socket_is_never_a_foreign_instance() {
        let own = PathBuf::from("/run/resguard.sock");
        assert!(!other_sockets(&own).contains(&own));
        assert!(other_sockets(Path::new("/nowhere/resguard.sock")).contains(&own));
    }

    #[test]
    fn only_live_listeners_count_as_instances() {
        let dir = tempfile::tempdir().unwrap();
        let dead = dir.path().join("dead.sock");
        std::fs::write(&dead, "残留的 socket 文件").unwrap();
        let live = dir.path().join("live.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&live).unwrap();
        assert_eq!(
            listening([dead, live.clone(), dir.path().join("missing.sock")]),
            vec![live]
        );
    }
}
