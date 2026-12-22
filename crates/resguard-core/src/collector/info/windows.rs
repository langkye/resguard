//! Windows 侧的主机信息：注册表（系统名、CPU 型号）与系统调用（核数、内存、主机名、
//! 网卡地址）。取不到的字段一律 `None`，与 unix 两份实现同一契约。
//!
//! - `os_name`：`ProductName` + `DisplayVersion`（如 `Windows 11 Pro 24H2`；Server 也走这里）
//! - `kernel`：`CurrentMajorVersionNumber.CurrentMinorVersionNumber.CurrentBuildNumber`
//!   （如 `10.0.26100`——Windows 的「内核版本」就是 NT 版本号）
//! - `cpu_model`：`HARDWARE\DESCRIPTION\System\CentralProcessor\0` 的 `ProcessorNameString`
//! - `cpu_physical`：注册表没有逐核拓扑，答 `None`（不猜）

use std::net::{Ipv4Addr, Ipv6Addr};

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::NetworkManagement::IpHelper::GetAdaptersAddresses;
use windows_sys::Win32::NetworkManagement::IpHelper::IF_TYPE_SOFTWARE_LOOPBACK;
use windows_sys::Win32::NetworkManagement::IpHelper::IP_ADAPTER_ADDRESSES_LH;
use windows_sys::Win32::Networking::WinSock::AF_INET;
use windows_sys::Win32::Networking::WinSock::AF_INET6;
use windows_sys::Win32::Networking::WinSock::SOCKADDR;
use windows_sys::Win32::Networking::WinSock::SOCKADDR_IN;
use windows_sys::Win32::Networking::WinSock::SOCKADDR_IN6;
use windows_sys::Win32::System::Registry::RegGetValueW;
use windows_sys::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows_sys::Win32::System::Registry::RRF_RT_REG_DWORD;
use windows_sys::Win32::System::Registry::RRF_RT_REG_SZ;
use windows_sys::Win32::System::SystemInformation::ComputerNameDnsHostname;
use windows_sys::Win32::System::SystemInformation::GetComputerNameExW;
use windows_sys::Win32::System::SystemInformation::GetSystemInfo;
use windows_sys::Win32::System::SystemInformation::GlobalMemoryStatusEx;
use windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX;
use windows_sys::Win32::System::SystemInformation::SYSTEM_INFO;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 注册表读一个字符串值（`RRF_RT_REG_SZ`）；键或值不在、类型不对都算取不到。
fn reg_string(subkey: &str, value: &str) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: 键名/值名是本函数构造的 NUL 结尾宽字符串；缓冲区与长度一致，只写不越界。
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(subkey).as_ptr(),
            wide(value).as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if rc != ERROR_SUCCESS || bytes == 0 {
        return None;
    }
    let len = (bytes as usize / 2).min(buffer.len());
    let end = buffer[..len]
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(len);
    let text = String::from_utf16_lossy(&buffer[..end]);
    (!text.trim().is_empty()).then(|| text.trim().to_owned())
}

/// 注册表读一个 `u32` 值（`RRF_RT_REG_DWORD`）。
fn reg_u32(subkey: &str, value: &str) -> Option<u32> {
    let mut number: u32 = 0;
    let mut bytes = 4u32;
    // SAFETY: 同 reg_string；数字缓冲与长度一致。
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            wide(subkey).as_ptr(),
            wide(value).as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut number as *mut u32).cast(),
            &mut bytes,
        )
    };
    (rc == ERROR_SUCCESS).then_some(number)
}

/// 当前版本键：系统名与 NT 版本号都在这里。
const VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

pub(super) fn os_name() -> Option<String> {
    let name = reg_string(VERSION_KEY, "ProductName")?;
    match reg_string(VERSION_KEY, "DisplayVersion") {
        Some(display) => Some(format!("{name} {display}")),
        None => Some(name),
    }
}

pub(super) fn kernel() -> Option<String> {
    let major = reg_u32(VERSION_KEY, "CurrentMajorVersionNumber")?;
    let minor = reg_u32(VERSION_KEY, "CurrentMinorVersionNumber")?;
    let build = reg_string(VERSION_KEY, "CurrentBuildNumber")?;
    Some(format!("{major}.{minor}.{build}"))
}

pub(super) fn cpu_model() -> Option<String> {
    reg_string(
        r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
        "ProcessorNameString",
    )
}

/// 注册表没有逐核拓扑（socket/core 对照），答不上来就不猜。
pub(super) fn cpu_physical() -> Option<u32> {
    None
}

pub(super) fn mem_total() -> Option<u64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: 结构体按文档先填 dwLength；只写这一个可变引用。
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

pub(super) fn logical_cores() -> u32 {
    let mut info = SYSTEM_INFO::default();
    // SAFETY: 只写这一个可变引用；GetSystemInfo 无失败路径。
    unsafe { GetSystemInfo(&mut info) };
    info.dwNumberOfProcessors.max(1)
}

pub(super) fn hostname() -> Option<String> {
    let mut buffer = [0u16; 256];
    let mut size = buffer.len() as u32;
    // SAFETY: 缓冲区与长度一致；GetComputerNameExW 失败时长度含义变为所需大小，不再使用。
    let ok = unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut size) };
    if ok == 0 {
        return None;
    }
    let text = String::from_utf16_lossy(&buffer[..size as usize]);
    (!text.is_empty()).then_some(text)
}

