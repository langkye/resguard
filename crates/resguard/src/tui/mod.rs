//! 终端面板（规格 §5.3）。`model` 是数据与按键，`view` 把模型画到终端上，`console` 管真终端，
//! `run` 是事件循环。守护进程不知道有没有人在看：面板只是一个走 Unix socket 的客户端。

pub mod console;
pub mod model;
pub mod run;
pub mod theme;
pub mod view;

// `run` 既是模块名也是入口函数名：调用侧 `tui::run(…)` 走的是值命名空间。
pub use run::run;
