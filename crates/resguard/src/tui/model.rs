//! TUI 的数据模型：面板上有什么、按了什么键、该向守护进程发什么。按值进、按值出，不碰 IO。
//! 事件循环（`run`）只认这里的类型；画面（`view`）只读这里的 `Model`。

use crate::client::ClientError;
use resguard_api::proto::{
    ControlView, EventDto, HistoryPointDto, HttpView, MemoryView, StatusResponse, TargetBounds,
};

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

/// 一次按键，已经从终端事件翻译过来（翻译在 `console`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// `s`：启动或暂停控制
    Toggle,
    /// `+` 或上方向键
    Up,
    /// `-` 或下方向键
    Down,
    /// 数字键 1–5：切换时间窗
    Digit(u8),
    /// `Tab`：展示 ⇄ 配置
    SwitchView,
    /// `m`：内存启停
    Memory,
    /// `→`：内存目标调高一个百分点
    MemoryUp,
    /// `←`：内存目标调低一个百分点
    MemoryDown,
    /// `h`：HTTP 启停
    Http,
    /// `p`：运行计划启停
    Schedule,
    Quit,
}

/// 界面分区：展示（既有单屏）与配置（开关与目标）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    /// 展示视图：磁贴与趋势。
    #[default]
    Dash,
    /// 配置视图：CPU、内存与 HTTP 的开关与目标。
    Settings,
}

/// 面板要向守护进程发出的一个请求。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    SetEnabled(bool),
    SetTarget(f32),
    SetMemoryEnabled(bool),
    /// 内存目标改为该百分比
    SetMemoryTarget(f32),
    SetHttpEnabled(bool),
    SetScheduleEnabled(bool),
    /// 时间窗换了，把历史重新取一遍
    Reload,
}

/// 提示在画面上留多久。状态一秒刷新一次，提示不能被下一次刷新马上冲掉——看的人还没读完。
pub const NOTICE_MS: i64 = 8_000;

/// 状态行下面的一句话：成功的确认，或失败的原因。
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    /// 显示到这个时刻（Unix 毫秒）为止。
    pub until_ms: i64,
}

/// 面板当前的样子。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    pub status: Option<StatusResponse>,
    pub history: Vec<HistoryPointDto>,
    /// 新的在前（守护进程就是这样给的）。
    pub events: Vec<EventDto>,
    pub window: Window,
    /// 现在显示的是哪个分区。
    pub view: View,
    pub notice: Option<Notice>,
    pub should_quit: bool,
}

impl Model {
    pub fn new() -> Self {
        Self::default()
    }

    /// 换上新的状态。之前的提示过了保留期才撤，没过就留着。
    pub fn with_status(self, status: StatusResponse, now_ms: i64) -> Self {
        let notice = self.notice.filter(|notice| now_ms < notice.until_ms);
        Self {
            status: Some(status),
            notice,
            ..self
        }
    }

    pub fn with_history(self, history: Vec<HistoryPointDto>) -> Self {
        Self { history, ..self }
    }

    pub fn with_events(self, events: Vec<EventDto>) -> Self {
        Self { events, ..self }
    }

    /// 切换时间窗。旧窗口的历史不再对题，清掉等新的取回来。
    pub fn with_window(self, window: Window) -> Self {
        Self {
            window,
            history: Vec::new(),
            ..self
        }
    }

    /// 守护进程接受了控制修改：用它的应答换掉状态里的那一段，提示随即撤掉。
    pub fn apply_control(self, view: ControlView) -> Self {
        match self.status {
            Some(status) => Self {
                status: Some(StatusResponse {
                    control: view,
                    ..status
                }),
                notice: None,
                ..self
            },
            None => self,
        }
    }

    /// 守护进程接受了内存开关：用它的应答换掉状态里的那一段，提示随即撤掉。
    pub fn apply_memory(self, view: MemoryView) -> Self {
        match self.status {
            Some(status) => Self {
                status: Some(StatusResponse {
                    memory: view,
                    ..status
                }),
                notice: None,
                ..self
            },
            None => self,
        }
    }

    /// 守护进程接受了 HTTP 开关：用它的应答换掉状态里的那一段，提示随即撤掉。
    pub fn apply_http(self, view: HttpView) -> Self {
        match self.status {
            Some(status) => Self {
                status: Some(StatusResponse {
                    http: view,
                    ..status
                }),
                notice: None,
                ..self
            },
            None => self,
        }
    }

    pub fn apply_schedule(self, view: resguard_api::proto::ScheduleView) -> Self {
        match self.status {
            Some(status) => Self {
                status: Some(StatusResponse {
                    schedule: Some(view),
                    ..status
                }),
                notice: None,
                ..self
            },
            None => self,
        }
    }

