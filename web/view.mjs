// 面板上的文字：服务状态、读数卡、表格视图、图例。前面都是纯函数，返回普通的数组与对象，
// 能在 Node 里测；画到页面上的是最后四个函数。规矩（执行约定第六条）：文字一律用正文色，
// 归属靠前面的图标或线段。

import { el } from "./dom.mjs";
import { formatBytes, formatDuration, formatPercent, formatTime } from "./model.mjs";

/** 表格视图里最多列这么多行：再多就在图上看。 */
export const TABLE_ROWS = 50;

const ZONES = { below: "低于目标", inside: "死区内", above: "高于目标", warmup: "预热中" };
const EVENT_KINDS = { info: "信息", warn: "警告", error: "错误", control: "控制" };
const NO_STATUS = "还没拿到守护进程的状态";
const NO_SAMPLE = "还没有采样";

/** 死区：目标线上下各 `deadband` 个百分点。 */
function bandOf(target, deadband) {
  return { target, low: target - deadband, high: target + deadband };
}

/** CPU 图的目标线与死区：拿到状态就有，维持关着也画（TUI 相同）。 */
export function cpuBand(status) {
  return status ? bandOf(status.control.target_cpu, status.control.deadband) : null;
}

/** 内存图的目标线与死区：内存维持开着才有。 */
export function memoryBand(status) {
  const memory = status?.memory;
  return memory?.enabled ? bandOf(memory.target_percent, memory.deadband_percent) : null;
}

/**
 * 页首的服务状态，从要紧的到不要紧的。一条是一个图标加一句话：图标带着状态色，文字永远是正文色。
 * `tone` 是 `good` / `warning` / `critical` / `neutral`，样式表里有对应的图标颜色。
 */
export function chips(status) {
  if (!status) return [{ tone: "neutral", icon: "…", text: NO_STATUS }];
  const outside = status.schedule?.enabled && !status.schedule.active;
  const paused = (label) => ({ tone: "neutral", icon: "⏸", text: `${label}：计划窗口外，维持暂停` });
  return [
    outside && status.control.enabled ? paused("CPU") : controlChip(status),
    outside && status.memory.enabled ? paused("内存") : memoryChip(status),
    storeChip(status), httpChip(status.http),
    ...(status.schedule ? [{ tone: "neutral", icon: "◷", text: `计划 ${scheduleControlText(status.schedule)}` }] : []),
  ];
}

/** CPU 维持，从坏到好：平台不支持、采样失败、崩溃风暴、关着、饱和、运行。 */
function controlChip(status) {
  if (status.platform?.maintenance === "unsupported") {
    return { tone: "neutral", icon: "⏸", text: "Windows 第一步：负载维持不可用" };
  }
  const { control } = status;
  if (status.paused) return { tone: "critical", icon: "✕", text: `采样连续失败 ${status.fail_streak} 次，暂不增减` };
  if (control.suspended) return { tone: "critical", icon: "✕", text: "崩溃风暴：暂不增加 worker" };
  if (!control.enabled) return { tone: "neutral", icon: "⏸", text: "CPU 维持已关闭" };
  if (control.saturated) return { tone: "warning", icon: "!", text: "饱和：worker 已到上限" };
  return { tone: "good", icon: "✓", text: `CPU 维持运行，${ZONES[control.zone] ?? control.zone}` };
}

