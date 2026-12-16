//! 时间工具。

use std::time::{SystemTime, UNIX_EPOCH};

/// 当前 Unix 时间（毫秒）。
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_is_unix_milliseconds_and_never_goes_backwards() {
        let first = now_ms();
        assert!(
            first > 1_577_836_800_000,
            "Unix 毫秒应已是 2020 年之后：{first}"
        );
        assert!(now_ms() >= first);
    }
}
