import test from "node:test";
import assert from "node:assert/strict";

import {
  DEFAULT_WINDOW,
  WINDOWS,
  cpuRows,
  dirtyGroups,
  draftFrom,
  formatAxisTime,
  formatBytes,
  formatDuration,
  formatPercent,
  formatTime,
  memoryRows,
  nextTarget,
  parseRange,
  patchesFor,
  toLocalInput,
  windowRange,
} from "../model.mjs";

test("windows match the tui keys and the default is fifteen minutes", () => {
  assert.deepEqual(WINDOWS.map((window) => window.id), ["min5", "min15", "hour1", "hour6", "day24"]);
  assert.deepEqual(WINDOWS.map((window) => window.ms), [300_000, 900_000, 3_600_000, 21_600_000, 86_400_000]);
  assert.equal(DEFAULT_WINDOW, "min15");
  assert.deepEqual(windowRange("hour1", 10_000_000), [6_400_000, 10_000_000]);
  // 认不得的窗口按默认的算
  assert.deepEqual(windowRange("nope", 10_000_000), windowRange("min15", 10_000_000));
});

test("a custom range needs two real times in order", () => {
  const from = new Date(2026, 11, 15, 9).getTime();
  const to = new Date(2026, 11, 15, 10).getTime();
  // 输入框给的是本地时间
  assert.deepEqual(parseRange("2026-12-15T09:00", "2026-12-15T10:00"), { ok: true, from, to });
  assert.deepEqual(parseRange("", "2026-12-15T10:00"), { ok: false, reason: "请把起始和结束时间都填上" });
  assert.deepEqual(parseRange("2026-12-15T10:00", "2026-12-15T09:00"), { ok: false, reason: "起始时间要早于结束时间" });
});

test("history becomes columns with resguard's own share added up", () => {
  const points = [
    { ts: 1_000, cpu_total: 30.5, cpu_min: 30, cpu_max: 31, mem_used: 2_000, load_worker: 3.5, load_holder: 0.5 },
    { ts: 2_000, cpu_total: 40, cpu_min: 40, cpu_max: 40, mem_used: 4_000, load_worker: 10, load_holder: 0 },
  ];
  assert.deepEqual(cpuRows(points), [
    [1_000, 2_000],
    [30.5, 40],
    [4, 10],
  ]);
  assert.deepEqual(memoryRows(points, 8_000), [
    [1_000, 2_000],
    [25, 50],
  ]);
  assert.deepEqual(memoryRows(points, 0), [[], []]);
});

test("bytes durations and percents read like the command line", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(1023), "1023 B");
  assert.equal(formatBytes(1_536), "1.5 KiB");
  assert.equal(formatBytes(3 * 2 ** 20), "3.0 MiB");
  assert.equal(formatBytes(2 ** 30 + 512 * 2 ** 20), "1.5 GiB");
  assert.equal(formatBytes(2 ** 40), "1.0 TiB");
  assert.equal(formatDuration(0), "0 秒");
  assert.equal(formatDuration(45_999), "45 秒");
  assert.equal(formatDuration(185_000), "3 分 05 秒");
  assert.equal(formatDuration(7_380_000), "2 小时 03 分");
  assert.equal(formatDuration(100_800_000), "1 天 4 小时");
  assert.equal(formatDuration(-5_000), "0 秒");
  assert.equal(formatPercent(30.04), "30.0%");
  assert.equal(formatPercent(31.26), "31.3%");
});

test("times are shown in local time and axis labels grow a date as the ticks spread out", () => {
  const ms = new Date(2026, 11, 15, 10, 5, 3).getTime();
  assert.equal(formatTime(ms), "2026-12-15 10:05:03");
  assert.equal(toLocalInput(ms), "2026-12-15T10:05");
  // 15 秒一个刻度：写出秒；1 分钟与 5 分钟：只写时分；30 分钟：带上日期；2 天：只有日期
  assert.equal(formatAxisTime(ms, 15_000), "10:05:03");
  assert.equal(formatAxisTime(ms, 60_000), "10:05");
  assert.equal(formatAxisTime(ms, 5 * 60_000), "10:05");
  assert.equal(formatAxisTime(ms, 30 * 60_000), "12-15 10:05");
  assert.equal(formatAxisTime(ms, 2 * 24 * 60 * 60_000), "12-15");
});

