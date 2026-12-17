import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";

const file = (name) => readFileSync(new URL(`../${name}`, import.meta.url), "utf8");
const page = file("index.html");
const app = file("app.mjs");

/** 页面里 `id="…"` 的全部元素名。 */
const pageIds = () => [...page.matchAll(/\bid="([^"]+)"/g)].map(([, id]) => id);

/** 代码点名要找的元素：字面写的那些，加上图下面表格视图按 `cpu` / `memory` 拼出来的。 */
const wantedIds = () => [
  ...[...app.matchAll(/byId\("([^"]+)"/g)].map(([, id]) => id),
  ...["cpu", "memory"].flatMap((kind) => [`${kind}-table`, `${kind}-table-toggle`]),
];

test("every element the code looks up is in the page exactly once", () => {
  const ids = pageIds();
  assert.equal(new Set(ids).size, ids.length, "页面里有重复的 id");
  for (const id of wantedIds()) assert.ok(ids.includes(id), `页面里没有 id="${id}"`);
});

test("the page carries no inline script or style: the strict CSP would block them", () => {
  for (const [, attributes, body] of page.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
    if (/\bsrc=/.test(attributes)) assert.equal(body.trim(), "", "外链脚本不该再有正文");
    else assert.fail("有内联脚本");
  }
  assert.equal(/<style[\s>]/.test(page), false, "有内联样式表");
  assert.equal(/\sstyle=/.test(page), false, "有 style 属性");
  assert.equal(/\son[a-z]+="/.test(page), false, "有内联事件处理器");
});

test("the page asks only for files that exist, with uplot ahead of the module", () => {
  const urls = [...page.matchAll(/(?:src|href)="(\/[^"]+)"/g)].map(([, url]) => url);
  assert.deepEqual(urls, ["/vendor/uplot.min.css", "/style.css", "/vendor/uplot.iife.min.js", "/app.mjs"]);
  for (const url of urls) assert.ok(existsSync(new URL(`..${url}`, import.meta.url)), `${url} 不存在`);
});

test("dashboard order: tiles, cores, cpu, memory, events", () => {
  const markers = ["tiles", "cores-title", "cpu-plot", "memory-plot", "events"];
  const at = markers.map((marker) => page.indexOf(`id="${marker}"`));
  assert.ok(at.every((position) => position >= 0), "五个面板都在页面里");
  assert.deepEqual([...at].sort((a, b) => a - b), at, "顺序：磁贴→各核→CPU→内存→事件");
});

test("filters sit between cores and the cpu chart", () => {
  const presets = page.indexOf('id="presets"');
  assert.ok(
    presets > page.indexOf('id="cores-title"') && presets < page.indexOf('id="cpu-plot"'),
    "筛选行独立成行，在两图上方",
  );
});

test("settings view holds cpu, memory, http groups; notice stays outside both views", () => {
  for (const id of [
    "view-dash",
    "view-settings",
    "show-dash",
    "show-settings",
    "memory-toggle",
    "memory-state",
    "memory-target",
    "memory-target-down",
    "memory-target-up",
    "http-toggle",
    "http-state",
  ]) {
    assert.equal(pageIds().filter((x) => x === id).length, 1, `id=${id} 恰好一个`);
  }
  assert.ok(page.indexOf('id="notice"') < page.indexOf('id="view-dash"'), "notice 在视图外");
});

test("the app switches views with hidden and aria-pressed", () => {
  for (const needle of ['view-dash", ', "aria-pressed", "switchView"]) {
    assert.ok(app.includes(needle), `app.mjs 应包含 ${needle}`);
  }
});
