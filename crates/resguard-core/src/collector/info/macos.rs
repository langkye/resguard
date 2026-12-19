//! macOS 侧的主机信息：`sysctlbyname` 只读。与采样器（`super::super::macos`）同库不同职责——
//! 这里不碰 Mach 统计，也不维护差分状态。

/// `sysctlbyname` 读一个字符串。缓冲区给足 256 字节；名字超长或失败都算取不到。
fn sysctl_string(name: &str) -> Option<String> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut buf = [0u8; 256];
    let mut size = buf.len();
    // SAFETY: name 是 NUL 结尾的；缓冲区与长度一致，sysctl 最多写 size 字节。
    let rc = unsafe {
        libc::sysctlbyname(
            c_name.as_ptr(),
            buf.as_mut_ptr() as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    let end = buf
        .iter()
        .take(size)
        .position(|byte| *byte == 0)
        .unwrap_or(size);
    let text = String::from_utf8_lossy(&buf[..end]).into_owned();
    (!text.is_empty()).then_some(text)
}

/// `sysctlbyname` 读一个整数。
fn sysctl_int(name: &str) -> Option<u64> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut value: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    // SAFETY: 缓冲区是 8 字节整数，长度与之匹配。
    let rc = unsafe {
        libc::sysctlbyname(
            c_name.as_ptr(),
            &mut value as *mut u64 as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(value)
}

pub(super) fn os_name() -> Option<String> {
    let version = sysctl_string("kern.osproductversion")?;
    Some(format!("macOS {version}"))
}

pub(super) fn kernel() -> Option<String> {
    let ostype = sysctl_string("kern.ostype")?;
    match sysctl_string("kern.osrelease") {
        Some(release) => Some(format!("{ostype} {release}")),
        None => Some(ostype),
    }
}

pub(super) fn cpu_model() -> Option<String> {
    sysctl_string("machdep.cpu.brand_string")
}

pub(super) fn cpu_physical() -> Option<u32> {
    sysctl_int("hw.physicalcpu").map(|cores| cores as u32)
}

pub(super) fn mem_total() -> Option<u64> {
    sysctl_int("hw.memsize")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只在 macOS 本机跑：断言真机能答上来的字段都不为空、数值合理。CI 只在 Linux 上编译这个模块。
    #[test]
    fn a_real_mac_answers_the_basic_facts() {
        let os = os_name().expect("macOS 应该答得出系统版本");
        assert!(os.starts_with("macOS "), "{os}");
        let kernel = kernel().expect("macOS 应该答得出内核");
        assert!(kernel.starts_with("Darwin"), "{kernel}");
        assert!(cpu_model().is_some(), "CPU 型号应该取得到");
        let physical = cpu_physical().expect("物理核数应该取得到");
        assert!(physical >= 1);
        let mem = mem_total().expect("物理内存应该取得到");
        assert!(mem > 0);
        // 读不存在的名字走 None，不 panic
        assert!(sysctl_string("no.such.name").is_none());
        assert!(sysctl_int("no.such.name").is_none());
    }
}
