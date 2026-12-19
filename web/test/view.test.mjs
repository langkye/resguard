import test from "node:test";
import assert from "node:assert/strict";

import { formatTime } from "../model.mjs";
import {
  chips,
  cpuBand,
  cpuLegend,
  cpuTable,
  eventTable,
  httpControlText,
  memoryBand,
  memoryControlText,
  memoryTable,
  sampledLine,
  tiles,
} from "../view.mjs";

const GIB = 2 ** 30;

/** 一份正常的状态：4 核，整机 CPU 31.2%，目标 30%，worker 两个，内存持有 1 GiB。只写网页会读的字段。 */
function healthy() {
  return {
    ts: new Date(2026, 11, 15, 10, 5, 3).getTime(),
    snapshot: { cpu_total: 31.2, cpu_cores: [10, 20.4, 40, 54.8], mem_total: 8 * GIB, mem_used: 2 * GIB, load_worker: 1.9, load_holder: 0.2 },
    control: { enabled: true, target_cpu: 30, deadband: 5, max_workers: 4, zone: "inside", d: 1.5, workers: 2, saturated: false, suspended: false },
    memory: { enabled: true, target_percent: 40, deadband_percent: 3, phase: "normal", held_bytes: GIB, held_target_bytes: GIB, suspended: false },
    paused: false,
    fail_streak: 0,
    store_degraded: false,
    http: { enabled: true, listen: "127.0.0.1:7788", listening: true },
    uptime_ms: 185_000,
  };
}

/** 改状态里的某一段，给回一份新的。 */
const patched = (status, patch) => ({ ...status, ...patch });
const control = (status, patch) => patched(status, { control: { ...status.control, ...patch } });
const memory = (status, patch) => patched(status, { memory: { ...status.memory, ...patch } });

/** 一条历史线：`count` 个点，每 5 秒一个，CPU 从 10% 走到 90%，内存每个点多用 1 GiB。 */
function line(count) {
  const start = new Date(2026, 11, 15, 10).getTime();
  return Array.from({ length: count }, (_blank, index) => ({
    ts: start + index * 5_000,
    cpu_total: 10 + (80 * index) / (count - 1),
    cpu_min: 0,
    cpu_max: 100,
    mem_used: index * GIB,
    load_worker: 1,
    load_holder: 0.5,
  }));
}

test("the cpu band follows the control target and the memory band only exists while memory control is on", () => {
  const status = healthy();
  assert.deepEqual(cpuBand(status), { target: 30, low: 25, high: 35 });
  assert.deepEqual(memoryBand(status), { target: 40, low: 37, high: 43 });
  // CPU 维持关着，目标线还在：看的人要对照得上
  assert.deepEqual(cpuBand(control(status, { enabled: false })), { target: 30, low: 25, high: 35 });
  assert.equal(memoryBand(memory(status, { enabled: false })), null);
  // 还没有状态：两样都不画
  assert.equal(cpuBand(null), null);
  assert.equal(memoryBand(null), null);
});

test("chips say the state in words and always carry an icon", () => {
  assert.deepEqual(
    chips(healthy()).map(({ tone, icon, text }) => [tone, icon, text]),
    [
      ["good", "✓", "CPU 维持运行，死区内"],
      ["good", "✓", "内存维持运行"],
      ["good", "✓", "存储正常"],
      ["good", "✓", "HTTP 开 127.0.0.1:7788"],
    ],
  );
  const status = healthy();
  const first = (changed) => chips(changed)[0];
  const second = (changed) => chips(changed)[1];
  assert.equal(first(control(status, { enabled: false })).text, "CPU 维持已关闭");
  assert.equal(first(control(status, { saturated: true })).tone, "warning");
  assert.equal(first(control(status, { suspended: true })).text, "崩溃风暴：暂不增加 worker");
  // 采样失败排在最前：这时连崩溃风暴都轮不到说
  assert.equal(first(patched(control(status, { suspended: true }), { paused: true, fail_streak: 4 })).text, "采样连续失败 4 次，暂不增减");
  assert.equal(second(memory(status, { suspended: true })).tone, "critical");
  assert.equal(second(memory(status, { phase: "floor-tripped" })).tone, "warning");
  assert.equal(second(memory(status, { phase: "backoff" })).text, "内存安全底线触发后已回到恢复线，等待重填");
  assert.equal(second(memory(status, { phase: "recovering" })).tone, "warning");
  assert.equal(chips(patched(status, { store_degraded: true }))[2].tone, "critical");
  // 还没有状态：一句话，不装样子
  assert.deepEqual(chips(null), [{ tone: "neutral", icon: "…", text: "还没拿到守护进程的状态" }]);
});

