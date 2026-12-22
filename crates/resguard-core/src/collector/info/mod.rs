//! 主机信息的只读采集（`GET /api/info` 的 ② 组，`resguard -V` 本机打印）：主机名、系统、CPU、内存、IP。
//! 平台划分沿用 `collector` 的两份实现（macOS / Linux 各一个 `platform` 模块）；
//! 与采样无关：只读系统常量与 `/proc`、`/etc` 的既有文件，不创建、不修改任何文件。

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

#[cfg(unix)]
use std::net::Ipv4Addr;
use std::net::Ipv6Addr;

use serde::{Deserialize, Serialize};

/// 一块网卡上的一个地址。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpAddress {
    pub interface: String,
    pub address: String,
}

/// ② 主机。取不到的字段是 `None`（各端渲染成「未知」），一项失败不影响其他项。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HostInfo {
    pub hostname: Option<String>,
    /// 人读的系统名与版本：macOS 上 `macOS 15.3.1`，Linux 上 `/etc/os-release` 的 `PRETTY_NAME`。
    pub os_name: Option<String>,
    /// 内核版本：macOS 上 `Darwin 24.3.0`，Linux 上内核发布号。
    pub kernel: Option<String>,
    /// `std::env::consts::ARCH`，如 `aarch64`。
    pub arch: String,
    pub cpu_model: Option<String>,
    /// 逻辑核数，必有（`sysconf(_SC_NPROCESSORS_ONLN)`，至少 1）。
    pub cpu_logical: u32,
    /// 物理核数；平台答不上来是 `None`。
    pub cpu_physical: Option<u32>,
    /// 物理内存总量（字节）。
    pub mem_total: Option<u64>,
    /// 非回环的 IPv4 全列，IPv6 只列全局地址（按网卡）。
    pub ips: Vec<IpAddress>,
    /// `ips` 为空时的原因：枚举失败带错误，枚举成功但没有地址也如实说明。
    pub ips_unavailable: Option<String>,
}

/// 采集一份主机信息。不会失败：失败都落在 `None` / `ips_unavailable` 里。
pub fn collect() -> HostInfo {
    let mut host = HostInfo {
        hostname: hostname(),
        arch: std::env::consts::ARCH.to_owned(),
        cpu_logical: logical_cores(),
        os_name: platform::os_name(),
        kernel: platform::kernel(),
        cpu_model: platform::cpu_model(),
        cpu_physical: platform::cpu_physical(),
        mem_total: platform::mem_total(),
        ..Default::default()
    };
    match interface_addresses() {
        Ok(list) if list.is_empty() => {
            host.ips_unavailable =
                Some("地址列表拿到了，但里面没有非回环的 IPv4 或全局 IPv6 地址".into());
        }
        Ok(list) => host.ips = list,
        Err(reason) => host.ips_unavailable = Some(reason),
    }
    host
}

/// 逻辑核数。unix 走 `sysconf`，Windows 走 `GetSystemInfo`；答 0 的极端情形按 1 算
/// （与采样器 `ncpu` 同口径）。
#[cfg(unix)]
fn logical_cores() -> u32 {
    // SAFETY: sysconf 只读取系统常量。
    unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) }.max(1) as u32
}

#[cfg(windows)]
fn logical_cores() -> u32 {
    platform::logical_cores()
}

/// 主机名。取不到（调用失败、空名）就是 `None`。
#[cfg(unix)]
fn hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: 缓冲区与长度一致；gethostname 失败时不动缓冲区。
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|byte| *byte == 0)?;
    let name = String::from_utf8_lossy(&buf[..end]).into_owned();
    (!name.is_empty()).then_some(name)
}

#[cfg(windows)]
fn hostname() -> Option<String> {
    platform::hostname()
}

