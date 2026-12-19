//! 顶层帮助的自定义渲染。
//!
//! 命令与参数的文案全部取自 `cli` 的 clap 定义（`Command` 构建后的元数据），
//! 定义改了帮助自动跟着变；这里固定的只有分段标题与版式（首行的产品名介绍
//! 存在 root 的 `about` 上，同样来自 clap 元数据）。子命令自身的帮助
//! （`resguard <cmd> -h`）仍走 clap 原生渲染。

use clap::Command as ClapCommand;

/// 非 TTY（管道）下的渲染宽度：输出稳定、不查询终端，脚本与测试可断言全文。
pub const PIPED_WIDTH: usize = 100;

/// 终端宽度探测的下限：更窄的终端也按这个宽度换行，避免逐字折行。
const MIN_TERMINAL_WIDTH: usize = 60;

/// 输出到流时的换行宽度：TTY 按终端实际宽度，否则用稳定默认值。
pub fn output_width(is_tty: bool) -> usize {
    if !is_tty {
        return PIPED_WIDTH;
    }
    match crossterm::terminal::size() {
        Ok((columns, _)) => (columns as usize).max(MIN_TERMINAL_WIDTH),
        Err(_) => PIPED_WIDTH,
    }
}

/// 顶层用法行的值部分（不带 `Usage: ` 前缀）：clap 的错误信息会自己加前缀。
pub fn usage_body(cmd: &ClapCommand) -> String {
    format!("{} <COMMAND> [OPTIONS]", cmd.get_name())
}

/// 顶层用法行：形态固定，命令名取自 clap 元数据。
pub fn usage_line(cmd: &ClapCommand) -> String {
    format!("Usage: {}", usage_body(cmd))
}

const COMMANDS_HEADING: &str = "Commands:";
const OPTIONS_HEADING: &str = "Options（全局，可写在子命令之前或之后）:";
const COMMAND_INDENT: usize = 2;
const ARGUMENT_INDENT: usize = 4;
const COLUMN_GAP: usize = 2;

/// 渲染整份顶层帮助：首行介绍、用法行、命令与内嵌参数、全局旗标。
pub fn render(cmd: &ClapCommand, width: usize) -> String {
    let mut out = String::new();
    if let Some(about) = cmd.get_about() {
        out.push_str(&about.to_string());
        out.push('\n');
    }
    out.push('\n');
    out.push_str(&usage_line(cmd));
    out.push('\n');
    out.push('\n');
    let commands = render_commands(cmd, width);
    if !commands.is_empty() {
        out.push_str(COMMANDS_HEADING);
        out.push('\n');
        out.push_str(&commands);
        out.push('\n');
    }
    out.push_str(OPTIONS_HEADING);
    out.push('\n');
    out.push_str(&render_options(cmd, width));
    out
}

/// Commands 段：每个可见子命令一行 about，其下缩进列出它的参数。
fn render_commands(cmd: &ClapCommand, width: usize) -> String {
    let subs: Vec<&ClapCommand> = cmd
        .get_subcommands()
        .filter(|sub| !sub.is_hide_set())
        .collect();
    if subs.is_empty() {
        return String::new();
    }
    let name_width = subs
        .iter()
        .map(|sub| sub.get_name().len())
        .max()
        .unwrap_or_default();
    let about_column = COMMAND_INDENT + name_width + COLUMN_GAP;
    let flag_column = ARGUMENT_INDENT + widest_flag_spec(&subs) + COLUMN_GAP;

    let mut out = String::new();
    for sub in &subs {
        let mut prefix = format!("{}{}", " ".repeat(COMMAND_INDENT), sub.get_name());
        pad_to(&mut prefix, about_column);
        let about = sub
            .get_about()
            .map(|text| text.to_string())
            .unwrap_or_default();
        out.push_str(&hanging_wrap(&prefix, &about, about_column, width));
        if let Some(values) = positional_values_line(sub) {
            out.push_str(&" ".repeat(ARGUMENT_INDENT));
            out.push_str(&values);
            out.push('\n');
        }
        for arg in sub.get_arguments() {
            if !is_listed_flag(arg) {
                continue;
            }
            let mut prefix = format!("{}{}", " ".repeat(ARGUMENT_INDENT), flag_spec(arg));
            pad_to(&mut prefix, flag_column);
            let help = arg
                .get_help()
                .map(|text| text.to_string())
                .unwrap_or_default();
            out.push_str(&hanging_wrap(&prefix, &help, flag_column, width));
        }
    }
    out
}