test("tiles read like the TUI header and name the commanded hold when it differs from the real one", () => {
  const status = healthy();
  assert.deepEqual(tiles(status), [
    { label: "整机 CPU", value: "31.2%", note: "目标 30.0% ±5.0%" },
    { label: "ResGuard 自身", value: "2.1%", note: "worker 1.9%，holder 0.2%" },
    { label: "worker", value: "2 / 4", note: "预算 1.50" },
    { label: "已用内存", value: "25.0%", note: "目标 40.0%，持有 1.0 GiB" },
  ]);
  // M4：实际驻留只有命令的一半
  assert.equal(tiles(memory(status, { held_bytes: GIB / 2 }))[3].note, "目标 40.0%，持有 512.0 MiB（命令 1.0 GiB）");
  assert.equal(tiles(memory(status, { held_bytes: 0 }))[3].note, "目标 40.0%");
  const off = memory(control(status, { enabled: false, saturated: true }), { enabled: false });
  assert.deepEqual(
    tiles(off).map(({ note }) => note),
    ["控制已关闭（目标 30.0% ±5.0%）", "worker 1.9%，holder 0.2%", "预算 1.50，饱和：worker 已到上限", "维持已关闭"],
  );
  // 还没有采样、还没有状态：读数是破折号
  assert.deepEqual(tiles(patched(status, { snapshot: null })).map(({ value, note }) => [value, note]), Array(4).fill(["—", "还没有采样"]));
  assert.deepEqual(tiles(null), [{ label: "整机 CPU", value: "—", note: "还没拿到守护进程的状态" }]);
});

test("the table view keeps both ends, caps at fifty rows and lists the newest first", () => {
  const points = line(249);
  const { columns, rows } = cpuTable(points);
  assert.deepEqual(columns, ["时间", "整机 CPU %", "ResGuard 自身 %"]);
  const times = rows.map((row) => row[0]);
  assert.ok(rows.length <= 50, `列了 ${rows.length} 行`);
  assert.equal(times[0], formatTime(points[248].ts));
  assert.equal(times.at(-1), formatTime(points[0].ts));
  assert.ok(times.every((time, index) => index === 0 || times[index - 1] > time), "不是新的在前");
  // 点不多时一个不落
  const three = line(3);
  assert.deepEqual(cpuTable(three).rows, [
    [formatTime(three[2].ts), "90.0%", "1.5%"],
    [formatTime(three[1].ts), "50.0%", "1.5%"],
    [formatTime(three[0].ts), "10.0%", "1.5%"],
  ]);
  assert.deepEqual(cpuTable([]), { columns: ["时间", "整机 CPU %", "ResGuard 自身 %"], rows: [] });
  const four = line(4);
  assert.deepEqual(memoryTable(four, 8 * GIB), {
    columns: ["时间", "已用内存 %"],
    rows: [
      [formatTime(four[3].ts), "37.5%"],
      [formatTime(four[2].ts), "25.0%"],
      [formatTime(four[1].ts), "12.5%"],
      [formatTime(four[0].ts), "0.0%"],
    ],
  });
  // 内存总量还不知道：百分比是破折号
  assert.deepEqual(memoryTable(four.slice(0, 1), 0).rows, [[formatTime(four[0].ts), "—"]]);
});

test("events stay newest first with their kind in words", () => {
  const events = [
    { ts: new Date(2026, 11, 15, 10, 5, 3).getTime(), kind: "control", message: "CPU 维持目标改为 35%" },
    { ts: new Date(2026, 11, 15, 10, 4).getTime(), kind: "weird", message: "认不得的级别原样写" },
  ];
  assert.deepEqual(eventTable(events), {
    columns: ["时间", "级别", "内容"],
    rows: [
      ["2026-12-15 10:05:03", "控制", "CPU 维持目标改为 35%"],
      ["2026-12-15 10:04:00", "weird", "认不得的级别原样写"],
    ],
  });
});

test("schedule states describe active, waiting, expired and disabled plans", async () => {
  const { scheduleControlText } = await import("../view.mjs");
  assert.match(scheduleControlText(null), /未配置运行计划/);
  const next = new Date(2026, 11, 20, 8).getTime();
  const schedule = { enabled: true, active: false, expired: false, trigger: "every 2h", duration_ms: 900_000, next_ms: next, end_ms: next };
  assert.match(scheduleControlText(schedule), /every 2h/);
  assert.match(scheduleControlText(schedule), /2026-12-20 08:00:00/);
  assert.match(scheduleControlText({ ...schedule, active: true }), /活跃（至/);
  assert.match(scheduleControlText({ ...schedule, expired: true }), /已过期/);
  assert.match(scheduleControlText({ ...schedule, enabled: false, overridden: true }), /已停用.*修改未写回/);
  const rows = chips({ ...healthy(), schedule });
  assert.ok(rows.some(c => /计划窗口外/.test(c.text)));
  assert.match(rows[0].text, /计划窗口外/);
  assert.match(rows[1].text, /计划窗口外/);
});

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

test("the page head says when the status was taken and how long the daemon has run", () => {
  assert.equal(sampledLine(healthy()), "采样时间 2026-12-15 10:05:03   运行 3 分 05 秒");
  assert.equal(sampledLine(null), "还没拿到守护进程的状态");
  // 图例的四项与 TUI 相同；死区是虚线
  assert.deepEqual(cpuLegend({ machine: "#257de0", own: "#f47230", reference: "#666666" }), [
    { label: "整机", color: "#257de0" },
    { label: "ResGuard 自身", color: "#f47230" },
    { label: "目标", color: "#666666" },
    { label: "死区", color: "#666666", dashed: true },
  ]);
});
