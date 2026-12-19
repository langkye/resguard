//! TUI 的数据模型：面板上有什么、按了什么键、该向守护进程发什么。按值进、按值出，不碰 IO。
//! 事件循环（`run`）只认这里的类型；画面（`view`）只读这里的 `Model`。
//! 模式化（设计 D-01–D-11）：默认「查看」只读，`e` 进「编辑」改草稿，`w` 按组保存；
//! 脏草稿离开（q/Esc）先过确认态。

use crate::client::ClientError;
use resguard_api::proto::{
    ControlPatch, ControlView, EventDto, HistoryPointDto, HttpPatch, HttpView, MemoryPatch,
    MemoryView, Patch, SchedulePatch, ScheduleView, StatusResponse, TargetBounds,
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
    /// `q`：退出（编辑模式脏草稿时先确认，D-02）
    Quit,
    /// `Esc`：查看模式退出；编辑模式回查看（脏草稿时先确认，D-02）
    Escape,
    /// `Ctrl-C`：无条件强退，永不确认（A-05）
    ForceQuit,
    /// `e`：进入编辑（D-04）
    Edit,
    /// `w`：保存草稿（D-05）
    Save,
    /// `y`：确认态照办（D-02）
    Yes,
    /// `n`：确认态取消（D-02）
    No,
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

/// 面板的模式（D-01）：默认「查看」只读；`e` 进「编辑」，改动进草稿，`w` 保存。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    View,
    Edit,
}

/// 编辑模式的草稿（D-03）：只记改过的字段，`None` = 没改。不随状态刷新而变——
/// 外部改动只影响「原值」一侧的显示与保存时的比对。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Draft {
    pub control_enabled: Option<bool>,
    pub target_cpu: Option<f32>,
    pub memory_enabled: Option<bool>,
    pub memory_target: Option<f32>,
    pub http_enabled: Option<bool>,
    pub schedule_enabled: Option<bool>,
}

impl Draft {
    /// 全部字段都没改：草稿干净。
    pub fn is_clean(&self) -> bool {
        *self == Self::default()
    }

    /// `w` 要发什么（D-07）：只含有改动的组，组内合并成一个补丁；与生效值相同的字段
    /// 不带走（外部可能已经改成了草稿里的值）。组的先后顺序由 `SavePlan` 的字段给出。
    fn save_plan(&self, status: Option<&StatusResponse>) -> SavePlan {
        let control = status.map(|status| &status.control).and_then(|control| {
            let enabled = self.control_enabled.filter(|&v| v != control.enabled);
            let target_cpu = self.target_cpu.filter(|&v| v != control.target_cpu);
            (enabled.is_some() || target_cpu.is_some()).then(|| ControlPatch {
                enabled: enabled.map(|v| Patch::Set(Some(v))).unwrap_or(Patch::Keep),
                target_cpu: target_cpu
                    .map(|v| Patch::Set(Some(v)))
                    .unwrap_or(Patch::Keep),
            })
        });
        let memory = status.map(|status| &status.memory).and_then(|memory| {
            let enabled = self.memory_enabled.filter(|&v| v != memory.enabled);
            let target_percent = self.memory_target.filter(|&v| v != memory.target_percent);
            (enabled.is_some() || target_percent.is_some()).then(|| MemoryPatch {
                enabled: enabled.map(|v| Patch::Set(Some(v))).unwrap_or(Patch::Keep),
                target_percent: target_percent
                    .map(|v| Patch::Set(Some(v)))
                    .unwrap_or(Patch::Keep),
            })
        });
        let http = status.map(|status| &status.http).and_then(|http| {
            self.http_enabled
                .filter(|&v| v != http.enabled)
                .map(|v| HttpPatch {
                    enabled: Patch::Set(Some(v)),
                })
        });
        let schedule = status
            .and_then(|status| status.schedule.as_ref())
            .and_then(|schedule| {
                self.schedule_enabled
                    .filter(|&v| v != schedule.enabled)
                    .map(|v| SchedulePatch {
                        enabled: Patch::Set(Some(v)),
                    })
            });
        SavePlan {
            control,
            memory,
            http,
            schedule,
        }
    }
}

/// `w` 产出的保存清单（D-07）：最多四组、固定顺序 control → memory → http → schedule，
/// 每组最多一个合并的补丁。`None` 的组不发。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavePlan {
    pub control: Option<ControlPatch>,
    pub memory: Option<MemoryPatch>,
    pub http: Option<HttpPatch>,
    pub schedule: Option<SchedulePatch>,
}

impl SavePlan {
    /// 一组都不发（草稿干净，或改的值与生效值全都一致）。
    fn is_empty(&self) -> bool {
        self.control.is_none()
            && self.memory.is_none()
            && self.http.is_none()
            && self.schedule.is_none()
    }
}

/// 四个配置组：保存的固定顺序（D-07），也是设置视图的组序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Control,
    Memory,
    Http,
    Schedule,
}

/// 守护进程对一组的应答，`group_saved` 收。
#[derive(Debug, PartialEq)]
pub enum GroupAnswer {
    Control(ControlView),
    Memory(MemoryView),
    Http(HttpView),
    Schedule(ScheduleView),
}

/// 编辑模式里离开的确认（D-02）：回答前提示行一直画着，不是 8 秒提示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirm {
    /// `Esc`：放弃草稿，回查看模式。
    DiscardDraft,
    /// `q`：放弃草稿，退出面板。
    QuitUnsaved,
}

