//! 编辑会话的数据与算法（设计 D-02–D-11）：草稿、保存清单、离开确认与保存说明，
//! 加上目标步进与「生效值 → 草稿值」文案的纯函数。`state` 的按键分派用这里的
//! `pub(super)` 项组装模型；对外类型经 `mod.rs` 再导出。

use super::keys::Key;
use resguard_api::proto::{
    ControlPatch, ControlView, HttpPatch, HttpView, MemoryPatch, MemoryView, Patch, SchedulePatch,
    ScheduleView, StatusResponse, TargetBounds,
};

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
    pub(super) fn save_plan(&self, status: Option<&StatusResponse>) -> SavePlan {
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
    pub(super) fn is_empty(&self) -> bool {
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
    pub(super) fn with_result(mut self, group: Group, note: Option<String>) -> Self {
        match group {
            Group::Control => self.control = note,
            Group::Memory => self.memory = note,
            Group::Http => self.http = note,
            Group::Schedule => self.schedule = note,
        }
        self
    }

    /// 用户又动了这一组：上一轮的保存说明不再适用。
    pub(super) fn cleared(self, group: Group) -> Self {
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

/// D-11 的组内说明：保存成功但没写回配置文件（写回失败，或无配置文件的内置默认实例）。
pub(super) const UNWRITTEN_NOTE: &str = "已生效，但未写回配置文件（重启后回到文件值）";

/// 一个配置键落在哪一组（D-07 的组序）。
pub(super) fn group_of(key: Key) -> Group {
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
pub(super) fn step_draft(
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
pub(super) fn draft_notice(what: &str, from: &str, to: &str, cleared: bool) -> String {
    if cleared {
        format!("{what}已改回 {to}（与生效值一致）")
    } else {
        format!("{what} {from} → {to}（未保存）")
    }
}

/// CPU 维持的开关用语（与设置视图同一套）。
pub(super) fn control_state(enabled: bool) -> &'static str {
    if enabled {
        "运行中"
    } else {
        "已暂停"
    }
}

/// 内存与 HTTP 的开关用语。
pub(super) fn switch_state(enabled: bool) -> &'static str {
    if enabled {
        "开启"
    } else {
        "关闭"
    }
}

/// 运行计划的开关用语。
pub(super) fn schedule_state(enabled: bool) -> &'static str {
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
