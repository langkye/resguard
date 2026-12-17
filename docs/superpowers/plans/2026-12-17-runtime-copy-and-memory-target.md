# 项目配置的运行时副本与内存目标运行时修改 实现计划

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 条目 10——项目级 `conf/resguard.toml` 首次使用时自动复制为 `conf/resguard.runtime.toml`（git 忽略），运行时写回只落副本；条目 11——内存目标 `target_percent` 开放运行时修改，API / 网页 / CLI / TUI 四端一起做。

**Architecture:** 条目 10 全部落在 `config_file::project_config`（查找阶段生成副本，`Source::File` 保持单一形态，watch/重载/写回零改动）；条目 11 沿用内存开关轮的既有链路——`MemoryPatch` 加字段 → `settings::set_memory` 对称化（校验复用 `config::validate`，写回 `toml_edit`）→ `core` 事件 → 四端接线。

**Tech Stack:** Rust（clap / serde / toml_edit / ratatui / crossterm）、Node 内置 test runner、cargo llvm-cov。

**规格：** [2026-12-17-runtime-copy-and-memory-target-design.md](../specs/2026-12-17-runtime-copy-and-memory-target-design.md)（含 D1–D10 裁定表；按用户裁定结果执行——裁定未回时停在轮末报告）。

---

## 执行规则

1. 五步 TDD（写失败测试 → 跑红 → 最小实现 → 跑绿 → 提交），每任务一提交；提交信息 `<type>: <描述>`，**无署名行**。
2. 不合并 main、不碰 main、不强推；不安装计划外软件；不改全局配置。
3. 测试失败改实现不改测试语义；计划自身有误则停下回报。
4. 新增行为的红必须真实（跑红步骤写出预期失败点）；纯配置/文档任务（Task 2/3/10）用检查步骤代替 TDD。
5. 收尾门见文末；覆盖率一律看 llvm-cov 的 **Lines 列**。
6. 提交前例行：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`。

## 已核对的环境事实（2026-12-17，全部逐行核对过）

- `crates/resguard-api/src/proto.rs:94-107`：`MemoryPatch` 只有 `enabled`；`Patch<T>`（:16-30）、`patch_field`（:34-40）、`serialize_field`（:42-55）；`deny_unknown_fields` + 手写 `Serialize`。
- `crates/resguard/src/daemon/settings.rs`：`Overrides`（:25-31）只有四个字段；`set_memory`（:175-182）无校验、返回 `WriteBack`；`set_control`（:154-162）走 `config::validate` + `candidate`（:201-215）；`write_all`（:238-251）逐 pending 写键；`memory()`（:119-130）不叠加 pending；`after_reload`（:40-47）用 `keeps`。
- `crates/resguard-core/src/config/mod.rs`：`MEMORY_HEADROOM_PERCENT = 8.0`（:14）、`limits::TARGET_PERCENT = (1.0, 99.0)`（:126）、memory 跨字段校验（:193-201，报错文案 `target_percent + safety_floor_percent 须不超过 92`）、`MemorySection` 默认 target 40.0 / floor 12.0。
- `crates/resguard/src/daemon/config_file.rs`：`PROJECT_CONFIG = "conf/resguard.toml"`（:15）、`project_config`（:117-129）逐级向上返回 `Option<PathBuf>`、`resolve`（:69-113）candidates 链；`Source::File { path, bytes, config }`。
- `crates/resguard/src/daemon/config_write.rs`：`write_atomically`（:126-142，私有）同目录临时文件 + 改名 + fsync，新建 0644；`temporary_path` 带 pid。
- `crates/resguard/src/daemon/launch.rs`：`start()` 里 `Source::File` 打印「使用配置文件」并把该路径作为 `write_to` 与 watch 对象（:107-111）；锁在配置解析之后（:126-137）。
- `crates/resguard/src/daemon/core.rs`：`set_memory`（:280-293）现发「内存开关：开/关」事件；`config_error`（:568-573）把 `ConfigError` 转 400。
- `crates/resguard/src/cli.rs`：`Command::Memory { state: Switch }`（:49-52）；`commands/mod.rs:62-73` `memory(state, …)`；`commands/text.rs:152-160` `memory_text`。
- TUI：`console.rs` `key_of`（:61-87，`↑/↓` → `Key::Up/Down`）；`model.rs` `Key`（:68-84）、`Request`（:98-105）、`nudge`（:300-303）、`on_key`（:231-245）；`run.rs` `send`（:135-161）；`view.rs` `memory_group`（:115-127，只读文案）、`keys_line`（:530-548）。
- 网页：`web/index.html:97-104` 内存组（开关 + `#memory-state` + 只读 note）；`web/app.mjs` `renderMemory`（:134-138）、`toggleMemory`（:258-270）、`nudge`（:287-290）、`bind`（:380-398）；`web/model.mjs` `nextTarget`（:118-122，`TARGET_RANGE [1,99]`）；`web/view.mjs` `memoryControlText`（:77-80）；`web/test/page.test.mjs:55-69` 显式 id 清单。
- 集成脚手架：`tests/support/mod.rs` `QUIET`、`free_address()`、`ensure_dead`；`tests/zero_config.rs` `wait_for_stderr`（等「ResGuard 已启动」证明完整启动）、`repo_root()`。
- `.gitignore` 现尾：`/var/*` + `!/var/README.md`。

## 文件结构

| 文件 | 动作 | 职责 |
| --- | --- | --- |
| `crates/resguard/src/daemon/config_file.rs` | 改 | 副本查找与生成（Task 1） |
| `crates/resguard/src/daemon/config_write.rs` | 改 | `write_atomically` 提为 `pub(super)`（Task 1） |
| `crates/resguard/tests/zero_config.rs` | 改 | 端到端：副本生成 + 写回落副本（Task 1） |
| `.gitignore`、`crates/resguard/src/cli.rs` | 改 | 忽略副本 + `--config` 文档（Task 2） |
| README / DEVELOPMENT / 总览 / 零配置增量 / architecture / docs/README | 改 | 条目 10 文档同步（Task 3） |
| `crates/resguard-api/src/proto.rs` | 改 | `MemoryPatch.target_percent`（Task 4） |
| `crates/resguard/src/daemon/settings.rs`、`core.rs`（一行） | 改 | 校验 + 写回对称化（Task 5） |
| `crates/resguard/src/daemon/core.rs` | 改 | 400 与事件文案（Task 6） |
| `crates/resguard/src/cli.rs`、`main.rs`、`commands/{mod,text}.rs` | 改 | `memory target`（Task 7） |
| `crates/resguard/src/tui/{console,model,run,view}.rs` | 改 | `←/→` 步进（Task 8） |
| `web/index.html`、`app.mjs`、`api.mjs`、`view.mjs`、`web/test/*` | 改 | 网页步进（Task 9） |
| 总览 / 内存开关增量 / architecture / DEVELOPMENT / README / docs/README | 改 | 条目 11 文档同步（Task 10） |

---

### Task 1: 条目 10——运行时副本的查找与生成

**Files:**
- Modify: `crates/resguard/src/daemon/config_file.rs`
- Modify: `crates/resguard/src/daemon/config_write.rs`（`write_atomically` 提可见性）
- Test: `crates/resguard/src/daemon/config_file.rs`（tests 模块）+ `crates/resguard/tests/zero_config.rs`

- [ ] **Step 1: 写失败测试**

单元测试追加到 `config_file.rs` 的 `mod tests`（`runtime_copy` 助手刻意用字面量，不引用尚不存在的常量——保证红是行为性的）：

