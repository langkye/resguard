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
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = std::fs::DirBuilder::new();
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
#[cfg(unix)]
pub fn listening(sockets: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    sockets
        .into_iter()
        .filter(|path| std::os::unix::net::UnixStream::connect(path).is_ok())
        .collect()
}

/// 别的运行时目录里正在运行的实例（定案 M3 第 3 点：只探测，不拒绝启动）。
#[cfg(unix)]
pub fn foreign_instances(own_socket: &Path) -> Vec<PathBuf> {
    listening(other_sockets(own_socket))
}

/// 测试隔离的基名覆盖（规格 §5；对齐 Unix 的 XDG_RUNTIME_DIR 注入模式）。
pub const RUNTIME_BASE_ENV: &str = "RESGUARD_RUNTIME_BASE";
/// 管道/互斥量对象的默认基名。
pub const DEFAULT_RUNTIME_BASE: &str = "resguard";
/// LocalSystem 的 SID（系统实例判定，规格 §5）。
#[cfg(windows)]
const LOCAL_SYSTEM_SID: &str = "S-1-5-18";

#[cfg(windows)]
pub mod windows_only {
    //! Windows 的「运行时位置」：命名管道命名与探测（规格 §4/§5）。
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{DEFAULT_RUNTIME_BASE, LOCAL_SYSTEM_SID, RUNTIME_BASE_ENV};

    /// 对象基名：`RESGUARD_RUNTIME_BASE` 覆盖，默认 `resguard`。
    pub fn runtime_base() -> String {
        std::env::var(RUNTIME_BASE_ENV)
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_RUNTIME_BASE.to_owned())
    }

    /// 本进程令牌里的用户 SID 字符串（`S-1-5-21-…-1001`）。
    pub fn own_sid() -> Result<String, String> {
        // SAFETY: GetCurrentProcess() 是伪句柄；token 由本函数收口（见下 CloseHandle）。
        let token: HANDLE = unsafe {
            let mut handle = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) == 0 {
                return Err("OpenProcessToken 失败".into());
            }
            handle
        };
        let result = unsafe { sid_from_token(token) };
        // SAFETY: token 是上面 OpenProcessToken 成功给出的有效句柄。
        unsafe { CloseHandle(token) };
        result
    }

    /// SAFETY: `token` 是以 TOKEN_QUERY 打开的有效进程令牌。
    unsafe fn sid_from_token(token: HANDLE) -> Result<String, String> {
        let mut len = 0u32;
        // 第一次调用拿所需长度（必然「失败」）
        // SAFETY: token 是有效令牌；本次调用只查询所需缓冲长度。
        let _ = unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len) };
        let mut buffer = vec![0u8; len as usize];
        // SAFETY: buffer 按 GetTokenInformation 报告的长度分配。
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr() as *mut _,
                len,
                &mut len,
            )
        } == 0
        {
            return Err("GetTokenInformation(TokenUser) 失败".into());
        }
        let user = buffer.as_ptr() as *const TOKEN_USER;
        let mut string: windows_sys::core::PWSTR = std::ptr::null_mut();
        // SAFETY: Sid 来自刚查询的 TOKEN_USER；string 由 LocalFree 释放。
        if unsafe { ConvertSidToStringSidW((*user).User.Sid, &mut string) } == 0 {
            return Err("ConvertSidToStringSidW 失败".into());
        }
        let mut end = 0usize;
        // SAFETY: string 指向 ConvertSidToStringSidW 给出的 NUL 结尾 UTF-16 串。
        unsafe {
            while *string.add(end) != 0 {
                end += 1;
            }
        }
        let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(string, end) })
            .map_err(|e| format!("SID 不是合法 UTF-16：{e}"));
        // SAFETY: string 由 ConvertSidToStringSidW 分配，用 LocalFree 归还。
        unsafe { LocalFree(string as _) };
        sid
    }

    /// 系统实例判定：本进程令牌是 LocalSystem（规格 §5）。查询失败按用户实例（保守）。
    pub fn is_system_instance() -> bool {
        own_sid()
            .map(|sid| sid == LOCAL_SYSTEM_SID)
            .unwrap_or(false)
    }

    pub fn system_pipe_name() -> String {
        format!("\\\\.\\pipe\\{}", runtime_base())
    }

    pub fn user_pipe_name() -> Result<String, String> {
        Ok(format!("\\\\.\\pipe\\{}-{}", runtime_base(), own_sid()?))
    }

    /// 客户端候选：先用户实例管道，再系统实例管道（对齐 Unix client_candidates 语义）。
    pub fn client_candidates() -> Vec<PathBuf> {
        let user = user_pipe_name().ok().map(PathBuf::from);
        user.into_iter()
            .chain(std::iter::once(PathBuf::from(system_pipe_name())))
            .collect()
    }

    /// 本产品管道的名称形状：系统管道精确名（`\\.\pipe\<base>`），
    /// 或用户管道形状（`\\.\pipe\<base>-S-<SID>`）。形状不符一律不算本产品实例——
    /// 第三方软件也会用同样的字样建自己的管道（真机见过 `resguard\<GUID>` 命名空间里
    /// 4 条可连通的第三方管道，旧的前缀匹配把它们误报成「另外还有实例」）。
    /// 按字符串逐字节比较（大小写敏感）：`resguard-s-…`（小写 s）不是我们的形状。
    pub fn is_resguard_pipe_name(name: &str) -> bool {
        let system = system_pipe_name();
        name == system || name.starts_with(&format!("{system}-S-"))
    }

    /// `\\.\pipe\` 目录里本产品形状的其他管道（对齐 other_sockets 的探测语义）。
    /// 名单形状由 [`is_resguard_pipe_name`] 判定，不再用裸基名前缀。
    pub fn other_pipes(own: &std::path::Path) -> Vec<PathBuf> {
        std::fs::read_dir("\\\\.\\pipe\\")
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| is_resguard_pipe_name(&path.to_string_lossy()))
                    .filter(|path| path != own)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 管道此刻可不可连（客户端同一条探测路径：`client::pipe_is_listening`，busy 也算在监听）。
    /// 名单里有、但连不上的管道（实例已退出）不算「在运行」。
    pub fn pipe_is_listening(path: &std::path::Path) -> bool {
        crate::client::pipe_is_listening(path)
    }
}

