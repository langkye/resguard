// 页面的接线：定时取数据，交给各模块画；按钮点了就发请求。算东西的函数都在
// model / csv / chart / cores / view 里，这里只有定时器、页面元素与页面状态。
// 要真的浏览器，不在 Node 里测（执行约定第五条）：页面里的元素名与这里的 `byId` 对得上，
// 由 page.test.mjs 核对；其余靠守护进程的集成测试与人工检查（Task 43）。

import { getEvents, getHistory, getInfo, getStatus, setControl, setHttp, setMemory, setSchedule } from "./api.mjs";
import { mountChart } from "./chart.mjs";
import { exportFileName, historyCsv } from "./csv.mjs";
import { coresTitle, renderCores } from "./cores.mjs";
import { byId, el } from "./dom.mjs";
import { latestRequests } from "./latest.mjs";
import { DEFAULT_WINDOW, WINDOWS, cpuRows, formatPercent, memoryRows, nextTarget, parseRange, windowRange } from "./model.mjs";
import { loadPrefs, savePrefs } from "./prefs.mjs";
import {
  chips,
  configControlText,
  cpuBand,
  cpuLegend,
  cpuTable,
  eventTable,
  httpControlText,
  infoGroups,
  lockPageScroll,
  memoryBand,
  memoryControlText,
  memoryTable,
  renderChips,
  renderInfoGroups,
  renderLegend,
  renderTable,
  renderTiles,
  sampledLine,
  scheduleControlText,
  tiles,
  unlockPageScroll,
} from "./view.mjs";

/** 状态与事件多久取一次，历史多久取一次。与 TUI 相同。 */
const STATUS_EVERY_MS = 1_000;
const HISTORY_EVERY_MS = 5_000;
/** 事件列表最多取多少条。 */
const EVENT_LIMIT = 50;
/** 一条提示留多久：状态每秒刷新一次，一次刷新不能把刚出现的错误冲掉。 */
const NOTICE_MS = 8_000;

/** 页面的状态。每次更新都换一份新的，不就地改。 */
let state = {
  status: null,
  history: [],
  events: [],
  window: DEFAULT_WINDOW,
  /** 自己填的固定区间 `{ from, to }`；跟着时间走的时间窗下是 `null`。 */
  range: null,
  cpuAsTable: false,
  memoryAsTable: false,
};
/** 留着的提示：到 `until` 为止。 */
let notice = null;
/** 两张图；uPlot 没加载上时是 `null`。 */
let charts = null;
let schedulePending = false;
let scheduleNotice = "";

function set(patch) {
  state = { ...state, ...patch };
}

/** 现在画的区间：选了固定区间就是它，否则是跟着当前时间走的时间窗。 */
function currentRange(now) {
  if (state.range) return state.range;
  const [from, to] = windowRange(state.window, now);
  return { from, to };
}

/** 从样式表读画图要用的颜色。画布上认不了 CSS 变量，只能这样取具体的值；换了系统主题要重新读。 */
function theme() {
  const styles = getComputedStyle(document.documentElement);
  const token = (name) => styles.getPropertyValue(name).trim();
  return {
    machine: token("--chart-machine"),
    own: token("--chart-own"),
    reference: token("--ink-secondary"),
    grid: token("--grid"),
    axis: token("--baseline"),
    surface: token("--surface"),
  };
}

/** 建两张图，建一次，之后只换数据。颜色是建图时定的：换系统主题时拆掉重建。 */
function mountCharts() {
  const colors = theme();
  const { from, to } = currentRange(Date.now());
  // 目标线每次重画时现问一次——目标是会改的
  const frame = (plot, tooltip, label, band) =>
    mountChart(byId(plot), byId(tooltip), {
      ...colors,
      from,
      to,
      series: [{ label, color: colors.machine, format: formatPercent }],
      band: () => band(state.status),
    });
  charts = {
    cpu: mountChart(byId("cpu-plot"), byId("cpu-tooltip"), {
      ...colors,
      from,
      to,
      series: [
        { label: "整机", color: colors.machine, format: formatPercent },
        { label: "ResGuard 自身", color: colors.own, format: formatPercent },
      ],
      band: () => cpuBand(state.status),
    }),
    memory: frame("memory-plot", "memory-tooltip", "已用内存", memoryBand),
  };
  renderLegend(byId("cpu-legend"), cpuLegend(colors));
}

