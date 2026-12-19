# ResGuard logo 定稿交付报告（一体版）

日期：2026-12-19（初稿定稿轮；本版为同日应用轮更新）。最终形态：round3 概念 J 的三色渐变外砖（蓝 → 紫 → 橙 135°）+ 深色内衬 + **JetBrains Mono SemiBold 白色 RG 与橙色终端下划线**（一体版）；产品名「ResGuard_」与 tagline「hold the line」以 JetBrains Mono 轮廓路径排字（条目 18 用户裁定：字体选 JetBrains Mono，砖内 RG_ 同步换 JB 字形）。16px/favicon 已定案 **b 蓝橙硬分割 R**。紫色仅用于 logo / 图标资产；产品 UI 面板 token 仍为蓝+橙双色，本轮未动产品代码与 README.md。

## 交付清单

路径均相对本目录。

| 类别 | 文件与用途 |
| --- | --- |
| J 主稿（一体版） | [j-final.svg](src/j-final.svg)、[深色变体](src/j-final-dark.svg)，256×256 viewBox |
| 16px（定案 b） | [j-16.svg 源](src/j-16-flat.svg)（文件名 j-16-flat，即 b 方案源）、[深色](src/j-16-flat-dark.svg)；默认 PNG `png/j-16.png` / `j-16-dark.png` 与 `j-16-flat*.png` 字节相同 |
| 16px 对照（a 版保留） | [j-16-compact.svg](src/j-16-compact.svg)、[深色](src/j-16-compact-dark.svg)、`png/j-16-compact*.png`——按裁定保留为对照文件，不再作默认 |
| 默认 PNG | `png/j-{1024,512,256,128,64,32}.png` + 对应 `-dark.png`（一体版主稿重导出，12 张）+ 上述 16px 四张 |
| favicon | [favicon-16.png](favicon/favicon-16.png)（=b flat 字节）、[favicon-32.png](favicon/favicon-32.png)（=一体版 32px 渲染）、[favicon.ico](favicon/favicon.ico)（16+32 双成员） |
| 社交预览 | [浅底 1280×640](social/social-preview-1280x640.png)、[深底](social/social-preview-1280x640-dark.png)、[浅底 SVG](src/social-preview.svg)、[深底 SVG](src/social-preview-dark.svg) |
| README 页头参考 | [HTML](readme-header/readme-header.html)、[几何 SVG](readme-header/readme-header.svg)、[832×280 渲染截图](readme-header/readme-header-mock.png)、[snippet 草稿](readme-header/readme-snippet.md) |
| 验证证据 | [像素记录 JSON](verification/pixel-validation.json)（145 探针 + 字节断言，0 失败）、[16px 字符网格](verification/ascii-16px.txt)（a/b 各主深对照，b 为默认） |

图标 PNG 为 RGBA、四角透明；社交图与页头为不透明 RGB。调色：主版蓝 `#257de0`、紫 `#8e5cf6`、橙 `#f47230`、内衬 `#0b0b0b`、下划线/强调 `#f47230`；深色变体 `#338ced` / `#8e5cf6` / `#e76624`、内衬 `#191919`、强调 `#e76624`；字母 `#efefef`。

## 字体记录（含许可核对过程）

产品名、tagline、砖内字母全部使用 **JetBrains Mono**（v2.304，官方 GitHub Release 下载核验）。取字重：产品名与砖内字母 SemiBold(600)，tagline Italic(400)。文字经 harfbuzz 整形（kern 开、liga/calt 关）后由 fontTools 提取轮廓并烘焙为绝对坐标 path——**SVG 内无 text 元素、不依赖任何字体文件、无外链或内嵌图像；仓库不提交任何字体文件**。字体文件仅存于构建机的 /tmp 暂存目录。

许可核对过程（读实际文件，不凭记忆）：下载的 `JetBrainsMono-2.304.zip` 内含 `OFL.txt`，已读其全文开头——「Copyright 2020 The JetBrains Mono Project Authors（https://github.com/JetBrains/JetBrainsMono）」，字体按 **SIL Open Font License 1.1** 授权；再以 fontTools 读实际使用 TTF 的内嵌 name 表核对了 version（「Version 2.304」）、copyright 与 license 字段，两者一致。**字体版权归 © The JetBrains Mono Project Authors**（Philipp Nurullin、Konstantin Bulenkov 等）。OFL 1.1 允许随软件分发与嵌入转换后的轮廓，本仓库只含轮廓路径，无字体文件分发问题。排字来源：typography 对比轮（final-work/typography/，未跟踪）中协调者/用户已选定 JetBrains Mono 一体版。

