//! TUI 的画面：把 `Model` 画到一帧上。只读模型，不做 IO。
//! 自上而下：标题行、状态两行、CPU 趋势图、内存趋势图、各核条形图、事件列表、快捷键行。
//! 图表与事件列表分掉剩下的高度，比例是 3 : 2 : 1。
//! 模式化（设计 D-12/D-13）：键行行首是模式标签；编辑模式的设置组画草稿箭头
//! （原值与箭头次要色、草稿值加粗），查看模式的设置组不画组内键位、标题下有全局说明。

use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Block, Chart, Dataset, GraphType, Paragraph};
use ratatui::Frame;
use resguard_api::proto::{HistoryPointDto, HttpView, StatusResponse};

use super::model::{Group, Mode, Model, View, Window};
use super::theme;
use crate::fmt::{bytes, pct, ratio, zone_label};
use crate::timefmt;

/// 各核条形图里，一个核条的实宽：两位序号、空格、8 格的条、空格、三位百分数和 `%`。
const METER_WIDTH: u16 = 16;
/// 相邻两格的步距：条宽加上 `meters_block` 里 `join("   ")` 的 3 列间隔。
const METER_STRIDE: u16 = METER_WIDTH + 3;
/// 各核条形图最多占几行：核很多的机器只画排得下的前几个，把高度留给图表。
const MAX_METER_ROWS: usize = 4;

/// 画一帧：展示视图沿用既有布局；设置视图按模式画四组开关与提示。
pub fn draw(frame: &mut Frame, model: &Model, now_ms: i64) {
    match model.view {
        View::Dash => draw_dash(frame, model, now_ms),
        View::Settings => draw_settings(frame, model, now_ms),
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
    frame.render_widget(keys_line(model), keys);
}

/// 设置视图：标题（查看模式带全局说明）、四组开关（编辑模式带草稿箭头与组内键位）、
/// 提示/确认、全局快捷键行（规格 §4.2 与设计 D-13）。各组高度随行数走，别裁掉说明行。
fn draw_settings(frame: &mut Frame, model: &Model, now_ms: i64) {
    let header = header_lines(model);
    let cpu = cpu_lines(model);
    let memory = memory_lines(model);
    let http = http_lines(model);
    let schedule = schedule_lines(model);
    let [header_area, cpu_area, memory_area, http_area, schedule_area, hint, keys] =
        Layout::vertical([
            Constraint::Length(header.len() as u16),
            Constraint::Length(cpu.len() as u16),
            Constraint::Length(memory.len() as u16),
            Constraint::Length(http.len() as u16),
            Constraint::Length(schedule.len() as u16),
            Constraint::Fill(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
    frame.render_widget(Paragraph::new(header), header_area);
    frame.render_widget(Paragraph::new(cpu), cpu_area);
    frame.render_widget(Paragraph::new(memory), memory_area);
    frame.render_widget(Paragraph::new(http), http_area);
    frame.render_widget(Paragraph::new(schedule), schedule_area);
    frame.render_widget(Paragraph::new(prompt_text(model, now_ms)), hint);
    frame.render_widget(keys_line(model), keys);
}

/// 设置视图的标题行；状态未到时说明在等什么，查看模式加一行全局说明（D-13）。
fn header_lines(model: &Model) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::styled(
        "ResGuard 设置",
        Style::new().add_modifier(Modifier::BOLD),
    ))];
    if model.status.is_none() {
        lines.push(Line::from("还没有拿到守护进程的状态"));
    }
    if model.mode == Mode::View {
        lines.push(Line::from("查看模式：按 e 开始编辑，改动保存后生效"));
    }
    lines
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

/// 草稿箭头（D-13）：原值与箭头用次要色，草稿值加粗（默认前景色）。
fn arrow(from: &str, to: &str) -> Vec<Span<'static>> {
    let secondary = Style::new().fg(theme::SECONDARY);
    vec![
        Span::styled(from.to_owned(), secondary),
        Span::styled(" → ".to_owned(), secondary),
        Span::styled(to.to_owned(), Style::new().add_modifier(Modifier::BOLD)),
    ]
}

/// 开关的显示：有草稿改动画箭头，否则就是当前状态。
fn bool_arrow(
    effective: bool,
    draft: Option<bool>,
    on: &'static str,
    off: &'static str,
) -> Vec<Span<'static>> {
    let current = if effective { on } else { off };
    match draft {
        Some(next) if next != effective => arrow(current, if next { on } else { off }),
        _ => vec![Span::raw(current)],
    }
}

