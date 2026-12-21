// @ts-check
// P11-03: waiting, empty result, partial failure, result saved but not delivered, target
// changed (window stays), pin and close. Each ending says what happened and what the user can
// do next, and nothing on screen runs the script or sends anything again.
import { test } from "node:test";
import assert from "node:assert/strict";
import { shell, reduce, view } from "../src/shell.js";
import { renderCentre } from "../src/render-panel.js";
import { SEQUENCES } from "../tools/trace.js";

const run = (/** @type {string} */ name) => SEQUENCES[name].reduce(reduce, shell());
/** Run up to step i (exclusive) of a named sequence. @param {string} name @param {number} i */
const upto = (name, i) => SEQUENCES[name].slice(0, i).reduce(reduce, shell());
const last = (/** @type {any} */ s) => s.trace[s.trace.length - 1].shows;
const AGAIN = /重新运行|重试|再次发送|重发/;
/** Buttons a user can press now. @param {string} html */
const buttons = (html) => [...html.matchAll(/<button[^>]*>([^<]*)<\/button>/g)].map((m) => m[1]);

test("waiting: progress without a total has no invented value; a question shows its time left", () => {
  const s = upto("form-required", 5);
  assert.match(view(s), /role="progressbar" aria-label="进度"><\/div>/);
  assert.match(last(s), /焦点：当前步骤/, "focus rests on the step line, never on 取消任务");
  assert.match(view(s), /<p aria-live="polite" tabindex="-1" aria-label="当前步骤：读取文字" data-focused="true">当前步骤/);
  const q = upto("form-required", 6);
  assert.match(view(q), /剩余 120 秒/);
  assert.match(view(q), /请勿填写密码或密钥/);
});

test("an empty result says nothing changed and offers no rerun", () => {
  const s = upto("empty-result", 6);
  assert.match(last(s), /没有结果/);
  assert.match(view(s), /没有产生结果。原文和剪贴板都没有改动/);
  assert.doesNotMatch(buttons(view(s)).join(" "), AGAIN);
});

test("a partial failure names what went through and warns that running again sends everything", () => {
  const s = upto("partial-failure", 11);
  const html = view(s);
  assert.match(html, /部分完成：1 项已提交，1 项没有完成。已提交的不会撤回，也不会自动重试；重新运行会再次提交全部内容/);
  assert.match(html, /第 1 批：已提交/);
  assert.match(html, /第 2 批：失败/);
  assert.doesNotMatch(buttons(html).join(" "), AGAIN);
  const after = run("partial-failure");
  assert.equal(Object.keys(after.panels.tasks).length, 1, "closing the window starts nothing");
});

test("a result that was saved but not written waits in the centre without a window", () => {
  const s = upto("delivery-failed", 5);
  assert.equal(s.stage, "main");
  assert.match(last(s), /提示：复制为纯文本：结果没有送达，已留在任务中心/);
  assert.equal(s.panels.clipboard.length, 0, "nothing was written");
  const c = run("delivery-failed");
  assert.match(renderCentre(c.panels), /data-unread="true"[^>]*>复制为纯文本/);
  assert.match(renderCentre(c.panels), /查看结果/);
});

test("a changed target keeps the window with the result to copy; closing it keeps the result", () => {
  const s = upto("target-changed", 6);
  assert.equal(s.stage, "task");
  assert.match(view(s), /原来的选区已经变化，没有替换。结果留在这个窗口/);
  assert.ok(buttons(view(s)).includes("复制此条"));
  const after = run("target-changed");
  assert.equal(after.stage, "main");
  assert.match(renderCentre(after.panels), /data-unread="true"/);
});

test("a pinned window stays when the user leaves; the pin shows in the window", () => {
  const s = upto("pin-and-leave", 7);
  assert.match(view(upto("pin-and-leave", 6)), /已固定：切换到其他窗口时保持显示/);
  assert.equal(s.panels.windows.r1.visible, true, "leaving for the library keeps a pinned window");
  const off = run("pin-and-leave");
  assert.doesNotMatch(last(off), /已固定/);
});

test("no ending in the sequences offers to run again", () => {
  for (const name of Object.keys(SEQUENCES)) {
    let s = shell();
    for (const e of SEQUENCES[name]) {
      s = reduce(s, e);
      // P27-02 (approved change, evidence/p27/raw-feedback-before-approval.txt): a row the host
      // restored as "原文已保存，脚本未运行" (P18-05, retryOffered) is not an ending and may
      // offer 重新运行; every other run-again button stays forbidden.
      const allowed = Object.values(s.panels.tasks).filter((t) => t.retry && !t.released).length;
      const again = buttons(view(s)).filter((b) => AGAIN.test(b));
      assert.ok(again.every((b) => b === "重新运行") && again.length <= allowed, `${name} @ ${s.trace.length - 1}: ${again.join(" ")}`);
    }
  }
});
