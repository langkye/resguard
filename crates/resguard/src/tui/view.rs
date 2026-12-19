//! TUI 的画面：把 `Model` 画到一帧上。只读模型，不做 IO。
//! 自上而下：标题行、状态两行、CPU 趋势图、内存趋势图、各核条形图、事件列表、快捷键行。
//! 图表与事件列表分掉剩下的高度，比例是 3 : 2 : 1。

use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Block, Chart, Dataset, GraphType, Paragraph};
use ratatui::Frame;
use resguard_api::proto::{HistoryPointDto, HttpView, StatusResponse};

use super::model::{Model, View, Window};
use super::theme;
use crate::fmt::{bytes, pct, ratio, zone_label};
use crate::timefmt;

/// 各核条形图里，一个核占的列数：两位序号、空格、8 格的条、空格、`100%`。
const METER_WIDTH: u16 = 17;
/// 各核条形图最多占几行：核很多的机器只画排得下的前几个，把高度留给图表。
const MAX_METER_ROWS: usize = 4;

/// 画一帧：展示视图沿用既有布局；设置视图是三组开关与提示。
pub fn draw(frame: &mut Frame, model: &Model, now_ms: i64) {
    match model.view {
        View::Dash => draw_dash(frame, model, now_ms),
        View::Settings => draw_settings(frame, model),
    }
}

/// 展示视图：标题行、状态两行、CPU 趋势图、内存趋势图、各核条形图、事件列表、快捷键行。
fn draw_dash(frame: &mut Frame, model: &Model, now_ms: i64) {
    let cores = core_percents(model);
    let [header, state, cpu, memory, meters, events_title, events, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(
            if model.status.as_ref().is_some_and(|s| s.schedule.is_some()) {
                3
            } else {
                2
            },
        ),
        Constraint::Fill(3),
        Constraint::Fill(2),
        Constraint::Length(1 + meter_rows(cores.len(), frame.area().width) as u16),
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    // 图表借用这里的数据：数据得活得比图表久
    let charts = Charts::new(model, now_ms, dashes_in(cpu.width), dashes_in(memory.width));

    frame.render_widget(header_line(model), header);
    frame.render_widget(state_lines(model, now_ms), state);
    frame.render_widget(charts.cpu(), cpu);
    frame.render_widget(charts.memory(), memory);
    frame.render_widget(meters_block(&cores, meters.width), meters);
    frame.render_widget(Paragraph::new("事件（倒序）"), events_title);
    frame.render_widget(event_lines(model), events);
    frame.render_widget(keys_line(), keys);
}

/// 设置视图：标题、CPU／内存／HTTP 三组开关与提示、全局快捷键行（规格 §4.2）。
fn draw_settings(frame: &mut Frame, model: &Model) {
    let [header, cpu, memory, http, schedule, _hint, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(2),
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    frame.render_widget(settings_header(model), header);
    frame.render_widget(cpu_group(model), cpu);
    frame.render_widget(memory_group(model), memory);
    frame.render_widget(http_group(model), http);
    let detail = model
        .status
        .as_ref()
        .and_then(|s| s.schedule.as_ref())
        .map_or_else(
            || "未配置运行计划".into(),
            crate::commands::text::schedule_text,
        );
    frame.render_widget(
        Paragraph::new(vec![
            Line::from("运行计划"),
            Line::from(detail),
            Line::from("  p 启停    计划参数在配置文件中编辑"),
        ]),
        schedule,
    );
    frame.render_widget(keys_line(), keys);
}

/// 设置视图的标题行；状态未到时第二行说明在等什么。
fn settings_header(model: &Model) -> Paragraph<'static> {
    let mut lines = vec![Line::from(Span::styled(
        "ResGuard 设置",
        Style::new().add_modifier(Modifier::BOLD),
    ))];
    if model.status.is_none() {
        lines.push(Line::from("还没有拿到守护进程的状态"));
    }
    Paragraph::new(lines)
}

/// 设置视图里的一组：名字、当前状态、当前值，第二行是这一组的键位提示。
fn settings_group(name: &str, state: &str, detail: &str, keys: &str) -> Paragraph<'static> {
    Paragraph::new(vec![
        Line::from(format!("{name}    {state}    {detail}")),
        Line::from(format!("  {keys}")),
    ])
}

