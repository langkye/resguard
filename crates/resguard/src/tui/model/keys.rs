//! 面板认得的按键（`Key`）：`console` 把终端事件翻译到这里，`state::on_key` 再分派。

/// 一次按键，已经从终端事件翻译过来（翻译在 `console`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// `s`：启动或暂停控制
    Toggle,
    /// `+` 或上方向键
    Up,
    /// `-` 或下方向键
    Down,
    /// 数字键 1–5：切换时间窗
    Digit(u8),
    /// `Tab`：展示 ⇄ 配置
    SwitchView,
    /// `m`：内存启停
    Memory,
    /// `→`：内存目标调高一个百分点
    MemoryUp,
    /// `←`：内存目标调低一个百分点
    MemoryDown,
    /// `h`：HTTP 启停
    Http,
    /// `p`：运行计划启停
    Schedule,
    /// `q`：退出（编辑模式脏草稿时先确认，D-02）
    Quit,
    /// `Esc`：查看模式退出；编辑模式回查看（脏草稿时先确认，D-02）
    Escape,
    /// `Ctrl-C`：无条件强退，永不确认（A-05）
    ForceQuit,
    /// `e`：进入编辑（D-04）
    Edit,
    /// `w`：保存草稿（D-05）
    Save,
    /// `y`：确认态照办（D-02）
    Yes,
    /// `n`：确认态取消（D-02）
    No,
}
