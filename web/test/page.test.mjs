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
  assert.deepEqual(urls, [
    "/favicon.ico",
    "/favicon-16.png",
    "/favicon-32.png",
    "/vendor/uplot.min.css",
    "/style.css",
    "/vendor/uplot.iife.min.js",
    "/app.mjs",
  ]);
  for (const url of urls) assert.ok(existsSync(new URL(`..${url}`, import.meta.url)), `${url} 不存在`);
});

test("the head points the browser at real favicons: ico fallback plus both png sizes", () => {
  const head = page.slice(0, page.indexOf("</head>"));
  // 旧页面的空图标占位（`data:,`）已由三份真图标接替
  assert.equal(page.includes('href="data:,"'), false, "空图标占位已经退场");
  assert.match(head, /<link rel="icon" href="\/favicon\.ico" sizes="any">/, "ico 兜底要在 head 里");
  assert.match(head, /<link rel="icon" type="image\/png" sizes="16x16" href="\/favicon-16\.png">/);
  assert.match(head, /<link rel="icon" type="image\/png" sizes="32x32" href="\/favicon-32\.png">/);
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

test("the events title reads 事件（倒序）and the old wording is gone", () => {
  assert.ok(page.includes('id="events-title">事件（倒序）</h2>'), "事件区标题写「事件（倒序）」");
  assert.equal(page.includes("新的在前"), false, "旧措辞已清出页面");
});

test("settings groups live in one modal dialog; notice stays outside main; no show toggle", () => {
  for (const id of [
    "settings-modal",
    "settings-title",
    "settings-close",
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
  // 弹窗盖着仪表盘，回到仪表盘不需要按钮：「展示」随双视图一起退场
  assert.equal(page.includes("展示"), false, "「展示」按钮已移除");
  assert.equal(page.includes("show-dash"), false, "show-dash 已移除");
  assert.ok(page.indexOf('id="notice"') < page.indexOf("<main>"), "notice 在主内容之外");
});

test("the three settings groups carry an unsaved-change flag, hidden by default", () => {
  // D1：控制、内存、HTTP 三组统一标「运行时修改，未写回」；id 清单核对（上面的用例）自动覆盖接线
  for (const id of ["control-flag", "memory-flag", "http-flag"]) {
    assert.match(page, new RegExp(`id="${id}" class="flag" hidden`), `${id} 默认藏起`);
  }
  const flags = page.match(/class="flag" hidden/g) ?? [];
  assert.equal(flags.length, 3, "恰好三枚，没有多的");
  assert.match(page, /<span class="flag-icon">!<\/span>运行时修改，未写回<\/span>/);
  for (const line of [`byId("control-flag").hidden = !control?.overridden;`, `byId("memory-flag").hidden = !memory?.overridden;`, `byId("http-flag").hidden = !http?.overridden;`]) {
    assert.ok(app.includes(line), `app.mjs 应包含 ${line}`);
  }
});

test("schedule controls are in the settings dialog and the toggle is wired", () => {
  const dialog = page.slice(page.indexOf('<dialog'), page.indexOf('</dialog>'));
  for (const id of ["schedule-toggle", "schedule-state", "schedule-error", "settings-notice"]) {
    assert.ok(dialog.includes(`id="${id}"`), `缺少 ${id}`);
  }
  assert.match(dialog, /运行计划/);
  assert.match(app, /byId\("schedule-toggle"\)\.addEventListener\("click", toggleSchedule\)/);
});

test("the settings dialog carries a save footer and a dirty-close confirm bar", () => {
  const dialog = page.slice(page.indexOf('<dialog'), page.indexOf('</dialog>'));
  for (const id of [
    "settings-save",
    "settings-discard",
    "settings-confirm",
    "confirm-keep",
    "confirm-discard",
    "confirm-save",
    "control-draft-flag",
    "memory-draft-flag",
    "http-draft-flag",
    "schedule-draft-flag",
    "control-error",
    "memory-error",
    "http-error",
  ]) {
    assert.equal(pageIds().filter((x) => x === id).length, 1, `id=${id} 恰好一个`);
    assert.ok(dialog.includes(`id="${id}"`), `${id} 在设置弹窗里`);
  }
  assert.match(page, /修改先暂存，保存后生效/);
  assert.match(page, /有未保存的修改：关闭将丢弃。/);
  for (const id of ["control-draft-flag", "memory-draft-flag", "http-draft-flag", "schedule-draft-flag"]) {
    assert.match(page, new RegExp(`id="${id}" class="flag unsaved" hidden`), `${id} 默认藏起`);
  }
});

test("the settings dialog is a real modal layered over the dashboard", () => {
  assert.ok(
    page.indexOf('id="settings-modal"') > page.indexOf("</main>"),
    "弹窗在 main 之外：盖在仪表盘上，不是页面里的一块",
  );
  assert.ok(
    page.includes(
      '<dialog id="settings-modal" class="modal" role="dialog" aria-modal="true" aria-labelledby="settings-title">',
    ),
    "弹窗是模态对话框：role、aria-modal、aria-labelledby 都在",
  );
  assert.match(
    page,
    /id="show-settings"[^>]*aria-haspopup="dialog"/,
    "页首入口说明自己开的是弹窗",
  );
});

test("the app opens the settings dialog on top of the live dashboard", () => {
  for (const needle of ['byId("show-settings")', 'byId("settings-modal")', "showModal", "close()"]) {
    assert.ok(app.includes(needle), `app.mjs 应包含 ${needle}`);
  }
  assert.equal(app.includes("switchView"), false, "双视图切换没了");
  assert.equal(app.includes("show-dash"), false, "show-dash 的接线没了");
});

test("an open modal must not let the page scroll underneath: rules and wiring in place", () => {
  const css = file("style.css");
  // 弹窗高度封顶后由 modal-body 自己滚：flex 列布局 + min-height: 0 才会把滚动留在 body 里，
  // 否则内容把弹窗撑高、滚动落在浏览器给 dialog 自带的 overflow: auto 上，滚动链拦不住
  assert.match(
    css,
    /\.modal \{[^}]*display: flex;[^}]*flex-direction: column;[^}]*max-height: calc\(100vh - 32px\);/s,
    ".modal 要是封顶的纵向 flex",
  );
  // 弹窗自己的滚动容器滚到头，滚动不再顺着链传给页面
  assert.match(
    css,
    /\.modal-body \{[^}]*min-height: 0;[^}]*overflow: auto;[^}]*overscroll-behavior: contain;/s,
    ".modal-body 要切断滚动链",
  );
  // 弹窗开着时挂在 <html> 上的类把页面整个锁死（内容不足一屏时的穿透也靠它）
  assert.match(css, /\.scroll-locked \{[^}]*overflow: hidden;/s, "锁页面的类要有 overflow: hidden");
  // 两个弹窗都接线：打开前锁、close 事件解（Esc、点遮罩、「关闭」都汇到 close）；
  // lookbehind 把 unlockPageScroll 排除在 lockPageScroll 的计数外
  assert.equal(
    app.match(/(?<![A-Za-z])lockPageScroll\(document\.documentElement/g)?.length,
    2,
    "设置与运行时信息两个弹窗打开前都要锁页面",
  );
  assert.equal(
    app.match(/(?<![A-Za-z])unlockPageScroll\(document\.documentElement/g)?.length,
    2,
    "两个弹窗的 close 都要解开页面滚动",
  );
});

test("a closed modal is explicitly hidden: the flex rule must not defeat the browser default", () => {
  // CI 没有浏览器，这条是对文件的样式契约，替代人工开页目检：.modal 的 display: flex（作者
  // 来源）会压过浏览器默认的 dialog:not([open]) { display: none }，关闭态得有一条显式守卫，
  // 否则没点开的弹窗按普通块参与布局，整组设置面板就漏在页底
  const css = file("style.css");
  assert.match(
    css,
    /\.modal:not\(\[open\]\) \{[^}]*display: none;/s,
    ".modal 关闭态要有显式的 display: none 守卫",
  );
});

test("both maintenance toggles are gated on the platform capability", () => {
  assert.ok(
    app.includes('platform?.maintenance === "unsupported"'),
    "app.mjs 应该读 status.platform.maintenance",
  );
  assert.ok(app.includes("本平台不支持维持"), "不可用时要换按钮文案并禁用");
});
