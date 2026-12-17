# 内存开关、网页面板重排与展示/配置分区——实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans (or superpowers:subagent-driven-development) to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 给内存控制补一套与 CPU/HTTP 对称的运行时开关（API + 写回 + CLI + TUI + 网页），并把网页与 TUI 分成「展示 / 配置」两个视图、重排网页面板顺序。

**Architecture:** 后端沿既有链路扩展：`MemoryPatch` → `PUT /api/memory` → `DaemonCore::set_memory` → `settings` 写回（与 CPU/HTTP 同一条 pending/写盘/重载让位机制）→ 事件 → 视图。TUI 加 `Tab` 切换的设置视图与 `m`/`h` 键；网页把旧「控制」面板拆进配置视图、展示视图按 磁贴→各核→CPU→内存→事件 重排。

**Tech Stack:** Rust（axum/serde/crossterm/ratatui）、原生 ES 模块网页（node:test）。规格：[2026-12-17-memory-switch-and-views-design](../specs/2026-12-17-memory-switch-and-views-design.md)。

**规则（沿用）：** 五步 TDD、每任务一提交、无署名行；不合并 main、不强推；测试失败改实现不改测试语义；计划有误停下回报。分支 `macmini/memory-switch`。

---

### Task 1: `MemoryPatch` 请求体类型（proto）

**Files:**
- Modify: `crates/resguard-api/src/proto.rs`

- [ ] **Step 1: 写失败测试**（加进 proto.rs 现有 `mod tests`，紧挨 `HttpPatch` 的测试）

```rust
#[test]
fn a_memory_patch_keeps_what_it_does_not_set() {
    let patch: MemoryPatch = serde_json::from_str(r#"{}"#).unwrap();
    assert_eq!(patch.enabled, Patch::Keep);
    let patch: MemoryPatch = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
    assert_eq!(patch.enabled, Patch::Set(Some(false)));
    let patch: MemoryPatch = serde_json::from_str(r#"{"enabled":null}"#).unwrap();
    assert_eq!(patch.enabled, Patch::Set(None));
}

#[test]
fn a_memory_patch_rejects_unknown_fields_and_wrong_types() {
    assert!(serde_json::from_str::<MemoryPatch>(r#"{"enabled":false,"extra":1}"#).is_err());
    assert!(serde_json::from_str::<MemoryPatch>(r#"{"enabled":"off"}"#).is_err());
}

#[test]
fn a_memory_patch_serializes_only_the_fields_it_sets() {
    let json = serde_json::to_value(MemoryPatch { enabled: Patch::Set(Some(true)) }).unwrap();
    assert_eq!(json, serde_json::json!({"enabled": true}));
    let json = serde_json::to_value(MemoryPatch { enabled: Patch::Keep }).unwrap();
    assert_eq!(json, serde_json::json!({}));
}
```

- [ ] **Step 2: 跑红**：`cargo test -p resguard-api proto` → 编译错误 `MemoryPatch` 未定义
- [ ] **Step 3: 最小实现**（紧挨 `HttpPatch`，逐行镜像它的形状；将来开内存目标时在这里加 `target_percent` 字段）

```rust
/// `PUT /api/memory` 的请求体：`{"enabled":false}`。与 `HttpPatch` 同构；形状预留扩展位。
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryPatch {
    #[serde(default, deserialize_with = "patch_field")]
    pub enabled: Patch<bool>,
}

impl Serialize for MemoryPatch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serializer.serialize_map(None)?;
        serialize_field(&mut fields, "enabled", self.enabled)?;
        fields.end()
    }
}
```

- [ ] **Step 4: 跑绿**：`cargo test -p resguard-api proto` → 全过
- [ ] **Step 5: 提交**：`git add crates/resguard-api/src/proto.rs && git commit -m "feat: MemoryPatch 请求体类型（proto）"`

### Task 2: 内存开关的配置写回（settings）

**Files:**
- Modify: `crates/resguard/src/daemon/settings.rs`

- [ ] **Step 1: 写失败测试**（settings.rs `mod tests`；夹具 `on_disk`/`read`/`block_write` 直接复用）

