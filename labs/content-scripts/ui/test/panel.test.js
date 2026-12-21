// @ts-check
import { test } from "node:test";
import assert from "node:assert/strict";
import { panels, reduce, centre, queueHead } from "../src/panel.js";
import { renderTaskWindow, renderCentre } from "../src/render-panel.js";

/** @param {import("../src/panel.js").PanelState} s @param {import("../src/panel.js").PanelEvent[]} es */
const run = (s, es) => es.reduce(reduce, s);
const three = [{ label: "商务版", text: "We will deliver on Friday." }, { label: "简洁版", text: "Friday delivery." }, { label: "直译版", text: "We deliver Friday." }];
const jia = { type: /** @type {const} */ ("launch"), runId: "r-jia", script: "翻译对照", input: "历史文字", output: "panel", interactive: true, mainGen: 1, services: ["translate.demo"] };
const yi = { type: /** @type {const} */ ("launch"), runId: "r-yi", script: "裁剪并压缩", input: "已选中图片", output: "saveFile", interactive: true, mainGen: 1 };

test("W3 concurrency: hide 甲, open main, finish 乙, recover 甲 still shows A's three translations; no automatic clipboard write", () => {
  let s = run(panels(), [jia, { type: "finish", runId: "r-jia", items: three }]);
  s = run(s, [{ type: "openMain" }, yi, { type: "ask", runId: "r-yi", requestId: "q-crop", kind: "choice" }]);
  assert.equal(s.windows["r-jia"].visible, false, "opening main hid the unpinned 甲");
  s = run(s, [{ type: "answer", runId: "r-yi", generation: 1, requestId: "q-crop", revision: 1, value: { x: 0, y: 0, width: 2, height: 2 } },
    { type: "effect", runId: "r-yi", effect: { label: "另存 裁剪.jpg", state: "accepted" } }, { type: "finish", runId: "r-yi" }, { type: "recover", runId: "r-jia" }]);
  assert.deepEqual(s.tasks["r-jia"].result?.items, three);
  assert.equal(s.windows["r-jia"].generation, 2);
  assert.deepEqual(s.clipboard, [], "panel and saveFile finishing out of order write nothing");
  const html = renderTaskWindow(s, "r-jia");
  assert.match(html, /We will deliver on Friday\./);
  assert.ok(!html.includes("裁剪.jpg"), "乙's effects never show in 甲");
  // Copying an item in 甲 is a new explicit action and the only write.
  s = reduce(s, { type: "copyItem", runId: "r-jia", generation: 2, index: 1 });
  assert.deepEqual(s.clipboard, [{ runId: "r-jia", text: "Friday delivery." }]);
  // A copy click from 甲's old generation is dropped.
  assert.equal(reduce(s, { type: "copyItem", runId: "r-jia", generation: 1, index: 0 }).clipboard.length, 1);
});

test("replaying an old answer after a rebuild changes neither task", () => {
  const ask = { type: /** @type {const} */ ("ask"), runId: "r-jia", requestId: "q1", kind: /** @type {const} */ ("question") };
  let s = run(panels(), [jia, ask, yi, { type: "ask", runId: "r-yi", requestId: "q2", kind: "question" }, { type: "recover", runId: "r-jia" }]);
  const before = structuredClone(s.tasks);
  // generation 1 is gone; the old view's answer, the other run's request, and a hidden window all fail.
  s = run(s, [{ type: "answer", runId: "r-jia", generation: 1, requestId: "q1", revision: 1, value: "旧" },
    { type: "answer", runId: "r-jia", generation: 2, requestId: "q2", revision: 2, value: "串" },
    { type: "answer", runId: "r-yi", generation: 1, requestId: "q2", revision: 1, value: "隐藏" },
    { type: "close", runId: "r-jia", generation: 1, how: "frame" }, { type: "ready", runId: "r-jia", generation: 1 }]);
  assert.deepEqual(s.tasks, before);
  assert.deepEqual(s.dropped, ["oldGeneration", "otherRequest", "hiddenWindow", "oldGeneration", "oldGeneration"]);
  assert.equal(s.windows["r-jia"].visible, true, "an old generation's close does not hide the new view");
  s = reduce(s, { type: "answer", runId: "r-jia", generation: 2, requestId: "q1", revision: 2, value: "新" });
  assert.deepEqual(s.tasks["r-jia"].answers, [{ requestId: "q1", value: "新" }]);
  assert.equal(s.tasks["r-yi"].ask?.requestId, "q2");
});

