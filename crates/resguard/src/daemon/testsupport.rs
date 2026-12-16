//! 守护进程的测试夹具：假采集器、假负载程序、合成快照，以及按拍推进时间的 Rig。
//! 只在 `cfg(test)` 下编译。

use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use resguard_core::collector::{Collector, ProcIds, SampleResult};
use resguard_core::config;
use resguard_core::model::Snapshot;

use super::core::{DaemonCore, Event, Parts};

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;
/// 测试用的配置：只把 HTTP 关掉（默认是开）。
pub const CONFIG: &str = "[api]\nhttp_enabled = false\n";

/// 与 `DaemonCore` 共享的假采集器：测试手里留着句柄，可以继续往采样序列里添。
#[derive(Clone)]
pub struct FakeCollector(Arc<Mutex<FakeState>>);

#[derive(Default)]
struct FakeState {
    samples: VecDeque<SampleResult>,
    /// 采样序列用完之后，每一拍都返回这份数据。
    fallback: Option<Snapshot>,
    ncpu: usize,
    seen: Vec<ProcIds>,
}

impl FakeCollector {
    /// 按脚本出采样；用完之后一律失败。
    pub fn scripted(samples: impl IntoIterator<Item = SampleResult>) -> Self {
        Self(Arc::new(Mutex::new(FakeState {
            samples: samples.into_iter().collect(),
            ncpu: 4,
            ..FakeState::default()
        })))
    }

    /// 每一拍都成功，读数不变。
    pub fn steady(snapshot: Snapshot) -> Self {
        Self(Arc::new(Mutex::new(FakeState {
            ncpu: 4,
            fallback: Some(snapshot),
            ..FakeState::default()
        })))
    }

    /// 往采样序列的末尾添一个。
    pub fn push(&self, sample: SampleResult) {
        self.0.lock().unwrap().samples.push_back(sample);
    }

    /// 每一拍采样时看到的子进程 pid。
    pub fn seen(&self) -> Vec<ProcIds> {
        self.0.lock().unwrap().seen.clone()
    }
}

impl Collector for FakeCollector {
    fn sample(&mut self, procs: &ProcIds, now_ms: i64) -> SampleResult {
        let mut state = self.0.lock().unwrap();
        state.seen.push(procs.clone());
        let result = state
            .samples
            .pop_front()
            .unwrap_or_else(|| match &state.fallback {
                Some(snapshot) => SampleResult::Data(Box::new(snapshot.clone())),
                None => SampleResult::Failed("没有更多采样".into()),
            });
        stamped(now_ms, result)
    }

    fn ncpu(&self) -> usize {
        self.0.lock().unwrap().ncpu
    }
}

/// 与真采集器一致：`Data` 的 `ts` 就是采样那一刻的时间。
fn stamped(now_ms: i64, result: SampleResult) -> SampleResult {
    match result {
        SampleResult::Data(snapshot) => SampleResult::Data(Box::new(Snapshot {
            ts: now_ms,
            ..*snapshot
        })),
        other => other,
    }
}

