# ResGuard logo 定稿交付报告

日期：2026-12-19。选定方向：round3 J，蓝 → 紫 → 橙渐变外砖、深色内衬、白色 RG 与橙色下划线。主稿采用 round3 已修正 G 横笔位置的版本。紫色仅用于 logo / 图标资产；本轮未修改产品 UI 的蓝橙 token。

本轮完成定稿资产导出与实际渲染验证。16px 推荐方案 a「紧凑 RG」，已用于默认 16px PNG 和 favicon；方案 b「蓝橙硬分割 R」完整保留供用户比较。两版最终采用哪一个、社交图文字样式及 tagline，仍由用户验收确认。

## 交付清单

所有路径均相对于本报告所在目录。

| 类别 | 文件与用途 |
| --- | --- |
| J 主稿 | [j-final.svg](src/j-final.svg)、[深色变体](src/j-final-dark.svg)，256×256 viewBox |
| 16px 方案 a | [紧凑 RG](src/j-16-compact.svg)、[深色](src/j-16-compact-dark.svg)，为 16px 新绘 |
| 16px 方案 b | [硬分割 R](src/j-16-flat.svg)、[深色](src/j-16-flat-dark.svg)，保留 round3 降级形态 |
| 默认 PNG | `png/j-{1024,512,256,128,64,32,16}.png`，深色对应 `-dark.png`，共 14 张 |
| 16px 对比 PNG | `png/j-16-compact.png`、`png/j-16-compact-dark.png`、`png/j-16-flat.png`、`png/j-16-flat-dark.png`，共 4 张 |
| favicon | [16px PNG](favicon/favicon-16.png)、[32px PNG](favicon/favicon-32.png)、[双图 ICO](favicon/favicon.ico) |
| 社交预览 | [浅底 1280×640](social/social-preview-1280x640.png)、[深底 1280×640](social/social-preview-1280x640-dark.png)，及 [浅底 SVG](src/social-preview.svg)、[深底 SVG](src/social-preview-dark.svg) |
| README 页头参考 | [HTML](readme-header/readme-header.html)、[几何 SVG](readme-header/readme-header.svg)、[832×280 渲染截图](readme-header/readme-header-mock.png)、[snippet 草稿](readme-header/readme-snippet.md) |
| 验证证据 | [像素记录 JSON](verification/pixel-validation.json)、[16px 字符网格](verification/ascii-16px.txt)、[两版对比 HTML](verification/16px-comparison.html)、[对比截图](verification/16px-comparison.png) |

图标 PNG 为 RGBA，四个外角透明；社交图与页头截图为不透明 RGB。深色变体沿用 round3 调色：蓝 `#338ced`、紫 `#8e5cf6`、橙 `#e76624`、内衬 `#191919`；主版蓝 `#257de0`、紫 `#8e5cf6`、橙 `#f47230`、内衬 `#0b0b0b`。RG 为 `#efefef`。

## 实际渲染与逐尺寸校验

使用本机已有 Playwright / Chromium，经仅绑定回环地址的 HTTP 服务读取 SVG。图标页按目标 CSS 像素尺寸放置图片，以 `scale=css`、透明背景截图，再用 Python 标准库解码 PNG、按整数坐标裁切；没有用大 PNG 缩小冒充小尺寸独立渲染，也没有安装软件或调用外部图像服务。

| 尺寸 | 实际渲染内容 | 校验结果 |
| --- | --- | --- |
| 1024×1024 | J 主稿、深色各一张 | 各 11 条探针通过 |
| 512×512 | J 主稿、深色各一张 | 各 11 条探针通过 |
| 256×256 | J 主稿、深色各一张 | 各 11 条探针通过 |
| 128×128 | J 主稿、深色各一张 | 各 11 条探针通过 |
| 64×64 | J 主稿、深色各一张 | 各 11 条探针通过 |
| 32×32 | J 主稿、深色各一张 | 各 11 条探针通过；下划线用抗锯齿后的橙色分类 |
| 16×16 方案 a | 紧凑 RG 主版、深色各一张 | 各 14 条探针通过；核对 R 竖笔/碗部/腿、G 弧/横笔及背景间隙 |
| 16×16 方案 b | 硬分割 R 主版、深色各一张 | 各 8 条探针通过；核对白 R、蓝橙分区与透明角 |

