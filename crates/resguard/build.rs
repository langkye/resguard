//! 嵌入事件消息表（按编译目标门控：只有 windows-msvc 目标执行）。
//!
//! 事件源 ResGuard 的 EventMessageFile 指向 exe 自身（daemon/event_source.rs 注册）。
//! exe 里没有消息模板时，查看器渲染「找不到事件 ID 描述」的本地化样板文，
//! C2e 的判据（消息 = 插入串）不可能成立。windows/resguard.rc 把消息表（模板 "%1"）
//! 嵌进 exe 的 .rsrc 段：事件 ID 0 的渲染结果就是守护进程写入的那一行日志。
//!
//! build.rs 永远按宿主编译，宿主门 #[cfg(windows)] 会让交叉编译（macOS/Linux 上
//! --target x86_64-pc-windows-msvc）永远跳过嵌入，所以这里改看 Cargo 注入的目标
//! 环境变量：非 windows-msvc 目标（两个 musl、macOS 原生）不嵌资源。宿主找不到
//! 资源编译器（Windows 宿主的 rc.exe、交叉宿主的 llvm-rc / windres）时打
//! cargo:warning、构建照常成功——产物诚实缺席 .rsrc 段，Event Log 渲染退回样板文。

use std::env;

fn main() {
    println!("cargo:rerun-if-changed=windows/resguard.rc");
    println!("cargo:rerun-if-changed=windows/resguard.msg.bin");
    if !is_windows_msvc_target() {
        return;
    }
    match embed_resource::compile("windows/resguard.rc", embed_resource::NONE) {
        // 目标门控已排除非 Windows 目标；这里的 NotWindows 只是兜底
        embed_resource::CompilationResult::Ok | embed_resource::CompilationResult::NotWindows => {}
        embed_resource::CompilationResult::NotAttempted(why)
        | embed_resource::CompilationResult::Failed(why) => {
            println!("cargo:warning=未嵌入事件消息表（exe 无 .rsrc 段，Event Log 渲染会退回「找不到事件 ID 描述」样板文）：{why}");
        }
    }
}

/// Cargo 给 build.rs 注入 CARGO_CFG_TARGET_OS / CARGO_CFG_TARGET_ENV（描述被编译
/// 目标，与宿主无关）。仓库的 Windows 目标只有 msvc ABI；其余目标没有 .rsrc 概念。
fn is_windows_msvc_target() -> bool {
    env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
}
