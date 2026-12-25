//! holder 的匿名内存区：按块申请，新申请的页 touch 一次使其驻留（架构说明 §4.4）。
//! unix 是 mmap 匿名映射，windows 是 `VirtualAlloc`。不锁页：避开 memlock ulimit 与工作集限额。

use std::io;

#[cfg(target_os = "linux")]
const MAP_ANONYMOUS: libc::c_int = libc::MAP_ANONYMOUS;
#[cfg(target_os = "macos")]
const MAP_ANONYMOUS: libc::c_int = libc::MAP_ANON;

pub struct HoldRegion {
    blocks: Vec<(*mut u8, usize)>,
    block_size: usize,
    bytes: u64,
    page_size: usize,
    /// 补 touch 的游标（字节偏移）。
    cursor: u64,
}

impl HoldRegion {
    /// 块尺寸取 `controller::memory::block_size_for`（M5）。`initial_bytes` 向上取整到整块。
    pub fn new(block_size: usize, initial_bytes: u64) -> io::Result<Self> {
        let mut region = Self {
            blocks: Vec::new(),
            block_size: block_size.max(1),
            bytes: 0,
            page_size: page_size(),
            cursor: 0,
        };
        region.resize(initial_bytes)?;
        Ok(region)
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// 下一次补 touch 的起点。
    pub fn cursor(&self) -> u64 {
        self.cursor
    }

    /// 调整持有量，向上取整到整块。返回实际持有的字节数。
    pub fn resize(&mut self, target_bytes: u64) -> io::Result<u64> {
        let wanted = target_bytes.div_ceil(self.block_size as u64);
        while self.blocks.len() as u64 > wanted {
            let (ptr, len) = self.blocks.pop().expect("循环条件保证还有块");
            if let Err(e) = release_block(ptr, len) {
                self.blocks.push((ptr, len));
                return Err(e);
            }
            self.bytes -= len as u64;
        }
        while (self.blocks.len() as u64) < wanted {
            let ptr = mmap_anonymous(self.block_size)?;
            self.blocks.push((ptr, self.block_size));
            self.bytes += self.block_size as u64;
            // 新申请的页 touch 一次才会驻留
            touch_every_page(ptr, self.block_size, self.page_size);
        }
        self.cursor %= self.bytes.max(1);
        Ok(self.bytes)
    }

    /// 从游标开始 touch `count` 字节（到末尾绕回），补上被回收或换出的页。返回实际 touch 的字节数。
    pub fn touch(&mut self, count: u64) -> u64 {
        if self.bytes == 0 {
            return 0;
        }
        let count = count.min(self.bytes);
        let mut done = 0;
        while done < count {
            let offset = (self.cursor + done) % self.bytes;
            let (index, in_block) = (
                offset / self.block_size as u64,
                offset % self.block_size as u64,
            );
            let (base, _) = self.blocks[index as usize];
            // SAFETY: 地址落在本结构体持有的映射内。
            unsafe { std::ptr::write_volatile(base.add(in_block as usize), 1) };
            done += self.page_size as u64;
        }
        self.cursor = (self.cursor + count) % self.bytes;
        count
    }

    /// 本进程当前的驻留量（RSS）。
    pub fn resident_bytes(&self) -> u64 {
        resident_bytes()
    }
}

impl Drop for HoldRegion {
    fn drop(&mut self) {
        for (ptr, len) in &self.blocks {
            // 释放失败没有补救手段，进程退出时内核会回收。
            let _ = release_block(*ptr, *len);
        }
    }
}

/// 释放一个块。unix 是 munmap（失败可报错重试）；windows 是 `VirtualFree(MEM_RELEASE)`。
#[cfg(unix)]
fn release_block(ptr: *mut u8, len: usize) -> io::Result<()> {
    // SAFETY: (ptr, len) 是本结构体之前 mmap 的结果，只释放这一次。
    let rc = unsafe { libc::munmap(ptr as *mut libc::c_void, len) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn release_block(ptr: *mut u8, _len: usize) -> io::Result<()> {
    use windows_sys::Win32::System::Memory::{VirtualFree, MEM_RELEASE};
    // SAFETY: ptr 来自本结构体的 VirtualAlloc，dwSize=0 且只带 MEM_RELEASE 是整块释放的唯一合法形态。
    let ok = unsafe { VirtualFree(ptr as *mut core::ffi::c_void, 0, MEM_RELEASE) };
    if ok != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// unix：以匿名方式申请可读写的私有映射。
#[cfg(unix)]
fn mmap_anonymous(len: usize) -> io::Result<*mut u8> {
    // SAFETY: 失败时返回 MAP_FAILED，不持有任何资源。
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        Err(io::Error::last_os_error())
    } else {
        Ok(ptr as *mut u8)
    }
}

/// windows：`VirtualAlloc` 预留＋提交可读写页。
#[cfg(windows)]
fn mmap_anonymous(len: usize) -> io::Result<*mut u8> {
    use windows_sys::Win32::System::Memory::{
        VirtualAlloc, MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE,
    };
    // SAFETY: 匿名申请可读写私有页；失败返回空指针，不持有任何资源。
    let ptr = unsafe {
        VirtualAlloc(
            std::ptr::null(),
            len,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    if ptr.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(ptr as *mut u8)
    }
}

fn touch_every_page(base: *mut u8, len: usize, page_size: usize) {
    let mut offset = 0;
    while offset < len {
        // SAFETY: 地址落在刚申请的映射内。
        unsafe { std::ptr::write_volatile(base.add(offset), 1) };
        offset += page_size;
    }
}

#[cfg(unix)]
fn page_size() -> usize {
    // SAFETY: sysconf 只读取系统常量。
    unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as usize
}

/// windows：`GetSystemInfo` 的页大小（4 KiB 或 16 KiB（部分 ARM64），运行时读，不写死）。
#[cfg(windows)]
fn page_size() -> usize {
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法初值，GetSystemInfo 会填齐
                                                               // SAFETY: 传入有效的 SYSTEM_INFO 缓冲区。
    unsafe { GetSystemInfo(&mut info) };
    info.dwPageSize.max(1) as usize
}

#[cfg(target_os = "linux")]
fn resident_bytes() -> u64 {
    let Ok(text) = std::fs::read_to_string("/proc/self/statm") else {
        return 0;
    };
    let pages: u64 = text
        .split_ascii_whitespace()
        .nth(1)
        .and_then(|field| field.parse().ok())
        .unwrap_or(0);
    pages * page_size() as u64
}

#[cfg(target_os = "macos")]
fn resident_bytes() -> u64 {
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法的初值
                                                                        // SAFETY: 缓冲区长度与 flavor 匹配。
    let rc = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as i32,
            libc::RUSAGE_INFO_V2,
            &mut info as *mut _ as *mut libc::rusage_info_t,
        )
    };
    if rc == 0 {
        info.ri_resident_size
    } else {
        0
    }
}

/// windows：工作集（`GetProcessMemoryInfo` 的 WorkingSetSize）——当下驻留在物理内存的部分。
/// 被裁剪的页不计数，holder 补 touch 会把它拉回来（真机行为见验证 harness 的 C7 组）。
#[cfg(windows)]
fn resident_bytes() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() }; // SAFETY: 全零是合法初值
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: cb 与缓冲区长度一致；GetCurrentProcess 是当前进程伪句柄。
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok != 0 {
        counters.WorkingSetSize as u64
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIB: usize = 1024;

    #[test]
    fn holds_whole_blocks_and_reports_their_size() {
        let mut region = HoldRegion::new(64 * KIB, 3 * 64 * KIB as u64).unwrap();
        assert_eq!(region.bytes(), 3 * 64 * KIB as u64);
        // 新申请的页 touch 过，所以已经驻留（容许内核计数的零头）
        assert!(region.resident_bytes() >= 2 * 64 * KIB as u64);
        assert_eq!(
            region.resize(5 * 64 * KIB as u64).unwrap(),
            5 * 64 * KIB as u64
        );
        assert_eq!(
            region.resize(2 * 64 * KIB as u64).unwrap(),
            2 * 64 * KIB as u64
        );
        assert_eq!(region.resize(0).unwrap(), 0);
    }

    #[test]
    fn a_partial_block_is_rounded_up() {
        let mut region = HoldRegion::new(64 * KIB, 0).unwrap();
        assert_eq!(region.resize(65 * KIB as u64).unwrap(), 2 * 64 * KIB as u64);
    }

    #[test]
    fn touching_walks_the_region_and_wraps_around() {
        let mut region = HoldRegion::new(64 * KIB, 2 * 64 * KIB as u64).unwrap();
        assert_eq!(region.touch(96 * KIB as u64), 96 * KIB as u64);
        assert_eq!(region.cursor(), 96 * KIB as u64);
        assert_eq!(region.touch(64 * KIB as u64), 64 * KIB as u64);
        assert_eq!(region.cursor(), 32 * KIB as u64, "96 + 64 对 128 取余");
        let mut empty = HoldRegion::new(64 * KIB, 0).unwrap();
        assert_eq!(empty.touch(4096), 0);
    }

    #[test]
    fn memory_stays_writable_after_growing_and_shrinking() {
        let mut region = HoldRegion::new(64 * KIB, 64 * KIB as u64).unwrap();
        region.resize(200 * KIB as u64).unwrap();
        region.resize(64 * KIB as u64).unwrap();
        assert_eq!(region.touch(64 * KIB as u64), 64 * KIB as u64);
    }
}
