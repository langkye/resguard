import test from "node:test";
import assert from "node:assert/strict";

import { formatTime } from "../model.mjs";
import {
  chips,
  CLOSE_CONFIRM_TEXT,
  configControlText,
  cpuBand,
  draftSwitchText,
  draftTargetText,
  cpuLegend,
  cpuTable,
  eventTable,
  httpControlText,
  memoryBand,
  memoryControlText,
  memoryTable,
  sampledLine,
  saveFooterText,
  tiles,
  unsavedText,
} from "../view.mjs";

const GIB = 2 ** 30;

/** 一份正常的状态：4 核，整机 CPU 31.2%，目标 30%，worker 两个，内存持有 1 GiB。只写网页会读的字段。 */
function healthy() {
  return {
    ts: new Date(2026, 11, 15, 10, 5, 3).getTime(),
    snapshot: { cpu_total: 31.2, cpu_cores: [10, 20.4, 40, 54.8], mem_total: 8 * GIB, mem_used: 2 * GIB, load_worker: 1.9, load_holder: 0.2 },
    control: { enabled: true, target_cpu: 30, deadband: 5, max_workers: 4, zone: "inside", d: 1.5, workers: 2, saturated: false, suspended: false },
    memory: { enabled: true, target_percent: 40, deadband_percent: 3, phase: "normal", held_bytes: GIB, held_target_bytes: GIB, suspended: false },
    paused: false,
    fail_streak: 0,
    store_degraded: false,
    http: { enabled: true, listen: "127.0.0.1:7788", listening: true },
    uptime_ms: 185_000,
  };
}

/** 改状态里的某一段，给回一份新的。 */
const patched = (status, patch) => ({ ...status, ...patch });
const control = (status, patch) => patched(status, { control: { ...status.control, ...patch } });
const memory = (status, patch) => patched(status, { memory: { ...status.memory, ...patch } });

/** 一条历史线：`count` 个点，每 5 秒一个，CPU 从 10% 走到 90%，内存每个点多用 1 GiB。 */
function line(count) {
  const start = new Date(2026, 11, 15, 10).getTime();
  return Array.from({ length: count }, (_blank, index) => ({
    ts: start + index * 5_000,
    cpu_total: 10 + (80 * index) / (count - 1),
    cpu_min: 0,
    cpu_max: 100,
    mem_used: index * GIB,
    load_worker: 1,
    load_holder: 0.5,
  }));
}

test("the cpu band follows the control target and the memory band only exists while memory control is on", () => {
  const status = healthy();
  assert.deepEqual(cpuBand(status), { target: 30, low: 25, high: 35 });
  assert.deepEqual(memoryBand(status), { target: 40, low: 37, high: 43 });
  // CPU 维持关着，目标线还在：看的人要对照得上
  assert.deepEqual(cpuBand(control(status, { enabled: false })), { target: 30, low: 25, high: 35 });
  assert.equal(memoryBand(memory(status, { enabled: false })), null);
  // 还没有状态：两样都不画
  assert.equal(cpuBand(null), null);
  assert.equal(memoryBand(null), null);
});

test("chips say the state in words and always carry an icon", () => {
  assert.deepEqual(
    chips(healthy()).map(({ tone, icon, text }) => [tone, icon, text]),
    [
      ["good", "✓", "CPU 维持运行，死区内"],
      ["good", "✓", "内存维持运行"],
      ["good", "✓", "存储正常"],
      ["good", "✓", "HTTP 开 127.0.0.1:7788"],
    ],
  );
  const status = healthy();
  const first = (changed) => chips(changed)[0];
  const second = (changed) => chips(changed)[1];
  assert.equal(first(control(status, { enabled: false })).text, "CPU 维持已关闭");
  assert.equal(first(control(status, { saturated: true })).tone, "warning");
  assert.equal(first(control(status, { suspended: true })).text, "崩溃风暴：暂不增加 worker");
  // 采样失败排在最前：这时连崩溃风暴都轮不到说
  assert.equal(first(patched(control(status, { suspended: true }), { paused: true, fail_streak: 4 })).text, "采样连续失败 4 次，暂不增减");
  assert.equal(second(memory(status, { suspended: true })).tone, "critical");
  assert.equal(second(memory(status, { phase: "floor-tripped" })).tone, "warning");
  assert.equal(second(memory(status, { phase: "backoff" })).text, "内存安全底线触发后已回到恢复线，等待重填");
  assert.equal(second(memory(status, { phase: "recovering" })).tone, "warning");
  assert.equal(chips(patched(status, { store_degraded: true }))[2].tone, "critical");
  // 还没有状态：一句话，不装样子
  assert.deepEqual(chips(null), [{ tone: "neutral", icon: "…", text: "还没拿到守护进程的状态" }]);
});

