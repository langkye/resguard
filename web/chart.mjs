// 趋势图（uPlot 1.6.32，由 index.html 当普通脚本先加载，全局是 `window.uPlot`）。
// 画布上认不了 CSS 变量，颜色和字体都由调用方传具体的值进来（app 从样式表读出来）。
// `chartOptions`、`fillBand`、`dashedLine`、`withAlpha`、`pointerInFrame`、`tooltipPosition` 只做计算，能在 Node 里测；
// 碰 DOM 的只有 `mountChart`。

import { el } from "./dom.mjs";
import { formatAxisTime, formatTime } from "./model.mjs";

/** 字体栈。与样式表里的正文相同，但画布上只能写死。 */
const FONT_STACK = `system-ui, -apple-system, "Segoe UI", sans-serif`;
/** 轴上刻度文字的字号（CSS 像素）。uPlot 的默认值是 6px，太小。 */
const AXIS_FONT = `11px ${FONT_STACK}`;
/** 横轴留出的高度、纵轴留出的宽度（CSS 像素）：放得下一行刻度文字。 */
const X_AXIS_HEIGHT = 24;
const Y_AXIS_WIDTH = 40;
/** 横轴两个刻度之间至少隔这么宽（CSS 像素）：放得下 `HH:MM:SS`，相邻的刻度文字不贴在一起。 */
const X_TICK_SPACE = 64;

/** 数据线宽、目标线线宽与虚线（CSS 像素）。 */
const LINE_WIDTH = 2;
const REFERENCE_WIDTH = 1.5;
const REFERENCE_DASH = [5, 4];
/** 死区带的不透明度。 */
const BAND_ALPHA = 0.12;
/** 指针到提示框的间距（CSS 像素）。 */
const TOOLTIP_GAP = 12;

/** 图的高（CSS 像素）。宽跟着容器走。 */
export const CHART_HEIGHT = 260;

/**
 * 横轴刻度的文字。uPlot 按整点取刻度、按本地时间对齐；自带的文字是英文格式（`Feb 29 12:56`），
 * 所以自己写。它要的是字符串数组，第 i 个对应第 i 个刻度。
 */
function timeLabels(_u, ticks, _axisIndex, _space, stepMs) {
  return ticks.map((ts) => formatAxisTime(ts, stepMs));
}

/** 纵轴刻度的文字。 */
function percentLabels(_u, ticks) {
  return ticks.map((value) => `${value}%`);
}

/** `#rrggbb` → `rgba(r, g, b, a)`：半透明的带子要用墨色的分量。 */
export function withAlpha(hex, alpha) {
  const [red, green, blue] = [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));
  return `rgba(${red}, ${green}, ${blue}, ${alpha})`;
}

/**
 * uPlot 的配置：横轴固定在 `[from, to]`，纵轴固定 0–100%，不要 uPlot 自带的图例（页面自己画成文字）。
 *
 * @param object spec
 * @param number spec.width      画布宽（CSS 像素）
 * @param number spec.height     画布高（CSS 像素）
 * @param number spec.from       区间起点（Unix 毫秒）
 * @param number spec.to         区间终点
 * @param {{ label: string, color: string, format: (value: number) => string }[]} spec.series
 *   数据线，数组顺序就是画的先后；`format` 用在提示框里
 * @param {() => ({ target: number, low: number, high: number } | null)} spec.band
 *   目标线与死区带。每次重画时现问一次——目标是会改的
 * @param {string} spec.reference 目标线与死区带的墨色（`#rrggbb`）
 * @param {string} spec.grid     网格线颜色
 * @param {string} spec.axis     轴线与刻度文字的颜色
 * @param {string} spec.surface  图面颜色：指针落点的一圈留白
 * @param {number} spec.pxRatio  设备像素比（`uPlot.pxRatio`）
 * @param {(u: object) => void} spec.onCursor 指针移动时的回调
 */
export function chartOptions(spec) {
  const { width, height, from, to, series, band, reference, grid, axis, surface, pxRatio, onCursor } = spec;
  return {
    width,
    height,
    // 时间戳是毫秒。uPlot 默认按秒理解横轴，不注明的话刻度全错
    ms: 1,
    legend: { show: false },
    scales: { x: { min: from, max: to }, y: { range: [0, 100] } },
    axes: [
      { stroke: axis, grid: { show: false }, ticks: { show: false }, font: AXIS_FONT, size: X_AXIS_HEIGHT, space: X_TICK_SPACE, values: timeLabels },
      { stroke: axis, grid: { stroke: grid, width: 1 }, ticks: { show: false }, font: AXIS_FONT, size: Y_AXIS_WIDTH, values: percentLabels },
    ],
    // 第一项是横轴自己的说明，uPlot 的惯例
    series: [{ label: "时间" }, ...series.map(({ label, color }) => ({ label, stroke: color, width: LINE_WIDTH, points: { show: false } }))],
    cursor: {
      show: true,
      // 十字线不要：时间与读数都写在提示框里
      x: false,
      y: false,
      // 落点是一个空心的圆：停在哪个时刻、压着哪条线，一眼看得出
      points: { show: true, size: 8, width: 2, stroke: surface },
      // 拖动不缩放：区间由页面上方的预设与输入框决定
      drag: { setScale: false, x: false, y: false },
    },
    hooks: {
      // 轴画完、数据线还没画：带子垫在线的下面
      drawAxes: [(u) => fillBand(u, band(), reference)],
      // 全部画完：目标线压在最上面
      draw: [(u) => dashedLine(u, band()?.target ?? null, reference, pxRatio)],
      setCursor: [onCursor],
    },
  };
}