function renderStatus() {
  const { status } = state;
  byId("sampled").textContent = sampledLine(status);
  renderChips(byId("chips"), chips(status));
  renderTiles(byId("tiles"), tiles(status));
  renderControl(status?.control ?? null);
  renderMemory(status?.memory ?? null);
  renderHttp(status?.http ?? null);
  renderSchedule(status?.schedule ?? null);
  const cores = status?.snapshot?.cpu_cores ?? [];
  byId("cores-title").textContent = coresTitle(cores);
  renderCores(byId("cores"), cores);
}

function renderControl(control) {
  byId("toggle").disabled = !control;
  byId("toggle").textContent = control?.enabled ? "暂停维持" : "开启维持";
  byId("target").textContent = control ? `目标 ${formatPercent(control.target_cpu)}` : "目标 —";
  // 到了有效边界（守护进程把死区与目标软上限并在一起下发）对应的那一头按不动；
  // 应答没带边界时两头都按不动——端上不自带兜底公式
  byId("target-down").disabled =
    !control || nextTarget(control.target_cpu, control.target_bounds, -1) === null;
  byId("target-up").disabled =
    !control || nextTarget(control.target_cpu, control.target_bounds, 1) === null;
  byId("control-flag").hidden = !control?.overridden;
}

/** 设置弹窗的内存组：按钮换文案，目标步进与状态行一并刷新。 */
function renderMemory(memory) {
  byId("memory-toggle").disabled = !memory;
  byId("memory-toggle").textContent = memory?.enabled ? "关闭内存维持" : "开启内存维持";
  byId("memory-target").textContent = memory
    ? `目标 ${formatPercent(memory.target_percent)}`
    : "目标 —";
  // 到了上下限，对应的那一头按不动
  byId("memory-target-down").disabled =
    !memory || nextTarget(memory.target_percent, memory.target_bounds, -1) === null;
  byId("memory-target-up").disabled =
    !memory || nextTarget(memory.target_percent, memory.target_bounds, 1) === null;
  byId("memory-state").textContent = memory ? memoryControlText(memory) : "—";
  byId("memory-flag").hidden = !memory?.overridden;
}

/** 设置弹窗的 HTTP 组：按钮换文案，状态行念开关与监听地址。 */
function renderHttp(http) {
  byId("http-toggle").disabled = !http;
  byId("http-toggle").textContent = http?.enabled ? "关闭 HTTP" : "开启 HTTP";
  byId("http-state").textContent = http ? httpControlText(http) : "—";
  byId("http-flag").hidden = !http?.overridden;
}

function renderSchedule(schedule) {
  byId("schedule-toggle").disabled = !schedule || schedulePending;
  byId("schedule-toggle").textContent = schedulePending ? "正在更新…" : schedule?.enabled ? "停用计划" : "启用计划";
  byId("schedule-state").textContent = scheduleControlText(schedule);
  byId("schedule-notice").textContent = scheduleNotice;
}

async function toggleSchedule() {
  const schedule = state.status?.schedule;
  if (!schedule || schedulePending) return;
  schedulePending = true;
  scheduleNotice = "";
  renderSchedule(schedule);
  try {
    const view = await setSchedule({ enabled: !schedule.enabled });
    if (state.status) set({ status: { ...state.status, schedule: view } });
    dismissNotice();
  } catch (error) {
    scheduleNotice = `计划请求失败：${error.message}`;
    fail("计划请求", error);
  } finally {
    schedulePending = false;
    renderStatus();
  }
}

