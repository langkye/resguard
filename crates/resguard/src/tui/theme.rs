//! TUI 的颜色。序列色与网页是同一组值（子计划 4 的执行约定）。
//! 文字一律用终端的默认前景色；颜色只给图表里的线，和事件里的错误。

use ratatui::style::Color;

/// 整机 CPU。
pub const MACHINE: Color = Color::Rgb(0x33, 0x8c, 0xed);
/// ResGuard 自身的贡献。
pub const OWN: Color = Color::Rgb(0xe7, 0x66, 0x24);
/// 次要色：坐标轴与刻度、目标线、死区的两条边。
/// 黑底、白底上对比度分别是 4.6 : 1 与 4.5 : 1——终端的底色事先不知道，只能两头都顾。
pub const SECONDARY: Color = Color::Rgb(0x76, 0x76, 0x76);
/// 事件里的错误。红在黑底、白底上都看得清。
pub const ERROR: Color = Color::Red;
