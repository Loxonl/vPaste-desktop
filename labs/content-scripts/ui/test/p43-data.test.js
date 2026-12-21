// @ts-check
/** P43 (研究 A11): the data and storage view over the host's inventory (fixtures/inventory.json). */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dataPage, reduce } from "../src/datastore.js";
import { renderData } from "../src/render-personal.js";

const INV = JSON.parse(readFileSync(new URL("./fixtures/inventory.json", import.meta.url), "utf8"));
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);

test("by category, honest sizes, shared counted once", () => {
  const html = renderData(dataPage(INV, "文本整理"));
  for (const c of ["普通设置", "常用动作", "我的样例", "词表引用", "缓存", "凭据绑定"]) assert.match(html, new RegExp(c));
  assert.match(html, /凭据绑定<\/th><td>0<\/td><td>不计量/);
  assert.match(html, /不是磁盘占用/);
  assert.match(html, /词表“固定替换”.*另有 1 处在用；只计一次/);
});

test("every clean-up shows its impact first and sends the plan's token", () => {
  let s = run(dataPage(INV, "文本整理"), [{ type: "ask", action: "删除常用动作" }]);
  let html = renderData(s);
  assert.match(html, /删除常用动作会影响：常用动作“会议纪要”/);
  assert.match(html, /删除后无法恢复/);
  s = run(s, [{ type: "confirm" }]);
  assert.deepEqual(s.outbound, [{ clean: "删除常用动作", token: INV.plans[2].token }]);
  const u = run(dataPage(INV, "文本整理"), [{ type: "ask", action: "解除词表绑定" }]);
  assert.match(renderData(u), /1 个任务正在运行，它们会用开始时的内容运行完/);
});

test("stale plans are shown again; failures do not claim success", () => {
  let s = run(dataPage(INV, "文本整理"), [{ type: "ask", action: "删除我的样例" }, { type: "confirm" }, { type: "hostStale", plan: { ...INV.plans[3], objects: ["样例“多行”", "样例“空行”", "样例“新的”"] } }]);
  assert.match(renderData(s), /样例“新的”/);
  s = run(s, [{ type: "confirm" }, { type: "hostFailed", action: "删除我的样例" }]);
  assert.match(String(s.notice), /没有完成，内容未改动/);
  assert.doesNotMatch(String(s.notice), /已完成/);
});
