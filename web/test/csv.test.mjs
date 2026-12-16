import test from "node:test";
import assert from "node:assert/strict";

import { csvField, exportFileName, historyCsv } from "../csv.mjs";

const HEADER = "时间（UTC）,整机 CPU %,整机 CPU 最低 %,整机 CPU 最高 %,已用内存（字节）,worker 贡献 %,holder 贡献 %";

const point = (ts, cpu) => ({ ts, cpu_total: cpu, cpu_min: cpu, cpu_max: cpu, mem_used: 1024, load_worker: 2.5, load_holder: 0.1 });

test("history is exported oldest first with a bom and crlf line ends", () => {
  // 时间用 UTC 构造：这个测试在哪个时区跑都一样
  const csv = historyCsv([point(Date.UTC(2026, 11, 15, 10, 1), 31.2), point(Date.UTC(2026, 11, 15, 10), 30)]);
  assert.equal(
    csv,
    ["\uFEFF" + HEADER, "2026-12-15T10:00:00.000Z,30,30,30,1024,2.5,0.1", "2026-12-15T10:01:00.000Z,31.2,31.2,31.2,1024,2.5,0.1"].join("\r\n") + "\r\n",
  );
});

test("a field with a comma a quote or a newline is quoted", () => {
  assert.equal(csvField(30), "30");
  assert.equal(csvField("a,b"), '"a,b"');
  assert.equal(csvField('说 "你好"'), '"说 ""你好"""');
  assert.equal(csvField("两\n行"), '"两\n行"');
});

test("an empty range is only a header and the file name carries the range", () => {
  assert.equal(historyCsv([]), `\uFEFF${HEADER}\r\n`);
  assert.equal(exportFileName(new Date(2026, 11, 15, 9).getTime(), new Date(2026, 11, 15, 10).getTime()), "resguard-20261215-0900_20261215-1000.csv");
});
