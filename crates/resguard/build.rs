//! 嵌入事件消息表（只在 Windows 宿主上执行——rc.exe 在宿主的 VS 工具链里）。
//!
//! 事件源 ResGuard 的 EventMessageFile 指向 exe 自身（daemon/event_source.rs 注册）。
//! exe 里没有消息模板时，查看器渲染「找不到事件 ID 描述」的本地化样板文，
//! C2e 的判据（消息 = 插入串）不可能成立。windows/resguard.rc 把消息表（模板 "%1"）
//! 嵌进 exe 的 .rsrc 段：事件 ID 0 的渲染结果就是守护进程写入的那一行日志。
//! 跨编译（如 mac 上 --target x86_64-pc-windows-msvc 的内环检查）跳过嵌入：
//! build.rs 按宿主编译，宿主不是 Windows 就没有 rc.exe 可找。

fn main() {
    println!("cargo:rerun-if-changed=windows/resguard.rc");
    println!("cargo:rerun-if-changed=windows/resguard.msg.bin");
    #[cfg(windows)]
    let _ = embed_resource::compile("windows/resguard.rc", embed_resource::NONE);
}