/// overridden 的文字标记：纯文本，不加色——警告色的加粗留给事件与提示行（黄字在白底终端看不见），
/// 这里只是说明「生效值与配置文件不一致」的现状。
fn unsaved(overridden: bool) -> &'static str {
    if overridden {
        "（运行时修改，未写回）"
    } else {
        ""
    }
}

fn cpu_group(model: &Model) -> Paragraph<'static> {
    let (state, detail) = match model.status.as_ref().map(|status| &status.control) {
        Some(control) => (
            if control.enabled {
                "运行中"
            } else {
                "已暂停"
            },
            format!(
                "目标 {}%（死区 {}%）{}",
                pct(control.target_cpu),
                pct(control.deadband),
                unsaved(control.overridden)
            ),
        ),
        None => ("—", "目标 —".to_owned()),
    };
    settings_group("CPU 控制", state, &detail, "s 启停    +/- 目标")
}

fn memory_group(model: &Model) -> Paragraph<'static> {
    let (state, detail) = match model.status.as_ref().map(|status| &status.memory) {
        Some(memory) => (
            if memory.enabled { "开启" } else { "关闭" },
            format!(
                "目标 {}%（死区 {}%）{}",
                pct(memory.target_percent),
                pct(memory.deadband_percent),
                unsaved(memory.overridden)
            ),
        ),
        None => ("—", "目标 —".to_owned()),
    };
    settings_group("内存控制", state, &detail, "m 启停    ←/→ 目标")
}

/// HTTP 组自带第二行警示：这是开关的自锁语义——关掉后本界面也失联（规格 §4.2）。
fn http_group(model: &Model) -> Paragraph<'static> {
    let (state, detail) = match model.status.as_ref().map(|status| &status.http) {
        Some(http) => (
            if http.enabled { "开启" } else { "关闭" },
            format!("监听 {}{}", http.listen, unsaved(http.overridden)),
        ),
        None => ("—", "监听 —".to_owned()),
    };
    settings_group(
        "HTTP 服务",
        state,
        &detail,
        "h 启停    关闭后本界面与网页都会失联，恢复：resguard http on",
    )
}

/// 一条虚线拆成几段：作图区大约每 4 格一段。边框、纵轴与刻度占去几列。
fn dashes_in(chart_width: u16) -> usize {
    usize::from(chart_width.saturating_sub(8) / 4).max(2)
}

/// 标题行：`ResGuard   CPU 31.2%（目标 30.0%，worker 2/4）   内存 25.0%（目标 40.0%，持有 1.0 GiB）`。
fn header_line(model: &Model) -> Line<'static> {
    let mut spans = vec![Span::styled(
        "ResGuard",
        Style::new().add_modifier(Modifier::BOLD),
    )];
    match model.status.as_ref() {
        Some(status) => {
            spans.push(Span::raw(format!("   CPU {}", cpu_now(status))));
            spans.push(Span::raw(format!(
                "（目标 {}%，worker {}/{}）",
                pct(status.control.target_cpu),
                status.control.workers,
                status.control.max_workers
            )));
            spans.push(Span::raw(format!("   内存 {}", memory_now(status))));
        }
        None => spans.push(Span::raw("   还没有拿到守护进程的状态")),
    }
    Line::from(spans)
}

/// 整机 CPU；还没有采样时画一个破折号。
fn cpu_now(status: &StatusResponse) -> String {
    status.snapshot.as_ref().map_or_else(
        || "—".to_owned(),
        |snapshot| format!("{}%", pct(snapshot.cpu_total)),
    )
}