test("on windows step one the maintenance chips name the missing capability", () => {
  const windows = patched(healthy(), {
    platform: { os: "windows", maintenance: "unsupported" },
  });
  assert.deepEqual(
    chips(windows)
      .slice(0, 2)
      .map(({ tone, icon, text }) => [tone, icon, text]),
    [
      ["neutral", "⏸", "Windows 第一步：负载维持不可用"],
      ["neutral", "⏸", "Windows 第一步：内存维持不可用"],
    ],
  );
  // 支持的平台（字段缺省也算）：跟现状一样
  assert.equal(
    chips(patched(windows, { platform: { os: "linux", maintenance: "supported" } }))[0].text,
    "CPU 维持运行，死区内",
  );
});

test("tiles read like the TUI header and name the commanded hold when it differs from the real one", () => {
  const status = healthy();
  assert.deepEqual(tiles(status), [
    { label: "整机 CPU", value: "31.2%", note: "目标 30.0% ±5.0%" },
    { label: "ResGuard 自身", value: "2.1%", note: "worker 1.9%，holder 0.2%" },
    { label: "worker", value: "2 / 4", note: "预算 1.50" },
    { label: "已用内存", value: "25.0%", note: "目标 40.0%，持有 1.0 GiB" },
  ]);
  // M4：实际驻留只有命令的一半
  assert.equal(tiles(memory(status, { held_bytes: GIB / 2 }))[3].note, "目标 40.0%，持有 512.0 MiB（命令 1.0 GiB）");
  assert.equal(tiles(memory(status, { held_bytes: 0 }))[3].note, "目标 40.0%");
  const off = memory(control(status, { enabled: false, saturated: true }), { enabled: false });
  assert.deepEqual(
    tiles(off).map(({ note }) => note),
    ["控制已关闭（目标 30.0% ±5.0%）", "worker 1.9%，holder 0.2%", "预算 1.50，饱和：worker 已到上限", "维持已关闭"],
  );
  // 还没有采样、还没有状态：读数是破折号
  assert.deepEqual(tiles(patched(status, { snapshot: null })).map(({ value, note }) => [value, note]), Array(4).fill(["—", "还没有采样"]));
  assert.deepEqual(tiles(null), [{ label: "整机 CPU", value: "—", note: "还没拿到守护进程的状态" }]);
});

test("the table view keeps both ends, caps at fifty rows and lists the newest first", () => {
  const points = line(249);
  const { columns, rows } = cpuTable(points);
  assert.deepEqual(columns, ["时间", "整机 CPU %", "ResGuard 自身 %"]);
  const times = rows.map((row) => row[0]);
  assert.ok(rows.length <= 50, `列了 ${rows.length} 行`);
  assert.equal(times[0], formatTime(points[248].ts));
  assert.equal(times.at(-1), formatTime(points[0].ts));
  assert.ok(times.every((time, index) => index === 0 || times[index - 1] > time), "不是新的在前");
  // 点不多时一个不落
  const three = line(3);
  assert.deepEqual(cpuTable(three).rows, [
    [formatTime(three[2].ts), "90.0%", "1.5%"],
    [formatTime(three[1].ts), "50.0%", "1.5%"],
    [formatTime(three[0].ts), "10.0%", "1.5%"],
  ]);
  assert.deepEqual(cpuTable([]), { columns: ["时间", "整机 CPU %", "ResGuard 自身 %"], rows: [] });
  const four = line(4);
  assert.deepEqual(memoryTable(four, 8 * GIB), {
    columns: ["时间", "已用内存 %"],
    rows: [
      [formatTime(four[3].ts), "37.5%"],
      [formatTime(four[2].ts), "25.0%"],
      [formatTime(four[1].ts), "12.5%"],
      [formatTime(four[0].ts), "0.0%"],
    ],
  });
  // 内存总量还不知道：百分比是破折号
  assert.deepEqual(memoryTable(four.slice(0, 1), 0).rows, [[formatTime(four[0].ts), "—"]]);
});