/// 按网卡枚举地址：非回环的 IPv4 全列；IPv6 只列全局地址（`Ipv6Addr::is_global`：
/// 回环、链路本地、唯一本地都不算）。同一地址去重。unix 走 `getifaddrs`，
/// Windows 走 `GetAdaptersAddresses`。
#[cfg(unix)]
fn interface_addresses() -> Result<Vec<IpAddress>, String> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: head 由 getifaddrs 填写，最后用 freeifaddrs 释放；中途只读。
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(format!(
            "系统调用 getifaddrs 失败：{}",
            std::io::Error::last_os_error()
        ));
    }
    let mut out: Vec<IpAddress> = Vec::new();
    let mut cursor = head;
    while !cursor.is_null() {
        // SAFETY: 链表节点由 getifaddrs 分配，freeifaddrs 之前字段有效；这里只读。
        let entry = unsafe { &*cursor };
        let addr = entry.ifa_addr;
        if !addr.is_null() {
            // SAFETY: sa_family 是所有地址族 sockaddr 的首字段，读它不需要族信息。
            let family = unsafe { (*addr).sa_family as i32 };
            let interface = (!entry.ifa_name.is_null()).then(|| {
                // SAFETY: ifa_name 指向 NUL 结尾的字符串。
                unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) }
                    .to_string_lossy()
                    .into_owned()
            });
            if let Some(interface) = interface {
                match family {
                    libc::AF_INET => {
                        // SAFETY: sa_family == AF_INET 时按 sockaddr_in 读是合法的。
                        let ip =
                            ipv4_from_sockaddr(unsafe { &*(addr as *const libc::sockaddr_in) });
                        if !ip.is_loopback() && !ip.is_unspecified() {
                            push_unique(&mut out, &interface, ip.to_string());
                        }
                    }
                    libc::AF_INET6 => {
                        // SAFETY: sa_family == AF_INET6 时按 sockaddr_in6 读是合法的。
                        let octets =
                            unsafe { (*(addr as *const libc::sockaddr_in6)).sin6_addr.s6_addr };
                        let ip = Ipv6Addr::from(octets);
                        if is_global_v6(ip) {
                            push_unique(&mut out, &interface, ip.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        cursor = entry.ifa_next;
    }
    // SAFETY: 与 getifaddrs 配对释放；之后不再碰链表。
    unsafe { libc::freeifaddrs(head) };
    Ok(out)
}

#[cfg(windows)]
fn interface_addresses() -> Result<Vec<IpAddress>, String> {
    platform::interface_addresses()
}

#[cfg(unix)]
fn ipv4_from_sockaddr(addr: &libc::sockaddr_in) -> Ipv4Addr {
    Ipv4Addr::from(u32::from_be(addr.sin_addr.s_addr).to_be_bytes())
}

fn push_unique(list: &mut Vec<IpAddress>, interface: &str, address: String) {
    let entry = IpAddress {
        interface: interface.to_owned(),
        address,
    };
    if !list.contains(&entry) {
        list.push(entry);
    }
}

/// 「全局地址」的判定，与 `Ipv6Addr::is_global`（nightly）同一口径，用稳定 API 手写：
/// 排除未指定、回环、链路本地、唯一本地、组播、文档、NAT64；IPv4 映射地址不算
/// （那个 IPv4 已由 AF_INET 的条目列过，映射形式只会有重复）。
fn is_global_v6(ip: Ipv6Addr) -> bool {
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_unicast_link_local()
        || ip.is_unique_local()
        || ip.is_multicast()
    {
        return false;
    }
    let segments = ip.segments();
    // 文档前缀 2001:db8::/32（`is_documentation` 也是 nightly，这里手写同口径）
    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return false;
    }
    // NAT64 公共前缀 64:ff9b::/96（中间 4 段全零，末两段是 IPv4）
    if segments[0] == 0x64 && segments[1] == 0xff9b && segments[2..6] == [0; 4] {
        return false;
    }
    if ip.to_ipv4_mapped().is_some() {
        return false;
    }
    true
}

/// `/etc/os-release` 的 `PRETTY_NAME`（去引号）。平台无关的解析，放这里两边的测试都能跑。
pub fn parse_os_release(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.trim() != "PRETTY_NAME" {
            return None;
        }
        let name = value.trim().trim_matches('"');
        (!name.is_empty()).then(|| name.to_owned())
    })
}

