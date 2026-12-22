//! 热重载的去重与"哪些字段需要重启"的判定（L3）。文件监听本身在子计划 3 的 `config/watch.rs`。

use std::hash::{Hash, Hasher};

use super::Config;

/// 文件监听事件的去抖窗口。编辑器保存会产生多个事件，合并成一次重载。
pub const WATCH_DEBOUNCE_MS: i64 = 500;

/// L3：SIGHUP 与文件监听可能对同一份内容重复触发。
#[derive(Debug, Default)]
pub struct ReloadGate {
    last_attempt_hash: Option<u64>,
}

impl ReloadGate {
    /// 与最近一次尝试（无论成败）内容相同则不重载。返回 `Some(hash)` 表示应当加载。
    pub fn admit(&mut self, bytes: &[u8]) -> Option<u64> {
        let hash = content_hash(bytes);
        if self.last_attempt_hash == Some(hash) {
            return None;
        }
        self.last_attempt_hash = Some(hash);
        Some(hash)
    }
}

pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// 热重载时不能在线切换的字段：变了也不生效，只记告警。
pub fn restart_required(old: &Config, new: &Config) -> Vec<&'static str> {
    let mut fields = Vec::new();
    if old.store.path != new.store.path {
        fields.push("store.path");
    }
    if old.api.http_listen != new.api.http_listen {
        fields.push("api.http_listen");
    }
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_content_is_admitted_only_once() {
        let mut gate = ReloadGate::default();
        assert!(gate.admit(b"target = 1").is_some());
        assert!(
            gate.admit(b"target = 1").is_none(),
            "SIGHUP 与文件监听对同一内容只重载一次"
        );
        assert!(gate.admit(b"target = 2").is_some());
    }

    #[test]
    fn a_failed_attempt_is_not_retried_for_identical_content() {
        let mut gate = ReloadGate::default();
        assert!(gate.admit(b"broken").is_some());
        assert!(gate.admit(b"broken").is_none());
    }

    #[test]
    fn changing_the_listen_address_or_database_path_needs_a_restart() {
        // 夹具过 `q`（Windows 上空配置被平台规则拒，规格 §7；unix 原样）
        let base = crate::config::parse(&crate::config::q("")).unwrap();
        assert!(restart_required(&base, &base).is_empty());
        let mut moved = base.clone();
        moved.api.http_listen = "127.0.0.1:7789".into();
        assert_eq!(restart_required(&base, &moved), vec!["api.http_listen"]);
        moved.store.path = "/var/lib/resguard/history.db".into();
        assert_eq!(
            restart_required(&base, &moved),
            vec!["store.path", "api.http_listen"]
        );
    }

    #[test]
    fn a_changed_schedule_is_hot_reloaded_not_restart_required() {
        // 计划完全热重载（设计 4.5）：换了计划不进重启名单。夹具过 q（Windows 平台规则，规格 §7）
        let base =
            crate::config::parse(&crate::config::q("[[schedule]]\nevery = \"2h\"\n")).unwrap();
        let changed = crate::config::parse(&crate::config::q(
            "[[schedule]]\ncron = \"0 8 * * 1-5\"\nduration = \"10h\"\n",
        ))
        .unwrap();
        assert!(restart_required(&base, &changed).is_empty());
        let removed = crate::config::parse(&crate::config::q("")).unwrap();
        assert!(restart_required(&base, &removed).is_empty());
    }

    #[test]
    fn a_changed_target_cap_is_hot_reloaded_not_restart_required() {
        // 目标软上限跟着 [control] 一起热重载：调大调小都不用重启。夹具过 q（同上）
        let base =
            crate::config::parse(&crate::config::q("[control]\nmax_target_cpu = 90.0\n")).unwrap();
        let raised =
            crate::config::parse(&crate::config::q("[control]\nmax_target_cpu = 96.0\n")).unwrap();
        let dropped = crate::config::parse(&crate::config::q("[control]\n")).unwrap();
        assert!(restart_required(&base, &raised).is_empty());
        assert!(restart_required(&raised, &dropped).is_empty());
    }
}
