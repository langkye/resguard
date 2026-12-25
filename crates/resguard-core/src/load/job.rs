//! Windows 孤儿保护（架构说明 §5 的 Windows 对应物）：Job Object + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`。
//!
//! daemon 把自己并入 job；此后 `CreateProcess` 拉起的子进程自动继承成员资格（MS Learn《Job Objects》）。
//! daemon 无论怎么退出（崩溃、被强杀、正常退出），内核关闭最后一个 job 句柄时终止全部关联进程。
//! 句柄因此故意不关闭：实现里没有 `Drop`——关闭它等于对自身执行 kill。心跳超时
//! （`cpu_worker::HEARTBEAT_TIMEOUT_US`）是第二层兜底。

use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::Child;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub struct JobGuard {
    handle: HANDLE,
}

// SAFETY: HANDLE 是内核句柄，句柄表是进程级的、不绑定线程（任意线程都能 AssignProcessToJobObject）；
// 本类型不暴露内部可变性，SetInformationJobObject 只在创建时调用过一次。
unsafe impl Send for JobGuard {}
unsafe impl Sync for JobGuard {}

impl JobGuard {
    /// 建一个 kill-on-close 的无名 job 并把本进程并入。返回的句柄随进程存活，不关闭。
    pub fn create_adopted() -> io::Result<Self> {
        let job = Self::create()?;
        // SAFETY: 无参数，返回当前进程伪句柄。
        let current = unsafe { GetCurrentProcess() };
        if let Err(e) = job.assign(current) {
            eprintln!("resguard: 本进程并入了不了 Job Object，子进程仍会显式并入：{e}");
        }
        Ok(job)
    }

    fn create() -> io::Result<Self> {
        // SAFETY: 无名 job（不需要跨进程打开），属性为空；失败返回空句柄。
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法初值
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: handle 有效；info 与长度匹配 JobObjectExtendedLimitInformation。
        let ok = unsafe {
            SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const core::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            // SAFETY: handle 是刚创建、尚未共享的有效句柄。
            unsafe { CloseHandle(handle) };
            return Err(error);
        }
        Ok(Self { handle })
    }

    /// 把子进程并入。正常情况下 `CreateProcess` 已让它自动入组，本调用是防御：万一自动入组没发生
    /// （比如子进程又用 BREAKAWAY 显式脱离），这里补上。
    pub fn adopt_process(&self, child: &Child) -> io::Result<()> {
        self.assign(child.as_raw_handle())
    }

    fn assign(&self, process: HANDLE) -> io::Result<()> {
        // SAFETY: job 与进程句柄都有效（子进程句柄来自本进程持有的 Child）。
        let ok = unsafe { AssignProcessToJobObject(self.handle, process) };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// 一个活够久的子进程：ping 自己 30 秒。
    fn long_lived_child() -> Child {
        Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("拉起 ping")
    }

    fn exited(child: &mut Child) -> bool {
        matches!(child.try_wait(), Ok(Some(_)))
    }

    /// kill-on-close 的机制本体：关闭最后一个句柄必须终止已并入的子进程。
    /// 不并入自己（测试进程还要继续跑别的测试），只并入子进程。
    #[test]
    fn closing_the_last_handle_terminates_the_assigned_child() {
        let job = JobGuard::create().expect("建 job");
        let mut child = long_lived_child();
        job.adopt_process(&child).expect("并入子进程");
        std::thread::sleep(Duration::from_millis(200));
        assert!(!exited(&mut child), "句柄没关，子进程应活着");
        // SAFETY: 本测试刚建的 job，测试进程里没有别的句柄。
        assert_ne!(unsafe { CloseHandle(job.handle) }, 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !exited(&mut child) {
            assert!(Instant::now() < deadline, "关闭句柄后 5 秒内子进程应被终止");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// daemon 启动路径的真实形态：建 job + 并入自己必须成功（CI runner 无 SCM job，无嵌套冲突）。
    #[test]
    fn create_adopted_succeeds_and_stays_alive() {
        let job = JobGuard::create_adopted().expect("建 job 并入自己");
        let mut child = long_lived_child();
        job.adopt_process(&child).expect("并入子进程");
        std::thread::sleep(Duration::from_millis(100));
        assert!(!exited(&mut child), "job 活着，子进程应活着");
        let _ = child.kill();
        let _ = child.wait();
    }
}
