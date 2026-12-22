use super::*;
use std::collections::BTreeMap;

use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::style::Color;
use ratatui::Terminal;
use resguard_api::proto::{ControlView, EventDto, MemoryView, TargetBounds};
use resguard_core::model::Snapshot;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::super::model::{Key, Mode, SaveNotes, NOTICE_MS};

const NOW_MS: i64 = 1_700_000_000_000;
const WIDTH: u16 = 100;
const HEIGHT: u16 = 30;

/// 第 `i` 个历史点，在默认的 15 分钟窗口里均匀排开：CPU 从 30% 爬到 39%。
fn point(i: i32) -> HistoryPointDto {
    HistoryPointDto {
        ts: NOW_MS - 900_000 + i64::from(i) * 90_000,
        cpu_total: 30.0 + i as f32,
        mem_used: (2u64 << 30) + i as u64 * (16 << 20),
        load_worker: 20.0,
        load_holder: 0.5,
        ..Default::default()
    }
}

fn model() -> Model {
    Model::new()
        .with_status(
            StatusResponse {
                snapshot: Some(Snapshot {
                    cpu_total: 31.2,
                    cpu_cores: vec![75.0, 50.0, 0.0, 100.0],
                    mem_total: 8 << 30,
                    mem_used: 2 << 30,
                    load_worker: 21.0,
                    load_holder: 0.5,
                    ..Default::default()
                }),
                control: ControlView {
                    enabled: true,
                    target_cpu: 30.0,
                    deadband: 5.0,
                    workers: 2,
                    max_workers: 4,
                    zone: "inside".into(),
                    d: 1.5,
                    target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                    ..Default::default()
                },
                memory: MemoryView {
                    enabled: true,
                    target_percent: 40.0,
                    deadband_percent: 3.0,
                    held_bytes: 1 << 30,
                    target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                    ..Default::default()
                },
                uptime_ms: 185_000,
                ..Default::default()
            },
            NOW_MS,
        )
        .with_history((0..10).map(point).collect())
        .with_events(vec![
            EventDto {
                ts: 1_700_000_000_000,
                kind: "error".into(),
                message: "HTTP 起不来，稍后重试：端口被占用".into(),
            },
            EventDto {
                ts: 1_699_999_999_000,
                kind: "control".into(),
                message: "CPU worker 数 1 → 2（D = 1.50）".into(),
            },
            EventDto {
                ts: 1_699_999_998_000,
                kind: "warn".into(),
                message: "内存 holder 已退出，持有量清零".into(),
            },
        ])
}

/// 压一次键，拿模型。
fn press(model: Model, key: Key) -> Model {
    model.on_key(key, NOW_MS).0
}

/// 把 `model` 画到一块 `width` × `height` 的测试终端上，返回画完的缓冲区。
fn render(model: &Model, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| draw(frame, model, NOW_MS)).unwrap();
    terminal.backend().buffer().clone()
}

/// 一帧的文字：一行一个元素，去掉行尾空格。
/// 宽字符（比如中文）在缓冲区里占两格、续格是空白：按符号宽度跳过续格，拼回原文。
fn render_lines(buffer: &Buffer) -> Vec<String> {
    (0..buffer.area.height)
        .map(|y| render_lines_of_row(buffer, y).trim_end().to_owned())
        .collect()
}

/// 单行的文字（render_lines 的行版）。
fn render_lines_of_row(buffer: &Buffer, y: u16) -> String {
    let mut line = String::new();
    let mut x = 0;
    while x < buffer.area.width {
        let symbol = buffer[(x, y)].symbol();
        line.push_str(symbol);
        x += symbol.width().max(1) as u16;
    }
    line
}

