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
import {
  DEFAULT_WINDOW,
  WINDOWS,
  cpuRows,
  dirtyGroups,
  draftFrom,
  formatPercent,
  memoryRows,
  nextTarget,
  parseRange,
  patchesFor,
  windowRange,
} from "./model.mjs";
import { loadPrefs, savePrefs } from "./prefs.mjs";
import {
  chips,
  CLOSE_CONFIRM_TEXT,
  configControlText,
  cpuBand,
  cpuLegend,
  cpuTable,
  draftSwitchText,
  draftTargetText,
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
  saveFooterText,
  unsavedText,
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
  /** 设置弹窗打开时存在的本地草稿；关闭后丢弃。 */
  draft: null,
  saveErrors: {},
  saving: false,
  settingsSession: 0,
};
/** 留着的提示：到 `until` 为止。 */
let notice = null;
/** 设置弹窗内的一行状态：保存结果在弹窗开着时也看得见。 */
let settingsNotice = "";
/** 保存应答刚换过的状态段：并发的旧 GET 不得盖回去。 */
let savedStatus = { control: null, memory: null, http: null, schedule: null };
/** 保存收尾想自动关弹窗时，等下一次状态对齐再关。 */
let pendingSaveClose = false;
/** 两张图；uPlot 没加载上时是 `null`。 */
let charts = null;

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
  byId("settings-save").textContent = saveFooterText(state.saving);
  byId("settings-save").disabled = state.saving || !state.draft;
  byId("settings-discard").disabled = state.saving || !state.draft;
  const cores = status?.snapshot?.cpu_cores ?? [];
  byId("cores-title").textContent = coresTitle(cores);
  renderCores(byId("cores"), cores);
}

function draftValue(field, effective) {
  return state.draft?.[field] ?? effective;
}

function isDirty(group) {
  return state.draft != null && dirtyGroups(state.draft, state.status).includes(group);
}

function renderDraftFlag(id, dirty) {
  const flag = byId(id);
  flag.hidden = !dirty;
  flag.setAttribute("aria-label", unsavedText(dirty));
}

function renderControl(control) {
  const enabled = control && draftValue("control_enabled", control.enabled);
  const target = control && draftValue("target_cpu", control.target_cpu);
  // Windows 第一步（规格 §7）：平台能力不支持维持时，开关禁用并换文案；目标行为不变
  const unsupported = state.status?.platform?.maintenance === "unsupported";
  byId("toggle").disabled = !control || state.saving || unsupported;
  byId("toggle").textContent = unsupported
    ? "本平台不支持维持"
    : control
      ? draftSwitchText(control.enabled, enabled, { on: "暂停维持", off: "开启维持" })
      : "开启维持";
  byId("target").textContent = control ? draftTargetText(control.target_cpu, target) : "目标 —";
  byId("target-down").disabled =
    state.saving || !control || nextTarget(target, control.target_bounds, -1) === null;
  byId("target-up").disabled =
    state.saving || !control || nextTarget(target, control.target_bounds, 1) === null;
  byId("control-flag").hidden = !control?.overridden;
  renderDraftFlag("control-draft-flag", isDirty("control"));
  byId("control-error").textContent = state.saveErrors.control ?? "";
}

/** 设置弹窗的内存组：状态行念生效值，控件展示草稿值。 */
function renderMemory(memory) {
  const enabled = memory && draftValue("memory_enabled", memory.enabled);
  const target = memory && draftValue("memory_target", memory.target_percent);
  // Windows 第一步（规格 §7）：平台能力不支持维持时，开关禁用并换文案；目标行为不变
  const unsupported = state.status?.platform?.maintenance === "unsupported";
  byId("memory-toggle").disabled = !memory || state.saving || unsupported;
  byId("memory-toggle").textContent = unsupported
    ? "本平台不支持维持"
    : memory
      ? draftSwitchText(memory.enabled, enabled, { on: "关闭内存维持", off: "开启内存维持" })
      : "开启内存维持";
  byId("memory-target").textContent = memory ? draftTargetText(memory.target_percent, target) : "目标 —";
  byId("memory-target-down").disabled =
    state.saving || !memory || nextTarget(target, memory.target_bounds, -1) === null;
  byId("memory-target-up").disabled =
    state.saving || !memory || nextTarget(target, memory.target_bounds, 1) === null;
  byId("memory-state").textContent = memory ? memoryControlText(memory) : "—";
  byId("memory-flag").hidden = !memory?.overridden;
  renderDraftFlag("memory-draft-flag", isDirty("memory"));
  byId("memory-error").textContent = state.saveErrors.memory ?? "";
}

