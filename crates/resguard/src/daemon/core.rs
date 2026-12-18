//! `DaemonCore`：守护进程的控制回路（架构说明 §1、§5、§7）。每秒一拍：回收 → 采样 → 决策 → 执行 → 记账。
//!
//! 不开线程、不读真实时间、不碰 tokio：时间由 `tick(now_ms)` 传入，采集器与负载程序是构造参数，
//! 测试可以直接喂采样序列。真实的时间与线程在 `run.rs`，API 一侧的包装在 `shared.rs`。

use std::path::PathBuf;

use resguard_api::proto::{
    ApiError, CleanupBody, CleanupView, ControlPatch, ControlView, EventDto, HistoryPointDto,
    HttpPatch, HttpView, MemoryPatch, MemoryView, SchedulePatch, ScheduleView, StatusResponse,
    TargetBounds,
};
use resguard_core::collector::{Collector, ProcIds, SampleResult};
use resguard_core::config::{self, limits, reload::ReloadGate, Config, ConfigError};
use resguard_core::controller::{
    cpu, memory, ControlDecision, Controller, MAX_CONSECUTIVE_FAILURES,
};
use resguard_core::load::{LoadCommand, LoadEvent, LoadManager};
use resguard_core::model::Snapshot;
use resguard_core::store::resilient::{Notice, StoreHandle};
use resguard_core::store::StoreError;

use super::settings::Settings;
use super::settings::WriteBack;
use super::storm::{Storm, STORM_EXITS, STORM_HOLD_MS};

/// 同一条告警重复出现的最小间隔：采样持续失败、拉起子进程持续失败时，不每秒刷屏。
pub const ERROR_REPEAT_MS: i64 = 60_000;
/// 超过正常拍间隔的时间跳变／休眠告警阈值。
const SCHEDULE_GAP_MS: i64 = 5_000;
/// `GET /api/history` 不带窗口时取最近一小时（总览 C-2）。
pub const HISTORY_WINDOW_MS: i64 = 3_600_000;

/// `DaemonCore` 发出的一条事件：已经写进 events 表，调用方再把它打到 stderr。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Unix 毫秒
    pub ts: i64,
    /// info / warn / error / control
    pub kind: String,
    pub message: String,
}

/// 构造参数。
pub struct Parts {
    pub collector: Box<dyn Collector>,
    /// 本二进制的路径：`LoadManager` 用它把自己再拉起来，扮演 worker 与 holder。
    pub program: PathBuf,
    pub config: Config,
    /// 运行时修改写回的配置文件（Task 24）。没有地方可写时为 `None`。
    pub config_path: Option<PathBuf>,
    /// 已经展开 `~` 的库文件路径。
    pub store_path: PathBuf,
    pub now_ms: i64,
}

pub struct DaemonCore {
    collector: Box<dyn Collector>,
    load: LoadManager,
    store: StoreHandle,
    settings: Settings,
    controller: Controller,
    /// 两类子进程各有一个崩溃风暴计数（Task 25）。
    worker_storm: Storm,
    holder_storm: Storm,
    started_ms: i64,
    last_tick_ms: i64,
    /// 最近一次成功的采样。
    last: Option<Snapshot>,
    /// 最近一次决策的区间；还没有决策过时为 `None`。
    zone: Option<cpu::Zone>,
    saturated: bool,
    /// 上一拍末尾的状态：`status()` 不带时间参数，读的是它们。
    cpu_suspended: bool,
    mem_suspended: bool,
    http_listening: bool,
    block_size: usize,
    block_total: Option<u64>,
    /// 下一次允许重复报「采样仍在失败」的时刻。
    next_failure_warn_ms: i64,
    /// 下一次允许重复报「拉起失败」的时刻。
    next_spawn_error_ms: i64,
    /// 本拍产生的事件，等调用方取走。
    log: Vec<Event>,
    /// 配置重载的去重（L3）。
    reload: ReloadGate,
    schedule: Option<ScheduleView>,
    last_schedule_gap_warn_ms: Option<i64>,
}

impl DaemonCore {
    /// 打开库（打不开就降级）、记一条启动事件。**这个函数不失败**（总览 D-14）。
    pub fn new(parts: Parts) -> (DaemonCore, Vec<Event>) {
        let Parts {
            collector,
            program,
            config,
            config_path,
            store_path,
            now_ms,
        } = parts;
        let ncpu = collector.ncpu();
        let (store, notices) = StoreHandle::open(
            &store_path,
            config.store.retention_days,
            config.store.auto_cleanup,
            now_ms,
        );
        let mut core = Self {
            collector,
            load: LoadManager::new(program, memory::block_size_for(0)),
            store,
            settings: Settings::new(config, config_path, ncpu),
            controller: Controller::new(ncpu),
            worker_storm: Storm::default(),
            holder_storm: Storm::default(),
            started_ms: now_ms,
            last_tick_ms: now_ms,
            last: None,
            zone: None,
            saturated: false,
            cpu_suspended: false,
            mem_suspended: false,
            http_listening: false,
            block_size: memory::block_size_for(0),
            block_total: None,
            next_failure_warn_ms: 0,
            next_spawn_error_ms: 0,
            log: Vec::new(),
            reload: ReloadGate::default(),
            schedule: None,
            last_schedule_gap_warn_ms: None,
        };
        core.emit(now_ms, "info", "ResGuard 已启动");
        core.refresh_schedule(now_ms, true);
        for notice in &notices {
            core.notice(now_ms, notice);
        }
        let events = std::mem::take(&mut core.log);
        (core, events)
    }

    /// 走一拍，返回这一拍产生的事件。
    pub fn tick(&mut self, now_ms: i64) -> Vec<Event> {
        self.refresh_schedule(now_ms, false);
        self.last_tick_ms = now_ms;
        let exits = self.load.reap();
        self.settle_exits(now_ms, &exits);
        let procs = self.load.proc_ids();
        match self.collector.sample(&procs, now_ms) {
            SampleResult::Data(snapshot) => self.on_sample(*snapshot, now_ms),
            // 首采样点（或失败后的第一个采样点）只记了基线：没有决策可执行，只补发心跳
            SampleResult::Warmup => self.load.heartbeat(),
            SampleResult::Failed(reason) => self.on_failure(now_ms, &reason),
        }
        // 采样失败／预热也不能让负载越过计划窗口；仅执行既有 disabled 分支，不推进采样恢复计数。
        if !self.schedule_allows_load() {
            self.stop_scheduled_load(now_ms);
        }
        self.cpu_suspended = self.worker_storm.holding(now_ms);
        self.mem_suspended = self.holder_storm.holding(now_ms);
        std::mem::take(&mut self.log)
    }

    /// SIGTERM / SIGINT：结束全部子进程，把缓冲里的采样落盘（架构说明 §5：目标 2 秒内）。返回产生的事件。
    pub fn shutdown(&mut self, now_ms: i64) -> Vec<Event> {
        self.load.shutdown();
        for notice in self.store.flush(now_ms) {
            self.notice(now_ms, &notice);
        }
        self.emit(now_ms, "info", "ResGuard 已停止");
        std::mem::take(&mut self.log)
    }

    pub fn status(&self) -> StatusResponse {
        let cpu = self.settings.cpu();
        let memory = self.settings.memory();
        // 步进边界与 `set_control` 同锚：死区来自配置文件，CPU 上界再与以配置文件里的
        // control 节算出的生效软上限取小——区间内每个整数 PUT 都被接受，区间外都被 400。
        let control_bounds =
            config::cpu_target_step_bounds(cpu.deadband, self.settings.max_target_cpu());
        let memory_bounds = config::memory_target_step_bounds(memory.safety_floor_percent);
        let mem = &self.controller.mem;
        let load = self.load.worker_state();
        let pids = self.load.proc_ids();
        StatusResponse {
            ts: self
                .last
                .as_ref()
                .map_or(self.started_ms, |snapshot| snapshot.ts),
            snapshot: self.last.clone(),
            control: ControlView {
                enabled: cpu.enabled,
                target_cpu: cpu.target,
                max_target_cpu: self.settings.max_target_cpu(),
                deadband: cpu.deadband,
                max_workers: cpu.max_workers,
                zone: self.zone.map_or("warmup", cpu::Zone::label).into(),
                d: self.controller.cpu.d,
                workers: pids.workers.len() as u32,
                worker_pids: pids.workers,
                saturated: self.saturated,
                worker_gain: self.controller.cpu.gain,
                suspended: self.cpu_suspended,
                overridden: self.settings.control_overridden(),
                target_bounds: Some(TargetBounds {
                    low: control_bounds.0,
                    high: control_bounds.1,
                }),
            },
            memory: MemoryView {
                enabled: memory.enabled,
                target_percent: memory.target_percent,
                deadband_percent: memory.deadband_percent,
                safety_floor_percent: memory.safety_floor_percent,
                phase: mem.phase.label().into(),
                // M4：面板上的持有量是 holder 的实际驻留量
                held_bytes: load.holder_resident,
                held_target_bytes: mem.held_cmd,
                holder_alive: load.holder_alive,
                holder_pid: pids.holder,
                suspended: self.mem_suspended,
                overridden: self.settings.memory_overridden(),
                target_bounds: Some(TargetBounds {
                    low: memory_bounds.0,
                    high: memory_bounds.1,
                }),
            },
            paused: self.controller.pause.paused,
            fail_streak: self.controller.pause.fail_streak,
            store_degraded: self.store.degraded(),
            http: HttpView {
                enabled: self.settings.http_enabled(),
                listen: self.settings.config.api.http_listen.clone(),
                listening: self.http_listening,
                overridden: self.settings.http_overridden(),
            },
            schedule: self.schedule_view(self.last_tick_ms),
            uptime_ms: (self.last_tick_ms - self.started_ms).max(0),
            platform: resguard_api::proto::platform_view(),
        }
    }