/// Options 段：root 的三个旗标按声明顺序（-h、-v、-V）。
fn render_options(cmd: &ClapCommand, width: usize) -> String {
    let flags: Vec<&clap::Arg> = cmd
        .get_arguments()
        .filter(|arg| arg.get_short().is_some() && arg.get_long().is_some())
        .collect();
    if flags.is_empty() {
        return String::new();
    }
    let spec_width = flags
        .iter()
        .map(|arg| short_flag_spec(arg).len())
        .max()
        .unwrap_or_default();
    let help_column = COMMAND_INDENT + spec_width + COLUMN_GAP;
    let mut out = String::new();
    for arg in flags {
        let mut prefix = format!(
            "{}{}{}",
            " ".repeat(COMMAND_INDENT),
            short_flag_spec(arg),
            value_suffix(arg)
        );
        pad_to(&mut prefix, help_column);
        let help = arg
            .get_help()
            .map(|text| text.to_string())
            .unwrap_or_default();
        out.push_str(&hanging_wrap(&prefix, &help, help_column, width));
    }
    out
}

/// 位置参数取值行：有枚举值列取值（`on | off`），否则列值名（`<COMMAND>`）；
/// 嵌套子命令（memory）列子命令名，带参数的附上值名。
fn positional_values_line(sub: &ClapCommand) -> Option<String> {
    if sub.has_subcommands() {
        let names: Vec<String> = sub
            .get_subcommands()
            .filter(|nested| !nested.is_hide_set() && nested.get_name() != "help")
            .map(|nested| match value_placeholders(nested) {
                Some(placeholders) => format!("{} {}", nested.get_name(), placeholders),
                None => nested.get_name().to_string(),
            })
            .collect();
        return (!names.is_empty()).then(|| names.join(" | "));
    }
    sub.get_arguments()
        .filter(|arg| arg.is_positional() && !arg.is_global_set())
        .map(|arg| match arg.get_possible_values() {
            values if !values.is_empty() => values
                .iter()
                .map(|value| value.get_name().to_string())
                .collect::<Vec<_>>()
                .join(" | "),
            _ => format!("<{}>", first_value_name(arg)),
        })
        .next()
}

/// 子命令自身的位置参数占位（用于嵌套子命令行，如 `target <PERCENT>`）。
fn value_placeholders(sub: &ClapCommand) -> Option<String> {
    let names: Vec<String> = sub
        .get_arguments()
        .filter(|arg| arg.is_positional() && !arg.is_global_set())
        .map(|arg| format!("<{}>", first_value_name(arg)))
        .collect();
    (!names.is_empty()).then(|| names.join(" "))
}

/// Commands 段里逐条列出的旗标：子命令自己的长旗标；全局旗标（-v/-V 已随
/// `global` 传播进来）与内建 -h 不在这里重复，只在 Options 段出现一次。
fn is_listed_flag(arg: &clap::Arg) -> bool {
    !arg.is_positional() && !arg.is_global_set() && arg.get_long() != Some("help")
}

fn flag_spec(arg: &clap::Arg) -> String {
    format!(
        "--{}{}",
        arg.get_long().unwrap_or_default(),
        value_suffix(arg)
    )
}

fn short_flag_spec(arg: &clap::Arg) -> String {
    format!(
        "-{}, --{}",
        arg.get_short().unwrap_or_default(),
        arg.get_long().unwrap_or_default()
    )
}