/// 画着盲文点（图表里的线）、前景色是 `color` 的格子：每行几个。
fn braille_per_row(buffer: &Buffer, color: Color) -> BTreeMap<u16, usize> {
    let mut rows = BTreeMap::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            let is_line = cell
                .symbol()
                .chars()
                .any(|ch| ('\u{2800}'..='\u{28ff}').contains(&ch));
            if is_line && cell.fg == color {
                *rows.entry(y).or_insert(0) += 1;
            }
        }
    }
    rows
}

/// y 轴刻度所在行的文字：刻度画在图表内区左侧的第 1–3 列（第 0 列是边框）。
fn axis_label_at(buffer: &Buffer, y: u16) -> String {
    (1..4)
        .map(|x| buffer[(x, y)].symbol())
        .collect::<String>()
        .trim()
        .to_owned()
}

#[test]
fn the_header_sums_up_cpu_and_memory() {
    let lines = render_lines(&render(&model(), WIDTH, HEIGHT));
    assert!(lines[0].starts_with("ResGuard   CPU 31.2%（目标 30.0%，worker 2/4）   内存 25.0%（目标 40.0%，持有 1.0 GiB）"), "{lines:?}");
    let lines = render_lines(&render(&Model::new(), WIDTH, HEIGHT));
    assert!(lines[0].contains("还没有拿到"), "{lines:?}");
}

#[test]
fn the_state_line_names_the_zone_the_budget_and_the_window() {
    let lines = render_lines(&render(&model(), WIDTH, HEIGHT));
    for fragment in ["死区内", "预算 1.50", "存储 正常", "时间窗 15 分钟"] {
        assert!(
            lines[1].contains(fragment),
            "缺「{fragment}」：{:?}",
            lines[1]
        );
    }
    // 不正常的状态挨个写出来。这一行很长，所以终端给宽一点
    let flagged = StatusResponse {
        control: ControlView {
            enabled: false,
            saturated: true,
            ..Default::default()
        },
        paused: true,
        fail_streak: 10,
        store_degraded: true,
        ..Default::default()
    };
    let lines = render_lines(&render(
        &Model::new()
            .with_status(flagged, NOW_MS)
            .with_window(Window::Day24),
        200,
        HEIGHT,
    ));
    for fragment in [
        "控制已关闭",
        "饱和",
        "采样连续失败 10 次",
        "存储 降级",
        "时间窗 24 小时",
    ] {
        assert!(
            lines[1].contains(fragment),
            "缺「{fragment}」：{:?}",
            lines[1]
        );
    }
}

#[test]
fn a_notice_takes_the_second_state_line() {
    let lines = render_lines(&render(
        &model().noted("控制请求失败：范围不对", NOW_MS),
        WIDTH,
        HEIGHT,
    ));
    assert_eq!(lines[2], "控制请求失败：范围不对");
    assert_eq!(
        render_lines(&render(&model(), WIDTH, HEIGHT))[2],
        "",
        "没有提示时这一行是空的"
    );
    // 过了保留期的提示不再显示
    assert_eq!(
        render_lines(&render(
            &model().noted("过期的话", NOW_MS - NOTICE_MS),
            WIDTH,
            HEIGHT
        ))[2],
        ""
    );
}

#[test]
fn the_confirm_question_takes_the_notice_line_until_answered() {
    let confirming = press(
        press(press(press(model(), Key::Edit), Key::SwitchView), Key::Up),
        Key::Escape,
    );
    assert!(confirming.view == View::Dash, "夹具在展示视图上");
    let lines = render_lines(&render(&confirming, WIDTH, HEIGHT));
    assert!(
        lines
            .iter()
            .any(|line| line == "有未保存的修改：回到查看将丢弃草稿。y 确认，n 继续编辑"),
        "{lines:?}"
    );
    // 回答之后问句让位
    let answered = press(confirming, Key::No);
    let lines = render_lines(&render(&answered, WIDTH, HEIGHT));
    assert!(!lines.iter().any(|line| line.contains("未保存的修改")));
}

