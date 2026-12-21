// @ts-check
/** P37 (研究 A06): the version page's impact section over the host's report (fixtures/impact.json). */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { impactPage, reduce } from "../src/impact.js";
import { renderImpact } from "../src/render-personal.js";

const F = JSON.parse(readFileSync(new URL("./fixtures/impact.json", import.meta.url), "utf8"));
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);

test("each preset with its state and reasons; samples not run until asked", () => {
  const html = renderImpact(impactPage(F.before));
  assert.match(html, /会议纪要：<strong>需检查<\/strong>.*新版本不再提供选项 dash/s);
  assert.match(html, /代码：<strong>不受影响/);
  assert.match(html, /只去空白：<strong>不受影响/);
  assert.match(html, /多行：未运行/);
  assert.match(html, /权限没有增加/);
});

test("demo: one sample's result changes, the user looks at it and cancels; nothing changed", () => {
  let s = run(impactPage(F.before), [{ type: "runSamples" }]);
  assert.deepEqual(s.outbound, [{ runSamples: F.before.binding }]);
  s = run(s, [{ type: "hostSamples", report: F.after }]);
  let html = renderImpact(s);
  assert.match(html, /多行：当前实跑：新版本通过，结果与旧版本相同/);
  assert.match(html, /结尾空行：当前实跑：新版本输出不同，结果与旧版本不同/);
  s = run(s, [{ type: "viewDiff", id: 2, data: F.sampleDiff }]);
  html = renderImpact(s);
  assert.match(html, /查看变化：旧版本结果 → 新版本结果/);
  assert.match(html, /删除 1 行/);
  s = run(s, [{ type: "cancel" }]);
  assert.equal(s.decision, "cancelled");
  assert.match(renderImpact(s), /已取消更新.*没有改动/);
  assert.ok(!s.outbound.some((/** @type {any} */ o) => o.apply));
  assert.doesNotMatch(renderImpact(s), /data-act="confirm"/);
});

test("without the trial permission the candidate is not loaded", () => {
  const s = run(impactPage(F.before, { trial: false }), [{ type: "runSamples" }]);
  assert.deepEqual(s.outbound, []);
  assert.match(String(s.notice), /待验证/);
});

test("a stale report is re-verified before any switch; failure returns to the old version", () => {
  let s = run(impactPage(F.before), [{ type: "changed" }, { type: "confirm" }]);
  assert.deepEqual(s.outbound, [{ recheck: true }]);
  assert.match(renderImpact(s), /重新核实/);
  s = run(s, [{ type: "hostReport", report: F.before }, { type: "confirm" }]);
  assert.deepEqual(s.outbound.at(-1), { apply: F.before.binding });
  const failed = run(s, [{ type: "hostFailed" }]);
  assert.match(String(failed.notice), /已回到原版本.*没有改动/);
  assert.match(String(run(s, [{ type: "hostApplied" }]).notice), /已更新到 1\.1\.0/);
});

test("wider permission with identical sample results still needs the confirmation", () => {
  const s = impactPage(F.wider);
  const html = renderImpact(s);
  assert.match(html, /新版本新增权限：运行中询问（ui）。样例结果相同也不代表这项权限可以接受/);
  assert.ok(F.wider.samples.every((/** @type {any} */ x) => /结果与旧版本相同/.test(x.state)));
  assert.equal(F.wider.needsConfirm, true);
  assert.match(html, /data-act="confirm"/);
});
