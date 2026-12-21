//! 展示格式（Prometheus text exposition format 0.0.4）的严格校验器：`/metrics` 的输出规则
//! 与它的测试、外部核验共用这一份（单一来源）。只做文本解析，不做任何 IO。

/// 解析出来的一个样本：指标名、标签（按出现顺序）与值。
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub name: String,
    pub labels: Vec<(String, String)>,
    pub value: f64,
}

/// 一个 metric family：HELP 原文与组内全部样本。
#[derive(Debug, Clone, PartialEq)]
pub struct Family {
    pub name: String,
    pub help: String,
    pub samples: Vec<Sample>,
}

/// 本端点输出的严格校验器：按 0.0.4 的规则逐行解析，返回按出现顺序的组列表，不合规则处带行号报错。
/// 测试与外部核验共用这一份规则（单一来源）：
///
/// - 结尾恰好一个换行；除结尾外没有空行，行首行尾没有多余空白，全文没有 `\r`；
/// - 每组先 HELP 后 TYPE，各恰好一次；类型只认 gauge；样本只能跟在本组的 HELP/TYPE 之后；
/// - 指标名 `[a-zA-Z_:][a-zA-Z0-9_:]*`，标签名 `[a-zA-Z_][a-zA-Z0-9_]*`；
/// - 标签值只认 `\\`、`\"`、`\n` 三种转义；键不重复；同组内标签集不重复；
/// - 值是可解析的浮点（含 NaN / +Inf / -Inf），不带时间戳；
/// - 每组至少一个样本；不认 HELP/TYPE 以外的注释行。
pub fn parse_exposition(text: &str) -> Result<Vec<Family>, String> {
    if text.contains('\r') {
        return Err("全文里出现了 \\r".to_owned());
    }
    if !text.ends_with('\n') {
        return Err("结尾缺少换行".to_owned());
    }
    if text.ends_with("\n\n") {
        return Err("结尾多了一个空行".to_owned());
    }
    let mut families: Vec<Family> = Vec::new();
    // 每组到哪一步了：(HELP 已见, TYPE 已见, 已有样本)。
    let mut progress: Vec<(String, (bool, bool, bool))> = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    for (index, line) in lines[..lines.len() - 1].iter().enumerate() {
        let no = index + 1;
        if line.is_empty() || line.trim() != *line {
            return Err(format!("第 {no} 行：空行或行首行尾有多余空白"));
        }
        if let Some(rest) = line.strip_prefix('#') {
            let rest = rest
                .strip_prefix(' ')
                .ok_or(format!("第 {no} 行：# 后要有空格"))?;
            let (kind, rest) = rest
                .split_once(' ')
                .ok_or(format!("第 {no} 行：注释行不完整"))?;
            match kind {
                "HELP" => {
                    let (name, doc) = rest
                        .split_once(' ')
                        .ok_or(format!("第 {no} 行：HELP 缺少说明文字"))?;
                    valid_metric_name(name).ok_or(format!("第 {no} 行：指标名 {name} 不合法"))?;
                    if help_has_a_bad_escape(doc) {
                        return Err(format!("第 {no} 行：HELP 里只认 \\\\ 与 \\n 转义"));
                    }
                    if progress.iter().any(|(seen, _)| seen == name) {
                        return Err(format!("第 {no} 行：{name} 的 HELP/TYPE 已出现过"));
                    }
                    progress.push((name.to_owned(), (true, false, false)));
                    families.push(Family {
                        name: name.to_owned(),
                        help: doc.to_owned(),
                        samples: Vec::new(),
                    });
                }
                "TYPE" => {
                    let (name, kind) = rest
                        .split_once(' ')
                        .ok_or(format!("第 {no} 行：TYPE 缺少类型"))?;
                    valid_metric_name(name).ok_or(format!("第 {no} 行：指标名 {name} 不合法"))?;
                    if kind != "gauge" {
                        return Err(format!(
                            "第 {no} 行：{name} 的类型是 {kind}，本端点只输出 gauge"
                        ));
                    }
                    let entry = progress
                        .iter_mut()
                        .find(|(seen, _)| seen == name)
                        .ok_or(format!("第 {no} 行：{name} 的 TYPE 没有先行的 HELP"))?;
                    let (_, state) = entry;
                    if state.1 {
                        return Err(format!("第 {no} 行：{name} 的 TYPE 重复"));
                    }
                    if state.2 {
                        return Err(format!("第 {no} 行：{name} 的 TYPE 出现在样本之后"));
                    }
                    state.1 = true;
                }
                other => return Err(format!("第 {no} 行：不认识的注释行 #{other}")),
            }
            continue;
        }
        // 样本行：名字与可选的标签段之后一个空格，值是其余全部（标签值里可以有空白）
        let Some(at) = value_position(line) else {
            return Err(format!("第 {no} 行：样本行缺少值"));
        };
        let head = &line[..at];
        let value = &line[at + 1..];
        if value.is_empty() || value.contains(' ') {
            return Err(format!("第 {no} 行：值缺失或带空格"));
        }
        let parsed: f64 = value
            .parse()
            .map_err(|_| format!("第 {no} 行：值 {value} 不是可解析的浮点"))?;
        let (name, labels) =
            split_head(head).map_err(|message| format!("第 {no} 行：{message}"))?;
        valid_metric_name(&name).ok_or(format!("第 {no} 行：指标名 {name} 不合法"))?;
        let position = progress
            .iter()
            .position(|(seen, _)| *seen == name)
            .ok_or(format!("第 {no} 行：{name} 的样本没有先行的 HELP/TYPE"))?;
        let (_, state) = &mut progress[position];
        if !state.1 {
            return Err(format!("第 {no} 行：{name} 的样本出现在 TYPE 之前"));
        }
        state.2 = true;
        let mut sorted = labels.clone();
        sorted.sort();
        if families[position].samples.iter().any(|sample| {
            let mut existing = sample.labels.clone();
            existing.sort();
            existing == sorted
        }) {
            return Err(format!("第 {no} 行：{name} 的标签集重复"));
        }
        families[position].samples.push(Sample {
            name,
            labels,
            value: parsed,
        });
    }
    for (name, (_, _, sampled)) in &progress {
        if !sampled {
            return Err(format!("{name} 只有 HELP/TYPE，没有样本"));
        }
    }
    if families.is_empty() {
        return Err("没有任何组".to_owned());
    }
    Ok(families)
}