fn memory_now(status: &StatusResponse) -> String {
    let Some(snapshot) = &status.snapshot else {
        return "—".to_owned();
    };
    let used = pct(ratio(snapshot.mem_used, snapshot.mem_total));
    if !status.memory.enabled {
        return format!("{used}%（维持已关闭）");
    }
    if status.memory.held_bytes == 0 {
        format!("{used}%（目标 {}%）", pct(status.memory.target_percent))
    } else {
        format!(
            "{used}%（目标 {}%，持有 {}）",
            pct(status.memory.target_percent),
            bytes(status.memory.held_bytes)
        )
    }
}

/// 状态两行：第一行是状态，第二行是提示（没有提示、或提示过了保留期时是空的）。
fn state_lines(model: &Model, now_ms: i64) -> Paragraph<'static> {
    let notice = model
        .notice
        .as_ref()
        .filter(|notice| now_ms < notice.until_ms)
        .map_or_else(String::new, |notice| notice.text.clone());
    let mut lines = vec![Line::from(state_parts(model).join("   "))];
    if let Some(s) = model.status.as_ref().and_then(|s| s.schedule.as_ref()) {
        lines.push(Line::from(format!(
            "计划 {}",
            crate::commands::text::schedule_text(s)
        )));
    }
    lines.push(Line::from(notice));
    Paragraph::new(lines)
}

fn state_parts(model: &Model) -> Vec<String> {
    let Some(status) = &model.status else {
        return vec!["正在等守护进程的第一个状态".to_owned()];
    };
    let control = &status.control;
    let mut parts = Vec::new();
    if !control.enabled {
        parts.push("控制已关闭".to_owned());
    }
    parts.push(zone_label(&control.zone).to_owned());
    parts.push(format!("预算 {:.2}", control.d));
    if control.saturated {
        parts.push("饱和：worker 已到上限".to_owned());
    }
    if control.suspended {
        parts.push("崩溃风暴：暂不增加".to_owned());
    }
    if status.paused {
        parts.push(format!("采样连续失败 {} 次，暂不增减", status.fail_streak));
    }
    parts.push(if status.store_degraded {
        "存储 降级".to_owned()
    } else {
        "存储 正常".to_owned()
    });
    parts.push(http_label(&status.http));
    parts.push(format!("时间窗 {}", model.window.label()));
    parts
}

fn http_label(http: &HttpView) -> String {
    if !http.enabled {
        return "HTTP 关".to_owned();
    }
    if http.listening {
        format!("HTTP 开 {}", http.listen)
    } else {
        "HTTP 开，但没在监听".to_owned()
    }
}

/// 这一帧里图表要画的数据。图表借用这里的数据，所以它得活过这一帧的绘制。
struct Charts {
    from: i64,
    to: i64,
    /// CPU 图的参考线：死区的两条边与目标线。
    cpu_lines: Vec<Reference>,
    /// 内存图的参考线。内存维持关着时是空的。
    memory_lines: Vec<Reference>,
    machine: Vec<(f64, f64)>,
    own: Vec<(f64, f64)>,
    memory: Vec<(f64, f64)>,
}

impl Charts {
    fn new(model: &Model, now_ms: i64, cpu_dashes: usize, memory_dashes: usize) -> Self {
        let (from, to) = model.range(now_ms);
        let control = model.status.as_ref().map(|status| &status.control);
        let memory = model.status.as_ref().map(|status| &status.memory);
        let total = model
            .status
            .as_ref()
            .and_then(|status| status.snapshot.as_ref())
            .map_or(0, |snapshot| snapshot.mem_total);
        Self {
            from,
            to,
            cpu_lines: control
                .into_iter()
                .flat_map(|control| {
                    band(control.target_cpu, control.deadband, from, to, cpu_dashes)
                })
                .collect(),
            memory_lines: memory
                .into_iter()
                .filter(|memory| memory.enabled)
                .flat_map(|memory| {
                    band(
                        memory.target_percent,
                        memory.deadband_percent,
                        from,
                        to,
                        memory_dashes,
                    )
                })
                .collect(),
            machine: line(&model.history, |point| f64::from(point.cpu_total)),
            own: line(&model.history, |point| {
                f64::from(point.load_worker + point.load_holder)
            }),
            memory: line(&model.history, |point| {
                f64::from(ratio(point.mem_used, total))
            }),
        }
    }

