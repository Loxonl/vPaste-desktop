// P27-04: what a person must read before deciding (grant, send preview, trust sources, a
// refusal, a note about the record, an effect, a recovery path) is never shortened by the
// view, at any length. The host rejects a progress label over 40 characters (core k4.rs);
// the view does not shorten one either. Synthetic text; no browser, so this checks the
// markup and the stylesheet, not pixels (see preview/CHECKS.md for the manual pass).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { esc } from "../src/html.js";
import * as act from "../src/actions.js";
import * as panel from "../src/panel.js";
import * as lib from "../src/library.js";
import { renderDialog } from "../src/render-actions.js";
import { renderTaskWindow, renderCentre } from "../src/render-panel.js";
import { renderLibrary } from "../src/render-library.js";

const zh = "这是一段很长的中文说明，用来确认界面不会替用户省略需要读的内容。".repeat(20);
const token = "x".repeat(300);
const addr = (/** @type {number} */ i) => `recipient-${i}-${"a".repeat(40)}@example.test`;
const whole = (/** @type {string} */ html, /** @type {string} */ s, /** @type {string} */ what) => assert.ok(html.includes(esc(s)), `${what}: not shown in full (${s.length} chars)`);
const CUT = /…|\.\.\.<|text-overflow|line-clamp/;

test("a send preview shows every recipient, the subject, the body and every attachment", () => {
  const to = Array.from({ length: 40 }, (_, i) => addr(i));
  const mail = { to, cc: [addr(99)], subject: zh.slice(0, 200), body: `${zh}\n${token}`, attachments: [`${token}.pdf`, "报告.pdf"], account: "合成账号 A" };
  const html = renderDialog(act.sendPreview(mail));
  for (const a of [...to, addr(99), ...mail.attachments]) whole(html, a, "recipient or attachment");
  whole(html, mail.subject, "subject");
  for (const line of mail.body.split("\n")) whole(html, line, "body");
  assert.doesNotMatch(html, CUT);
});

test("a grant page and a trust preview show the service, what is sent and every source in full", () => {
  const g = renderDialog(act.grantPage({ service: `translate.${token}`, types: act.scopeWords(["original", `serviceResult:${token}`]), shown: zh, canRemember: true, op: "process.translate", purpose: zh.slice(0, 300) }));
  whole(g, `translate.${token}`, "service"); whole(g, zh, "what is sent"); whole(g, `${token} 返回的结果`, "scope");
  const sources = [`toolA · ${zh.slice(0, 120)} · 1.2.0`, `toolB · ${token} · 9.9.9`];
  const t = renderDialog(act.trustPreview({ changed: ["version", "packageDigest"], sources }));
  for (const s of sources) whole(t, s, "trust source");
  whole(t, act.TRUST_NOTICE, "trust notice");
  assert.doesNotMatch(g + t, CUT);
});

test("task window and centre keep long effects, notes, inputs and the end in full", () => {
  let p = panel.panels();
  p = panel.reduce(p, { type: "launch", runId: "r", script: zh.slice(0, 100), input: `${token}.txt`, output: "panel", interactive: true, mainGen: 1 });
  p = panel.reduce(p, { type: "progress", runId: "r", step: "第 2 / 3 步：".padEnd(40, "长") });
  whole(renderTaskWindow(p, "r"), "第 2 / 3 步：".padEnd(40, "长"), "a 40-character progress label");
  p = panel.reduce(p, { type: "effect", runId: "r", effect: { label: `${zh.slice(0, 150)}${token}`, state: "unknown" } });
  p = panel.reduce(p, { type: "finish", runId: "r", items: [{ label: zh.slice(0, 60), text: `${zh}${token}` }] });
  p = panel.reduce(p, { type: "unsaved", runId: "r", note: `记录未保存，${zh}` });
  const w = renderTaskWindow(p, "r"), c = renderCentre(p, 0);
  whole(w, `${zh.slice(0, 150)}${token}`, "effect in the window");
  whole(w, `${zh}${token}`, "result");
  whole(c, `记录未保存，${zh}`, "centre note");
  whole(c, `${token}.txt`, "centre input");
  let r = panel.reduce(panel.panels(), { type: "restored", tasks: [{ runId: "x", script: zh.slice(0, 80), lines: [{ request: null, kind: "task", reading: "不确定", prompt: zh, retryOffered: false },
    { request: "q", kind: token, reading: "待确认", prompt: zh, retryOffered: false }] }] });
  whole(renderCentre(r, 0), zh, "restored prompt");
  assert.doesNotMatch(w + c, CUT);
});

test("the library keeps a long recovery path and a long refusal in full", () => {
  const l = lib.library({ now: 1, installs: [{ install: "x", origin: "private", id: "x.long", name: `${zh.slice(0, 50)}${token}`, version: "1.0.0", digest: "0".repeat(64),
    previous: null, disabled: "broken", grants: [], secrets: [], settings: {}, text: "x", running: 0, recovery: `删除后重新安装 ${token}.json，然后${zh}`, pending: [], unbound: [] }] });
  const html = renderLibrary(l);
  whole(html, `删除后重新安装 ${token}.json，然后${zh}`, "recovery path");
  whole(html, `${zh.slice(0, 50)}${token}`, "script name");
  assert.doesNotMatch(html, CUT);
});

test("the stylesheet wraps long words where people read decisions and never clips them", () => {
  const css = readFileSync(new URL("../preview/styles.css", import.meta.url), "utf8");
  assert.doesNotMatch(css, /text-overflow|line-clamp/);
  for (const sel of [".cs-effects li", ".cs-centre li", "[role=\"alert\"]", "dd", "li"]) assert.ok(css.includes(sel), `${sel} has a wrapping rule`);
  // Overflow is hidden only on the progress bar and the visually hidden helper.
  const hidden = [...css.matchAll(/([^{}]+)\{[^}]*overflow:\s*hidden/g)].map((m) => m[1].trim());
  assert.deepEqual(hidden, [".cs-visually-hidden", "[role=\"progressbar\"]"]);
});
