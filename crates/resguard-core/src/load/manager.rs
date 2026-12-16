//! Load Manager：执行一个 tick 的控制输出——增减 CPU worker、下发占空比、管理 holder，并回收退出的子进程。

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::Receiver;

use super::lines::{spawn_line_reader, Line};
use super::mem_holder::HolderReport;
#[cfg(target_os = "linux")]
use super::orphan;
use crate::collector::ProcIds;
use crate::controller::{cpu::CpuAction, memory::MemAction, WorkerState};

#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;

/// 回收时发现的异常退出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadEvent {
    WorkerExited,
    /// 被 OOM 杀或异常退出。控制器的定案 M1 逻辑由此触发。
    HolderExited,
}

/// 一个 tick 的命令，取自 `ControlDecision`。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LoadCommand {
    /// 运行中的 worker 数 = ceil(D)。
    pub workers: u32,
    /// 占空比总预算 D，平摊给每个 worker。
    pub d: f32,
    /// holder 的目标持有量（字节）。`None` = 不需要 holder 进程。
    pub holder_target: Option<u64>,
}

impl LoadCommand {
    /// `holder_alive`：此刻是否有 holder 进程。
    pub fn from_decision(cpu: &CpuAction, mem: &MemAction, holder_alive: bool) -> Self {
        let holder_target = mem
            .holder_needed
            .then_some(mem.target_bytes)
            .filter(|target| *target > 0 || holder_alive);
        Self {
            workers: cpu.desired_workers,
            d: cpu.d,
            holder_target,
        }
    }
}

/// 一次 `apply` 实际发生的进程变化。调用方据此记事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Applied {
    pub spawned_workers: u32,
    pub killed_workers: u32,
    pub spawned_holder: bool,
    pub killed_holder: bool,
}

/// 一个受管的子进程：持有它的 stdin，以及（只有 holder 才有的）stdout 报告通道。
struct Supervised {
    child: Child,
    stdin: ChildStdin,
    reports: Option<Receiver<Line>>,
    /// holder 最近一次上报的驻留量。
    resident: u64,
}

impl Supervised {
    fn send(&mut self, text: &str) -> bool {
        writeln!(self.stdin, "{text}").is_ok()
    }

    fn has_exited(&mut self) -> bool {
        // try_wait 出错时无法再管理这个进程：按已退出处理
        !matches!(self.child.try_wait(), Ok(None))
    }

    fn kill(&mut self) {
        if let Err(e) = self.child.kill() {
            // 进程已经退出时 kill 会报 InvalidInput，属于正常情况
            if e.kind() != std::io::ErrorKind::InvalidInput {
                eprintln!("resguard: 结束子进程失败：{e}");
            }
        }
        if let Err(e) = self.child.wait() {
            eprintln!("resguard: 等待子进程退出失败：{e}");
        }
    }

    fn drain_reports(&mut self) {
        let Some(reports) = &self.reports else { return };
        while let Ok(Line::Data(text)) = reports.try_recv() {
            if let Ok(report) = serde_json::from_str::<HolderReport>(&text) {
                self.resident = report.resident;
            }
        }
    }
}

pub struct LoadManager {
    program: PathBuf,
    block_size: usize,
    workers: Vec<Supervised>,
    holder: Option<Supervised>,
    /// 最近一次 `apply` 的命令：`heartbeat` 按它补发控制帧。
    last: LoadCommand,
}

impl LoadManager {
    /// `program` 是本二进制的路径；`block_size` 是 holder 的块尺寸（`controller::memory::block_size_for`）。
    pub fn new(program: PathBuf, block_size: usize) -> Self {
        Self {
            program,
            block_size,
            workers: Vec::new(),
            holder: None,
            last: LoadCommand::default(),
        }
    }

