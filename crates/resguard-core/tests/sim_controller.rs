//! controller 仿真（设计规格 §8）：喂合成的 snapshot 序列，断言 CPU 收敛进死区。
//! 不依赖进程、SQLite 与真实时钟。

use resguard_core::controller::{cpu, memory, ControlDecision, Controller, WorkerState};
use resguard_core::model::Snapshot;

const GIB: u64 = 1024 * 1024 * 1024;

fn cpu_off() -> cpu::CpuConfig {
    cpu::CpuConfig {
        enabled: false,
        target: 0.0,
        deadband: 0.0,
        max_workers: 0,
    }
}

fn memory_off() -> memory::MemConfig {
    memory::MemConfig {
        enabled: false,
        target_percent: 0.0,
        deadband_percent: 0.0,
        safety_floor_percent: 0.0,
    }
}

/// 被控对象：整机 CPU = 外部负载 + 真实增益 × 本区间生效的 D，带一阶滞后与 ±0.2 个百分点的测量噪声。
/// `attribution_scale` 模拟采集器对自贡献的系统性读偏（1.0 = 读准）。
struct Plant {
    ncpu: usize,
    external: f32,
    true_gain: f32,
    measured: f32,
    seed: u64,
    attribution_scale: f32,
}

impl Plant {
    fn new(ncpu: usize, external: f32) -> Self {
        Self {
            ncpu,
            external,
            true_gain: 100.0 / ncpu as f32,
            measured: external,
            seed: 0x2545_F491_4F6C_DD1D,
            attribution_scale: 1.0,
        }
    }

    fn noise(&mut self) -> f32 {
        self.seed = self
            .seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.seed >> 33) as f32 / (1u64 << 31) as f32 - 0.5) * 0.4
    }

    /// `zeroed_measurement`：保守模拟 worker 布局变化后的归因损失，将整拍读数置 0。
    /// 实际采集器仅对新 PID 预热、保留存活 PID 的差分；这里刻意施加更强的测量故障。
    /// 注意：机器的真实自贡献只由 D 决定，读数只是它的归因投影——两者分开建模。
    fn observe(&mut self, d: f32, zeroed_measurement: bool) -> Snapshot {
        let true_self = self.true_gain * d;
        let load_worker = if zeroed_measurement {
            0.0
        } else {
            true_self * self.attribution_scale
        };
        self.measured += 0.5 * (self.external + true_self - self.measured);
        Snapshot {
            ts: 0,
            cpu_total: (self.measured + self.noise()).clamp(0.0, 100.0),
            cpu_iowait: 0.0,
            cpu_cores: vec![0.0; self.ncpu],
            mem_total: 8 * GIB,
            mem_used: 2 * GIB,
            mem_available: 6 * GIB,
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker,
            load_holder: 0.0,
        }
    }
}

struct CpuSim {
    plant: Plant,
    controller: Controller,
    cpu_cfg: cpu::CpuConfig,
    /// 下一个采样区间内生效的 D。
    current_d: f32,
    /// 上一拍决策改过 worker 布局：其后的采样区间读不到自贡献（warmup/尾段）。
    /// 只在 `model_warmup_measurement_loss` 打开时生效；既有测试保持理想读数物理。
    zero_next_measurement: bool,
    model_warmup_measurement_loss: bool,
}

impl CpuSim {
    fn new(ncpu: usize, target: f32) -> Self {
        Self {
            plant: Plant::new(ncpu, 0.0),
            controller: Controller::new(ncpu),
            cpu_cfg: cpu::CpuConfig {
                enabled: true,
                target,
                deadband: 5.0,
                max_workers: ncpu as u32,
            },
            current_d: 0.0,
            zero_next_measurement: false,
            model_warmup_measurement_loss: false,
        }
    }