impl Confirm {
    /// 画在提示行位置的问句（D-02）。
    pub fn text(self) -> &'static str {
        match self {
            Self::DiscardDraft => "有未保存的修改：回到查看将丢弃草稿。y 确认，n 继续编辑",
            Self::QuitUnsaved => "有未保存的修改：退出将丢弃草稿。y 确认退出，n 继续编辑",
        }
    }
}

/// 各组最近一次保存的结果说明（D-09/D-11）：被拒的原因，或「已生效但未写回」的提醒，
/// 画在各自组块里；改这组的草稿、或离开编辑模式时清掉。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SaveNotes {
    pub control: Option<String>,
    pub memory: Option<String>,
    pub http: Option<String>,
    pub schedule: Option<String>,
}

impl SaveNotes {
    /// 记下（或清掉）一组的说明。
    fn with_result(mut self, group: Group, note: Option<String>) -> Self {
        match group {
            Group::Control => self.control = note,
            Group::Memory => self.memory = note,
            Group::Http => self.http = note,
            Group::Schedule => self.schedule = note,
        }
        self
    }

    /// 用户又动了这一组：上一轮的保存说明不再适用。
    fn cleared(self, group: Group) -> Self {
        self.with_result(group, None)
    }

    /// 这一组的说明（画在组块里的一行）。
    pub fn note(&self, group: Group) -> Option<&str> {
        match group {
            Group::Control => self.control.as_deref(),
            Group::Memory => self.memory.as_deref(),
            Group::Http => self.http.as_deref(),
            Group::Schedule => self.schedule.as_deref(),
        }
    }
}

/// 面板要向守护进程发出的一个请求。
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// 时间窗换了，把历史重新取一遍
    Reload,
    /// `w`：把草稿按组保存。`run` 按 `SavePlan` 的固定顺序发 PUT（D-07）。
    SaveDraft(SavePlan),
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
    /// 现在在哪个模式（D-01）。
    pub mode: Mode,
    /// 编辑模式的草稿（D-03）；查看模式下恒为空。
    pub draft: Draft,
    /// 等回答的确认（D-02）；平时是 `None`。
    pub confirm: Option<Confirm>,
    /// 各组最近一次保存的说明（D-09/D-11）。
    pub save_notes: SaveNotes,
    pub notice: Option<Notice>,
    pub should_quit: bool,
}

impl Model {
    pub fn new() -> Self {
        Self::default()
    }

    /// 换上新的状态。之前的提示过了保留期才撤，没过就留着。
    /// 草稿、模式与确认都不动（D-03：外部改动只影响原值一侧）。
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

    pub fn apply_schedule(self, view: ScheduleView) -> Self {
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
        // Ctrl-C 是无条件的强退通道（A-05）：确认态里也算数
        if key == Key::ForceQuit {
            return (self.quit(), None);
        }
        // 确认态吞掉所有键，只认 y/Esc（照办）与 n（取消）（D-02）
        if self.confirm.is_some() {
            return (self.answer_confirm(key), None);
        }
        match key {
            // 上面已经提前处理过，这里再列一次让分派完整
            Key::ForceQuit => (self.quit(), None),
            Key::Digit(digit) => match Window::from_key(digit) {
                // 已经在这个窗口：不重取
                Some(window) if window != self.window => {
                    (self.with_window(window), Some(Request::Reload))
                }
                _ => (self, None),
            },
            Key::SwitchView => (self.switch_view(), None),
            Key::Quit => match self.mode {
                // 编辑模式里带着脏草稿退出：先确认（D-02/D-06）
                Mode::Edit if !self.draft.is_clean() => (self.ask(Confirm::QuitUnsaved), None),
                _ => (self.quit(), None),
            },
            Key::Escape => match self.mode {
                Mode::Edit if !self.draft.is_clean() => (self.ask(Confirm::DiscardDraft), None),
                // Esc 完成：干净的编辑态直接回查看（A-03）
                Mode::Edit => (self.finish_edit(), None),
                // 查看模式的 Esc 保持「退出面板」（A-02）
                Mode::View => (self.quit(), None),
            },
            Key::Edit => match self.mode {
                Mode::View => (self.begin_edit(), None),
                Mode::Edit => (self, None),
            },
            Key::Save => match self.mode {
                Mode::Edit => self.save_request(now_ms),
                // 查看模式没有草稿可保存：无操作，键行也不宣传它（D-05）
                Mode::View => (self, None),
            },
            // 确认态之外的 y/n 没有含义
            Key::Yes | Key::No => (self, None),
            Key::Toggle
            | Key::Up
            | Key::Down
            | Key::Memory
            | Key::MemoryUp
            | Key::MemoryDown
            | Key::Http
            | Key::Schedule => {
                if key == Key::Schedule
                    && self
                        .status
                        .as_ref()
                        .and_then(|status| status.schedule.as_ref())
                        .is_none()
                {
                    return (
                        self.noted(
                            "未配置运行计划，请先在配置文件中添加 [[schedule]]。",
                            now_ms,
                        ),
                        None,
                    );
                }
                match self.mode {
                    Mode::View => (self.noted("只读模式：按 e 进入编辑后修改", now_ms), None),
                    Mode::Edit => (self.edit_draft(key, now_ms), None),
                }
            }
        }
    }

    pub fn quit(self) -> Self {
        Self {
            should_quit: true,
            ..self
        }
    }

    /// 展示 ⇄ 配置。其余一切（状态、时间窗、提示、模式、草稿）原样保留。
    pub fn switch_view(self) -> Self {
        Self {
            view: match self.view {
                View::Dash => View::Settings,
                View::Settings => View::Dash,
            },
            ..self
        }
    }