test("events stay newest first with their kind in words", () => {
  const events = [
    { ts: new Date(2026, 11, 15, 10, 5, 3).getTime(), kind: "control", message: "CPU 维持目标改为 35%" },
    { ts: new Date(2026, 11, 15, 10, 4).getTime(), kind: "weird", message: "认不得的级别原样写" },
  ];
  assert.deepEqual(eventTable(events), {
    columns: ["时间", "级别", "内容"],
    rows: [
      ["2026-12-15 10:05:03", "控制", "CPU 维持目标改为 35%"],
      ["2026-12-15 10:04:00", "weird", "认不得的级别原样写"],
    ],
  });
});

test("schedule states describe active, waiting, expired and disabled plans", async () => {
  const { scheduleControlText } = await import("../view.mjs");
  assert.match(scheduleControlText(null), /未配置运行计划/);
  const next = new Date(2026, 11, 20, 8).getTime();
  const schedule = { enabled: true, active: false, expired: false, trigger: "every 2h", duration_ms: 900_000, next_ms: next, end_ms: next };
  assert.match(scheduleControlText(schedule), /every 2h/);
  assert.match(scheduleControlText(schedule), /2026-12-20 08:00:00/);
  assert.match(scheduleControlText({ ...schedule, active: true }), /活跃（至/);
  assert.match(scheduleControlText({ ...schedule, expired: true }), /已过期/);
  assert.match(scheduleControlText({ ...schedule, enabled: false, overridden: true }), /已停用.*修改未写回/);
  const rows = chips({ ...healthy(), schedule });
  assert.ok(rows.some(c => /计划窗口外/.test(c.text)));
  assert.match(rows[0].text, /计划窗口外/);
  assert.match(rows[1].text, /计划窗口外/);
});

test("memory and http control lines describe the reported state", () => {
  const memoryLine = memoryControlText({ enabled: true, target_percent: 40.0 });
  assert.match(memoryLine, /开启/);
  assert.match(memoryLine, /40/);
  assert.doesNotMatch(memoryLine, /只读/, "目标开放修改后不再有只读措辞");
  assert.match(memoryControlText({ enabled: false, target_percent: 40.0 }), /关闭/);
  assert.match(httpControlText({ enabled: true, listen: "127.0.0.1:7788" }), /开启/);
  assert.match(httpControlText({ enabled: true, listen: "127.0.0.1:7788" }), /127\.0\.0\.1:7788/);
  assert.match(httpControlText({ enabled: false, listen: "127.0.0.1:7788" }), /关闭/);
});

test("the page head says when the status was taken and how long the daemon has run", () => {
  assert.equal(sampledLine(healthy()), "采样时间 2026-12-15 10:05:03   运行 3 分 05 秒");
  assert.equal(sampledLine(null), "还没拿到守护进程的状态");
  // 图例的四项与 TUI 相同；死区是虚线
  assert.deepEqual(cpuLegend({ machine: "#257de0", own: "#f47230", reference: "#666666" }), [
    { label: "整机", color: "#257de0" },
    { label: "ResGuard 自身", color: "#f47230" },
    { label: "目标", color: "#666666" },
    { label: "死区", color: "#666666", dashed: true },
  ]);
});

// ── 运行时信息（`GET /api/info`）：三组只读元数据 ────────────────────────────
// 字段与 DTO 同形：①③ 组见 crates/resguard-api/src/info.rs，② 组见 resguard-core 的 HostInfo。
// 实现还没进 view.mjs，这里动态引入：只有新测试红着，上面的老测试不受牵连。