```rust
/// 在既有 `CONFIG` 的基础上加 `[memory]` 节。
const CONFIG_M: &str =
    "# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\n";

#[test]
fn a_memory_switch_is_written_to_the_file_keeping_comments_and_a_reload_picks_it_up() {
    let (_dir, mut settings) = on_disk(CONFIG_M);
    let written = settings
        .set_memory(&MemoryPatch { enabled: Patch::Set(Some(false)) })
        .unwrap();
    let expected = "# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = false\n";
    assert_eq!(read(&settings), expected, "只换了值，注释与排版原样保留");
    assert_eq!(written, WriteBack::Saved(expected.as_bytes().to_vec()));
    assert!(settings.reload(config::parse(&read(&settings)).unwrap()).is_empty());
    assert!(!settings.memory().enabled, "写回了文件：生效值与文件一致");
}

#[test]
fn a_memory_switch_equal_to_the_file_writes_nothing() {
    let (_dir, mut settings) = on_disk(CONFIG_M);
    assert_eq!(
        settings.set_memory(&MemoryPatch { enabled: Patch::Set(Some(true)) }).unwrap(),
        WriteBack::Unchanged
    );
    assert_eq!(read(&settings), CONFIG_M);
}

#[test]
fn a_failed_memory_write_stays_in_memory_until_cleared() {
    let (dir, mut settings) = on_disk(CONFIG_M);
    let _blocked = block_write(&settings);
    let written = settings
        .set_memory(&MemoryPatch { enabled: Patch::Set(Some(false)) })
        .unwrap();
    assert!(matches!(written, WriteBack::Failed(_)));
    assert!(!settings.memory().enabled, "写不进文件：内存里先生效");
    settings.set_memory(&MemoryPatch { enabled: Patch::Set(None) }).unwrap();
    assert!(settings.memory().enabled, "显式放弃：回到文件值");
    drop(dir);
}

#[test]
fn a_reload_that_touches_memory_enabled_yields_and_one_that_does_not_keeps_it() {
    let (_dir, mut settings) = on_disk(CONFIG_M);
    let _blocked = block_write(&settings);
    settings.set_memory(&MemoryPatch { enabled: Patch::Set(Some(false)) }).unwrap();
    let untouched = "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\n";
    settings.reload(config::parse(untouched).unwrap());
    assert!(!settings.memory().enabled, "文件没动 memory.enabled：保留");
    let touched = "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = false\n";
    settings.reload(config::parse(touched).unwrap());
    assert!(settings.memory().enabled, "文件改了 memory.enabled：让位");
}
```

- [ ] **Step 2: 跑红**：`cargo test -p resguard settings` → 编译错误 `set_memory` 未定义
- [ ] **Step 3: 最小实现**（`set_memory`/`memory()`/`write_all`/`after_reload` 逐行对照 `set_http` 的写法，符号名如有出入以 set_http 为准）：

```rust
// Overrides 加一个字段：
pub memory_enabled: Option<Pending<bool>>,

/// 内存开关的运行时修改：与 set_http 同构（布尔，无校验）。
pub fn set_memory(&mut self, patch: &MemoryPatch) -> Result<WriteBack, WriteError> {
    match patch.enabled {
        Patch::Keep => Ok(WriteBack::Unchanged),
        Patch::Set(None) => {
            self.pending.memory_enabled = None;
            Ok(WriteBack::Unchanged)
        }
        Patch::Set(Some(new)) => {
            self.pending.memory_enabled = Some(Pending::new(new));
            self.persist()
        }
    }
}

// memory() 的 enabled 改为生效值（对照 cpu() 对 enabled 的处理）：
let mut memory = self.config.memory.clone();
if let Some(pending) = &self.pending.memory_enabled {
    memory.enabled = pending.value;
}

// write_all 追加一行（三个 put 之后）：
put(doc, "memory", "enabled", value(new.memory_enabled, self.config.memory.enabled));

// after_reload 追加：
self.memory_enabled = keeps(self.memory_enabled, config.memory.enabled);
```

- [ ] **Step 4: 跑绿**：`cargo test -p resguard settings` → 全过（既有写回测试不受影响）
- [ ] **Step 5: 提交**：`git add crates/resguard/src/daemon/settings.rs && git commit -m "feat: 内存开关的配置写回（settings）"`

### Task 3: `DaemonCore::set_memory` 与内存开关事件

**Files:**
- Modify: `crates/resguard/src/daemon/core.rs`

- [ ] **Step 1: 写失败测试**（core.rs 测试模块；夹具构造照抄该文件里 `set_http` 既有测试的 arrange 段，一字不改地搬）

```rust
#[test]
fn a_memory_switch_update_is_written_back_and_announced() {
    // arrange：与 set_http 的既有测试相同（带配置文件的 core 夹具）
    let view = core.set_memory(&MemoryPatch { enabled: Patch::Set(Some(false)) }).unwrap();
    assert!(!view.enabled);
    // 文件里的 memory.enabled 翻成了 false；事件流多出 kind="memory" 的一条
    assert!(disk_text.contains("enabled = false"), "写回了配置文件");
    let events = core.events(None).unwrap();
    assert!(events.iter().any(|e| e.kind == "control" && e.message.contains("内存开关：关")));
}

#[test]
fn a_failed_memory_write_back_is_announced_as_an_error() {
    // arrange：照既有「写回失败」测试的做法把临时写回位置占住
    let view = core.set_memory(&MemoryPatch { enabled: Patch::Set(Some(false)) }).unwrap();
    assert!(!view.enabled, "内存里生效");
    let events = core.events(None).unwrap();
    assert!(events.iter().any(|e| e.message.contains("运行时修改写回配置文件失败")));
}
```