/// `/proc/cpuinfo` 的型号：取第一条 `model name`，没有再看 `Model`（部分 ARM 设备的写法）。
pub fn parse_cpuinfo_model(text: &str) -> Option<String> {
    let value = |prefix: &str, text: &str| -> Option<String> {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            let matched = key.trim().eq_ignore_ascii_case(prefix);
            let model = value.trim();
            (matched && !model.is_empty()).then(|| model.to_owned())
        })
    };
    value("model name", text).or_else(|| value("Model", text))
}

/// 物理核数：`/proc/cpuinfo` 里（physical id, core id）去重后的个数。
/// 两个字段有一个缺席（部分架构与旧内核）就答 `None`，不猜。
pub fn parse_cpuinfo_physical(text: &str) -> Option<u32> {
    let mut sockets: Vec<Option<&str>> = Vec::new();
    let mut cores: Vec<&str> = Vec::new();
    let mut seen_socket = false;
    let mut seen_core = false;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "physical id" => {
                sockets.push(value.parse::<u32>().is_ok().then_some(value));
                seen_socket = true;
            }
            "core id" => {
                cores.push(value);
                seen_core = true;
            }
            _ => {}
        }
    }
    if !seen_socket || !seen_core || sockets.len() != cores.len() {
        return None;
    }
    // 同一 physical id 下 core id 才唯一；两元组去重
    let mut pairs: Vec<(Option<&str>, &str)> = sockets.into_iter().zip(cores).collect();
    pairs.sort();
    pairs.dedup();
    let count = pairs.len() as u32;
    (count >= 1).then_some(count)
}

