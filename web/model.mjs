// 网页的数据逻辑：时间窗、历史点拆列、格式化。只做计算，不碰 DOM，能在 Node 里单独测。
// 字段名与 API 的 JSON 一致（子计划 3 的 `HistoryPointDto`、`StatusResponse`）。

/** 时间窗预设，与 TUI 的 `1`–`5` 一一对应（Task 36 的 `Window`）。 */
export const WINDOWS = [
  { id: "min5", label: "5 分钟", ms: 5 * 60_000 },
  { id: "min15", label: "15 分钟", ms: 15 * 60_000 },
  { id: "hour1", label: "1 小时", ms: 60 * 60_000 },
  { id: "hour6", label: "6 小时", ms: 6 * 60 * 60_000 },
  { id: "day24", label: "24 小时", ms: 24 * 60 * 60_000 },
];

/** 默认时间窗，与 TUI 相同。 */
export const DEFAULT_WINDOW = "min15";

/** 一分钟。轴上刻度不到一分钟时要写出秒。 */
const MINUTE = 60_000;
/** 半小时。刻度不短于它时要写出日期。 */
const HALF_HOUR = 30 * MINUTE;
/** 一天。刻度不短于它时只写日期：隔这么远的两个刻度，时分是多余的。 */
const DAY = 24 * 60 * MINUTE;

const BYTE_UNITS = [
  ["TiB", 2 ** 40],
  ["GiB", 2 ** 30],
  ["MiB", 2 ** 20],
  ["KiB", 2 ** 10],
];

const pad = (part) => String(part).padStart(2, "0");

const windowById = (id) => WINDOWS.find((candidate) => candidate.id === id);

/** 某个时间窗现在对应的区间 `[from, to]`（Unix 毫秒）。认不得的 `id` 按默认窗算。 */
export function windowRange(id, now) {
  const wanted = windowById(id) ?? windowById(DEFAULT_WINDOW);
  return [now - wanted.ms, now];
}

/** 「起始」「结束」两个输入框的值（`datetime-local` 的格式，本地时间）→ 区间。填得不完整或有矛盾时给出原因。 */
export function parseRange(fromValue, toValue) {
  const from = new Date(fromValue).getTime();
  const to = new Date(toValue).getTime();
  if (!Number.isFinite(from) || !Number.isFinite(to)) return { ok: false, reason: "请把起始和结束时间都填上" };
  if (from >= to) return { ok: false, reason: "起始时间要早于结束时间" };
  return { ok: true, from, to };
}

/** 历史点 → uPlot 的列式数据 `[时间, 整机 CPU %, ResGuard 自身 %]`。自身贡献 = worker + holder（定案 H2）。 */
export function cpuRows(points) {
  return [
    points.map((point) => point.ts),
    points.map((point) => point.cpu_total),
    points.map((point) => point.load_worker + point.load_holder),
  ];
}

/** 历史点 → `[时间, 已用内存 %]`。还不知道内存总量时没有可画的。 */
export function memoryRows(points, memTotal) {
  if (!(memTotal > 0)) return [[], []];
  return [points.map((point) => point.ts), points.map((point) => (100 * point.mem_used) / memTotal)];
}

/** 字节数：够上一级就换单位，留一位小数。与命令行、TUI 同一种读法。 */
export function formatBytes(bytes) {
  const unit = BYTE_UNITS.find(([_, size]) => bytes >= size);
  if (!unit) return `${bytes} B`;
  return `${(bytes / unit[1]).toFixed(1)} ${unit[0]}`;
}

/** 时长，读起来像钟表：`45 秒`、`3 分 05 秒`、`2 小时 03 分`、`1 天 4 小时`。 */
export function formatDuration(ms) {
  const total = Math.max(0, Math.floor(ms / 1000));
  const days = Math.floor(total / 86_400);
  const hours = Math.floor((total % 86_400) / 3_600);
  const minutes = Math.floor((total % 3_600) / 60);
  const seconds = total % 60;
  if (days > 0) return `${days} 天 ${hours} 小时`;
  if (hours > 0) return `${hours} 小时 ${pad(minutes)} 分`;
  if (minutes > 0) return `${minutes} 分 ${pad(seconds)} 秒`;
  return `${seconds} 秒`;
}

/** 百分比，一位小数。 */
export function formatPercent(value) {
  return `${value.toFixed(1)}%`;
}