## 构图规格

- 砖内字母：JB「RG」按 cap 高 72px 排（基线 y=164），墨迹右缘对齐 171；下划线橙块按规格 cap 的 34%/16%、间隙 8% → 24.48×11.52 @ (176.76, 152.48)，rx 2。深色变体同几何、换深色调色。
- 社交图（1280×640）：JB 砖 256px @ (512,64)；产品名 cap 72px、基线 452、按墨迹居中 + 橙块（同规格）；tagline x 高 30.8px、基线 524 居中。tagline 文案「hold the line」已随字体裁定一并选定。
- README 页头（832×280）：半尺寸砖 @ (352,24)；名称 cap 46px、基线 210；tagline x 高 20.3px、基线 246；白底。

## 实际渲染与逐尺寸校验

Playwright/Chromium 实际渲染（回环 HTTP 服务；图标页透明背景、按目标 CSS 像素摆放），纯 Python 解码 PNG、整数坐标裁切；未用大图缩小冒充小尺寸渲染，未装系统软件。

| 尺寸 | 内容 | 校验 |
| --- | --- | --- |
| 1024/512/256/128/64/32 × 浅/深 | 一体版主稿 12 张（任务文本写「共 8 张」，按其列举的 6 尺寸 × 浅/深实为 12 张，全数导出） | 每张 10 项探针：四角 alpha=0、内衬、双渐变点、**砖字母 R 竖笔**、**字母墨迹覆盖（按面积阈值缩放）**、下划线橙（32px 因块仅 3.06×1.44px 无全内部像素，改用抗锯齿橙色分类） |
| 16×16 | b 方案（flat）主/深 | 字节同一断言（j-16 == j-16-flat），渲染与探针沿用定稿轮该变体的记录 |
| 社交 ×2 | JB 排字一体版 | 各 8 项：背景、砖渐变蓝/紫、内衬、下划线、产品名墨迹覆盖（总量+三带）、tagline 覆盖 |
| 页头 ×1 | JB 排字 | 5 项探针 |

合计 **145 条探针 + 5 条字节断言，0 失败**（明细见 [pixel-validation.json](verification/pixel-validation.json)）。favicon.ico 按标准打包 ICONDIR + 两个 ICONDIRENTRY + PNG 成员，反解析核对：图数 2、16 成员 = `j-16-flat` 字节（308 B）、32 成员 = 一体版 32px 渲染（1290 B），双成员与源 PNG **字节一致**。`j-16.png` / `j-16-dark.png` 与 `j-16-flat*.png` **字节相同**（定案 b 生效的直接证据）。

本轮验证中抓到并修复的坑，如实记录：首次图标截图的字母探针在 1024/512/256/128 四档失败，逐行游程比对发现竖笔位于 (45,58)、下划线位于 (185,154)——这是旧几何砖的特征坐标，即浏览器（持久化缓存）仍在渲染改名前的旧 `j-final.svg`（无 Cache-Control 时按 Last-Modified 启发式缓存，未回源验证）；磁盘与服务端文件当时均已是新内容。改用带查询串的 img 地址击穿缓存重截后 145 条全绿，并用「新旧字形位置区分探针」（JB R 竖笔 (403,420) 有墨、旧位 (443,420) 无墨）复核社交图同样为新渲染。此前一轮「4 条失败」的截图与裁切产物全部作废重做。

覆盖率探针只证明字形以正确颜色、位置、密度渲染；**不等价于审美或易读性结论**。渲染器单一（Chromium）；未做真实浏览器 favicon 安装、Dock/OS 图标或第二渲染器实测；产品名/tagline 的实际观感以协调者与用户目检为准。

## 使用边界与验收项

- README snippet 未写入根 README.md，仍为首页改版轮的引用草稿（页头截图为几何轮廓排字，实际 README 用平台字体渲染标题，观感会有差别）。
- GitHub 头像/社交预览上传、产品 UI、CI、main 分支不在本轮范围；typography/ 与 round1–3 草稿保持未跟踪。
- 待验收：一体版整体目检（协调者/用户）、真实环境 favicon 效果；像素验证不替代以上人工判断。