/// `/proc/meminfo` 的 `MemTotal`，kB → 字节。
pub fn parse_meminfo_total(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with("MemTotal:"))?;
    let value = line.split(':').nth(1)?.trim();
    let (number, unit) = value.split_once(' ')?;
    let number: u64 = number.parse().ok()?;
    match unit.trim() {
        "kB" => Some(number * 1024),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 不变量测试：不依赖本机的网卡情况，只断言形状与取值范围。
    #[test]
    fn collected_host_info_meets_the_invariants() {
        let host = collect();
        assert!(!host.arch.is_empty());
        assert!(host.cpu_logical >= 1);
        if let Some(total) = host.mem_total {
            assert!(total > 0, "物理内存要么取不到（None），要么大于 0");
        }
        if let Some(cores) = host.cpu_physical {
            assert!(cores >= 1, "物理核数至少 1：{cores}");
        }
        // IP 列表与「取不到原因」互斥且成对
        if host.ips.is_empty() {
            let reason = host.ips_unavailable.as_ref().map_or("", String::as_str);
            assert!(!reason.is_empty(), "IP 列表为空时要给出原因");
        } else {
            assert!(
                host.ips_unavailable.is_none(),
                "有地址就不该报取不到：{:?}",
                host.ips_unavailable
            );
        }
        for ip in &host.ips {
            assert!(!ip.interface.is_empty());
            let parsed: std::net::IpAddr = ip
                .address
                .parse()
                .unwrap_or_else(|_| panic!("{} 不是合法 IP", ip.address));
            match parsed {
                std::net::IpAddr::V4(v4) => assert!(!v4.is_loopback(), "{v4} 不该出现在列表里"),
                std::net::IpAddr::V6(v6) => {
                    assert!(is_global_v6(v6), "{v6} 不是全局地址，不该出现在列表里")
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn ipv4_sockaddr_keeps_network_order_octets() {
        // SAFETY: sockaddr_in is a plain C address struct; zero is a valid empty value,
        // and the test sets the only field read by ipv4_from_sockaddr.
        let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        addr.sin_addr.s_addr = u32::from_ne_bytes([192, 168, 31, 239]);
        assert_eq!(ipv4_from_sockaddr(&addr), Ipv4Addr::new(192, 168, 31, 239));
    }

    #[test]
    fn a_failed_gethostname_is_none_not_a_panic() {
        // hostname() 的正常路径由 collect() 的不变量测试覆盖；这里只锁住「不 panic」这一条。
        assert!(std::panic::catch_unwind(hostname).is_ok());
    }

    #[test]
    fn global_v6_excludes_the_reserved_kinds() {
        let cases = [
            ("2001:db8::1", false, "文档前缀不算全局"),
            ("fe80::1", false, "链路本地"),
            ("fd00::1", false, "唯一本地"),
            ("::1", false, "回环"),
            ("::", false, "未指定"),
            ("ff02::1", false, "组播"),
            ("64:ff9b::101:101", false, "NAT64 公共前缀"),
            ("::ffff:1.2.3.4", false, "IPv4 映射不算 IPv6 条目"),
            ("2001:4860:4860::8888", true, "公网地址"),
            ("2601:646::1", true, "公网地址"),
        ];
        for (text, expected, why) in cases {
            let ip: Ipv6Addr = text.parse().unwrap();
            assert_eq!(is_global_v6(ip), expected, "{text}：{why}");
        }
    }

    const OS_RELEASE: &str = "NAME=\"Debian GNU/Linux\"\nVERSION=\"12 (bookworm)\"\nPRETTY_NAME=\"Debian GNU/Linux 12\"\n";
    const CPUINFO_X86: &str = "processor\t: 0\nmodel name\t: Intel(R) Xeon(R) CPU @ 2.30GHz\nphysical id\t: 0\ncore id\t\t: 0\n\nprocessor\t: 1\nmodel name\t: Intel(R) Xeon(R) CPU @ 2.30GHz\nphysical id\t: 0\ncore id\t\t: 1\n";
    /// 两个插槽各两核：物理核数是跨插槽去重的 4。
    const CPUINFO_TWO_SOCKETS: &str = "physical id\t: 0\ncore id\t\t: 0\nphysical id\t: 0\ncore id\t\t: 1\nphysical id\t: 1\ncore id\t\t: 0\nphysical id\t: 1\ncore id\t\t: 1\n";
    /// ARM 设备常见：没有 model name / physical id。
    const CPUINFO_ARM: &str = "processor\t: 0\nBogoMIPS\t: 108.00\nCPU implementer\t: 0x41\n";

    #[test]
    fn os_release_pretty_name_is_taken_without_quotes() {
        assert_eq!(
            parse_os_release(OS_RELEASE),
            Some("Debian GNU/Linux 12".into())
        );
        assert_eq!(
            parse_os_release("ID=debian\n"),
            None,
            "没有 PRETTY_NAME 就答 None"
        );
        assert_eq!(parse_os_release("PRETTY_NAME=\n"), None, "空值不算取到");
    }

    #[test]
    fn cpuinfo_model_prefers_model_name_and_falls_back_to_model() {
        assert_eq!(
            parse_cpuinfo_model(CPUINFO_X86),
            Some("Intel(R) Xeon(R) CPU @ 2.30GHz".into())
        );
        assert_eq!(
            parse_cpuinfo_model("Model : Raspberry Pi 5\n"),
            Some("Raspberry Pi 5".into())
        );
        assert_eq!(parse_cpuinfo_model(CPUINFO_ARM), None);
    }

    #[test]
    fn cpuinfo_physical_counts_unique_socket_core_pairs() {
        assert_eq!(parse_cpuinfo_physical(CPUINFO_X86), Some(2));
        assert_eq!(parse_cpuinfo_physical(CPUINFO_TWO_SOCKETS), Some(4));
        assert_eq!(
            parse_cpuinfo_physical(CPUINFO_ARM),
            None,
            "缺席 physical id 时不猜"
        );
        // 重复的同一对只算一次
        assert_eq!(
            parse_cpuinfo_physical(
                "physical id\t: 0\ncore id\t\t: 0\nphysical id\t: 0\ncore id\t\t: 0\n"
            ),
            Some(1)
        );
        // 字段数不配对（有 core id 没有 physical id）：None
        assert_eq!(
            parse_cpuinfo_physical("core id\t\t: 0\ncore id\t\t: 1\n"),
            None
        );
    }

    #[test]
    fn meminfo_total_scales_kib_to_bytes() {
        assert_eq!(
            parse_meminfo_total("MemTotal:        2048000 kB\nMemFree: 1 kB\n"),
            Some(2_048_000 * 1024)
        );
        assert_eq!(parse_meminfo_total("SwapTotal: 1 kB\n"), None);
    }
}