```rust
    /// 条目 10：副本与模板同目录、文件名固定。测试写字面量（常量随实现引入）。
    fn runtime_copy(template: &Path) -> PathBuf {
        template.parent().unwrap().join("resguard.runtime.toml")
    }

    fn env_with_cwd(root: &Path, cwd: PathBuf) -> Env {
        Env {
            cwd: Some(cwd),
            ..env_in(root)
        }
    }

    #[test]
    fn the_project_template_is_copied_and_the_copy_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let template = dir.path().join(PROJECT_CONFIG);
        write(&template, VALID);
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        let copy = runtime_copy(&template);
        assert_eq!(path_of(&resolve(None, &env)), copy, "应改用刚生成的副本");
        assert_eq!(
            std::fs::read_to_string(&copy).unwrap(),
            VALID,
            "副本是模板的字节级复制"
        );
        assert_eq!(
            std::fs::read_to_string(&template).unwrap(),
            VALID,
            "模板原样保留"
        );
    }

    #[test]
    fn an_existing_runtime_copy_wins_over_the_template() {
        let dir = tempfile::tempdir().unwrap();
        let template = dir.path().join(PROJECT_CONFIG);
        write(&template, "[control]\ntarget_cpu = 30\n");
        let copy = runtime_copy(&template);
        write(&copy, "[control]\ntarget_cpu = 45\n");
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        assert_eq!(path_of(&resolve(None, &env)), copy);
        assert_eq!(
            std::fs::read_to_string(&template).unwrap(),
            "[control]\ntarget_cpu = 30\n",
            "模板不被碰"
        );
    }

    #[test]
    fn an_invalid_template_is_refused_and_leaves_no_copy() {
        // 实现前后这条都成立（今天就不合法即拒）；守的是「不留下坏副本」这个新约束
        let dir = tempfile::tempdir().unwrap();
        let template = dir.path().join(PROJECT_CONFIG);
        write(&template, "[control]\ntarget_cpu = 150\n");
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        let error = resolve(None, &env).unwrap_err();
        assert_eq!(error.path, template);
        assert_eq!(error.error.field, "control.target_cpu");
        assert!(!runtime_copy(&template).exists(), "不合法的模板不产生副本");
    }

    #[test]
    fn a_copy_that_cannot_be_created_stops_startup() {
        let dir = tempfile::tempdir().unwrap();
        let conf_dir = dir.path().join("conf");
        let template = conf_dir.join("resguard.toml");
        write(&template, VALID);
        let env = env_with_cwd(dir.path(), dir.path().join("src"));
        // conf 目录只读：副本建不出来。测完恢复权限，tempdir 才能清掉自己
        use std::os::unix::fs::PermissionsExt;
        let readonly = {
            let mut perms = std::fs::metadata(&conf_dir).unwrap().permissions();
            perms.set_mode(0o555);
            perms
        };
        std::fs::set_permissions(&conf_dir, readonly).unwrap();
        let error = resolve(None, &env).unwrap_err();
        assert_eq!(error.path, runtime_copy(&template), "报的是副本的路径");
        assert!(
            error.error.message.contains("运行时副本"),
            "{}",
            error.error.message
        );
        let writable = {
            let mut perms = std::fs::metadata(&conf_dir).unwrap().permissions();
            perms.set_mode(0o755);
            perms
        };
        std::fs::set_permissions(&conf_dir, writable).unwrap();
    }

    #[test]
    fn a_copy_is_not_borrowed_from_another_level() {
        // 外层已有副本（内容 90）、内层只有模板（内容 20）：命中内层模板，副本建在内层，不跨级借用
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace");
        let outer_template = workspace.join(PROJECT_CONFIG);
        write(&outer_template, "[control]\ntarget_cpu = 10\n");
        write(
            &runtime_copy(&outer_template),
            "[control]\ntarget_cpu = 90\n",
        );
        let inner_template = workspace.join("crates/x").join(PROJECT_CONFIG);
        write(&inner_template, "[control]\ntarget_cpu = 20\n");
        let env = env_with_cwd(dir.path(), workspace.join("crates/x/src"));
        let inner_copy = runtime_copy(&inner_template);
        assert_eq!(path_of(&resolve(None, &env)), inner_copy);
        assert_eq!(
            std::fs::read_to_string(&inner_copy).unwrap(),
            "[control]\ntarget_cpu = 20\n",
            "副本从同目录模板派生"
        );
    }
```

集成测试追加到 `crates/resguard/tests/zero_config.rs`（文件顶部 `use` 改为 `use support::{ensure_dead, free_address, spawn, QUIET};`，并补 `use resguard::client::Client; use resguard_api::proto::{ControlPatch, Patch};`）：

```rust
/// 条目 10：不传 `--config` 启动 → 模板被复制为副本、启动信息用副本；
/// 经 socket 改目标 → 写回落在副本，受管的模板一个字节不动。
#[test]
fn the_project_template_gets_a_runtime_copy_and_write_back_lands_in_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let conf_dir = dir.path().join("conf");
    std::fs::create_dir_all(&conf_dir).unwrap();
    let template = conf_dir.join("resguard.toml");
    let template_text = format!(
        "[store]\npath = \"{}\"\n[api]\nhttp_enabled = true\nhttp_listen = \"{}\"\n{}",
        dir.path().join("history.db").display(),
        free_address(),
        QUIET
    );
    std::fs::write(&template, &template_text).unwrap();
    let deep = dir.path().join("deep/sub");
    std::fs::create_dir_all(&deep).unwrap();
    let stderr_path = dir.path().join("stderr.log");
    let mut child = Command::new(env!("CARGO_BIN_EXE_resguard"))
        .args(["daemon"])
        .current_dir(&deep)
        .env("XDG_RUNTIME_DIR", dir.path().join("run"))
        .stdout(Stdio::null())
        .stderr(Stdio::from(std::fs::File::create(&stderr_path).unwrap()))
        .spawn()
        .expect("拉起 resguard daemon");
    let text = wait_for_stderr(&stderr_path, "ResGuard 已启动", &mut child);
    let copy = conf_dir.join("resguard.runtime.toml");
    assert!(copy.exists(), "首次启动应生成运行时副本");
    assert!(text.contains("复制出运行时副本"), "启动信息应说明副本的来历：{text}");
    assert!(
        text.contains(copy.display().to_string().as_str()),
        "「使用配置文件」打印的应是副本：{text}"
    );
    // 经 socket 改 CPU 目标：写回落在副本，受管的模板一个字节不动
    let socket = dir.path().join("run/resguard.sock");
    let deadline = Instant::now() + Duration::from_secs(10);
    let client = loop {
        match Client::connect_any(std::slice::from_ref(&socket)) {
            Ok(client) => break client,
            Err(_) => {
                assert!(Instant::now() < deadline, "10 秒内 socket 没就绪");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let view = client
        .control(&ControlPatch {
            enabled: Patch::Keep,
            target_cpu: Patch::Set(Some(45.0)),
        })
        .unwrap();
    assert_eq!(view.target_cpu, 45.0);
    let copy_text = std::fs::read_to_string(&copy).unwrap();
    assert!(copy_text.contains("target_cpu = 45"), "写回落在副本：{copy_text}");
    assert_eq!(
        std::fs::read_to_string(&template).unwrap(),
        template_text,
        "受管的模板一个字节都没动"
    );
    ensure_dead(&mut child);
}
```

- [ ] **Step 2: 跑红**

```bash
cargo test -p resguard --lib daemon::config_file
cargo test -p resguard --test zero_config the_project_template_gets_a_runtime_copy
```

预期红：`the_project_template_is_copied_and_the_copy_is_used`（`resolve` 返回的是模板路径，`assert_eq!` 模板 ≠ 副本失败）、`an_existing_runtime_copy_wins_over_the_template`、`a_copy_that_cannot_be_created_stops_startup`、`a_copy_is_not_borrowed_from_another_level`、集成用例（`copy.exists()` 为假）。`an_invalid_template_is_refused_and_leaves_no_copy` 红不了（今天就不合法即拒、也不产生副本）——它是新约束的回归守卫，如实记录。

- [ ] **Step 3: 最小实现**

