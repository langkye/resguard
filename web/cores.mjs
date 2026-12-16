// 各核负载：把每个核的占用变成一条进度条。算的只有 `meters` 与 `coresTitle`；碰 DOM 的只有 `renderCores`。

import { el } from "./dom.mjs";

/** 每个核的读数：整数百分比，夹在 0–100。 */
export function meters(cores) {
  return cores.map((value, index) => ({ index, percent: Math.round(Math.min(100, Math.max(0, value))) }));
}

/** 小节的标题：`各核 CPU（8 个）`。 */
export function coresTitle(cores) {
  return `各核 CPU（${cores.length} 个）`;
}

/** 一条：`核 3 [▓▓▓░░] 75%`。读数写进 ARIA 属性，读屏软件读得出读数。 */
function meter(index, percent) {
  const fill = el("span", "meter-fill");
  fill.style.width = `${percent}%`;
  const item = el("li", "meter", null, el("span", "meter-name", `核 ${index}`), el("span", "meter-track", null, fill), el("span", "meter-value", `${percent}%`));
  item.setAttribute("role", "meter");
  item.setAttribute("aria-valuemin", "0");
  item.setAttribute("aria-valuemax", "100");
  item.setAttribute("aria-valuenow", String(percent));
  item.setAttribute("aria-label", `核 ${index}：${percent}%`);
  return item;
}

/** 画到 `list` 上：每个核一条。 */
export function renderCores(list, cores) {
  list.replaceChildren(...meters(cores).map(({ index, percent }) => meter(index, percent)));
}
