//! 平台化测试夹具（只在测试编译）。
//!
//! Windows 第一步的门槛规则（规格 §7）：两个维持开关开着就拒。存量单测的夹具大多按
//! README 默认值写成「开着」，在 Windows 上会在用例要测的那条规则之前就被 `validate`
//! 拒掉。`q` 是夹具文本与期望文本进断言前的最后一站：
//!
//! - unix：原样返回——夹具字节级不变，unix 侧零回归是构造性保证。
//! - Windows：把 `[control]` / `[memory]` 的 `enabled` 整理成 `false`（已有的开关行改掉、
//!   缺的在表头后补上、缺的表补在文末），其余文本——注释、空行、排版——原样保留。
//!
//! 夹具与期望文本过同一个函数，变换与「只改一个值」的写回可交换。`tests` 里的用例
//! 不分平台都跑：Windows CI 上验证的正是这些夹具的前提。
//! （`resguard-core` 的 config 测试持有一份同源变换，跨 crate 各持一份测试件。）

pub(crate) fn q(text: &str) -> String {
    #[cfg(windows)]
    {
        maintenance_off(text)
    }
    #[cfg(not(windows))]
    {
        text.to_owned()
    }
}

/// 变换本体。两个平台都编译：unix 上由下面的测试钉住行为，Windows 上被 `q` 直接使用。
fn maintenance_off(text: &str) -> String {
    // 预扫：两个维持表是否出现、是否已有 enabled 行（有就不在表头再补，避免重复键）
    let mut control_seen = false;
    let mut memory_seen = false;
    let mut control_has = false;
    let mut memory_has = false;
    let mut section = "";
    for line in text.lines() {
        match line.trim() {
            "[control]" => {
                control_seen = true;
                section = "control";
            }
            "[memory]" => {
                memory_seen = true;
                section = "memory";
            }
            _ if line.trim_start().starts_with('[') => section = "",
            _ => {}
        }
        if matches!(section, "control" | "memory") && is_enabled_line(line) {
            if section == "control" {
                control_has = true;
            } else {
                memory_has = true;
            }
        }
    }

    // 重排：表头后补缺的开关、开关行统一写成 false、其余行原样
    let mut out = String::with_capacity(text.len() + 48);
    section = "";
    for line in text.lines() {
        match line.trim() {
            "[control]" => {
                section = "control";
                out.push_str(line);
                out.push('\n');
                if !control_has {
                    out.push_str("enabled = false\n");
                }
                continue;
            }
            "[memory]" => {
                section = "memory";
                out.push_str(line);
                out.push('\n');
                if !memory_has {
                    out.push_str("enabled = false\n");
                }
                continue;
            }
            _ if line.trim_start().starts_with('[') => section = "",
            _ => {}
        }
        if matches!(section, "control" | "memory") && is_enabled_line(line) {
            out.push_str("enabled = false\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }

    // 缺的表补在文末（前面空一行，与 toml_edit 追加新表的排版一致）
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    for (header, seen) in [("[control]", control_seen), ("[memory]", memory_seen)] {
        if seen {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(header);
        out.push_str("\nenabled = false\n");
    }
    out
}

/// `enabled` 键行（键名两侧允许空白，值无所谓——统一改写成 false）。
fn is_enabled_line(line: &str) -> bool {
    line.contains('=')
        && line
            .trim()
            .split('=')
            .next()
            .is_some_and(|key| key.trim() == "enabled")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::config_write::{put, update};
    use resguard_core::config;
    use toml_edit::value;

    #[test]
    fn the_transform_only_touches_the_two_switches() {
        assert_eq!(
            maintenance_off("# 注释\n\n[control]\ntarget_cpu = 30.0  # 整机目标\n"),
            "# 注释\n\n[control]\nenabled = false\ntarget_cpu = 30.0  # 整机目标\n\n[memory]\nenabled = false\n",
            "缺的开关紧接表头补上，缺的表补在文末，注释与排版原样"
        );
        assert_eq!(
            maintenance_off("[memory]\nenabled = true\n"),
            "[memory]\nenabled = false\n\n[control]\nenabled = false\n",
            "已有的开关行改成 false，缺的表补上"
        );
        assert_eq!(
            maintenance_off(""),
            "[control]\nenabled = false\n\n[memory]\nenabled = false\n",
            "空文件补出两节"
        );
        assert_eq!(
            maintenance_off("[control]\nenabled = false\n"),
            "[control]\nenabled = false\n\n[memory]\nenabled = false\n",
            "已经是 false 的不再补一行"
        );
    }

    #[test]
    fn transformed_fixtures_parse_on_every_platform() {
        for text in [
            "",
            "[control]\ntarget_cpu = 30\n",
            "# 注释\n\n[control]\ntarget_cpu = 30.0  # 整机目标\n\n[api]\nhttp_enabled = true\n",
            "[memory]\nenabled = true\n",
            "[store]\nretention_days = 7\n",
        ] {
            config::parse(&maintenance_off(text)).expect(text);
        }
    }

    #[test]
    fn the_transform_commutes_with_a_value_write() {
        // 夹具变换后只改一个值，写回结果与「对期望文本做同样变换」一致：
        // 期望值不用按平台手写两份，与真实写回同源
        let fixture =
            "# 注释\n\n[control]\ntarget_cpu = 30.0  # 整机目标\n\n[api]\nhttp_enabled = true\n";
        let transformed = maintenance_off(fixture);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, &transformed).unwrap();
        let written = update(&path, |doc| put(doc, "control", "target_cpu", value(45.0)))
            .unwrap()
            .expect("文本变了");
        let expected = maintenance_off(
            "# 注释\n\n[control]\ntarget_cpu = 45.0  # 整机目标\n\n[api]\nhttp_enabled = true\n",
        );
        assert_eq!(String::from_utf8(written).unwrap(), expected);
    }
}
