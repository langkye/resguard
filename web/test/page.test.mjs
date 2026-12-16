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