/** 内存维持，从坏到好：平台不支持、关着、崩溃风暴、底线触发、等待重填、恢复中、运行。 */
function memoryChip(status) {
  if (status.platform?.maintenance === "unsupported") {
    return { tone: "neutral", icon: "⏸", text: "Windows 第一步：内存维持不可用" };
  }
  const memory = status.memory;
  if (!memory.enabled) return { tone: "neutral", icon: "⏸", text: "内存维持已关闭" };
  if (memory.suspended) return { tone: "critical", icon: "✕", text: "崩溃风暴：暂不重建 holder" };
  if (memory.phase === "floor-tripped") return { tone: "warning", icon: "!", text: "内存安全底线已触发，持有的内存已全部释放" };
  // 底线触发之后先等一段再重填（指数退避），免得立刻又触底
  if (memory.phase === "backoff") return { tone: "warning", icon: "!", text: "内存安全底线触发后已回到恢复线，等待重填" };
  if (memory.phase === "recovering") return { tone: "warning", icon: "!", text: "内存安全底线触发后回升中，半速重填" };
  return { tone: "good", icon: "✓", text: "内存维持运行" };
}

function storeChip(status) {
  return status.store_degraded
    ? { tone: "critical", icon: "✕", text: "存储降级：历史只在内存里" }
    : { tone: "good", icon: "✓", text: "存储正常" };
}

/** 与 TUI 的 `http_label` 同一套话。 */
function httpChip(http) {
  if (!http.enabled) return { tone: "neutral", icon: "⏸", text: "HTTP 关" };
  return http.listening
    ? { tone: "good", icon: "✓", text: `HTTP 开 ${http.listen}` }
    : { tone: "critical", icon: "✕", text: "HTTP 开，但没在监听" };
}

/** 设置视图内存组的一句话：开关与目标。与 TUI 设置视图同一口径。 */
export function memoryControlText(memory) {
  return memory.enabled
    ? `内存控制已开启，目标 ${memory.target_percent.toFixed(1)}%`
    : "内存控制已关闭";
}

/** 设置视图 HTTP 组的一句话：开关与监听地址。警示行在页面里常驻（规格 §4.1）。 */
export function httpControlText(http) {
  const state = http.enabled ? "开启" : "关闭";
  return `HTTP 服务${state}，监听 ${http.listen}`;
}

/** 设置弹窗「配置来源」块的一句话：性质与路径，来自 `/api/info` 的实例段（与运行时信息
 * 弹窗同一份）。运行时副本附「删副本」注记；没有配置文件时明说。认不得的性质原样写。 */
export function configControlText(instance) {
  if (!instance) return "—";
  const source = instance.config_source || "未知";
  if (instance.config_path == null) return "没有配置文件：全部取内置默认值";
  const note = source === "项目级运行时副本" ? "；删掉副本并重启，回到仓库默认值" : "";
  return `${source} ${instance.config_path}${note}`;
}

/** 计划状态；使用完整本地日期，跨日窗口也能分清。 */
export function scheduleControlText(schedule) {
  if (!schedule) return "未配置运行计划，请先编辑配置文件";
  const time = (ms) => ms == null ? "无" : formatTime(ms);
  const state = !schedule.enabled ? "已停用"
    : schedule.expired ? "已过期，维持暂停"
    : schedule.active ? `活跃（至 ${time(schedule.end_ms)}）`
    : `计划窗口外，维持暂停，下次 ${time(schedule.next_ms)}`;
  const unsaved = schedule.overridden ? "，修改未写回" : "";
  return `${schedule.trigger}，时长 ${formatDuration(schedule.duration_ms)}；${state}${unsaved}`;
}

/** 设置弹窗中草稿控件的文字：状态行仍由生效值生成，箭头只显示本地未保存的改动。 */
export function draftSwitchText(effective, draft, labels) {
  const current = labels[effective ? "on" : "off"];
  if (draft == null || draft === effective) return current;
  return `${current} → ${labels[draft ? "on" : "off"]}`;
}

export function draftTargetText(effective, draft) {
  const current = formatPercent(effective);
  return draft == null || draft === effective ? `目标 ${current}` : `目标 ${current} → ${formatPercent(draft)}`;
}

export function unsavedText(isDirty) {
  return isDirty ? "未保存" : "";
}

export function saveFooterText(isSaving) {
  return isSaving ? "正在保存…" : "保存";
}

export const CLOSE_CONFIRM_TEXT = "有未保存的修改：关闭将丢弃。";