/// 假的负载子进程。$1 $2 $3 = worker --role cpu|mem。
/// 启动时把自己的参数记进脚本旁边的 argv.log。
/// 脚本旁边的 crash 文件内容等于角色名时，这个角色退出（退出码 1）：还没启动的一启动就退，
/// 正在运行的 mem 角色也会在 0.2 秒内退。crash 文件是测试制造「崩溃」的开关。
/// mem 角色每隔 0.2 秒报一行驻留量，数值取脚本旁边的 resident 文件（没有就是 111）。
pub fn fake_program(dir: &Path) -> PathBuf {
    let path = dir.join("fake-resguard");
    std::fs::write(
        &path,
        r#"#!/bin/sh
role="$3"
dir="$(dirname "$0")"
echo "$*" >> "$dir/argv.log"
crashing() { [ "$(cat "$dir/crash" 2>/dev/null)" = "$role" ]; }
if crashing; then exit 1; fi
if [ "$role" = "mem" ]; then
    report() { echo "{\"resident\":$(cat "$dir/resident" 2>/dev/null || echo 111)}"; }
    report
    while sleep 0.2; do crashing && exit 1; report; done
fi
exec sleep 300
"#,
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// 构造参数：库与配置文件都在临时目录里，负载程序是假脚本，HTTP 关着。
///
/// 配置文件是真的写在磁盘上的：`PUT /api/control`、`PUT /api/http` 的修改要写回它（Task 24、Task 31）。
pub fn parts(collector: &FakeCollector, dir: &Path) -> Parts {
    let config_path = dir.join("config.toml");
    std::fs::write(&config_path, CONFIG).unwrap();
    Parts {
        collector: Box::new(collector.clone()),
        program: fake_program(dir),
        config: config::parse(CONFIG).unwrap(),
        config_path: Some(config_path),
        store_path: dir.join("history.db"),
        now_ms: 0,
    }
}

/// 一个 `DaemonCore` 加一个只往前走的假时钟：`tick` 一次，假时钟加 1 秒，不读真实时钟。
///
/// 字段顺序有意如此：`core` 先于 `dir` 销毁，子进程先被结束，临时目录再被清掉。
pub struct Rig {
    pub core: DaemonCore,
    pub dir: tempfile::TempDir,
    pub collector: FakeCollector,
    pub now_ms: i64,
    /// 写回的配置文件：`parts` 写在临时目录里的那一份。
    pub config_path: PathBuf,
}

/// `tick_until` / `settle` 两拍之间真实等待的时长：给子进程留出生灭的时间。
const REAL_TICK_MS: u64 = 20;
/// `tick_until` 最多走多少拍（真实 3 秒）。
const MAX_WAIT_TICKS: usize = 150;

/// 让 `path` 上的写回失败（总览 §4 的「写不进去」）：用一个目录占住临时文件的位置。
/// 谁来写都写不进去，root 也一样——CI 的 Linux 任务就是 root。返回那个目录，撤掉障碍时删它。
pub fn block_write_back(path: &Path) -> PathBuf {
    let temporary = crate::daemon::config_write::temporary_path(path);
    std::fs::create_dir_all(&temporary).unwrap();
    temporary
}

impl Rig {
    /// 默认配置（`CONFIG`），并把这份内容记进重载去重：之后同样的内容不算一次重载。
    pub fn new(collector: FakeCollector) -> Self {
        let mut rig = Self::with_config(collector, config::parse(CONFIG).unwrap());
        rig.core.prime_reload(CONFIG.as_bytes());
        rig
    }

    /// 只换内存里的配置，不动磁盘上的文件。用它的测试不要发 `PUT`：那会把内存与文件的差异写回文件。
    pub fn with_config(collector: FakeCollector, config: config::Config) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // 与 `parts` 写出配置文件的是同一个路径
        let config_path = dir.path().join("config.toml");
        let mut parts = parts(&collector, dir.path());
        parts.config = config;
        let (core, events) = DaemonCore::new(parts);
        assert_eq!(kinds(&events), ["info"], "启动时只记一条 info");
        Self {
            core,
            dir,
            collector,
            now_ms: 0,
            config_path,
        }
    }

    /// 走一拍，假时钟前进 1 秒。返回这一拍产生的事件。
    pub fn tick(&mut self) -> Vec<Event> {
        self.now_ms += 1_000;
        self.core.tick(self.now_ms)
    }

    /// 走 `ticks` 拍，返回期间的全部事件。拍与拍之间不等：只靠假时钟推进的逻辑用这个。
    pub fn events_of(&mut self, ticks: usize) -> Vec<Event> {
        (0..ticks).flat_map(|_| self.tick()).collect()
    }

    /// 走 `ticks` 拍，两拍之间**真实等待 20 毫秒**。返回期间的全部事件。
    pub fn settle(&mut self, ticks: usize) -> Vec<Event> {
        (0..ticks).flat_map(|_| self.real_tick()).collect()
    }

    /// 反复走拍直到 `condition` 成立，两拍之间**真实等待 20 毫秒**；最多 150 拍。返回期间的全部事件。
    ///
    /// 进程的生灭是异步的（fork 之后要过几毫秒才真的退出）：凡是依赖「子进程已经退出 / 已经启动」的断言都走这里，
    /// 不断言「第几拍」。
    pub fn tick_until(&mut self, mut condition: impl FnMut(&DaemonCore) -> bool) -> Vec<Event> {
        let mut events = Vec::new();
        for _ in 0..MAX_WAIT_TICKS {
            events.extend(self.real_tick());
            if condition(&self.core) {
                return events;
            }
        }
        panic!("{MAX_WAIT_TICKS} 拍内条件未满足：{:?}", self.core.status());
    }

    /// 走一拍，然后真实等待 20 毫秒。
    fn real_tick(&mut self) -> Vec<Event> {
        let events = self.tick();
        std::thread::sleep(std::time::Duration::from_millis(REAL_TICK_MS));
        events
    }
}

/// 8 GiB 内存的机器：CPU 利用率 `cpu`，已用内存 `mem_used`。
pub fn machine(cpu: f32, mem_used: u64) -> Snapshot {
    Snapshot {
        ts: 0,
        cpu_total: cpu,
        cpu_iowait: 0.0,
        cpu_cores: vec![cpu; 4],
        mem_total: 8 * GIB,
        mem_used,
        mem_available: 8 * GIB - mem_used,
        swap_total: 0,
        swap_used: 0,
        loadavg1: 0.0,
        loadavg5: 0.0,
        loadavg15: 0.0,
        load_worker: 0.0,
        load_holder: 0.0,
    }
}

/// CPU 与内存都低于目标（30% / 40%）。
pub fn idle() -> Snapshot {
    machine(10.0, GIB)
}

/// CPU 在目标带里，只有内存低于目标。
pub fn low_memory() -> Snapshot {
    machine(30.0, GIB)
}

/// 可用内存只剩 400 MiB（约 5%，低于 12% 的安全底线）。
pub fn tight_memory() -> Snapshot {
    machine(30.0, 8 * GIB - 400 * MIB)
}

/// 事件的级别序列。
pub fn kinds(events: &[Event]) -> Vec<&str> {
    events.iter().map(|event| event.kind.as_str()).collect()
}

/// 文本里提到「风暴」的 error 事件数。
pub fn storm_errors(events: &[Event]) -> usize {
    events
        .iter()
        .filter(|event| event.kind == "error" && event.message.contains("风暴"))
        .count()
}

pub fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

/// 等到条件成立，最多 3 秒。用于等假负载程序在脚本旁边写下文件。
pub fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while !condition() {
        assert!(std::time::Instant::now() < deadline, "3 秒内条件未满足");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
