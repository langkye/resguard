# 安全策略

## 报告漏洞

如果你发现 ResGuard 的安全问题，请通过 **GitHub 私密安全报告** 提交：

1. 打开 [github.com/langkye/resguard/security/advisories](https://github.com/langkye/resguard/security/advisories)
2. 选择 **Report a vulnerability**（报告漏洞）
3. 按表单描述问题、影响与复现步骤

**请不要用公开 issue、讨论区或 Pull Request 报告安全漏洞。**

也可以先私下披露细节再公开。在修复与发布之前，请勿公开披露未修复的漏洞。

## 支持范围

- 报告会尽快处理；修复评估完成后，我们会在安全公告中致谢报告者（除非你要求匿名）
- 仓库 main 分支与最新 release 是唯一受支持版本；请尽量在最新代码上复现问题

## 报告前可以先确认的边界

ResGuard 的设计里有一些有意为之的边界，不算漏洞：

- HTTP 面板与 API 只监听回环地址（`127.0.0.1` / `[::1]`），不做远程暴露与鉴权
- 守护进程只 spawn / kill 自己的子进程，不碰其他进程
- 内存 holder 带 `oom_score_adj=1000`，内存紧张时优先被杀

如果你发现这些边界被绕过（例如 HTTP 出现在非回环地址、子进程逃逸、提升到不该有的权限），那正是我们要修的问题。
