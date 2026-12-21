// P18-05: the task centre after a restart, from the host's durable readings (journal::reading),
// and the "record not saved" note of the current session.
import { test } from "node:test";
import assert from "node:assert/strict";
import { panels, reduce, centre } from "../src/panel.js";
import { renderCentre, centreControls } from "../src/render-panel.js";

const lines = {
  originalOnly: [{ request: null, kind: "task", reading: "仅保存原文", prompt: "原文已保存，脚本未运行", retryOffered: true }],
  uncertain: [{ request: null, kind: "task", reading: "不确定", prompt: "运行被中断，无法确认是否已产生结果。请先查看结果再决定是否重新运行", retryOffered: false }],
  mail: [{ request: null, kind: "task", reading: "明确成功", prompt: "已完成", retryOffered: false },
    { request: "q1", kind: "mail.send", reading: "待确认", prompt: "可能已执行，请先核实，不会自动重试", retryOffered: false }],
};

test("restored rows come only from durable readings: no window, no result, nothing resumes", () => {
  let s = panels();
  s = reduce(s, { type: "restored", tasks: [
    { runId: "r-a", script: "整理空白", lines: lines.originalOnly },
    { runId: "r-b", script: "整理空白", lines: lines.uncertain },
    { runId: "r-c", script: "起草邮件", lines: lines.mail },
    { runId: "r-t", script: "临时", temporary: true, lines: lines.originalOnly },
  ] });
  assert.deepEqual(Object.keys(s.tasks), ["r-a", "r-b", "r-c"], "a temporary run never gets a card");
  assert.ok(s.dropped.includes("temporaryNotRestored"));
  assert.deepEqual(Object.keys(s.windows), [], "no window opens by itself");
  const c = centre(s);
  const byId = Object.fromEntries(c.finished.map((r) => [r.runId, r]));
  assert.deepEqual(byId["r-a"].actions, ["view", "rerun"], "only a run that provably never ran offers a re-run");
  assert.deepEqual(byId["r-b"].actions, ["view"], "an interrupted run is never offered as safe to repeat");
  assert.equal(byId["r-b"].note, lines.uncertain[0].prompt);
  assert.deepEqual(byId["r-c"].effects, [{ label: "mail.send：可能已执行，请先核实，不会自动重试", state: "unknown" }]);
  assert.equal(s.tasks["r-c"].status, "done");
  assert.equal(s.autoWrites, 0);
  const html = renderCentre(s, 0);
  assert.match(html, /aria-label="重新运行任务 甲"/);
  assert.match(html, /role="note"> 运行被中断/);
  assert.ok(centreControls(s).every((x) => !(x.runId === "r-b" && x.action === "rerun")));
});

test("the session keeps a copy that happened and only adds that the record was not saved", () => {
  let s = panels();
  s = reduce(s, { type: "launch", runId: "r1", script: "整理空白", input: "选区", output: "copyText", mainGen: 1 });
  s = reduce(s, { type: "unsaved", runId: "r1", note: "x" });
  assert.ok(s.dropped.includes("unsavedBeforeEnd"), "no note before the end");
  s = reduce(s, { type: "finish", runId: "r1", items: [{ label: "结果", text: "a b" }] });
  const before = s.tasks["r1"].status;
  s = reduce(s, { type: "unsaved", runId: "r1", note: "已复制。记录未保存，重启后可能显示为“不确定”，无需重复操作" });
  assert.equal(s.tasks["r1"].status, before, "the known end is unchanged");
  assert.equal(centre(s).finished[0].note, "已复制。记录未保存，重启后可能显示为“不确定”，无需重复操作");
  assert.doesNotMatch(renderCentre(s, 0), /失败/);
});