    /// `e` 进编辑（D-04）：在展示视图上顺手切到设置视图，新手只有一条路；
    /// 想对着趋势图调目标的用户 `Tab` 回展示视图，草稿保留。
    fn begin_edit(self) -> Self {
        Self {
            mode: Mode::Edit,
            view: View::Settings,
            ..self
        }
    }

    /// Esc 从干净的编辑态回查看（D-02）：编辑会话结束，保存说明一并收走。
    fn finish_edit(self) -> Self {
        Self {
            mode: Mode::View,
            save_notes: SaveNotes::default(),
            ..self
        }
    }

    /// 进入确认态（D-02）。
    fn ask(self, confirm: Confirm) -> Self {
        Self {
            confirm: Some(confirm),
            ..self
        }
    }

    /// 确认态里的一次按键：`y`/`Esc` 照办，`n` 取消，别的吞掉（D-02）。
    fn answer_confirm(self, key: Key) -> Self {
        let Some(confirm) = self.confirm else {
            return self;
        };
        match key {
            Key::Yes | Key::Escape => match confirm {
                Confirm::DiscardDraft => self.discard_draft(),
                Confirm::QuitUnsaved => self.quit(),
            },
            Key::No => Self {
                confirm: None,
                ..self
            },
            _ => self,
        }
    }

    /// 确认清空：丢弃草稿，回查看模式。编辑会话的痕迹（保存说明）一并收走。
    fn discard_draft(self) -> Self {
        Self {
            mode: Mode::View,
            draft: Draft::default(),
            confirm: None,
            save_notes: SaveNotes::default(),
            ..self
        }
    }

    /// `w`（D-05/D-07）：干净草稿只有一句提示；有改动给按固定顺序、组内合并的保存清单。
    fn save_request(self, now_ms: i64) -> (Self, Option<Request>) {
        let plan = self.draft.save_plan(self.status.as_ref());
        if plan.is_empty() {
            // 草稿里的值都与生效值一致（外部已经改过）：当没改处理，草稿顺势清空
            let quiet = Self {
                draft: Draft::default(),
                ..self
            };
            return (quiet.noted("没有要保存的修改", now_ms), None);
        }
        (self, Some(Request::SaveDraft(plan)))
    }

    /// 编辑模式里的配置键（D-03）：改的是草稿，不发请求。每一步在提示行上
    /// 说一句「生效值 → 草稿值」；步进出界没有动作（与面板体验批同口径）。
    fn edit_draft(self, key: Key, now_ms: i64) -> Self {
        let Some(status) = self.status.as_ref() else {
            return self.noted("还没有拿到守护进程的状态，稍等一下再按键。", now_ms);
        };
        let draft = self.draft;
        // 只会收到八个配置键（`on_key` 分派）；
        // 列全键而不是 `_`，分派表改了这里跟着编译错误走。
        let (draft, notice) = match key {
            Key::Toggle => {
                let current = draft.control_enabled.unwrap_or(status.control.enabled);
                let next = !current;
                let value = (next != status.control.enabled).then_some(next);
                (
                    Draft {
                        control_enabled: value,
                        ..draft
                    },
                    Some(draft_notice(
                        "CPU 维持",
                        control_state(status.control.enabled),
                        control_state(next),
                        value.is_none(),
                    )),
                )
            }
            Key::Up => step_draft(
                draft.target_cpu,
                status.control.target_cpu,
                status.control.target_bounds.as_ref(),
                1.0,
                "CPU 目标",
            )
            .map_or((draft, None), |(value, notice)| {
                (
                    Draft {
                        target_cpu: value,
                        ..draft
                    },
                    Some(notice),
                )
            }),
            Key::Down => step_draft(
                draft.target_cpu,
                status.control.target_cpu,
                status.control.target_bounds.as_ref(),
                -1.0,
                "CPU 目标",
            )
            .map_or((draft, None), |(value, notice)| {
                (
                    Draft {
                        target_cpu: value,
                        ..draft
                    },
                    Some(notice),
                )
            }),
            Key::Memory => {
                let current = draft.memory_enabled.unwrap_or(status.memory.enabled);
                let next = !current;
                let value = (next != status.memory.enabled).then_some(next);
                (
                    Draft {
                        memory_enabled: value,
                        ..draft
                    },
                    Some(draft_notice(
                        "内存维持",
                        switch_state(status.memory.enabled),
                        switch_state(next),
                        value.is_none(),
                    )),
                )
            }
            Key::MemoryUp => step_draft(
                draft.memory_target,
                status.memory.target_percent,
                status.memory.target_bounds.as_ref(),
                1.0,
                "内存目标",
            )
            .map_or((draft, None), |(value, notice)| {
                (
                    Draft {
                        memory_target: value,
                        ..draft
                    },
                    Some(notice),
                )
            }),
            Key::MemoryDown => step_draft(
                draft.memory_target,
                status.memory.target_percent,
                status.memory.target_bounds.as_ref(),
                -1.0,
                "内存目标",
            )
            .map_or((draft, None), |(value, notice)| {
                (
                    Draft {
                        memory_target: value,
                        ..draft
                    },
                    Some(notice),
                )
            }),
            Key::Http => {
                let current = draft.http_enabled.unwrap_or(status.http.enabled);
                let next = !current;
                let value = (next != status.http.enabled).then_some(next);
                (
                    Draft {
                        http_enabled: value,
                        ..draft
                    },
                    Some(draft_notice(
                        "HTTP 服务",
                        switch_state(status.http.enabled),
                        switch_state(next),
                        value.is_none(),
                    )),
                )
            }
            // 未配置计划时提示不变（设计 §3 的备注）
            Key::Schedule => match status.schedule.as_ref() {
                None => {
                    return self.noted(
                        "未配置运行计划，请先在配置文件中添加 [[schedule]]。",
                        now_ms,
                    )
                }
                Some(schedule) => {
                    let current = draft.schedule_enabled.unwrap_or(schedule.enabled);
                    let next = !current;
                    let value = (next != schedule.enabled).then_some(next);
                    (
                        Draft {
                            schedule_enabled: value,
                            ..draft
                        },
                        Some(draft_notice(
                            "运行计划",
                            schedule_state(schedule.enabled),
                            schedule_state(next),
                            value.is_none(),
                        )),
                    )
                }
            },
            Key::Digit(_)
            | Key::SwitchView
            | Key::Quit
            | Key::Escape
            | Key::ForceQuit
            | Key::Edit
            | Key::Save
            | Key::Yes
            | Key::No => unreachable!("配置键之外的键不会走到这里"),
        };
        // 又动了这一组：上一轮的保存说明不再适用（D-09）。没有动作的按键
        // （出界、没有边界）不算动过，说明留着。
        let touched = Self {
            draft,
            save_notes: if notice.is_some() {
                self.save_notes.cleared(group_of(key))
            } else {
                self.save_notes
            },
            ..self
        };
        match notice {
            Some(text) => touched.noted(text, now_ms),
            // 数值在边界上时没有动作，也不让上一条成功提示伪装成这次操作的结果。
            None => Self {
                notice: None,
                ..touched
            },
        }
    }