    fn run(&mut self, ticks: usize) -> Vec<(Snapshot, ControlDecision)> {
        let mut rows = Vec::with_capacity(ticks);
        for _ in 0..ticks {
            let last_desired = cpu::desired_workers(self.current_d);
            // 测得的是"当前生效的 D"带来的负载；决策算出的新 D 从下一个区间开始生效（H1 第二点）
            let snapshot = self
                .plant
                .observe(self.current_d, self.zero_next_measurement);
            let decision = self.controller.on_sample(
                &snapshot,
                &WorkerState::NONE,
                &self.cpu_cfg,
                &memory_off(),
                0,
            );
            self.current_d = decision.cpu.d;
            self.zero_next_measurement =
                self.model_warmup_measurement_loss && decision.cpu.desired_workers != last_desired;
            rows.push((snapshot, decision));
        }
        rows
    }
}

fn inside_fraction(rows: &[(Snapshot, ControlDecision)], target: f32, deadband: f32) -> f32 {
    let inside = rows
        .iter()
        .filter(|(s, _)| (s.cpu_total - target).abs() <= deadband)
        .count();
    inside as f32 / rows.len().max(1) as f32
}

#[test]
fn target_steps_converge_into_the_deadband_on_four_cores() {
    let mut sim = CpuSim::new(4, 30.0);
    for target in [30.0, 60.0, 20.0, 45.0] {
        sim.cpu_cfg.target = target;
        let rows = sim.run(150);
        let fraction = inside_fraction(&rows[30..], target, 5.0);
        assert!(
            fraction >= 0.95,
            "目标 {target}：调节时间后死区内占比 {fraction}"
        );
    }
}

#[test]
fn an_external_load_jump_is_absorbed_by_reducing_d() {
    let mut sim = CpuSim::new(4, 30.0);
    sim.run(60);
    sim.plant.external = 20.0; // 外部负载抬高 20 个百分点
    let rows = sim.run(60);
    assert!(inside_fraction(&rows[30..], 30.0, 5.0) >= 0.95);
    assert!(
        rows.last().unwrap().1.cpu.d < 0.6,
        "外部负载升高后 D 应下调"
    );
    sim.plant.external = 0.0;
    let rows = sim.run(60);
    assert!(inside_fraction(&rows[30..], 30.0, 5.0) >= 0.95);
}

#[test]
fn gain_drift_is_tracked_by_the_online_estimate() {
    let mut sim = CpuSim::new(4, 30.0);
    sim.run(60);
    sim.plant.true_gain *= 0.5; // 例如频率变化或被限幅：同样的 D 只带来一半负载
    let rows = sim.run(150);
    assert!(inside_fraction(&rows[60..], 30.0, 5.0) >= 0.95);
    let gain = sim.controller.cpu.gain;
    assert!(
        (12.0..=13.0).contains(&gain),
        "增益估计应跟到 12.5 附近，实际 {gain}"
    );
}

#[test]
fn low_core_machines_do_not_oscillate_between_worker_counts() {
    // H1 的出发点：1–2 核机器上单个 worker 的贡献大于死区
    for ncpu in [1usize, 2] {
        let mut sim = CpuSim::new(ncpu, 30.0);
        sim.run(80);
        let rows = sim.run(300);
        let counts: std::collections::BTreeSet<u32> =
            rows.iter().map(|(_, d)| d.cpu.desired_workers).collect();
        assert_eq!(
            counts.len(),
            1,
            "{ncpu} 核：worker 数在稳定后仍在变化 {counts:?}"
        );
        assert!(inside_fraction(&rows, 30.0, 5.0) >= 0.95, "{ncpu} 核");
    }
}

#[test]
fn saturation_holds_the_cap_and_reports_it() {
    let mut sim = CpuSim::new(4, 95.0);
    sim.cpu_cfg.max_workers = 1; // 最多只能贡献 25%
    let rows = sim.run(60);
    let last = rows.last().unwrap().1.cpu;
    assert!((last.d - 1.0).abs() < 1e-4);
    assert!(rows[20..].iter().all(|(_, d)| d.cpu.saturated));
    assert_eq!(last.desired_workers, 1);
}