`config_write.rs`：`fn write_atomically` → `pub(super) fn write_atomically`（函数体与文档注释不动）。

`config_file.rs`：

```rust
/// 项目级配置在每个待查目录下的两个相对位置：受管的模板与运行时副本（规格「项目配置的运行时副本」）。
const PROJECT_CONFIG: &str = "conf/resguard.toml";
const PROJECT_RUNTIME: &str = "conf/resguard.runtime.toml";
```

`resolve` 的候选链与文档注释改为：

```rust
/// 依次找：`--config` → cwd 逐级向上（每一级先 `conf/resguard.runtime.toml` 运行时副本、
/// 再 `conf/resguard.toml` 模板：还没有副本时复制一份再改用副本）→ 用户级 → `/etc/resguard/config.toml`。
///
/// 项目级取 cwd 链上最近的一份：仓库自带开发默认配置，IDE 与终端从任何子目录启动都能命中；
/// 运行时修改只写副本，受管的模板永不被写。排在前面的文件存在但读不了或不合法时直接报错，不往后找。
pub fn resolve(explicit: Option<&Path>, env: &Env) -> Result<Source, Unusable> {
    let candidates: Vec<PathBuf> = match explicit {
        Some(path) => vec![path.to_path_buf()],
        None => project_config(env)?
            .into_iter()
            .chain(user_config(env))
            .chain(std::iter::once(env.system_config.clone()))
            .collect(),
    };
    // ……循环体不变
```

`project_config` 改签名并加 `make_runtime_copy`：

```rust
/// cwd 逐级向上（git 风格），每一级先看运行时副本、再看模板：副本在就直接用（写回目标就是它）；
/// 只有模板就复制一份再改用副本——受管的模板永远只被读。到文件系统根为止，第一个命中的即用，不再向上。
fn project_config(env: &Env) -> Result<Option<PathBuf>, Unusable> {
    let Some(mut dir) = env.cwd.clone() else {
        return Ok(None);
    };
    loop {
        let runtime = dir.join(PROJECT_RUNTIME);
        if runtime.is_file() {
            return Ok(Some(runtime));
        }
        let template = dir.join(PROJECT_CONFIG);
        if template.is_file() {
            let copy = dir.join(PROJECT_RUNTIME);
            return make_runtime_copy(&template, &copy);
        }
        // 到根了：根的 parent 还是自己，pop 返回 false
        if !dir.pop() {
            return Ok(None);
        }
    }
}

/// 把模板复制成同目录的运行时副本。模板先过一遍解析与校验：不合法的模板直接报错，不留下坏副本。
/// 副本是模板的字节级复制（注释与排版原样），经 config_write 的原子写落盘。
fn make_runtime_copy(template: &Path, copy: &Path) -> Result<PathBuf, Unusable> {
    let bytes = std::fs::read(template).map_err(|error| Unusable {
        path: template.to_path_buf(),
        error: ConfigError {
            field: String::new(),
            message: format!("读取配置失败：{error}"),
        },
    })?;
    if let Err(error) = config::parse(&String::from_utf8_lossy(&bytes)) {
        return Err(Unusable {
            path: template.to_path_buf(),
            error,
        });
    }
    eprintln!(
        "resguard: 已从 {} 复制出运行时副本 {}（运行时修改只写副本；想用仓库默认值就删掉它）",
        template.display(),
        copy.display()
    );
    super::config_write::write_atomically(copy, &bytes).map_err(|error| Unusable {
        path: copy.to_path_buf(),
        error: ConfigError {
            field: String::new(),
            message: format!(
                "无法创建运行时副本 {}：{error}（目录只读？用 --config 指一份可写的配置，或把检出设为可写）",
                copy.display()
            ),
        },
    })?;
    Ok(copy.to_path_buf())
}
```

模块头文档注释同步（提及副本语义）。

- [ ] **Step 4: 跑绿**

```bash
cargo test -p resguard --lib
cargo test -p resguard --test zero_config
```

预期全绿（既有 8 条 config_file 单测与既有 zero_config 用例不受影响——显式 `--config` 不走项目级查找）。

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/daemon/config_file.rs crates/resguard/src/daemon/config_write.rs crates/resguard/tests/zero_config.rs
git commit -m "feat: 项目配置的运行时副本——首次使用自动复制并改用副本"
```

---

### Task 2: 条目 10——.gitignore 与 cli 文档

**Files:**
- Modify: `.gitignore`
- Modify: `crates/resguard/src/cli.rs:31`（`--config` 文档注释）

- [ ] **Step 1: 追加 .gitignore 条目**（配置文件，无测试；验证用 `tail`）

```bash
printf '\n# 项目配置的运行时副本（daemon 首次使用项目配置时自动生成）\n/conf/resguard.runtime.toml\n' >> .gitignore
tail -4 .gitignore
```

预期：末尾出现注释行与 `/conf/resguard.runtime.toml`。

- [ ] **Step 2: 更新 cli.rs 文档注释**

```rust
    /// 配置文件路径。不给则从 cwd 逐级向上找项目级配置：有 conf/resguard.runtime.toml（运行时副本）就用它，
    /// 否则遇 conf/resguard.toml 先复制出副本再改用副本；再找 ~/.config/resguard/config.toml、
    /// /etc/resguard/config.toml，都没有就用默认值