    /// 一组保存成功（D-08/D-11）：应答换掉状态里对应段，清掉该组的草稿字段；
    /// 应答 `overridden` 时这一组留一句「已生效但未写回」的说明。
    pub fn group_saved(self, group: Group, answer: GroupAnswer) -> Self {
        let (model, overridden) = match answer {
            GroupAnswer::Control(view) => {
                let overridden = view.overridden;
                (self.apply_control(view), overridden)
            }
            GroupAnswer::Memory(view) => {
                let overridden = view.overridden;
                (self.apply_memory(view), overridden)
            }
            GroupAnswer::Http(view) => {
                let overridden = view.overridden;
                (self.apply_http(view), overridden)
            }
            GroupAnswer::Schedule(view) => {
                let overridden = view.overridden;
                (self.apply_schedule(view), overridden)
            }
        };
        let draft = match group {
            Group::Control => Draft {
                control_enabled: None,
                target_cpu: None,
                ..model.draft
            },
            Group::Memory => Draft {
                memory_enabled: None,
                memory_target: None,
                ..model.draft
            },
            Group::Http => Draft {
                http_enabled: None,
                ..model.draft
            },
            Group::Schedule => Draft {
                schedule_enabled: None,
                ..model.draft
            },
        };
        Self {
            draft,
            save_notes: model
                .save_notes
                .with_result(group, overridden.then(|| UNWRITTEN_NOTE.to_owned())),
            ..model
        }
    }

    /// 一组被拒（D-09）：草稿原样保留，原因记在这一组的说明行上。
    pub fn group_rejected(self, group: Group, error: &ClientError) -> Self {
        Self {
            save_notes: self
                .save_notes
                .with_result(group, Some(format!("保存被拒：{error}"))),
            ..self
        }
    }

    /// 保存收尾（D-08/D-09/D-10/D-11）：把结果写到提示行；面板留在编辑模式。
    pub fn save_summarized(
        self,
        saved: usize,
        rejected: usize,
        aborted: Option<&ClientError>,
        unwritten: bool,
        now_ms: i64,
    ) -> Self {
        let tail = if unwritten {
            "；有修改未写回"
        } else {
            ""
        };
        let text = if let Some(error) = aborted {
            format!("保存中断：{error}；草稿保留")
        } else if rejected == 0 {
            format!("已保存 {saved} 组修改{tail}")
        } else {
            format!("保存完成：{saved} 组成功，{rejected} 组被拒（见各组说明）；被拒的修改保留在草稿{tail}")
        };
        self.noted(text, now_ms)
    }
}

/// D-11 的组内说明：保存成功但没写回配置文件（写回失败，或无配置文件的内置默认实例）。
const UNWRITTEN_NOTE: &str = "已生效，但未写回配置文件（重启后回到文件值）";

/// 一个配置键落在哪一组（D-07 的组序）。
fn group_of(key: Key) -> Group {
    match key {
        Key::Toggle | Key::Up | Key::Down => Group::Control,
        Key::Memory | Key::MemoryUp | Key::MemoryDown => Group::Memory,
        Key::Http => Group::Http,
        Key::Schedule => Group::Schedule,
        _ => unreachable!("配置键之外的键不会走到这里"),
    }
}

/// 草稿里一步目标步进：从「草稿值或生效值」挪一步；挪不动（出界或没边界）是 `None`。
/// 挪回与生效值相同的那一步会把字段清掉（D-03）。
fn step_draft(
    draft_value: Option<f32>,
    effective: f32,
    bounds: Option<&TargetBounds>,
    delta: f32,
    what: &str,
) -> Option<(Option<f32>, String)> {
    let base = draft_value.unwrap_or(effective);
    let next = nudged(base, bounds, delta)?;
    let cleared = next == effective;
    Some((
        (next != effective).then_some(next),
        draft_notice(what, &pct(effective), &pct(next), cleared),
    ))
}

