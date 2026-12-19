# 贡献指南

感谢你愿意为 ResGuard 出力。动手前请先读一遍 [README](README.md) 与[架构说明](docs/architecture.md)，特别是「不做什么」：只管自己的进程、不碰别人的资源，这是本项目最重要的边界，不接受削弱它的改动。

## 开发环境

- Rust stable 工具链（rustup 安装即可）
- 交叉编译需要 zig + cargo-zigbuild（只在验证 musl 目标时用）
- 网页面板是纯静态 HTML + 原生 ES 模块，不需要 Node 构建；跑网页测试需要 Node 20+

克隆后零配置直启：

```bash
cargo run -p resguard -- daemon    # 用仓库自带的开发默认配置，只采样不拉负载
```

详细的环境说明、运行方式与常见问题见[开发指南](docs/DEVELOPMENT.md)。

## 提交前检查

全部通过再提 PR：

```bash
cargo fmt --check                                   # 格式干净
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                              # Rust 单元与集成测试
node --test web/test/model.test.mjs web/test/csv.test.mjs web/test/chart.test.mjs \
     web/test/view.test.mjs web/test/api.test.mjs web/test/latest.test.mjs \
     web/test/page.test.mjs web/test/prefs.test.mjs   # 网页面板测试
```

改了 Rust 代码时，还要把两个 musl 目标连测试一起交叉编译过一遍：

```bash
cargo zigbuild --workspace --tests --target aarch64-unknown-linux-musl
cargo zigbuild --workspace --tests --target x86_64-unknown-linux-musl
```

改了任何 `Cargo.toml` 之后，`Cargo.lock` 一起提交。

## 约定

- **提交信息**用 conventional commits 格式：`feat: …`、`fix: …`、`docs: …`、`refactor: …`、`test: …`、`chore: …`、`perf: …`、`ci: …`，一行说清这次提交做了什么
- **测试先行**：新功能与 bug 修复先写会失败的测试，再写实现（既有实现基本都是这么落的）
- **文档同步**：改了命令行、配置字段、API 或面板行为，同步更新 README 与 `docs/` 下对应文档
- **对外文档不写内部过程**：README 与 docs 里不要出现内部工单编号、机器名一类过程痕迹

## PR 流程

1. fork 仓库，从 `main` 切出分支（如 `feat-xxx` / `fix-xxx`）
2. 按上面的检查清单自测通过后提交
3. 开 Pull Request，描述清楚改了什么、为什么改、怎么验证的
4. CI 全绿、review 通过后合并；squash 或 rebase 均可

范围太大的改动建议先开 issue 讨论，对齐方向再动手。