test("W2 pin: per window, survives losing focus and recovery, cleared on release; scripts cannot toggle", () => {
  let s = run(panels(), [jia, yi, { type: "recover", runId: "r-jia" }, { type: "pin", runId: "r-jia", on: true }]);
  s = run(s, [{ type: "recover", runId: "r-yi" }]);
  assert.deepEqual([s.windows["r-jia"].visible, s.windows["r-yi"].visible], [true, true], "switch to 乙: pinned 甲 stays");
  s = reduce(s, { type: "focus", to: { kind: "task", runId: "r-jia" } });
  assert.deepEqual([s.windows["r-jia"].visible, s.windows["r-yi"].visible], [true, false], "back to 甲: unpinned 乙 hides");
  s = reduce(s, { type: "rebuild", runId: "r-jia" });
  assert.deepEqual(s.windows["r-yi"], { runId: "r-yi", generation: 2, visible: false, pinned: false, onTop: false, revision: 2 }, "rebuilding 甲 leaves 乙 alone");
  // Unpin: still visible until the next loss of focus.
  s = run(s, [{ type: "pin", runId: "r-jia", on: false }]);
  assert.equal(s.windows["r-jia"].visible, true);
  s = run(s, [{ type: "focus", to: { kind: "other" } }]);
  assert.equal(s.windows["r-jia"].visible, false);
  // The host's own system picker or trusted confirm is the same interaction chain.
  s = run(s, [{ type: "recover", runId: "r-jia" }, { type: "focus", to: { kind: "chain", runId: "r-jia" } }]);
  assert.equal(s.windows["r-jia"].visible, true);
  // Hide wins over pin; recovery keeps the pin; release clears it.
  s = run(s, [{ type: "pin", runId: "r-jia", on: true }, { type: "hide", runId: "r-jia" }]);
  assert.equal(s.windows["r-jia"].visible, false);
  s = reduce(s, { type: "recover", runId: "r-jia" });
  assert.equal(s.windows["r-jia"].pinned, true);
  // Always-on-top is separate, off by default, and does not pin.
  s = run(s, [{ type: "pin", runId: "r-yi", on: true, by: "script" }, { type: "onTop", runId: "r-yi", on: true, by: "script" }, { type: "onTop", runId: "r-yi", on: true }]);
  assert.deepEqual([s.windows["r-yi"].pinned, s.windows["r-yi"].onTop], [false, true]);
  assert.deepEqual(s.dropped.slice(-2), ["scriptCannotToggle", "scriptCannotToggle"]);
  s = run(s, [{ type: "cancel", runId: "r-jia" }, { type: "release", runId: "r-jia" }, { type: "recover", runId: "r-jia" }]);
  assert.equal(s.windows["r-jia"], undefined, "released tasks cannot be reopened and lose their pin");
});

test("closing progress in any way is hiding: same runId, no cancel; 乙 keeps going; cancel stops only 甲", () => {
  for (const how of /** @type {const} */ (["frame", "system", "keyboard", "assistive"])) {
    let s = run(panels(), [jia, yi, { type: "recover", runId: "r-jia" }, { type: "progress", runId: "r-jia", step: "翻译第 1 段" }]);
    s = reduce(s, { type: "close", runId: "r-jia", generation: s.windows["r-jia"].generation, how });
    assert.equal(s.tasks["r-jia"].status, "running", how);
    assert.equal(s.windows["r-jia"].visible, false);
    assert.deepEqual(centre(s).running.map((r) => r.runId), ["r-jia", "r-yi"]);
    s = run(s, [{ type: "progress", runId: "r-jia", step: "翻译第 2 段" }, { type: "recover", runId: "r-jia" }]);
    assert.equal(s.tasks["r-jia"].step, "翻译第 2 段", "progress continued while hidden");
    s = reduce(s, { type: "cancel", runId: "r-jia" });
    assert.deepEqual([s.tasks["r-jia"].end?.code, s.tasks["r-yi"].status], ["CANCELLED", "running"]);
  }
});