/// 样本行里值开始的位置：名字与标签段之后那个空格的下标。引号里可以有任意字符；
/// 引号外的 `}` 收束标签段。找不到合法结构（没有名字、标签段没闭合、后面不是单个空格）是 `None`。
/// 逐字节扫：UTF-8 的续字节不会和这里的 ASCII 记号混淆。
fn value_position(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let name_byte = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b':';
    let mut index = 0;
    while index < bytes.len() && name_byte(bytes[index]) {
        index += 1;
    }
    if index == 0 {
        return None;
    }
    if bytes.get(index) == Some(&b'{') {
        index += 1;
        let mut in_quotes = false;
        let mut escaped = false;
        while index < bytes.len() {
            let byte = bytes[index];
            if escaped {
                escaped = false;
            } else if in_quotes && byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_quotes = !in_quotes;
            } else if byte == b'}' && !in_quotes {
                break;
            }
            index += 1;
        }
        index += 1; // 越过 `}`；没有遇到时已经到结尾，下面的判断自然落空
    }
    (bytes.get(index) == Some(&b' ')).then_some(index)
}

/// HELP 文本里的反斜杠后面只能跟反斜杠或 n。
fn help_has_a_bad_escape(doc: &str) -> bool {
    let characters: Vec<char> = doc.chars().collect();
    (0..characters.len()).any(|index| {
        characters[index] == '\\'
            && characters
                .get(index + 1)
                .is_none_or(|next| *next != '\\' && *next != 'n')
    })
}

/// 样本行的前半段 → (指标名, 标签)。带标签时必须以 `}` 收尾。
fn split_head(head: &str) -> Result<(String, Vec<(String, String)>), String> {
    let Some(open) = head.find('{') else {
        return Ok((head.to_owned(), Vec::new()));
    };
    let name = &head[..open];
    let inner = head[open + 1..]
        .strip_suffix('}')
        .ok_or_else(|| "标签段没有以 } 收尾".to_owned())?;
    if inner.is_empty() {
        return Err("标签段是空的".to_owned());
    }
    let mut labels: Vec<(String, String)> = Vec::new();
    let mut rest = inner;
    while !rest.is_empty() {
        let (key, tail) = rest.split_once('=').ok_or("标签缺少 =")?;
        if !valid_label_name(key) {
            return Err(format!("标签名 {key} 不合法"));
        }
        let tail = tail.strip_prefix('"').ok_or("标签值没有以引号开始")?;
        let mut value = String::new();
        let mut consumed = 0;
        let mut closed = false;
        let mut characters = tail.char_indices();
        while let Some((at, character)) = characters.next() {
            match character {
                '\\' => {
                    let (_, next) = characters.next().ok_or("转义写在标签值的结尾")?;
                    match next {
                        '\\' => value.push('\\'),
                        '"' => value.push('"'),
                        'n' => value.push('\n'),
                        other => return Err(format!("不认识的转义 \\{other}")),
                    }
                }
                '"' => {
                    consumed = at + 1;
                    closed = true;
                    break;
                }
                other => value.push(other),
            }
        }
        if !closed {
            return Err("标签值没有闭合的引号".to_owned());
        }
        if labels.iter().any(|(seen, _)| seen == key) {
            return Err(format!("标签 {key} 重复"));
        }
        labels.push((key.to_owned(), value));
        rest = &tail[consumed..];
        if let Some(next) = rest.strip_prefix(',') {
            if next.is_empty() {
                return Err("标签段结尾多了逗号".to_owned());
            }
            rest = next;
        } else if !rest.is_empty() {
            return Err("标签之间要有逗号".to_owned());
        }
    }
    Ok((name.to_owned(), labels))
}

