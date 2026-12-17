//! Windows 第一步的 LoadManager 桩（规格 §2/§10）：负载维持不支持，但 API 面与
//! Linux manager 完全一致——零命令成功、非零命令报错走既有「拉起失败下一拍重试」路径。

use std::io;
use std::path::PathBuf;

use super::command::{Applied, LoadCommand, LoadEvent};
use crate::collector::ProcIds;
use crate::controller::WorkerState;

pub struct LoadManager;

impl LoadManager {
    /// `program` 与 `block_size` 参数面与 Linux 一致；第一步无人使用。
    pub fn new(_program: PathBuf, _block_size: usize) -> Self {
        Self
    }

    pub fn apply(&mut self, command: &LoadCommand) -> io::Result<Applied> {
        if command.workers == 0 && command.d == 0.0 && command.holder_target.is_none() {
            Ok(Applied::default())
        } else {
            Err(io::Error::other("本平台暂不支持负载维持"))
        }
    }

    pub fn heartbeat(&mut self) {}

    pub fn reap(&mut self) -> Vec<LoadEvent> {
        Vec::new()
    }

    pub fn proc_ids(&self) -> ProcIds {
        ProcIds::default()
    }

    pub fn worker_state(&self) -> WorkerState {
        WorkerState::NONE
    }

    pub fn holder_alive(&self) -> bool {
        false
    }

    pub fn set_block_size(&mut self, _block_size: usize) {}

    pub fn shutdown(&mut self) {}
}

impl Drop for LoadManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_commands_succeed_and_nonzero_ones_are_refused() {
        let mut manager = LoadManager::new(std::env::current_exe().unwrap(), 1024);
        assert_eq!(
            manager.apply(&LoadCommand::default()).unwrap(),
            Applied::default()
        );
        let error = manager
            .apply(&LoadCommand {
                workers: 1,
                d: 1.0,
                holder_target: None,
            })
            .unwrap_err();
        assert!(error.to_string().contains("不支持负载维持"));
        assert_eq!(manager.reap(), Vec::new());
        assert!(!manager.holder_alive());
        assert_eq!(manager.proc_ids(), ProcIds::default());
        assert_eq!(manager.worker_state(), WorkerState::NONE);
        manager.set_block_size(2048);
        manager.heartbeat();
        manager.shutdown();
    }
}