    /// CPU 趋势图。先画参考线，数据线画在它们上面。
    fn cpu(&self) -> Chart<'_> {
        let mut datasets: Vec<Dataset<'_>> = self
            .cpu_lines
            .iter()
            .flat_map(Reference::datasets)
            .collect();
        datasets.push(dataset(&self.machine, theme::MACHINE));
        datasets.push(dataset(&self.own, theme::OWN));
        Chart::new(datasets)
            .block(
                Block::bordered()
                    .title("CPU 趋势（%）")
                    .title_bottom(cpu_legend()),
            )
            .x_axis(self.time_axis())
            .y_axis(percent_axis())
            .legend_position(None)
    }

    /// 内存趋势图：已用内存占总量的百分比。只有一条线，不要图例。
    fn memory(&self) -> Chart<'_> {
        let mut datasets: Vec<Dataset<'_>> = self
            .memory_lines
            .iter()
            .flat_map(Reference::datasets)
            .collect();
        datasets.push(dataset(&self.memory, theme::MACHINE));
        Chart::new(datasets)
            .block(Block::bordered().title("内存趋势（已用 %）"))
            .x_axis(self.time_axis())
            .y_axis(percent_axis())
            .legend_position(None)
    }

    /// 横轴：窗口的起点、中点、终点，标本地时间。超过一小时的窗口带上日期。
    fn time_axis(&self) -> Axis<'static> {
        let dated = self.to - self.from > Window::Hour1.ms();
        let labels: Vec<Line<'static>> =
            [self.from, self.from + (self.to - self.from) / 2, self.to]
                .iter()
                .map(|&ms| {
                    let local = timefmt::local(ms);
                    Line::from(if dated {
                        local[5..16].to_owned()
                    } else {
                        local[11..16].to_owned()
                    })
                })
                .collect();
        Axis::default()
            .bounds([self.from as f64, self.to as f64])
            .labels(labels)
            .style(Style::new().fg(theme::SECONDARY))
    }
}

/// 纵轴：0–100%。
fn percent_axis() -> Axis<'static> {
    Axis::default()
        .bounds([0.0, 100.0])
        .labels(["100", "50", "0"])
        .style(Style::new().fg(theme::SECONDARY))
}

fn dataset(points: &[(f64, f64)], color: Color) -> Dataset<'_> {
    Dataset::default()
        .data(points)
        .marker(Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::new().fg(color))
}

/// `value` 随时间的折线。落在区间外的点由图表裁掉。
fn line(history: &[HistoryPointDto], value: impl Fn(&HistoryPointDto) -> f64) -> Vec<(f64, f64)> {
    history
        .iter()
        .map(|point| (point.ts as f64, value(point)))
        .collect()
}

/// 目标线与死区的两条边。先给两条边，后给目标：后面的画在上面。
fn band(center: f32, half_width: f32, from: i64, to: i64, dashes: usize) -> [Reference; 3] {
    [
        Reference::dotted(from, to, center - half_width, dashes),
        Reference::dotted(from, to, center + half_width, dashes),
        Reference::solid(from, to, center),
    ]
}

/// 一条水平参考线。图表把同一个数据集里的点依次连起来，画不了虚线：
/// 所以虚线是一段一段的，每段一组点。
struct Reference(Vec<Vec<(f64, f64)>>);

impl Reference {
    fn solid(from: i64, to: i64, value: f32) -> Self {
        Self(vec![vec![
            (from as f64, f64::from(value)),
            (to as f64, f64::from(value)),
        ]])
    }

