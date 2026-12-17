//! 面板的状态与按键分派（`Model`）：按值进、按值出，不碰 IO。事件循环（`run`）只认
//! 这里的类型；画面（`view`）只读这里的 `Model`。

use super::draft::{
    control_state, draft_notice, group_of, schedule_state, step_draft, switch_state, Confirm,
    Draft, Group, GroupAnswer, SaveNotes, SavePlan, UNWRITTEN_NOTE,
};
use super::keys::Key;
use super::window::Window;
use crate::client::ClientError;
use resguard_api::proto::{
    ControlView, EventDto, HistoryPointDto, HttpView, MemoryView, ScheduleView, StatusResponse,
};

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
        // Windows 第一步（规格 §7）：维持开关在本平台不可用——开关键就地提示，不动草稿
        if status.platform.maintenance == "unsupported" {
            match key {
                Key::Toggle => {
                    return self.noted("Windows 第一步：负载维持不可用", now_ms);
                }
                Key::Memory => {
                    return self.noted("Windows 第一步：内存维持不可用", now_ms);
                }
                _ => {}
            }
        }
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