    fn spawn(&self, role: &str, block_size: Option<usize>) -> io::Result<Supervised> {
        let mut command = Command::new(&self.program);
        command.args(["worker", "--role", role]);
        if let Some(size) = block_size {
            command.arg("--block-size").arg(size.to_string());
        }
        command.stdin(Stdio::piped());
        // worker 不输出任何东西；holder 的 stdout 是驻留量报告
        if role == "mem" {
            command.stdout(Stdio::piped());
        } else {
            command.stdout(Stdio::null());
        }
        command.stderr(Stdio::inherit());
        // macOS 没有 PDEATHSIG：把父进程 pid 交给子进程，由它自己用 kqueue 监听
        #[cfg(target_os = "macos")]
        command.arg("--parent").arg(std::process::id().to_string());
        // Linux：拉起它的线程消失时内核直接发 SIGKILL
        #[cfg(target_os = "linux")]
        // SAFETY: pre_exec 只调用 async-signal-safe 的 prctl。
        unsafe {
            command.pre_exec(orphan::pre_exec_pdeathsig());
        }
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("子进程没有 stdin"))?;
        let reports = child.stdout.take().map(spawn_line_reader);
        Ok(Supervised {
            child,
            stdin,
            reports,
            resident: 0,
        })
    }

    /// 让进程布局与命令一致，然后给每个子进程发控制帧。
    pub fn apply(&mut self, command: &LoadCommand) -> io::Result<Applied> {
        let mut applied = Applied::default();
        if command.holder_target.is_some() && self.holder.is_none() {
            self.holder = Some(self.spawn("mem", Some(self.block_size))?);
            applied.spawned_holder = true;
        }
        if command.holder_target.is_none() {
            if let Some(mut holder) = self.holder.take() {
                holder.kill();
                applied.killed_holder = true;
            }
        }
        // worker 只在 ceil(D) 变化时增减；多出来的从最后拉起的开始结束
        while self.workers.len() > command.workers as usize {
            let mut worker = self.workers.pop().expect("循环条件保证还有 worker");
            worker.kill();
            applied.killed_workers += 1;
        }
        while self.workers.len() < command.workers as usize {
            self.workers.push(self.spawn("cpu", None)?);
            applied.spawned_workers += 1;
        }
        self.last = *command;
        self.send_frames();
        Ok(applied)
    }

    /// 采样失败、本 tick 没有新决策时调用：只补发控制帧（它们同时是心跳），不改变进程布局。
    pub fn heartbeat(&mut self) {
        self.send_frames();
    }

    /// 按最近一次的命令给每个子进程发控制帧。写不进去的进程交给 `reap` 回收。
    fn send_frames(&mut self) {
        if let (Some(target), Some(holder)) = (self.last.holder_target, self.holder.as_mut()) {
            holder.send(&format!("{{\"target_bytes\":{target}}}"));
        }
        let duty = if self.last.workers == 0 {
            0.0
        } else {
            self.last.d / self.last.workers as f32
        };
        let frame = format!("{{\"duty\":{duty}}}");
        for worker in &mut self.workers {
            worker.send(&frame);
        }
    }

    /// 每个 tick 调用：回收已退出的子进程，读走 holder 的驻留量报告。返回本 tick 发现的异常退出。
    pub fn reap(&mut self) -> Vec<LoadEvent> {
        let mut events = Vec::new();
        let mut alive = Vec::with_capacity(self.workers.len());
        for mut worker in self.workers.drain(..) {
            if worker.has_exited() {
                events.push(LoadEvent::WorkerExited);
            } else {
                alive.push(worker);
            }
        }
        self.workers = alive;
        let holder_lost = match self.holder.as_mut() {
            Some(holder) => {
                holder.drain_reports();
                let lost = holder.has_exited();
                if lost {
                    events.push(LoadEvent::HolderExited);
                }
                lost
            }
            None => false,
        };
        if holder_lost {
            self.holder = None;
        }
        events
    }

    pub fn proc_ids(&self) -> ProcIds {
        ProcIds {
            workers: self.workers.iter().map(|w| w.child.id()).collect(),
            holder: self.holder.as_ref().map(|h| h.child.id()),
        }
    }

    pub fn worker_state(&self) -> WorkerState {
        self.holder
            .as_ref()
            .map_or(WorkerState::NONE, |h| WorkerState {
                holder_resident: h.resident,
                holder_alive: true,
            })
    }

    pub fn holder_alive(&self) -> bool {
        self.holder.is_some()
    }

    /// 总内存已知（或变化）时更新块尺寸（M5）。只影响之后拉起的 holder。
    pub fn set_block_size(&mut self, block_size: usize) {
        self.block_size = block_size;
    }

    /// SIGTERM / SIGINT：结束全部子进程并等待，不留下失控的 busy loop。
    pub fn shutdown(&mut self) {
        for worker in &mut self.workers {
            worker.kill();
        }
        self.workers.clear();
        if let Some(holder) = &mut self.holder {
            holder.kill();
        }
        self.holder = None;
    }
}