function renderEvents() {
  renderTable(byId("events"), eventTable(state.events));
}

function renderHistory() {
  if (!charts) return;
  const { from, to } = currentRange(Date.now());
  const memTotal = state.status?.snapshot?.mem_total ?? 0;
  charts.cpu.show(from, to, cpuRows(state.history));
  charts.memory.show(from, to, memoryRows(state.history, memTotal));
  if (state.cpuAsTable) renderTable(byId("cpu-table"), cpuTable(state.history));
  if (state.memoryAsTable) renderTable(byId("memory-table"), memoryTable(state.history, memTotal));
}

/** 时间窗的按钮：选中的那个是按下状态。填了固定区间时哪个都不算选中。 */
function renderPresets() {
  byId("presets").replaceChildren(
    ...WINDOWS.map(({ id, label }) => {
      const button = el("button", "preset", label);
      button.type = "button";
      button.dataset.window = id;
      button.setAttribute("aria-pressed", String(state.range == null && state.window === id));
      return button;
    }),
  );
}

/** 提示行上的一句话，留 `NOTICE_MS` 这么久。 */
function show(text, now = Date.now()) {
  notice = { text, until: now + NOTICE_MS };
  renderNotice(now);
}

/** 与 TUI 相同：`取状态失败：…`。 */
function fail(what, error) {
  show(`${what}失败：${error.message}`);
}

function renderNotice(now = Date.now()) {
  if (notice && now >= notice.until) notice = null;
  byId("notice").textContent = notice?.text ?? "";
  byId("notice").hidden = notice == null;
}

/** 提示行上的话撤掉：上一步的错已经改正，就别留着它。 */
function dismissNotice() {
  notice = null;
  renderNotice();
}

/**
 * 一种数据一个「只认最新一次」的闸门，失败统一写到提示行。
 * @param string what 出错时提示行上写的名字（`取状态`、`取事件`、`取历史`）
 */
function gate(what) {
  const requests = latestRequests();
  return (pull, use) => requests.send(pull, use, (error) => fail(what, error));
}

const statusGate = gate("取状态");
const eventsGate = gate("取事件");
const historyGate = gate("取历史");

const refreshStatus = () =>
  statusGate(getStatus, (status) => {
    set({ status });
    renderStatus();
  });

const refreshEvents = () =>
  eventsGate(
    () => getEvents(EVENT_LIMIT),
    (events) => {
      set({ events });
      renderEvents();
    },
  );

const refreshHistory = () =>
  historyGate(
    async () => {
      const { from, to } = currentRange(Date.now());
      return getHistory(from, to);
    },
    (history) => {
      set({ history });
      renderHistory();
    },
  );

/** 发一个控制修改。应答直接换掉状态里的那一段（TUI 相同）：界面上的数字以守护进程说的为准。 */
async function send(patch) {
  try {
    const control = await setControl(patch);
    if (!state.status) return;
    set({ status: { ...state.status, control } });
    dismissNotice();
    renderStatus();
    // 目标线跟着动
    renderHistory();
  } catch (error) {
    fail("控制请求", error);
  }
}

function toggleControl() {
  const control = state.status?.control;
  if (control) return send({ enabled: !control.enabled });
}