/** 设置弹窗的 HTTP 组：状态行念生效值，开关按钮展示草稿值。 */
function renderHttp(http) {
  const enabled = http && draftValue("http_enabled", http.enabled);
  byId("http-toggle").disabled = !http || state.saving;
  byId("http-toggle").textContent = http
    ? draftSwitchText(http.enabled, enabled, { on: "关闭 HTTP", off: "开启 HTTP" })
    : "开启 HTTP";
  byId("http-state").textContent = http ? httpControlText(http) : "—";
  byId("http-flag").hidden = !http?.overridden;
  renderDraftFlag("http-draft-flag", isDirty("http"));
  byId("http-error").textContent = state.saveErrors.http ?? "";
}

function renderSchedule(schedule) {
  const enabled = schedule && draftValue("schedule_enabled", schedule.enabled);
  byId("schedule-toggle").disabled = !schedule || state.saving;
  byId("schedule-toggle").textContent = state.saving
    ? "正在保存…"
    : schedule
      ? draftSwitchText(schedule.enabled, enabled, { on: "停用计划", off: "启用计划" })
      : "启用计划";
  byId("schedule-state").textContent = scheduleControlText(schedule);
  renderDraftFlag("schedule-draft-flag", isDirty("schedule"));
  byId("schedule-error").textContent = state.saveErrors.schedule ?? "";
  byId("settings-notice").textContent = settingsNotice;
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
    // 保存会话里，各组应答刚换过的段不让并发的旧 GET 整体盖回去：
    // 只拿新应答补没碰过的段，否则刚保存的组会闪回「未保存」、自动关闭也不成立。
    set({ status: mergeSavedSections(status, savedStatus) });
    renderStatus();
    if (pendingSaveClose && !state.saving && dirtyGroups(state.draft, state.status).length === 0) {
      pendingSaveClose = false;
      closeSettings();
    }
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

/** 弹窗内的配置键只改本地草稿，保存时才调用 API。 */
function updateDraft(field, value, group) {
  if (!state.draft) return;
  set({ draft: { ...state.draft, [field]: value }, saveErrors: { ...state.saveErrors, [group]: "" } });
  renderStatus();
}

function toggleControl() {
  const control = state.status?.control;
  if (control) updateDraft("control_enabled", !draftValue("control_enabled", control.enabled), "control");
}

function toggleMemory() {
  const memory = state.status?.memory;
  if (memory) updateDraft("memory_enabled", !draftValue("memory_enabled", memory.enabled), "memory");
}

function nudgeMemory(step) {
  const memory = state.status?.memory;
  const current = memory && draftValue("memory_target", memory.target_percent);
  const target = memory && nextTarget(current, memory.target_bounds, step);
  if (target != null) updateDraft("memory_target", target, "memory");
}

function toggleHttp() {
  const http = state.status?.http;
  if (http) updateDraft("http_enabled", !draftValue("http_enabled", http.enabled), "http");
}

function toggleSchedule() {
  const schedule = state.status?.schedule;
  if (schedule) updateDraft("schedule_enabled", !draftValue("schedule_enabled", schedule.enabled), "schedule");
}

function nudge(step) {
  const control = state.status?.control;
  const current = control && draftValue("target_cpu", control.target_cpu);
  const target = control && nextTarget(current, control.target_bounds, step);
  if (target != null) updateDraft("target_cpu", target, "control");
}

/** 一次新 GET 与保存应答的合并：保存应答更新的段以应答为准（它们更新）。 */
function mergeSavedSections(status, saved) {
  const merged = { ...status };
  for (const group of ["control", "memory", "http", "schedule"]) {
    if (saved[group] != null) merged[group] = saved[group];
  }
  return merged;
}

/** 弹窗内的一行状态：写在弹窗里，也带上页面的提示行。 */
function settingsSay(text) {
  settingsNotice = text;
  byId("settings-notice").textContent = text;
  if (text) show(text);
}

function replaceSavedGroup(group, view, session) {
  if (!state.status || !state.draft || state.settingsSession !== session) return;
  savedStatus = { ...savedStatus, [group]: view };
  const nextStatus = { ...state.status };
  const nextDraft = { ...state.draft };
  if (group === "control") {
    nextStatus.control = view;
    nextDraft.control_enabled = view.enabled;
    nextDraft.target_cpu = view.target_cpu;
  } else if (group === "memory") {
    nextStatus.memory = view;
    nextDraft.memory_enabled = view.enabled;
    nextDraft.memory_target = view.target_percent;
  } else if (group === "http") {
    nextStatus.http = view;
    nextDraft.http_enabled = view.enabled;
  } else {
    nextStatus.schedule = view;
    nextDraft.schedule_enabled = view.enabled;
  }
  set({ status: nextStatus, draft: nextDraft, saveErrors: { ...state.saveErrors, [group]: "" } });
}

const putters = { control: setControl, memory: setMemory, http: setHttp, schedule: setSchedule };

async function saveSettings(closeAfter = false) {
  if (state.saving || !state.draft) return;
  if (!state.status) {
    settingsSay("还没有拿到守护进程的状态，稍等一下再保存。");
    return;
  }
  const session = state.settingsSession;
  const patches = patchesFor(state.draft, state.status);
  if (patches.length === 0) {
    settingsSay("没有要保存的修改");
    if (closeAfter) closeSettings();
    return;
  }
  set({ saving: true });
  settingsSay("正在保存…");
  renderStatus();
  let saved = 0;
  let rejected = 0;
  let aborted = null;
  for (const { group, patch } of patches) {
    if (state.settingsSession !== session) return;
    try {
      const view = await putters[group](patch);
      replaceSavedGroup(group, view, session);
      saved += 1;
    } catch (error) {
      if (error.status !== 0) {
        set({ saveErrors: { ...state.saveErrors, [group]: `保存被拒：${error.message}` } });
        rejected += 1;
      } else {
        aborted = error;
        break;
      }
    }
  }
  if (state.settingsSession !== session) return;
  set({ saving: false });
  savedStatus = { control: null, memory: null, http: null, schedule: null };
  renderStatus();
  if (aborted) {
    settingsSay(`保存中断：${aborted.message}；草稿保留`);
  } else if (rejected > 0) {
    settingsSay(`保存完成：${saved} 组成功，${rejected} 组被拒；被拒的修改保留在草稿`);
  } else {
    settingsSay(`已保存 ${saved} 组修改`);
    renderHistory();
  }
  if (closeAfter && !aborted && rejected === 0) {
    if (dirtyGroups(state.draft, state.status).length === 0) closeSettings();
    else pendingSaveClose = true;
  }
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

/** 关闭设置弹窗；关闭生命周期结束时草稿自然丢弃。 */
function closeSettings() {
  byId("settings-modal").close();
}

function requestSettingsClose() {
  if (state.saving) return;
  if (state.draft && dirtyGroups(state.draft, state.status).length > 0) {
    const bar = byId("settings-confirm");
    bar.querySelector("span").textContent = CLOSE_CONFIRM_TEXT;
    bar.hidden = false;
    byId("confirm-keep").focus();
    return;
  }
  closeSettings();
}

function discardDraftAndClose() {
  if (state.saving) return;
  set({ draft: null, saveErrors: {} });
  byId("settings-confirm").hidden = true;
  closeSettings();
}

function discardDraft() {
  set({ draft: draftFrom(state.status), saveErrors: {} });
  byId("settings-confirm").hidden = true;
  settingsSay("");
  renderStatus();
}

/** 设置弹窗打开即建立草稿会话；所有关闭路径都经过未保存确认。 */
function bindSettingsModal() {
  const modal = byId("settings-modal");
  byId("show-settings").addEventListener("click", () => {
    set({ draft: draftFrom(state.status), saveErrors: {}, saving: false, settingsSession: state.settingsSession + 1 });
    byId("settings-confirm").hidden = true;
    settingsSay("");
    renderStatus();
    lockPageScroll(document.documentElement, window.innerWidth);
    modal.showModal();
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
  byId("settings-close").addEventListener("click", requestSettingsClose);
  byId("settings-save").addEventListener("click", () => saveSettings(false));
  byId("settings-discard").addEventListener("click", discardDraft);
  byId("confirm-keep").addEventListener("click", () => { byId("settings-confirm").hidden = true; });
  byId("confirm-discard").addEventListener("click", discardDraftAndClose);
  byId("confirm-save").addEventListener("click", () => saveSettings(true));
  modal.addEventListener("cancel", (event) => {
    if (state.saving) {
      event.preventDefault();
      return;
    }
    if (state.draft && dirtyGroups(state.draft, state.status).length > 0) {
      event.preventDefault();
      requestSettingsClose();
    }
  });
  modal.addEventListener("click", (event) => {
    if (event.target === modal) requestSettingsClose();
  });
  modal.addEventListener("close", () => {
    set({ draft: null, saveErrors: {}, saving: false, settingsSession: state.settingsSession + 1 });
    pendingSaveClose = false;
    savedStatus = { control: null, memory: null, http: null, schedule: null };
    byId("settings-confirm").hidden = true;
    unlockPageScroll(document.documentElement);
  });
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
