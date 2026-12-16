import test from "node:test";
import assert from "node:assert/strict";

import { latestRequests } from "../latest.mjs";

/** 一个可以稍后再给结果的请求。 */
function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

test("a slow old answer never overwrites a newer one", async () => {
  const gate = latestRequests();
  const first = deferred();
  const second = deferred();
  const used = [];
  const failed = (error) => used.push(error.message);
  const running = [
    gate.send(() => first.promise, (answer) => used.push(answer), failed),
    gate.send(() => second.promise, (answer) => used.push(answer), failed),
  ];
  // 第二个请求先回来
  second.resolve("新数据");
  await running[1];
  assert.deepEqual(used, ["新数据"]);
  // 第一个这才回来：已经过时，扔掉
  first.resolve("旧数据");
  await running[0];
  assert.deepEqual(used, ["新数据"]);
});

test("only the newest request gets to report a failure", async () => {
  const gate = latestRequests();
  const first = deferred();
  const second = deferred();
  const used = [];
  const failures = [];
  const failed = (error) => failures.push(error.message);
  const running = [
    gate.send(() => first.promise, (answer) => used.push(answer), failed),
    gate.send(() => second.promise, (answer) => used.push(answer), failed),
  ];
  // 旧请求失败时新请求还在路上：什么都不说，等新请求的结果
  first.reject(new Error("旧请求的失败"));
  await running[0];
  assert.deepEqual([used, failures], [[], []]);
  second.resolve("新数据");
  await running[1];
  assert.deepEqual([used, failures], [["新数据"], []]);
  // 最新的一次失败了才报
  await gate.send(
    () => Promise.reject(new Error("最新的失败")),
    (answer) => used.push(answer),
    failed,
  );
  assert.deepEqual([used, failures], [["新数据"], ["最新的失败"]]);
});
