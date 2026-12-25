//! 平台化测试夹具（只在测试编译）。
//!
//! `q` 是夹具文本与期望文本进断言前的最后一站。Windows 第一步时它在这里把维持开关
//! 整理成 false；第二步起全平台支持，恒等返回（unix 一直如此）。跨 crate 的同源钩子在
//! `resguard-core` 的 config 测试里也有一份（`config::tests` 的 `q`），两边同步恒等。
//! 留作后续平台化夹具需求的唯一入口：夹具与期望文本过同一个函数，变换与
//! 「只改一个值」的写回可交换。

pub(crate) fn q(text: &str) -> String {
    text.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::config_write::{put, update};
    use resguard_core::config;
    use toml_edit::value;

    #[test]
    fn fixtures_parse_on_every_platform_as_written() {
        for text in [
            "",
            "[control]\ntarget_cpu = 30\n",
            "# 注释\n\n[control]\ntarget_cpu = 30.0  # 整机目标\n\n[api]\nhttp_enabled = true\n",
            "[memory]\nenabled = true\n",
            "[store]\nretention_days = 7\n",
            "[control]\nenabled = true\n[memory]\nenabled = true\n",
        ] {
            config::parse(&q(text)).expect(text);
        }
    }

    #[test]
    fn the_hook_commutes_with_a_value_write() {
        // 夹具过钩子后只改一个值，写回结果与「对期望文本做同样处理」一致：
        // 期望值不用按平台手写两份，与真实写回同源
        let fixture =
            "# 注释\n\n[control]\ntarget_cpu = 30.0  # 整机目标\n\n[api]\nhttp_enabled = true\n";
        let hooked = q(fixture);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, &hooked).unwrap();
        let written = update(&path, |doc| put(doc, "control", "target_cpu", value(45.0)))
            .unwrap()
            .expect("文本变了");
        let expected = q(
            "# 注释\n\n[control]\ntarget_cpu = 45.0  # 整机目标\n\n[api]\nhttp_enabled = true\n",
        );
        assert_eq!(String::from_utf8(written).unwrap(), expected);
    }
}
