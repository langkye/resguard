// CSV 导出（规格 §5.4）：把一个区间的历史点写成表格软件能直接打开的文本。
// 数值保持原值、时间写成 UTC——导出的东西是拿来做事后分析的，不能带着显示用的舍入。

/** 表头。字段的顺序与 `HistoryPointDto` 一致。 */
const HEADER = ["时间（UTC）", "整机 CPU %", "整机 CPU 最低 %", "整机 CPU 最高 %", "已用内存（字节）", "worker 贡献 %", "holder 贡献 %"];

const pad = (part) => String(part).padStart(2, "0");

/** 一个字段：带逗号、引号或换行时用引号包起来，引号本身写成两个（RFC 4180）。 */
export function csvField(value) {
  const text = String(value);
  return /[",\r\n]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

/** 文件名里的时间戳：`YYYYMMDD-HHmm`，本地时间。 */
function stamp(ms) {
  const date = new Date(ms);
  return `${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}`;
}

/** 导出文件的名字：带上区间，两次导出不会互相覆盖。 */
export function exportFileName(from, to) {
  return `resguard-${stamp(from)}_${stamp(to)}.csv`;
}

/** 历史点 → CSV 文本：UTF-8 BOM（Excel 靠它认出 UTF-8）、CRLF 行尾、按时间从早到晚。 */
export function historyCsv(points) {
  const rows = [...points]
    .sort((a, b) => a.ts - b.ts)
    .map((point) => [new Date(point.ts).toISOString(), point.cpu_total, point.cpu_min, point.cpu_max, point.mem_used, point.load_worker, point.load_holder]);
  return `\uFEFF${[HEADER, ...rows].map((row) => row.map(csvField).join(",")).join("\r\n")}\r\n`;
}