/// 草稿一步的提示：`CPU 目标 30.0 → 31.0（未保存）`；改回生效值的那一步说明草稿已清。
fn draft_notice(what: &str, from: &str, to: &str, cleared: bool) -> String {
    if cleared {
        format!("{what}已改回 {to}（与生效值一致）")
    } else {
        format!("{what} {from} → {to}（未保存）")
    }
}

/// CPU 维持的开关用语（与设置视图同一套）。
fn control_state(enabled: bool) -> &'static str {
    if enabled {
        "运行中"
    } else {
        "已暂停"
    }
}

/// 内存与 HTTP 的开关用语。
fn switch_state(enabled: bool) -> &'static str {
    if enabled {
        "开启"
    } else {
        "关闭"
    }
}

/// 运行计划的开关用语。
fn schedule_state(enabled: bool) -> &'static str {
    if enabled {
        "启用"
    } else {
        "停用"
    }
}

/// 百分比一位小数（与 `crate::fmt::pct` 同一口径；模型层自成一体，不牵展示模块）。
fn pct(value: f32) -> String {
    format!("{value:.1}")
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

    /// 压一次键，拿模型。
    fn press(model: Model, key: Key) -> Model {
        model.on_key(key, NOW_MS).0
    }

    /// 已在编辑模式的 `at(target_cpu)`。
    fn editing(target_cpu: f32) -> Model {
        press(at(target_cpu), Key::Edit)
    }

    /// 已在编辑模式、四组俱全的夹具：控制 30、内存 40、HTTP 开、计划启用。
    fn editing_full() -> Model {
        let status = StatusResponse {
            control: ControlView {
                enabled: true,
                target_cpu: 30.0,
                target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                ..Default::default()
            },
            memory: MemoryView {
                enabled: true,
                target_percent: 40.0,
                target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                ..Default::default()
            },
            http: HttpView {
                enabled: true,
                listen: "127.0.0.1:7788".into(),
                ..Default::default()
            },
            schedule: Some(ScheduleView {
                enabled: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        press(Model::new().with_status(status, NOW_MS), Key::Edit)
    }

    fn api_error(field: &str, message: &str) -> ClientError {
        ClientError::Api(ErrorBody {
            code: "bad_request".into(),
            message: message.into(),
            field: field.into(),
        })
    }

    #[test]
    fn view_mode_is_read_only_and_says_so() {
        for key in [
            Key::Toggle,
            Key::Up,
            Key::Down,
            Key::Memory,
            Key::MemoryUp,
            Key::MemoryDown,
            Key::Http,
        ] {
            let (next, request) = at(30.0).on_key(key, NOW_MS);
            assert_eq!(request, None, "查看模式不发请求：{key:?}");
            assert_eq!(
                next.notice.as_ref().unwrap().text,
                "只读模式：按 e 进入编辑后修改"
            );
            assert!(next.draft.is_clean(), "查看模式不落草稿：{key:?}");
        }
    }

    #[test]
    fn e_enters_edit_and_lands_on_the_settings_view() {
        let next = press(at(30.0), Key::Edit);
        assert_eq!((next.mode, next.view), (Mode::Edit, View::Settings));
        // 已经在设置视图上：不重复切
        let next = press(press(at(30.0), Key::SwitchView), Key::Edit);
        assert_eq!((next.mode, next.view), (Mode::Edit, View::Settings));
        // 编辑模式里再按 e：无操作
        let again = press(editing(30.0), Key::Edit);
        assert_eq!(again.mode, Mode::Edit);
    }

    #[test]
    fn edit_keys_change_the_draft_not_the_daemon() {
        let next = press(editing(30.0), Key::Toggle);
        assert_eq!(next.draft.control_enabled, Some(false));
        assert!(control(&next).enabled, "生效值不动");
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "CPU 维持 运行中 → 已暂停（未保存）"
        );

        let next = press(editing(30.0), Key::Up);
        assert_eq!(next.draft.target_cpu, Some(31.0));
        assert_eq!(control(&next).target_cpu, 30.0, "生效值不动");
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "CPU 目标 30.0 → 31.0（未保存）"
        );

        let next = press(editing_full(), Key::Memory);
        assert_eq!(next.draft.memory_enabled, Some(false));
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "内存维持 开启 → 关闭（未保存）"
        );
        let next = press(editing_full(), Key::Http);
        assert_eq!(next.draft.http_enabled, Some(false));
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "HTTP 服务 开启 → 关闭（未保存）"
        );
        let next = press(editing_full(), Key::Schedule);
        assert_eq!(next.draft.schedule_enabled, Some(false));
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "运行计划 启用 → 停用（未保存）"
        );
    }

    #[test]
    fn draft_stepping_walks_from_the_draft_value_and_reverting_clears_the_field() {
        let mut model = editing(30.0);
        model = press(model, Key::Up);
        assert_eq!(model.draft.target_cpu, Some(31.0));
        model = press(model, Key::Up);
        assert_eq!(model.draft.target_cpu, Some(32.0), "从草稿值继续走");
        model = press(model, Key::Down);
        assert_eq!(model.draft.target_cpu, Some(31.0));
        model = press(model, Key::Down);
        assert_eq!(model.draft.target_cpu, None, "改回生效值：字段清掉");
        assert!(model.draft.is_clean());
        assert_eq!(
            model.notice.as_ref().unwrap().text,
            "CPU 目标已改回 30.0（与生效值一致）"
        );
        // 开关同理：按两下回到生效值
        let mut model = press(editing(30.0), Key::Toggle);
        assert_eq!(model.draft.control_enabled, Some(false));
        model = press(model, Key::Toggle);
        assert_eq!(model.draft.control_enabled, None);
    }

    #[test]
    fn draft_stepping_stops_at_the_daemons_effective_bounds() {
        // 死区 5 加缺省软上限 90 在守护进程一侧并成 6–90
        let bounds = TargetBounds { low: 6, high: 90 };
        let model = press(press(at_with(89.0, bounds), Key::Edit), Key::Up);
        assert_eq!(model.draft.target_cpu, Some(90.0));
        let model = press(model, Key::Up);
        assert_eq!(model.draft.target_cpu, Some(90.0), "出界没有动作，草稿不动");
        assert!(model.notice.is_none(), "出界那一步不提示");
        let model = press(press(at_with(6.0, bounds), Key::Edit), Key::Down);
        assert_eq!(model.draft.target_cpu, None, "6 往下出界：一步都不落");
        // 分数目标第一步归整
        let model = press(press(at_with(30.5, bounds), Key::Edit), Key::Up);
        assert_eq!(model.draft.target_cpu, Some(31.0));
        let model = press(press(at_with(30.5, bounds), Key::Edit), Key::Down);
        assert_eq!(model.draft.target_cpu, Some(30.0));
    }

    #[test]
    fn without_bounds_the_stepping_is_inert() {
        // 旧守护进程的应答缺 target_bounds：两头都按不动，没有本地兜底公式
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
        let model = press(model, Key::Edit);
        assert_eq!(press(model.clone(), Key::Up).draft, Draft::default());
        assert_eq!(
            press(model, Key::MemoryUp).draft,
            Draft::default(),
            "内存步进同样不可用"
        );
    }

    #[test]
    fn the_draft_survives_status_refreshes_and_tab_switching() {
        let mut model = editing_full();
        model = press(model, Key::Up);
        model = press(model, Key::MemoryUp);
        let refreshed = model
            .clone()
            .with_status(model.status.clone().expect("夹具已有状态"), NOW_MS + 1_000);
        assert_eq!(
            (refreshed.draft.target_cpu, refreshed.draft.memory_target),
            (Some(31.0), Some(41.0)),
            "周期刷新不碰草稿"
        );
        assert_eq!(refreshed.mode, Mode::Edit);
        let tabbed = press(refreshed, Key::SwitchView);
        assert_eq!((tabbed.view, tabbed.mode), (View::Dash, Mode::Edit));
        assert_eq!(
            (tabbed.draft.target_cpu, tabbed.draft.memory_target),
            (Some(31.0), Some(41.0)),
            "切视图不丢草稿"
        );
        // 展示视图上继续步进，改的还是草稿
        let tabbed = press(tabbed, Key::Up);
        assert_eq!(tabbed.draft.target_cpu, Some(32.0));
    }

    #[test]
    fn w_merges_each_group_into_one_patch_in_a_fixed_order() {
        let mut model = editing_full();
        model = press(model, Key::Toggle); // control.enabled → false
        model = press(model, Key::Up); // control.target_cpu → 31
        model = press(model, Key::MemoryUp); // memory.target → 41
        model = press(model, Key::Http); // http.enabled → false
        model = press(model, Key::Schedule); // schedule.enabled → false
        let (next, request) = model.on_key(Key::Save, NOW_MS);
        assert_eq!(
            request,
            Some(Request::SaveDraft(SavePlan {
                control: Some(ControlPatch {
                    enabled: Patch::Set(Some(false)),
                    target_cpu: Patch::Set(Some(31.0)),
                }),
                memory: Some(MemoryPatch {
                    enabled: Patch::Keep,
                    target_percent: Patch::Set(Some(41.0)),
                }),
                http: Some(HttpPatch {
                    enabled: Patch::Set(Some(false)),
                }),
                schedule: Some(SchedulePatch {
                    enabled: Patch::Set(Some(false)),
                }),
            })),
            "组内合并成一个补丁，四组齐发"
        );
        assert_eq!(next.mode, Mode::Edit, "按下 w 时还不知道结果，模式不动");
        // 只改一组：清单里只有那一组
        let model = press(editing_full(), Key::Up);
        let (_, request) = model.on_key(Key::Save, NOW_MS);
        let Request::SaveDraft(plan) = request.unwrap() else {
            panic!("应有保存清单");
        };
        assert!(plan.memory.is_none() && plan.http.is_none() && plan.schedule.is_none());
    }

    #[test]
    fn w_on_a_clean_draft_only_notices() {
        let (next, request) = editing(30.0).on_key(Key::Save, NOW_MS);
        assert_eq!(request, None);
        assert_eq!(next.notice.as_ref().unwrap().text, "没有要保存的修改");
        // 查看模式的 w：无操作
        let (next, request) = at(30.0).on_key(Key::Save, NOW_MS);
        assert_eq!((request, next.notice), (None, None));
    }

    #[test]
    fn w_drops_fields_that_drifted_to_the_effective_value() {
        // 外部把目标改成了草稿里的 31：保存时这个字段不再带走
        let model = press(editing(30.0), Key::Up);
        let drifted = model.with_status(
            StatusResponse {
                control: ControlView {
                    enabled: true,
                    target_cpu: 31.0,
                    target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                    ..Default::default()
                },
                ..Default::default()
            },
            NOW_MS + 1_000,
        );
        let (next, request) = drifted.on_key(Key::Save, NOW_MS + 2_000);
        assert_eq!(request, None, "与生效值一致：当没改处理");
        // 草稿顺势清空，提示说明没有可保存的
        assert!(next.draft.is_clean());
        assert_eq!(next.notice.as_ref().unwrap().text, "没有要保存的修改");
    }

    #[test]
    fn esc_and_q_guard_a_dirty_draft_through_a_confirm_state() {
        // 干净的编辑态：Esc 直接回查看，q 直接退出
        let next = press(editing(30.0), Key::Escape);
        assert_eq!((next.mode, next.confirm), (Mode::View, None));
        assert!(press(editing(30.0), Key::Quit).should_quit);

        // 脏草稿：先确认
        let dirty = press(editing(30.0), Key::Up);
        let confirming = press(dirty.clone(), Key::Escape);
        assert_eq!(
            confirming.confirm,
            Some(Confirm::DiscardDraft),
            "Esc 带脏草稿进确认"
        );
        assert_eq!(
            confirming.confirm.unwrap().text(),
            "有未保存的修改：回到查看将丢弃草稿。y 确认，n 继续编辑"
        );
        let quitting = press(dirty.clone(), Key::Quit);
        assert_eq!(quitting.confirm, Some(Confirm::QuitUnsaved));
        assert_eq!(
            quitting.confirm.unwrap().text(),
            "有未保存的修改：退出将丢弃草稿。y 确认退出，n 继续编辑"
        );

        // y 与 Esc 都照办
        let done = press(press(dirty.clone(), Key::Escape), Key::Yes);
        assert_eq!(
            (done.mode, done.confirm, done.draft.is_clean()),
            (Mode::View, None, true)
        );
        let done = press(press(dirty.clone(), Key::Escape), Key::Escape);
        assert_eq!(done.mode, Mode::View);
        let gone = press(press(dirty.clone(), Key::Quit), Key::Yes);
        assert!(gone.should_quit);
        let gone = press(press(dirty.clone(), Key::Quit), Key::Escape);
        assert!(gone.should_quit);

        // n 取消：回到编辑，草稿还在
        let kept = press(press(dirty.clone(), Key::Escape), Key::No);
        assert_eq!(
            (kept.mode, kept.confirm, kept.draft.target_cpu),
            (Mode::Edit, None, Some(31.0))
        );
        let kept = press(press(dirty, Key::Quit), Key::No);
        assert!(kept.mode == Mode::Edit && !kept.should_quit);
    }

    #[test]
    fn the_confirm_state_swallows_every_other_key() {
        let confirming = press(press(editing(30.0), Key::Up), Key::Escape);
        for key in [
            Key::Toggle,
            Key::Up,
            Key::Down,
            Key::Digit(1),
            Key::SwitchView,
            Key::Memory,
            Key::MemoryUp,
            Key::MemoryDown,
            Key::Http,
            Key::Schedule,
            Key::Edit,
            Key::Save,
        ] {
            let (next, request) = confirming.clone().on_key(key, NOW_MS);
            assert_eq!(request, None, "确认态不发请求：{key:?}");
            assert_eq!(
                (next.confirm, next.mode, next.draft),
                (Some(Confirm::DiscardDraft), Mode::Edit, confirming.draft),
                "确认态吞掉 {key:?}"
            );
        }
    }

    #[test]
    fn ctrl_c_quits_immediately_even_with_a_dirty_draft_or_a_confirm_pending() {
        let dirty = press(editing(30.0), Key::Up);
        assert!(press(dirty.clone(), Key::ForceQuit).should_quit);
        assert_eq!(dirty.confirm, None, "强退不经过确认");
        let confirming = press(dirty, Key::Escape);
        assert!(
            press(confirming, Key::ForceQuit).should_quit,
            "确认态里也强退"
        );
        // 查看模式照旧
        assert!(press(at(30.0), Key::ForceQuit).should_quit);
    }

    #[test]
    fn quitting_from_view_mode_needs_no_confirm() {
        for key in [Key::Quit, Key::Escape, Key::ForceQuit] {
            let (next, _) = at(30.0).on_key(key, NOW_MS);
            assert!(next.should_quit, "查看模式的 {key:?} 立即退出");
            assert_eq!(next.confirm, None);
        }
    }

    #[test]
    fn digits_and_tab_stay_immediate_in_edit_mode() {
        let (next, request) = editing_full().on_key(Key::Digit(1), NOW_MS);
        assert_eq!(
            (next.window, request),
            (Window::Min5, Some(Request::Reload)),
            "时间窗在编辑模式照旧即时"
        );
        let (next, _) = editing_full().on_key(Key::SwitchView, NOW_MS);
        assert_eq!(next.view, View::Dash);
    }

    #[test]
    fn schedule_key_explains_missing_plan_and_never_touches_the_draft() {
        let (missing, request) = editing(30.0).on_key(Key::Schedule, NOW_MS);
        assert!(request.is_none());
        assert!(missing
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("未配置运行计划"));
        assert!(missing.draft.schedule_enabled.is_none(), "没配置就不落草稿");
        // 查看模式下还是同一句提示
        let (next, _) = at(30.0).on_key(Key::Schedule, NOW_MS);
        assert!(next
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("未配置运行计划"));
    }

    #[test]
    fn keys_before_the_first_status_only_produce_a_notice() {
        for key in [Key::Toggle, Key::Up, Key::Memory, Key::MemoryUp, Key::Http] {
            let (next, request) = press(Model::new(), Key::Edit).on_key(key, NOW_MS);
            assert_eq!(request, None);
            assert_eq!(
                next.notice.as_ref().unwrap().text,
                "还没有拿到守护进程的状态，稍等一下再按键。"
            );
        }
    }

    #[test]
    fn tab_switches_views_and_keeps_everything_else() {
        let model = at(30.0).with_window(Window::Hour6);
        let (next, request) = model.on_key(Key::SwitchView, NOW_MS);
        assert!(matches!(next.view, View::Settings));
        assert!(request.is_none());
        assert_eq!(next.window, Window::Hour6, "时间窗不丢");
        assert_eq!(control(&next).target_cpu, 30.0, "状态原样保留");
        assert_eq!(next.mode, Mode::View, "Tab 不改模式");
        let (next, _) = next.on_key(Key::SwitchView, NOW_MS);
        assert!(matches!(next.view, View::Dash));
    }

    #[test]
    fn right_and_left_nudge_the_memory_draft_and_stop_at_the_ends() {
        let at_memory = |target_percent: f32| {
            press(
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
                ),
                Key::Edit,
            )
        };
        let next = press(at_memory(40.0), Key::MemoryUp);
        assert_eq!(next.draft.memory_target, Some(41.0));
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "内存目标 40.0 → 41.0（未保存）"
        );
        assert_eq!(
            press(at_memory(40.0), Key::MemoryDown).draft.memory_target,
            Some(39.0)
        );
        assert_eq!(
            press(at_memory(99.0), Key::MemoryUp).draft.memory_target,
            None,
            "上限"
        );
        assert_eq!(
            press(at_memory(1.0), Key::MemoryDown).draft.memory_target,
            None,
            "下限"
        );
    }

    #[test]
    fn a_successful_group_save_applies_the_answer_and_clears_that_group_only() {
        let mut model = editing_full();
        model = press(model, Key::Up); // control.target → 31
        model = press(model, Key::MemoryUp); // memory.target → 41
        let next = model.group_saved(
            Group::Control,
            GroupAnswer::Control(ControlView {
                enabled: true,
                target_cpu: 31.0,
                target_bounds: Some(TargetBounds { low: 1, high: 99 }),
                ..Default::default()
            }),
        );
        assert_eq!(control(&next).target_cpu, 31.0, "应答换掉了对应段");
        assert_eq!(next.draft.target_cpu, None, "该组草稿清掉");
        assert_eq!(next.draft.memory_target, Some(41.0), "别的组原样保留");
        // 应答 overridden：组里留一句 D-11 的说明
        let next = next.group_saved(
            Group::Memory,
            GroupAnswer::Memory(MemoryView {
                enabled: true,
                target_percent: 41.0,
                overridden: true,
                ..Default::default()
            }),
        );
        assert_eq!(
            next.save_notes.memory.as_deref(),
            Some("已生效，但未写回配置文件（重启后回到文件值）")
        );
        assert_eq!(next.save_notes.control, None, "正常保存不留说明");
        // 编辑这组会把说明清掉
        let next = press(next, Key::Memory);
        assert_eq!(next.save_notes.memory, None);
    }

    #[test]
    fn a_rejected_group_keeps_its_draft_and_records_the_reason() {
        let model = press(editing(30.0), Key::Up);
        let next = model.group_rejected(
            Group::Control,
            &api_error(
                "control.target_cpu",
                "必须小于 min(target_cpu, 100 − target_cpu)，实际 5",
            ),
        );
        assert_eq!(next.draft.target_cpu, Some(31.0), "被拒的草稿保留");
        assert_eq!(
            next.save_notes.control.as_deref(),
            Some(
                "保存被拒：control.target_cpu：必须小于 min(target_cpu, 100 − target_cpu)，实际 5"
            )
        );
        // 改这组的草稿会清掉说明
        let next = press(next, Key::Up);
        assert_eq!(next.save_notes.control, None);
        // 离开编辑模式（丢弃草稿）也一并清掉
        let left = press(press(press(editing(30.0), Key::Up), Key::Escape), Key::Yes);
        assert_eq!(left.save_notes, SaveNotes::default());
    }

    #[test]
    fn save_summaries_name_the_outcome() {
        let ok = editing(30.0).save_summarized(2, 0, None, false, NOW_MS);
        assert_eq!(ok.notice.unwrap().text, "已保存 2 组修改");
        let ok = editing(30.0).save_summarized(1, 0, None, true, NOW_MS);
        assert_eq!(ok.notice.unwrap().text, "已保存 1 组修改；有修改未写回");
        let partial = editing(30.0).save_summarized(2, 1, None, false, NOW_MS);
        assert_eq!(
            partial.notice.unwrap().text,
            "保存完成：2 组成功，1 组被拒（见各组说明）；被拒的修改保留在草稿"
        );
        let partial = editing(30.0).save_summarized(2, 1, None, true, NOW_MS);
        assert_eq!(
            partial.notice.unwrap().text,
            "保存完成：2 组成功，1 组被拒（见各组说明）；被拒的修改保留在草稿；有修改未写回"
        );
        let error = ClientError::Connect("连不上守护进程".into());
        let aborted = editing(30.0).save_summarized(1, 0, Some(&error), false, NOW_MS);
        assert_eq!(
            aborted.notice.unwrap().text,
            "保存中断：连不上守护进程；草稿保留"
        );
        // 总结写在提示行：有 8 秒保留期，但不改模式
        assert_eq!(aborted.mode, Mode::Edit);
    }

    #[test]
    fn the_answers_replace_their_own_sections() {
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
    fn a_failed_refresh_keeps_the_data_and_explains_why() {
        let error = api_error(
            "control.deadband",
            "必须小于 min(target_cpu, 100 − target_cpu)，实际 5",
        );
        let next = at(30.0).failed("取状态", &error, NOW_MS);
        assert_eq!(control(&next).target_cpu, 30.0, "数据不动");
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "取状态失败：control.deadband：必须小于 min(target_cpu, 100 − target_cpu)，实际 5"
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