```

- [ ] **Step 3: 验证**

```bash
cargo build -p resguard
git status --short
```

预期：构建通过；`git status` 不出现 `conf/resguard.runtime.toml`。

- [ ] **Step 4: 提交**

```bash
git add .gitignore crates/resguard/src/cli.rs
git commit -m "chore: 忽略运行时副本并同步 daemon 的 --config 文档"
```

---

### Task 3: 条目 10——文档同步

**Files:**
- Modify: `README.md`（配置节查找顺序句）
- Modify: `docs/DEVELOPMENT.md`（零配置直启小节加一条；FAQ 补一句）
- Modify: `docs/superpowers/specs/2026-12-14-resguard-design.md`（§6 查找句与写回句）
- Modify: `docs/superpowers/specs/2026-12-17-dev-zero-config-design.md`（§「写回规则不变」段与 D5 行追记）
- Modify: `docs/architecture.md`（§5「零配置直启与目录自建」bullet）
- Modify: `docs/README.md`（导航两行 + 阅读顺序第 10 步）

- [ ] **Step 1: README 配置节**。查找顺序句改为：

```markdown
查找顺序：`--config PATH` → cwd 逐级向上找项目级配置：同目录已有 `conf/resguard.runtime.toml`（运行时副本）就直接用；遇到 `conf/resguard.toml`（仓库自带的开发默认配置，clone 即跑；`conf/resguard.example.toml` 是全字段中文注释模板，正式部署复制一份再改）时先复制出同目录副本再改用副本——运行时修改只写副本，受管的 `conf/resguard.toml` 永不被写（副本已加入 `.gitignore`；想用仓库默认值就删掉副本）→ `~/.config/resguard/config.toml`（或 `/etc/resguard/config.toml`，`--config` 覆盖）→ 内置默认值。`--config`、用户级与系统级配置仍直接读写原文件。`[store] path` 的相对路径相对「提供它的配置文件所在目录」解释。用户级配置的默认值：
```

- [ ] **Step 2: DEVELOPMENT.md**。「运行守护进程（零配置直启）」小节「配置逐级向上…」bullet 之后插入：

```markdown
- 首次使用项目级配置时，daemon 会把 `conf/resguard.toml` 复制为同目录的 `conf/resguard.runtime.toml`（已加入 `.gitignore`）并改用副本：运行时修改（面板 / CLI / API）只写副本，`git status` 保持干净。模板后来改了不会自动同步到副本；想用仓库默认值就删掉副本再启动。
```

FAQ「改了配置不生效」条目末尾追加一句：

```markdown
项目级场景还要注意：实际生效的是副本 `conf/resguard.runtime.toml`，改受管的 `conf/resguard.toml` 不会触发重载。
```

- [ ] **Step 3: 总览 §6**。查找句（132 行）改为：

```markdown
配置文件查找（2026-12-17 增量；副本语义见「运行时副本」规格增量）：`--config` → cwd 逐级向上找项目级配置：每一级先 `conf/resguard.runtime.toml`（运行时副本）后 `conf/resguard.toml`（仓库自带开发默认；还没有副本时先复制出副本再改用副本；root 实例跳过项目级查找）→ 用户级 `~/.config/resguard/config.toml`（或 `$XDG_CONFIG_HOME`）→ `/etc/resguard/config.toml` → 内置默认值；启动时 stderr 打印所用文件。完整示例见 README，`conf/resguard.example.toml` 为全字段注释模板。热重载通过 `SIGHUP` 或文件监听，非法配置保留旧值。
```

写回句（134 行）中「写回目标 = 启动时读到的那个文件（含项目级 `conf/resguard.toml`；开发期受版本控制的这份会被运行时修改写脏，属预期）。」改为：

```markdown
写回目标 = 启动时读到的那个文件。项目级配置是例外（2026-12-17 运行时副本规格增量）：受版本控制的 `conf/resguard.toml` 首次使用时被自动复制为同目录的 `conf/resguard.runtime.toml` 并改用副本，写回只落副本，受管文件永不被写。
```

（句首的 `PUT /api/control`、`PUT /api/http` 枚举留给 Task 10 一并加 `/api/memory`，避免同句两次编辑。）

- [ ] **Step 4: 零配置直启规格追记**。「写回规则不变」段（50 行）末尾追加：

```markdown
**2026-12-17 追记**：自「运行时副本」规格增量起，项目配置改为「首次使用复制出 `conf/resguard.runtime.toml` 副本、写回只落副本」，受管文件不再被写脏——本段与 D5 的原口径已被取代。
```

D5 表行改为：

```markdown
| D5 | 写回目标 = 启动读到的文件（含项目配置，开发期 `conf/resguard.toml` 会变脏）。**2026-12-17 追记：已被「运行时副本」规格增量取代——写回只落副本，受管文件永不被写** | 是（规则不变，文档说明） | 项目配置拒绝写回（新政策） |
```

- [ ] **Step 5: architecture.md §5 bullet** 追加一句：

```markdown
项目级配置首次使用时自动复制出同目录的 `conf/resguard.runtime.toml`（git 忽略）并改用副本，运行时修改只写副本，受管的 `conf/resguard.toml` 永不被写。
```

- [ ] **Step 6: docs/README.md**。导航表在「开发环境零配置直启」两行之后插入：

```markdown
| [运行时副本与内存目标规格增量](superpowers/specs/2026-12-17-runtime-copy-and-memory-target-design.md) | 项目配置的运行时副本（`conf/resguard.runtime.toml`，受管文件永不被写）、内存目标运行时修改（API/CLI/TUI/网页四端） | 待复核放行（2026-12-17） |
| [运行时副本与内存目标实现计划](superpowers/plans/2026-12-17-runtime-copy-and-memory-target.md) | 条目 10（配置查找与副本）+ 条目 11（proto → settings → core → CLI → TUI → 网页）的任务拆分，每任务失败测试与验收标准，10 个任务 | 待复核放行（2026-12-17） |
```

阅读顺序追加：

```markdown
10. [运行时副本与内存目标规格增量](superpowers/specs/2026-12-17-runtime-copy-and-memory-target-design.md) 与 [实现计划](superpowers/plans/2026-12-17-runtime-copy-and-memory-target.md) —— 本轮新增范围（条目 10/11，2026-12-17 文档先行）。
```

- [ ] **Step 7: 文档检查**

```bash
python3 -I "$HOME/Library/Application Support/orca/chat-scratch/b4f6db964ad3a9006d2cc36ee2befd26/resguard-doc-work/scripts/check_links.py" docs
git diff --check
rg -n "/U[s]ers/|langkye/\.claude" README.md docs/DEVELOPMENT.md docs/superpowers/specs/2026-12-14-resguard-design.md docs/superpowers/specs/2026-12-17-dev-zero-config-design.md docs/superpowers/specs/2026-12-17-runtime-copy-and-memory-target-design.md docs/architecture.md docs/README.md docs/superpowers/plans/2026-12-17-runtime-copy-and-memory-target.md
```

预期：链接全过；无空白错误；敏感扫描无命中。

- [ ] **Step 8: 提交**

```bash
git add README.md docs/DEVELOPMENT.md docs/superpowers/specs/2026-12-14-resguard-design.md docs/superpowers/specs/2026-12-17-dev-zero-config-design.md docs/architecture.md docs/README.md
git commit -m "docs: 运行时副本同步（README/DEVELOPMENT/总览/零配置增量/架构/导航）"
```

---

### Task 4: 条目 11——`MemoryPatch.target_percent`

**Files:**
- Modify: `crates/resguard-api/src/proto.rs`
- Modify（连带编译修正，无行为变化）：`crates/resguard/src/commands/mod.rs`、`crates/resguard/src/tui/run.rs`、`crates/resguard/src/client.rs`、`crates/resguard/src/daemon/{settings,core}.rs` 各测试里的 `MemoryPatch { … }` 字面量
- 先跑 `rg -n "MemoryPatch \{" crates` 找全所有字面量（截至计划时共 9 处），每处补 `target_percent: Patch::Keep,`

- [ ] **Step 1: 写失败测试**（`proto.rs` tests，两条既有测试扩展、一条新增）

```rust
    #[test]
    fn a_memory_patch_keeps_what_it_does_not_set() {
        let patch: MemoryPatch = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Keep);
        assert_eq!(patch.target_percent, Patch::Keep);
        let patch: MemoryPatch = serde_json::from_str(r#"{"enabled":false}"#).unwrap();
        assert_eq!(patch.enabled, Patch::Set(Some(false)));
        assert_eq!(patch.target_percent, Patch::Keep);
        let patch: MemoryPatch = serde_json::from_str(r#"{"target_percent":45}"#).unwrap();
        assert_eq!(patch.target_percent, Patch::Set(Some(45.0)));
        assert_eq!(patch.enabled, Patch::Keep);
        let patch: MemoryPatch = serde_json::from_str(r#"{"target_percent":null}"#).unwrap();
        assert_eq!(patch.target_percent, Patch::Set(None));
    }

    #[test]
    fn a_memory_patch_rejects_unknown_fields_and_wrong_types() {
        assert!(serde_json::from_str::<MemoryPatch>(r#"{"enabled":false,"extra":1}"#).is_err());
        assert!(serde_json::from_str::<MemoryPatch>(r#"{"enabled":"off"}"#).is_err());
        assert!(serde_json::from_str::<MemoryPatch>(r#"{"target_percent":"45"}"#).is_err());
    }

    #[test]
    fn a_memory_patch_serializes_only_the_fields_it_sets() {
        let json = serde_json::to_value(MemoryPatch {
            enabled: Patch::Set(Some(true)),
            target_percent: Patch::Keep,
        })
        .unwrap();
        assert_eq!(json, serde_json::json!({ "enabled": true }));
        let json = serde_json::to_value(MemoryPatch {
            enabled: Patch::Keep,
            target_percent: Patch::Set(Some(45.0)),
        })
        .unwrap();
        assert_eq!(json, serde_json::json!({ "target_percent": 45.0 }));
        assert_eq!(
            serde_json::to_value(MemoryPatch::default()).unwrap(),
            serde_json::json!({})
        );
    }
```

- [ ] **Step 2: 跑红**

```bash
cargo test -p resguard-api --lib
```

预期红：编译错误（`MemoryPatch` 无 `target_percent` 字段，E0560/E0609）——新字段的既定红形态。

- [ ] **Step 3: 最小实现**

`MemoryPatch` 与其 `Serialize`（文档注释同步）：

```rust
/// `PUT /api/memory` 的请求体：`{"enabled":false}`、`{"target_percent":45}`。字段可省略；
/// `null` 表示放弃这个字段上写回配置文件失败的修改。与 `ControlPatch` 同构（2026-12-17 起开放内存目标）。
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryPatch {
    #[serde(default, deserialize_with = "patch_field")]
    pub enabled: Patch<bool>,
    #[serde(default, deserialize_with = "patch_field")]
    pub target_percent: Patch<f32>,
}

impl Serialize for MemoryPatch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fields = serializer.serialize_map(None)?;
        serialize_field(&mut fields, "enabled", self.enabled)?;
        serialize_field(&mut fields, "target_percent", self.target_percent)?;
        fields.end()
    }
}
```

再按 Step 1 前的 `rg` 结果给全部 `MemoryPatch { … }` 字面量补 `target_percent: Patch::Keep,`（`commands/mod.rs`、`tui/run.rs` 的 `send`、`client.rs` 测试、`settings.rs` 与 `core.rs` 测试）。

- [ ] **Step 4: 跑绿**

```bash
cargo test --workspace
```

预期全绿（连带修正只让既有字面量补全字段，行为不变）。

- [ ] **Step 5: 提交**

```bash
git add crates/resguard-api/src/proto.rs crates/resguard/src/commands/mod.rs crates/resguard/src/tui/run.rs crates/resguard/src/client.rs crates/resguard/src/daemon/settings.rs crates/resguard/src/daemon/core.rs
git commit -m "feat: MemoryPatch 开放 target_percent"
```

---

### Task 5: 条目 11——settings 的校验与写回

**Files:**
- Modify: `crates/resguard/src/daemon/settings.rs`
- Modify: `crates/resguard/src/daemon/core.rs`（一行：`self.settings.set_memory(patch)` → `.map_err(config_error)?`，保持可编译；400 的行为测试在 Task 6）

- [ ] **Step 1: 写失败测试**（`settings.rs` tests；两条既有守卫测试如实记录：`a_memory_target_equal…` 与「重载让位」在实现前后都可能成立）

```rust
    #[test]
    fn a_memory_target_is_written_to_the_file_keeping_comments_and_a_reload_picks_it_up() {
        let (_dir, mut settings) = on_disk(CONFIG_M);
        let written = settings
            .set_memory(&MemoryPatch {
                enabled: Patch::Keep,
                target_percent: Patch::Set(Some(45.0)),
            })
            .unwrap();
        let expected = "# ResGuard 配置\n\n[control]\ntarget_cpu = 30.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\ntarget_percent = 45.0\n";
        assert_eq!(read(&settings), expected, "缺的键接在 [memory] 表末尾，注释与排版原样");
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
        assert_eq!(read(&settings), CONFIG_M);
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
        assert_eq!(read(&settings), CONFIG_M, "被拒的请求不碰文件");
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
        assert_eq!(settings.memory().target_percent, 40.0, "显式放弃：回到文件值");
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
        let untouched = "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\ntarget_percent = 40.0\n";
        settings.reload(config::parse(untouched).unwrap());
        assert_eq!(
            settings.memory().target_percent,
            45.0,
            "文件没动 target_percent：保留"
        );
        let touched = "# ResGuard 配置\n\n[control]\ntarget_cpu = 45.0\n\n[api]\nhttp_enabled = true\n\n[memory]\nenabled = true\ntarget_percent = 50.0\n";
        settings.reload(config::parse(touched).unwrap());
        assert_eq!(
            settings.memory().target_percent,
            50.0,
            "文件改了 target_percent：让位，以文件的新值为准"
        );
    }
```

同时把既有调用 `set_memory` 的测试（`a_memory_switch_is_written…`、`a_memory_switch_equal…`、`a_failed_memory_write_stays_in_memory…`、`a_reload_that_touches_memory_enabled…`）改为 `.unwrap()` 接 `WriteBack`（Task 4 已给字面量补字段）。

- [ ] **Step 2: 跑红**

```bash
cargo test -p resguard --lib daemon::settings
```

预期红：`a_memory_target_is_written…`（文件没写进 `target_percent`）、`an_out_of_range_memory_target_is_rejected…`（现在不校验，返回的是 `Saved` 而非 `Err`）、`a_failed_memory_target_write_stays_in_memory…`（生效值仍是 40）。两条守卫测试可能直接绿，如实记录。

- [ ] **Step 3: 最小实现**

`Overrides` 加字段、`after_reload`、`memory()`、`set_memory` 对称化、`candidate` 泛化、`write_all` 扩键（`use` 增加 `MemorySection`）：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Overrides {
    pub enabled: Option<Pending<bool>>,
    pub target_cpu: Option<Pending<f32>>,
    pub http_enabled: Option<Pending<bool>>,
    pub memory_enabled: Option<Pending<bool>>,
    pub memory_target_percent: Option<Pending<f32>>,
}
```

```rust
    fn after_reload(self, config: &Config) -> Self {
        Self {
            enabled: keeps(self.enabled, config.control.enabled),
            target_cpu: keeps(self.target_cpu, config.control.target_cpu),
            http_enabled: keeps(self.http_enabled, config.api.http_enabled),
            memory_enabled: keeps(self.memory_enabled, config.memory.enabled),
            memory_target_percent: keeps(
                self.memory_target_percent,
                config.memory.target_percent,
            ),
        }
    }
```

```rust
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
```

```rust
    /// `PUT /api/memory`：与 `set_control` 同构——先按配置文件的规则校验（1–99，且
    /// `target_percent + safety_floor_percent + 余量 ≤ 100`），过了才动内存与文件。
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
```

```rust
    /// 生效值（含这次请求）叠到配置上，只用来跑校验。
    fn candidate(&self, pending: Overrides) -> Config {
        Config {
            control: ControlSection {
                enabled: pending.enabled.map_or(self.config.control.enabled, |p| p.value),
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
```

`set_control` 相应改为：

```rust
    pub fn set_control(&mut self, patch: &ControlPatch) -> Result<WriteBack, ConfigError> {
        let file = &self.config.control;
        let enabled = settle(patch.enabled, self.pending.enabled, file.enabled);
        let target_cpu = settle(patch.target_cpu, self.pending.target_cpu, file.target_cpu);
        config::validate(&self.candidate(Overrides {
            enabled,
            target_cpu,
            ..self.pending
        }))?;
        self.pending.enabled = enabled;
        self.pending.target_cpu = target_cpu;
        Ok(self.persist())
    }
```

`write_all` 追加：

```rust
    if let Some(Pending { value: new, .. }) = pending.memory_target_percent {
        put(doc, "memory", "target_percent", value(f64_for_toml(new)));
    }
```

`core.rs` 的 `set_memory` 首行改为 `let written = self.settings.set_memory(patch).map_err(config_error)?;`。

- [ ] **Step 4: 跑绿**

```bash
cargo test --workspace
```

预期全绿（既有 CPU 校验/写回测试不动）。

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/daemon/settings.rs crates/resguard/src/daemon/core.rs
git commit -m "feat: 内存目标的运行时校验与写回（与 CPU 目标对称）"
```

---

### Task 6: 条目 11——core 的 400 与事件文案

**Files:**
- Modify: `crates/resguard/src/daemon/core.rs`（`set_memory` 事件文案 + 文档注释）

- [ ] **Step 1: 写失败测试**（`core.rs` tests；`an_out_of_range…` 的 400 行为随 Task 5 的 `map_err` 已落地，此条是回归守卫，红来自事件文案断言）

```rust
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
                && e.message.contains("内存控制更新：enabled = true，target_percent = 50.0")),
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
```

并把既有 `the_memory_switch_is_written_back_and_announced` 的断言 `contains("内存开关：关")` 改为 `contains("内存控制更新：enabled = false")`。

- [ ] **Step 2: 跑红**

```bash
cargo test -p resguard --lib daemon::core
```

预期红：`a_new_memory_target_is_written_back_and_announced`（事件文案还是「内存开关：开」）；`an_out_of_range…` 可能直接绿（回归守卫，如实记录）。

- [ ] **Step 3: 最小实现**（`core.rs` `set_memory`）

```rust
    /// `PUT /api/memory`（总览 §4）：与 `control` 同一条路——先写回配置文件再走一次重载；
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
```

- [ ] **Step 4: 跑绿**

```bash
cargo test -p resguard --lib
```

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/daemon/core.rs
git commit -m "feat: 内存目标命令的 400 校验与对称事件文案"
```

---

### Task 7: 条目 11——CLI `memory target`

**Files:**
- Modify: `crates/resguard/src/cli.rs`
- Modify: `crates/resguard/src/main.rs`（`Command::Memory` 分派行）
- Modify: `crates/resguard/src/commands/mod.rs`
- Modify: `crates/resguard/src/commands/text.rs`

- [ ] **Step 1: 写失败测试**

`cli.rs` tests（替换既有 `memory_subcommand_parses_on_and_off`）：

```rust
    #[test]
    fn memory_subcommand_parses_on_off_and_target() {
        let cli = Cli::try_parse_from(["resguard", "memory", "on"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Memory {
                action: MemoryAction::On
            }
        ));
        let cli = Cli::try_parse_from(["resguard", "memory", "off"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Memory {
                action: MemoryAction::Off
            }
        ));
        let cli = Cli::try_parse_from(["resguard", "memory", "target", "45"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Memory {
                action: MemoryAction::Target { percent } if percent == 45.0
            }
        ));
        // 缺参数：解析失败
        assert!(Cli::try_parse_from(["resguard", "memory", "target"]).is_err());
    }
```

`text.rs` tests 追加：

```rust
    #[test]
    fn memory_target_text_reports_the_new_target() {
        let view = MemoryView {
            enabled: true,
            target_percent: 45.0,
            deadband_percent: 3.0,
            ..Default::default()
        };
        assert_eq!(memory_target_text(&view), "内存目标已改为 45.0%，死区 3.0%");
        assert_eq!(
            memory_target_text(&MemoryView {
                enabled: false,
                ..view
            }),
            "内存目标已改为 45.0%（内存控制当前关闭，开启后生效）"
        );
    }
```

- [ ] **Step 2: 跑红**

```bash
cargo test -p resguard --lib cli::tests commands::text
```

预期红：编译错误（`MemoryAction`、`memory_target_text` 尚不存在）——新类型/新函数的既定红形态。

- [ ] **Step 3: 最小实现**

`cli.rs`：

```rust
/// `resguard memory` 的动作：开关，或改目标。
#[derive(Clone, Copy, Debug, PartialEq, clap::Subcommand)]
pub enum MemoryAction {
    /// 开启内存维持
    On,
    /// 关闭内存维持
    Off,
    /// 改内存目标（占总内存的百分比；越界由守护进程按配置校验拒绝）
    Target {
        /// 目标百分比
        #[arg(value_name = "PERCENT")]
        percent: f32,
    },
}
```

`Command::Memory` 改为：

```rust
    /// 开关内存维持或改内存目标
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
```

`main.rs` 分派：`Command::Memory { action } => commands::memory(action, xdg_runtime_dir.as_deref()),`

`commands/mod.rs`（`use crate::cli::{MemoryAction, Switch};`，text 导入加 `memory_target_text`）：

```rust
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
```

`text.rs`（`memory_text` 之后追加）：

```rust
/// `resguard memory target` 的结果：目标改到多少；开关关着时注明开启后才生效。
pub fn memory_target_text(view: &MemoryView) -> String {
    if view.enabled {
        return format!(
            "内存目标已改为 {:.1}%，死区 {:.1}%",
            view.target_percent, view.deadband_percent
        );
    }
    format!(
        "内存目标已改为 {:.1}%（内存控制当前关闭，开启后生效）",
        view.target_percent
    )
}
```

- [ ] **Step 4: 跑绿**

```bash
cargo test --workspace
```

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/cli.rs crates/resguard/src/main.rs crates/resguard/src/commands/mod.rs crates/resguard/src/commands/text.rs
git commit -m "feat: resguard memory target 设置内存目标"
```

---

### Task 8: 条目 11——TUI `←/→` 步进

**Files:**
- Modify: `crates/resguard/src/tui/console.rs`
- Modify: `crates/resguard/src/tui/model.rs`
- Modify: `crates/resguard/src/tui/run.rs`
- Modify: `crates/resguard/src/tui/view.rs`

- [ ] **Step 1: 写失败测试**

`console.rs` tests 的 `the_documented_keys_are_recognized` 追加：

```rust
        assert_eq!(
            key_of(press(KeyCode::Right, KeyModifiers::NONE)),
            Some(Key::MemoryUp)
        );
        assert_eq!(
            key_of(press(KeyCode::Left, KeyModifiers::NONE)),
            Some(Key::MemoryDown)
        );
```

`model.rs` tests 追加：

```rust
    /// 守护进程说：内存开着，目标 `target_percent`%。
    fn at_memory(target_percent: f32) -> Model {
        Model::new().with_status(
            StatusResponse {
                memory: MemoryView {
                    enabled: true,
                    target_percent,
                    ..Default::default()
                },
                ..Default::default()
            },
            NOW_MS,
        )
    }

    #[test]
    fn right_and_left_nudge_the_memory_target_and_stop_at_the_ends() {
        let (next, request) = at_memory(40.0).on_key(Key::MemoryUp, NOW_MS);
        assert_eq!(request, Some(Request::SetMemoryTarget(41.0)));
        assert_eq!(
            next.status.as_ref().unwrap().memory.target_percent,
            40.0,
            "应答回来之前，界面上的数字不动"
        );
        assert_eq!(
            at_memory(40.0).on_key(Key::MemoryDown, NOW_MS).1,
            Some(Request::SetMemoryTarget(39.0))
        );
        assert_eq!(at_memory(99.0).on_key(Key::MemoryUp, NOW_MS).1, None, "上限");
        assert_eq!(at_memory(1.0).on_key(Key::MemoryDown, NOW_MS).1, None, "下限");
    }

    #[test]
    fn memory_keys_before_the_first_status_only_produce_a_notice() {
        let (next, request) = Model::new().on_key(Key::MemoryUp, NOW_MS);
        assert_eq!(request, None);
        assert_eq!(
            next.notice.as_ref().unwrap().text,
            "还没有拿到守护进程的状态，稍等一下再按键。"
        );
    }
```

`run.rs` tests：`FakeDaemon::online()` 的 status 补 `memory: MemoryView { enabled: true, target_percent: 40.0, ..Default::default() }`；`FakeDaemon::set_memory` 改为按补丁回显：

```rust
        fn set_memory(&self, patch: &MemoryPatch) -> Result<MemoryView, ClientError> {
            self.requests.borrow_mut().push(format!(
                "PUT /api/memory {}",
                serde_json::to_string(patch).unwrap()
            ));
            Ok(MemoryView {
                enabled: patch
                    .enabled
                    .applied(Some(self.status.memory.enabled))
                    .unwrap(),
                target_percent: patch
                    .target_percent
                    .applied(Some(self.status.memory.target_percent))
                    .unwrap(),
                ..Default::default()
            })
        }
```

追加测试：

```rust
    #[test]
    fn right_and_left_put_the_memory_target_patch() {
        let daemon = FakeDaemon::online();
        let (_, console) = play(&daemon, &[Key::MemoryUp, Key::MemoryDown]);
        let puts: Vec<String> = daemon
            .requests()
            .into_iter()
            .filter(|request| request.starts_with("PUT"))
            .collect();
        assert_eq!(
            puts,
            [
                "PUT /api/memory {\"target_percent\":41.0}",
                "PUT /api/memory {\"target_percent\":40.0}"
            ]
        );
        // 应答写回了状态：目标先到 41 再回 40
        let shown: Vec<f32> = console
            .frames
            .iter()
            .map(|frame| frame.status.as_ref().unwrap().memory.target_percent)
            .collect();
        assert_eq!(shown, [40.0, 41.0, 40.0]);
    }
```

`view.rs` tests：`the_settings_view_shows_live_values_and_the_dash_view_is_unchanged` 的片段 `"目标 40.0%（只读，改目标请编辑配置文件）"` 改为 `"目标 40.0%（死区 3.0%）"`，并在片段列表加 `"m 启停    ←/→ 目标"`。

- [ ] **Step 2: 跑红**

```bash
cargo test -p resguard --lib tui
```

预期红：编译错误（`Key::MemoryUp`、`Key::MemoryDown`、`Request::SetMemoryTarget` 尚不存在）+ `view.rs` 断言失败——既定红形态。

- [ ] **Step 3: 最小实现**

`model.rs`：`Key` 加两个变体（文档注释「`→`：内存目标调高一个百分点」「`←`：内存目标调低一个百分点」），`Request` 加 `/// 内存目标改为该百分比` `SetMemoryTarget(f32),`；`on_key` 加 `Key::MemoryUp | Key::MemoryDown => self.memory_request(key, now_ms),`；`nudge` 泛化为共用助手并新增 `memory_request`：

```rust
/// 目标挪 `delta` 个百分点，夹在 `range` 之内；已经到边上时没有可发的值。
fn nudged(target: f32, delta: f32, range: (f32, f32)) -> Option<f32> {
    let value = (target + delta).clamp(range.0, range.1);
    (value != target).then_some(value)
}
```

`control_request` 里改为 `Key::Up => nudged(control.target_cpu, 1.0, limits::TARGET_CPU).map(Request::SetTarget),`（`Down` 同理），`memory_request`：

```rust
    /// 内存目标键：按守护进程上一次给的值算出要发的请求。
    fn memory_request(self, key: Key, now_ms: i64) -> (Self, Option<Request>) {
        let Some(memory) = self.status.as_ref().map(|status| &status.memory) else {
            return (
                self.noted("还没有拿到守护进程的状态，稍等一下再按键。", now_ms),
                None,
            );
        };
        let request = match key {
            Key::MemoryUp => {
                nudged(memory.target_percent, 1.0, limits::TARGET_PERCENT)
                    .map(Request::SetMemoryTarget)
            }
            Key::MemoryDown => {
                nudged(memory.target_percent, -1.0, limits::TARGET_PERCENT)
                    .map(Request::SetMemoryTarget)
            }
            _ => None,
        };
        (self, request)
    }
```

（原 `nudge` 删除；三处「还没有拿到守护进程的状态」提示如出现第四处重复可顺手抽 `waiting_for_status` 助手，不强求。）

`console.rs` `key_of` 追加：

```rust
        KeyCode::Left => Some(Key::MemoryDown),
        KeyCode::Right => Some(Key::MemoryUp),
```

`run.rs` `send`：`Request::SetMemoryEnabled(_)` 与新增 `Request::SetMemoryTarget(_)` 两臂共用一个 `send_memory`：

```rust
    fn send_memory(&mut self, patch: MemoryPatch, now_ms: i64) {
        let model = std::mem::take(&mut self.model);
        self.model = match self.api.set_memory(&patch) {
            Ok(view) => model.apply_memory(view),
            Err(error) => model.failed("内存请求", &error, now_ms),
        };
    }
```

```rust
            Request::SetMemoryEnabled(enabled) => self.send_memory(
                MemoryPatch {
                    enabled: Patch::Set(Some(enabled)),
                    target_percent: Patch::Keep,
                },
                now_ms,
            ),
            Request::SetMemoryTarget(target_percent) => self.send_memory(
                MemoryPatch {
                    enabled: Patch::Keep,
                    target_percent: Patch::Set(Some(target_percent)),
                },
                now_ms,
            ),
```

`view.rs` `memory_group`：

```rust
fn memory_group(model: &Model) -> Paragraph<'static> {
    let (state, detail) = match model.status.as_ref().map(|status| &status.memory) {
        Some(memory) => (
            if memory.enabled { "开启" } else { "关闭" },
            format!(
                "目标 {}%（死区 {}%）",
                pct(memory.target_percent),
                pct(memory.deadband_percent)
            ),
        ),
        None => ("—", "目标 —".to_owned()),
    };
    settings_group("内存控制", state, &detail, "m 启停    ←/→ 目标")
}
```

（全局 `keys_line` 不改——80 列防截断，规格 §11 已裁定。）

- [ ] **Step 4: 跑绿**

```bash
cargo test -p resguard --lib
```

- [ ] **Step 5: 提交**

```bash
git add crates/resguard/src/tui/console.rs crates/resguard/src/tui/model.rs crates/resguard/src/tui/run.rs crates/resguard/src/tui/view.rs
git commit -m "feat: TUI 设置视图内存目标步进（←/→）"
```

---

### Task 9: 条目 11——网页步进

**Files:**
- Modify: `web/index.html`（内存组）
- Modify: `web/app.mjs`（`renderMemory`/`sendMemory`/`nudgeMemory`/`bind`）
- Modify: `web/api.mjs`（`setMemory` 注释）
- Modify: `web/view.mjs`（`memoryControlText`）
- Test: `web/test/api.test.mjs`、`web/test/view.test.mjs`、`web/test/page.test.mjs`

- [ ] **Step 1: 写失败测试**

`web/test/api.test.mjs` 的 `setMemory` 用例后追加：

```js
test("setMemory can patch the target_percent", async () => {
  const calls = stubFetch(() => jsonResponse(200, {}));
  await setMemory({ target_percent: 45 });
  assert.deepEqual(JSON.parse(calls.at(-1).init.body), { target_percent: 45 });
});
```

`web/test/view.test.mjs` 的 `memory and http control lines…` 用例改为：

```js
test("memory and http control lines describe the reported state", () => {
  const memoryLine = memoryControlText({ enabled: true, target_percent: 40.0 });
  assert.match(memoryLine, /开启/);
  assert.match(memoryLine, /40/);
  assert.doesNotMatch(memoryLine, /只读/, "目标开放修改后不再有只读措辞");
  assert.match(memoryControlText({ enabled: false, target_percent: 40.0 }), /关闭/);
  assert.match(httpControlText({ enabled: true, listen: "127.0.0.1:7788" }), /开启/);
  assert.match(httpControlText({ enabled: true, listen: "127.0.0.1:7788" }), /127\.0\.0\.1:7788/);
  assert.match(httpControlText({ enabled: false, listen: "127.0.0.1:7788" }), /关闭/);
});
```

`web/test/page.test.mjs` 的 settings id 清单加三项：

```js
    "memory-target",
    "memory-target-down",
    "memory-target-up",
```

- [ ] **Step 2: 跑红**

```bash
node --test "web/test/*.test.mjs"
```

预期红：`view.test.mjs`（`doesNotMatch /只读/` 失败）、`page.test.mjs`（页面里没有新 id）。

- [ ] **Step 3: 最小实现**

`web/index.html` 内存组整段替换：

```html
      <section class="panel" aria-labelledby="memory-group-title">
        <h2 id="memory-group-title">内存控制</h2>
        <div class="controls">
          <button id="memory-toggle" type="button" disabled>开启内存维持</button>
          <span class="stepper" role="group" aria-label="目标内存">
            <button id="memory-target-down" type="button" aria-label="内存目标调低一个百分点" disabled>−</button>
            <span id="memory-target" class="stepper-value">目标 —</span>
            <button id="memory-target-up" type="button" aria-label="内存目标调高一个百分点" disabled>+</button>
          </span>
          <span id="memory-state" class="control-state">—</span>
        </div>
      </section>
```

`web/api.mjs` `setMemory` 注释改为 `@param {{ enabled?: boolean, target_percent?: number }} patch`。

`web/view.mjs` `memoryControlText`：

```js
/** 设置视图内存组的一句话：开关与目标。与 TUI 设置视图同一口径。 */
export function memoryControlText(memory) {
  return memory.enabled
    ? `内存控制已开启，目标 ${memory.target_percent.toFixed(1)}%`
    : "内存控制已关闭";
}
```

`web/app.mjs`：`renderMemory`、`toggleMemory` 改走统一的 `sendMemory`，新增 `nudgeMemory`，`bind` 接两个新按钮（`nextTarget` 已在导入清单里）：

```js
/** 设置视图的内存组：按钮换文案，目标步进与状态行一并刷新。 */
function renderMemory(memory) {
  byId("memory-toggle").disabled = !memory;
  byId("memory-toggle").textContent = memory?.enabled ? "关闭内存维持" : "开启内存维持";
  byId("memory-target").textContent = memory
    ? `目标 ${formatPercent(memory.target_percent)}`
    : "目标 —";
  byId("memory-target-down").disabled = !memory || nextTarget(memory.target_percent, -1) === null;
  byId("memory-target-up").disabled = !memory || nextTarget(memory.target_percent, 1) === null;
  byId("memory-state").textContent = memory ? memoryControlText(memory) : "—";
}

/** 内存开关与目标共用：应答换掉状态里的内存段（TUI 相同）。 */
async function sendMemory(patch) {
  try {
    const memory = await setMemory(patch);
    if (!state.status) return;
    set({ status: { ...state.status, memory } });
    dismissNotice();
    renderStatus();
  } catch (error) {
    fail("内存请求", error);
  }
}

function toggleMemory() {
  const memory = state.status?.memory;
  if (memory) return sendMemory({ enabled: !memory.enabled });
}

function nudgeMemory(step) {
  const target = state.status && nextTarget(state.status.memory.target_percent, step);
  if (target != null) return sendMemory({ target_percent: target });
}
```

`bind()` 追加：

```js
  byId("memory-target-up").addEventListener("click", () => nudgeMemory(1));
  byId("memory-target-down").addEventListener("click", () => nudgeMemory(-1));
```

- [ ] **Step 4: 跑绿**

```bash
node --test "web/test/*.test.mjs"
```

- [ ] **Step 5: 提交**

```bash
git add web/index.html web/app.mjs web/api.mjs web/view.mjs web/test/api.test.mjs web/test/view.test.mjs web/test/page.test.mjs
git commit -m "feat: 网页内存目标步进"
```

---

### Task 10: 条目 11——文档同步与收尾门

**Files:**
- Modify: `docs/superpowers/specs/2026-12-14-resguard-design.md`（§5.2 写回句与 API 表、§5.3 快捷键、§9 Phase 2 行）
- Modify: `docs/superpowers/specs/2026-12-17-memory-switch-and-views-design.md`（§8 裁定 ① 追记）
- Modify: `docs/architecture.md`（§6 API 表 `/api/memory` 行）
- Modify: `docs/DEVELOPMENT.md`（API 示例加一条）
- Modify: `README.md`（命令表）

- [ ] **Step 1: 总览 §5.2 / §5.3 / §9**

写回句（134 行）枚举 `PUT /api/control`、`PUT /api/http` 后补 `、PUT /api/memory`；120 行「`PUT /api/control` 与 `PUT /api/http` 的运行时修改…」同样补。API 表行：

```markdown
| PUT | `/api/memory` | 开关与内存目标 `{"enabled":true}`、`{"target_percent":45}` |
```

§5.3 快捷键句（124 行）`+/- 调目标` 后补 `、←/→ 调内存目标`。§9 Phase 2 行中「内存目标运行时修改——网页与 TUI 步进、floor/headroom 联动语义、`MemoryView` overridden 徽标对齐（2026-12-17 裁定：随内存开关轮推迟至此，`MemoryView.overridden` 不单列、并入本条）」改为「内存目标运行时修改已于 2026-12-17 提前实现（API/CLI/TUI/网页四端，见「运行时副本与内存目标」规格增量）；本条余下部分——floor/headroom 联动置灰与 `MemoryView` overridden 徽标对齐——仍留 Phase 2」。

- [ ] **Step 2: 内存开关规格 §8 追记**（§2.6 的「已裁定：推迟 Phase 2」句后）

```markdown
**2026-12-17 追记**：已提前实现（API/网页/CLI/TUI 四端），见 [运行时副本与内存目标规格增量](2026-12-17-runtime-copy-and-memory-target-design.md)。
```

- [ ] **Step 3: architecture.md §6 API 行**

```markdown
| PUT | `/api/memory` | 开关与内存目标 `{"enabled":true,"target_percent":45}` |
```

- [ ] **Step 4: DEVELOPMENT.md API 示例**（「开关内存维持」curl 之后加一条）

```bash
# 改内存目标（PUT；按配置校验，越界回 400 并带字段与原因）
curl --silent -X PUT --unix-socket "$SOCK" http://localhost/api/memory \
  -H 'Content-Type: application/json' -d '{"target_percent": 45}'
```

- [ ] **Step 5: README 命令表**

```text
resguard memory on|off|target PERCENT # 开关内存维持或改内存目标
```

- [ ] **Step 6: 文档检查**（同 Task 3 Step 7：check_links.py、`git diff --check`、敏感扫描）

- [ ] **Step 7: 整轮收尾门**

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node --test "web/test/*.test.mjs"
cargo llvm-cov --workspace --fail-under-lines 80
```

全绿后 `git push -u origin macmini/runtime-copy-and-memory-target`，按 headSha 挑 CI run 后台 `gh run watch <id> --exit-status`，五作业全绿后停轮报告。

- [ ] **Step 8: 提交**

```bash
git add docs/superpowers/specs/2026-12-14-resguard-design.md docs/superpowers/specs/2026-12-17-memory-switch-and-views-design.md docs/architecture.md docs/DEVELOPMENT.md README.md
git commit -m "docs: 内存目标运行时修改同步（总览/内存开关增量/架构/开发/README）"
```

---

## 收尾门（整轮）

1. `cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace` 全绿。
2. `node --test "web/test/*.test.mjs"` 全绿。
3. `cargo llvm-cov --workspace --fail-under-lines 80`：**Lines ≥ 80%**（读 TOTAL 行的 Lines 列）。
4. 推送分支；按 `gh run list --branch macmini/runtime-copy-and-memory-target --json databaseId,headSha` 匹配本分支头提交的 run；`gh run watch <id> --exit-status` 后台等待；build / test / coverage / lint / e2e 五作业全绿。
5. 停轮报告：任务清单、提交号、红绿记录（含「守卫测试直接绿」的如实记录）、覆盖率 Lines 数值、CI 链接；**规格 D1–D10 若有与推荐不同的裁定，等用户答复后再动对应任务**。

## 自检清单

- [ ] 受管 `conf/resguard.toml` 在全部测试与实现路径中只被读，从不被写。
- [ ] 副本语义三条边界齐测：生成（含先校验后复制）、优先（副本 > 同目录模板）、失败（拒启 + 明确原因）。
- [ ] `MemoryPatch` 只序列化已设字段；`null` 语义回归测试仍在。
- [ ] 越界目标的 400 文案与配置文件同源（来自 `config::validate`）。
- [ ] 四端各自的越界路径都有测试（API 400、CLI stderr+退出码 1、TUI 提示行、网页提示行）。
- [ ] 事件文案变更的既有断言全部更新并如实记录。
- [ ] `keys_line` 未被改动（80 列）；内存键位只在设置视图组提示。
- [ ] 文档零敏感串、链接全通；docs/README 导航与阅读顺序更新。