/// 值名后缀：带值的旗标（如 `--config <PATH>`）附上 ` <值名>`，开关不附。
/// bool 开关也会被 clap 自动填上值名，所以按 `num_args` 判断是否真带值。
fn value_suffix(arg: &clap::Arg) -> String {
    let takes_value = arg.get_num_args().is_some_and(|range| range.takes_values());
    if takes_value {
        format!(" <{}>", first_value_name(arg))
    } else {
        String::new()
    }
}

fn first_value_name(arg: &clap::Arg) -> &str {
    arg.get_value_names()
        .and_then(|names| names.first())
        .map(|name| name.as_str())
        .unwrap_or_default()
}

fn widest_flag_spec(subs: &[&ClapCommand]) -> usize {
    subs.iter()
        .flat_map(|sub| sub.get_arguments())
        .filter(|arg| is_listed_flag(arg))
        .map(|arg| flag_spec(arg).len())
        .max()
        .unwrap_or_default()
}

fn pad_to(line: &mut String, column: usize) {
    while display_width(line) < column {
        line.push(' ');
    }
}

/// 挂行折行：`prefix` 已填充到 `help_column`，文案按 `width` 折行，
/// 续行缩进回 `help_column` 对齐。中文逐字可断，ASCII 词不拆，
/// 标点不落在行首（闭合标点并入前一个字，开标点并入后一个字）。
fn hanging_wrap(prefix: &str, text: &str, help_column: usize, width: usize) -> String {
    if text.is_empty() {
        return format!("{prefix}\n");
    }
    let mut lines = Vec::new();
    let mut line = prefix.to_string();
    pad_to(&mut line, help_column);
    let mut line_width = display_width(&line);
    for atom in atoms(text) {
        let separator_width = usize::from(atom.preceded_by_space);
        if line_width + separator_width + atom.width > width && line_width > help_column {
            lines.push(std::mem::take(&mut line));
            line = " ".repeat(help_column);
            line.push_str(&atom.text);
            line_width = help_column + atom.width;
        } else {
            if atom.preceded_by_space {
                line.push(' ');
            }
            line.push_str(&atom.text);
            line_width += separator_width + atom.width;
        }
    }
    lines.push(line);
    lines.join("\n") + "\n"
}

/// 折行原子：ASCII 连续串（路径、数字、单词）整体不拆；
/// 中日韩字符逐字成原子；空格记在下一个原子的 `preceded_by_space` 上。
struct Atom {
    text: String,
    width: usize,
    preceded_by_space: bool,
}

fn atoms(text: &str) -> Vec<Atom> {
    let mut raw: Vec<Atom> = Vec::new();
    let mut pending_space = false;
    let mut ascii_run = String::new();
    for character in text.chars() {
        if character == ' ' {
            if !ascii_run.is_empty() {
                push_atom(&mut raw, std::mem::take(&mut ascii_run), pending_space);
            }
            pending_space = true;
            continue;
        }
        if char_width(character) == 1 {
            ascii_run.push(character);
        } else {
            if !ascii_run.is_empty() {
                push_atom(&mut raw, std::mem::take(&mut ascii_run), pending_space);
                // 前面的空格（若有）已随 ASCII 串一起消费，CJK 字符紧贴着它
                pending_space = false;
            }
            push_atom(&mut raw, character.to_string(), pending_space);
            pending_space = false;
        }
    }
    if !ascii_run.is_empty() {
        push_atom(&mut raw, ascii_run, pending_space);
    }
    merge_punctuation(raw)
}

fn push_atom(into: &mut Vec<Atom>, text: String, preceded_by_space: bool) {
    into.push(Atom {
        width: display_width(&text),
        text,
        preceded_by_space,
    });
}