#[test]
fn ten_failed_samples_pause_the_loop_and_three_good_ones_resume_it() {
    let mut controller = Controller::new(4);
    let cfg = cpu::CpuConfig {
        enabled: true,
        target: 30.0,
        deadband: 5.0,
        max_workers: 4,
    };
    let low = Plant::new(4, 0.0).observe(0.0, false);
    let first = controller
        .on_sample(&low, &WorkerState::NONE, &cfg, &memory_off(), 0)
        .cpu
        .d;
    for i in 1..10 {
        assert!(!controller.on_failure(), "第 {i} 次失败不应触发暂停");
    }
    assert!(controller.on_failure());
    let mut paused = Vec::new();
    for _ in 0..3 {
        paused.push(controller.on_sample(&low, &WorkerState::NONE, &cfg, &memory_off(), 0));
    }
    assert!(paused[0].paused && paused[1].paused);
    assert!(
        (paused[0].cpu.d - first).abs() < 1e-6 && (paused[1].cpu.d - first).abs() < 1e-6,
        "暂停期 D 不动"
    );
    assert!(paused[2].resumed && !paused[2].paused);
    assert!(paused[2].cpu.d > first, "恢复后的第一个样本应继续调节");
}

/// 内存被控对象：释放立即生效，增长每 tick 最多 512 MiB（touch 需要时间）。
struct MemPlant {
    external: u64,
    resident: u64,
}

impl MemPlant {
    fn observe(&mut self, target: u64) -> Snapshot {
        let step = (target as i64 - self.resident as i64).clamp(-(512 << 20), 512 << 20);
        self.resident = if target < self.resident {
            target
        } else {
            (self.resident as i64 + step) as u64
        };
        let used = self.external + self.resident;
        Snapshot {
            ts: 0,
            cpu_total: 0.0,
            cpu_iowait: 0.0,
            cpu_cores: vec![],
            mem_total: 8 * GIB,
            mem_used: used.min(8 * GIB),
            mem_available: (8 * GIB).saturating_sub(used),
            swap_total: 0,
            swap_used: 0,
            loadavg1: 0.0,
            loadavg5: 0.0,
            loadavg15: 0.0,
            load_worker: 0.0,
            load_holder: 0.0,
        }
    }
}

struct MemSim {
    plant: MemPlant,
    controller: Controller,
    cfg: memory::MemConfig,
    now_ms: i64,
}

impl MemSim {
    fn new() -> Self {
        Self {
            plant: MemPlant {
                external: GIB,
                resident: 0,
            },
            controller: Controller::new(4),
            cfg: memory::MemConfig {
                enabled: true,
                target_percent: 40.0,
                deadband_percent: 3.0,
                safety_floor_percent: 12.0,
            },
            now_ms: 0,
        }
    }

    /// 上一个 tick 的命令量就是 holder 本 tick 的目标。
    fn tick(&mut self) -> ControlDecision {
        self.now_ms += 1000;
        let snapshot = self.plant.observe(self.controller.mem.held_cmd);
        let load = WorkerState {
            holder_resident: self.plant.resident,
            holder_alive: true,
        };
        self.controller
            .on_sample(&snapshot, &load, &cpu_off(), &self.cfg, self.now_ms)
    }
}

#[test]
fn memory_converges_to_the_target_and_stays_inside_the_deadband() {
    let mut sim = MemSim::new();
    let mut largest_step = 0;
    for _ in 0..200 {
        let before = sim.controller.mem.held_cmd;
        sim.tick();
        largest_step = largest_step.max(sim.controller.mem.held_cmd.abs_diff(before));
    }
    assert!(
        largest_step <= 64 * 1024 * 1024,
        "单 tick 变化 {largest_step}"
    );
    let used = sim.plant.external + sim.plant.resident;
    assert!(
        (used as i64 - 32 * GIB as i64 / 10).abs() <= (3 * 8 * GIB / 100) as i64,
        "used {used}"
    );
}

