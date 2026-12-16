import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";

import { CHART_HEIGHT, chartOptions, dashedLine, fillBand, pointerInFrame, tooltipPosition } from "../chart.mjs";
import { coresTitle, meters } from "../cores.mjs";

/** `web/vendor/` 下两个运行时文件：uPlot 1.6.32 发布包里的原样，不许手改（执行约定第七条）。 */
const VENDOR = [
  ["uplot.iife.min.js", "19c8d4c6ad88929a79f4ae49d6f7161566dfd0ba3d15cc495e974f787eb78f1f"],
  ["uplot.min.css", "df630c6a8d6f8eeaff264b50f73ce5b114f646ffd9a0bb74f049b0a00135fa04"],
];

/** 假的 uPlot 实例：画布上的每个调用、每次赋值都记下来。纵轴 0 在图区底（y = 100），100 在顶（y = 0）。 */
function fakePlot() {
  const calls = [];
  const ctx = new Proxy(
    {},
    {
      get: (_target, name) => (...args) => {
        calls.push([name, ...args]);
      },
      set: (_target, name, value) => {
        calls.push([name, value]);
        return true;
      },
    },
  );
  const u = {
    ctx,
    bbox: { left: 10, top: 5, width: 200, height: 100 },
    valToPos: (value) => 100 - value,
    cursor: { left: 60, top: 70 },
  };
  return { u, calls };
}

const spec = {
  width: 800,
  height: CHART_HEIGHT,
  from: 0,
  to: 900_000,
  band: () => ({ target: 30, low: 25, high: 35 }),
  reference: "#666666",
  grid: "#e7e7e7",
  axis: "#c2c2c2",
  surface: "#ffffff",
  pxRatio: 2,
};
const series = [
  { label: "整机", color: "#257de0", format: (value) => `${value}%` },
  { label: "ResGuard 自身", color: "#f47230", format: (value) => `${value}%` },
];

test("the vendored uplot files are exactly the published ones", () => {
  for (const [name, sha256] of VENDOR) {
    const bytes = readFileSync(new URL(`../vendor/${name}`, import.meta.url));
    assert.equal(createHash("sha256").update(bytes).digest("hex"), sha256, `${name} 与 uPlot 1.6.32 发布包里的不一致`);
  }
});

test("options pin both axes and draw each series in its own color", () => {
  const onCursor = () => {};
  const options = chartOptions({ ...spec, series, onCursor });
  // 时间戳是毫秒：uPlot 默认按秒理解横轴
  assert.equal(options.ms, 1);
  assert.deepEqual(options.scales, { x: { min: 0, max: 900_000 }, y: { range: [0, 100] } });
  assert.equal(options.legend.show, false);
  assert.deepEqual(options.series, [
    { label: "时间" },
    { label: "整机", stroke: "#257de0", width: 2, points: { show: false } },
    { label: "ResGuard 自身", stroke: "#f47230", width: 2, points: { show: false } },
  ]);
  // 拖动不缩放；指针有落点、没有十字线
  assert.deepEqual(options.cursor.drag, { setScale: false, x: false, y: false });
  assert.deepEqual([options.cursor.show, options.cursor.x, options.cursor.y, options.cursor.points.show], [true, false, false, true]);
  assert.deepEqual(options.hooks.setCursor, [onCursor]);
});

test("the band lies under the lines and the target is a dashed line on top", () => {
  const { hooks } = chartOptions({ ...spec, series, onCursor: () => {} });
  const band = fakePlot();
  hooks.drawAxes[0](band.u);
  assert.deepEqual(band.calls, [
    ["fillStyle", "rgba(102, 102, 102, 0.12)"],
    ["fillRect", 10, 65, 200, 10],
  ]);
  const line = fakePlot();
  hooks.draw[0](line.u);
  assert.deepEqual(line.calls, [
    ["strokeStyle", "#666666"],
    ["lineWidth", 3],
    ["setLineDash", [10, 8]],
    ["beginPath"],
    ["moveTo", 10, 70],
    ["lineTo", 210, 70],
    ["stroke"],
    ["setLineDash", []],
  ]);
  // 还没有状态时两样都不画
  const bare = fakePlot();
  const { hooks: none } = chartOptions({ ...spec, series, band: () => null, onCursor: () => {} });
  none.drawAxes[0](bare.u);
  none.draw[0](bare.u);
  assert.deepEqual(bare.calls, []);
});

test("axis labels are strings: local times that grow seconds or a date as the ticks ask", () => {
  const { axes } = chartOptions({ ...spec, series, onCursor: () => {} });
  const ms = new Date(2026, 11, 15, 10, 5, 3).getTime();
  // uPlot 拿到什么就画什么（`"" + val`）：给对象会画出一排 `[object Object]`
  const labels = (stepMs) => axes[0].values(null, [ms, ms + stepMs], 0, 60, stepMs);
  assert.deepEqual(labels(15_000), ["10:05:03", "10:05:18"]);
  assert.deepEqual(labels(60_000), ["10:05", "10:06"]);
  assert.deepEqual(labels(1_800_000), ["12-15 10:05", "12-15 10:35"]);
  assert.deepEqual(axes[1].values(null, [0, 50, 100], 1, 60, 50), ["0%", "50%", "100%"]);
  // 5 分钟的时间窗在宽屏上刻度只有十几秒：刻度之间要留得下带秒的时刻
  assert.equal(axes[0].space, 64);
});

test("the tooltip sits beside the pointer and stays inside the frame", () => {
  const frame = { width: 600, height: 240 };
  const tip = { width: 120, height: 60 };
  // 默认在指针右边，上下居中
  assert.deepEqual(tooltipPosition(frame, tip, { left: 100, top: 120 }), { left: 112, top: 90 });
  // 右边放不下：挪到左边
  assert.deepEqual(tooltipPosition(frame, tip, { left: 550, top: 120 }), { left: 418, top: 90 });
  // 贴着上下边：夹回图框之内
  assert.deepEqual(tooltipPosition(frame, tip, { left: 100, top: 10 }), { left: 112, top: 0 });
  assert.deepEqual(tooltipPosition(frame, tip, { left: 100, top: 235 }), { left: 112, top: 180 });
  // 图框比提示框还窄：贴着左边放，不出框
  assert.deepEqual(tooltipPosition({ width: 100, height: 240 }, tip, { left: 10, top: 120 }), { left: 0, top: 90 });
  // uPlot 的指针坐标相对绘图区：加上绘图区在图框里的偏移
  const { u } = fakePlot();
  assert.deepEqual(pointerInFrame(u, 2), { left: 65, top: 72.5 });
});

test("every core gets a whole-number percent inside zero to one hundred", () => {
  assert.deepEqual(
    meters([0, 12.4, 99.6, 150, -3]),
    [
      { index: 0, percent: 0 },
      { index: 1, percent: 12 },
      { index: 2, percent: 100 },
      { index: 3, percent: 100 },
      { index: 4, percent: 0 },
    ],
  );
  assert.deepEqual(meters([]), []);
  assert.equal(coresTitle([1, 2, 3]), "各核 CPU（3 个）");
});