#[test]
fn charts_draw_each_series_in_its_own_color_and_the_target_as_a_line() {
    let buffer = render(&model(), WIDTH, HEIGHT);
    for color in [theme::MACHINE, theme::OWN] {
        let rows = braille_per_row(&buffer, color);
        assert!(
            rows.values().any(|&count| count >= 5),
            "没有画出 {color:?} 的线：{rows:?}"
        );
    }
    // 目标线是一条实线，横贯整行（图例里的色块只有一个字符，不够长）
    let target = braille_per_row(&buffer, theme::SECONDARY);
    assert!(
        target.values().max().copied().unwrap_or(0) >= usize::from(WIDTH) / 2,
        "目标线太短：{target:?}"
    );
}

#[test]
fn a_dashed_line_is_segments_with_gaps_and_a_solid_line_is_one() {
    assert_eq!(
        Reference::solid(0, 100, 30.0).0,
        vec![vec![(0.0, 30.0), (100.0, 30.0)]]
    );
    let dashed = Reference::dotted(0, 100, 30.0, 4).0;
    assert_eq!(dashed.len(), 4);
    assert_eq!(dashed[0], vec![(0.0, 30.0), (12.5, 30.0)]);
    assert_eq!(dashed[3], vec![(75.0, 30.0), (87.5, 30.0)]);
    assert!(
        dashed.windows(2).all(|pair| pair[0][1].0 < pair[1][0].0),
        "段与段之间要空出来"
    );
}

