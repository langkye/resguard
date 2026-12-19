//! TUI 的数据模型：面板上有什么、按了什么键、该向守护进程发什么。按值进、按值出，不碰 IO。
//! 事件循环（`run`）只认这里的类型；画面（`view`）只读这里的 `Model`。
//! 模式化（设计 D-01–D-11）：默认「查看」只读，`e` 进「编辑」改草稿，`w` 按组保存；
//! 脏草稿离开（q/Esc）先过确认态。
//!
//! 按职责分四个子模块：`window` 时间窗、`keys` 按键、`draft` 编辑草稿与保存、
//! `state` 状态与按键分派。类型都在本模块根上再导出，调用方路径不变
//! （`tui::model::Model`、`Model::on_key` 等照旧）。

mod draft;
mod keys;
mod state;
mod window;

#[cfg(test)]
mod tests;

pub use draft::{Confirm, Draft, Group, GroupAnswer, SaveNotes, SavePlan};
pub use keys::Key;
pub use state::{Mode, Model, Notice, Request, View, NOTICE_MS};
pub use window::Window;