- [ ] **Step 2: 跑红**：`cargo test -p resguard daemon` → 编译错误 `set_memory` 未定义
- [ ] **Step 3: 最小实现**（镜像 `set_http` 的完整流程，事件文案换成内存口径）

```rust
pub fn set_memory(&mut self, patch: &MemoryPatch) -> Result<MemoryView, ApiError> {
    let written = self.settings.set_memory(patch)?; // 错误映射与 set_http 相同
    self.after_write_back(&written); // Saved → reload_config；Failed → error 事件（文案同 CPU/HTTP）
    let enabled = self.settings.memory().enabled;
    self.emit(
        "memory",
        if enabled { "内存开关：开".to_owned() } else { "内存开关：关".to_owned() },
    );
    Ok(self.status().memory)
}
```

- [ ] **Step 4: 跑绿**：`cargo test -p resguard daemon` → 全过
- [ ] **Step 5: 提交**：`git add crates/resguard/src/daemon/core.rs && git commit -m "feat: DaemonCore::set_memory 与内存开关事件"`

### Task 4: `Backend::set_memory` + DaemonShared + `PUT /api/memory` 路由

**Files:**
- Modify: `crates/resguard-api/src/proto.rs`（trait 一行）、`crates/resguard-api/src/router.rs`、`crates/resguard/src/daemon/shared.rs`
- Test: `crates/resguard-api/src/router.rs`（FakeBackend + 测试）

- [ ] **Step 1: 写失败测试**（router.rs 测试模块；`call` 的取答方式照既有测试）

```rust
#[test]
fn put_api_memory_switches_memory_and_returns_the_view() {
    let backend = FakeBackend::default();
    let reply = call(api_router(backend.clone()), "PUT", "/api/memory", Some(r#"{"enabled":false}"#));
    assert_eq!(reply.status, 200);
    assert!(reply.body.contains("\"enabled\":false"));
    // 空补丁 = 什么都不改，也是 200
    let reply = call(api_router(backend), "PUT", "/api/memory", Some("{}"));
    assert_eq!(reply.status, 200);
}

#[test]
fn api_memory_rejects_bad_requests_and_wrong_methods() {
    // 缺体、坏体、未知字段
    for body in [None, Some("{"), Some(r#"{"enabled":false,"extra":1}"#)] {
        let reply = call(api_router(FakeBackend::default()), "PUT", "/api/memory", body);
        assert_eq!(reply.status, 400);
    }
    // 方法不符
    for method in ["GET", "POST", "DELETE"] {
        let reply = call(api_router(FakeBackend::default()), method, "/api/memory", None);
        assert_eq!(reply.status, 405);
    }
}
```

- [ ] **Step 2: 跑红**：`cargo test -p resguard-api router` → 编译错误（trait 缺 `set_memory`）
- [ ] **Step 3: 最小实现**：
  - `proto.rs` 的 `Backend` trait 加一行：`fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ApiError>;`
  - `router.rs`：路由表加 `.route("/api/memory", any(memory))`（注释「六个端点」改「七个」）；`memory` 处理函数逐行镜像 `set_http`；`FakeBackend::set_memory` 记录请求并按补丁翻 `MemoryView.enabled`
  - `shared.rs` 的 `Backend for DaemonShared`：

```rust
fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ApiError> {
    let mut core = self.core.lock().expect("core 锁");
    core.set_memory(patch)
    // 不调 sync_http：内存开关不触碰监听器
}
```

  - 其他实现 `Backend` 的测试替身（全仓 `grep -rn "impl Backend for"` 核对一遍）都补上 `set_memory`，形状照各自的 `set_http`。
- [ ] **Step 4: 跑绿**：`cargo test --workspace` → 全过（trait 改动可能暴露未实现的替身，逐个补齐）
- [ ] **Step 5: 提交**：`git add -A && git commit -m "feat: PUT /api/memory 端点与 Backend::set_memory"`

### Task 5: `resguard memory on|off`（client + CLI）

**Files:**
- Modify: `crates/resguard/src/client.rs`、`crates/resguard/src/cli.rs`、`crates/resguard/src/commands/mod.rs`、`crates/resguard/src/commands/text.rs`

