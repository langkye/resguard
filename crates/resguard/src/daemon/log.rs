//! 事件输出（规格 §5）：控制台 → stderr（现状语义）；服务模式 → Windows Event Log。
//! 日志是辅助：Event Log 打不开就留在 stderr，不因它拒启。

/// Event Log 源句柄的包装：`HANDLE` 是裸指针，本身不是 Send/Sync，放不进 `static`。
/// 句柄只是一个值（置位后只读、不做指针解引用），`ReportEventW` 线程安全，可以跨线程共享。
#[cfg(windows)]
#[derive(Clone, Copy)]
struct EventLogHandle(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: 句柄值不拥有线程-local 资源；置位后不变，只按值传给 ReportEventW（本身线程安全）。
#[cfg(windows)]
unsafe impl Send for EventLogHandle {}
// SAFETY: 同上——共享的只有句柄值，没有内部可变状态。
#[cfg(windows)]
unsafe impl Sync for EventLogHandle {}

/// Event Log 源句柄；服务模式置位成功后才有。
#[cfg(windows)]
static EVENT_LOG: std::sync::OnceLock<EventLogHandle> = std::sync::OnceLock::new();

/// 服务模式置位：注册事件源 `ResGuard`（规格 §5）。打不开就留在 stderr。
/// 句柄进程生命周期内不注销：服务进程退出时由系统回收。
#[cfg(windows)]
pub fn enable_service_mode() {
    // SAFETY: 源名是本函数构造的 NUL 结尾宽字符串；调用方是服务进程，进程内一直有效。
    let handle = unsafe {
        windows_sys::Win32::System::EventLog::RegisterEventSourceW(
            std::ptr::null(),
            wide(EVENT_SOURCE).as_ptr().cast_mut(),
        )
    };
    // 注册失败（无权限等）句柄为空：不置位，emit 继续走 stderr
    if !handle.is_null() {
        let _ = EVENT_LOG.set(EventLogHandle(handle));
    }
}

/// 一行事件。控制台语义与现状逐字节一致（shared.rs 的格式原样搬到这里）。
pub fn emit(text: &str) {
    #[cfg(windows)]
    {
        if let Some(&handle) = EVENT_LOG.get() {
            report_event(handle.0, text);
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
        // `PCWSTR` 是 `*mut u16`：只读使用，不写。缓冲必须活到调用结束——
        // 不能把 `wide()` 的临时值直接 `.as_ptr()` 绑出去（语句结束临时值即销毁）
        let wide_message = wide(text);
        let message: windows_sys::core::PCWSTR = wide_message.as_ptr().cast_mut();
        let strings = [message];
        ReportEventW(
            handle,
            EVENTLOG_INFORMATION_TYPE,
            0,
            0,
            // `PSID` 是 `*mut c_void`：本调用不需要用户 SID
            std::ptr::null_mut(),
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