/** 内存开关与目标共用：应答换掉状态里的内存段（TUI 相同）。 */
async function sendMemory(patch) {
  try {
    const view = await setMemory(patch);
    if (!state.status) return;
    set({ status: { ...state.status, memory: view } });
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
  const memory = state.status?.memory;
  const target = memory && nextTarget(memory.target_percent, memory.target_bounds, step);
  if (target != null) return sendMemory({ target_percent: target });
}

/** HTTP 开关：关掉后本页面也跟着失联，恢复路径在设置弹窗里常驻警示。 */
async function toggleHttp() {
  const http = state.status?.http;
  if (!http) return;
  try {
    const view = await setHttp({ enabled: !http.enabled });
    if (!state.status) return;
    set({ status: { ...state.status, http: view } });
    dismissNotice();
    renderStatus();
  } catch (error) {
    fail("HTTP 请求", error);
  }
}

function nudge(step) {
  const control = state.status?.control;
  const target = control && nextTarget(control.target_cpu, control.target_bounds, step);
  if (target != null) return send({ target_cpu: target });
}

/** 换时间窗：回到跟着时间走的区间。换了区间马上取一次新数据，偏好里记住这个窗。 */
function chooseWindow(id) {
  set({ window: id, range: null });
  savePrefs(window.localStorage, { window: id });
  byId("range-from").value = "";
  byId("range-to").value = "";
  renderPresets();
  dismissNotice();
  return refreshHistory();
}

/** 自己填的区间：两个时间都填了才换图，填得不全就把原因写到提示行。 */
function applyRange() {
  const range = parseRange(byId("range-from").value, byId("range-to").value);
  if (!range.ok) {
    show(range.reason);
    return;
  }
  set({ range: { from: range.from, to: range.to } });
  renderPresets();
  dismissNotice();
  return refreshHistory();
}

/** 导出现在画的区间。数据重新取一遍：页面上的可能是五秒前的。 */
async function exportCsv() {
  const { from, to } = currentRange(Date.now());
  const button = byId("export");
  button.disabled = true;
  try {
    const points = await getHistory(from, to);
    const name = exportFileName(from, to);
    download(historyCsv(points), name);
    // 浏览器的下载提示未必看得见：这里也说一声
    show(`已导出 ${points.length} 个点：${name}`);
  } catch (error) {
    fail("导出", error);
  } finally {
    button.disabled = false;
  }
}

/** 让浏览器把一段文字存成文件。 */
function download(text, name) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/csv;charset=utf-8" }));
  const link = el("a");
  link.href = url;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  URL.revokeObjectURL(url);
}

/** 图下面的表格视图：展开、收起。图不收：uPlot 的图藏在 `display: none` 里量不到宽度。 */
function toggleTable(kind) {
  const shown = !state[`${kind}AsTable`];
  set({ [`${kind}AsTable`]: shown });
  byId(`${kind}-table`).hidden = !shown;
  byId(`${kind}-table-toggle`).setAttribute("aria-expanded", String(shown));
  renderHistory();
}

/** 配置来源块每次打开只读一次；重新打开只接收这一次的应答，避免较慢的旧请求覆盖新内容。 */
const configRequests = latestRequests();

/** 设置弹窗的接线：入口点开；Esc、点遮罩、「关闭」都能收掉。焦点进出交给 dialog 元素：
 * 打开时进弹窗，关闭时浏览器把焦点还给触发按钮。仪表盘在弹窗开着时照常刷新。 */
function bindSettingsModal() {
  const modal = byId("settings-modal");
  byId("show-settings").addEventListener("click", () => {
    lockPageScroll(document.documentElement, window.innerWidth);
    modal.showModal();
    // 生效配置的来源（/api/info 的实例段）：旧守护进程没有这个接口（404）时说明版本过旧，
    // 其余功能不受影响——与运行时信息弹窗的降级同口径
    configRequests.send(
      getInfo,
      (info) => {
        byId("config-state").textContent = configControlText(info?.instance ?? null);
      },
      (error) => {
        byId("config-state").textContent =
          error.status === 404
            ? "守护进程版本过旧，取不到配置来源"
            : `取运行时信息失败：${error.message}`;
      },
    );
  });
  byId("settings-close").addEventListener("click", () => modal.close());
  // 点在弹窗内容之外（::backdrop 上）也当关闭：这样的点击事件落在 dialog 元素自己身上
  modal.addEventListener("click", (event) => {
    if (event.target === modal) modal.close();
  });
  // 收弹窗的路（Esc、点遮罩、「关闭」）都汇到 close 事件，在这里解开页面的滚动锁
  modal.addEventListener("close", () => unlockPageScroll(document.documentElement));
}