/** 一份健全的运行时信息。物理核数挑了 7、逻辑核数 10：别处都没这两个数字，断言不会误中。 */
function runtimeInfo() {
  return {
    build: { version: "0.3.0", profile: "release", arch: "aarch64", os: "macos" },
    host: {
      hostname: "macmini",
      os_name: "macOS 15.3.1",
      kernel: "Darwin 24.3.0",
      arch: "aarch64",
      cpu_model: "Apple M4",
      cpu_logical: 10,
      cpu_physical: 7,
      mem_total: 16 * GIB,
      ips: [
        { interface: "en0", address: "192.168.1.23" },
        { interface: "en0", address: "2601:646::1" },
      ],
      ips_unavailable: null,
    },
    instance: {
      version: "0.3.0",
      profile: "release",
      pid: 4242,
      started_at_ms: new Date(2026, 11, 15, 9, 0, 0).getTime(),
      cwd: "/opt/demo",
      runtime_dir: "/run/user/501",
      runtime_dir_is_fallback: false,
      socket_path: "/run/user/501/resguard.sock",
      config_path: "/Users/dev/.config/resguard/resguard.toml",
      config_source: "用户级",
      http: { enabled: true, listen: "127.0.0.1:7788", listening: true, overridden: false },
      data_dir: "/Users/dev/.local/share/resguard",
    },
  };
}

const withHost = (info, patch) => ({ ...info, host: { ...info.host, ...patch } });
const withInstance = (info, patch) => ({ ...info, instance: { ...info.instance, ...patch } });
const withBuild = (info, patch) => ({ ...info, build: { ...info.build, ...patch } });
const withHttp = (info, patch) => withInstance(info, { http: { ...info.instance.http, ...patch } });

/** 某一组的行。组不在（实现没写或改了名）在这里就报，不悄悄测了个空。 */
async function rowsOf(title, info = runtimeInfo()) {
  const { infoGroups } = await import("../view.mjs");
  const group = infoGroups(info).find((candidate) => candidate.title === title);
  assert.ok(group, `缺少「${title}」组`);
  return group.rows;
}

const hostRows = (info) => rowsOf("主机", info);
const instanceRows = (info) => rowsOf("实例（守护进程）", info);
/** 行拼成一段文字：断言只认「说了什么」，不钉每行的排法。 */
const rowsText = (rows) => rows.map((row) => row.join(" ")).join("\n");

test("runtime info comes as three titled groups of key-value rows", async () => {
  const { infoGroups } = await import("../view.mjs");
  const groups = infoGroups(runtimeInfo());
  assert.deepEqual(groups.map(({ title }) => title), ["版本与构建", "主机", "实例（守护进程）"]);
  for (const { title, rows } of groups) {
    assert.ok(rows.length > 0, `「${title}」一行都没有`);
    for (const row of rows) {
      assert.ok(Array.isArray(row) && row.length === 2, "每行是 [键, 值] 两格");
      const [key, value] = row;
      assert.equal(typeof key, "string");
      assert.ok(key.length > 0, "键是空的");
      assert.ok(value != null && String(value).length > 0, `「${key}」：空值该在源头就写成「未知」这类话`);
    }
  }
});

test("the build group names version, profile and a friendly target platform", async () => {
  const { infoGroups } = await import("../view.mjs");
  const values = (await rowsOf("版本与构建")).map(([, value]) => String(value));
  assert.ok(values.some((value) => value.includes("0.3.0")), "版本号");
  assert.ok(values.some((value) => value.includes("release")), "构建类型");
  // 目标平台：架构配上人读的系统名，不把 std::env::consts::OS 的原文甩给看的人
  assert.ok(values.some((value) => value.includes("aarch64") && value.includes("macOS")), "macOS 要写成 macOS");
  assert.equal(values.includes("macos"), false, "不该出现机器名 macos");
  const linuxValues = infoGroups(withBuild(runtimeInfo(), { os: "linux" }))
    .find(({ title }) => title === "版本与构建")
    .rows.map(([, value]) => String(value));
  assert.ok(linuxValues.some((value) => value.includes("aarch64") && value.includes("Linux")), "linux 同样要写成人读的名字");
});

