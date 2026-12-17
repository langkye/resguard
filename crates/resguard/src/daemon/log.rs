//! 事件输出（规格 §5）：控制台 → stderr（现状语义）；服务模式 → Windows Event Log。
//! 日志是辅助：Event Log 打不开就留在 stderr，不因它拒启。

/// Event Log 源句柄；服务模式置位成功后才有。
#[cfg(windows)]
static EVENT_LOG: std::sync::OnceLock<windows_sys::Win32::Foundation::HANDLE> =
    std::sync::OnceLock::new();

/// 服务模式置位：注册事件源 `ResGuard`（规格 §5）。打不开就留在 stderr。
/// 句柄进程生命周期内不注销：服务进程退出时由系统回收。
#[cfg(windows)]
pub fn enable_service_mode() {
    // SAFETY: 源名是本函数构造的 NUL 结尾宽字符串；调用方是服务进程，进程内一直有效。
    let handle = unsafe {
        windows_sys::Win32::System::EventLog::RegisterEventSourceW(
            std::ptr::null(),
            wide(EVENT_SOURCE).as_ptr(),
        )
    };
    // 注册失败（无权限等）句柄为空：不置位，emit 继续走 stderr
    if !handle.is_null() {
        let _ = EVENT_LOG.set(handle);
    }
}

/// 一行事件。控制台语义与现状逐字节一致（shared.rs 的格式原样搬到这里）。
pub fn emit(text: &str) {
    #[cfg(windows)]
    {
        if let Some(&handle) = EVENT_LOG.get() {
            report_event(handle, text);
            return;
        }
    }
    eprintln!("{text}");
}

/// 服务模式下注册进 Event Log 的源名。
#[cfg(windows)]
const EVENT_SOURCE: &str = "ResGuard";

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// SAFETY（调用方保证）：`handle` 是 RegisterEventSourceW 给出的有效源句柄。
#[cfg(windows)]
fn report_event(handle: windows_sys::Win32::Foundation::HANDLE, text: &str) {
    use windows_sys::Win32::System::EventLog::{ReportEventW, EVENTLOG_INFORMATION_TYPE};
    // SAFETY: handle 是 RegisterEventSourceW 的有效句柄；字符串数组只含本函数栈上的指针。
    unsafe {
        let message = wide(text).as_ptr();
        let strings = [message];
        ReportEventW(
            handle,
            EVENTLOG_INFORMATION_TYPE,
            0,
            0,
            std::ptr::null(),
            1,
            0,
            strings.as_ptr(),
            std::ptr::null(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emit_writes_to_stderr_outside_service_mode() {
        // 未置服务模式：走 stderr（与历史行为一致）。内容断言在 shared.rs 的既有测试里；
        // 这里守住的是「不 panic」这条主路径。
        emit("resguard: 测试事件");
    }

    // Windows 作业首跑：Event Log 打不开（无权限）也不 panic，事件留在 stderr
    #[cfg(windows)]
    #[test]
    fn enabling_service_mode_never_panics() {
        enable_service_mode();
        emit("resguard: 服务模式事件");
    }
}
