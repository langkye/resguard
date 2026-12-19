//! 命令行子命令（README「命令」一节）：连上守护进程、发一个请求、把结果打成文字。
//! 文字怎么排都在 `text` 里（纯函数）；这里只做连接、等待与退出码。

pub mod config;
pub mod info;
pub mod text;

// `commands::info(…)`、`commands::config(…)` 走函数命名空间：模块与函数同名，调用侧不用写两遍。
pub use config::config;
pub use info::info;

use std::ffi::OsStr;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use crate::cli::{MemoryAction, Switch};
use crate::client::{Client, ClientError};
use resguard_api::proto::{CleanupBody, HttpPatch, HttpView, MemoryPatch, Patch};
use text::{cleanup_text, http_text, memory_target_text, memory_text, status_text};

/// 命令失败时的退出码。
const FAILURE: u8 = 1;
/// 拨了 HTTP 开关之后，等监听状态跟上的最长时间。
const LISTEN_WAIT: Duration = Duration::from_secs(2);
const POLL_EVERY: Duration = Duration::from_millis(100);

/// `resguard status [--json]`：`--json` 原样输出 `/api/status` 的应答，其余打成几行字。
pub fn status(json: bool, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    report(Client::connect(xdg_runtime_dir).and_then(|client| {
        client.status().and_then(|status| {
            if json {
                serde_json::to_string_pretty(&status)
                    .map_err(|e| ClientError::Protocol(format!("状态编码失败：{e}")))
            } else {
                Ok(status_text(&status))
            }
        })
    }))
}

/// `resguard http on|off`。开了之后等它真的监听上再报告；没监听上算失败（多半是端口被占着）。
pub fn http(state: Switch, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    let enabled = state == Switch::On;
    let result = Client::connect(xdg_runtime_dir).and_then(|client| switch_http(&client, enabled));
    match result {
        Ok((view, false)) if view.enabled => {
            eprintln!("resguard: {}", http_text(&view, false));
            ExitCode::from(FAILURE)
        }
        Ok((view, listening)) => report(Ok(http_text(&view, listening))),
        Err(error) => report(Err(error)),
    }
}

/// 拨开关，等监听状态跟上。返回生效后的视图与「是否真的在监听」。
fn switch_http(client: &Client, enabled: bool) -> Result<(HttpView, bool), ClientError> {
    let view = client.set_http(&HttpPatch {
        enabled: Patch::Set(Some(enabled)),
    })?;
    // 调用方可能紧接着去连（或去占）这个端口：等结果出来再返回
    let followed = wait_listening(client, view.enabled);
    let listening = view.enabled && followed;
    Ok((view, listening))
}

/// `resguard memory on|off|target PERCENT`。内存开关不触碰监听器，报告生效值即可；
/// 改目标按守护进程的配置校验，越界会拿到 400（`memory.target_percent：原因`，退出码 1）。
pub fn memory(action: MemoryAction, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    let patch = match action {
        MemoryAction::On => MemoryPatch {
            enabled: Patch::Set(Some(true)),
            target_percent: Patch::Keep,
        },
        MemoryAction::Off => MemoryPatch {
            enabled: Patch::Set(Some(false)),
            target_percent: Patch::Keep,
        },
        MemoryAction::Target { percent } => MemoryPatch {
            enabled: Patch::Keep,
            target_percent: Patch::Set(Some(percent)),
        },
    };
    let result = Client::connect(xdg_runtime_dir).and_then(|client| client.set_memory(&patch));
    match result {
        Ok(view) => match action {
            MemoryAction::Target { .. } => report(Ok(memory_target_text(&view))),
            _ => report(Ok(memory_text(&view))),
        },
        Err(error) => report(Err(error)),
    }
}

/// `resguard schedule on|off`：计划只经配置文件定义，这里只拨动开关。
pub fn schedule(state: Switch, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    report(
        Client::connect(xdg_runtime_dir)
            .and_then(|client| {
                client.set_schedule(&resguard_api::proto::SchedulePatch {
                    enabled: Patch::Set(Some(state == Switch::On)),
                })
            })
            .map(|view| text::schedule_text(&view)),
    )
}

/// 反复查状态，直到 HTTP 的监听状态等于 `wanted`。超过 `LISTEN_WAIT`、或状态查不了，都当作没跟上。
fn wait_listening(client: &Client, wanted: bool) -> bool {
    let deadline = Instant::now() + LISTEN_WAIT;
    loop {
        match client.status() {
            Err(_) => return false,
            Ok(status) if status.http.listening == wanted => return true,
            Ok(_) if Instant::now() >= deadline => return false,
            Ok(_) => thread::sleep(POLL_EVERY),
        }
    }
}

/// `resguard cleanup [--older-than DAYS]`。不带参数时守护进程用配置里的保留期。
pub fn cleanup(older_than_days: Option<u32>, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    report(
        Client::connect(xdg_runtime_dir)
            .and_then(|client| client.cleanup(&CleanupBody { older_than_days }))
            .map(|view| cleanup_text(&view)),
    )
}

/// 成功的文字打到 stdout，退出码 0；失败的打到 stderr（`resguard: 原因`），退出码 1。
fn report(result: Result<String, ClientError>) -> ExitCode {
    match result {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("resguard: {error}");
            ExitCode::from(FAILURE)
        }
    }
}
