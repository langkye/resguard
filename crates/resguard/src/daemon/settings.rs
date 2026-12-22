//! 生效配置：配置文件里的值，加上写回失败、暂时只在内存里的修改（总览 §4）。
//!
//! `PUT /api/control`、`PUT /api/http` 与 `PUT /api/memory` 的修改先写回配置文件，再由调用方走一次配置重载
//! （Task 31 的 `reload_config`）。写不进去时修改才留在内存里：`Pending` 记着新值与当时文件里的值，
//! 下一次写回成功时一并落盘；请求里的 `null` 是放弃它。状态里的 `overridden` 表示「内存与配置文件不一致」。

use std::path::PathBuf;

use toml_edit::{value, DocumentMut};

use resguard_api::proto::{ControlPatch, HttpPatch, MemoryPatch, Patch, SchedulePatch};
use resguard_core::config::{
    self, ApiSection, Config, ConfigError, ControlSection, MemorySection, StoreSection,
};
use resguard_core::controller::{cpu::CpuConfig, memory::MemConfig};

use super::config_write::{f64_for_toml, put, put_schedule, update, WriteError};

/// 写回失败、留在内存里的一次修改：新值，以及写回失败那一刻文件里的值。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pending<T> {
    pub value: T,
    pub file_value: T,
}

/// 还没写回配置文件的运行时修改。写回成功之后是空的。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Overrides {
    pub enabled: Option<Pending<bool>>,
    pub target_cpu: Option<Pending<f32>>,
    pub http_enabled: Option<Pending<bool>>,
    pub memory_enabled: Option<Pending<bool>>,
    pub memory_target_percent: Option<Pending<f32>>,
    pub schedule_enabled: Option<Pending<bool>>,
}

impl Overrides {
    /// `enabled` 或 `target_cpu` 还有一份没写回。
    pub fn control_overridden(&self) -> bool {
        self.enabled.is_some() || self.target_cpu.is_some()
    }

    /// 装进一份新配置之后还剩什么：某个键在文件里被别人改了，就以文件为准，那份修改不再保留。
    fn after_reload(self, config: &Config) -> Self {
        Self {
            enabled: keeps(self.enabled, config.control.enabled),
            target_cpu: keeps(self.target_cpu, config.control.target_cpu),
            http_enabled: keeps(self.http_enabled, config.api.http_enabled),
            memory_enabled: keeps(self.memory_enabled, config.memory.enabled),
            memory_target_percent: keeps(self.memory_target_percent, config.memory.target_percent),
            schedule_enabled: config
                .schedule
                .first()
                .and_then(|s| keeps(self.schedule_enabled, s.enabled)),
        }
    }
}

fn keeps<T: PartialEq>(pending: Option<Pending<T>>, file_value: T) -> Option<Pending<T>> {
    pending.filter(|pending| pending.file_value == file_value)
}

/// 一次运行时修改写回的结果，交给调用方（Task 31）去记事件、走重载。
#[derive(Debug, PartialEq)]
pub enum WriteBack {
    /// 写回成功，带着写进去的内容：接着走一次配置重载。
    Saved(Vec<u8>),
    /// 没有要写的：内存与文件本来就一致。
    Unchanged,
    /// 写不进去，原因在这里：修改只在内存里生效。
    Failed(WriteError),
}

/// 请求里的一个字段落在内存里的结果。`file_value` 是文件里这个键现在的值。
fn settle<T: Copy + PartialEq>(
    patch: Patch<T>,
    pending: Option<Pending<T>>,
    file_value: T,
) -> Option<Pending<T>> {
    match patch {
        // 没带：之前没写回去的修改留着，等下一次写回
        Patch::Keep => pending,
        // null：放弃没写回去的修改，回到文件里的值
        Patch::Set(None) => None,
        // 与文件里的值一样：没有要写回的
        Patch::Set(Some(value)) if value == file_value => None,
        Patch::Set(Some(value)) => Some(Pending { value, file_value }),
    }
}

pub struct Settings {
    /// 配置文件里的值（最近一次重载的结果）。
    pub config: Config,
    /// 运行时修改写回的配置文件（总览 §4）。没有地方可写时为 `None`：修改只在内存里生效。
    path: Option<PathBuf>,
    pending: Overrides,
    /// 逻辑核数：`max_workers = 0` 时跟随它。
    ncpu: usize,
}

impl Settings {
    pub fn new(config: Config, path: Option<PathBuf>, ncpu: usize) -> Self {
        Self {
            config,
            path,
            pending: Overrides::default(),
            ncpu,
        }
    }