test("closing an ordinary question keeps it waiting; closing a trusted confirmation refuses it; hiding never consents", () => {
  let s = run(panels(), [jia, { type: "ask", runId: "r-jia", requestId: "q1", kind: "question" }]);
  s = reduce(s, { type: "close", runId: "r-jia", generation: 1, how: "system" });
  assert.equal(s.tasks["r-jia"].status, "waiting");
  assert.deepEqual(s.tasks["r-jia"].answers, [], "no default answer");
  assert.deepEqual(centre(s).waiting.map((r) => r.runId), ["r-jia"]);
  s = run(s, [{ type: "recover", runId: "r-jia" }, { type: "tick", at: 119 }]);
  assert.match(renderTaskWindow(s, "r-jia"), /回答会交给脚本，请勿填写密码或密钥/);
  s = reduce(s, { type: "tick", at: 120 });
  assert.deepEqual(s.tasks["r-jia"].end, { code: "TIMEOUT", phase: "call" });

  let t = run(panels(), [yi, { type: "ask", runId: "r-yi", requestId: "c1", kind: "trusted" }, { type: "hide", runId: "r-yi" }, { type: "focus", to: { kind: "other" } }]);
  assert.equal(t.tasks["r-yi"].status, "waiting", "hidden or unfocused is neither yes nor no");
  t = run(t, [{ type: "recover", runId: "r-yi" }]);
  assert.equal(t.tasks["r-yi"].ask?.revision, 2, "reopening a pending confirmation gives it a new revision");
  assert.match(renderTaskWindow(t, "r-yi"), /<button type="button" id="back-r-yi" autofocus>返回<\/button>/, "default focus is 返回, never 确认");
  t = reduce(t, { type: "close", runId: "r-yi", generation: 2, how: "keyboard" });
  assert.deepEqual(t.tasks["r-yi"].end, { code: "PERMISSION_DENIED", phase: "call" });
  assert.deepEqual([t.queue, t.tasks["r-yi"].answers], [[], []]);
});

test("C5 queue: 乙 joins at 1 s, first seen at 119 s, can confirm at 120 s and not at 121 s; reopening never extends", () => {
  const base = () => run(panels(), [jia, { type: "ask", runId: "r-jia", requestId: "c-jia", kind: "trusted" }, { type: "tick", at: 1 },
    yi, { type: "ask", runId: "r-yi", requestId: "c-yi", kind: "trusted" }, { type: "hide", runId: "r-yi" }]);
  let s = base();
  assert.equal(queueHead(s), "c-jia");
  assert.match(renderTaskWindow(run(s, [{ type: "recover", runId: "r-yi" }]), "r-yi"), /排队等待确认，剩余 120 秒/);
  // Only the head of the queue can be confirmed.
  assert.deepEqual(run(s, [{ type: "recover", runId: "r-yi" }, { type: "answer", runId: "r-yi", generation: 2, requestId: "c-yi", revision: 2, value: true }]).dropped, ["notHeadOfQueue"]);
  s = run(s, [{ type: "tick", at: 60 }, { type: "rebuild", runId: "r-yi" }, { type: "tick", at: 119 }, { type: "recover", runId: "r-jia" },
    { type: "answer", runId: "r-jia", generation: 2, requestId: "c-jia", revision: 2, value: true }, { type: "recover", runId: "r-yi" }]);
  assert.equal(s.tasks["r-yi"].ask?.deadline, 121, "hide, rebuild and first view keep the deadline");
  const g = s.windows["r-yi"].generation, rev = s.windows["r-yi"].revision;
  assert.deepEqual([g, rev, s.tasks["r-yi"].ask?.revision], [3, 3, 3]);
  const ok = run(s, [{ type: "tick", at: 120 }, { type: "answer", runId: "r-yi", generation: g, requestId: "c-yi", revision: rev, value: true }]);
  assert.deepEqual(ok.tasks["r-yi"].answers, [{ requestId: "c-yi", value: true }]);
  // The same click one second later is never delivered.
  const late = run(s, [{ type: "tick", at: 121 }, { type: "answer", runId: "r-yi", generation: g, requestId: "c-yi", revision: rev, value: true }]);
  assert.deepEqual(late.tasks["r-yi"].answers, []);
  assert.deepEqual(late.tasks["r-yi"].end, { code: "TIMEOUT", phase: "deliver" });
  // A click stamped 121 s is refused even if no tick has run yet.
  const raced = run(s, [{ type: "answer", runId: "r-yi", generation: g, requestId: "c-yi", revision: rev, value: true, at: 121 }]);
  assert.deepEqual([raced.tasks["r-yi"].answers, raced.dropped.at(-1)], [[], "expired"]);
  // queue-hidden: never shown, still leaves on time, reopening asks nothing.
  const hidden = run(base(), [{ type: "tick", at: 121 }, { type: "recover", runId: "r-yi" }]);
  assert.equal(hidden.tasks["r-yi"].ask, null);
  assert.ok(!queueHead(hidden) || queueHead(hidden) !== "c-yi");
  assert.equal(centre(hidden).finished.find((r) => r.runId === "r-yi")?.note, "确认已超时，本次未提交");
  assert.doesNotMatch(renderTaskWindow(hidden, "r-yi"), /确认<\/button>/);
});