#[test]
fn the_safety_floor_releases_and_refill_resumes_at_half_rate() {
    let mut sim = MemSim::new();
    for _ in 0..200 {
        sim.tick();
    }
    assert!(sim.controller.mem.held_cmd > 1024 * 1024 * 1024);
    // 外部进程一下子占用 6.5 GiB：MemAvailable 跌破底线
    sim.plant.external = 65 * GIB / 10;
    let tripped = sim.tick();
    assert_eq!(tripped.mem.target_bytes, 0);
    assert_eq!(sim.controller.mem.phase, memory::MemPhase::FloorTripped);
    // 外部占用回落到原来的水平
    sim.plant.external = GIB;
    let mut largest_step = 0;
    for _ in 0..400 {
        let before = sim.controller.mem.held_cmd;
        sim.tick();
        largest_step = largest_step.max(sim.controller.mem.held_cmd.abs_diff(before));
    }
    assert!(
        largest_step <= 32 * 1024 * 1024,
        "恢复期每 tick 不超过 32 MiB，实际 {largest_step}"
    );
    assert_eq!(sim.controller.mem.phase, memory::MemPhase::Normal);
}

#[test]
fn splitting_a_simulation_run_does_not_invent_a_layout_change() {
    let mut whole = CpuSim::new(14, 50.0);
    whole.model_warmup_measurement_loss = true;
    let expected: Vec<f32> = whole.run(12).iter().map(|(s, _)| s.load_worker).collect();
    let mut split = CpuSim::new(14, 50.0);
    split.model_warmup_measurement_loss = true;
    let actual: Vec<f32> = split
        .run(6)
        .into_iter()
        .chain(split.run(6))
        .map(|(s, _)| s.load_worker)
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn a_persistently_under_reading_measurement_does_not_collapse_the_gain() {
    // macOS 采集器曾把 rusage tick（Mach 绝对时间单位）当纳秒，自贡献系统性低估 41.67 倍，
    // 增益估计被拖到 0.08、D 滑进 {0, max} 硬切换极限环。这里用归因尺度 1/41.67
    // 复刻同款测量回归（布局变化拍读 0），护栏必须把增益钉在下限、维持 D 在中间值。
    let mut sim = CpuSim::new(14, 50.0);
    sim.plant.external = 10.0;
    sim.plant.attribution_scale = 1.0 / 41.67;
    sim.model_warmup_measurement_loss = true;
    sim.run(60);
    let settled = sim
        .run(1)
        .pop()
        .map(|(_, d)| d.cpu.desired_workers)
        .unwrap_or(0);
    assert!(settled > 0 && settled < 14, "稳态应在中间档：{settled}");
    // 外部负载 +43 个百分点抬 10 拍再撤除：回路必须温和收敛回死区
    sim.plant.external = 53.0;
    sim.run(10);
    sim.plant.external = 10.0;
    let recovered = sim.run(170);
    let gain = sim.controller.cpu.gain;
    let floor = (100.0 / 14.0) / 2.0;
    assert!(
        gain >= floor - 0.1,
        "增益被低估读数拖垮（下限 {floor}）：{gain}"
    );
    let pinned = recovered
        .iter()
        .filter(|(_, d)| {
            let w = d.cpu.desired_workers;
            w == 0 || w == 14
        })
        .count();
    assert!(
        pinned <= 20,
        "撤除扰动后 D 仍反复打到端点：{pinned}/170 拍停在 {{0, 14}}"
    );
    assert!(
        recovered[60..]
            .iter()
            .all(|(_, decision)| decision.cpu.d > 0.0 && decision.cpu.d < 14.0),
        "稳定恢复后 D 必须始终处于两个端点之间"
    );
    assert!(
        inside_fraction(&recovered[60..], 50.0, 5.0) >= 0.95,
        "扰动撤除后应回到死区"
    );
}
