//! 孤儿保护（架构说明 §5）：Linux 用 PR_SET_PDEATHSIG，macOS 用 kqueue 监听父进程。两者都有心跳兜底。

/// Linux：在 fork 之后、exec 之前调用。拉起它的线程消失时，内核向本进程发 SIGKILL。
#[cfg(target_os = "linux")]
pub fn set_pdeathsig() -> std::io::Result<()> {
    // SAFETY: prctl(PR_SET_PDEATHSIG) 只作用于调用进程。
    let rc = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Linux：交给 `Command::pre_exec` 的钩子。
#[cfg(target_os = "linux")]
pub fn pre_exec_pdeathsig() -> impl FnMut() -> std::io::Result<()> + Send + Sync + 'static {
    || set_pdeathsig()
}

/// macOS：阻塞到 `pid` 指向的进程退出。
#[cfg(target_os = "macos")]
pub fn wait_for_exit(pid: u32) -> std::io::Result<()> {
    // SAFETY: kqueue 失败时返回 -1，不持有资源。
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut event: libc::kevent = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法的初值
    event.ident = pid as libc::uintptr_t;
    event.filter = libc::EVFILT_PROC;
    event.flags = libc::EV_ADD | libc::EV_ENABLE;
    event.fflags = libc::NOTE_EXIT;
    let mut triggered: libc::kevent = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法的初值
                                                                     // SAFETY: queue 有效；event / triggered 的数量与调用参数一致；不设超时。
    let count = unsafe { libc::kevent(queue, &event, 1, &mut triggered, 1, std::ptr::null()) };
    // SAFETY: 关闭上面打开的 kqueue。
    unsafe { libc::close(queue) };
    if count == 1 {
        Ok(())
    } else {
        Err(std::io::Error::other("kqueue 没有等到被监听的进程退出"))
    }
}

/// macOS：在子进程内调用。起一个线程阻塞在 kqueue 上，父进程一退出就结束本进程。
#[cfg(target_os = "macos")]
pub fn watch_parent_exit(parent_pid: u32) -> std::io::Result<()> {
    // 先确认能建 kqueue：失败在这里报出来，而不是在后台线程里悄悄没了
    // SAFETY: 失败时返回 -1。
    let queue = unsafe { libc::kqueue() };
    if queue < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: 关闭刚打开的 kqueue。
    unsafe { libc::close(queue) };
    std::thread::spawn(move || {
        if let Err(e) = wait_for_exit(parent_pid) {
            eprintln!("resguard: 监听父进程失败：{e}");
        }
        // 等待失败时同样退出：心跳兜底会得出同一个结论，这里只是不留下无人看管的 worker
        std::process::exit(0);
    });
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_death_signal_is_armed_for_sigkill() {
        set_pdeathsig().unwrap();
        let mut signal: libc::c_int = 0;
        // SAFETY: prctl(PR_GET_PDEATHSIG) 把结果写进传入的 int。
        let rc = unsafe { libc::prctl(libc::PR_GET_PDEATHSIG, &mut signal as *mut libc::c_int) };
        assert_eq!(rc, 0);
        assert_eq!(signal, libc::SIGKILL);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn the_watcher_returns_when_the_watched_process_exits() {
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let watched_pid = child.id();
        let watcher = std::thread::spawn(move || wait_for_exit(watched_pid));
        std::thread::sleep(std::time::Duration::from_millis(100));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(watcher.join().unwrap().is_ok());
    }
}