/// 闭合标点（）、。等）并入前一个原子，开标点（（、「等）并入后一个原子，
/// 保证折行后标点不落在行首、开括号不落在行尾。
fn merge_punctuation(raw: Vec<Atom>) -> Vec<Atom> {
    const CLOSING: &str = "）」』》、。；：，！？";
    const OPENING: &str = "（「『《";
    let mut merged: Vec<Atom> = Vec::with_capacity(raw.len());
    for atom in raw {
        let is_closing = !atom.preceded_by_space && CLOSING.contains(atom.text.as_str());
        if is_closing && !merged.is_empty() {
            let last = merged.last_mut().expect("刚检查过非空");
            last.width += atom.width;
            last.text.push_str(&atom.text);
            continue;
        }
        merged.push(atom);
    }
    let mut result: Vec<Atom> = Vec::with_capacity(merged.len());
    for atom in merged.into_iter().rev() {
        let is_opening = OPENING.contains(atom.text.as_str());
        if is_opening
            && !result.is_empty()
            && !result.last().expect("刚检查过非空").preceded_by_space
        {
            let next = result.last_mut().expect("刚检查过非空");
            next.text.insert_str(0, &atom.text);
            next.width += atom.width;
            next.preceded_by_space = atom.preceded_by_space;
        } else {
            result.push(atom);
        }
    }
    result.reverse();
    result
}

/// 显示宽度：宽字符（CJK 与全角形式）按 2 列计。
/// 与 `unicode-width` 的约定一致，但不引入运行时依赖（只有测试里用它对拍）。
fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