#[test]
fn per_core_meters_show_every_core() {
    let text = render_lines(&render(&model(), WIDTH, HEIGHT)).join("\n");
    assert!(text.contains("各核 CPU（4 个）"), "{text}");
    for meter in [
        " 0 ██████░░  75%",
        " 1 ████░░░░  50%",
        " 2 ░░░░░░░░   0%",
        " 3 ████████ 100%",
    ] {
        assert!(text.contains(meter), "缺「{meter}」：{text}");
    }
    // 核多的机器：一行 5 个、最多 4 行，只画前 20 个，并且说明画了多少
    let many = StatusResponse {
        snapshot: Some(Snapshot {
            cpu_cores: vec![10.0; 64],
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!((per_row(100), meter_rows(64, 100)), (5, 4));
    let text = render_lines(&render(&Model::new().with_status(many, NOW_MS), 100, 40)).join("\n");
    assert!(
        text.contains("各核 CPU（共 64 个，画出前 20 个）"),
        "{text}"
    );
    assert!(text.contains("19 █░░░░░░░  10%"), "{text}");
}

#[test]
fn the_percent_axis_reads_0_at_the_bottom_and_100_at_the_top() {
    let buffer = render(&model(), WIDTH, HEIGHT);
    let lines = render_lines(&buffer);
    let cpu = lines.iter().position(|l| l.contains("CPU 趋势")).unwrap();
    let memory = lines.iter().position(|l| l.contains("内存趋势")).unwrap();
    let row_of = |label: &str| {
        (cpu + 1..memory).find(|&y| axis_label_at(&buffer, u16::try_from(y).unwrap()) == label)
    };
    let hundred = row_of("100").expect("找不到刻度 100");
    let fifty = row_of("50").expect("找不到刻度 50");
    let zero = row_of("0").expect("找不到刻度 0");
    assert!(
        hundred < fifty && fifty < zero,
        "100@{hundred} 50@{fifty} 0@{zero}"
    );
}

#[test]
fn per_row_counts_by_the_real_stride_of_a_meter_row() {
    // 一格条实宽 METER_WIDTH 列，格与格之间还有 3 列空格。
    assert_eq!((per_row(178), per_row(120), per_row(80)), (9, 6, 4));
}

#[test]
fn a_row_of_meters_never_overflows_the_terminal_width() {
    // 一行 n 格占 n×步距 − (步距 − 条宽) 列（n 格条加 n−1 个 3 列间隔），
    // 宽 40..=300 都不得超出。
    let stride = usize::from(METER_STRIDE);
    let cell = usize::from(METER_WIDTH);
    for width in 40..=300u16 {
        let count = per_row(width);
        assert!(
            count * stride - (stride - cell) <= usize::from(width),
            "宽 {width} 排 {count} 格会溢出"
        );
    }
}

#[test]
fn events_are_newest_first_and_errors_stand_out() {
    let buffer = render(&model(), WIDTH, HEIGHT);
    let lines = render_lines(&buffer);
    let error_at = lines
        .iter()
        .position(|line| line.contains("[error] HTTP 起不来"))
        .expect("错误事件在列表里");
    let control_at = lines
        .iter()
        .position(|line| line.contains("[control] CPU worker 数"))
        .expect("控制事件在列表里");
    assert!(error_at < control_at, "新的在前：{lines:?}");
    assert!(
        lines[error_at].ends_with("[error] HTTP 起不来，稍后重试：端口被占用"),
        "{:?}",
        lines[error_at]
    );
    let errors: Vec<_> = buffer
        .content()
        .iter()
        .filter(|cell| cell.fg == theme::ERROR)
        .collect();
    assert!(errors.len() >= 10, "出错的那一行是红的：{errors:?}");
    assert!(
        errors
            .iter()
            .all(|cell| cell.modifier.contains(Modifier::BOLD)),
        "而且是粗体"
    );
}

#[test]
fn schedule_is_visible_on_the_dashboard_and_in_settings() {
    let base = model();
    let status = StatusResponse {
        schedule: Some(resguard_api::proto::ScheduleView {
            enabled: true,
            active: true,
            trigger: "every 2h".into(),
            duration_ms: 900_000,
            end_ms: Some(NOW_MS),
            ..Default::default()
        }),
        ..base.status.clone().unwrap()
    };
    let base = base.with_status(status, NOW_MS);
    let text = render_lines(&render(&base, WIDTH, HEIGHT)).join("\n");
    assert!(text.contains("计划") && text.contains("活跃"), "{text}");
    let settings = press(base, Key::Edit);
    let text = render_lines(&render(&settings, WIDTH, HEIGHT)).join("\n");
    assert!(
        text.contains("运行计划") && text.contains("every 2h"),
        "{text}"
    );
    assert!(text.contains("p 启停"), "{text}");
}

#[test]
fn overridden_groups_carry_the_unsaved_marker() {
    // 三组统一标（D1）：协议里的 overridden 早就有，这里把没写回的修改画出来
    let flagged = StatusResponse {
        control: ControlView {
            overridden: true,
            ..Default::default()
        },
        memory: MemoryView {
            overridden: true,
            ..Default::default()
        },
        http: HttpView {
            overridden: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let flagged_model = press(Model::new().with_status(flagged, NOW_MS), Key::SwitchView);
    let text = render_lines(&render(&flagged_model, WIDTH, HEIGHT)).join("\n");
    assert_eq!(
        text.matches("（运行时修改，未写回）").count(),
        3,
        "三组都有标记：{text}"
    );
    // 正常状态一个标记都没有
    let clean = press(model(), Key::SwitchView);
    let text = render_lines(&render(&clean, WIDTH, HEIGHT)).join("\n");
    assert!(!text.contains("未写回"), "{text}");
}

#[test]
fn the_settings_view_shows_the_four_groups_and_the_global_key_row() {
    let model = press(model(), Key::Edit);
    let text = render_lines(&render(&model, WIDTH, HEIGHT)).join("\n");
    for fragment in [
        "ResGuard 设置",
        "CPU 控制",
        "内存控制",
        "HTTP 服务",
        "恢复：resguard http on",
    ] {
        assert!(text.contains(fragment), "设置视图缺「{fragment}」：{text}");
    }
}

#[test]
fn the_settings_view_shows_live_values_and_the_dash_view_is_unchanged() {
    let model = press(model(), Key::Edit);
    let text = render_lines(&render(&model, WIDTH, HEIGHT)).join("\n");
    for fragment in [
        "运行中",
        "目标 30.0%（死区 5.0%）",
        "目标 40.0%（死区 3.0%）",
        "m 启停    ←/→ 目标",
    ] {
        assert!(text.contains(fragment), "设置视图缺「{fragment}」：{text}");
    }
    // 设置视图里没有趋势图与事件列表
    assert!(!text.contains("CPU 趋势"), "设置视图不该有趋势图：{text}");
    // Tab 回到展示视图：事件标题还在，布局没被改坏
    let model = press(model, Key::SwitchView);
    let text = render_lines(&render(&model, WIDTH, HEIGHT)).join("\n");
    assert!(text.contains("事件（倒序）"), "{text}");
}

#[test]
fn the_view_mode_settings_explain_themselves_and_drop_the_key_hints() {
    let model = press(model(), Key::SwitchView);
    assert_eq!(model.mode, Mode::View);
    let text = render_lines(&render(&model, WIDTH, HEIGHT)).join("\n");
    assert!(
        text.contains("查看模式：按 e 开始编辑，改动保存后生效"),
        "{text}"
    );
    for hint in ["s 启停", "m 启停", "h 启停", "p 启停"] {
        assert!(!text.contains(hint), "查看模式不画组内键位：{hint} 出现了");
    }
    // 数值照常显示
    assert!(text.contains("目标 30.0%（死区 5.0%）"), "{text}");
}

#[test]
fn the_edit_mode_draws_draft_arrows() {
    let base = model();
    let mut model = press(base.clone(), Key::Edit);
    model = press(model, Key::Up); // CPU 目标 → 31
    model = press(model, Key::MemoryUp); // 内存目标 → 41
    let text = render_lines(&render(&model, WIDTH, HEIGHT)).join("\n");
    assert!(
        text.contains("目标 30.0 → 31.0%（死区 5.0%）"),
        "CPU 草稿箭头：{text}"
    );
    assert!(
        text.contains("目标 40.0 → 41.0%（死区 3.0%）"),
        "内存草稿箭头：{text}"
    );
    // 开关的草稿箭头
    let mut toggled = press(base, Key::Edit);
    toggled = press(toggled, Key::Memory);
    let text = render_lines(&render(&toggled, WIDTH, HEIGHT)).join("\n");
    assert!(text.contains("开启 → 关闭"), "{text}");
}

#[test]
fn the_draft_arrow_greys_the_original_and_bolds_the_draft() {
    let model = press(press(model(), Key::Edit), Key::Up);
    let buffer = render(&model, WIDTH, HEIGHT);
    // 找到画着草稿箭头的那一行与两个格子：原值（次要色）与草稿值（加粗）
    let y = (0..buffer.area.height)
        .find(|&y| render_lines_of_row(&buffer, y).contains("30.0 → 31.0"))
        .expect("找到画箭头的行");
    let line = render_lines_of_row(&buffer, y);
    let column_of = |needle: &str| -> u16 {
        let at = line.find(needle).expect("片段在这一行");
        line[..at]
            .chars()
            .map(|c| c.width().unwrap_or(1))
            .sum::<usize>() as u16
    };
    let original = &buffer[(column_of("30.0"), y)];
    assert_eq!(original.fg, theme::SECONDARY, "原值用次要色");
    let draft = &buffer[(column_of("31.0"), y)];
    assert!(
        draft.modifier.contains(Modifier::BOLD),
        "草稿值加粗：{draft:?}"
    );
}

#[test]
fn a_rejected_group_gets_its_own_note_line() {
    let base = press(press(model(), Key::Edit), Key::Up);
    let noted = Model {
        save_notes: SaveNotes {
            control: Some(
                "保存被拒：control.target_cpu：必须小于 min(target_cpu, 100 − target_cpu)，实际 5"
                    .into(),
            ),
            ..SaveNotes::default()
        },
        ..base
    };
    let text = render_lines(&render(&noted, WIDTH, HEIGHT)).join("\n");
    assert!(
        text.contains(
            "  保存被拒：control.target_cpu：必须小于 min(target_cpu, 100 − target_cpu)，实际 5"
        ),
        "{text}"
    );
    // D-11 的「已生效但未写回」说明同样画在组里
    let unwritten = Model {
        save_notes: SaveNotes {
            memory: Some("已生效，但未写回配置文件（重启后回到文件值）".into()),
            ..SaveNotes::default()
        },
        ..press(model(), Key::Edit)
    };
    let text = render_lines(&render(&unwritten, WIDTH, HEIGHT)).join("\n");
    assert!(
        text.contains("  已生效，但未写回配置文件（重启后回到文件值）"),
        "{text}"
    );
}

#[test]
fn the_keys_line_is_exact_per_mode() {
    // 查看模式
    let lines = render_lines(&render(&model(), WIDTH, HEIGHT));
    assert_eq!(
        lines[usize::from(HEIGHT) - 1],
        "[查看] Tab 视图   1–5 时间窗   e 编辑   q 退出"
    );
    // 编辑模式（干净）与有草稿的变体
    let editing = press(model(), Key::Edit);
    let lines = render_lines(&render(&editing, WIDTH, HEIGHT));
    assert_eq!(
        lines[usize::from(HEIGHT) - 1],
        "[编辑] s/m/h/p 启停  +/-/←/→ 目标  w 保存  Tab 视图  Esc 完成  q 退出"
    );
    let dirty = press(editing, Key::Up);
    let lines = render_lines(&render(&dirty, WIDTH, HEIGHT));
    assert_eq!(
        lines[usize::from(HEIGHT) - 1],
        "[编辑·未保存] s/m/h/p 启停  +/-/←/→ 目标  w 保存  Tab 视图  Esc 完成  q 退出"
    );
}

#[test]
fn the_mode_tag_is_reversed_and_bold_in_edit_mode() {
    let editing = press(model(), Key::Edit);
    let buffer = render(&editing, WIDTH, HEIGHT);
    let last = buffer.area.height - 1;
    for x in 0..2 {
        let cell = &buffer[(x, last)];
        assert!(
            cell.modifier.contains(Modifier::REVERSED) && cell.modifier.contains(Modifier::BOLD),
            "[编辑] 标签要 REVERSED+BOLD：({x}, {last}) 是 {cell:?}"
        );
    }
    // 查看模式是默认前景色
    let buffer = render(&model(), WIDTH, HEIGHT);
    let cell = &buffer[(0, buffer.area.height - 1)];
    assert_eq!(cell.modifier, Modifier::empty());
}

#[test]
fn a_small_terminal_keeps_the_header_the_state_and_the_keys() {
    let lines = render_lines(&render(&model(), 80, 24));
    assert!(lines[0].starts_with("ResGuard"), "{lines:?}");
    assert!(lines[1].contains("死区内"), "{lines:?}");
    assert_eq!(lines[23], "[查看] Tab 视图   1–5 时间窗   e 编辑   q 退出");
    // 编辑模式的键行在 80 列里也放得下（设计风险表的对策）
    let editing = press(press(model(), Key::Edit), Key::Up);
    let lines = render_lines(&render(&editing, 80, 24));
    assert!(
        lines[23].starts_with("[编辑·未保存] s/m/h/p 启停"),
        "{:?}",
        lines[23]
    );
    assert!(lines[23].ends_with("q 退出"), "{:?}", lines[23]);
    // 100×30 的设置视图：四组俱全
    let text = render_lines(&render(&editing, 100, 30)).join("\n");
    for group in ["CPU 控制", "内存控制", "HTTP 服务", "运行计划"] {
        assert!(text.contains(group), "缺「{group}」：{text}");
    }
}