- [ ] **Step 1: 写失败测试**
  - client.rs：照 `set_http` 既有测试（第 240 行附近）原样镜像一份，方法/路径/补丁换成 `PUT /api/memory` + `MemoryPatch`。
  - text.rs：

```rust
#[test]
fn memory_text_reports_state_and_targets() {
    let view = MemoryView { enabled: true, target_percent: 40.0, deadband_percent: 3.0, ..Default::default() };
    assert_eq!(memory_text(&view), "内存控制已开启：目标 40.0%，死区 3.0%");
    let off = MemoryView { enabled: false, ..view };
    assert_eq!(memory_text(&off), "内存控制已关闭");
}
```

  - cli.rs（无测试模块则新建 `mod tests`，类型名与文件里实际定义对齐）：

```rust
#[test]
fn memory_subcommand_parses_on_and_off() {
    let cli = Cli::try_parse_from(["resguard", "memory", "on"]).unwrap();
    assert!(matches!(cli.command, Command::Memory { state: Switch::On }));
    let cli = Cli::try_parse_from(["resguard", "memory", "off"]).unwrap();
    assert!(matches!(cli.command, Command::Memory { state: Switch::Off }));
}
```

- [ ] **Step 2: 跑红**：`cargo test -p resguard` → 编译错误
- [ ] **Step 3: 最小实现**

```rust
// client.rs（挨着 set_http）：
pub fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError> {
    self.send_json("PUT", "/api/memory", patch)
}

// cli.rs（挨着 Http 变体）：
/// 切换内存控制
Memory {
    /// 开或关
    #[arg(value_enum)]
    state: Switch,
},

// commands/mod.rs（对照 http()：不需要 wait_listening，也不判 FAILURE）：
pub fn memory(state: Switch, xdg_runtime_dir: Option<&OsStr>) -> ExitCode {
    let enabled = state == Switch::On;
    let result = Client::connect(xdg_runtime_dir)
        .and_then(|client| client.set_memory(&MemoryPatch { enabled: Patch::Set(Some(enabled)) }));
    match result {
        Ok(view) => report(Ok(memory_text(&view))),
        Err(error) => report(Err(error)),
    }
}

// text.rs：
/// `resguard memory` 的结果。
pub fn memory_text(view: &MemoryView) -> String {
    if !view.enabled {
        return "内存控制已关闭".to_owned();
    }
    format!(
        "内存控制已开启：目标 {:.1}%，死区 {:.1}%",
        view.target_percent, view.deadband_percent
    )
}
```

  - 子命令分发处（main/commands 的 match）加 `Command::Memory { state } => memory(state, xdg_runtime_dir),`；`--help` 文案与其他子命令风格一致。
- [ ] **Step 4: 跑绿**：`cargo test -p resguard` → 全过
- [ ] **Step 5: 提交**：`git add crates/resguard/src && git commit -m "feat: resguard memory on|off 子命令"`

### Task 6: TUI 展示/配置两视图——模型与请求链路

**Files:**
- Modify: `crates/resguard/src/tui/model.rs`、`crates/resguard/src/tui/run.rs`

- [ ] **Step 1: 写失败测试**

model.rs `mod tests`：

```rust
#[test]
fn tab_switches_views_and_keeps_everything_else() {
    let model = Model::new().with_window(Window::Hour6);
    let (model, request) = model.on_key(Key::SwitchView, NOW_MS);
    assert!(matches!(model.view, View::Settings));
    assert!(request.is_none());
    assert_eq!(model.window, Window::Hour6, "时间窗不丢");
    let (model, _) = model.on_key(Key::SwitchView, NOW_MS);
    assert!(matches!(model.view, View::Dash));
}

#[test]
fn m_and_h_send_the_opposite_of_the_reported_state() {
    let status = StatusResponse {
        memory: MemoryView { enabled: true, ..Default::default() },
        http: HttpView { enabled: true, ..Default::default() },
        ..Default::default()
    };
    let (_, request) = Model::new().with_status(status.clone(), NOW_MS).on_key(Key::Memory, NOW_MS);
    assert_eq!(request, Some(Request::SetMemoryEnabled(false)));
    let (_, request) = Model::new().with_status(status, NOW_MS).on_key(Key::Http, NOW_MS);
    assert_eq!(request, Some(Request::SetHttpEnabled(false)));
}

#[test]
fn s_still_works_in_the_settings_view() {
    let (model, request) = Model::new().on_key(Key::SwitchView, NOW_MS).0.on_key(Key::Toggle, NOW_MS);
    assert!(matches!(model.view, View::Settings));
    assert_eq!(request, Some(Request::SetEnabled(false)));
}
```