/** 页首的一行：最近一次状态是什么时候生成的，守护进程跑了多久。 */
export function sampledLine(status) {
  if (!status) return NO_STATUS;
  return `采样时间 ${formatTime(status.ts)}   运行 ${formatDuration(status.uptime_ms)}`;
}

/** 四张读数卡，与 TUI 标题行同样的读数。还没有采样时读数是破折号。 */
export function tiles(status) {
  if (!status) return [{ label: "整机 CPU", value: "—", note: NO_STATUS }];
  const { snapshot, control, memory } = status;
  if (!snapshot) {
    return ["整机 CPU", "ResGuard 自身", "worker", "已用内存"].map((label) => ({ label, value: "—", note: NO_SAMPLE }));
  }
  const target = `目标 ${formatPercent(control.target_cpu)} ±${formatPercent(control.deadband)}`;
  const budget = control.saturated ? `预算 ${control.d.toFixed(2)}，饱和：worker 已到上限` : `预算 ${control.d.toFixed(2)}`;
  return [
    { label: "整机 CPU", value: formatPercent(snapshot.cpu_total), note: control.enabled ? target : `控制已关闭（${target}）` },
    { label: "ResGuard 自身", value: formatPercent(snapshot.load_worker + snapshot.load_holder), note: `worker ${formatPercent(snapshot.load_worker)}，holder ${formatPercent(snapshot.load_holder)}` },
    { label: "worker", value: `${control.workers} / ${control.max_workers}`, note: budget },
    { label: "已用内存", value: formatPercent((100 * snapshot.mem_used) / snapshot.mem_total), note: memoryNote(status) },
  ];
}

/** 内存卡下面的一句，与 TUI 的 `memory_now` 相同。持有量与命令不一致时把命令值也写出来（M4）。 */
function memoryNote(status) {
  const { memory } = status;
  if (!memory.enabled) return "维持已关闭";
  const target = `目标 ${formatPercent(memory.target_percent)}`;
  if (memory.held_bytes === 0) return target;
  const held = `持有 ${formatBytes(memory.held_bytes)}`;
  const commanded = memory.held_bytes === memory.held_target_bytes ? "" : `（命令 ${formatBytes(memory.held_target_bytes)}）`;
  return `${target}，${held}${commanded}`;
}

/** 历史点 → CPU 图的表格视图：时间、整机、ResGuard 自身。 */
export function cpuTable(points) {
  return {
    columns: ["时间", "整机 CPU %", "ResGuard 自身 %"],
    rows: historyTable(points, (point) => [formatPercent(point.cpu_total), formatPercent(point.load_worker + point.load_holder)]),
  };
}

/** 历史点 → 内存图的表格视图：时间、已用百分比。内存总量还不知道时百分比是破折号。 */
export function memoryTable(points, memTotal) {
  const percent = (point) => (memTotal > 0 ? formatPercent((100 * point.mem_used) / memTotal) : "—");
  return { columns: ["时间", "已用内存 %"], rows: historyTable(points, (point) => [percent(point)]) };
}

/**
 * 表格的行，新的在前。点比 `TABLE_ROWS` 多时等距抽样，第一个点与最后一个点一定在。
 * `cells` 把一个点变成一行里时间之后的那几格。
 */
function historyTable(points, cells) {
  // 步长这样取，行数（含最后补上的那个点）正好不超过 TABLE_ROWS
  const step = Math.ceil(Math.max(0, points.length - 1) / (TABLE_ROWS - 1));
  const kept = points.filter((_point, index) => index % step === 0 || index === points.length - 1);
  return kept
    .slice()
    .reverse()
    .map((point) => [formatTime(point.ts), ...cells(point)]);
}

/** 事件列表：守护进程给的顺序（新的在前）。级别写成中文；认不得的级别原样写。 */
export function eventTable(events) {
  return {
    columns: ["时间", "级别", "内容"],
    rows: events.map((event) => [formatTime(event.ts), EVENT_KINDS[event.kind] ?? event.kind, event.message]),
  };
}

