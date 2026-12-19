import test, { afterEach } from "node:test";
import assert from "node:assert/strict";

import { ApiError, getEvents, getHistory, getStatus, setControl, setHttp, setMemory } from "../api.mjs";

/** 把 `fetch` 换成假的：记下每次调用，按 `reply` 应答。给回来的数组里是被调用的顺序。 */
function stubFetch(reply) {
  const calls = [];
  globalThis.fetch = async (url, init) => {
    calls.push({ url, init });
    return reply(url, init);
  };
  return calls;
}

const jsonResponse = (status, body) => new Response(JSON.stringify(body), { status });

afterEach(() => {
  delete globalThis.fetch;
});

test("each call hits its own route with the right method", async () => {
  const calls = stubFetch(() => jsonResponse(200, {}));
  await getStatus();
  await getHistory(1_000, 2_000);
  await getEvents(50);
  await setControl({ target_cpu: 35 });
  assert.deepEqual(
    calls.map(({ url, init }) => [init?.method ?? "GET", url]),
    [
      ["GET", "/api/status"],
      ["GET", "/api/history?from=1000&to=2000"],
      ["GET", "/api/events?limit=50"],
      ["PUT", "/api/control"],
    ],
  );
  assert.deepEqual(JSON.parse(calls[3].init.body), { target_cpu: 35 });
  assert.equal(calls[3].init.headers["Content-Type"], "application/json");
});

test("setMemory puts the patch to /api/memory", async () => {
  const calls = stubFetch(() => jsonResponse(200, {}));
  await setMemory({ enabled: false });
  assert.equal(calls.at(-1).url, "/api/memory");
  assert.equal(calls.at(-1).init.method, "PUT");
  assert.deepEqual(JSON.parse(calls.at(-1).init.body), { enabled: false });
  assert.equal(calls.at(-1).init.headers["Content-Type"], "application/json");
});

test("setMemory can patch the target_percent", async () => {
  const calls = stubFetch(() => jsonResponse(200, {}));
  await setMemory({ target_percent: 45 });
  assert.deepEqual(JSON.parse(calls.at(-1).init.body), { target_percent: 45 });
});

test("setSchedule uses the switch route and reports missing plans", async () => {
  const { setSchedule } = await import("../api.mjs");
  const calls = stubFetch(() => jsonResponse(200, { enabled: false }));
  assert.deepEqual(await setSchedule({ enabled: false }), { enabled: false });
  assert.equal(calls[0].url, "/api/schedule");
  assert.equal(calls[0].init.method, "PUT");
  assert.deepEqual(JSON.parse(calls[0].init.body), { enabled: false });
  stubFetch(() => jsonResponse(400, { field: "schedule", message: "未配置运行计划" }));
  await assert.rejects(setSchedule({ enabled: true }), { message: "schedule：未配置运行计划" });
});

test("setHttp puts the patch to /api/http", async () => {
  const calls = stubFetch(() => jsonResponse(200, {}));
  await setHttp({ enabled: true });
  assert.equal(calls.at(-1).url, "/api/http");
  assert.equal(calls.at(-1).init.method, "PUT");
  assert.deepEqual(JSON.parse(calls.at(-1).init.body), { enabled: true });
  assert.equal(calls.at(-1).init.headers["Content-Type"], "application/json");
});

test("a rejection names the field the daemon named", async () => {
  stubFetch(() => jsonResponse(400, { code: "invalid_request", message: "必须在 1–99 之间", field: "control.target_cpu" }));
  await assert.rejects(
    setControl({ target_cpu: 100 }),
    (error) => {
      assert.ok(error instanceof ApiError);
      assert.equal(error.status, 400);
      assert.equal(error.message, "control.target_cpu：必须在 1–99 之间");
      return true;
    },
  );
  // 没点字段名的错误：原话转述
  stubFetch(() => jsonResponse(503, { code: "store_unavailable", message: "存储降级中" }));
  await assert.rejects(getHistory(0, 1), { message: "存储降级中" });
});

test("a port that answers something else, an empty error and a port nobody answers are told apart", async () => {
  // 别的程序占着这个端口
  stubFetch(() => new Response("<html>不是 ResGuard</html>", { status: 200 }));
  await assert.rejects(getStatus(), { message: "应答不是 JSON：这个端口上跑的不是 ResGuard？" });
  // 没有正文的错误：只剩状态码可说
  stubFetch(() => new Response("", { status: 502 }));
  await assert.rejects(getStatus(), { message: "HTTP 502" });
  // 根本连不上
  stubFetch(() => {
    throw new TypeError("Failed to fetch");
  });
  await assert.rejects(getStatus(), { message: "连不上守护进程（Failed to fetch）。HTTP 接口开着吗？" });
});

test("getInfo reads the runtime info route with GET and hands the body back", async () => {
  const { getInfo } = await import("../api.mjs");
  const payload = { build: { version: "0.3.0" }, host: { cpu_logical: 10 }, instance: { pid: 4242 } };
  const calls = stubFetch(() => jsonResponse(200, payload));
  assert.deepEqual(await getInfo(), payload);
  assert.deepEqual(
    calls.map(({ url, init }) => [init?.method ?? "GET", url]),
    [["GET", "/api/info"]],
  );
});
