// 调守护进程的 HTTP 接口（子计划 3 的 `/api/*`）：只管发请求、认错误，不碰页面。
// 能在 Node 里单独跑：测试把 `fetch` 换成假的。

/** 一次请求最多等多久。守护进程在本机，正常是毫秒级；等这么久还没回来就当它卡住了。 */
const TIMEOUT_MS = 5_000;

/** 应答的正文不是 JSON（别的程序占着这个端口）。 */
const NOT_JSON = Symbol("not-json");

/** 接口报的错。`message` 已经是可以直接给看页面的人读的一句话。 */
export class ApiError extends Error {
  /**
   * @param number status  HTTP 状态码；连不上时是 0
   * @param object? body   应答的 JSON；没有正文或是空正文时为 `null`
   */
  constructor(status, body) {
    super(describe(status, body));
    this.name = "ApiError";
    this.status = status;
    this.body = body;
  }
}

/** 错误应答写成一句话：守护进程点了字段名就把字段名放前面（`control.target_cpu：必须在 1–99 之间`）。 */
function describe(status, body) {
  if (body?.field) return `${body.field}：${body.message}`;
  return body?.message ?? `HTTP ${status}`;
}

/** 连不上的时候 `fetch` 只会说一句 `Failed to fetch`。原因要我们自己猜着说出来。 */
function unreachable(error) {
  if (error.name === "TimeoutError") return `等了 ${TIMEOUT_MS / 1000} 秒没有应答`;
  return `连不上守护进程（${error.message}）。HTTP 接口开着吗？`;
}

/**
 * 发一个请求，把应答的 JSON 给回来。
 *
 * @param string path  以 `/api/` 开头，查询串已经拼好
 * @param object init  `fetch` 的第二个参数：方法、请求头、正文
 * @returns 应答的 JSON；没有正文时为 `null`
 * @throws ApiError 连不上、超时、正文不是 JSON、状态码不是 2xx
 */
async function call(path, init) {
  let response;
  let text;
  try {
    response = await fetch(path, { ...init, signal: AbortSignal.timeout(TIMEOUT_MS) });
    text = await response.text();
  } catch (error) {
    throw new ApiError(0, { message: unreachable(error) });
  }
  const body = parseJson(text);
  if (body === NOT_JSON) throw new ApiError(response.status, { message: "应答不是 JSON：这个端口上跑的不是 ResGuard？" });
  if (!response.ok) throw new ApiError(response.status, body);
  return body;
}

function parseJson(text) {
  if (!text) return null;
  try {
    return JSON.parse(text);
  } catch {
    return NOT_JSON;
  }
}

/** 最近一次状态（`GET /api/status`）。 */
export const getStatus = () => call("/api/status");

/** 运行时信息（`GET /api/info`）：构建、主机与守护进程实例元数据。 */
export const getInfo = () => call("/api/info");

/**
 * 历史数据（`GET /api/history?from=…&to=…`），按时间升序。
 * @param number from 区间起点（Unix 毫秒）
 * @param number to   区间终点
 */
export const getHistory = (from, to) => call(`/api/history?from=${from}&to=${to}`);

/**
 * 最近的事件（`GET /api/events?limit=…`），新的在前。
 * @param number limit 最多几条
 */
export const getEvents = (limit) => call(`/api/events?limit=${limit}`);

/**
 * 改 CPU 维持（`PUT /api/control`）：开关与目标，写哪个改哪个。成功时给回改后的控制状态。
 * @param {{ enabled?: boolean, target_cpu?: number }} patch
 */
export const setControl = (patch) =>
  call("/api/control", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(patch) });

/**
 * 内存开关与目标（`PUT /api/memory`）：成功时给回改后的内存状态。
 * @param {{ enabled?: boolean, target_percent?: number }} patch
 */
export const setMemory = (patch) =>
  call("/api/memory", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(patch) });

/** 运行计划的启停；计划参数经配置文件编辑。 */
export const setSchedule = (patch) =>
  call("/api/schedule", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(patch) });

/**
 * HTTP 开关（`PUT /api/http`）：成功时给回改后的 HTTP 状态。关掉后本页面跟着失联，恢复走 `resguard http on`。
 * @param {{ enabled?: boolean }} patch
 */
export const setHttp = (patch) =>
  call("/api/http", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify(patch) });