（`NOW_MS` 与 status 夹具照该测试模块既有写法；`with_status` 的参数形状以现实现为准。）

run.rs `mod tests`（FakeDaemon）：

```rust
#[test]
fn pressing_m_and_h_put_the_switch_patches() {
    let mut session = session_with(FakeDaemon::online()); // 夹具照既有 press 测试
    session.press(Key::Memory, NOW_MS);
    session.press(Key::Http, NOW_MS);
    let requests = session.daemon.requests.borrow();
    assert!(requests.iter().any(|r| r.contains("PUT /api/memory")));
    assert!(requests.iter().any(|r| r.contains("PUT /api/http")));
}
```

- [ ] **Step 2: 跑红**：`cargo test -p resguard tui` → 编译错误
- [ ] **Step 3: 最小实现**

model.rs：

```rust
pub enum Key {
    Toggle,
    Up,
    Down,
    Digit(u8),
    /// Tab：展示 ⇄ 配置
    SwitchView,
    /// m：内存启停
    Memory,
    /// h：HTTP 启停
    Http,
    Quit,
}

/// 界面分区：展示（既有单屏）与配置（开关与目标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Dash,
    Settings,
}

pub enum Request {
    SetEnabled(bool),
    SetTarget(f32),
    SetMemoryEnabled(bool),
    SetHttpEnabled(bool),
    Reload,
}

// Model 加字段 pub view: View; Model::new() 里 view: View::Dash

pub fn switch_view(self) -> Self {
    Self {
        view: match self.view {
            View::Dash => View::Settings,
            View::Settings => View::Dash,
        },
        ..self
    }
}

/// 内存与 HTTP 开关：按守护进程上一次给的值算出要发的请求。
fn switch_request(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
    let Some(status) = self.status.as_ref() else {
        return (
            self.noted("还没有拿到守护进程的状态，稍等一下再按键。", now_ms),
            None,
        );
    };
    let request = match key {
        Key::Memory => Request::SetMemoryEnabled(!status.memory.enabled),
        Key::Http => Request::SetHttpEnabled(!status.http.enabled),
        _ => None,
    };
    (self, request)
}

// on_key 的 match 加两臂：
Key::SwitchView => (self.switch_view(), None),
Key::Memory | Key::Http => self.switch_request(key, now_ms),

// apply_memory / apply_http：镜像 apply_control，替换 status.memory / status.http，notice 清空
```

run.rs：

```rust
// Api trait 加两行（impl Api for Client 委托 Client 的同名方法）：
fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError>;
fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError>;

// send() 按请求类型分派（原控制逻辑挪进 send_control，函数体不变）：
fn send(&mut self, request: Request, now_ms: i64) {
    match request {
        Request::SetEnabled(_) | Request::SetTarget(_) => self.send_control(request, now_ms),
        Request::SetMemoryEnabled(enabled) => {
            let patch = MemoryPatch { enabled: Patch::Set(Some(enabled)) };
            let model = std::mem::take(&mut self.model);
            self.model = match self.api.set_memory(&patch) {
                Ok(view) => model.apply_memory(view),
                Err(error) => model.failed("内存请求", &error, now_ms),
            };
        }
        Request::SetHttpEnabled(enabled) => {
            let patch = HttpPatch { enabled: Patch::Set(Some(enabled)) };
            let model = std::mem::take(&mut self.model);
            self.model = match self.api.set_http(&patch) {
                Ok(view) => model.apply_http(view),
                Err(error) => model.failed("HTTP 请求", &error, now_ms),
            };
        }
        Request::Reload => {}
    }
}

// FakeDaemon 实现新 trait 方法（记录方式镜像它的 control）：
fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError> {
    let enabled = matches!(patch.enabled, Patch::Set(Some(true)));
    self.requests.borrow_mut().push(format!("PUT /api/memory enabled={enabled}"));
    Ok(MemoryView { enabled, ..Default::default() })
}

fn set_http(&self, patch: &HttpPatch) -> Result<HttpView, ClientError> {
    let enabled = matches!(patch.enabled, Patch::Set(Some(true)));
    self.requests.borrow_mut().push(format!("PUT /api/http enabled={enabled}"));
    Ok(HttpView { enabled, ..Default::default() })
}
```

- [ ] **Step 4: 跑绿**：`cargo test -p resguard tui` → 全过
- [ ] **Step 5: 提交**：`git add crates/resguard/src/tui && git commit -m "feat: TUI 展示/配置两视图的模型与请求链路"`

### Task 7: TUI 设置视图与 `Tab`/`m`/`h` 按键（view + console）

**Files:**
- Modify: `crates/resguard/src/tui/view.rs`、`crates/resguard/src/tui/console.rs`