/** 死区带：垫在数据线下面的浅色横带。`band` 为空（还没拿到状态）就什么都不画。
 * uPlot 的画布坐标是设备像素，`bbox` 与 `valToPos(…, true)` 给的就是。 */
export function fillBand(u, band, color) {
  if (!band) return;
  const { ctx, bbox } = u;
  const top = u.valToPos(band.high, "y", true);
  const bottom = u.valToPos(band.low, "y", true);
  ctx.fillStyle = withAlpha(color, BAND_ALPHA);
  ctx.fillRect(bbox.left, top, bbox.width, bottom - top);
}

/** 目标线：横贯图区的虚线。线宽与虚线按设备像素比放大。`value` 为空就不画。 */
export function dashedLine(u, value, color, pxRatio) {
  if (value == null) return;
  const { ctx, bbox } = u;
  const y = u.valToPos(value, "y", true);
  ctx.strokeStyle = color;
  ctx.lineWidth = REFERENCE_WIDTH * pxRatio;
  ctx.setLineDash(REFERENCE_DASH.map((length) => length * pxRatio));
  ctx.beginPath();
  ctx.moveTo(bbox.left, y);
  ctx.lineTo(bbox.left + bbox.width, y);
  ctx.stroke();
  ctx.setLineDash([]);
}

/** 指针在图框里的位置（CSS 像素）。uPlot 的 `cursor.left` / `top` 是相对绘图区的，要加上绘图区在图框里的偏移。 */
export function pointerInFrame(u, pxRatio) {
  return { left: u.cursor.left + u.bbox.left / pxRatio, top: u.cursor.top + u.bbox.top / pxRatio };
}

/**
 * 提示框的位置：默认在指针右边，右边放不下就挪到左边；上下夹在图框之内。
 * 全部是相对图框的 CSS 像素。
 */
export function tooltipPosition(frame, tip, pointer) {
  const fitsRight = pointer.left + TOOLTIP_GAP + tip.width <= frame.width;
  const wanted = fitsRight ? pointer.left + TOOLTIP_GAP : pointer.left - TOOLTIP_GAP - tip.width;
  return {
    left: Math.max(0, wanted),
    top: Math.max(0, Math.min(frame.height - tip.height, pointer.top - tip.height / 2)),
  };
}

/** 提示框里的一行。`color` 有值时行首加一个小色块：文字是正文色，线的归属靠色块。 */
function tooltipLine(text, color) {
  if (!color) return el("div", "tooltip-line", text);
  const swatch = el("span", "swatch");
  swatch.style.backgroundColor = color;
  return el("div", "tooltip-line", null, swatch, text);
}

/** 指针离开绘图区就藏起来；停在上面就报出时间与每条线的读数。 */
function showTooltip(u, tooltip, series, pxRatio) {
  const index = u.cursor.idx;
  if (index == null) {
    tooltip.hidden = true;
    return;
  }
  tooltip.replaceChildren(
    tooltipLine(formatTime(u.data[0][index])),
    ...series.map((entry, i) => tooltipLine(`${entry.label}  ${entry.format(u.data[i + 1][index])}`, entry.color)),
  );
  tooltip.hidden = false;
  const frame = tooltip.parentElement;
  const { left, top } = tooltipPosition(
    { width: frame.clientWidth, height: frame.clientHeight },
    { width: tooltip.offsetWidth, height: tooltip.offsetHeight },
    pointerInFrame(u, pxRatio),
  );
  tooltip.style.left = `${left}px`;
  tooltip.style.top = `${top}px`;
}

/**
 * 在 `frame` 里建一张图，返回两个操作：`show(from, to, data)` 换区间与数据，`destroy()` 拆掉。
 *
 * @param HTMLElement frame   图的容器（宽随页面变）
 * @param HTMLElement tooltip 提示框：与 `frame` 并列，放在同一个定位容器里（位置按它算）
 * @param object spec         `chartOptions` 的参数，`width`、`height`、`pxRatio`、`onCursor` 除外
 */
export function mountChart(frame, tooltip, spec) {
  const pxRatio = window.uPlot.pxRatio;
  const options = chartOptions({
    ...spec,
    pxRatio,
    width: frame.clientWidth,
    height: CHART_HEIGHT,
    onCursor: (u) => showTooltip(u, tooltip, spec.series, pxRatio),
  });
  // 先给一份空数据：图要等几秒才有第一批，容器里得先有东西撑着
  const chart = new window.uPlot(options, spec.series.map(() => []), frame);
  return {
    show(from, to, data) {
      // 三步并成一次重画
      chart.batch((u) => {
        u.setSize({ width: frame.clientWidth, height: CHART_HEIGHT });
        u.setScale("x", { min: from, max: to });
        u.setData(data, false);
      });
    },
    destroy: () => chart.destroy(),
  };
}