    /// 历史查询。`to_ms` 缺省是现在，`from_ms` 缺省是往前一小时。
    pub fn history(
        &self,
        from_ms: Option<i64>,
        to_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<Vec<HistoryPointDto>, ApiError> {
        let to_ms = to_ms.unwrap_or(now_ms);
        let from_ms = from_ms.unwrap_or(to_ms - HISTORY_WINDOW_MS);
        let points = self
            .store
            .history(from_ms, to_ms, now_ms)
            .map_err(store_error)?;
        Ok(points.into_iter().map(HistoryPointDto::from).collect())
    }

    /// 最近的事件，新的在前。存储降级中不可用。
    pub fn events(&self, limit: u32) -> Result<Vec<EventDto>, ApiError> {
        let rows = self.store.recent_events(limit).map_err(store_error)?;
        Ok(rows.into_iter().map(EventDto::from).collect())
    }

    /// holder 的块尺寸（M5）。
    pub fn block_size(&self) -> usize {
        self.block_size
    }

    /// `PUT /api/control`（总览 §4）：修改写回配置文件，再走一次配置重载；写不进去就只在内存里生效。
    /// 校验与配置文件是同一套规则（L9）：越界的值被拒，文件不动，也不记事件。新目标在下一拍的决策里生效。
    pub fn control(&mut self, patch: &ControlPatch, now_ms: i64) -> Result<ControlView, ApiError> {
        let written = self.settings.set_control(patch).map_err(config_error)?;
        self.after_write_back(written, now_ms);
        let view = self.status().control;
        self.emit(
            now_ms,
            "control",
            format!(
                "CPU 控制更新：enabled = {}，target_cpu = {:.1}",
                view.enabled, view.target_cpu
            ),
        );
        Ok(view)
    }

    /// HTTP 的应有状态：内存里生效的值（写回成功的，就是配置文件里的值）。`run.rs` 据此启停 HTTP 服务。
    pub fn http_wanted(&self) -> bool {
        self.settings.http_enabled()
    }

    /// `PUT /api/http`（总览 §4）：同 `control`。
    pub fn set_http(&mut self, patch: &HttpPatch, now_ms: i64) -> Result<HttpView, ApiError> {
        let written = self.settings.set_http(patch);
        self.after_write_back(written, now_ms);
        self.emit(
            now_ms,
            "control",
            if self.http_wanted() {
                "HTTP 开关：开"
            } else {
                "HTTP 开关：关"
            },
        );
        Ok(self.status().http)
    }

    /// `PUT /api/memory`（规格增量 §2.3）：与 `control` 同一条路——先写回配置文件再走一次重载；
    /// 写不进去就只在内存里生效。目标与开关共用 `config::validate` 的一套规则（与 CPU 目标同款），
    /// 越界的值被拒（400），文件不动，也不记事件。
    pub fn set_memory(&mut self, patch: &MemoryPatch, now_ms: i64) -> Result<MemoryView, ApiError> {
        let written = self.settings.set_memory(patch).map_err(config_error)?;
        self.after_write_back(written, now_ms);
        let memory = self.settings.memory();
        self.emit(
            now_ms,
            "control",
            format!(
                "内存控制更新：enabled = {}，target_percent = {:.1}",
                memory.enabled, memory.target_percent
            ),
        );
        Ok(self.status().memory)
    }

    pub fn set_schedule(
        &mut self,
        patch: &SchedulePatch,
        now_ms: i64,
    ) -> Result<ScheduleView, ApiError> {
        let written = self.settings.set_schedule(patch).map_err(config_error)?;
        self.after_write_back(written, now_ms);
        let view = self
            .schedule_view(now_ms)
            .ok_or_else(|| ApiError::bad_request("schedule", "计划已从配置文件移除"))?;
        self.emit(
            now_ms,
            "control",
            if view.enabled {
                "运行计划已启用"
            } else {
                "运行计划已停用"
            },
        );
        Ok(view)
    }

    fn schedule_view(&self, now_ms: i64) -> Option<ScheduleView> {
        use resguard_core::schedule::{evaluate, parse_duration, Trigger};
        let section = self.settings.config.schedule.first()?;
        // 所有配置入口均已校验。只从生效配置解析，绝不把解析失败当作无计划放开维持。
        let trigger = Trigger::parse(
            section.every.as_deref(),
            section.cron.as_deref(),
            section.at.as_deref(),
        )
        .expect("已校验的计划触发");
        let duration_ms = parse_duration(&section.duration).expect("已校验的计划时长");
        let window = evaluate(&trigger, duration_ms, now_ms, &chrono::Local);
        let enabled = self.settings.schedule_enabled().expect("已有计划");
        Some(ScheduleView {
            enabled,
            active: enabled && window.in_window,
            start_ms: window.start_ms,
            end_ms: window.end_ms,
            next_ms: window.next_ms,
            trigger: trigger.describe(),
            duration_ms,
            expired: window.expired,
            overridden: self.settings.overrides().schedule_enabled.is_some(),
        })
    }

    fn schedule_allows_load(&self) -> bool {
        self.schedule
            .as_ref()
            .is_none_or(|s| !s.enabled || s.active)
    }

    fn refresh_schedule(&mut self, now_ms: i64, startup: bool) {
        let next = self.schedule_view(now_ms);
        if let Some(s) = next.as_ref().filter(|s| s.enabled) {
            let gap = now_ms.saturating_sub(self.last_tick_ms);
            if !startup
                && !(0..=SCHEDULE_GAP_MS).contains(&gap)
                && self
                    .last_schedule_gap_warn_ms
                    .is_none_or(|last| now_ms.abs_diff(last) >= ERROR_REPEAT_MS as u64)
            {
                self.last_schedule_gap_warn_ms = Some(now_ms);
                self.emit(
                    now_ms,
                    "warn",
                    format!("检测到时间跳变/休眠唤醒（间隔 {gap} ms），期间计划窗口未观测"),
                );
            }
            let was_active = self
                .schedule
                .as_ref()
                .is_some_and(|old| old.enabled && old.active);
            if startup && s.active {
                self.emit(
                    now_ms,
                    "info",
                    format!(
                        "启动时已在计划窗口内（{}–{}）",
                        schedule_time(s.start_ms),
                        schedule_time(s.end_ms)
                    ),
                );
            } else if !startup && s.active && !was_active {
                self.emit(
                    now_ms,
                    "control",
                    format!(
                        "计划窗口开始：{}，维持恢复（手动总开关开启时，至 {}）",
                        s.trigger,
                        schedule_time(s.end_ms)
                    ),
                );
            } else if !startup && !s.active && was_active {
                self.emit(
                    now_ms,
                    "control",
                    format!(
                        "计划窗口结束，维持暂停（下次 {}）",
                        schedule_time(s.next_ms)
                    ),
                );
            }
            if s.expired
                && s.trigger.starts_with("at ")
                && (startup || self.schedule.as_ref().is_none_or(|old| !old.expired))
            {
                self.emit(
                    now_ms,
                    "info",
                    format!("一次性计划已结束（{}），不再执行", s.trigger),
                );
            }
        }
        self.schedule = next;
    }

    fn stop_scheduled_load(&mut self, now_ms: i64) {
        let Some(sample) = self.last.as_ref() else {
            return;
        };
        let cpu_cfg = cpu::CpuConfig {
            enabled: false,
            ..self.settings.cpu()
        };
        let mem_cfg = memory::MemConfig {
            enabled: false,
            ..self.settings.memory()
        };
        let (cpu_state, cpu_action) =
            cpu::step(self.controller.cpu, sample, &cpu_cfg, now_ms, false);
        let load = self.load.worker_state();
        let (mem_state, mem_action) = memory::step(
            self.controller.mem,
            sample,
            load.holder_resident,
            load.holder_alive,
            &mem_cfg,
            now_ms,
            false,
        );
        self.controller.cpu = cpu_state;
        self.controller.mem = mem_state;
        self.zone = Some(cpu_action.zone);
        self.saturated = cpu_action.saturated;
        self.apply(
            ControlDecision {
                cpu: cpu_action,
                mem: mem_action,
                paused: self.controller.pause.paused,
                resumed: false,
            },
            now_ms,
        );
    }

    /// 运行时修改写回之后（总览 §4）。写成了：把写进去的字节当一次配置重载——与 SIGHUP 同一条路，
    /// 去重也记下它，文件监听稍后的触发不算第二次（L3）。没写进去：修改只在内存里生效，记一条 error。
    fn after_write_back(&mut self, written: WriteBack, now_ms: i64) {
        match written {
            WriteBack::Saved(bytes) => self.reload_config(&bytes, now_ms),
            WriteBack::Unchanged => {}
            WriteBack::Failed(error) => {
                self.emit(
                    now_ms,
                    "error",
                    format!(
                        "运行时修改写回配置文件失败，只在内存里生效，重启后回到文件里的值：{error}"
                    ),
                );
            }
        }
    }

    /// serve 一侧的回报：HTTP 开始监听了，或者已经停了。状态没变就不记事件。
    pub fn report_listening(&mut self, listening: bool, now_ms: i64) {
        if self.http_listening == listening {
            return;
        }
        self.http_listening = listening;
        let message = if listening {
            format!("HTTP 开始监听 {}", self.settings.config.api.http_listen)
        } else {
            "HTTP 已停止监听".to_owned()
        };
        self.emit(now_ms, "info", message);
    }

    /// serve 一侧的回报：HTTP 应当开着，却起不来（多半是端口被占用）。面板上仍显示「没在监听」。
    pub fn report_http_failure(&mut self, reason: &str, now_ms: i64) {
        self.http_listening = false;
        self.emit(now_ms, "error", format!("HTTP 起不来，稍后重试：{reason}"));
    }

    /// `POST /api/cleanup`：不带 `older_than_days` 时用配置里的保留期。
    pub fn cleanup(&mut self, body: &CleanupBody, now_ms: i64) -> Result<CleanupView, ApiError> {
        let days = body
            .older_than_days
            .unwrap_or(self.settings.config.store.retention_days);
        if !(limits::RETENTION_DAYS.0..=limits::RETENTION_DAYS.1).contains(&days) {
            return Err(ApiError::bad_request(
                "older_than_days",
                format!(
                    "必须在 {}–{} 之间",
                    limits::RETENTION_DAYS.0,
                    limits::RETENTION_DAYS.1
                ),
            ));
        }
        match self.store.cleanup(days, now_ms) {
            Ok(report) => {
                self.emit(
                    now_ms,
                    "control",
                    format!(
                        "手动清理：保留 {days} 天，删除 {} 个聚合点、{} 条事件",
                        report.samples_1m, report.events
                    ),
                );
                Ok(CleanupView {
                    older_than_days: days,
                    samples_1m: report.samples_1m,
                    events: report.events,
                })
            }
            Err((error, notices)) => {
                for notice in notices {
                    self.notice(now_ms, &notice);
                }
                Err(store_error(error))
            }
        }
    }

    /// 记下启动时那份配置的内容：之后文件没变就不算一次重载。
    pub fn prime_reload(&mut self, bytes: &[u8]) {
        self.reload.admit(bytes);
    }

    /// 配置重载（SIGHUP 或文件监听，L3）。内容没变什么都不做。
    /// 非法配置保留旧配置并记 error（架构说明 §5）；需要重启才生效的字段维持旧值并告警。
    pub fn reload_config(&mut self, bytes: &[u8], now_ms: i64) {
        if self.reload.admit(bytes).is_none() {
            return;
        }
        let text = String::from_utf8_lossy(bytes);
        match config::parse(&text) {
            Ok(new) => {
                let restart = self.settings.reload(new);
                let store = &self.settings.config.store;
                self.store
                    .set_retention_policy(store.retention_days, store.auto_cleanup);
                self.emit(now_ms, "info", "配置已重载");
                if !restart.is_empty() {
                    self.emit(
                        now_ms,
                        "warn",
                        format!("有配置项要重启才生效，仍是旧值：{}", restart.join("、")),
                    );
                }
            }
            Err(error) => self.emit(
                now_ms,
                "error",
                format!("新配置被拒，继续用旧配置：{error}"),
            ),
        }
    }

    /// 回收到的异常退出。worker 记入风暴计数；holder 另记一条 warn——清账在随后内存控制律的 M1 分支里。
    fn settle_exits(&mut self, now_ms: i64, exits: &[LoadEvent]) {
        for exit in exits {
            match exit {
                LoadEvent::WorkerExited => {
                    let (storm, started) = std::mem::take(&mut self.worker_storm).record(now_ms);
                    self.worker_storm = storm;
                    // 暂停期内再次触发只是延长，不重复报
                    self.controller.cpu.suspended_until = self.worker_storm.deadline();
                    if started {
                        self.emit(now_ms, "error", format!("CPU worker 崩溃风暴：一分钟内退出超过 {STORM_EXITS} 次，暂停期内只降不升 D"));
                    }
                }
                LoadEvent::HolderExited => {
                    let (storm, started) = std::mem::take(&mut self.holder_storm).record(now_ms);
                    self.holder_storm = storm;
                    self.controller.mem.suspended_until = self.holder_storm.deadline();
                    if started {
                        self.emit(now_ms, "error", format!("内存 holder 崩溃风暴：一分钟内退出超过 {STORM_EXITS} 次，{hold} 秒内不重建", hold = STORM_HOLD_MS / 1000));
                    } else if !self.holder_storm.holding(now_ms) {
                        self.emit(now_ms, "warn", "内存 holder 已退出，持有量清零");
                    }
                }
            }
        }
    }

    fn on_sample(&mut self, sample: Snapshot, now_ms: i64) {
        self.last = Some(sample.clone());
        // M5：块尺寸跟着总内存走，只影响之后拉起的 holder
        if self.block_total != Some(sample.mem_total) {
            self.block_total = Some(sample.mem_total);
            self.block_size = memory::block_size_for(sample.mem_total);
            self.load.set_block_size(self.block_size);
        }
        let before = self.controller.mem.phase;
        let cpu_config = cpu::CpuConfig {
            enabled: self.settings.cpu().enabled && self.schedule_allows_load(),
            ..self.settings.cpu()
        };
        let mem_config = memory::MemConfig {
            enabled: self.settings.memory().enabled && self.schedule_allows_load(),
            ..self.settings.memory()
        };
        let decision = self.controller.on_sample(
            &sample,
            &self.load.worker_state(),
            &cpu_config,
            &mem_config,
            now_ms,
        );
        self.zone = Some(decision.cpu.zone);
        self.saturated = decision.cpu.saturated;
        if decision.resumed {
            self.emit(now_ms, "info", "采样恢复，控制回路继续增减");
        }
        if self.controller.mem.phase == memory::MemPhase::FloorTripped
            && before != memory::MemPhase::FloorTripped
        {
            let available = 100.0 * sample.mem_available as f32 / sample.mem_total.max(1) as f32;
            self.emit(
                now_ms,
                "warn",
                format!(
                    "可用内存 {available:.1}%，跌破安全底线 {}%：holder 释放全部持有",
                    self.settings.memory().safety_floor_percent
                ),
            );
        }
        for notice in self.store.push(sample, now_ms) {
            self.notice(now_ms, &notice);
        }
        for notice in self.store.maintain(now_ms) {
            self.notice(now_ms, &notice);
        }
        self.apply(decision, now_ms);
    }

    /// 采样失败：跳过这一拍，只补发心跳。每次失败记 warn；进入暂停记 error；暂停期间每分钟提醒一次。
    fn on_failure(&mut self, now_ms: i64, reason: &str) {
        self.load.heartbeat();
        if self.controller.on_failure() {
            self.next_failure_warn_ms = now_ms + ERROR_REPEAT_MS;
            self.emit(
                now_ms,
                "error",
                format!("采样连续失败 {MAX_CONSECUTIVE_FAILURES} 次，控制回路暂停增减：{reason}"),
            );
        } else if !self.controller.pause.paused {
            self.emit(now_ms, "warn", format!("采样失败，跳过这一拍：{reason}"));
        } else if now_ms >= self.next_failure_warn_ms {
            self.next_failure_warn_ms = now_ms + ERROR_REPEAT_MS;
            let streak = self.controller.pause.fail_streak;
            self.emit(
                now_ms,
                "warn",
                format!("采样仍在失败（已连续 {streak} 次）：{reason}"),
            );
        }
    }

    /// 执行决策：让进程布局与命令一致。拉起失败不影响下一拍重试，但按分钟限频报 error。
    fn apply(&mut self, decision: ControlDecision, now_ms: i64) {
        let holder_alive = self.load.holder_alive();
        let command = LoadCommand::from_decision(&decision.cpu, &decision.mem, holder_alive);
        let before = self.load.proc_ids();
        let Err(error) = self.load.apply(&command) else {
            self.report_changes(now_ms, &before, decision.cpu.d);
            return;
        };
        if now_ms >= self.next_spawn_error_ms {
            self.next_spawn_error_ms = now_ms + ERROR_REPEAT_MS;
            self.emit(
                now_ms,
                "error",
                format!("拉起负载子进程失败，下一拍重试：{error}"),
            );
        }
    }

    /// worker 增减与 holder 启停记 control 事件（规格 §3.3）。
    fn report_changes(&mut self, now_ms: i64, before: &ProcIds, d: f32) {
        let after = self.load.proc_ids();
        if after.workers.len() != before.workers.len() {
            self.emit(
                now_ms,
                "control",
                format!(
                    "CPU worker 数 {} → {}（D = {d:.2}）",
                    before.workers.len(),
                    after.workers.len()
                ),
            );
        }
        if before.holder.is_none() && after.holder.is_some() {
            self.emit(now_ms, "control", "内存 holder 已启动");
        }
        if before.holder.is_some() && after.holder.is_none() {
            self.emit(now_ms, "control", "内存 holder 已结束");
        }
    }

    /// 记一条事件：写进 events 表；存储因此报出的告警也是事件。都留给调用方打到 stderr。
    fn emit(&mut self, now_ms: i64, kind: &str, message: impl Into<String>) {
        let message = message.into();
        self.log.push(Event {
            ts: now_ms,
            kind: kind.into(),
            message: message.clone(),
        });
        for notice in self.store.add_event(now_ms, kind, &message) {
            self.notice(now_ms, &notice);
        }
    }

    fn notice(&mut self, now_ms: i64, notice: &Notice) {
        self.log.push(Event {
            ts: now_ms,
            kind: notice.kind().into(),
            message: notice.message().to_string(),
        });
    }
}

fn schedule_time(ms: Option<i64>) -> String {
    ms.map_or_else(|| "无".into(), crate::timefmt::local)
}

fn store_error(error: StoreError) -> ApiError {
    ApiError::StoreUnavailable(error.to_string())
}

fn config_error(error: ConfigError) -> ApiError {
    ApiError::BadRequest {
        field: error.field,
        message: error.message,
    }
}

// 全部用例都经由 testsupport 的 Rig 跑假负载程序（/bin/sh 脚本）——unix 专属。Windows CI
// 覆盖采集器、锁、命名管道、CLI 与校验规则；控制环拉起/回收 worker 的行为留待真机清单
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::daemon::testsupport::{
        block_write_back, close, idle, kinds, low_memory, machine, parts, storm_errors,
        tight_memory, wait_until, FakeCollector, Rig, CONFIG, GIB, MIB,
    };
    use resguard_api::proto::{ApiError, Patch};
    use resguard_core::collector::ProcIds;
    use resguard_core::config;