test("the target walks integer steps inside the daemon's bounds", () => {
  // 边界来自守护进程的 target_bounds（单一来源）：死区与目标软上限已在守护进程一侧并好
  const cpu = { low: 6, high: 90 };
  assert.equal(nextTarget(30, cpu, 1), 31);
  assert.equal(nextTarget(30, cpu, -1), 29);
  assert.equal(nextTarget(89, cpu, 1), 90);
  assert.equal(nextTarget(90, cpu, 1), null, "上界（软上限并进来）：按钮该灰");
  assert.equal(nextTarget(90, cpu, -1), 89);
  assert.equal(nextTarget(6, cpu, -1), null, "下界（死区导出）");
  assert.equal(nextTarget(6, cpu, 1), 7);
  // 内存目标走同一条路，边界换成内存那份
  const memory = { low: 1, high: 80 };
  assert.equal(nextTarget(40, memory, 1), 41);
  assert.equal(nextTarget(80, memory, 1), null);
  assert.equal(nextTarget(1, memory, -1), null);
});

test("fractional file targets snap to integers on the first step", () => {
  const bounds = { low: 6, high: 90 };
  assert.equal(nextTarget(30.5, bounds, 1), 31);
  assert.equal(nextTarget(30.5, bounds, -1), 30);
});

test("without bounds the stepping is inert", () => {
  // 旧应答缺 target_bounds：没有本地兜底公式，步进不可用
  assert.equal(nextTarget(30, null, 1), null);
  assert.equal(nextTarget(30, undefined, -1), null);
  assert.equal(nextTarget(30, {}, 1), null);
});

test("the settings draft snapshots six fields and leaves an absent schedule empty", () => {
  const status = {
    control: { enabled: true, target_cpu: 30 },
    memory: { enabled: false, target_percent: 40 },
    http: { enabled: true },
    schedule: null,
  };
  assert.deepEqual(draftFrom(status), {
    control_enabled: true,
    target_cpu: 30,
    memory_enabled: false,
    memory_target: 40,
    http_enabled: true,
    schedule_enabled: null,
  });
  assert.deepEqual(draftFrom(null), {
    control_enabled: null,
    target_cpu: null,
    memory_enabled: null,
    memory_target: null,
    http_enabled: null,
    schedule_enabled: null,
  });
});

test("dirty groups and patches follow the fixed control memory http schedule order", () => {
  const status = {
    control: { enabled: true, target_cpu: 30 },
    memory: { enabled: true, target_percent: 40 },
    http: { enabled: true },
    schedule: { enabled: true },
  };
  const draft = {
    ...draftFrom(status),
    control_enabled: false,
    target_cpu: 31,
    memory_target: 41,
    http_enabled: false,
    schedule_enabled: false,
  };
  assert.deepEqual(dirtyGroups(draft, status), ["control", "memory", "http", "schedule"]);
  assert.deepEqual(patchesFor(draft, status), [
    { group: "control", path: "/api/control", patch: { enabled: false, target_cpu: 31 } },
    { group: "memory", path: "/api/memory", patch: { target_percent: 41 } },
    { group: "http", path: "/api/http", patch: { enabled: false } },
    { group: "schedule", path: "/api/schedule", patch: { enabled: false } },
  ]);
});

test("a null draft field is absent rather than a null PUT", () => {
  const status = {
    control: { enabled: true, target_cpu: 30 },
    memory: { enabled: true, target_percent: 40 },
    http: { enabled: true },
    schedule: { enabled: true },
  };
  const draft = { ...draftFrom(null), target_cpu: 31 };
  assert.deepEqual(dirtyGroups(draft, status), ["control"]);
  assert.deepEqual(patchesFor(draft, status), [
    { group: "control", path: "/api/control", patch: { target_cpu: 31 } },
  ]);
  assert.deepEqual(patchesFor(draftFrom(null), status), []);
});

test("unchanged fields and a missing schedule are omitted from the save plan", () => {
  const status = {
    control: { enabled: true, target_cpu: 30 },
    memory: { enabled: true, target_percent: 40 },
    http: { enabled: true },
    schedule: null,
  };
  const draft = { ...draftFrom(status), memory_enabled: false };
  assert.deepEqual(dirtyGroups(draft, status), ["memory"]);
  assert.deepEqual(patchesFor(draft, status), [
    { group: "memory", path: "/api/memory", patch: { enabled: false } },
  ]);
});