/// 按网卡枚举地址，口径与 unix 一致：非回环网卡的 IPv4 全列（跳过回环与未指定地址）；
/// IPv6 只列全局地址（`is_global_v6`）。同一地址去重。
pub(super) fn interface_addresses() -> Result<Vec<super::IpAddress>, String> {
    use windows_sys::Win32::NetworkManagement::IpHelper::GAA_FLAG_SKIP_ANYCAST;
    use windows_sys::Win32::NetworkManagement::IpHelper::GAA_FLAG_SKIP_MULTICAST;
    // 0 = AF_UNSPEC：IPv4 与 IPv6 一起拿
    let family = 0u32;
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut needed = 0u32;
    // SAFETY: 第一次调用只要大小（缓冲为空）；返回值只判断是否内存不足。
    let rc = unsafe {
        GetAdaptersAddresses(
            family,
            flags,
            std::ptr::null(),
            std::ptr::null_mut(),
            &mut needed,
        )
    };
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    if rc != ERROR_BUFFER_OVERFLOW || needed == 0 {
        return Err(format!("系统调用 GetAdaptersAddresses 失败：os error {rc}"));
    }
    let mut buffer: Vec<IP_ADAPTER_ADDRESSES_LH> =
        vec![
            unsafe { std::mem::zeroed() };
            (needed as usize / std::mem::size_of::<IP_ADAPTER_ADDRESSES_LH>()) + 1
        ];
    // SAFETY: 缓冲够大（按第一次调用的所需大小向上取整）；链表由调用填写，只读遍历。
    let rc = unsafe {
        GetAdaptersAddresses(
            family,
            flags,
            std::ptr::null(),
            buffer.as_mut_ptr(),
            &mut needed,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!("系统调用 GetAdaptersAddresses 失败：os error {rc}"));
    }
    let mut out: Vec<super::IpAddress> = Vec::new();
    let mut adapter = buffer.as_ptr();
    while !adapter.is_null() {
        // SAFETY: 节点在缓冲内，链表 Next 串起的有效节点上字段可读。
        let node = unsafe { &*adapter };
        if node.IfType != IF_TYPE_SOFTWARE_LOOPBACK && !node.FriendlyName.is_null() {
            // SAFETY: FriendlyName 指向调用填写 NUL 结尾的宽字符串。
            let interface = unsafe { wide_from_ptr(node.FriendlyName) };
            let mut entry = node.FirstUnicastAddress;
            while !entry.is_null() {
                // SAFETY: 单播地址链表节点同样在缓冲内。
                let address = unsafe { &*entry };
                // SAFETY: lpSockaddr 指向 GetAdaptersAddresses 填写的合法 sockaddr。
                let sockaddr = address.Address.lpSockaddr as *const SOCKADDR;
                if !sockaddr.is_null() {
                    // SAFETY: sa_family 是所有地址族 sockaddr 的首字段，读它不需要族信息。
                    let family_code = unsafe { (*sockaddr).sa_family } as u32;
                    match family_code {
                        code if code == u32::from(AF_INET) => {
                            // SAFETY: sa_family == AF_INET 时按 SOCKADDR_IN 读是合法的。
                            let ip =
                                ipv4_from_sockaddr(unsafe { &*(sockaddr as *const SOCKADDR_IN) });
                            if !ip.is_loopback() && !ip.is_unspecified() {
                                super::push_unique(&mut out, &interface, ip.to_string());
                            }
                        }
                        code if code == u32::from(AF_INET6) => {
                            // SAFETY: sa_family == AF_INET6 时按 SOCKADDR_IN6 读是合法的。
                            let octets =
                                unsafe { (*(sockaddr as *const SOCKADDR_IN6)).sin6_addr.u.Byte };
                            let ip = Ipv6Addr::from(octets);
                            if super::is_global_v6(ip) {
                                super::push_unique(&mut out, &interface, ip.to_string());
                            }
                        }
                        _ => {}
                    }
                }
                entry = address.Next;
            }
        }
        adapter = node.Next;
    }
    Ok(out)
}

/// SAFETY（调用方保证）：`text` 指向 NUL 结尾的宽字符串。
unsafe fn wide_from_ptr(text: windows_sys::core::PWSTR) -> String {
    let mut len = 0usize;
    // SAFETY: 与调用方约定一致：读至 NUL。
    while unsafe { *text.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: 长度已按 NUL 界定，只读这一段。
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, len) })
}

fn ipv4_from_sockaddr(addr: &SOCKADDR_IN) -> Ipv4Addr {
    // SAFETY: S_un 是 union，S_addr 是其中的 u32 视图（网络字节序）；只读。
    let raw = unsafe { addr.sin_addr.S_un.S_addr };
    Ipv4Addr::from(u32::from_be(raw).to_be_bytes())
}

#[cfg(test)]
mod tests {
    /// 只在 Windows（CI 作业）上跑：真机答得出的字段。
    #[test]
    fn a_real_windows_answers_the_basic_facts() {
        let host = super::super::collect();
        assert!(host.cpu_logical >= 1);
        assert!(
            host.mem_total.unwrap_or(0) > 0,
            "Windows 上 GlobalMemoryStatusEx 应该取得到"
        );
        assert!(host.hostname.is_some(), "GetComputerNameExW 应该取得到");
    }

    #[test]
    fn os_name_and_kernel_come_from_the_version_key() {
        // CI/真机：注册表这两个键必有；形态是「名字+显示版本」与「主.次.内部版本」
        let name = super::os_name().unwrap_or_default();
        assert!(
            name.starts_with("Windows"),
            "ProductName 应以 Windows 开头：{name}"
        );
        let kernel = super::kernel().unwrap_or_default();
        let parts: Vec<&str> = kernel.split('.').collect();
        assert_eq!(parts.len(), 3, "NT 版本号应是三段：{kernel}");
        assert!(parts
            .iter()
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())));
    }
}
