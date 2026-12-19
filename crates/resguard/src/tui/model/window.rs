//! 面板的时间窗（`Window`）：规格 §5.3 的快捷键 `1`–`5`。

/// 时间窗：规格 §5.3 的快捷键 `1`–`5`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Window {
    Min5,
    /// 面板打开时的窗口。
    #[default]
    Min15,
    Hour1,
    Hour6,
    Day24,
}

impl Window {
    /// 顺序即快捷键的次序。
    pub const ALL: [Window; 5] = [
        Window::Min5,
        Window::Min15,
        Window::Hour1,
        Window::Hour6,
        Window::Day24,
    ];

    /// 数字键 `digit`（1–5）对应的时间窗；别的数字是 `None`。
    pub fn from_key(digit: u8) -> Option<Self> {
        match digit {
            1 => Some(Self::Min5),
            2 => Some(Self::Min15),
            3 => Some(Self::Hour1),
            4 => Some(Self::Hour6),
            5 => Some(Self::Day24),
            _ => None,
        }
    }

    /// 窗口跨度（毫秒）。
    pub fn ms(self) -> i64 {
        match self {
            Self::Min5 => 5 * 60_000,
            Self::Min15 => 15 * 60_000,
            Self::Hour1 => 3_600_000,
            Self::Hour6 => 6 * 3_600_000,
            Self::Day24 => 24 * 3_600_000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Min5 => "5 分钟",
            Self::Min15 => "15 分钟",
            Self::Hour1 => "1 小时",
            Self::Hour6 => "6 小时",
            Self::Day24 => "24 小时",
        }
    }
}