fn valid_metric_name(name: &str) -> Option<()> {
    let mut characters = name.chars();
    let first = characters.next()?;
    (first.is_ascii_alphabetic() || first == '_' || first == ':')
        .then(|| characters.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':'))?
        .then_some(())
}

fn valid_label_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && characters.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一组合法的最小文本：一组 HTTP 开关（值 0）。
    fn minimal() -> String {
        "# HELP resguard_http_enabled HTTP 面板开关。\n# TYPE resguard_http_enabled gauge\nresguard_http_enabled 0\n".to_owned()
    }

    #[test]
    fn the_parser_accepts_label_values_with_spaces_and_commas() {
        let families =
            parse_exposition("# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"x, y=1\"} 2\n").unwrap();
        assert_eq!(families[0].samples[0].labels[0].1, "x, y=1");
        assert_eq!(families[0].samples[0].value, 2.0);
    }

    #[test]
    fn the_parser_accepts_the_special_value_spellings() {
        let families = parse_exposition(
            "# HELP a_b 组。\n# TYPE a_b gauge\na_b{kind=\"nan\"} NaN\na_b{kind=\"inf\"} +Inf\na_b{kind=\"neg\"} -Inf\na_b{kind=\"exp\"} 1e3\n",
        )
        .unwrap();
        let values: Vec<f64> = families[0]
            .samples
            .iter()
            .map(|sample| sample.value)
            .collect();
        assert!(values[0].is_nan());
        assert_eq!(values[1], f64::INFINITY);
        assert_eq!(values[2], f64::NEG_INFINITY);
        assert_eq!(values[3], 1000.0);
    }

    #[test]
    fn the_parser_unescapes_label_values() {
        let families =
            parse_exposition("# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\\\\b\\\"c\\nd\"} 1\n")
                .unwrap();
        assert_eq!(families[0].samples[0].labels[0].1, "a\\b\"c\nd");
    }

    #[test]
    fn the_parser_rejects_each_break_of_the_rules() {
        let base = minimal();
        let cases: Vec<(String, &str)> = vec![
            (base.trim_end().to_owned(), "结尾缺少换行"),
            (format!("{base}\n"), "结尾多了一个空行"),
            (base.replace('\n', "\n\n"), "空行"),
            (base.replace('\n', "\r\n"), "\\r"),
            (
                base.replace(
                    "# HELP resguard_http_enabled ",
                    "# TYPE resguard_http_enabled gauge\n# HELP resguard_http_enabled ",
                ),
                "TYPE 在 HELP 前",
            ),
            (
                base.replace(
                    "# TYPE resguard_http_enabled gauge",
                    "# TYPE resguard_http_enabled counter",
                ),
                "类型不是 gauge",
            ),
            (
                base.replace("# TYPE resguard_http_enabled gauge\n", ""),
                "样本出现在 TYPE 之前",
            ),
            (
                format!("{base}# TYPE resguard_http_enabled gauge\n"),
                "TYPE 重复",
            ),
            (format!("{base}resguard_http_enabled 1\n"), "标签集重复"),
            (
                "# HELP 9bad 名字。\n# TYPE 9bad gauge\n9bad 1\n".to_owned(),
                "指标名以数字开头",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na-b 1\n".to_owned(),
                "样本名带连字符",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{9k=\"v\"} 1\n".to_owned(),
                "标签名以数字开头",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=v} 1\n".to_owned(),
                "标签值没引号",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\"b\"} 1\n".to_owned(),
                "引号没转义",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\\tb\"} 1\n".to_owned(),
                "不认识的转义",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\",k=\"b\"} 1\n".to_owned(),
                "标签重复",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\"} abc\n".to_owned(),
                "值不是浮点",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\"} \n".to_owned(),
                "值缺失",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\" 1\n".to_owned(),
                "标签段没收尾",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{} 1\n".to_owned(),
                "空标签段",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\na_b{k=\"a\",} 1\n".to_owned(),
                "结尾逗号",
            ),
            (
                "# HELP a_b 组。\n# TYPE a_b gauge\n# 注释\na_b 1\n".to_owned(),
                "别的注释行",
            ),
            (
                "# HELP a_b 组。\\q\n# TYPE a_b gauge\na_b 1\n".to_owned(),
                "HELP 里的坏转义",
            ),
            ("# HELP a_b 组。\n# TYPE a_b gauge\n".to_owned(), "没有样本"),
            ("a_b 1\n".to_owned(), "没有 HELP/TYPE"),
        ];
        for (broken, what) in cases {
            let error = parse_exposition(&broken).unwrap_err();
            assert!(!error.is_empty(), "{what}：错误信息为空");
        }
    }
}