fn char_width(character: char) -> usize {
    let code = character as u32;
    u32::from(
        (0x1100..=0x115F).contains(&code) // 谚文字母
            || (0x2E80..=0x303E).contains(&code) // CJK 部首与标点
            || (0x3041..=0x33FF).contains(&code) // 假名与 CJK 补充
            || (0x3400..=0x4DBF).contains(&code) // 扩展 A
            || (0x4E00..=0x9FFF).contains(&code) // 统一表意
            || (0xA000..=0xA4CF).contains(&code) // 彝文
            || (0xAC00..=0xD7A3).contains(&code) // 谚文音节
            || (0xF900..=0xFAFF).contains(&code) // 兼容表意
            || (0xFE30..=0xFE4F).contains(&code) // 兼容形式
            || (0xFF00..=0xFF60).contains(&code) // 全角形式
            || (0xFFE0..=0xFFE6).contains(&code) // 全角符号
            || (0x20000..=0x3FFFD).contains(&code), // 扩展 B 起
    ) as usize
        + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built() -> ClapCommand {
        crate::cli::command()
    }

    #[test]
    fn width_counts_cjk_as_two_columns() {
        assert_eq!(display_width("ab"), 2);
        assert_eq!(display_width("中文"), 4);
        assert_eq!(display_width("（），。"), 8);
        // 与 unicode-width（仅测试依赖）对拍
        use unicode_width::UnicodeWidthStr;
        for sample in [
            "ResGuard：任负载涨落，守一线不移",
            "以 JSON 输出",
            "（运行时副本）",
        ] {
            assert_eq!(display_width(sample), sample.width(), "{sample}");
        }
    }

    #[test]
    fn wrap_keeps_lines_within_the_width() {
        let text = "配置文件路径。不给则从 cwd 逐级向上找项目级配置：有 conf/resguard.runtime.toml（运行时副本）就用它";
        for width in [60, 80, 100, 120] {
            let wrapped = hanging_wrap("    --config <PATH>  ", text, 21, width);
            for line in wrapped.lines() {
                assert!(
                    display_width(line) <= width,
                    "宽度 {width} 下行超限：{line}"
                );
            }
            assert!(wrapped.ends_with('\n'));
        }
    }

    #[test]
    fn wrap_never_breaks_inside_an_ascii_word_or_before_closing_punct() {
        let text = "先复制 conf/resguard.runtime.toml（副本）再改用";
        let wrapped = hanging_wrap("  x  ", text, 5, 20);
        assert!(wrapped.contains("conf/resguard.runtime.toml"), "{wrapped}");
        for line in wrapped.lines() {
            assert!(
                !line.trim_start().starts_with('）'),
                "闭合标点不落行首：{wrapped}"
            );
            assert!(!line.ends_with("（"), "开标点不落行尾：{wrapped}");
        }
    }

    #[test]
    fn continuation_lines_align_to_the_help_column() {
        let text = "一行很长的中文说明文字需要折成多行才能放进较窄的终端宽度里继续测试对齐情况";
        let wrapped = hanging_wrap("  name  ", text, 8, 30);
        let lines: Vec<&str> = wrapped.lines().collect();
        assert!(lines.len() > 1, "{wrapped}");
        for line in &lines[1..] {
            assert!(line.starts_with(&" ".repeat(8)), "续行缩进对齐：{wrapped}");
        }
    }

    #[test]
    fn render_opens_with_the_product_line_and_usage() {
        let text = render(&built(), PIPED_WIDTH);
        assert!(text.starts_with("ResGuard："), "{text}");
        assert!(
            text.contains("Usage: resguard <COMMAND> [OPTIONS]"),
            "{text}"
        );
        assert!(text.contains(COMMANDS_HEADING), "{text}");
        assert!(text.contains(OPTIONS_HEADING), "{text}");
    }

    #[test]
    fn render_lists_the_three_global_flags_in_order() {
        let text = render(&built(), PIPED_WIDTH);
        let help_at = text.find("-h, --help").expect("有 -h");
        let version_at = text.find("-v, --version").expect("有 -v");
        let info_at = text.find("-V, --info").expect("有 -V");
        assert!(help_at < version_at && version_at < info_at, "{text}");
    }

    #[test]
    fn render_text_comes_from_the_clap_metadata() {
        let cmd = built();
        let text = render(&cmd, PIPED_WIDTH);
        // 折行会插入换行与缩进：去掉全部空白后对拍，文案内容仍须逐字来自元数据
        let squashed =
            |input: &str| -> String { input.chars().filter(|c| !c.is_whitespace()).collect() };
        let squashed_text = squashed(&text);
        for sub in cmd.get_subcommands().filter(|sub| !sub.is_hide_set()) {
            let about = sub.get_about().expect("每个子命令都有 about").to_string();
            assert!(
                squashed_text.contains(&squashed(&about)),
                "{} 的 about 缺失：\n{text}",
                sub.get_name()
            );
            for arg in sub.get_arguments().filter(|arg| is_listed_flag(arg)) {
                let help = arg.get_help().expect("旗标有帮助文案").to_string();
                assert!(
                    squashed_text.contains(&squashed(&help)),
                    "{} 的 {} 帮助缺失：\n{text}",
                    sub.get_name(),
                    flag_spec(arg)
                );
            }
        }
    }

    #[test]
    fn render_hides_the_internal_subcommand() {
        let text = render(&built(), PIPED_WIDTH);
        assert!(!text.contains("worker"), "{text}");
        assert!(!text.contains("Print help"), "{text}");
        assert!(!text.contains("Print this message"), "{text}");
    }

    #[test]
    fn render_fits_at_narrow_and_wide_widths() {
        for width in [80, 120] {
            let text = render(&built(), width);
            for line in text.lines() {
                assert!(display_width(line) <= width, "宽度 {width} 行超限：{line}");
            }
        }
    }

    #[test]
    fn positional_values_come_from_the_metadata() {
        let cmd = built();
        let http = cmd.find_subcommand("http").expect("有 http");
        assert_eq!(positional_values_line(http).as_deref(), Some("on | off"));
        let memory = cmd.find_subcommand("memory").expect("有 memory");
        assert_eq!(
            positional_values_line(memory).as_deref(),
            Some("on | off | target <PERCENT>")
        );
        let daemon = cmd.find_subcommand("daemon").expect("有 daemon");
        assert_eq!(positional_values_line(daemon), None);
    }

    #[test]
    fn output_width_falls_back_when_not_a_tty() {
        assert_eq!(output_width(false), PIPED_WIDTH);
    }
}