    /// CPU 控制的生效参数：文件里的值，加上还没写回去的修改。
    pub fn cpu(&self) -> CpuConfig {
        let control = &self.config.control;
        CpuConfig {
            enabled: self
                .pending
                .enabled
                .map_or(control.enabled, |pending| pending.value),
            target: self
                .pending
                .target_cpu
                .map_or(control.target_cpu, |pending| pending.value),
            deadband: control.deadband,
            max_workers: config::max_workers_or_default(control.max_workers, self.ncpu),
        }
    }

    pub fn memory(&self) -> MemConfig {
        let memory = &self.config.memory;
        MemConfig {
            enabled: self
                .pending
                .memory_enabled
                .map_or(memory.enabled, |pending| pending.value),
            target_percent: self
                .pending
                .memory_target_percent
                .map_or(memory.target_percent, |pending| pending.value),
            deadband_percent: memory.deadband_percent,
            safety_floor_percent: memory.safety_floor_percent,
        }
    }

    /// HTTP 开关的生效值。
    pub fn http_enabled(&self) -> bool {
        self.pending
            .http_enabled
            .map_or(self.config.api.http_enabled, |pending| pending.value)
    }

    /// `enabled` 或 `target_cpu` 的生效值与配置文件不一致（写回失败）。
    pub fn control_overridden(&self) -> bool {
        self.pending.control_overridden()
    }

    /// 目标软上限的生效值（控制视图用）：显式的 `control.max_target_cpu`，或缺省
    /// `max(90, 配置文件里的 target_cpu)`。运行时修改改不动它，随配置重载走。
    pub fn max_target_cpu(&self) -> f32 {
        self.config.control.effective_max_target_cpu()
    }

    /// HTTP 开关的生效值与配置文件不一致（写回失败）。
    pub fn http_overridden(&self) -> bool {
        self.pending.http_enabled.is_some()
    }

    /// 内存开关或目标的生效值与配置文件不一致（写回失败）。与 `control_overridden` 同一口径：
    /// 这一节可运行时修改的键（enabled、target_percent）哪一个还有没写回的修改都算。
    pub fn memory_overridden(&self) -> bool {
        self.pending.memory_enabled.is_some() || self.pending.memory_target_percent.is_some()
    }

    pub fn overrides(&self) -> Overrides {
        self.pending
    }

    /// `PUT /api/control`：先按配置文件的规则校验，过了才动内存与文件。越界的值被拒，什么都不改。
    pub fn set_control(&mut self, patch: &ControlPatch) -> Result<WriteBack, ConfigError> {
        let file = &self.config.control;
        let enabled = settle(patch.enabled, self.pending.enabled, file.enabled);
        let target_cpu = settle(patch.target_cpu, self.pending.target_cpu, file.target_cpu);
        config::validate(&self.candidate(Overrides {
            enabled,
            target_cpu,
            ..self.pending
        }))?;
        // 目标软上限只经配置文件：显式上限 `validate` 已按候选拦过；缺省上限锚在配置文件的目标上，
        // `validate` 按候选目标现算 max(90, 新目标) 拦不住它，这里补一刀。
        if let Some(new_target) = target_cpu.map(|pending| pending.value) {
            file.ensure_target_within_cap(new_target)?;
        }
        self.pending.enabled = enabled;
        self.pending.target_cpu = target_cpu;
        Ok(self.persist())
    }

    /// `PUT /api/http`。开关是个布尔值，没有范围可校验。
    pub fn set_http(&mut self, patch: &HttpPatch) -> WriteBack {
        self.pending.http_enabled = settle(
            patch.enabled,
            self.pending.http_enabled,
            self.config.api.http_enabled,
        );
        self.persist()
    }

    /// `PUT /api/memory`：与 `set_control` 同构——先按配置文件的规则校验（1–99，且
    /// `target_percent + safety_floor_percent + 余量 ≤ 100`），过了才动内存与文件。越界的值被拒，什么都不改。
    pub fn set_memory(&mut self, patch: &MemoryPatch) -> Result<WriteBack, ConfigError> {
        let file = &self.config.memory;
        let memory_enabled = settle(patch.enabled, self.pending.memory_enabled, file.enabled);
        let memory_target_percent = settle(
            patch.target_percent,
            self.pending.memory_target_percent,
            file.target_percent,
        );
        config::validate(&self.candidate(Overrides {
            memory_enabled,
            memory_target_percent,
            ..self.pending
        }))?;
        self.pending.memory_enabled = memory_enabled;
        self.pending.memory_target_percent = memory_target_percent;
        Ok(self.persist())
    }