test("the host group spells out the facts it knows", async () => {
  const text = rowsText(await hostRows());
  for (const fact of ["macmini", "macOS 15.3.1", "Darwin 24.3.0", "Apple M4", "aarch64", "16.0 GiB"]) {
    assert.ok(text.includes(fact), `主机段要提到 ${fact}`);
  }
  assert.ok(text.includes("10"), "逻辑核数");
  assert.ok(text.includes("7"), "物理核数");
});

test("host fields the daemon could not read say 未知, one row each", async () => {
  const unknowns = async (info) => (await hostRows(info)).filter(([, value]) => value === "未知").length;
  assert.equal(await unknowns(runtimeInfo()), 0, "健全的样本里不该有「未知」");
  // 单独抠掉一项：恰好多出一行「未知」，别的一行不少
  assert.equal(await unknowns(withHost(runtimeInfo(), { hostname: null })), 1, "主机名取不到");
  assert.equal(await unknowns(withHost(runtimeInfo(), { mem_total: null })), 1, "内存总量取不到");
  // 全取不到：每行还是能读的话，没有 null/undefined 漏出来
  const nulled = withHost(runtimeInfo(), {
    hostname: null,
    os_name: null,
    kernel: null,
    cpu_model: null,
    cpu_physical: null,
    mem_total: null,
  });
  for (const [key, value] of await hostRows(nulled)) {
    assert.ok(typeof value === "string" && value.length > 0, `「${key}」：空值要写成「未知」`);
    assert.equal(/null|undefined/.test(value), false, `「${key}」：技术细节不该漏给看页面的人`);
  }
});

test("addresses are listed per interface, or the reason they are missing", async () => {
  const rows = await hostRows();
  // 一行一个地址，行里带网卡名；IPv4 与全局 IPv6 都在列
  assert.ok(rows.some((row) => row.join(" ").includes("en0") && row.join(" ").includes("192.168.1.23")), "IPv4 按网卡列");
  assert.ok(rows.some((row) => row.join(" ").includes("en0") && row.join(" ").includes("2601:646::1")), "全局 IPv6 也在列");
  // 枚举失败：如实转述原因，格式是「取不到（原因）」
  const failedText = rowsText(await hostRows(withHost(runtimeInfo(), { ips: [], ips_unavailable: "系统调用 getifaddrs 失败：boom" })));
  assert.ok(failedText.includes("取不到（"), "取不到要带全角括号");
  assert.ok(failedText.includes("boom"), "原因要照抄");
  // 枚举成功但没有符合条件的地址（防御分支：应答里两个都没给全）
  const none = await hostRows(withHost(runtimeInfo(), { ips: [], ips_unavailable: null }));
  assert.ok(none.some(([, value]) => value === "无符合条件的地址"));
});

test("the instance group reports pid, start time, paths and the config source", async () => {
  const text = rowsText(await instanceRows());
  assert.ok(text.includes("4242"), "PID");
  assert.ok(text.includes(formatTime(new Date(2026, 11, 15, 9, 0, 0).getTime())), "启动时刻按本地时间写");
  assert.ok(text.includes("/opt/demo"), "工作目录");
  assert.ok(text.includes("/run/user/501/resguard.sock"), "套接字");
  assert.ok(text.includes("用户级"), "配置来源");
  assert.ok(text.includes("/Users/dev/.config/resguard/resguard.toml"), "生效的配置文件");
  assert.ok(text.includes("/Users/dev/.local/share/resguard"), "数据目录");
  // 工作目录取不到（已被删除）：与其他段同一句「未知」
  const noCwd = rowsText(await instanceRows(withInstance(runtimeInfo(), { cwd: null })));
  assert.ok(noCwd.includes("未知"), "cwd 取不到写「未知」");
  assert.equal(/null/.test(noCwd), false);
});