    /// 在状态行下面显示一句话，留 `NOTICE_MS` 这么久。
    pub fn noted(self, message: impl Into<String>, now_ms: i64) -> Self {
        Self {
            notice: Some(Notice {
                text: message.into(),
                until_ms: now_ms + NOTICE_MS,
            }),
            ..self
        }
    }

    /// 一个请求失败了：数据留着不动，把原因写到提示行上。
    pub fn failed(self, what: &str, error: &ClientError, now_ms: i64) -> Self {
        self.noted(format!("{what}失败：{error}"), now_ms)
    }

    /// 要向守护进程取的历史区间：`now_ms` 往前一个时间窗。
    pub fn range(&self, now_ms: i64) -> (i64, i64) {
        (now_ms - self.window.ms(), now_ms)
    }

    /// 处理一次按键：新的模型，加上要发给守护进程的请求（没有就是 `None`）。
    pub fn on_key(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
        match key {
            Key::Quit => (self.quit(), None),
            Key::Digit(digit) => match Window::from_key(digit) {
                // 已经在这个窗口：不重取
                Some(window) if window != self.window => {
                    (self.with_window(window), Some(Request::Reload))
                }
                _ => (self, None),
            },
            Key::Toggle | Key::Up | Key::Down => self.control_request(key, now_ms),
            Key::SwitchView => (self.switch_view(), None),
            Key::Memory | Key::Http | Key::Schedule => self.switch_request(key, now_ms),
            Key::MemoryUp | Key::MemoryDown => self.memory_request(key, now_ms),
        }
    }

    pub fn quit(self) -> Self {
        Self {
            should_quit: true,
            ..self
        }
    }

    /// 展示 ⇄ 配置。其余一切（状态、时间窗、提示）原样保留。
    pub fn switch_view(self) -> Self {
        Self {
            view: match self.view {
                View::Dash => View::Settings,
                View::Settings => View::Dash,
            },
            ..self
        }
    }

    /// 内存与 HTTP 开关：按守护进程上一次给的值算出要发的请求。
    fn switch_request(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
        let Some(status) = self.status.as_ref() else {
            return (
                self.noted("还没有拿到守护进程的状态，稍等一下再按键。", now_ms),
                None,
            );
        };
        let request = match key {
            Key::Memory => Some(Request::SetMemoryEnabled(!status.memory.enabled)),
            Key::Http => Some(Request::SetHttpEnabled(!status.http.enabled)),
            Key::Schedule => match status.schedule.as_ref() {
                Some(s) => Some(Request::SetScheduleEnabled(!s.enabled)),
                None => {
                    return (
                        self.noted(
                            "未配置运行计划，请先在配置文件中添加 [[schedule]]。",
                            now_ms,
                        ),
                        None,
                    )
                }
            },
            _ => None,
        };
        (self, request)
    }

    /// 启停与上下键：按守护进程上一次给的值算出要发的请求。界面上的数字不在这里改。
    fn control_request(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
        let Some(control) = self.status.as_ref().map(|status| &status.control) else {
            return (
                self.noted("还没有拿到守护进程的状态，稍等一下再按键。", now_ms),
                None,
            );
        };
        let request = match key {
            Key::Toggle => Some(Request::SetEnabled(!control.enabled)),
            Key::Up => nudged(control.target_cpu, control.target_bounds.as_ref(), 1.0)
                .map(Request::SetTarget),
            Key::Down => nudged(control.target_cpu, control.target_bounds.as_ref(), -1.0)
                .map(Request::SetTarget),
            _ => None,
        };
        (self, request)
    }

    /// 内存目标键：按守护进程上一次给的值算出要发的请求。
    fn memory_request(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
        let Some(memory) = self.status.as_ref().map(|status| &status.memory) else {
            return (
                self.noted("还没有拿到守护进程的状态，稍等一下再按键。", now_ms),
                None,
            );
        };
        let request = match key {
            Key::MemoryUp => nudged(memory.target_percent, memory.target_bounds.as_ref(), 1.0)
                .map(Request::SetMemoryTarget),
            Key::MemoryDown => nudged(memory.target_percent, memory.target_bounds.as_ref(), -1.0)
                .map(Request::SetMemoryTarget),
            _ => None,
        };
        (self, request)
    }
}