/** 每次打开只读一次；重新打开时只接收这一次的应答，避免较慢的旧请求覆盖新内容。 */
function bindInfoModal() {
  const modal = byId("info-modal");
  const opener = byId("show-info");
  const content = byId("info-content");
  const requests = latestRequests();
  opener.addEventListener("click", () => {
    content.textContent = "正在读取…";
    content.setAttribute("aria-busy", "true");
    lockPageScroll(document.documentElement, window.innerWidth);
    modal.showModal();
    requests.send(getInfo, (info) => {
      renderInfoGroups(content, infoGroups(info));
      content.setAttribute("aria-busy", "false");
    }, (error) => {
      content.textContent = `取运行时信息失败：${error.message}`;
      content.setAttribute("aria-busy", "false");
    });
  });
  byId("info-close").addEventListener("click", () => modal.close());
  modal.addEventListener("click", (event) => {
    if (event.target === modal) modal.close();
  });
  // 与设置弹窗相同：close 事件收拢所有关闭路径，在这里解开页面的滚动锁；
  // focus 带 preventScroll：归还焦点不该把页首的入口按钮滚进视口、带翻页面位置
  modal.addEventListener("close", () => {
    unlockPageScroll(document.documentElement);
    opener.focus({ preventScroll: true });
  });
}

/** 系统主题换了（浅色 ↔ 暗色）：图的颜色是建图时定的，拆掉重建。 */
function redrawInNewTheme() {
  if (!charts) return;
  charts.cpu.destroy();
  charts.memory.destroy();
  mountCharts();
  renderHistory();
}

function bind() {
  bindSettingsModal();
  bindInfoModal();
  byId("toggle").addEventListener("click", toggleControl);
  byId("target-up").addEventListener("click", () => nudge(1));
  byId("target-down").addEventListener("click", () => nudge(-1));
  byId("memory-toggle").addEventListener("click", toggleMemory);
  byId("memory-target-up").addEventListener("click", () => nudgeMemory(1));
  byId("memory-target-down").addEventListener("click", () => nudgeMemory(-1));
  byId("http-toggle").addEventListener("click", toggleHttp);
  byId("schedule-toggle").addEventListener("click", toggleSchedule);
  byId("presets").addEventListener("click", (event) => {
    const id = event.target.closest("button")?.dataset.window;
    if (id) chooseWindow(id);
  });
  byId("range-apply").addEventListener("click", applyRange);
  byId("export").addEventListener("click", exportCsv);
  byId("cpu-table-toggle").addEventListener("click", () => toggleTable("cpu"));
  byId("memory-table-toggle").addEventListener("click", () => toggleTable("memory"));
  window.addEventListener("resize", renderHistory);
  window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", redrawInNewTheme);
}

async function start() {
  // 记住的时间窗要在第一次渲染（含建图取区间）之前装进状态；白名单在 prefs.mjs 里兜住
  const prefs = loadPrefs(window.localStorage);
  if (prefs.window) set({ window: prefs.window });
  if (!window.uPlot) {
    show("图表库没加载上（取不到 /vendor/uplot.iife.min.js），趋势图先不画");
  } else {
    mountCharts();
  }
  renderPresets();
  renderStatus();
  bind();
  // 等第一轮取完再起定时器。取不到不算失败：HTTP 接口还开着而守护进程已经不在时就是这样，页面要留着报错
  await Promise.all([refreshStatus(), refreshEvents(), refreshHistory()]);
  setInterval(() => {
    refreshStatus();
    refreshEvents();
  }, STATUS_EVERY_MS);
  setInterval(refreshHistory, HISTORY_EVERY_MS);
  setInterval(renderNotice, STATUS_EVERY_MS);
}

start();