- [ ] **Step 1: 写失败测试**

console.rs `mod tests`（加进 `the_documented_keys_are_recognized`）：

```rust
assert_eq!(key_of(press(KeyCode::Tab, KeyModifiers::NONE)), Some(Key::SwitchView));
assert_eq!(key_of(press(KeyCode::Char('m'), KeyModifiers::NONE)), Some(Key::Memory));
assert_eq!(key_of(press(KeyCode::Char('h'), KeyModifiers::NONE)), Some(Key::Http));
```

view.rs `mod tests`（渲染夹具照既有测试的 TestBackend 用法）：

```rust
#[test]
fn the_settings_view_shows_the_three_groups_and_the_global_key_row() {
    let (model, _) = model().on_key(Key::SwitchView, NOW_MS);
    let text = rendered_text(&model); // 既有夹具：TestBackend 渲一帧取全文
    for fragment in ["ResGuard 设置", "CPU 控制", "内存控制", "HTTP 服务", "恢复：resguard http on"] {
        assert!(text.contains(fragment), "设置视图缺「{fragment}」");
    }
}

#[test]
fn the_settings_view_shows_live_values_and_the_dash_view_is_unchanged() {
    let (model, _) = model().on_key(Key::SwitchView, NOW_MS);
    let text = rendered_text(&model);
    assert!(text.contains("目标 30.0%"), "CPU 目标取自状态");
    assert!(text.contains("40.0%"), "内存目标只读展示");
    // Tab 回到展示视图：事件标题还在，布局没被改坏
    let (model, _) = model.on_key(Key::SwitchView, NOW_MS);
    assert!(rendered_text(&model).contains("事件（新的在前）"));
}

// 既有两条快捷键行精确断言（第 753、762 行附近）改成新文案：
// "Tab 设置   s 启停   +/- 目标   m 内存   h HTTP   1–5 时间窗   q 退出"
```

- [ ] **Step 2: 跑红**：`cargo test -p resguard tui` → 断言失败（文案还是旧的、设置视图不存在）
- [ ] **Step 3: 最小实现**

console.rs `key_of` 的 match 加三臂：

```rust
KeyCode::Tab => Some(Key::SwitchView),
KeyCode::Char('m') => Some(Key::Memory),
KeyCode::Char('h') => Some(Key::Http),
```

view.rs：

```rust
/// 画一帧：展示视图沿用既有布局；设置视图是三组开关与提示。
pub fn draw(frame: &mut Frame, model: &Model, now_ms: i64) {
    match model.view {
        View::Dash => draw_dash(frame, model, now_ms),
        View::Settings => draw_settings(frame, model),
    }
}

// draw_dash = 原 draw 函数体原样搬入，一行不改。

fn draw_settings(frame: &mut Frame, model: &Model) {
    let [header, cpu, memory, http, hint, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(2),
        Constraint::Length(3),
        Constraint::Fill(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    frame.render_widget(settings_header(model), header);
    frame.render_widget(cpu_group(model), cpu);
    frame.render_widget(memory_group(model), memory);
    frame.render_widget(http_group(model), http);
    frame.render_widget(keys_line(), keys);
}

// 三个组各返回 Line 列表（格式见规格 §4.2）：
//   「ResGuard 设置」（状态未到时第二行「还没有拿到守护进程的状态」）
//   「CPU 控制    {运行中|已暂停}    目标 {pct}%（死区 {pct}%）」 + 「  s 启停   +/- 目标」
//   「内存控制    {开启|关闭}    目标 {pct}%（只读，改目标请编辑配置文件）」 + 「  m 启停」
//   「HTTP 服务   {开启|关闭}   监听 {listen}」 + 「  h 启停   关闭后本界面与网页都会失联，恢复：resguard http on」
// 数据全部取自 model.status 的 ControlView / MemoryView / HttpView；状态未到时画破折号。

/// 快捷键行：`Tab 设置   s 启停   +/- 目标   m 内存   h HTTP   1–5 时间窗   q 退出`。键名加粗。
fn keys_line() -> Line<'static> {
    let key = Style::new().add_modifier(Modifier::BOLD);
    Line::from(vec![
        Span::styled("Tab", key),
        Span::raw(" 设置   "),
        Span::styled("s", key),
        Span::raw(" 启停   "),
        Span::styled("+/-", key),
        Span::raw(" 目标   "),
        Span::styled("m", key),
        Span::raw(" 内存   "),
        Span::styled("h", key),
        Span::raw(" HTTP   "),
        Span::styled("1–5", key),
        Span::raw(" 时间窗   "),
        Span::styled("q", key),
        Span::raw(" 退出"),
    ])
}
```