    const PLAN_START: i64 = 1_797_292_800_000;

    fn plan_rig(now: i64, manual: bool) -> (Rig, Vec<Event>) {
        let collector = FakeCollector::steady(idle());
        let dir = tempfile::tempdir().unwrap();
        let base = parts(&collector, dir.path());
        let text = format!("[control]\nenabled = {manual}\n[memory]\nenabled = {manual}\n[[schedule]]\nat = {:?}\nduration = \"3s\"\n", crate::timefmt::local(PLAN_START).replace(' ', "T"));
        std::fs::write(base.config_path.as_ref().unwrap(), &text).unwrap();
        let config_path = base.config_path.clone().unwrap();
        let (core, events) = DaemonCore::new(Parts {
            config: config::parse(&text).unwrap(),
            now_ms: now,
            ..base
        });
        (
            Rig {
                core,
                dir,
                collector,
                now_ms: now,
                config_path,
            },
            events,
        )
    }

    #[test]
    fn schedule_windows_gate_both_loads_and_leave_monitoring_running() {
        for manual in [false, true] {
            let (mut rig, _) = plan_rig(PLAN_START - 2_000, manual);
            rig.tick();
            assert_eq!(rig.core.status().control.workers, 0);
            assert!(!rig.core.status().memory.holder_alive);
            let events = rig.tick();
            assert!(events.iter().any(|e| e.message.contains("计划窗口开始")));
            assert_eq!(rig.core.status().control.workers > 0, manual);
            assert_eq!(rig.core.status().memory.holder_alive, manual);
            rig.events_of(2);
            let gain = rig.core.status().control.worker_gain;
            let events = rig.tick();
            assert!(events.iter().any(|e| e.message.contains("计划窗口结束")));
            let status = rig.core.status();
            assert_eq!(status.control.workers, 0);
            assert!(!status.memory.holder_alive);
            assert_eq!(status.control.worker_gain, gain);
            assert_eq!(status.snapshot.unwrap().ts, PLAN_START + 3_000);
            assert!(status.schedule.unwrap().expired);
        }
    }