/// 目标挪一步（一个百分点）。边界来自守护进程下发的 `target_bounds`（单一来源，已把死区
/// 与目标软上限并在一起）：没带边界、或下一步出界时没有可发的值。分数目标（只能来自
/// 配置文件里的值）第一步就归整到整数——整数步进让「边界上按键无动作」有唯一确定的判定。
fn nudged(target: f32, bounds: Option<&TargetBounds>, delta: f32) -> Option<f32> {
    let bounds = bounds?;
    let candidate = if delta > 0.0 {
        target.floor() + 1.0
    } else {
        target.ceil() - 1.0
    };
    let (low, high) = (bounds.low as f32, bounds.high as f32);
    (candidate >= low && candidate <= high).then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use resguard_api::proto::{ErrorBody, HttpView, MemoryView};

    const NOW_MS: i64 = 1_700_000_000_000;

    /// 守护进程说：控制开着，目标 `target_cpu`%，步进边界 1–99（全范围夹具）。
    fn at(target_cpu: f32) -> Model {
        at_with(target_cpu, TargetBounds { low: 1, high: 99 })
    }

    /// 守护进程说：控制开着，目标 `target_cpu`%，步进边界 `bounds`。
    fn at_with(target_cpu: f32, bounds: TargetBounds) -> Model {
        Model::new().with_status(
            StatusResponse {
                control: ControlView {
                    enabled: true,
                    target_cpu,
                    target_bounds: Some(bounds),
                    ..Default::default()
                },
                ..Default::default()
            },
            NOW_MS,
        )
    }

    fn control(model: &Model) -> &ControlView {
        &model.status.as_ref().expect("已有状态").control
    }

    #[test]
    fn schedule_key_waits_for_the_answer_and_explains_missing_plan() {
        let (missing, request) = at(30.0).on_key(Key::Schedule, NOW_MS);
        assert!(request.is_none());
        assert!(missing.notice.unwrap().text.contains("未配置运行计划"));
        let status = StatusResponse {
            schedule: Some(resguard_api::proto::ScheduleView {
                enabled: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let (next, request) = Model::new()
            .with_status(status, NOW_MS)
            .on_key(Key::Schedule, NOW_MS);
        assert_eq!(request, Some(Request::SetScheduleEnabled(false)));
        assert!(
            next.status
                .as_ref()
                .unwrap()
                .schedule
                .as_ref()
                .unwrap()
                .enabled
        );
        let next = next.apply_schedule(resguard_api::proto::ScheduleView::default());
        assert!(!next.status.unwrap().schedule.unwrap().enabled);
    }

    #[test]
    fn keys_become_requests_and_the_numbers_wait_for_the_daemon() {
        // 启停：发的是「取反」
        let (next, request) = at(30.0).on_key(Key::Toggle, NOW_MS);
        assert_eq!(request, Some(Request::SetEnabled(false)));
        assert!(
            next.status.as_ref().unwrap().control.enabled,
            "应答回来之前，界面上的数字不动"
        );
        // 上下键：目标每次挪 1 个百分点
        let (next, request) = at(30.0).on_key(Key::Up, NOW_MS);
        assert_eq!(request, Some(Request::SetTarget(31.0)));
        assert_eq!(control(&next).target_cpu, 30.0);
        assert_eq!(
            at(30.0).on_key(Key::Down, NOW_MS).1,
            Some(Request::SetTarget(29.0))
        );
    }

    #[test]
    fn the_target_stops_at_the_ends_of_its_range() {
        assert_eq!(
            at(99.0).on_key(Key::Up, NOW_MS).1,
            None,
            "已经在上限：没有请求可发"
        );
        assert_eq!(
            at(99.0).on_key(Key::Down, NOW_MS).1,
            Some(Request::SetTarget(98.0))
        );
        assert_eq!(at(1.0).on_key(Key::Down, NOW_MS).1, None, "已经在下限");
        assert_eq!(
            at(1.0).on_key(Key::Up, NOW_MS).1,
            Some(Request::SetTarget(2.0))
        );
    }

    #[test]
    fn the_target_stops_at_the_daemons_effective_bounds() {
        // 死区 5 加缺省软上限 90 在守护进程一侧并成 6–90：上键到 90 为止，6 之下也按不动
        let bounds = TargetBounds { low: 6, high: 90 };
        assert_eq!(
            at_with(89.0, bounds).on_key(Key::Up, NOW_MS).1,
            Some(Request::SetTarget(90.0))
        );
        assert_eq!(
            at_with(90.0, bounds).on_key(Key::Up, NOW_MS).1,
            None,
            "已经在上界：没有请求可发"
        );
        assert_eq!(
            at_with(90.0, bounds).on_key(Key::Down, NOW_MS).1,
            Some(Request::SetTarget(89.0))
        );
        assert_eq!(
            at_with(6.0, bounds).on_key(Key::Down, NOW_MS).1,
            None,
            "已经在下界：没有请求可发"
        );
        assert_eq!(
            at_with(6.0, bounds).on_key(Key::Up, NOW_MS).1,
            Some(Request::SetTarget(7.0))
        );
    }

    #[test]
    fn a_fractional_target_snaps_to_an_integer_on_the_first_step() {
        let bounds = TargetBounds { low: 6, high: 90 };
        assert_eq!(
            at_with(30.5, bounds).on_key(Key::Up, NOW_MS).1,
            Some(Request::SetTarget(31.0))
        );
        assert_eq!(
            at_with(30.5, bounds).on_key(Key::Down, NOW_MS).1,
            Some(Request::SetTarget(30.0))
        );
    }

    #[test]
    fn without_bounds_the_stepping_is_inert() {
        // 旧守护进程的应答缺 target_bounds：两头都不发请求，没有本地兜底公式
        let model = Model::new().with_status(
            StatusResponse {
                control: ControlView {
                    enabled: true,
                    target_cpu: 30.0,
                    ..Default::default()
                },
                memory: MemoryView {
                    enabled: true,
                    target_percent: 40.0,
                    ..Default::default()
                },
                ..Default::default()
            },
            NOW_MS,
        );
        assert_eq!(model.on_key(Key::Up, NOW_MS).1, None);
        assert_eq!(
            Model::new()
                .with_status(
                    StatusResponse {
                        control: ControlView {
                            enabled: true,
                            target_cpu: 30.0,
                            ..Default::default()
                        },
                        memory: MemoryView {
                            enabled: true,
                            target_percent: 40.0,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    NOW_MS,
                )
                .on_key(Key::MemoryUp, NOW_MS)
                .1,
            None
        );
    }

    #[test]
    fn keys_before_the_first_status_only_produce_a_notice() {
        let (next, request) = Model::new().on_key(Key::Toggle, NOW_MS);
        assert_eq!(request, None);
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "还没有拿到守护进程的状态，稍等一下再按键。"
        );
    }

    #[test]
    fn tab_switches_views_and_keeps_everything_else() {
        let model = at(30.0).with_window(Window::Hour6);
        let (next, request) = model.on_key(Key::SwitchView, NOW_MS);
        assert!(matches!(next.view, View::Settings));
        assert!(request.is_none());
        assert_eq!(next.window, Window::Hour6, "时间窗不丢");
        assert_eq!(control(&next).target_cpu, 30.0, "状态原样保留");
        let (next, _) = next.on_key(Key::SwitchView, NOW_MS);
        assert!(matches!(next.view, View::Dash));
    }

    #[test]
    fn m_and_h_send_the_opposite_of_the_reported_state() {
        let status = StatusResponse {
            memory: MemoryView {
                enabled: true,
                ..Default::default()
            },
            http: HttpView {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let (_, request) = Model::new()
            .with_status(status.clone(), NOW_MS)
            .on_key(Key::Memory, NOW_MS);
        assert_eq!(request, Some(Request::SetMemoryEnabled(false)));
        let (_, request) = Model::new()
            .with_status(status, NOW_MS)
            .on_key(Key::Http, NOW_MS);
        assert_eq!(request, Some(Request::SetHttpEnabled(false)));
    }

    /// 守护进程说：内存开着，目标 `target_percent`%（步进边界 1–99：全范围夹具）。
    fn at_memory(target_percent: f32) -> Model {
        Model::new().with_status(
            StatusResponse {
                memory: MemoryView {
                    enabled: true,
                    target_percent,
                    target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                    ..Default::default()
                },
                ..Default::default()
            },
            NOW_MS,
        )
    }

    #[test]
    fn right_and_left_nudge_the_memory_target_and_stop_at_the_ends() {
        let (next, request) = at_memory(40.0).on_key(Key::MemoryUp, NOW_MS);
        assert_eq!(request, Some(Request::SetMemoryTarget(41.0)));
        assert_eq!(
            next.status.as_ref().unwrap().memory.target_percent,
            40.0,
            "应答回来之前，界面上的数字不动"
        );
        assert_eq!(
            at_memory(40.0).on_key(Key::MemoryDown, NOW_MS).1,
            Some(Request::SetMemoryTarget(39.0))
        );
        assert_eq!(
            at_memory(99.0).on_key(Key::MemoryUp, NOW_MS).1,
            None,
            "上限"
        );
        assert_eq!(
            at_memory(1.0).on_key(Key::MemoryDown, NOW_MS).1,
            None,
            "下限"
        );
    }

    #[test]
    fn memory_keys_before_the_first_status_only_produce_a_notice() {
        let (next, request) = Model::new().on_key(Key::MemoryUp, NOW_MS);
        assert_eq!(request, None);
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "还没有拿到守护进程的状态，稍等一下再按键。"
        );
    }

    #[test]
    fn s_still_works_in_the_settings_view() {
        let (next, request) = at(30.0)
            .on_key(Key::SwitchView, NOW_MS)
            .0
            .on_key(Key::Toggle, NOW_MS);
        assert!(matches!(next.view, View::Settings));
        assert_eq!(request, Some(Request::SetEnabled(false)));
    }

    #[test]
    fn the_memory_and_http_answers_replace_their_own_sections() {
        let model = at(30.0);
        let model = model.apply_memory(MemoryView {
            enabled: false,
            ..Default::default()
        });
        assert!(!model.status.as_ref().unwrap().memory.enabled);
        assert_eq!(control(&model).target_cpu, 30.0, "control 段不动");
        let model = model.apply_http(HttpView {
            enabled: true,
            ..Default::default()
        });
        assert!(model.status.as_ref().unwrap().http.enabled);
        assert!(!model.status.as_ref().unwrap().memory.enabled);
    }

    #[test]
    fn the_answer_replaces_the_control_section_and_clears_the_notice() {
        let view = ControlView {
            enabled: false,
            target_cpu: 31.0,
            overridden: true,
            ..Default::default()
        };
        let next = at(30.0).noted("上一句提示", NOW_MS).apply_control(view);
        assert_eq!(
            (
                control(&next).enabled,
                control(&next).target_cpu,
                control(&next).overridden
            ),
            (false, 31.0, true)
        );
        assert_eq!(next.notice, None);
        // 连状态都还没拿到：应答无处可放，原样返回
        assert_eq!(
            Model::new().apply_control(ControlView::default()).status,
            None
        );
    }

    #[test]
    fn a_failed_request_keeps_the_data_and_explains_why() {
        let error = ClientError::Api(ErrorBody {
            code: "bad_request".into(),
            message: "必须小于 min(target_cpu, 100 − target_cpu)，实际 5".into(),
            field: "control.deadband".into(),
        });
        let next = at(30.0)
            .on_key(Key::Up, NOW_MS)
            .0
            .failed("控制请求", &error, NOW_MS);
        assert_eq!(control(&next).target_cpu, 30.0, "被拒绝的修改不留在界面上");
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "控制请求失败：control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5"
        );
        // 状态一秒来一次，提示不会被它冲掉；留满 8 秒才撤
        let still = next
            .clone()
            .with_status(StatusResponse::default(), NOW_MS + 1_000);
        assert_eq!(still.notice, next.notice);
        assert_eq!(
            next.with_status(StatusResponse::default(), NOW_MS + NOTICE_MS)
                .notice,
            None
        );
    }

    #[test]
    fn digits_switch_the_window_and_drop_the_old_history() {
        let with_history = at(30.0).with_history(vec![HistoryPointDto::default()]);
        let (next, request) = with_history.on_key(Key::Digit(1), NOW_MS);
        assert_eq!(
            (next.window, next.history.len(), request),
            (Window::Min5, 0, Some(Request::Reload))
        );
        // 默认窗口是 15 分钟；已经是这个窗口时再按 `2`，什么都不发
        assert_eq!(at(30.0).window, Window::Min15);
        assert_eq!(at(30.0).on_key(Key::Digit(2), NOW_MS).1, None);
    }

    #[test]
    fn windows_match_their_keys_and_spans() {
        assert_eq!(
            [1_u8, 2, 3, 4, 5].map(Window::from_key),
            [
                Some(Window::Min5),
                Some(Window::Min15),
                Some(Window::Hour1),
                Some(Window::Hour6),
                Some(Window::Day24)
            ]
        );
        assert_eq!((Window::from_key(0), Window::from_key(6)), (None, None));
        assert_eq!(
            Window::ALL.map(Window::ms),
            [300_000, 900_000, 3_600_000, 21_600_000, 86_400_000]
        );
        assert_eq!(
            Window::ALL.map(Window::label),
            ["5 分钟", "15 分钟", "1 小时", "6 小时", "24 小时"]
        );
        // 要向守护进程取的区间：现在往前一个窗口
        assert_eq!(
            at(30.0).range(1_700_000_000_000),
            (1_699_999_100_000, 1_700_000_000_000)
        );
    }

    #[test]
    fn quit_is_only_a_flag() {
        assert!(!at(30.0).should_quit);
        assert!(at(30.0).on_key(Key::Quit, NOW_MS).0.should_quit);
        assert!(at(30.0).quit().should_quit);
    }
}