test("fast finish only shows a notice; a hidden panel finishing is never forced open", () => {
  let s = run(panels(), [{ type: "launch", runId: "r-trim", script: "去掉首尾空白", input: "已选中文本 · 24 字", output: "replaceText", mainGen: 1 }]);
  assert.deepEqual([s.main.visible, s.main.collapses, s.windows["r-trim"]], [false, 1, undefined]);
  const focus = s.focus;
  s = reduce(s, { type: "finish", runId: "r-trim", fast: true });
  assert.deepEqual(s.toasts, [{ text: "已复制处理结果", runId: "r-trim" }]);
  assert.deepEqual([s.focus, s.windows["r-trim"], s.main.visible], [focus, undefined, false]);
  // Hidden panel run: a notice without input text, no window.
  let p = run(panels(), [jia, { type: "hide", runId: "r-jia" }, { type: "finish", runId: "r-jia", items: three }]);
  assert.equal(p.windows["r-jia"].visible, false);
  assert.deepEqual(p.toasts, [{ text: "翻译对照 已完成", runId: "r-jia" }]);
  assert.ok(!p.toasts[0].text.includes("Friday") && !p.toasts[0].text.includes("历史文字"));
  // No notifications: the centre keeps it unread.
  p = run(panels({ notifications: false }), [jia, { type: "hide", runId: "r-jia" }, { type: "finish", runId: "r-jia", items: three }]);
  assert.deepEqual([p.toasts, centre(p).finished[0].unread], [[], true]);
  assert.ok(!renderCentre(p).includes("Friday"), "the centre never shows result text");
});

test("accepting collapses only the matching, focused main window, once", () => {
  const reopened = run(panels(), [{ type: "openMain" }, { ...jia, mainGen: 1 }]);
  assert.deepEqual([reopened.main.visible, reopened.main.collapses], [true, 0], "an older run never hides a main window opened later");
  const away = run(panels(), [{ type: "focus", to: { kind: "other" } }, { ...jia, interactive: false }]);
  assert.deepEqual([away.main.collapses, away.focus], [0, { kind: "other" }], "lost focus: no flash back, no pull forward");
  const once = run(panels(), [jia, yi]);
  assert.equal(once.main.collapses, 1);
});

test("a question while the user is elsewhere waits without coming forward", () => {
  let s = run(panels(), [jia, { type: "focus", to: { kind: "other" } }, { type: "ask", runId: "r-jia", requestId: "q1", kind: "choice" }]);
  assert.deepEqual([s.focus, s.windows["r-jia"].visible, s.tasks["r-jia"].unread], [{ kind: "other" }, false, true]);
  assert.match(renderCentre(s), /等待操作（1）/);
});