    pub fn schedule_enabled(&self) -> Option<bool> {
        self.config
            .schedule
            .first()
            .map(|s| self.pending.schedule_enabled.map_or(s.enabled, |p| p.value))
    }

    /// 计划参数只经文件编辑；运行时仅切换既有计划。
    pub fn set_schedule(&mut self, patch: &SchedulePatch) -> Result<WriteBack, ConfigError> {
        let file = self.config.schedule.first().ok_or_else(|| ConfigError {
            field: "schedule".into(),
            message: "未配置运行计划，请先在配置文件中添加 [[schedule]]".into(),
        })?;
        self.pending = Overrides {
            schedule_enabled: settle(patch.enabled, self.pending.schedule_enabled, file.enabled),
            ..self.pending
        };
        Ok(self.persist())
    }

    /// 把内存里没写回去的修改都写一遍。没有要写的就不碰文件。
    fn persist(&mut self) -> WriteBack {
        if self.pending == Overrides::default() {
            return WriteBack::Unchanged;
        }
        let Some(path) = &self.path else {
            return WriteBack::Failed(WriteError::Nowhere);
        };
        let pending = self.pending;
        match update(path, |doc| write_all(doc, pending)) {
            Ok(Some(bytes)) => WriteBack::Saved(bytes),
            Ok(None) => WriteBack::Unchanged,
            Err(error) => WriteBack::Failed(error),
        }
    }

    /// 生效值（含这次请求）叠到配置上，只用来跑校验。
    fn candidate(&self, pending: Overrides) -> Config {
        Config {
            control: ControlSection {
                enabled: pending
                    .enabled
                    .map_or(self.config.control.enabled, |p| p.value),
                target_cpu: pending
                    .target_cpu
                    .map_or(self.config.control.target_cpu, |p| p.value),
                ..self.config.control.clone()
            },
            memory: MemorySection {
                enabled: pending
                    .memory_enabled
                    .map_or(self.config.memory.enabled, |p| p.value),
                target_percent: pending
                    .memory_target_percent
                    .map_or(self.config.memory.target_percent, |p| p.value),
                ..self.config.memory.clone()
            },
            ..self.config.clone()
        }
    }

    /// 配置重载。没写回去的修改，这次重载没动它那个键的才保留；需要重启才生效的字段维持旧值，
    /// 并返回它们的名单供调用方告警。
    pub fn reload(&mut self, new: Config) -> Vec<&'static str> {
        let restart = config::reload::restart_required(&self.config, &new);
        self.pending = self.pending.after_reload(&new);
        self.config = Config {
            store: StoreSection {
                path: self.config.store.path.clone(),
                ..new.store
            },
            api: ApiSection {
                http_listen: self.config.api.http_listen.clone(),
                ..new.api
            },
            control: new.control,
            memory: new.memory,
            schedule: new.schedule,
        };
        restart
    }
}