const infoKnown = (value) => value == null || value === "" ? "未知" : String(value);

function infoOs(host) {
  if (host.os_name && host.kernel) return `${host.os_name}（内核 ${host.kernel}）`;
  if (host.os_name) return host.os_name;
  if (host.kernel) return `未知（内核 ${host.kernel}）`;
  return "未知";
}

function infoOsLabel(os) {
  return { macos: "macOS", linux: "Linux", windows: "Windows" }[os] ?? infoKnown(os);
}

function infoHttp(http) {
  let text = !http.enabled
    ? "关闭"
    : http.listening
      ? `开（${http.listen}，监听中）`
      : `开（${http.listen}，没在监听：端口被占用？）`;
  if (http.overridden) text += "，修改未写回";
  return text;
}

function shellQuote(path) {
  return /^[A-Za-z0-9_./:@%+=,-]+$/.test(path)
    ? path
    : `'${path.replaceAll("'", "'\\''")}'`;
}

function infoRuntimeDir(instance) {
  return instance.runtime_dir_is_fallback
    ? `${instance.runtime_dir}（回退，$XDG_RUNTIME_DIR 没设）`
    : instance.runtime_dir;
}

function infoConfig(instance) {
  return instance.config_path == null
    ? "无（内置默认值）"
    : `${instance.config_path}（${infoKnown(instance.config_source)}）`;
}

function infoConnectCommand(instance) {
  if (instance.runtime_dir_is_fallback) return "resguard tui";
  return `XDG_RUNTIME_DIR=${shellQuote(instance.runtime_dir)} resguard tui`;
}

function infoHostRows(host) {
  const rows = [
    ["主机名", infoKnown(host.hostname)],
    ["操作系统", infoOs(host)],
    ["架构", infoKnown(host.arch)],
    ["CPU 型号", infoKnown(host.cpu_model)],
    ["逻辑核数", infoKnown(host.cpu_logical)],
    ["物理核数", infoKnown(host.cpu_physical)],
    ["物理内存", host.mem_total == null ? "未知" : formatBytes(host.mem_total)],
  ];
  if (host.ips?.length) {
    rows.push(...host.ips.map(({ interface: name, address }) => [`IP 地址（${infoKnown(name)}）`, infoKnown(address)]));
  } else {
    rows.push(["IP 地址", host.ips_unavailable ? `取不到（${host.ips_unavailable}）` : "无符合条件的地址"]);
  }
  return rows;
}

function infoInstanceRows(build, instance) {
  const rows = [
    ["状态", "运行中"],
    ["版本", infoKnown(instance.version)],
    ["构建类型", infoKnown(instance.profile)],
    ["PID", infoKnown(instance.pid)],
    ["启动时间", infoKnown(instance.started_at_ms == null ? null : formatTime(instance.started_at_ms))],
    ["工作目录", infoKnown(instance.cwd)],
    ["运行时目录", infoRuntimeDir(instance)],
    ["Socket", infoKnown(instance.socket_path)],
    ["配置文件", infoConfig(instance)],
    ["HTTP 面板", infoHttp(instance.http)],
    ["数据目录", infoKnown(instance.data_dir)],
    ["连接命令", infoConnectCommand(instance)],
  ];
  if (instance.version !== build.version) {
    rows.push(["注意", `守护进程版本 ${infoKnown(instance.version)} 与本命令 ${infoKnown(build.version)} 不同，可能是升级后没有重启`]);
  }
  return rows;
}

/** 运行时信息的三组键值，纯函数便于 Node 测试与网页复用。 */
export function infoGroups(info) {
  const { build, host, instance } = info;
  return [
    {
      title: "版本与构建",
      rows: [["版本", infoKnown(build.version)], ["构建类型", infoKnown(build.profile)], ["目标", `${infoKnown(build.arch)}（${infoOsLabel(build.os)}）`]],
    },
    { title: "主机", rows: infoHostRows(host) },
    { title: "实例（守护进程）", rows: infoInstanceRows(build, instance) },
  ];
}