test("cancel is not a rollback; each effect keeps its own state", () => {
  let s = run(panels(), [jia, { type: "effect", runId: "r-jia", effect: { label: "邮件 1", state: "accepted" } },
    { type: "effect", runId: "r-jia", effect: { label: "邮件 2", state: "unknown" } }, { type: "cancel", runId: "r-jia" }]);
  const html = renderTaskWindow(s, "r-jia");
  assert.match(html, /邮件 1：已提交/);
  assert.match(html, /邮件 2：状态未知/);
  assert.match(html, /取消不会撤回已提交的动作/);
  s = run(s, [{ type: "progress", runId: "r-jia", step: "又一步" }, { type: "finish", runId: "r-jia", items: three }]);
  assert.deepEqual(s.dropped, ["progressAfterEnd", "finishAfterEnd"]);
});

test("exit names what is open; cancelling clears temporary sessions and flags unknown effects", () => {
  let s = run(panels(), [jia, { type: "launch", runId: "r-tmp", script: "去掉首尾空白", input: "外部选区", temporary: true, output: "panel", interactive: true, mainGen: 1 },
    { type: "ask", runId: "r-tmp", requestId: "q", kind: "question" }, yi, { type: "finish", runId: "r-yi", items: [{ label: "图", text: "x" }] },
    { type: "effect", runId: "r-jia", effect: { label: "发送", state: "unknown" } }, { type: "exit" }]);
  assert.deepEqual(s.exitPrompt, { running: 1, waiting: 1, unsaved: 1 });
  assert.equal(centre(s).waiting[0].input, "临时输入");
  assert.equal(run(s, [{ type: "exitChoice", choice: "back" }]).tasks["r-jia"].status, "running");
  s = reduce(s, { type: "exitChoice", choice: "cancelAll" });
  assert.equal(s.tasks["r-tmp"], undefined);
  assert.deepEqual(s.tasks["r-jia"].effects, [{ label: "发送（待核实）", state: "unknown" }]);
});

test("the frame is the host's: warnings, distinct copy names, indeterminate progress, escaped script text", () => {
  let s = run(panels(), [{ ...jia, script: "<img src=x>", tier: "high" }, { type: "progress", runId: "r-jia", step: "<b>步骤</b>" }]);
  let html = renderTaskWindow(s, "r-jia");
  assert.ok(!html.includes("<img") && !html.includes("<b>"));
  assert.match(html, /高权限：此脚本可启动外部程序/);
  assert.match(html, /在线服务：translate\.demo/);
  assert.match(html, /<div role="progressbar" aria-label="进度"><\/div>/, "no total, no percentage");
  assert.match(html, /aria-pressed="false">固定此窗口/);
  s = reduce(s, { type: "finish", runId: "r-jia", items: three });
  html = renderTaskWindow(s, "r-jia");
  assert.match(html, /aria-label="甲 · 商务版 · 复制"/);
  assert.match(html, /aria-label="甲 · 简洁版 · 复制"/);
  assert.match(html, /已完成 3 项/);
  const counted = run(panels(), [{ ...jia, total: 3 }, { type: "progress", runId: "r-jia", step: "b", done: 2 }]);
  assert.match(renderTaskWindow(counted, "r-jia"), /aria-valuemax="3" aria-valuenow="2"/);
});

test("P4 F-11c: a send that was never handed over reads 发送未提交, a refused one reads 拒收", () => {
  const mail = { type: /** @type {const} */ ("launch"), runId: "r-m", script: "发信", input: "周报", output: "mailReceipt", interactive: true, mainGen: 1, services: ["mail.demo"] };
  const ended = (/** @type {string} */ state) => run(panels(), [mail, { type: "effect", runId: "r-m", effect: { label: "发送", state } },
    { type: "fail", runId: "r-m", code: "SEND_REJECTED", phase: "call" }]);
  const notTaken = renderTaskWindow(ended("notSubmitted"), "r-m");
  assert.match(notTaken, /发送未提交/);
  assert.ok(!/拒收|拒绝/.test(notTaken), "never says the other side refused");
  assert.match(notTaken, /发送：未提交/);
  const refused = renderTaskWindow(ended("failed"), "r-m");
  assert.match(refused, /拒收了已提交的发送/);
  assert.ok(!refused.includes("发送未提交"));
  assert.match(refused, /发送：失败/);
});