fn write_all(doc: &mut DocumentMut, pending: Overrides) {
    if let Some(Pending { value: new, .. }) = pending.schedule_enabled {
        put_schedule(doc, value(new));
    }
    if let Some(Pending { value: new, .. }) = pending.enabled {
        put(doc, "control", "enabled", value(new));
    }
    if let Some(Pending { value: new, .. }) = pending.target_cpu {
        put(doc, "control", "target_cpu", value(f64_for_toml(new)));
    }
    if let Some(Pending { value: new, .. }) = pending.http_enabled {
        put(doc, "api", "http_enabled", value(new));
    }
    if let Some(Pending { value: new, .. }) = pending.memory_enabled {
        put(doc, "memory", "enabled", value(new));
    }
    if let Some(Pending { value: new, .. }) = pending.memory_target_percent {
        put(doc, "memory", "target_percent", value(f64_for_toml(new)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::config_write::temporary_path;
    use crate::daemon::fixture::q;

    /// 一份带注释的配置：`[control]` 里只有目标，`[api]` 里只有 HTTP 开关。
    const CONFIG: &str = "# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0  # 整机目标\n\n[api]\nhttp_enabled = true\n";

    /// 把 `text` 写进临时目录里的 `config.toml`，生效配置指着它。
    /// `text` 先过 `q`（Windows 上两个维持开关按平台规则关着，规格 §7；unix 原样）。
    fn on_disk(text: &str) -> (tempfile::TempDir, Settings) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text = q(text);
        std::fs::write(&path, &text).unwrap();
        let settings = Settings::new(config::parse(&text).unwrap(), Some(path), 8);
        (dir, settings)
    }

    fn read(settings: &Settings) -> String {
        std::fs::read_to_string(settings.path.as_deref().unwrap()).unwrap()
    }

    /// 让写回失败：临时文件的位置被一个目录占着（谁来写都写不进去，root 也一样）。返回那个目录的路径。
    fn block_write(settings: &Settings) -> PathBuf {
        let temporary = temporary_path(settings.path.as_deref().unwrap());
        std::fs::create_dir_all(&temporary).unwrap();
        temporary
    }

    const PLAN: &str =
        "[[schedule]]\nevery = \"2h\"\nduration = \"15m\"\nenabled = true # switch\n";

    #[test]
    fn schedule_switch_writes_back_and_failed_changes_yield_or_clear() {
        let (_dir, mut settings) = on_disk(PLAN);
        let off = SchedulePatch {
            enabled: Patch::Set(Some(false)),
        };
        assert!(matches!(
            settings.set_schedule(&off).unwrap(),
            WriteBack::Saved(_)
        ));
        assert_eq!(read(&settings), q(&PLAN.replace("true", "false")));
        settings.reload(config::parse(&read(&settings)).unwrap());
        assert_eq!(settings.schedule_enabled(), Some(false));
        assert!(!settings.overrides().schedule_enabled.is_some());
        let _blocked = block_write(&settings);
        assert!(matches!(
            settings
                .set_schedule(&SchedulePatch {
                    enabled: Patch::Set(Some(true))
                })
                .unwrap(),
            WriteBack::Failed(_)
        ));
        assert_eq!(settings.schedule_enabled(), Some(true));
        settings.reload(config::parse(&q(&PLAN.replace("true", "false"))).unwrap());
        assert!(settings.overrides().schedule_enabled.is_some());
        settings
            .set_schedule(&SchedulePatch {
                enabled: Patch::Set(None),
            })
            .unwrap();
        assert_eq!(settings.schedule_enabled(), Some(false));
        settings
            .set_schedule(&SchedulePatch {
                enabled: Patch::Set(Some(true)),
            })
            .unwrap();
        settings.reload(Config::default());
        assert_eq!(settings.schedule_enabled(), None);
        assert!(settings.overrides().schedule_enabled.is_none());
        assert_eq!(settings.set_schedule(&off).unwrap_err().field, "schedule");
    }

    #[test]
    fn effective_values_come_from_the_config_file_and_zero_workers_means_the_core_count() {
        let (_dir, settings) = on_disk("");
        assert_eq!(
            settings.cpu(),
            CpuConfig {
                // unix：README 默认维持开着；Windows 第一步：夹具按平台规则关着（规格 §7）
                enabled: !cfg!(windows),
                target: 30.0,
                deadband: 5.0,
                max_workers: 8
            }
        );
        assert_eq!(settings.overrides(), Overrides::default());
        assert!(!settings.control_overridden() && !settings.http_overridden());
        assert!(settings.http_enabled());
    }

    #[test]
    fn a_change_is_written_to_the_file_keeping_its_comments_and_a_reload_picks_it_up() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        };
        let written = settings.set_control(&patch).unwrap();
        let expected = q("# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0  # 整机目标\n\n[api]\nhttp_enabled = true\n");
        assert_eq!(read(&settings), expected, "只换了值，注释和排版原样保留");
        assert_eq!(written, WriteBack::Saved(expected.as_bytes().to_vec()));
        // 写进去的内容由调用方当一次配置重载交回来（Task 31）
        assert!(settings
            .reload(config::parse(&read(&settings)).unwrap())
            .is_empty());
        assert_eq!(
            (settings.cpu().target, settings.control_overridden()),
            (45.0, false),
            "写回了文件：内存与文件一致"
        );
    }

    #[test]
    fn a_value_equal_to_the_file_writes_nothing() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(30.0)),
        };
        assert_eq!(settings.set_control(&patch).unwrap(), WriteBack::Unchanged);
        assert_eq!(read(&settings), q(CONFIG));
    }

    /// 在既有 `CONFIG` 的基础上加 `[memory]` 节。
    const CONFIG_M: &str = "# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\n";

    // Windows 上 memory.enabled 只能是 false，「开着→关」造不出来（规格 §7）；
    // 挂起覆盖的机制由 target_percent 专项覆盖
    #[cfg(unix)]
    #[test]
    fn a_memory_switch_is_written_to_the_file_keeping_comments_and_a_reload_picks_it_up() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        let written = settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(Some(false)),
                target_percent: Patch::Keep,
            })
            .unwrap();
        let expected = q("# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = false\n");
        assert_eq!(read(&settings), expected, "只换了值，注释与排版原样保留");
        assert_eq!(written, WriteBack::Saved(expected.as_bytes().to_vec()));
        assert!(settings
            .reload(config::parse(&read(&settings)).unwrap())
            .is_empty());
        assert!(!settings.memory().enabled, "写回了文件：生效值与文件一致");
    }

    /// Windows 第一步：API 把维持打开会被拒（校验单一来源，规格 §7）——unix 上「开着→关」
    /// 有专项（上面那条），本平台验证反方向。
    #[cfg(windows)]
    #[test]
    fn turning_maintenance_on_is_refused_by_the_platform_rule() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        let error = settings
            .set_control(&ControlPatch {
                enabled: Patch::Set(Some(true)),
                target_cpu: Patch::Keep,
            })
            .unwrap_err();
        assert_eq!(error.field, "control.enabled");
        let error = settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(Some(true)),
                target_percent: Patch::Keep,
            })
            .unwrap_err();
        assert_eq!(error.field, "memory.enabled");
        assert_eq!(read(&settings), q(CONFIG_M), "被拒的请求不碰文件");
    }

    #[test]
    fn a_memory_switch_equal_to_the_file_writes_nothing() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        assert_eq!(
            settings
                .set_memory(&MemoryPatch {
                    // 与文件等值（两个平台上文件里的开关值不同，规格 §7）
                    enabled: Patch::Set(Some(settings.memory().enabled)),
                    target_percent: Patch::Keep,
                })
                .unwrap(),
            WriteBack::Unchanged
        );
        assert_eq!(read(&settings), q(CONFIG_M));
    }

    // 同上：Windows 造不出「开着」的文件值，挂起覆盖走 target_percent 专项
    #[cfg(unix)]
    #[test]
    fn a_failed_memory_write_stays_in_memory_until_cleared() {
        let (dir, mut settings) = on_disk(CONFIG_M);
        let _blocked = block_write(&settings);
        let written = settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(Some(false)),
                target_percent: Patch::Keep,
            })
            .unwrap();
        assert!(matches!(written, WriteBack::Failed(_)));
        assert!(!settings.memory().enabled, "写不进文件：内存里先生效");
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(None),
                target_percent: Patch::Keep,
            })
            .unwrap();
        assert!(settings.memory().enabled, "显式放弃：回到文件值");
        drop(dir);
    }

    // 同上：Windows 造不出「开着」的文件值，让位/保留语义由 target_percent 专项覆盖
    #[cfg(unix)]
    #[test]
    fn a_reload_that_touches_memory_enabled_yields_and_one_that_does_not_keeps_it() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        let _blocked = block_write(&settings);
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(Some(false)),
                target_percent: Patch::Keep,
            })
            .unwrap();
        let untouched = "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\n";
        settings.reload(config::parse(untouched).unwrap());
        assert!(!settings.memory().enabled, "文件没动 memory.enabled：保留");
        let touched = "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = false\n";
        settings.reload(config::parse(touched).unwrap());
        assert!(
            !settings.memory().enabled,
            "文件改了 memory.enabled：让位，以文件的新值为准"
        );
    }

    #[test]
    fn a_memory_target_is_written_to_the_file_keeping_comments_and_a_reload_picks_it_up() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        let written = settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(Some(45.0)),
            })
            .unwrap();
        let expected = q("# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\ntarget_percent = 45.0\n");
        assert_eq!(
            read(&settings),
            expected,
            "缺的键接在 [memory] 表末尾，注释与排版原样"
        );
        assert_eq!(written, WriteBack::Saved(expected.as_bytes().to_vec()));
        assert!(settings
            .reload(config::parse(&read(&settings)).unwrap())
            .is_empty());
        assert_eq!(settings.memory().target_percent, 45.0);
    }

    #[test]
    fn a_memory_target_equal_to_the_file_writes_nothing() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        assert_eq!(
            settings
                .set_memory(&MemoryPatch {
                    enabled: Patch::Keep,
                    target_percent: Patch::Set(Some(40.0)),
                })
                .unwrap(),
            WriteBack::Unchanged
        );
        assert_eq!(read(&settings), q(CONFIG_M));
    }

    #[test]
    fn an_out_of_range_memory_target_is_rejected_and_nothing_changes() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        // 85 + 12（floor）+ 8（headroom）> 100：跨字段规则拒绝
        let error = settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(Some(85.0)),
            })
            .unwrap_err();
        assert_eq!(error.field, "memory.target_percent");
        assert_eq!(
            error.message,
            "target_percent + safety_floor_percent 须不超过 92"
        );
        // 范围规则的文案来自同一套 limits
        let error = settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(Some(0.5)),
            })
            .unwrap_err();
        assert_eq!(error.field, "memory.target_percent");
        assert_eq!(settings.memory().target_percent, 40.0);
        assert_eq!(settings.overrides(), Overrides::default());
        assert_eq!(read(&settings), q(CONFIG_M), "被拒的请求不碰文件");
    }

    #[test]
    fn a_failed_memory_target_write_stays_in_memory_until_cleared() {
        let (dir, mut settings) = on_disk(CONFIG_M);
        let _blocked = block_write(&settings);
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(Some(45.0)),
            })
            .unwrap();
        assert_eq!(
            settings.memory().target_percent,
            45.0,
            "写不进文件：内存里先生效"
        );
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(None),
            })
            .unwrap();
        assert_eq!(
            settings.memory().target_percent,
            40.0,
            "显式放弃：回到文件值"
        );
        drop(dir);
    }

    #[test]
    fn a_reload_that_touches_memory_target_yields_and_one_that_does_not_keeps_it() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        let _blocked = block_write(&settings);
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(Some(45.0)),
            })
            .unwrap();
        let untouched = q("# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\ntarget_percent = 40.0\n");
        settings.reload(config::parse(&untouched).unwrap());
        assert_eq!(
            settings.memory().target_percent,
            45.0,
            "文件没动 target_percent：保留"
        );
        let touched = q("# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\ntarget_percent = 50.0\n");
        settings.reload(config::parse(&touched).unwrap());
        assert_eq!(
            settings.memory().target_percent,
            50.0,
            "文件改了 target_percent：让位，以文件的新值为准"
        );
    }

    #[test]
    fn an_out_of_range_target_is_rejected_and_nothing_changes() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let error = settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(150.0)),
            })
            .unwrap_err();
        assert_eq!(error.field, "control.target_cpu");
        assert_eq!(settings.cpu().target, 30.0);
        // 跨字段规则同样生效（L9）：死区 5 要求目标落在 5–95
        let error = settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(3.0)),
            })
            .unwrap_err();
        assert_eq!(error.field, "control.deadband");
        assert_eq!(settings.overrides(), Overrides::default());
        assert_eq!(read(&settings), q(CONFIG), "被拒的请求不碰文件");
    }

    #[test]
    fn a_target_above_the_default_cap_is_rejected_with_the_file_pointer() {
        // CONFIG 没写 max_target_cpu、目标 30：生效上限 = max(90, 30) = 90
        let (_dir, mut settings) = on_disk(CONFIG);
        assert_eq!(settings.max_target_cpu(), 90.0);
        let error = settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(91.0)),
            })
            .unwrap_err();
        assert_eq!(error.field, "control.target_cpu");
        assert!(
            error.message.contains(
                "91.0 超过上限 90.0（缺省 90；需要更高目标时在配置文件设置 control.max_target_cpu）"
            ),
            "{}",
            error.message
        );
        assert_eq!(settings.cpu().target, 30.0);
        assert_eq!(settings.overrides(), Overrides::default());
        assert_eq!(read(&settings), q(CONFIG), "被拒的请求不碰文件");
        // 边界上的 90 放行
        assert!(matches!(
            settings
                .set_control(&ControlPatch {
                    enabled: Patch::Keep,
                    target_cpu: Patch::Set(Some(90.0)),
                })
                .unwrap(),
            WriteBack::Saved(_)
        ));
    }

    #[test]
    fn an_explicit_cap_limits_runtime_targets_and_shows_in_the_effective_value() {
        let (_dir, mut settings) = on_disk("[control]\ntarget_cpu = 30.0\nmax_target_cpu = 85.0\n");
        assert_eq!(settings.max_target_cpu(), 85.0);
        let error = settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(86.0)),
            })
            .unwrap_err();
        assert_eq!(error.field, "control.target_cpu");
        assert!(
            error.message.contains("control.max_target_cpu = 85.0"),
            "{}",
            error.message
        );
        assert_eq!(
            read(&settings),
            q("[control]\ntarget_cpu = 30.0\nmax_target_cpu = 85.0\n")
        );
        // 恰好在显式上限上：放行
        settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(85.0)),
            })
            .unwrap();
        assert_eq!(settings.cpu().target, 85.0);
    }

    #[test]
    fn an_old_config_with_a_high_target_keeps_it_and_the_cap_follows_the_file() {
        // 升级安全：老配置目标 95（配小死区）不报错，缺省上限即 95；运行时也改不过 95。
        // 死区取 2：推到 96 时死区交叉校验不抢先（2 < min(96, 4)），拦人的是软上限这条
        let (_dir, mut settings) = on_disk("[control]\ntarget_cpu = 95.0\ndeadband = 2.0\n");
        assert_eq!(
            (settings.cpu().target, settings.max_target_cpu()),
            (95.0, 95.0)
        );
        let error = settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(96.0)),
            })
            .unwrap_err();
        assert!(
            error.message.contains("96.0 超过上限 95.0") && error.message.contains("目标 95.0"),
            "{}",
            error.message
        );
        // 把目标降下来并写回：文件里的目标变成 90，缺省上限跟着文件走，仍是 90
        settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(90.0)),
            })
            .unwrap();
        settings.reload(config::parse(&read(&settings)).unwrap());
        assert_eq!(
            (settings.cpu().target, settings.max_target_cpu()),
            (90.0, 90.0)
        );
        let error = settings
            .set_control(&ControlPatch {
                enabled: Patch::Keep,
                target_cpu: Patch::Set(Some(91.0)),
            })
            .unwrap_err();
        assert!(error.message.contains("缺省 90"), "{}", error.message);
    }

    #[test]
    fn a_memory_change_marks_overridden_until_the_reload_confirms_it() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        let blocked = block_write(&settings);
        // 开关与目标各有一份没写回：两种修改都算「生效值与文件不一致」
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(Some(false)),
                target_percent: Patch::Set(Some(45.0)),
            })
            .unwrap();
        assert!(settings.memory_overridden(), "pending 在：与文件不一致");
        // 写回成功、调用方把写回的文件当一次重载交回：与文件一致了
        std::fs::remove_dir(blocked).unwrap();
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(Some(false)),
                target_percent: Patch::Set(Some(45.0)),
            })
            .unwrap();
        settings.reload(config::parse(&read(&settings)).unwrap());
        assert!(!settings.memory_overridden(), "写回确认后与文件一致");
        // 显式放弃：回到文件值，标记随之消失
        settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Set(None),
                target_percent: Patch::Set(None),
            })
            .unwrap();
        assert!(!settings.memory_overridden());
    }

    #[test]
    fn a_change_that_cannot_be_written_stays_in_memory_until_null() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let _obstacle = block_write(&settings);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        };
        assert!(matches!(
            settings.set_control(&patch).unwrap(),
            WriteBack::Failed(WriteError::Write(_))
        ));
        assert_eq!(
            (settings.cpu().target, settings.control_overridden()),
            (45.0, true),
            "写不进去：修改只在内存里生效"
        );
        assert_eq!(read(&settings), q(CONFIG));
        // null：放弃这份修改，回到文件里的值。没有要写的了，不再去碰文件
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(None),
        };
        assert_eq!(settings.set_control(&patch).unwrap(), WriteBack::Unchanged);
        assert_eq!(
            (settings.cpu().target, settings.control_overridden()),
            (30.0, false)
        );
    }

    #[test]
    fn a_good_write_back_takes_an_earlier_failed_one_along() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let obstacle = block_write(&settings);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        };
        settings.set_control(&patch).unwrap();
        assert!(settings.control_overridden());
        // 障碍撤掉，改另一个开关：上一次没写成的目标一起落盘
        std::fs::remove_dir(obstacle).unwrap();
        assert!(matches!(
            settings.set_http(&HttpPatch {
                enabled: Patch::Set(Some(false))
            }),
            WriteBack::Saved(_)
        ));
        assert_eq!(read(&settings), q("# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0  # 整机目标\n\n[api]\nhttp_enabled = false\n"));
        // 重载之后都写进去了，没有留在内存里的修改
        settings.reload(config::parse(&read(&settings)).unwrap());
        assert!(!settings.control_overridden() && !settings.http_overridden());
    }

    #[test]
    fn a_failed_change_yields_to_a_reload_that_touches_its_key_and_survives_one_that_does_not() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let _obstacle = block_write(&settings);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        };
        settings.set_control(&patch).unwrap();
        // 重载没有动这个键（文件里还是 30）：内存里的修改留着
        settings.reload(config::parse(&q("[store]\nretention_days = 3\n")).unwrap());
        assert_eq!(
            (settings.cpu().target, settings.control_overridden()),
            (45.0, true)
        );
        assert_eq!(settings.config.store.retention_days, 3, "重载本身生效");
        // 别人在文件里改了同一个键：以文件为准
        settings.reload(config::parse(&q("[control]\ntarget_cpu = 50.0\n")).unwrap());
        assert_eq!(
            (settings.cpu().target, settings.control_overridden()),
            (50.0, false)
        );
    }

    // 无配置文件时的写回从空文档开始只写改动键：在 Windows 上缺维持开关必然过不了校验，
    // 而本平台的守护进程必须带着合法配置才能启动（规格 §7/D2），该场景实际不可达——unix 专项
    #[cfg(unix)]
    #[test]
    fn a_missing_file_is_created_and_an_explicit_worker_cap_wins_over_the_core_count() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings =
            Settings::new(Config::default(), Some(dir.path().join("config.toml")), 8);
        let patch = HttpPatch {
            enabled: Patch::Set(Some(false)),
        };
        assert_eq!(
            settings.set_http(&patch),
            WriteBack::Saved(b"[api]\nhttp_enabled = false\n".to_vec())
        );
        // 重载之后显式配置生效
        settings.reload(
            config::parse("[control]\nmax_workers = 2\n[store]\nretention_days = 3\n").unwrap(),
        );
        assert_eq!(
            settings.cpu().max_workers,
            2,
            "显式配置优先于跟随核数的默认值"
        );
        assert_eq!(settings.config.store.retention_days, 3);
    }

    /// Windows 上「显式 worker 上限覆盖核数默认」的语义单独验证（重载路径平台中立）。
    #[cfg(windows)]
    #[test]
    fn an_explicit_worker_cap_wins_over_the_core_count_after_a_reload() {
        let mut settings = Settings::new(
            config::parse(&q(
                "[control]\nmax_workers = 2\n[store]\nretention_days = 3\n",
            ))
            .unwrap(),
            None,
            8,
        );
        settings.reload(
            config::parse(&q(
                "[control]\nmax_workers = 2\n[store]\nretention_days = 3\n",
            ))
            .unwrap(),
        );
        assert_eq!(
            settings.cpu().max_workers,
            2,
            "显式配置优先于跟随核数的默认值"
        );
    }

    #[test]
    fn without_a_config_file_to_write_to_a_change_only_lives_in_memory() {
        // 启动时哪里都没有配置文件，环境里也没有可以新建它的位置（Task 33 给不出写回的目标）
        let mut settings = Settings::new(Config::default(), None, 8);
        let patch = HttpPatch {
            enabled: Patch::Set(Some(false)),
        };
        assert_eq!(
            settings.set_http(&patch),
            WriteBack::Failed(WriteError::Nowhere)
        );
        assert!(
            !settings.http_enabled() && settings.http_overridden(),
            "修改只在内存里生效"
        );
    }

    #[test]
    fn reload_reports_fields_that_need_a_restart_and_keeps_their_old_values() {
        let (_dir, mut settings) = on_disk(CONFIG);
        let restart = settings.reload(config::parse(&q("[api]\nhttp_listen = \"127.0.0.1:7789\"\n[store]\npath = \"/var/lib/resguard/history.db\"\n")).unwrap());
        assert_eq!(restart, vec!["store.path", "api.http_listen"]);
        assert_eq!(
            settings.config.api.http_listen, "127.0.0.1:7788",
            "监听地址没变：新值要重启才生效"
        );
        // 预期值与默认配置同源（store.path 的默认值按平台分叉，规格 D9）
        assert_eq!(
            settings.config.store.path,
            config::Config::default().store.path
        );
    }

    #[test]
    fn fractional_targets_are_written_the_short_way_round() {
        let (_dir, mut settings) = on_disk("[control]\ntarget_cpu = 30.0\n");
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(33.3)),
        };
        settings.set_control(&patch).unwrap();
        assert_eq!(read(&settings), q("[control]\ntarget_cpu = 33.3\n"));
    }
}