总计 **176 条图标探针，0 失败**。默认 `j-16.png` / `j-16-dark.png` 与对应 compact PNG 字节相同；favicon PNG 与默认 16px / 32px PNG 字节相同。

社交图浅底和深底各检查 10 个颜色/笔画采样点及 2 项名称/tagline 墨迹覆盖数量；README 页头检查 5 个采样点。总计 **29 条构图探针，0 失败**。社交图源中的所有名称与 tagline 均为自制几何描边路径，没有 `<text>`、字体文件或外链图像依赖。名称只是构图内的项目名排字，本轮未新增独立 wordmark 资产。tagline 为 **hold the line**，属待验收草案。

ICO 以 Python 标准库打包 ICONDIR + 两个 ICONDIRENTRY + 原 PNG 数据；已反解析验证图数、尺寸、32-bit 条目、数据长度及与源 PNG 的字节一致性。16px 成员 676 字节，32px 成员 1325 字节。未进行真实浏览器 favicon 安装或操作系统图标集成测试。

## 16px 两版对比与推荐

![16px 两版对比](verification/16px-comparison.png)

| 项目 | a：紧凑 RG | b：硬分割 R |
| --- | --- | --- |
| 保留内容 | RG 双字母、蓝紫橙渐变 | 单字母 R、蓝橙分区 |
| 简化方式 | 去内衬和下划线，重新布置字母 | 去 G、去内衬和下划线，使用更粗的 R |
| 实测依据 | R、G 的代表笔画像素均为白，字腔/间隙仍露出渐变；字符网格中可分开跟踪两字母 | R 主笔画与分区色采样均通过，轮廓更简单 |
| 取舍 | 更接近 J 的身份特征，但两个字母占满有限像素，仍需真人按 1× 辨读 | 单字母更直接，但丢失 G 与紫色渐变 |

推荐 **a**：像素证据支持保留 RG 两组笔画，且与主稿三色身份更连续。16px 不保留下划线，因为其橙色会与右下橙色背景相融；强行塞入会挤压字母空间。此推荐属于本轮设计判断，不能将采样通过等同于用户已确认可读；对比页同时展示原生 16px 和 8 倍像素放大，最终由用户验收选择。

## 验证中发现并处理的问题

- 初始社会预览名称的 SVG 圆弧指令漏写 x-axis-rotation，Chromium 在首个错误圆弧后截断路径。补齐参数后重新渲染；随后将小写 s 改为受控贝塞尔曲线，消除意外下探，并增加名称字距，避免相邻圆端相接。
- 最初内联 logo 的提取逻辑遗漏 `<defs>`，导致社交图与页头的渐变外砖不显示。保留全部 SVG 内部内容、重命名渐变 ID 后重新渲染，蓝/紫采样通过。
- 32px 的下划线仅约 3.25×1.25 像素，没有完全位于填充内部的像素；改用抗锯齿后的橙色分类，未声称像素等于纯橙色。
- 初期部分 16px 探针落在开口或抗锯齿边界上；改用笔画内部、字腔及两字间隙。tagline 探针也按实际生成路径的 h 竖笔坐标修正。以上修正的是采样位置与验证口径，最终记录保存实测 RGB 与期望值。

## 使用边界与验收项

README snippet 尚未写入根 README.md；它使用平台字体显示标题，而参考截图使用几何字形，两者排字效果不完全相同。GitHub 的头像/社交预览上传、产品 UI、CI、main 分支均不在本轮变更范围。池内 A–I 与 K 停用归档，round1–round3 草稿保留为未跟踪文件，不包含在本轮提交中。

本轮只验证单一 Chromium 渲染器及所列像素采样，没有第二渲染器比对、屏幕阅读器检查、ICNS、真实 Dock 图标或浏览器标签页 favicon 实测。字体是本轮自制单线几何字形，并非经过专业字库打磨的字体。未以 Rust 构建/测试代替图形验证；本轮未修改产品代码。

待用户/协调者验收：16px 最终选 a 或 b；社交图与页头的名称排字、留白、tagline 文案；整体审美与实际使用场景下的辨读。像素验证不替代这几项人工判断。