- [ ] **Step 4: 跑绿**：`cargo test -p resguard tui` → 全过
- [ ] **Step 5: 提交**：`git add crates/resguard/src/tui && git commit -m "feat: TUI 设置视图与 Tab/m/h 按键"`

### Task 8: 网页客户端 `setMemory` / `setHttp`

**Files:**
- Modify: `web/api.mjs`、`web/test/api.test.mjs`

- [ ] **Step 1: 写失败测试**（api.test.mjs；fetch 替身与断言方式照 `setControl` 的既有测试）

```js
test("setMemory puts the patch to /api/memory", async () => {
  const { calls, setMemory } = harness(); // 与 setControl 测试同一个替身装法
  await setMemory({ enabled: false });
  assert.equal(calls.at(-1).path, "/api/memory");
  assert.equal(calls.at(-1).init.method, "PUT");
  assert.deepEqual(JSON.parse(calls.at(-1).init.body), { enabled: false });
});

test("setHttp puts the patch to /api/http", async () => {
  const { calls, setHttp } = harness();
  await setHttp({ enabled: true });
  assert.equal(calls.at(-1).path, "/api/http");
  assert.equal(calls.at(-1).init.method, "PUT");
  assert.deepEqual(JSON.parse(calls.at(-1).init.body), { enabled: true });
});
```

- [ ] **Step 2: 跑红**：`node --test web/test/api.test.mjs` → 失败（setMemory 未定义）
- [ ] **Step 3: 最小实现**（镜像 `setControl`，含同样的头与错误处理）

```js
export async function setMemory(patch) {
  return call("/api/memory", { method: "PUT", body: JSON.stringify(patch) });
}

export async function setHttp(patch) {
  return call("/api/http", { method: "PUT", body: JSON.stringify(patch) });
}
```

- [ ] **Step 4: 跑绿**：`node --test web/test/api.test.mjs` → 全过
- [ ] **Step 5: 提交**：`git add web/api.mjs web/test/api.test.mjs && git commit -m "feat: 网页 setMemory/setHttp 客户端"`

### Task 9: 网页展示/配置分区与面板重排

**Files:**
- Modify: `web/index.html`、`web/app.mjs`、`web/style.css`、`web/view.mjs`、`web/test/page.test.mjs`、`web/test/view.test.mjs`

- [ ] **Step 1: 写失败测试**

page.test.mjs（沿用它的源码级断言风格）：

```js
test("dashboard order: tiles, cores, cpu, memory, events", () => {
  const markers = ["tiles", "cores-title", "cpu-plot", "memory-plot", "events"];
  const at = markers.map((m) => page.indexOf(`id="${m}"`));
  assert.ok(at.every((v) => v >= 0), "五个面板都在页面里");
  assert.deepEqual([...at].sort((a, b) => a - b), at, "顺序：磁贴→各核→CPU→内存→事件");
});

test("filters sit between cores and the cpu chart", () => {
  const presets = page.indexOf('id="presets"');
  assert.ok(
    presets > page.indexOf('id="cores-title"') && presets < page.indexOf('id="cpu-plot"'),
    "筛选行独立成行，在两图上方"
  );
});

test("settings view holds cpu, memory, http groups; notice stays outside both views", () => {
  for (const id of ["view-dash", "view-settings", "show-dash", "show-settings",
    "memory-toggle", "memory-state", "http-toggle", "http-state"]) {
    assert.equal(pageIds().filter((x) => x === id).length, 1, `id=${id} 恰好一个`);
  }
  assert.ok(page.indexOf('id="notice"') < page.indexOf('id="view-dash"'), "notice 在视图外");
});

test("the app switches views with hidden and aria-pressed", () => {
  for (const needle of ['view-dash", ', "aria-pressed", "switchView"]) {
    assert.ok(app.includes(needle), `app.mjs 应包含 ${needle}`);
  }
});
```

view.test.mjs：

```js
test("memory and http control lines describe the reported state", () => {
  const memory = { enabled: true, target_percent: 40.0 };
  assert.match(memoryControlText(memory), /开启/);
  assert.match(memoryControlText(memory), /40/);
  assert.match(httpControlText({ enabled: false, listen: "127.0.0.1:7788" }), /关闭/);
});
```