    #[test]
    fn schedule_end_releases_load_even_when_sampling_fails() {
        let (mut rig, startup) = plan_rig(PLAN_START + 1_000, true);
        assert!(startup
            .iter()
            .any(|e| e.message.contains("启动时已在计划窗口内")));
        rig.tick();
        assert!(rig.core.status().memory.holder_alive);
        rig.collector
            .push(SampleResult::Failed("unavailable".into()));
        rig.tick();
        assert_eq!(rig.core.status().control.workers, 0);
        assert!(!rig.core.status().memory.holder_alive);
    }

    #[test]
    fn schedule_switch_write_failure_clear_and_hot_reload_are_visible() {
        let (mut rig, _) = plan_rig(PLAN_START - 5_000, true);
        let _blocked = block_write_back(&rig.config_path);
        let view = rig
            .core
            .set_schedule(
                &SchedulePatch {
                    enabled: Patch::Set(Some(false)),
                },
                rig.now_ms,
            )
            .unwrap();
        assert!(!view.enabled && view.overridden);
        rig.tick();
        assert!(
            rig.core.status().memory.holder_alive,
            "停用计划恢复基础维持"
        );
        rig.core
            .set_schedule(
                &SchedulePatch {
                    enabled: Patch::Set(None),
                },
                rig.now_ms,
            )
            .unwrap();
        rig.tick();
        assert!(!rig.core.status().memory.holder_alive);
        rig.core
            .reload_config(b"[api]\nhttp_enabled = false\n", rig.now_ms);
        rig.tick();
        assert!(rig.core.status().schedule.is_none());
        assert!(rig.core.status().memory.holder_alive);
        assert!(rig
            .core
            .set_schedule(&SchedulePatch::default(), rig.now_ms)
            .is_err());
    }

    #[test]
    fn schedule_expiry_and_clock_gaps_are_reported_without_catching_up() {
        let (mut rig, startup) = plan_rig(PLAN_START + 10_000, true);
        assert!(startup
            .iter()
            .any(|e| e.message.contains("一次性计划已结束")));
        let events = rig.core.tick(PLAN_START + 20_000);
        assert_eq!(
            events
                .iter()
                .filter(|e| e.message.contains("时间跳变"))
                .count(),
            1
        );
        assert!(!rig.core.status().memory.holder_alive);
        let events = rig.core.tick(PLAN_START + 30_000);
        assert!(!events.iter().any(|e| e.message.contains("时间跳变")));
        let events = rig.core.tick(PLAN_START - 1_000);
        assert!(
            !events.iter().any(|e| e.message.contains("时间跳变")),
            "回拨不绕过告警限频"
        );
    }