test("the http row tells off, listening, not listening and unwritten changes apart", async () => {
  const httpRow = async (http) => {
    const row = (await instanceRows(withHttp(runtimeInfo(), http))).find(([key, value]) => /HTTP/.test(`${key} ${value}`));
    assert.ok(row, "实例段要有一行说 HTTP 面板");
    return row.join(" ");
  };
  assert.match(await httpRow({ enabled: false, listening: false, overridden: false }), /关/);
  const on = await httpRow({ enabled: true, listening: true, overridden: false });
  assert.match(on, /开/);
  assert.match(on, /127\.0\.0\.1:7788/);
  const deaf = await httpRow({ enabled: true, listening: false, overridden: false });
  assert.match(deaf, /开/);
  assert.match(deaf, /监听/);
  assert.match(deaf, /没|未|不/, "开着但没在监听要说出来");
  assert.match(await httpRow({ enabled: true, listening: true, overridden: true }), /修改未写回/);
});

test("the connect command points tui at the daemon's runtime dir, quoted when needed", async () => {
  const command = async (info) => {
    const row = (await instanceRows(info)).find(([, value]) => String(value).includes("resguard tui"));
    assert.ok(row, "实例段要有一行给出接入命令");
    return String(row[1]);
  };
  // 常规运行时目录：命令带 XDG_RUNTIME_DIR 前缀，路径简单时引不引随实现
  const normal = await command(runtimeInfo());
  assert.ok(normal.includes("XDG_RUNTIME_DIR="));
  assert.ok(normal.includes("/run/user/501"));
  assert.ok(normal.includes("resguard tui"));
  // 目录带空格：必须按 shell 规则引起来，否则复制过去就断成两截
  const spaced = await command(withInstance(runtimeInfo(), { runtime_dir: "/tmp/rare dir", socket_path: "/tmp/rare dir/resguard.sock" }));
  const after = spaced.slice(spaced.indexOf("XDG_RUNTIME_DIR=") + "XDG_RUNTIME_DIR=".length);
  assert.match(after, /^["']/, "带空格的目录要引起来");
  assert.ok(spaced.includes("/tmp/rare dir"), "路径原文要在命令里");
  // 走回退 /run：客户端本来就会去那里找，不用再指定；运行时目录那行要说明是回退
  const fallbackInfo = withInstance(runtimeInfo(), { runtime_dir: "/run", runtime_dir_is_fallback: true, socket_path: "/run/resguard.sock" });
  const plain = await command(fallbackInfo);
  assert.equal(plain.includes("XDG_RUNTIME_DIR="), false, "回退时直接 resguard tui");
  assert.match(rowsText(await instanceRows(fallbackInfo)), /回退/, "回退要有说明");
  assert.doesNotMatch(rowsText(await instanceRows(runtimeInfo())), /回退/, "常规目录不提回退");
});

test("a daemon built from another version earns a caution row naming both", async () => {
  const rows = await instanceRows(withInstance(runtimeInfo(), { version: "0.2.9" }));
  const caution = rows.find(([key]) => key === "注意" || /注意/.test(key));
  assert.ok(caution, "版本不一致要有一行「注意」");
  assert.match(caution.join(" "), /0\.3\.0/, "面板自己的版本");
  assert.match(caution.join(" "), /0\.2\.9/, "守护进程的版本");
  assert.equal((await instanceRows(runtimeInfo())).some(([key]) => /注意/.test(key)), false, "版本一致就不添这一行");
});

test("renderInfoGroups paints the groups as text content, one block per group", async () => {
  const { infoGroups, renderInfoGroups } = await import("../view.mjs");
  // 够用的假 DOM：只记谁被画上去，够验证「文字经 textContent、一组一块」
  const fakeElement = (tag) => {
    const node = {
      tag,
      className: "",
      textContent: "",
      children: [],
      replaced: [],
      append(...kids) {
        node.children.push(...kids.filter((kid) => kid != null));
      },
      replaceChildren(...kids) {
        node.replaced = kids;
      },
    };
    return node;
  };
  globalThis.document = { createElement: fakeElement };
  try {
    const groups = infoGroups(runtimeInfo());
    const host = fakeElement("section");
    renderInfoGroups(host, groups);
    assert.equal(host.replaced.length, groups.length, "一组一个块，重画先清空");
    const texts = (node) => [
      ...(node.textContent ? [node.textContent] : []),
      ...(node.children ?? []).flatMap(texts),
      ...(node.replaced ?? []).flatMap(texts),
    ];
    const painted = texts(host).join("\n");
    for (const title of ["版本与构建", "主机", "实例（守护进程）"]) assert.ok(painted.includes(title), `画上去要有「${title}」`);
    for (const sample of ["4242", "macmini", "192.168.1.23", "16.0 GiB"]) assert.ok(painted.includes(sample), `画上去要有 ${sample}`);
  } finally {
    delete globalThis.document;
  }
});

test("lockPageScroll locks the page and pads for the disappearing scrollbar", async () => {
  const { lockPageScroll, unlockPageScroll, SCROLL_LOCKED_CLASS } = await import("../view.mjs");
  // 够用的假根元素：只记类名与内边距，锁/解只碰这两处
  const fakeRoot = (clientWidth) => {
    const classes = new Set();
    return {
      clientWidth,
      style: {},
      classes,
      classList: {
        add: (name) => classes.add(name),
        remove: (name) => classes.delete(name),
      },
    };
  };

  // 经典滚动条：视口 1280，根元素量出来 1265 → 滚动条 15px，锁上时补 15px，页面内容不横移
  const classic = fakeRoot(1265);
  lockPageScroll(classic, 1280);
  assert.ok(classic.classes.has(SCROLL_LOCKED_CLASS), "锁上页面滚动");
  assert.equal(classic.style.paddingRight, "15px", "按滚动条宽度补右内边距");
  unlockPageScroll(classic);
  assert.ok(!classic.classes.has(SCROLL_LOCKED_CLASS), "解开页面滚动");
  assert.equal(classic.style.paddingRight, "", "内边距一并退掉");

  // overlay 滚动条：宽度量出来是 0，什么都不用补
  const overlay = fakeRoot(1280);
  lockPageScroll(overlay, 1280);
  assert.equal(overlay.style.paddingRight, "0px", "无滚动条就不用补");

  // 量出负数（不该发生）也不写成负的内边距
  const odd = fakeRoot(1010);
  lockPageScroll(odd, 1000);
  assert.equal(odd.style.paddingRight, "0px", "下限是 0");
});

test("configControlText names the source level, the path and the runtime-copy note", () => {
  const path = "/repo/conf/resguard.toml";
  assert.equal(configControlText({ config_path: path, config_source: "项目级" }), `项目级 ${path}`);
  assert.equal(configControlText({ config_path: path, config_source: "用户级" }), `用户级 ${path}`);
  assert.equal(configControlText({ config_path: path, config_source: "系统级" }), `系统级 ${path}`);
  assert.equal(
    configControlText({ config_path: "/tmp/x.toml", config_source: "--config 指定" }),
    "--config 指定 /tmp/x.toml",
  );
  // 运行时副本附「删副本」注记：想重置就删掉它重启
  assert.equal(
    configControlText({ config_path: "/repo/conf/resguard.runtime.toml", config_source: "项目级运行时副本" }),
    "项目级运行时副本 /repo/conf/resguard.runtime.toml；删掉副本并重启，回到仓库默认值",
  );
  assert.equal(configControlText({ config_path: null, config_source: "内置默认值" }), "没有配置文件：全部取内置默认值");
  // 认不得的性质原样写；缺性质说未知；还没有实例是破折号
  assert.equal(configControlText({ config_path: path, config_source: "mystery" }), `mystery ${path}`);
  assert.equal(configControlText({ config_path: path }), `未知 ${path}`);
  assert.equal(configControlText(null), "—");
});

test("draft setting text distinguishes effective values from local changes", () => {
  assert.equal(draftSwitchText(true, true, { on: "开启", off: "关闭" }), "开启");
  assert.equal(draftSwitchText(true, false, { on: "开启", off: "关闭" }), "开启 → 关闭");
  assert.equal(draftTargetText(30, 30), "目标 30.0%");
  assert.equal(draftTargetText(30, 31), "目标 30.0% → 31.0%");
  assert.equal(unsavedText(true), "未保存");
  assert.equal(unsavedText(false), "");
  assert.equal(saveFooterText(false), "保存");
  assert.equal(saveFooterText(true), "正在保存…");
  assert.equal(CLOSE_CONFIRM_TEXT, "有未保存的修改：关闭将丢弃。");
});