- [ ] **Step 2: 跑红**：`node --test web/test/` → 新断言全红
- [ ] **Step 3: 最小实现**
  - `index.html`：header 加切换组（`#show-dash`「展示」/`#show-settings`「设置」，`aria-pressed`）；`<main>` 里两个容器——`#view-dash`（磁贴 → 各核 CPU → 筛选行 → CPU 趋势 → 内存趋势 → 事件）与 `#view-settings`（`hidden`，CPU/内存/HTTP 三组；CPU 组把 `#toggle`、`#target-down`/`#target`/`#target-up` 原样搬入；内存组 `#memory-toggle` + `#memory-state`；HTTP 组 `#http-toggle` + `#http-state` + 警示行）；旧「控制」面板整节删除；`#notice` 保持顶层。样式：面板间距 12px → 20px，新增 `.view-switch`、`.filters`、`.warning` 小样式，面板保持独立卡片。
  - `view.mjs` 加两个纯函数：

```js
export function memoryControlText(memory) {
  return memory.enabled
    ? `内存控制已开启，目标 ${memory.target_percent.toFixed(1)}%（只读，改目标请编辑配置文件）`
    : "内存控制已关闭";
}

export function httpControlText(http) {
  const state = http.enabled ? "开启" : "关闭";
  return `HTTP 服务${state}，监听 ${http.listen}`;
}
```

  - `app.mjs`：`state` 加 `view: "dash"`；`switchView(view)` → `set({ view })` 后 `renderView()`（切两个容器的 `hidden` 与两个按钮的 `aria-pressed`）；`toggleMemory()`/`toggleHttp()` 镜像 `send()` 的成功路径（应答写回 `state.status.memory` / `state.status.http` → `dismissNotice()` → `renderStatus()`）与失败路径（提示「内存请求」「HTTP 请求」）；`bind()` 绑定四个新按钮；`renderStatus()` 顺带刷新 `#memory-state`/`#http-state` 与三个开关按钮的可用态与文案。
- [ ] **Step 4: 跑绿**：`node --test web/test/` → 全过（含 `page.test.mjs` 的 id 一致性机制自动核对）
- [ ] **Step 5: 提交**：`git add web && git commit -m "feat: 网页展示/配置分区与面板重排"`

### Task 10: 文档同步

**Files:**
- Modify: `README.md`、`docs/DEVELOPMENT.md`、`docs/architecture.md`（导航 `docs/README.md` 的两行已在第 1 轮加好，此处只核对）

- [ ] **Step 1: 全仓 grep 一遍待同步点**：`六个 API 端点`、`resguard http`（命令清单）、`s 启停`（TUI 键位描述）、`/api/control`（端点清单）。逐一记录位置。
- [ ] **Step 2: 修改**
  - `README.md`「命令」节：加 `resguard memory on|off` 一行（措辞对照 http 行）；TUI 键位描述如有，加 `Tab`/`m`/`h`。
  - `docs/DEVELOPMENT.md:59`「六个 API 端点」→「七个」，端点清单补 `/api/memory`（PUT，请求体 `MemoryPatch`，应答 `MemoryView`）；:105 同步计数。
  - `docs/architecture.md` §6 端点清单补 `/api/memory`；如提及 TUI 键位或网页面板，按新口径改。
  - 基线规格 §9 分期表 Phase 2 行追加裁定 1 的候选条目：「内存目标运行时修改（网页与 TUI 步进、floor/headroom 联动语义、overridden 徽标对齐）」（2026-12-17 裁定；roadmap.md 无 Phase 2 候选表，既有候选位置是 spec §9，与「步进按钮置灰」同行）。
- [ ] **Step 3: 文档检查**：链接检查全绿；`git diff --check` 干净；敏感扫描（token、本机绝对路径、session id）无命中。
- [ ] **Step 4: 提交**：`git add -A && git commit -m "docs: 内存开关与展示/配置分区同步（README/DEVELOPMENT/architecture）"`

### 收尾：整轮门与推送

- [ ] `cargo test --workspace` 全绿（对照基线 338+，记录新数目）
- [ ] `cargo clippy --workspace -D warnings` 退出 0
- [ ] `cargo fmt --check` 干净
- [ ] `node --test web/test/` 全绿（对照基线 29+）
- [ ] 行覆盖率 ≥ 80%（cargo-llvm-cov）
- [ ] `git push -u origin macmini/memory-switch`；CI 五作业全绿后停轮报告

## 自查（对照规格）

- 规格 §2.1–2.5 → Task 1–5；§2.6 → 已裁定推迟 Phase 2（§8-1），候选条目随 Task 10 落入基线规格 §9。
- §3 网页顺序与分隔 → Task 9；§4.1 网页两视图 → Task 9；§4.2 TUI 两视图 → Task 6–7；§4.3 状态保持 → Task 6 与 Task 9 各一条测试；§4.4 已验收项变更 → Task 7 的两条断言同步 + 停轮报告单列。
- §5 测试表逐层有任务落点；§6 文档同步 → Task 10（导航行第 1 轮已加）。