    #[test]
    fn the_first_sample_only_records_a_baseline() {
        // L2：首采样点只记基线——不决策、不拉起负载，只补发心跳
        let mut rig = Rig::new(FakeCollector::scripted([
            SampleResult::Warmup,
            SampleResult::Data(Box::new(machine(30.0, 4 * GIB))),
        ]));
        assert!(rig.tick().is_empty(), "预热拍不产生事件");
        let status = rig.core.status();
        assert_eq!(status.control.zone, "warmup");
        assert!(status.snapshot.is_none(), "还没有可用的快照");
        assert_eq!(status.control.workers, 0);
        assert!(!status.memory.holder_alive);
        assert_eq!(
            (status.http.enabled, status.http.listening),
            (false, false),
            "配置里关着 HTTP"
        );
        assert!(rig.tick().is_empty(), "CPU 与内存都在目标带里：不产生事件");
        assert_eq!(rig.core.status().control.zone, "inside");
    }

    #[test]
    fn a_good_sample_drives_the_load_and_lands_in_the_store() {
        let mut rig = Rig::new(FakeCollector::scripted([
            SampleResult::Warmup,
            SampleResult::Data(Box::new(idle())),
        ]));
        rig.tick();
        let events = rig.tick();
        let status = rig.core.status();
        assert_eq!(status.control.zone, "below");
        assert_eq!(
            status.control.workers, 1,
            "D = (30 − 10) / 25 = 0.8，向上取整是 1 个 worker"
        );
        assert_eq!(status.control.worker_pids.len(), 1);
        assert!(status.memory.holder_alive, "内存低于目标：需要 holder");
        assert_eq!(
            status.memory.held_target_bytes,
            64 * MIB,
            "单 tick 最多申请 64 MiB"
        );
        let snapshot = status.snapshot.expect("已有快照");
        assert_eq!((snapshot.cpu_total, snapshot.ts), (10.0, rig.now_ms));
        assert_eq!(
            kinds(&events),
            ["control", "control"],
            "worker 增加与 holder 启动各记一条"
        );
        // 采样先进缓冲；shutdown 不等批量间隔，立即落盘。
        // 查询区间是半开的 `[from, to)`：查询时刻取采样之后的一毫秒，最新的点才落在窗口里
        assert!(
            rig.core
                .history(None, None, rig.now_ms + 1)
                .unwrap()
                .is_empty(),
            "还没到 5 秒批量提交"
        );
        assert_eq!(kinds(&rig.core.shutdown(rig.now_ms)), ["info"]);
        let points = rig.core.history(None, None, rig.now_ms + 1).unwrap();
        assert_eq!(
            points.iter().map(|point| point.ts).collect::<Vec<_>>(),
            [rig.now_ms]
        );
        let status = rig.core.status();
        assert_eq!(status.control.workers, 0, "shutdown 结束全部子进程");
        assert!(!status.memory.holder_alive);
    }

    #[test]
    fn the_collector_sees_the_live_worker_pids() {
        let mut rig = Rig::new(FakeCollector::scripted([
            SampleResult::Warmup,
            SampleResult::Data(Box::new(idle())),
            SampleResult::Data(Box::new(idle())),
        ]));
        rig.tick();
        rig.tick();
        // 采样在前、拉起在后：决策的那一拍，采集器看到的还是上一拍的进程布局
        assert_eq!(rig.collector.seen()[1], ProcIds::default());
        rig.tick();
        let status = rig.core.status();
        let seen = rig.collector.seen()[2].clone();
        assert_eq!(seen.workers.len(), 1);
        assert_eq!(seen.holder, status.memory.holder_pid);
    }

    #[test]
    fn failed_samples_skip_the_tick_and_ten_in_a_row_pause_the_loop() {
        let failed = || SampleResult::Failed("读 /proc/stat 失败".into());
        let mut script = vec![SampleResult::Warmup, SampleResult::Data(Box::new(idle()))];
        // 10 次失败进入暂停，暂停期里再失败 60 次
        script.extend(std::iter::repeat_with(failed).take(70));
        script.extend([
            SampleResult::Warmup,
            SampleResult::Data(Box::new(idle())),
            SampleResult::Data(Box::new(idle())),
            SampleResult::Data(Box::new(idle())),
        ]);
        let mut rig = Rig::new(FakeCollector::scripted(script));
        rig.tick();
        rig.tick();
        assert_eq!(rig.core.status().control.workers, 1);
        // 暂停之前：每次失败记一条 warn，负载维持原样
        assert_eq!(kinds(&rig.events_of(9)), vec!["warn"; 9]);
        assert!(!rig.core.status().paused);
        // 第 10 次：进入暂停，记 error（这一拍不再另记 warn）
        assert_eq!(kinds(&rig.tick()), ["error"]);
        let status = rig.core.status();
        assert!(status.paused);
        assert_eq!(status.fail_streak, 10);
        assert_eq!(status.control.workers, 1, "采样失败不改变负载");
        assert!(status.memory.holder_alive);
        // 暂停期间每分钟提醒一次，不每秒刷屏
        assert_eq!(kinds(&rig.events_of(60)), ["warn"]);
        // 恢复：采集器失败后丢掉基线，第一次成功是 Warmup——不计入恢复所需的 3 次成功
        assert!(rig.tick().is_empty());
        assert!(rig.core.status().paused);
        let events = rig.events_of(2);
        assert!(events.is_empty(), "暂停期内 D 与持有量不动：{events:?}");
        assert!(rig.core.status().paused);
        assert_eq!(rig.core.status().control.workers, 1, "没有上调 D");
        assert_eq!(kinds(&rig.tick()), ["info", "control"]);
        let status = rig.core.status();
        assert!(!status.paused, "连续 3 次成功之后恢复");
        assert_eq!(status.fail_streak, 0);
        assert_eq!(status.control.workers, 2, "恢复后 D 继续上调");
    }

    #[test]
    fn a_crashing_worker_storm_slows_the_loop_and_is_reported_once() {
        // 第一拍 CPU 低于目标：D = 0.8，拉起 1 个 worker，它一启动就退。
        // 之后的读数都落在目标带里，D 停在 0.8：等 4 次退出被回收的这段时间里 D 不会自己往上爬，
        // 爬到哪儿也就与机器快慢无关。要是每拍都低于目标，D 按指数上涨，不到一秒就顶到上限，
        // 机器一卡，「暂停结束后 D 继续上调」就验不出来。
        let collector = FakeCollector::steady(low_memory());
        collector.push(SampleResult::Data(Box::new(idle())));
        let mut rig = Rig::new(collector);
        std::fs::write(rig.dir.path().join("crash"), "cpu").unwrap();
        rig.tick();
        assert_eq!(rig.core.status().control.workers, 1);
        // 一分钟内第 4 次退出：进入暂停，报一次 error
        let events = rig.tick_until(|core| core.status().control.suspended);
        assert_eq!(storm_errors(&events), 1, "进入暂停时只报一次：{events:?}");
        let held_d = rig.core.status().control.d;
        // 暂停期内继续崩（又过了 10 秒）：worker 照常补回，暂停一再被延长，D 不上调，也不再重复报
        let events = rig.settle(10);
        assert_eq!(storm_errors(&events), 0, "{events:?}");
        let status = rig.core.status();
        assert!(status.control.suspended, "还在崩，暂停一直在延长");
        assert!(
            close(status.control.d, held_d),
            "暂停期内 D 不上调：{}",
            status.control.d
        );
        assert!(status.control.workers > 0, "崩溃的 worker 下一拍就补回");
        // 不崩了：60 秒内没有新的退出，暂停结束。读数回到目标带以下，D 恢复上调
        std::fs::write(rig.dir.path().join("crash"), "").unwrap();
        // 够 tick_until 走满 150 拍：暂停期里的读数不要紧，暂停一结束那一拍的读数必须是「低于目标」
        for _ in 0..150 {
            rig.collector.push(SampleResult::Data(Box::new(idle())));
        }
        let _ = rig.tick_until(|core| !core.status().control.suspended);
        let status = rig.core.status();
        assert!(
            status.control.d > held_d,
            "暂停结束后 D 继续上调：{}",
            status.control.d
        );
    }