/// 目标的显示：有草稿改动画箭头（`30.0 → 31.0`），否则就是当前值。
fn target_arrow(effective: f32, draft: Option<f32>) -> Vec<Span<'static>> {
    match draft {
        Some(next) if next != effective => arrow(&pct(effective), &pct(next)),
        _ => vec![Span::raw(pct(effective))],
    }
}

/// 组块的收尾行：编辑模式的键位提示（查看模式不画，D-13）与保存说明（D-09/D-11）。
fn group_tail(model: &Model, group: Group, keys_hint: &str) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    if model.mode == Mode::Edit {
        lines.push(Line::from(format!("  {keys_hint}")));
    }
    if let Some(note) = model.save_notes.note(group) {
        lines.push(Line::from(format!("  {note}")));
    }
    lines
}

fn cpu_lines(model: &Model) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    // Windows 第一步（规格 §7）：这一组的开关在本平台不可用，行名带上说明
    let name = if maintenance_unsupported(model) {
        "CPU 控制（本平台不可用）"
    } else {
        "CPU 控制"
    };
    match model.status.as_ref().map(|status| &status.control) {
        Some(control) => {
            let mut spans = vec![Span::raw(format!("{name}    "))];
            spans.extend(bool_arrow(
                control.enabled,
                model.draft.control_enabled,
                "运行中",
                "已暂停",
            ));
            spans.push(Span::raw("    目标 "));
            spans.extend(target_arrow(control.target_cpu, model.draft.target_cpu));
            spans.push(Span::raw(format!(
                "%（死区 {}%）{}",
                pct(control.deadband),
                unsaved(control.overridden)
            )));
            lines.push(Line::from(spans));
        }
        None => lines.push(Line::from("CPU 控制    —    目标 —")),
    }
    lines.extend(group_tail(model, Group::Control, "s 启停    +/- 目标"));
    lines
}

/// Windows 第一步（规格 §7）：平台能力不支持维持时，两组维持的行名带「本平台不可用」。
fn maintenance_unsupported(model: &Model) -> bool {
    model
        .status
        .as_ref()
        .is_some_and(|status| status.platform.maintenance == "unsupported")
}

fn memory_lines(model: &Model) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    // Windows 第一步（规格 §7）：这一组的开关在本平台不可用，行名带上说明
    let name = if maintenance_unsupported(model) {
        "内存控制（本平台不可用）"
    } else {
        "内存控制"
    };
    match model.status.as_ref().map(|status| &status.memory) {
        Some(memory) => {
            let mut spans = vec![Span::raw(format!("{name}    "))];
            spans.extend(bool_arrow(
                memory.enabled,
                model.draft.memory_enabled,
                "开启",
                "关闭",
            ));
            spans.push(Span::raw("    目标 "));
            spans.extend(target_arrow(
                memory.target_percent,
                model.draft.memory_target,
            ));
            spans.push(Span::raw(format!(
                "%（死区 {}%）{}",
                pct(memory.deadband_percent),
                unsaved(memory.overridden)
            )));
            lines.push(Line::from(spans));
        }
        None => lines.push(Line::from("内存控制    —    目标 —")),
    }
    lines.extend(group_tail(model, Group::Memory, "m 启停    ←/→ 目标"));
    lines
}

fn http_lines(model: &Model) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    match model.status.as_ref().map(|status| &status.http) {
        Some(http) => {
            let mut spans = vec![Span::raw("HTTP 服务    ")];
            spans.extend(bool_arrow(
                http.enabled,
                model.draft.http_enabled,
                "开启",
                "关闭",
            ));
            spans.push(Span::raw(format!(
                "    监听 {}{}",
                http.listen,
                unsaved(http.overridden)
            )));
            lines.push(Line::from(spans));
        }
        None => lines.push(Line::from("HTTP 服务    —    监听 —")),
    }
    // HTTP 组自带警示：这是开关的自锁语义——关掉后本界面也失联（规格 §4.2）
    lines.extend(group_tail(
        model,
        Group::Http,
        "h 启停    关闭后本界面与网页都会失联，恢复：resguard http on",
    ));
    lines
}