    /// `dashes` 段「两格实、两格空」。
    fn dotted(from: i64, to: i64, value: f32, dashes: usize) -> Self {
        let span = (to - from) as f64;
        let point = |i: usize| {
            (
                from as f64 + span * i as f64 / (2 * dashes) as f64,
                f64::from(value),
            )
        };
        Self(
            (0..dashes)
                .map(|i| vec![point(2 * i), point(2 * i + 1)])
                .collect(),
        )
    }

    fn datasets(&self) -> impl Iterator<Item = Dataset<'_>> + '_ {
        self.0
            .iter()
            .map(|segment| dataset(segment, theme::SECONDARY))
    }
}

/// CPU 图的图例，画在下边框的右端。不用图表自带的：它会把文字也染成线的颜色。
fn cpu_legend() -> Line<'static> {
    let secondary = Style::new().fg(theme::SECONDARY);
    Line::from(vec![
        Span::styled("━", Style::new().fg(theme::MACHINE)),
        Span::raw(" 整机   "),
        Span::styled("━", Style::new().fg(theme::OWN)),
        Span::raw(" ResGuard 自身   "),
        Span::styled("━", secondary),
        Span::raw(" 目标   "),
        Span::styled("┄", secondary),
        Span::raw(" 死区"),
    ])
    .right_aligned()
}

fn core_percents(model: &Model) -> Vec<f32> {
    model
        .status
        .as_ref()
        .and_then(|status| status.snapshot.as_ref())
        .map_or_else(Vec::new, |snapshot| snapshot.cpu_cores.clone())
}

/// 一行排得下几个核。
fn per_row(width: u16) -> usize {
    usize::from(width / METER_WIDTH).max(1)
}

/// 条形图要占几行。
fn meter_rows(cores: usize, width: u16) -> usize {
    cores.div_ceil(per_row(width)).min(MAX_METER_ROWS)
}

fn meters_block(cores: &[f32], width: u16) -> Paragraph<'static> {
    let shown = (meter_rows(cores.len(), width) * per_row(width)).min(cores.len());
    let title = if shown < cores.len() {
        format!("各核 CPU（共 {} 个，画出前 {} 个）", cores.len(), shown)
    } else {
        format!("各核 CPU（{} 个）", cores.len())
    };
    let mut lines = vec![Line::from(title)];
    for (row, chunk) in cores[..shown].chunks(per_row(width)).enumerate() {
        let offset = row * per_row(width);
        let meters: Vec<String> = chunk
            .iter()
            .enumerate()
            .map(|(column, percent)| meter(offset + column, *percent))
            .collect();
        lines.push(Line::from(meters.join("   ")));
    }
    Paragraph::new(lines)
}

/// 一个核的条：` 0 ██████░░  75%`。
fn meter(index: usize, percent: f32) -> String {
    const CELLS: usize = 8;
    let percent = percent.clamp(0.0, 100.0);
    let filled = (percent / 100.0 * CELLS as f32).round() as usize;
    format!(
        "{index:>2} {}{} {:>3}%",
        "█".repeat(filled),
        "░".repeat(CELLS - filled),
        percent as u16
    )
}

fn event_lines(model: &Model) -> Paragraph<'static> {
    let lines: Vec<Line<'static>> = model
        .events
        .iter()
        .map(|event| {
            Line::from(vec![
                Span::raw(format!("{} [{}] ", clock(event.ts), event.kind)),
                Span::styled(event.message.clone(), event_style(&event.kind)),
            ])
        })
        .collect();
    Paragraph::new(lines)
}

/// 轻重看方括号里的字就知道。颜色只给错误再加一层：黄字在白底的终端上看不见，所以警告只加粗。
fn event_style(kind: &str) -> Style {
    match kind {
        "error" => Style::new().fg(theme::ERROR).add_modifier(Modifier::BOLD),
        "warn" => Style::new().add_modifier(Modifier::BOLD),
        _ => Style::new(),
    }
}

/// `HH:MM:SS`，本地时间。
fn clock(ms: i64) -> String {
    timefmt::local(ms)[11..19].to_owned()
}