#[cfg(all(test, unix))]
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
        assert!(!dir.path().join("missing").exists(), "不替用户新建上层目录");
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

/// Windows 单测的进程级串行锁：`RESGUARD_RUNTIME_BASE` 是进程全局的，
/// 读写它的测试都先拿这把锁，避免并发下读到别的测试设的基名（lock.rs 共用）。
#[cfg(all(test, windows))]
pub(crate) static RUNTIME_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, windows))]
mod windows_tests {
    use super::windows_only;
    use super::{DEFAULT_RUNTIME_BASE, RUNTIME_BASE_ENV, RUNTIME_ENV_LOCK};

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        RUNTIME_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn the_base_name_follows_the_override_env() {
        let _serialized = env_lock();
        std::env::set_var(RUNTIME_BASE_ENV, "resguard-test");
        assert_eq!(windows_only::runtime_base(), "resguard-test");
        std::env::remove_var(RUNTIME_BASE_ENV);
        assert_eq!(windows_only::runtime_base(), DEFAULT_RUNTIME_BASE);
    }

    #[test]
    fn pipe_names_fit_the_256_char_limit() {
        let _serialized = env_lock();
        // 期望值从当前基名算：不写死 `resguard`（别的测试可能正覆盖着基名）
        let base = windows_only::runtime_base();
        let system = windows_only::system_pipe_name();
        assert_eq!(system, format!("\\\\.\\pipe\\{base}"));
        if let Ok(user) = windows_only::user_pipe_name() {
            assert!(user.len() <= 256, "管道名上限 256（规格 §4）：{user}");
            // 按字符串比前缀：`Path::starts_with` 是按路径分量比较的，这里不适用。
            // 用户管道 = 系统管道 + `-` + SID（`resguard-<SID>`），系统管道与 SID 之间有分隔符
            assert!(
                user.strip_prefix(&system)
                    .is_some_and(|rest| rest.starts_with('-')),
                "用户管道是系统管道加 `-SID`：{user}"
            );
        }
    }

    #[test]
    fn sid_query_gives_an_s_1_5_shape() {
        let sid = windows_only::own_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
    }

    #[test]
    fn candidates_put_the_user_pipe_first() {
        let _serialized = env_lock();
        let candidates = windows_only::client_candidates();
        if let [user, system] = &candidates[..] {
            assert_ne!(user, system, "用户管道带 SID 后缀");
            assert_eq!(system, &windows_only::system_pipe_name());
        }
    }

    // 真机 2026-12-24 实测的管道名：前两组真名来自 `\\.\pipe\` 目录枚举与进程对照。
    // 本测试把基名钉回默认值再断言，名字按任务给的字面写。
    #[test]
    fn only_the_system_pipe_exact_name_and_sid_shaped_user_pipes_are_ours() {
        let _serialized = env_lock();
        std::env::set_var(RUNTIME_BASE_ENV, "resguard");
        // 真例：系统管道精确名；用户管道形状（base-S-<SID>）
        assert!(windows_only::is_resguard_pipe_name("\\\\.\\pipe\\resguard"));
        assert!(windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard-S-1-5-21-3683620172-3543141806-2817660142-1003"
        ));
        // 假例：第三方同名命名空间的 4 条真名（`resguard\<GUID>` 形状，可连通但不是我们的）
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard\\C01BC476-A852-4dfd-B33F-E308F3497BF4\\1"
        ));
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard\\C01BC476-A852-4dfd-B33F-E308F3497BF4\\3"
        ));
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard\\00781D6E-0417-44d2-8082-9257B2CA9E0A"
        ));
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard\\A81FA0C8-FC78-41D6-89D1-4AE8D6B47686"
        ));
        // 假例：同字样但形状不对——非 SID 后缀、无分隔连写、小写 s（大小写敏感）
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard-Foo"
        ));
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard00781D6E"
        ));
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\resguard-s-1-2-3"
        ));
        std::env::remove_var(RUNTIME_BASE_ENV);
    }

    #[test]
    fn names_mentioning_resguard_with_a_different_prefix_stay_outside() {
        let _serialized = env_lock();
        std::env::set_var(RUNTIME_BASE_ENV, "resguard");
        // 真机同日实测：这两条含 resguard 字样但前缀不同，扫描本来就不计入；
        // 形状判定按字面逐字节比较，继续保持不计入。
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\ReconditionPiperesguard"
        ));
        assert!(!windows_only::is_resguard_pipe_name(
            "\\\\.\\pipe\\A262AD1E-C7E0-42C3-8A20-E532F767EEEE_slrc_plugin_manager_personal_resguard"
        ));
        std::env::remove_var(RUNTIME_BASE_ENV);
    }
}
