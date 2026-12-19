import test from "node:test";
import assert from "node:assert/strict";

import { loadPrefs, savePrefs } from "../prefs.mjs";

/** Map 假体：localStorage 的最小接口。 */
function fakeStorage(initial = {}) {
  const map = new Map(Object.entries(initial));
  return {
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => map.set(key, String(value)),
    removeItem: (key) => map.delete(key),
  };
}

const KEY = "resguard.prefs.v1";

test("loadPrefs keeps a whitelisted window and drops everything else", () => {
  assert.deepEqual(loadPrefs(fakeStorage({ [KEY]: '{"window":"hour6"}' })), { window: "hour6" });
  // 不认识的值丢弃该项（存储里的东西是不可信输入）
  assert.deepEqual(loadPrefs(fakeStorage({ [KEY]: '{"window":"hundred"}' })), {});
  assert.deepEqual(loadPrefs(fakeStorage({ [KEY]: '{"window":42}' })), {});
  assert.deepEqual(loadPrefs(fakeStorage({ [KEY]: '{"view":"settings"}' })), {}, "视图已随双视图退场");
  // 坏 JSON、非对象、缺键
  assert.deepEqual(loadPrefs(fakeStorage({ [KEY]: "{oops" })), {});
  assert.deepEqual(loadPrefs(fakeStorage({ [KEY]: '"hour6"' })), {});
  assert.deepEqual(loadPrefs(fakeStorage({ [KEY]: "null" })), {});
  assert.deepEqual(loadPrefs(fakeStorage()), {});
});

test("savePrefs writes the window and loadPrefs reads it back", () => {
  const storage = fakeStorage();
  savePrefs(storage, { window: "day24" });
  assert.deepEqual(loadPrefs(storage), { window: "day24" });
  assert.equal(storage.getItem(KEY), '{"window":"day24"}');
});

test("savePrefs drops unknown values and clears the key when nothing is left", () => {
  const storage = fakeStorage({ [KEY]: '{"window":"min15"}' });
  savePrefs(storage, { window: "nope" });
  assert.equal(storage.getItem(KEY), null, "白名单外的值不落盘，旧的键清掉");
  savePrefs(storage, {});
  assert.equal(storage.getItem(KEY), null);
});

test("savePrefs survives a throwing storage", () => {
  savePrefs(
    { getItem: () => null, setItem: () => { throw new Error("full"); }, removeItem: () => {} },
    { window: "min15" },
  );
});

test("loadPrefs survives a throwing storage", () => {
  assert.deepEqual(
    loadPrefs({ getItem: () => { throw new Error("denied"); } }),
    {},
  );
});