/// 快捷键行（两视图共用）：`Tab 设置   s 启停   +/- 目标   m 内存   h HTTP   p 计划   1–5 时间窗   q 退出`。键名加粗。
fn keys_line() -> Line<'static> {
    let key = Style::new().add_modifier(Modifier::BOLD);
    Line::from(vec![
        Span::styled("Tab", key),
        Span::raw(" 设置   "),
        Span::styled("s", key),
        Span::raw(" 启停   "),
        Span::styled("+/-", key),
        Span::raw(" 目标   "),
        Span::styled("m", key),
        Span::raw(" 内存   "),
        Span::styled("h", key),
        Span::raw(" HTTP   "),
        Span::styled("p", key),
        Span::raw(" 计划   "),
        Span::styled("1–5", key),
        Span::raw(" 时间窗   "),
        Span::styled("q", key),
        Span::raw(" 退出"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::Color;
    use ratatui::Terminal;
    use resguard_api::proto::{ControlView, EventDto, MemoryView};
    use resguard_core::model::Snapshot;
    use unicode_width::UnicodeWidthStr;

    use super::super::model::{Key, NOTICE_MS};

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
                        ..Default::default()
                    },
                    memory: MemoryView {
                        enabled: true,
                        target_percent: 40.0,
                        deadband_percent: 3.0,
                        held_bytes: 1 << 30,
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
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < buffer.area.width {
                    let symbol = buffer[(x, y)].symbol();
                    line.push_str(symbol);
                    x += symbol.width().max(1) as u16;
                }
                line.trim_end().to_owned()
            })
            .collect()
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
        let text =
            render_lines(&render(&Model::new().with_status(many, NOW_MS), 100, 40)).join("\n");
        assert!(
            text.contains("各核 CPU（共 64 个，画出前 20 个）"),
            "{text}"
        );
        assert!(text.contains("19 █░░░░░░░  10%"), "{text}");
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
        let (settings, _) = base.on_key(Key::SwitchView, NOW_MS);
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
        let (flagged_model, _) = Model::new()
            .with_status(flagged, NOW_MS)
            .on_key(Key::SwitchView, NOW_MS);
        let text = render_lines(&render(&flagged_model, WIDTH, HEIGHT)).join("\n");
        assert_eq!(
            text.matches("（运行时修改，未写回）").count(),
            3,
            "三组都有标记：{text}"
        );
        // 正常状态一个标记都没有
        let (clean, _) = model().on_key(Key::SwitchView, NOW_MS);
        let text = render_lines(&render(&clean, WIDTH, HEIGHT)).join("\n");
        assert!(!text.contains("未写回"), "{text}");
    }

    #[test]
    fn the_settings_view_shows_the_three_groups_and_the_global_key_row() {
        let (model, _) = model().on_key(Key::SwitchView, NOW_MS);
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
        let (model, _) = model().on_key(Key::SwitchView, NOW_MS);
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
        let (model, _) = model.on_key(Key::SwitchView, NOW_MS);
        let text = render_lines(&render(&model, WIDTH, HEIGHT)).join("\n");
        assert!(text.contains("事件（倒序）"), "{text}");
    }

    #[test]
    fn the_keys_line_is_exact() {
        let lines = render_lines(&render(&model(), WIDTH, HEIGHT));
        assert_eq!(
            lines[usize::from(HEIGHT) - 1],
            "Tab 设置   s 启停   +/- 目标   m 内存   h HTTP   p 计划   1–5 时间窗   q 退出"
        );
    }

    #[test]
    fn a_small_terminal_keeps_the_header_the_state_and_the_keys() {
        let lines = render_lines(&render(&model(), 80, 24));
        assert!(lines[0].starts_with("ResGuard"), "{lines:?}");
        assert!(lines[1].contains("死区内"), "{lines:?}");
        assert_eq!(
            lines[23],
            "Tab 设置   s 启停   +/- 目标   m 内存   h HTTP   p 计划   1–5 时间窗   q 退出"
        );
    }
}