/// 没有显式 shutdown 就被丢弃时（例如出错提前返回），同样结束子进程。
impl Drop for LoadManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::cpu::Zone;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    /// 假的负载子进程。$1 $2 $3 = worker --role cpu|mem。
    /// mem 角色：先报一行驻留量，然后空转。
    /// cpu 角色：把控制帧逐行抄到脚本旁边的 stdin-copy.txt，stdin 关闭后空转。
    fn fake_program(dir: &Path) -> PathBuf {
        let path = dir.join("fake-resguard");
        std::fs::write(&path, "#!/bin/sh\nif [ \"$3\" = \"mem\" ]; then echo '{\"resident\":111}'; exec sleep 300; fi\nwhile IFS= read -r line; do printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/stdin-copy.txt\"; done\nexec sleep 300\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    struct Rig {
        dir: tempfile::TempDir,
        manager: LoadManager,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let manager = LoadManager::new(fake_program(dir.path()), 1024 * 1024);
        Rig { dir, manager }
    }

    fn command(workers: u32, d: f32, holder_target: Option<u64>) -> LoadCommand {
        LoadCommand {
            workers,
            d,
            holder_target,
        }
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !condition() {
            assert!(std::time::Instant::now() < deadline, "3 秒内条件未满足");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    fn kill(pid: u32) {
        // SAFETY: 只向本测试拉起的子进程发信号。
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) }, 0);
    }

    #[test]
    fn a_decision_becomes_a_command() {
        let cpu = CpuAction {
            zone: Zone::Below,
            d: 1.2,
            desired_workers: 2,
            saturated: false,
        };
        let holding = MemAction {
            target_bytes: 64 * 1024 * 1024,
            rebuild_holder: true,
            holder_needed: true,
        };
        // holder 不在而命令量大于 0：重建
        assert_eq!(
            LoadCommand::from_decision(&cpu, &holding, false),
            command(2, 1.2, Some(64 * 1024 * 1024))
        );
        // 底线状态：命令量为 0。holder 还在就留着，不在就不重建（定案 M1）
        let floor = MemAction {
            target_bytes: 0,
            rebuild_holder: false,
            holder_needed: true,
        };
        assert_eq!(
            LoadCommand::from_decision(&cpu, &floor, true),
            command(2, 1.2, Some(0))
        );
        assert_eq!(
            LoadCommand::from_decision(&cpu, &floor, false),
            command(2, 1.2, None)
        );
        let off = MemAction {
            target_bytes: 0,
            rebuild_holder: false,
            holder_needed: false,
        };
        assert_eq!(
            LoadCommand::from_decision(&cpu, &off, true),
            command(2, 1.2, None)
        );
    }

    #[test]
    fn heartbeats_resend_the_last_frames_without_changing_the_process_layout() {
        let mut rig = rig();
        rig.manager
            .apply(&command(1, 1.0, Some(1024 * 1024)))
            .unwrap();
        let before = rig.manager.proc_ids();
        kill(before.workers[0]);
        wait_until(|| !rig.manager.reap().is_empty());
        rig.manager.heartbeat();
        assert_eq!(
            rig.manager.proc_ids(),
            ProcIds {
                workers: vec![],
                holder: before.holder
            },
            "心跳不补拉退出的 worker，holder 照旧"
        );
    }

    #[test]
    fn workers_are_spawned_to_order_and_the_surplus_is_released_from_the_newest() {
        let mut rig = rig();
        let applied = rig.manager.apply(&command(2, 1.5, None)).unwrap();
        assert_eq!(
            applied,
            Applied {
                spawned_workers: 2,
                ..Applied::default()
            }
        );
        let oldest = rig.manager.proc_ids().workers[0];
        let applied = rig.manager.apply(&command(1, 1.0, None)).unwrap();
        assert_eq!(applied.killed_workers, 1);
        assert_eq!(
            rig.manager.proc_ids().workers,
            vec![oldest],
            "留下的应是最早拉起的那个"
        );
        assert!(
            rig.manager.reap().is_empty(),
            "主动结束的 worker 不算异常退出"
        );
    }

    #[test]
    fn each_worker_receives_an_equal_share_of_the_budget() {
        let mut rig = rig();
        let copy_to = rig.dir.path().join("stdin-copy.txt");
        rig.manager.apply(&command(1, 0.5, None)).unwrap();
        wait_until(|| {
            std::fs::read_to_string(&copy_to)
                .map(|text| text.contains("{\"duty\":0.5}"))
                .unwrap_or(false)
        });
        rig.manager.apply(&command(2, 1.5, None)).unwrap();
        wait_until(|| {
            std::fs::read_to_string(&copy_to)
                .map(|text| text.contains("{\"duty\":0.75}"))
                .unwrap_or(false)
        });
    }

    #[test]
    fn a_crashed_worker_is_reported_by_reap_and_forgotten() {
        let mut rig = rig();
        rig.manager.apply(&command(1, 1.0, None)).unwrap();
        kill(rig.manager.proc_ids().workers[0]);
        wait_until(|| !rig.manager.reap().is_empty());
        assert!(rig.manager.proc_ids().workers.is_empty());
    }

    #[test]
    fn the_holder_is_stopped_once_it_is_no_longer_needed() {
        let mut rig = rig();
        rig.manager
            .apply(&command(0, 0.0, Some(64 * 1024 * 1024)))
            .unwrap();
        assert!(rig.manager.proc_ids().holder.is_some());
        wait_until(|| {
            rig.manager.reap();
            rig.manager.worker_state().holder_resident == 111
        });
        assert!(rig.manager.worker_state().holder_alive);
        kill(rig.manager.proc_ids().holder.unwrap());
        wait_until(|| rig.manager.reap() == vec![LoadEvent::HolderExited]);
        assert_eq!(
            rig.manager.worker_state(),
            WorkerState::NONE,
            "holder 死后必须被报告为不在：定案 M1 依赖这一点"
        );

        rig.manager
            .apply(&command(0, 0.0, Some(1024 * 1024)))
            .unwrap();
        assert!(
            rig.manager.proc_ids().holder.is_some(),
            "命令量大于 0 时重建"
        );
        let applied = rig.manager.apply(&command(0, 0.0, None)).unwrap();
        assert!(applied.killed_holder);
        assert!(rig.manager.proc_ids().holder.is_none());
    }

    #[test]
    fn shutdown_stops_every_child() {
        let mut rig = rig();
        rig.manager
            .apply(&command(2, 2.0, Some(1024 * 1024)))
            .unwrap();
        let pids = rig.manager.proc_ids();
        rig.manager.shutdown();
        assert_eq!(rig.manager.proc_ids(), ProcIds::default());
        for pid in pids.workers.into_iter().chain(pids.holder) {
            // 信号 0 只做存在性检查；shutdown 里已经 wait 过，不会留僵尸
            assert_ne!(
                unsafe { libc::kill(pid as libc::pid_t, 0) },
                0,
                "pid {pid} 不应还活着"
            );
        }
    }
}
