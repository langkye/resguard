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

/// 拿锁之前建好运行时目录的末级（规格「开发环境零配置直启」；已裁定 daemon 自动创建末级，权限 0700）。
/// `create` 为假（`$XDG_RUNTIME_DIR` 没设，回退 `/run`）时什么都不做：/run 由系统提供。
/// 只建末级、不递归：父目录不存在就报错，不替用户造目录树；已存在的目录不动、不收紧权限。
pub fn ensure_runtime_dir(runtime_dir: &Path, create: bool) -> Result<(), String> {
    if !create || runtime_dir.is_dir() {
        return Ok(());
    }
    #[cfg(unix)]
    let mut builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let mut builder = std::fs::DirBuilder::new();
    match builder.create(runtime_dir) {
        Ok(()) => Ok(()),
        // 并发下别人刚好建了：等同已存在
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(format!(
            "无法创建运行时目录 {}：{error}（只建末级这一层，更上层请先存在；正式部署的目录由 systemd 提供）",
            runtime_dir.display()
        )),
    }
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
    fn the_last_level_of_the_runtime_dir_is_created_private_and_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        ensure_runtime_dir(&run, true).unwrap();
        assert!(run.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&run).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "运行时目录只给主人用");
        }
        // 已存在时是幂等成功
        ensure_runtime_dir(&run, true).unwrap();
    }

    #[test]
    fn only_the_last_level_is_created_missing_parents_are_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("missing/run");
        let error = ensure_runtime_dir(&run, true).unwrap_err();
        assert!(error.contains("无法创建运行时目录"), "{error}");
        assert!(
            !dir.path().join("missing").exists(),
            "不替用户新建上层目录"
        );
    }

    #[test]
    fn the_fallback_directory_is_never_created_by_us() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        ensure_runtime_dir(&run, false).unwrap();
        assert!(
            !run.exists(),
            "回退目录（生产上是 /run）由系统提供，daemon 不创建"
        );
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