fn schedule_lines(model: &Model) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from("运行计划")];
    match model
        .status
        .as_ref()
        .and_then(|status| status.schedule.as_ref())
    {
        Some(schedule) => {
            let detail = crate::commands::text::schedule_text(schedule);
            match model.draft.schedule_enabled {
                Some(next) if next != schedule.enabled => {
                    let mut spans = arrow(
                        if schedule.enabled { "启用" } else { "停用" },
                        if next { "启用" } else { "停用" },
                    );
                    spans.push(Span::raw(format!("；{detail}")));
                    lines.push(Line::from(spans));
                }
                _ => lines.push(Line::from(detail)),
            }
        }
        None => lines.push(Line::from("未配置运行计划")),
    }
    lines.extend(group_tail(
        model,
        Group::Schedule,
        "p 启停    计划参数在配置文件中编辑",
    ));
    lines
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

/// 状态两行：第一行是状态，第二行是提示。确认态的问句优先（D-02：回答前一直在），
/// 否则是没过保留期的普通提示。
fn state_lines(model: &Model, now_ms: i64) -> Paragraph<'static> {
    let mut lines = vec![Line::from(state_parts(model).join("   "))];
    if let Some(s) = model.status.as_ref().and_then(|s| s.schedule.as_ref()) {
        lines.push(Line::from(format!(
            "计划 {}",
            crate::commands::text::schedule_text(s)
        )));
    }
    lines.push(Line::from(prompt_text(model, now_ms)));
    Paragraph::new(lines)
}

/// 提示行该画的一句话：确认态的问句盖过 8 秒提示。
fn prompt_text(model: &Model, now_ms: i64) -> String {
    if let Some(confirm) = model.confirm {
        return confirm.text().to_owned();
    }
    model
        .notice
        .as_ref()
        .filter(|notice| now_ms < notice.until_ms)
        .map_or_else(String::new, |notice| notice.text.clone())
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

/// 纵轴：0–100%。ratatui 的 y 轴刻度按给定顺序自下而上画，所以低位在前。
fn percent_axis() -> Axis<'static> {
    Axis::default()
        .bounds([0.0, 100.0])
        .labels(["0", "50", "100"])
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

/// 一行排得下几个核：按步距（条宽加间隔）整除。
fn per_row(width: u16) -> usize {
    usize::from(width / METER_STRIDE).max(1)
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

/// 快捷键行（D-12）：行首是模式标签。查看模式 `[查看]` 默认前景色；编辑模式 `[编辑]` /
/// `[编辑·未保存]` REVERSED+BOLD（vim `-- INSERT --` 的终端惯例，任何底色都看得清）。
/// 编辑行把四个开关并作 `s/m/h/p`、两组步进并作 `+/-/←/→`：80 列里放不下逐个展开的键行，
/// 逐键的说明在各组组内（设置视图）与 README 的键位表里。`1–5` 两模式都有效，写在文档里。
fn keys_line(model: &Model) -> Line<'static> {
    let key = Style::new().add_modifier(Modifier::BOLD);
    let mut spans = vec![mode_tag(model), Span::raw(" ")];
    match model.mode {
        Mode::View => {
            spans.extend(vec![
                Span::styled("Tab", key),
                Span::raw(" 视图   "),
                Span::styled("1–5", key),
                Span::raw(" 时间窗   "),
                Span::styled("e", key),
                Span::raw(" 编辑   "),
                Span::styled("q", key),
                Span::raw(" 退出"),
            ]);
        }
        Mode::Edit => {
            spans.extend(vec![
                Span::styled("s/m/h/p", key),
                Span::raw(" 启停  "),
                Span::styled("+/-/←/→", key),
                Span::raw(" 目标  "),
                Span::styled("w", key),
                Span::raw(" 保存  "),
                Span::styled("Tab", key),
                Span::raw(" 视图  "),
                Span::styled("Esc", key),
                Span::raw(" 完成  "),
                Span::styled("q", key),
                Span::raw(" 退出"),
            ]);
        }
    }
    Line::from(spans)
}

/// 键行行首的模式标签段（D-12）。
fn mode_tag(model: &Model) -> Span<'static> {
    match model.mode {
        Mode::View => Span::raw("[查看]"),
        Mode::Edit => Span::styled(
            if model.draft.is_clean() {
                "[编辑]"
            } else {
                "[编辑·未保存]"
            },
            Style::new().add_modifier(Modifier::BOLD | Modifier::REVERSED),
        ),
    }
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