/** 本地时间 `YYYY-MM-DD HH:MM:SS`，与命令行输出一致。 */
export function formatTime(ms) {
  const date = new Date(ms);
  return `${toLocalInput(ms).slice(0, 10)} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** `datetime-local` 输入框要的格式：`YYYY-MM-DDTHH:mm`，本地时间。 */
export function toLocalInput(ms) {
  const date = new Date(ms);
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/**
 * 横轴刻度上的时间，本地时间。写多细看相邻两个刻度隔多久（`stepMs`）：
 * 不到一分钟写出秒，不到半小时只写时分，不到一天带上日期，再长只写日期。
 */
export function formatAxisTime(ms, stepMs) {
  const date = new Date(ms);
  const time = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  if (stepMs < MINUTE) return `${time}:${pad(date.getSeconds())}`;
  if (stepMs < HALF_HOUR) return time;
  const day = toLocalInput(ms).slice(5, 10);
  return stepMs < DAY ? `${day} ${time}` : day;
}

/** 目标挪一步（一个百分点）。边界来自守护进程下发的 `target_bounds`（单一来源，已把死区
 * 与目标软上限并在一起）：应答没带边界、或下一步出界时返回 `null`——按钮这时应该是灰的、
 * 请求不该发，端上不自带兜底公式。分数目标（只能来自配置文件里的值）第一步就归整到整数。 */
export function nextTarget(target, bounds, step) {
  if (!bounds) return null;
  const candidate = step > 0 ? Math.floor(target) + 1 : Math.ceil(target) - 1;
  return candidate >= bounds.low && candidate <= bounds.high ? candidate : null;
}

/**
 * 从一次状态应答建立设置弹窗的草稿快照。`null` 表示守护进程没有这项状态，
 * 例如没有配置运行计划；它不会被当成可保存的修改。
 */
export function draftFrom(status) {
  return {
    control_enabled: status?.control?.enabled ?? null,
    target_cpu: status?.control?.target_cpu ?? null,
    memory_enabled: status?.memory?.enabled ?? null,
    memory_target: status?.memory?.target_percent ?? null,
    http_enabled: status?.http?.enabled ?? null,
    schedule_enabled: status?.schedule?.enabled ?? null,
  };
}

const GROUPS = ["control", "memory", "http", "schedule"];

const groupChanged = (draft, status, group) => {
  if (!draft || !status) return false;
  if (group === "control") {
    return status.control != null
      && ((draft.control_enabled != null && draft.control_enabled !== status.control.enabled)
        || (draft.target_cpu != null && draft.target_cpu !== status.control.target_cpu));
  }
  if (group === "memory") {
    return status.memory != null
      && ((draft.memory_enabled != null && draft.memory_enabled !== status.memory.enabled)
        || (draft.memory_target != null && draft.memory_target !== status.memory.target_percent));
  }
  if (group === "http") return status.http != null && draft.http_enabled != null && draft.http_enabled !== status.http.enabled;
  return status.schedule != null && draft.schedule_enabled != null && draft.schedule_enabled !== status.schedule.enabled;
};

/** 返回有未保存改动的组，顺序就是保存请求的顺序。 */
export function dirtyGroups(draft, status) {
  return GROUPS.filter((group) => groupChanged(draft, status, group));
}

/**
 * 生成固定顺序的组补丁。每个元素只有一个 PUT 所需的 `path` 与 `patch`，
 * 空组被省略；组内只带实际变化的字段。
 */
export function patchesFor(draft, status) {
  if (!status) return [];
  const patches = [];
  if (groupChanged(draft, status, "control")) {
    const patch = {};
    if (draft.control_enabled != null && draft.control_enabled !== status.control.enabled) patch.enabled = draft.control_enabled;
    if (draft.target_cpu != null && draft.target_cpu !== status.control.target_cpu) patch.target_cpu = draft.target_cpu;
    patches.push({ group: "control", path: "/api/control", patch });
  }
  if (groupChanged(draft, status, "memory")) {
    const patch = {};
    if (draft.memory_enabled != null && draft.memory_enabled !== status.memory.enabled) patch.enabled = draft.memory_enabled;
    if (draft.memory_target != null && draft.memory_target !== status.memory.target_percent) patch.target_percent = draft.memory_target;
    patches.push({ group: "memory", path: "/api/memory", patch });
  }
  if (groupChanged(draft, status, "http")) {
    patches.push({ group: "http", path: "/api/http", patch: { enabled: draft.http_enabled } });
  }
  if (groupChanged(draft, status, "schedule")) {
    patches.push({ group: "schedule", path: "/api/schedule", patch: { enabled: draft.schedule_enabled } });
  }
  return patches;
}
