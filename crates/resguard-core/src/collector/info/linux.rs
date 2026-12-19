//! Linux 侧的主机信息：读 `/proc` 与 `/etc` 的既有文件（静态 musl 二进制在精简容器里也没有
//! `hostname`、`ip` 这类外部命令可用，一切走文件与系统调用）。解析都是纯函数，在 `mod.rs` 里。

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

pub(super) fn os_name() -> Option<String> {
    super::parse_os_release(&read("/etc/os-release")?)
}

pub(super) fn kernel() -> Option<String> {
    read("/proc/sys/kernel/osrelease").map(|text| text.trim().to_owned())
}

pub(super) fn cpu_model() -> Option<String> {
    super::parse_cpuinfo_model(&read("/proc/cpuinfo")?)
}

pub(super) fn cpu_physical() -> Option<u32> {
    super::parse_cpuinfo_physical(&read("/proc/cpuinfo")?)
}

pub(super) fn mem_total() -> Option<u64> {
    super::parse_meminfo_total(&read("/proc/meminfo")?)
}

#[cfg(test)]
mod tests {
    /// 只在 Linux（CI 与本机容器）上跑：断言真机答得出的字段。
    #[test]
    fn a_real_linux_answers_the_basic_facts() {
        let host = super::super::collect();
        assert!(host.cpu_logical >= 1);
        assert!(
            host.mem_total.unwrap_or(0) > 0,
            "Linux 上 meminfo 应该取得到"
        );
        assert!(
            host.kernel.is_some(),
            "/proc/sys/kernel/osrelease 应该取得到"
        );
    }
}
