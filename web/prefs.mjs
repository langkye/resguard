// 网页视图偏好的持久化：localStorage 里的一个键。存的是偏好，不是状态；读取时按白名单
// 校验，不认识的值丢弃、回到默认——存储里的东西是不可信输入。storage 由调用方注入：
// 浏览器传 window.localStorage，Node 测试传 Map 假体。
// 只持久化时间窗（视图切换已随双视图退场；固定区间是一次性分析动作，表格开关同理，都不存）。

import { WINDOWS } from "./model.mjs";

const KEY = "resguard.prefs.v1";
const WINDOW_IDS = WINDOWS.map(({ id }) => id);

/** 从 storage 读偏好：时间窗。缺键、坏 JSON、非对象、不认识的值都回到 `{}`（调用方按默认渲染）。 */
export function loadPrefs(storage) {
  let raw;
  try {
    raw = storage.getItem(KEY);
  } catch {
    return {};
  }
  if (!raw) return {};
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return {};
  }
  if (typeof parsed !== "object" || parsed === null) return {};
  const prefs = {};
  if (WINDOW_IDS.includes(parsed.window)) prefs.window = parsed.window;
  return prefs;
}

/** 把偏好存进 storage。存不进去就算了：偏好丢失不影响页面。 */
export function savePrefs(storage, prefs) {
  const clean = {};
  if (WINDOW_IDS.includes(prefs?.window)) clean.window = prefs.window;
  try {
    if (clean.window === undefined) storage.removeItem(KEY);
    else storage.setItem(KEY, JSON.stringify(clean));
  } catch {
    // 存不了就算了
  }
}