    #[test]
    fn a_dead_holder_is_rebuilt_on_the_next_tick_and_the_loss_is_logged() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let holder = rig
            .core
            .status()
            .memory
            .holder_pid
            .expect("内存低于目标：holder 已拉起");
        // SAFETY: 只向本测试拉起的子进程发信号。
        assert_eq!(
            unsafe { libc::kill(holder as libc::pid_t, libc::SIGKILL) },
            0
        );
        // 进程退出是异步的：走到「发现 holder 已经退出」的那一拍为止
        let events = rig.tick_until(|core| !core.status().memory.holder_alive);
        let losses = events
            .iter()
            .filter(|event| event.kind == "warn" && event.message.contains("holder 已退出"))
            .count();
        assert_eq!(losses, 1, "holder 退出记一条 warn：{events:?}");
        assert!(
            events.iter().all(|event| event.kind != "error"),
            "单次退出不是风暴：{events:?}"
        );
        let status = rig.core.status();
        assert_eq!(status.memory.held_target_bytes, 0, "定案 M1：账面立即清零");
        assert!(!status.memory.suspended);
        // 不处于底线状态：下一拍直接重建，按常规控制律重填
        assert_eq!(kinds(&rig.tick()), ["control"]);
        let status = rig.core.status();
        assert!(status.memory.holder_alive);
        assert_ne!(status.memory.holder_pid, Some(holder));
        assert_eq!(status.memory.held_target_bytes, 64 * MIB);
    }

    #[test]
    fn a_crashing_holder_suspends_rebuilds_for_a_minute() {
        // D-12：holder 一分钟内退出超过 3 次 → 60 秒内不重建
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        // 正在运行的 holder 看到开关后 0.2 秒内退出；之后每次重建都是一启动就退
        std::fs::write(rig.dir.path().join("crash"), "mem").unwrap();
        let events = rig.tick_until(|core| core.status().memory.suspended);
        assert_eq!(storm_errors(&events), 1, "{events:?}");
        // 暂停期内不重建，也不重复报
        let events = rig.settle(10);
        assert!(events.is_empty(), "{events:?}");
        assert!(!rig.core.status().memory.holder_alive);
        // 60 秒内没有新的退出：暂停结束，下一拍重建
        let _ = rig.tick_until(|core| !core.status().memory.suspended);
        rig.tick_until(|core| core.status().memory.holder_alive);
        assert!(!rig.core.status().memory.suspended);
    }

    #[test]
    fn tripping_the_floor_releases_the_hold_and_the_refill_runs_at_half_speed() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        assert_eq!(rig.core.status().memory.held_target_bytes, 64 * MIB);
        // 可用内存跌破 12%：holder 立即释放全部持有，进程留着
        rig.collector
            .push(SampleResult::Data(Box::new(tight_memory())));
        assert_eq!(kinds(&rig.tick()), ["warn"]);
        let status = rig.core.status();
        assert_eq!(status.memory.phase, "floor-tripped");
        assert_eq!(status.memory.held_target_bytes, 0);
        assert!(
            status.memory.holder_alive,
            "底线状态：holder 还在就留着，不在也不重建（定案 M1）"
        );
        // 回到恢复线以上：先退避一段（子计划 1 Task 10），再按减半的速率重填，所以用 tick_until
        rig.tick_until(|core| core.status().memory.held_target_bytes == 32 * MIB);
        assert_eq!(rig.core.status().memory.phase, "recovering");
    }

    #[test]
    fn a_broken_store_degrades_instead_of_failing_and_the_loop_keeps_running() {
        let dir = tempfile::tempdir().unwrap();
        let collector = FakeCollector::scripted([
            SampleResult::Warmup,
            SampleResult::Data(Box::new(low_memory())),
        ]);
        let mut parts = parts(&collector, dir.path());
        // 父目录的位置上是一个普通文件：库打不开（父目录只是不存在的话，`Store::open` 会顺手建出来）。守护进程照样启动，只是存储降级
        std::fs::write(dir.path().join("nope"), b"not a directory").unwrap();
        parts.store_path = dir.path().join("nope").join("history.db");
        let (mut core, events) = DaemonCore::new(parts);
        assert_eq!(kinds(&events), ["info", "error"]);
        assert!(core.tick(1_000).is_empty());
        assert_eq!(kinds(&core.tick(2_000)), ["control"]);
        let status = core.status();
        assert!(status.store_degraded, "面板据此标出「存储降级」");
        assert!(status.memory.holder_alive, "存储坏了不影响维持");
        assert_eq!(
            core.events(10),
            Err(ApiError::StoreUnavailable("存储降级中".into())),
            "降级期间事件查询不可用"
        );
        // 降级期间事件不落盘，stderr 是唯一的去处——上面的事件都已经交给调用方
        core.shutdown(3_000);
    }

    #[test]
    fn the_block_size_follows_the_total_memory_of_the_latest_sample() {
        // M5：块尺寸 = 总内存的 1%，限 1–64 MiB，只影响之后拉起的 holder
        let small = Snapshot {
            mem_total: 2_000_000_000,
            mem_used: 512 * MIB,
            mem_available: 2_000_000_000 - 512 * MIB,
            ..low_memory()
        };
        let mut rig = Rig::new(FakeCollector::scripted([
            SampleResult::Warmup,
            SampleResult::Data(Box::new(small)),
        ]));
        rig.tick();
        assert_eq!(kinds(&rig.tick()), ["control"]);
        let argv = || std::fs::read_to_string(rig.dir.path().join("argv.log")).unwrap_or_default();
        wait_until(|| argv().contains("--role mem --block-size 20000000"));
        assert_eq!(rig.core.block_size(), 20_000_000);
    }

    #[test]
    fn a_missing_program_is_reported_at_most_once_a_minute() {
        let dir = tempfile::tempdir().unwrap();
        let collector = FakeCollector::steady(low_memory());
        let mut parts = parts(&collector, dir.path());
        parts.program = dir.path().join("no-such-program");
        let (mut core, events) = DaemonCore::new(parts);
        assert_eq!(kinds(&events), ["info"]);
        let mut spawn_errors = 0;
        for second in 1..=70 {
            if kinds(&core.tick(second * 1_000)).contains(&"error") {
                spawn_errors += 1;
            }
        }
        assert_eq!(spawn_errors, 2, "第一拍报一次，60 秒后再报一次");
        core.shutdown(70_000);
    }

    #[test]
    fn a_new_target_is_written_to_the_config_file_and_takes_effect_on_the_next_tick() {
        let mut rig = Rig::new(FakeCollector::steady(idle()));
        rig.tick();
        assert_eq!(rig.core.status().control.workers, 1, "目标 30：D = 0.8");
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(60.0)),
        };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!(
            (view.target_cpu, view.overridden),
            (60.0, false),
            "写回了文件：内存与文件一致"
        );
        // 配置文件里是新值；原有的 HTTP 开关那一行还在
        let text = std::fs::read_to_string(&rig.config_path).unwrap();
        assert_eq!(
            config::parse(&text).unwrap().control.target_cpu,
            60.0,
            "{text}"
        );
        assert!(text.contains("http_enabled = false"), "{text}");
        // 命令产生的事件由下一拍带出：写回之后走了一次配置重载（info），命令本身一条 control；
        // 新目标也在这一拍的决策里生效：D = 0.8 + 50 / 23.3 ≈ 2.9，向上取整是 3 个 worker
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "control", "control"], "{events:?}");
        assert!(
            events[1].message.contains("target_cpu = 60.0"),
            "{events:?}"
        );
        assert!(
            events[2].message.contains("CPU worker 数 1 → 3"),
            "{events:?}"
        );
    }

    #[test]
    fn disabling_control_releases_the_workers_but_keeps_the_holder() {
        let mut rig = Rig::new(FakeCollector::steady(idle()));
        rig.tick();
        let patch = ControlPatch {
            enabled: Patch::Set(Some(false)),
            target_cpu: Patch::Keep,
        };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!(
            (view.enabled, view.d),
            (false, 0.8),
            "命令本身不改 D：下一拍的决策才改"
        );
        assert_eq!(kinds(&rig.tick()), ["info", "control", "control"]);
        let status = rig.core.status();
        assert_eq!(
            (status.control.workers, status.control.d),
            (0, 0.0),
            "关掉 CPU 维持：worker 全部结束"
        );
        assert!(status.memory.holder_alive, "内存维持不受影响");
    }

    #[test]
    fn an_invalid_patch_is_rejected_and_leaves_no_trace() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(150.0)),
        };
        // 文案来自 `config::validate`：API 与配置文件报的是同一套错
        assert_eq!(
            rig.core.control(&patch, rig.now_ms),
            Err(ApiError::bad_request(
                "control.target_cpu",
                "必须在 1–99 之间，实际 150"
            ))
        );
        assert!(rig.tick().is_empty(), "被拒的命令不记事件");
        assert_eq!(rig.core.status().control.target_cpu, 30.0);
        assert_eq!(
            std::fs::read_to_string(&rig.config_path).unwrap(),
            CONFIG,
            "被拒的请求不碰文件"
        );
    }

    #[test]
    fn status_reports_step_bounds_and_the_memory_overridden_flag() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        // 夹具配置没写 control 节：死区 5、缺省软上限 max(90, 30) = 90 → 步进边界 6–90
        //（死区规则本是 6–94，上界被软上限收紧）；安全底线 12 → 内存 1–80
        let status = rig.core.status();
        assert_eq!(
            status.control.target_bounds,
            Some(TargetBounds { low: 6, high: 90 })
        );
        assert_eq!(
            status.memory.target_bounds,
            Some(TargetBounds { low: 1, high: 80 })
        );
        assert!(!status.memory.overridden);
        // 内存写回失败：生效值与文件不一致，标记亮起；null 放弃后熄灭
        let _blocked = block_write_back(&rig.config_path);
        let patch = MemoryPatch {
            enabled: Patch::Keep,
            target_percent: Patch::Set(Some(45.0)),
        };
        let view = rig.core.set_memory(&patch, rig.now_ms).unwrap();
        assert_eq!(view.target_percent, 45.0);
        assert!(view.overridden, "目标没写回去：与文件不一致");
        assert!(rig.core.status().memory.overridden);
        let patch = MemoryPatch {
            enabled: Patch::Keep,
            target_percent: Patch::Set(None),
        };
        let view = rig.core.set_memory(&patch, rig.now_ms).unwrap();
        assert!(!view.overridden, "显式放弃：回到文件值");
    }

    #[test]
    fn an_explicit_soft_cap_tightens_the_reported_step_bounds() {
        let collector = FakeCollector::steady(low_memory());
        let dir = tempfile::tempdir().unwrap();
        let base = parts(&collector, dir.path());
        let text = "[control]\ntarget_cpu = 30.0\ndeadband = 5.0\nmax_target_cpu = 85.0\n";
        std::fs::write(base.config_path.as_ref().unwrap(), text).unwrap();
        let (mut core, _) = DaemonCore::new(Parts {
            config: config::parse(text).unwrap(),
            now_ms: 1_000,
            ..base
        });
        core.tick(1_500);
        // 死区给 6–94，显式上限 85 收紧上界：区间内每个整数 PUT 都被接受，86 起 400
        assert_eq!(
            core.status().control.target_bounds,
            Some(TargetBounds { low: 6, high: 85 })
        );
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(85.0)),
        };
        assert_eq!(core.control(&patch, 2_000).unwrap().target_cpu, 85.0);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(86.0)),
        };
        assert!(core.control(&patch, 3_000).is_err(), "出界即 400");
        core.shutdown(4_000);
    }

    #[test]
    fn a_target_above_the_default_soft_cap_is_rejected_with_guidance() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        // 夹具配置没写 max_target_cpu（目标 30）：生效上限 = max(90, 30) = 90，视图里看得见
        assert_eq!(rig.core.status().control.max_target_cpu, 90.0);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(91.0)),
        };
        assert_eq!(
            rig.core.control(&patch, rig.now_ms),
            Err(ApiError::bad_request(
                "control.target_cpu",
                "91.0 超过上限 90.0（缺省 90；需要更高目标时在配置文件设置 control.max_target_cpu）"
            ))
        );
        assert!(rig.tick().is_empty(), "被拒的命令不记事件");
        assert_eq!(rig.core.status().control.target_cpu, 30.0);
        assert_eq!(
            std::fs::read_to_string(&rig.config_path).unwrap(),
            CONFIG,
            "被拒的请求不碰文件"
        );
        // 恰好到上限的 90 放行，写回文件
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(90.0)),
        };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!((view.target_cpu, view.max_target_cpu), (90.0, 90.0));
    }

    #[test]
    fn an_explicit_soft_cap_limits_runtime_targets_and_reaches_the_view() {
        let collector = FakeCollector::steady(low_memory());
        let dir = tempfile::tempdir().unwrap();
        let base = parts(&collector, dir.path());
        let text =
            "[control]\ntarget_cpu = 80.0\nmax_target_cpu = 85.0\n[api]\nhttp_enabled = false\n";
        std::fs::write(base.config_path.as_ref().unwrap(), text).unwrap();
        let (mut core, _) = DaemonCore::new(Parts {
            config: config::parse(text).unwrap(),
            now_ms: 1_000,
            ..base
        });
        assert_eq!(core.status().control.max_target_cpu, 85.0);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(86.0)),
        };
        let error = core.control(&patch, 2_000).unwrap_err();
        assert!(
            matches!(&error, ApiError::BadRequest { field, message }
                if field == "control.target_cpu"
                    && message.contains("control.max_target_cpu = 85.0")),
            "{error:?}"
        );
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(85.0)),
        };
        let view = core.control(&patch, 3_000).unwrap();
        assert_eq!((view.target_cpu, view.max_target_cpu), (85.0, 85.0));
        core.shutdown(4_000);
    }

    #[test]
    fn a_change_that_cannot_be_written_takes_effect_in_memory_and_null_drops_it() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let _obstacle = block_write_back(&rig.config_path);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!(
            (view.target_cpu, view.overridden),
            (45.0, true),
            "写不进去：修改只在内存里生效，状态里看得出来"
        );
        // 新目标 45 高于夹具的 30%：下一拍多拉起一个 worker，那是回路的 control，不是命令的
        let events = rig.tick();
        assert_eq!(
            kinds(&events),
            ["error", "control", "control"],
            "{events:?}"
        );
        assert!(
            events[0].message.contains("运行时修改写回配置文件失败"),
            "{events:?}"
        );
        assert!(
            events[2].message.contains("CPU worker 数 0 → 1"),
            "{events:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&rig.config_path).unwrap(),
            CONFIG,
            "写不进去，文件没动"
        );
        // null：放弃这份修改，回到文件里的值。没有要写的了，不碰文件，也就没有重载
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(None),
        };
        let view = rig.core.control(&patch, rig.now_ms).unwrap();
        assert_eq!((view.target_cpu, view.overridden), (30.0, false));
        assert_eq!(kinds(&rig.tick()), ["control"]);
    }

    #[test]
    fn a_later_change_that_can_be_written_takes_the_failed_one_along() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let obstacle = block_write_back(&rig.config_path);
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        };
        rig.core.control(&patch, rig.now_ms).unwrap();
        rig.tick();
        assert!(rig.core.status().control.overridden, "上一次没写回去");
        // 障碍撤掉，改另一个开关：上一次没写成的目标一起落盘，重载之后内存与文件一致
        std::fs::remove_dir(obstacle).unwrap();
        let patch = HttpPatch {
            enabled: Patch::Set(Some(true)),
        };
        let view = rig.core.set_http(&patch, rig.now_ms).unwrap();
        assert_eq!((view.enabled, view.overridden), (true, false));
        let status = rig.core.status();
        assert_eq!(
            (status.control.target_cpu, status.control.overridden),
            (45.0, false)
        );
        let text = std::fs::read_to_string(&rig.config_path).unwrap();
        let parsed = config::parse(&text).unwrap();
        assert_eq!(
            (parsed.control.target_cpu, parsed.api.http_enabled),
            (45.0, true),
            "{text}"
        );
        // 目标还是 45，而夹具的 CPU 恒为 30%：D 每一拍继续上调，又多一个 worker（回路的 control）
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "control", "control"], "{events:?}");
        assert!(
            events[2].message.contains("CPU worker 数 1 → 2"),
            "{events:?}"
        );
    }

    #[test]
    fn the_http_switch_reports_whether_the_server_is_really_listening() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        assert!(!rig.core.http_wanted(), "配置里 HTTP 是关的");
        let patch = HttpPatch {
            enabled: Patch::Set(Some(true)),
        };
        let view = rig.core.set_http(&patch, rig.now_ms).unwrap();
        assert_eq!(
            (view.enabled, view.listening, view.overridden),
            (true, false, false),
            "写回了文件；serve 一侧还没监听上"
        );
        assert!(rig.core.http_wanted());
        assert_eq!(
            kinds(&rig.tick()),
            ["info", "control"],
            "写回之后的重载是一条 info"
        );
        // 端口被占用，起不来：serve 一侧回报一次失败，面板上仍是「没在监听」
        rig.core
            .report_http_failure("Address already in use", rig.now_ms);
        assert!(!rig.core.status().http.listening);
        assert_eq!(kinds(&rig.tick()), ["error"]);
        // 起来了：开始监听是一条 info
        rig.core.report_listening(true, rig.now_ms);
        assert!(rig.core.status().http.listening);
        assert_eq!(kinds(&rig.tick()), ["info"]);
        // 关掉：serve 一侧停了之后回报，又是一条 info
        let patch = HttpPatch {
            enabled: Patch::Set(Some(false)),
        };
        assert!(!rig.core.set_http(&patch, rig.now_ms).unwrap().enabled);
        assert_eq!(kinds(&rig.tick()), ["info", "control"]);
        rig.core.report_listening(false, rig.now_ms);
        assert_eq!(kinds(&rig.tick()), ["info"]);
    }

    #[test]
    fn the_memory_switch_is_written_back_and_announced() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        assert!(
            rig.core.status().memory.enabled,
            "夹具配置里内存控制默认开着"
        );
        let view = rig
            .core
            .set_memory(
                &MemoryPatch {
                    enabled: Patch::Set(Some(false)),
                    target_percent: Patch::Keep,
                },
                rig.now_ms,
            )
            .unwrap();
        assert!(!view.enabled);
        let text = std::fs::read_to_string(&rig.config_path).unwrap();
        let parsed = config::parse(&text).unwrap();
        assert!(!parsed.memory.enabled, "写回了配置文件：{text}");
        // 写回之后的重载记一条 info；开关本身记一条 kind="control" 的对称文案（2026-12-17 起带 target_percent）
        let events = rig.tick();
        assert!(
            events
                .iter()
                .any(|e| e.kind == "control" && e.message.contains("内存控制更新：enabled = false")),
            "{events:?}"
        );
    }

    #[test]
    fn a_new_memory_target_is_written_back_and_announced() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let view = rig
            .core
            .set_memory(
                &MemoryPatch {
                    enabled: Patch::Keep,
                    target_percent: Patch::Set(Some(50.0)),
                },
                rig.now_ms,
            )
            .unwrap();
        assert_eq!(view.target_percent, 50.0);
        let text = std::fs::read_to_string(&rig.config_path).unwrap();
        assert!(text.contains("target_percent = 50.0"), "{text}");
        // 写回之后的重载记一条 info；命令本身记一条新文案的 control
        let events = rig.tick();
        assert!(
            events
                .iter()
                .any(|e| e.kind == "info" && e.message.contains("配置已重载")),
            "{events:?}"
        );
        assert!(
            events.iter().any(|e| e.kind == "control"
                && e.message
                    .contains("内存控制更新：enabled = true，target_percent = 50.0")),
            "{events:?}"
        );
    }

    #[test]
    fn an_out_of_range_memory_target_is_rejected_and_leaves_no_trace() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let error = rig
            .core
            .set_memory(
                &MemoryPatch {
                    enabled: Patch::Keep,
                    target_percent: Patch::Set(Some(85.0)),
                },
                rig.now_ms,
            )
            .unwrap_err();
        // 文案来自 `config::validate`：API 与配置文件报的是同一套错
        assert_eq!(
            error,
            ApiError::bad_request(
                "memory.target_percent",
                "target_percent + safety_floor_percent 须不超过 92"
            )
        );
        assert!(rig.tick().is_empty(), "被拒的命令不记事件");
        assert_eq!(rig.core.status().memory.target_percent, 40.0);
        assert_eq!(
            std::fs::read_to_string(&rig.config_path).unwrap(),
            CONFIG,
            "被拒的请求不碰文件"
        );
    }

    #[test]
    fn a_failed_memory_write_back_is_announced_as_an_error() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let obstacle = block_write_back(&rig.config_path);
        let view = rig
            .core
            .set_memory(
                &MemoryPatch {
                    enabled: Patch::Set(Some(false)),
                    target_percent: Patch::Keep,
                },
                rig.now_ms,
            )
            .unwrap();
        assert!(!view.enabled, "写不进去：内存里先生效");
        assert!(!rig.core.status().memory.enabled);
        std::fs::remove_dir(obstacle).unwrap();
        let events = rig.tick();
        assert!(
            events
                .iter()
                .any(|e| e.kind == "error" && e.message.contains("运行时修改写回配置文件失败")),
            "{events:?}"
        );
    }

    #[test]
    fn cleanup_validates_its_argument_and_defaults_to_the_configured_retention() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let error = rig
            .core
            .cleanup(
                &CleanupBody {
                    older_than_days: Some(0),
                },
                rig.now_ms,
            )
            .unwrap_err();
        assert_eq!(
            error,
            ApiError::bad_request("older_than_days", "必须在 1–3650 之间")
        );
        assert!(rig.tick().is_empty(), "被拒的命令不记事件");
        let report = rig
            .core
            .cleanup(
                &CleanupBody {
                    older_than_days: None,
                },
                rig.now_ms,
            )
            .unwrap();
        assert_eq!(
            report,
            CleanupView {
                older_than_days: 7,
                samples_1m: 0,
                events: 0
            },
            "不带参数：用配置里的保留期"
        );
        let events = rig.tick();
        assert_eq!(kinds(&events), ["control"]);
        assert!(events[0].message.contains("保留 7 天"), "{events:?}");
    }

    #[test]
    fn cleanup_on_a_degraded_store_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let collector = FakeCollector::steady(low_memory());
        let mut parts = parts(&collector, dir.path());
        // 父目录的位置上是一个普通文件：库打不开（父目录只是不存在的话，`Store::open` 会顺手建出来）
        std::fs::write(dir.path().join("nope"), b"not a directory").unwrap();
        parts.store_path = dir.path().join("nope").join("history.db");
        let (mut core, _) = DaemonCore::new(parts);
        assert_eq!(
            core.cleanup(
                &CleanupBody {
                    older_than_days: None
                },
                1_000
            ),
            Err(ApiError::StoreUnavailable("存储降级中".into()))
        );
        core.shutdown(2_000);
    }

    #[test]
    fn a_reload_takes_effect_at_once_and_the_file_wins() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let patch = ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        };
        rig.core.control(&patch, rig.now_ms).unwrap();
        rig.tick();
        // 运行时修改已经写回文件，内存与文件一致。之后文件被改了：重载之后以文件为准
        let text = "[control]\ntarget_cpu = 50.0\n[store]\nretention_days = 3\n[api]\nhttp_enabled = false\n";
        rig.core.reload_config(text.as_bytes(), rig.now_ms);
        // 目标从 45 提到 50：这一拍再多一个 worker（回路的 control）
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "control"], "{events:?}");
        assert!(
            events[1].message.contains("CPU worker 数 1 → 2"),
            "{events:?}"
        );
        assert_eq!(rig.core.status().control.target_cpu, 50.0);
        assert!(!rig.core.status().control.overridden);
        // 保留期立即生效：不带参数的清理用的是新值
        let report = rig
            .core
            .cleanup(
                &CleanupBody {
                    older_than_days: None,
                },
                rig.now_ms,
            )
            .unwrap();
        assert_eq!(report.older_than_days, 3);
    }

    #[test]
    fn fields_that_need_a_restart_are_reported_and_keep_their_old_values() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        let text = "[api]\nhttp_listen = \"127.0.0.1:7789\"\nhttp_enabled = false\n[store]\nretention_days = 2\n";
        rig.core.reload_config(text.as_bytes(), rig.now_ms);
        let events = rig.tick();
        assert_eq!(kinds(&events), ["info", "warn"], "{events:?}");
        assert!(events[1].message.contains("api.http_listen"), "{events:?}");
        assert_eq!(
            rig.core.status().http.listen,
            "127.0.0.1:7788",
            "监听地址要重启才生效，仍是旧值"
        );
        // 不需要重启的字段照常生效
        let report = rig
            .core
            .cleanup(
                &CleanupBody {
                    older_than_days: None,
                },
                rig.now_ms,
            )
            .unwrap();
        assert_eq!(report.older_than_days, 2);
    }

    #[test]
    fn unchanged_content_is_not_a_reload_and_a_rejected_config_keeps_the_old_one() {
        let mut rig = Rig::new(FakeCollector::steady(low_memory()));
        rig.tick();
        // 与启动时同一份内容：不算重载
        rig.core.reload_config(CONFIG.as_bytes(), rig.now_ms);
        assert!(rig.tick().is_empty(), "内容没变");
        // 非法配置：拒绝，保留旧配置，记 error
        rig.core
            .reload_config(b"[control]\ntarget_cpu = 200\n", rig.now_ms);
        let events = rig.tick();
        assert_eq!(kinds(&events), ["error"], "{events:?}");
        assert!(
            events[0].message.contains("control.target_cpu"),
            "{events:?}"
        );
        assert_eq!(rig.core.status().control.target_cpu, 30.0);
        // 改对了：这一份内容放行
        rig.core.reload_config(
            b"[control]\ntarget_cpu = 35\n[api]\nhttp_enabled = false\n",
            rig.now_ms,
        );
        assert_eq!(kinds(&rig.tick()), ["info"]);
        assert_eq!(rig.core.status().control.target_cpu, 35.0);
    }
}