/** 把运行时信息画成安全的文本行：所有值都经过 textContent，不解释守护进程返回的 HTML。 */
export function renderInfoGroups(container, groups) {
  const group = ({ title, rows }) => el(
    "section",
    "panel",
    null,
    el("h3", "", title),
    el("div", "info-rows", null, ...rows.map(([key, value]) => el(
      "div",
      "info-row",
      null,
      el("span", "info-key", key),
      el("span", "info-value", value),
    ))),
  );
  container.replaceChildren(...groups.map(group));
}

/** 弹窗开着时挂在 <html> 上锁住页面滚动的类名；规则在 style.css 的 `.scroll-locked`。 */
export const SCROLL_LOCKED_CLASS = "scroll-locked";

/**
 * 弹窗打开前把页面滚动锁死。这一步要上 JS 的原因：光靠 CSS 挡不住「弹窗内容不足一屏、
 * 自身不滚」时的穿透（`overscroll-behavior` 只管得住正在滚的容器），只能去锁页面；而锁页面
 * 在经典滚动条的平台会让滚动条消失、内容横移，`scrollbar-gutter: stable` 又得常驻占位、
 * 改变平时的布局，只能在打开这一刻量出滚动条宽度补一段右内边距。
 * @param Element root       根元素（<html>）
 * @param number  viewportPx 此刻视口的宽度（window.innerWidth，含滚动条）
 */
export function lockPageScroll(root, viewportPx) {
  root.style.paddingRight = `${Math.max(0, viewportPx - root.clientWidth)}px`;
  root.classList.add(SCROLL_LOCKED_CLASS);
}

/** 弹窗关闭后原样解开：类与内边距都退掉。锁住期间页面停在原位，滚动位置不用恢复。 */
export function unlockPageScroll(root) {
  root.classList.remove(SCROLL_LOCKED_CLASS);
  root.style.paddingRight = "";
}

/** CPU 图的图例，与 TUI 相同的四项。`colors` 里有 `machine`、`own`、`reference` 三个颜色。 */
export function cpuLegend(colors) {
  return [
    { label: "整机", color: colors.machine },
    { label: "ResGuard 自身", color: colors.own },
    { label: "目标", color: colors.reference },
    { label: "死区", color: colors.reference, dashed: true },
  ];
}

/** 页首的状态条。 */
export function renderChips(list, chips) {
  list.replaceChildren(...chips.map(({ tone, icon, text }) => el("li", `chip tone-${tone}`, null, el("span", "chip-icon", icon), text)));
}

/** 读数卡。 */
export function renderTiles(tiles, cards) {
  const card = ({ label, value, note }) => el("div", "tile", null, el("div", "tile-label", label), el("div", "tile-value", value), el("div", "tile-note", note));
  tiles.replaceChildren(...cards.map(card));
}

/** 一张表，第一行是表头。 */
export function renderTable(element, { columns, rows }) {
  const row = (tag, cells) => el("tr", "", null, ...cells.map((text) => el(tag, "", text)));
  element.replaceChildren(el("table", "", null, el("thead", "", null, row("th", columns)), el("tbody", "", null, ...rows.map((cells) => row("td", cells)))));
}

/** 图例：文字是正文色，前面一段线（死区是虚线）带着序列色。 */
export function renderLegend(list, entries) {
  const key = ({ label, color, dashed }) => {
    const line = el("span", dashed ? "key-line dashed" : "key-line");
    // 虚线那条是样式表里的一道渐变，跟着 `color` 走
    if (dashed) line.style.color = color;
    else line.style.backgroundColor = color;
    return el("li", "key", null, line, label);
  };
  list.replaceChildren(...entries.map(key));
}
