//! 经典事件源的注册与注销（Application 日志，源名与 `log::EVENT_SOURCE` 同为 `ResGuard`）。
//!
//! ReportEventW 写进 Application 日志的事件，查看器渲染时按源名到注册表找
//! EventMessageFile。源没注册时渲染不出插入串（本地化样板文）——服务安装时注册、
//! 卸载时注销，这条路径才是通的。可执行文件自带单条 Unicode 消息表
//! （windows/resguard.msg.bin，模板 `%1`）：渲染结果就是插入串原文
//! （语言中立，正好是验证程序 C2e 的判据）。

use std::path::Path;

/// HKLM 下本产品事件源键的相对路径。
const REG_PATH: &str = r"SYSTEM\CurrentControlSet\Services\EventLog\Application\ResGuard";
/// 消息表文件：本可执行文件（自带消息表，模板 `%1`，渲染即插入串原文）。
const VALUE_EVENT_MESSAGE_FILE: &str = "EventMessageFile";
/// 支持的事件类别：ERROR | WARNING | INFORMATION。
const VALUE_TYPES_SUPPORTED: &str = "TypesSupported";
const TYPES_ERROR_WARNING_INFORMATION: u32 = 0x0007;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn reg_error(step: &str, code: u32) -> String {
    format!("事件源注册失败（{step}）：os error {code}")
}

/// 服务安装时调用：建键并写两个值。键已存在时覆盖（重装同一位置）。
pub fn register(executable: &Path) -> Result<(), String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY_LOCAL_MACHINE, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    let subkey = wide(REG_PATH);
    let mut hkey = std::ptr::null_mut();
    // SAFETY: subkey 是本函数构造的 NUL 结尾宽字符串；句柄在本函数内用完即关。
    let code = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if code != ERROR_SUCCESS {
        return Err(reg_error("建注册表键", code));
    }
    // 键已到手：两个值都设好才算注册成功；无论成败都关句柄
    let message_file = wide(&executable.display().to_string());
    let set_message = unsafe {
        RegSetValueExW(
            hkey,
            wide(VALUE_EVENT_MESSAGE_FILE).as_ptr(),
            0,
            REG_SZ,
            message_file.as_ptr().cast(),
            (message_file.len() * 2) as u32,
        )
    };
    let types = TYPES_ERROR_WARNING_INFORMATION.to_le_bytes();
    let set_types = unsafe {
        RegSetValueExW(
            hkey,
            wide(VALUE_TYPES_SUPPORTED).as_ptr(),
            0,
            windows_sys::Win32::System::Registry::REG_DWORD,
            types.as_ptr(),
            4,
        )
    };
    // SAFETY: 句柄是 RegCreateKeyExW 给出的有效键句柄，只关一次。
    let closed = unsafe { RegCloseKey(hkey) };
    for (step, code) in [
        ("写 EventMessageFile", set_message),
        ("写 TypesSupported", set_types),
        ("关注册表键", closed),
    ] {
        if code != ERROR_SUCCESS {
            return Err(reg_error(step, code));
        }
    }
    Ok(())
}

/// 服务卸载时调用：删键。键本就不在（从未注册/已清理）不算错。
pub fn unregister() -> Result<(), String> {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{RegDeleteKeyW, HKEY_LOCAL_MACHINE};
    let subkey = wide(REG_PATH);
    // SAFETY: subkey 是本函数构造的 NUL 结尾宽字符串。
    let code = unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, subkey.as_ptr()) };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if code != ERROR_SUCCESS {
        return Err(reg_error("删注册表键", code));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_path_points_at_the_application_log_source() {
        // 与 log.rs 的源名（ResGuard）同键：注册的源就是 ReportEventW 用的源
        assert!(REG_PATH.starts_with(r"SYSTEM\CurrentControlSet\Services\EventLog\Application\"));
        assert!(REG_PATH.ends_with(r"\ResGuard"));
    }

    #[test]
    fn types_cover_error_warning_and_information() {
        // 0x7 = ERROR(1) | WARNING(2) | INFORMATION(4)：emit 只写 INFORMATION，留全类别
        assert_eq!(TYPES_ERROR_WARNING_INFORMATION, 0x0007);
    }

    #[test]
    fn wide_strings_are_nul_terminated() {
        let text = wide("ResGuard");
        assert_eq!(*text.last().unwrap(), 0);
        assert_eq!(text.len(), "ResGuard".len() + 1);
    }
}
