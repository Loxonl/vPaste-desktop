// @ts-check
/**
 * Phase 2 D5: user flows that start at the selector, one test per flow, plus the window and
 * library continuity checks. The test plays the host between the state machines: it reads
 * what the selector locked (`launched`), opens the host view that step names (grant page,
 * trust preview, consent, crop), then drives the task window and the result view.
 *
 * What is simulated, and marked so in 62-flows.tsv:
 * - processing results are supplied by the test as the host double; the real execution of
 *   local.trim and the K5 samples is covered by the Rust harness replay (26-*, 30-34-*);
 * - "PDF" uses a converter that is only a stand-in (G-32-1 待选库, see PDF-EVALUATION.md);
 * - "translate" uses translate.demo, a synthetic service; nothing leaves the process;
 * - time is the panel's own fake clock (tick events), never the wall clock.
 * No browser is used (G-40-1). With $CS_JSDOM set, every step's markup is also parsed by
 * jsdom and checked for unique ids, named buttons and no script-supplied markup. With
 * $CS_EVIDENCE_DIR set, each step's markup is written as 62-NN-*.html with 62-flows.tsv.
 */
import { test, after } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createRequire } from "node:module";
import * as sel from "../src/selector.js";
import * as panel from "../src/panel.js";
import * as act from "../src/actions.js";
import * as lib from "../src/library.js";
import * as auth from "../src/author.js";
import { renderSelector } from "../src/render-entry.js";
import { renderTaskWindow, renderCentre } from "../src/render-panel.js";
import { renderDialog, renderContent } from "../src/render-actions.js";
import { renderLibrary } from "../src/render-library.js";
import { renderAuthor } from "../src/render-author.js";
import { page } from "../preview/scenarios.js";
import { catalog } from "./fixtures.js";

const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
/** @type {{ name: string, text: string, result: any }[]} */
const IMPORTS = JSON.parse(readFileSync(new URL("./fixtures/import.json", import.meta.url), "utf8"));
const imp = (/** @type {string} */ n) => /** @type {any} */ (IMPORTS.find((x) => x.name === n));
const NOW = 1_800_000_000;
const k = (/** @type {string} */ key, shift = false) => ({ type: /** @type {"key"} */ ("key"), key, shift });
const runAll = (/** @type {any} */ r, /** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(r, s);

// Synthetic rows for flows the K5 samples do not have (same shape as fixtures.catalog()).
const base = { version: "1.0.0", platforms: ["windows", "macos"], tier: /** @type {"normal"} */ ("normal"), services: [], missing: [], configured: true, source: "本机" };
/** @type {sel.Script[]} */
const EXTRA = [
  { ...base, id: "local.merge", install: "i-merge", name: "合并多条文字", description: "按选择顺序合并，每条之间空一行", input: ["text"], output: "panel" },
  { ...base, id: "local.jsonfmt", install: "i-json", name: "整理 JSON", description: "缩进两格并按原顺序保留字段", input: ["text"], output: "replaceText" },
  { ...base, id: "example.convert", install: "i-convert", name: "转成 JPEG", description: "把所选图片另存为 JPEG", input: ["image"], output: "saveFile" },
];
const ROWS = [...catalog(), ...EXTRA];
const TEXT_SEL = { summary: "已选中文本 · 24 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
const HIST3 = { summary: "历史 3 条 · 文本", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("history") };
const TEMP = { summary: "临时输入 · 12 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("temporary") };
const IMAGE = { summary: "已选图片 · 1 张", kind: /** @type {const} */ ("image"), origin: /** @type {const} */ ("selection") };
const FILES3 = { summary: "已选文件 · 3 个", kind: /** @type {const} */ ("files"), origin: /** @type {const} */ ("selection") };

/** Pick a row the way a person does (focus it, Enter) and return what the selector locked. */
function choose(/** @type {any} */ input, /** @type {string} */ id, platform = "windows", rows = ROWS) {
  const S = runAll(sel.reduce, sel.selector(input, platform, rows), [{ type: "focusRow", id }, k("Enter")]);
  return { S, launched: S.launched[0] };
}

// ---- optional jsdom pass and evidence -------------------------------------------------------

const jsdomPath = process.env.CS_JSDOM;
const JSDOM = jsdomPath ? createRequire(import.meta.url)(jsdomPath).JSDOM : null;

// P4 §4: a skipped DOM pass must be visible in the log, not silent. This test always runs and
// passes; its diagnostic line says whether every step below was also parsed by jsdom.
// Look for "DOM 检查：已启用" or "DOM 检查：已跳过" in the test output.
test("DOM check status is reported", (t) => {
  t.diagnostic(JSDOM ? "DOM 检查：已启用（CS_JSDOM 已设置）" : "DOM 检查：已跳过（未设置 CS_JSDOM）");
});

/** @param {string} html */
function domCheck(html) {
  if (!JSDOM || !html) return;
  const d = new JSDOM(`<!DOCTYPE html><body>${html}</body>`).window.document;
  const ids = [...d.querySelectorAll("[id]")].map((e) => e.id);
  assert.equal(new Set(ids).size, ids.length, `duplicate id in ${ids.join(",")}`);
  for (const b of d.querySelectorAll("button")) assert.ok((b.getAttribute("aria-label") ?? b.textContent ?? "").trim(), "every button has a name");
  assert.equal(d.querySelectorAll("script, style, iframe, object, embed, form").length, 0, "no active markup");
  for (const e of d.querySelectorAll("*")) for (const a of e.getAttributeNames()) assert.ok(!a.startsWith("on"), `no inline handler ${a}`);
}

/** @type {[string, string, string, string, string][]} flow, step, html, note, simulated */
const shots = [];
/** @param {string} flow @param {string} step @param {string} html @param {string} note @param {string} [sim] */
function shot(flow, step, html, note, sim = "") { domCheck(html); shots.push([flow, step, html, note, sim]); }

after(() => {
  const dir = process.env.CS_EVIDENCE_DIR;
  if (!dir) return;
  const rows = ["序号\t流程\t步骤\t文件\t说明\t模拟项\t渲染"];
  shots.forEach(([flow, step, html, note, sim], i) => {
    const file = `62-${String(i + 1).padStart(2, "0")}-${flow}-${step}.html`;
    writeFileSync(join(dir, file), page(/** @type {any} */ ({ id: `flow-${flow}-${step}`, title: note, view: () => html, state: null }), { css: "52-styles.css" }));
    rows.push(`${i + 1}\t${flow}\t${step}\t${file}\t${note}\t${sim || "无"}\t未渲染（云端无浏览器，G-40-1）`);
  });
  writeFileSync(join(dir, "62-flows.tsv"), rows.join("\n") + "\n");
});

const HOST = "处理结果由测试替身给出";

// ---- flows ----------------------------------------------------------------------------------

test("text cleanup: selection → local.trim → start at once, fast copy opens no window", () => {
  const { S, launched } = choose(TEXT_SEL, "local.trim");
  assert.deepEqual([launched.install, launched.version, launched.next], ["i-trim", "1.0.0", "start"]);
  assert.deepEqual(launched.checks, ["复制到剪贴板", "本次运行会将选中内容保存到历史"]);
  shot("trim", "selector", renderSelector(S), "选区启动去首尾空白");
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "r1", script: "去掉首尾空白", input: "已选中文本", output: "copyText", interactive: false, mainGen: 1 },
    { type: "finish", runId: "r1", fast: true }]);
  assert.equal(P.main.visible, false, "the main window collapses for the run it launched");
  assert.deepEqual(Object.keys(P.windows), [], "a fast operation never opens a window");
  assert.deepEqual(P.toasts.map((t) => t.text), ["已复制处理结果"]);
  assert.deepEqual(P.clipboard, [], "the panel writes nothing; the copy is the host's delivery");
  shot("trim", "centre", renderCentre(P), "任务中心只记一条已完成", HOST);
});

test("format conversion: lossy conversion asks first, Esc means cancel and nothing starts", () => {
  const { launched } = choose(IMAGE, "example.convert");
  assert.equal(launched.next, "start");
  let C = act.consent({ loses: ["transparency"] });
  assert.equal(C.controls[C.focus].id, "cancel", "opens on the safe control");
  shot("convert", "consent", renderDialog(C), "转换前确认透明区域");
  assert.deepEqual(act.reduce(C, k("Escape")).decision, { id: "cancel" });
  assert.deepEqual(act.reduce(C, k("Enter")).decision, { id: "cancel" }, "a stray Enter does not agree");
  C = runAll(act.reduce, C, [k("Tab"), k("Enter"), { type: "click", id: "cancel" }]);
  assert.deepEqual(C.decision, { id: "agree" });
  assert.deepEqual(C.log, ["afterDecision"], "after the first decision nothing else counts");
  let R = act.results("甲", [{ label: "JPEG", text: "图片.jpg · 1200 × 800" }], { saveAs: true });
  R = runAll(act.reduce, R, [{ type: "click", id: "save" }, { type: "saveResult", status: "saved", name: "图片.jpg" }]);
  assert.equal(R.data.save, "saved:图片.jpg");
  shot("convert", "saved", renderDialog(R), "另存为 JPEG 后", HOST);
});

test("multi-item merge: three history items keep their original text, result copies only on request", () => {
  const { launched } = choose(HIST3, "local.merge");
  assert.deepEqual(launched.checks, ["在面板中显示结果", "沿用历史原文"], "history input is not saved again");
  const merged = "第一条\n\n第二条\n\n第三条";
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "m", script: "合并多条文字", input: "历史 3 条", output: "panel", interactive: true, mainGen: 1 },
    { type: "progress", runId: "m", step: "合并第 2 条", done: 2 },
    { type: "finish", runId: "m", items: [{ label: "合并结果", text: merged }] }]);
  assert.equal(P.tasks.m.status, "done");
  assert.deepEqual(P.clipboard, []);
  shot("merge", "result", renderTaskWindow(P, "m"), "合并结果待复制", HOST);
  P = panel.reduce(P, { type: "copyItem", runId: "m", generation: 1, index: 0 });
  assert.deepEqual(P.clipboard, [{ runId: "m", text: merged }]);
});

test("JSON error: a script error ends the run, writes nothing, and script markup stays text", () => {
  const { launched } = choose(TEXT_SEL, "local.jsonfmt");
  assert.equal(launched.next, "start");
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "j", script: "整理 JSON", input: "已选中文本", output: "replaceText", interactive: true, mainGen: 1 },
    { type: "fail", runId: "j", code: "SCRIPT_ERROR", phase: "run" }]);
  assert.deepEqual([P.tasks.j.status, P.tasks.j.end], ["stopped", { code: "SCRIPT_ERROR", phase: "run" }]);
  assert.equal(P.tasks.j.result, null);
  assert.deepEqual(P.clipboard, []);
  const html = renderTaskWindow(P, "j");
  assert.match(html, /role="alert">脚本出错，已停止。没有写入任何内容。/);
  const blocks = act.content([{ kind: "error", text: "第 3 行第 9 列：缺少逗号 <b>" }, { kind: "button", text: "重试" }, { kind: "text", text: "x", onClick: "y" }]);
  assert.deepEqual(blocks.refused, ["button", "text"]);
  assert.equal(renderContent(blocks.kept), '<p class="cs-error">第 3 行第 9 列：缺少逗号 &lt;b&gt;</p>');
  shot("json", "error", html + renderContent(blocks.kept), "JSON 错误只显示说明", HOST);
  assert.equal(panel.reduce(P, { type: "finish", runId: "j", items: [{ label: "迟到", text: "{}" }] }).dropped.at(-1), "finishAfterEnd");
});

test("image crop: invalid boxes cannot be confirmed, Enter in a field never confirms", () => {
  const { launched } = choose(IMAGE, "example.crop");
  assert.deepEqual(launched.checks, ["另存为…", "本次运行会将选中内容保存到历史"]);
  let D = act.crop({ width: 1200, height: 800 });
  D = runAll(act.reduce, D, [{ type: "set", field: "x", value: 1000 }, { type: "set", field: "width", value: 400 }]);
  assert.equal(D.controls.find((c) => c.id === "confirm")?.disabled, true);
  shot("crop", "invalid", renderDialog(D), "选框超出图片");
  D = act.reduce(D, { type: "click", id: "confirm" });
  assert.deepEqual([D.decision, D.log.at(-1)], [null, "disabled:confirm"]);
  D = runAll(act.reduce, D, [{ type: "set", field: "width", value: 190 }, k("ArrowUp", true), k("Enter")]);
  assert.equal(D.data.box.x, 1010, "Shift+Up moves the focused field by 10");
  assert.equal(D.decision, null, "Enter in a field never confirms");
  D = act.reduce(D, { type: "click", id: "confirm" });
  assert.deepEqual(D.decision, { id: "confirm", value: { x: 1010, y: 0, width: 190, height: 800 } });
});

test("simulated PDF: missing converter is listed with its reason, a new dependency snapshot needs a fresh focus", () => {
  let S = sel.selector(FILES3, "windows", ROWS);
  assert.deepEqual(sel.rows(S).unavailable.map((r) => [r.script.id, r.reasons]), [["example.pdf", ["缺少依赖：PDF 转换器"]]]);
  S = runAll(sel.reduce, S, [{ type: "toggleUnavailable" }, { type: "focusRow", id: "example.pdf" }, k("Enter")]);
  assert.deepEqual(S.launched, [], "an unavailable row can never be launched");
  shot("pdf", "unavailable", renderSelector(S), "缺少转换器时的原因");
  S = runAll(sel.reduce, S, [{ type: "deps", missing: { "example.pdf": [] } }, k("Enter")]);
  assert.deepEqual(S.launched, [], "the snapshot raised the revision and dropped the focus");
  S = runAll(sel.reduce, S, [{ type: "focusRow", id: "example.pdf" }, k("Enter")]);
  assert.deepEqual([S.launched[0].id, S.launched[0].revision], ["example.pdf", S.revision]);
  let R = act.results("甲", [{ label: "合成 PDF", text: "3 个文件 · 按所选顺序 · 模拟转换" }], { saveAs: true });
  R = runAll(act.reduce, R, [{ type: "click", id: "save" }, { type: "saveResult", status: "cancelled" }]);
  assert.deepEqual([R.open, R.data.save, R.data.notice], [true, null, "未保存，结果仍可领取"]);
  shot("pdf", "save-cancelled", renderDialog(R), "取消另存后结果仍在", `${HOST}；PDF 转换器为替身（G-32-1 待选库）`);
  R = runAll(act.reduce, R, [{ type: "click", id: "save" }, { type: "saveResult", status: "saved", name: "合成.pdf" }]);
  assert.equal(R.data.save, "saved:合成.pdf");
});

test("simulated translate: temporary input can only be allowed once, refusal starts nothing, temporary tasks end with the app", () => {
  const { launched } = choose(TEMP, "example.translate");
  assert.equal(launched.next, "grantPage");
  assert.deepEqual(launched.checks, ["使用翻译服务处理文本", "替换原选区", "仅本次使用，不保存"]);
  const G0 = act.grantPage({ service: "translate.demo", types: ["文字"], shown: "临时输入（12 字）", canRemember: false });
  assert.deepEqual(act.tabOrder(G0), ["拒绝", "仅本次"]);
  shot("translate", "grant", renderDialog(G0), "临时输入只能允许本次", "translate.demo 为合成服务");
  assert.deepEqual(act.reduce(G0, k("Enter")).decision, { id: "deny" }, "Enter on open refuses");
  const G = runAll(act.reduce, G0, [k("Tab"), k("Enter")]);
  assert.deepEqual(G.decision, { id: "once" });
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "t", script: "译成英文并替换", input: "临时输入", temporary: true, output: "replaceText", services: ["translate.demo"], interactive: true, mainGen: 1 },
    { type: "progress", runId: "t", step: "等待翻译服务" }]);
  assert.equal(P.tasks.t.input, "临时输入");
  assert.match(renderTaskWindow(P, "t"), /在线服务：translate\.demo/);
  shot("translate", "running", renderTaskWindow(P, "t"), "运行窗口标出在线服务", "translate.demo 为合成服务");
  P = runAll(panel.reduce, P, [{ type: "exit" }]);
  assert.deepEqual(P.exitPrompt, { running: 1, waiting: 0, unsaved: 0 });
  P = panel.reduce(P, { type: "exitChoice", choice: "cancelAll" });
  assert.deepEqual(Object.keys(P.tasks), [], "a temporary session does not survive the app");
});

test("script import: a broken script shows its field and line and installs nothing; a good one previews, saves, never runs", () => {
  let A = runAll(auth.reduce, auth.author(), [{ type: "paste", text: imp("bad-output").text }, { type: "imported", result: imp("bad-output").result }]);
  assert.deepEqual([A.step, A.problem?.code, A.problem?.field, A.problem?.line, A.installed.length], ["start", "FORMAT_INVALID", "/output", 2, 0]);
  assert.ok(A.draft, "the draft stays for editing");
  shot("import", "problem", renderAuthor(A), "导入失败指出字段和行");
  A = runAll(auth.reduce, A, [{ type: "paste", text: imp("trim-v2").text }, { type: "imported", result: imp("trim-v2").result }]);
  assert.equal(A.step, "preview");
  A = runAll(auth.reduce, A, [{ type: "save" }]);
  assert.deepEqual([A.installed.length, A.installed[0].version, A.installed[0].trusted, A.starts], [1, "1.1.0", false, 0]);
  shot("import", "saved", renderAuthor(A), "保存后未运行");
});

test("update rollback: a failed switch stays on the old version; rollback is its own choice and drops grants", () => {
  const entry = CAT.entries.find((/** @type {any} */ e) => e.id === "local.trim" && e.version === "1.0.0");
  /** @type {lib.Install} */
  const trim = { install: "c-trim", origin: "curated", source: "official", id: "local.trim", name: entry.name, version: "1.0.0", digest: entry.canonicalSha256,
    previous: null, disabled: null, grants: ["ui"], secrets: [], settings: {}, text: imp("k5:local.trim").result.canonical, running: 0 };
  let L = runAll(lib.reduce, lib.library({ installs: [trim], now: NOW }), [{ type: "catalog", catalog: CAT, now: NOW }, { type: "tab", tab: "updates" },
    { type: "update", install: "c-trim" }, { type: "confirm" }, { type: "switched", ok: false }]);
  assert.equal(L.installs[0].version, "1.0.0");
  assert.match(String(L.notice), /更新没有完成，仍在使用 1\.0\.0/);
  shot("update", "failed", renderLibrary(L), "更新失败仍用旧版");
  L = runAll(lib.reduce, L, [{ type: "update", install: "c-trim" }, { type: "confirm" }, { type: "switched", ok: true }]);
  const upd = L.installs[0].version;
  assert.notEqual(upd, "1.0.0");
  L = runAll(lib.reduce, L, [{ type: "tab", tab: "mine" }, { type: "rollback", install: "c-trim" }, { type: "confirm" }]);
  assert.deepEqual([L.installs[0].version, L.installs[0].deferred, L.installs[0].grants], ["1.0.0", upd, []]);
  assert.match(String(L.notice), /已发出的邮件、导出的文件和历史不会撤销/);
  shot("update", "rolled-back", renderLibrary(L), "回退后需要重新授权");
  assert.equal(L.runs, 0);
});

// ---- windows and library continuity -----------------------------------------------------------

test("result window and library page: leaving for the library hides an unpinned window, the result waits in the centre", () => {
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "a", script: "对照大小写", input: "已选中文本", output: "panel", interactive: true, mainGen: 1 },
    { type: "finish", runId: "a", items: [{ label: "大写", text: "ABC" }, { label: "小写", text: "abc" }] },
    { type: "focus", to: { kind: "other" } }]); // the person opens the library page
  assert.equal(P.windows.a.visible, false);
  let L = runAll(lib.reduce, lib.library({ now: NOW }), [{ type: "tab", tab: "curated" }, { type: "tab", tab: "mine" }]);
  assert.equal(L.runs, 0, "browsing the library runs nothing and touches no task");
  assert.equal(P.tasks.a.result?.items.length, 2);
  P = panel.reduce(P, { type: "close", runId: "a", generation: 1, how: "keyboard" });
  assert.deepEqual([P.windows.a, P.tasks.a.unread, panel.centre(P).finished[0].actions], [undefined, true, ["view", "release"]]);
  shot("continuity", "centre", renderCentre(P), "关窗后结果留在任务中心", HOST);
  P = panel.reduce(P, { type: "recover", runId: "a" });
  assert.equal(P.windows.a.generation, 2);
  assert.equal(panel.reduce(P, { type: "copyItem", runId: "a", generation: 1, index: 0 }).dropped.at(-1), "oldGeneration", "a click on the old view is ignored");
  P = runAll(panel.reduce, P, [{ type: "copyItem", runId: "a", generation: 2, index: 1 }, { type: "release", runId: "a" }]);
  assert.deepEqual(P.clipboard, [{ runId: "a", text: "abc" }]);
  assert.deepEqual(panel.centre(P).finished, [], "released results leave the centre");
});

test("cancel and recover: cancel keeps submitted effects; recovering a waiting window never extends its deadline", () => {
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "w", script: "发送选中文字", input: "已选中文本", output: "mailReceipt", interactive: true, mainGen: 1 },
    { type: "effect", runId: "w", effect: { label: "邮件 1", state: "accepted" } },
    { type: "ask", runId: "w", requestId: "q", kind: "question" },
    { type: "hide", runId: "w" }, { type: "tick", at: 60 }, { type: "recover", runId: "w" }]);
  assert.equal(P.tasks.w.ask?.deadline, panel.WAIT_SECONDS, "the deadline stays where it was");
  const C = panel.reduce(P, { type: "cancel", runId: "w" });
  assert.deepEqual([C.tasks.w.end, C.tasks.w.effects], [{ code: "CANCELLED", phase: "call" }, [{ label: "邮件 1", state: "accepted" }]]);
  assert.match(renderTaskWindow(C, "w"), /取消不会撤回已提交的动作/);
  shot("cancel", "cancelled", renderTaskWindow(C, "w"), "取消后已提交动作仍在", HOST);
  const T = panel.reduce(P, { type: "tick", at: panel.WAIT_SECONDS });
  assert.deepEqual(T.tasks.w.end, { code: "TIMEOUT", phase: "call" });
  assert.equal(panel.reduce(T, { type: "cancel", runId: "w" }).dropped.at(-1), "cancelAfterEnd");
});

test("close and pin: a pinned window survives focus loss, scripts cannot pin, closing a confirmation refuses it", () => {
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "p", script: "对照大小写", input: "已选中文本", output: "panel", interactive: true, mainGen: 1 },
    { type: "pin", runId: "p", on: true }, { type: "focus", to: { kind: "other" } }]);
  assert.equal(P.windows.p.visible, true);
  assert.equal(panel.reduce(P, { type: "pin", runId: "p", on: false, by: "script" }).dropped.at(-1), "scriptCannotToggle");
  assert.match(renderTaskWindow(P, "p"), /aria-pressed="true">固定此窗口/);
  const H = panel.reduce(P, { type: "close", runId: "p", generation: 1, how: "frame" });
  assert.deepEqual([H.windows.p.visible, H.tasks.p.status], [false, "running"], "closing during progress only hides");
  P = runAll(panel.reduce, P, [{ type: "focus", to: { kind: "task", runId: "p" } }, { type: "ask", runId: "p", requestId: "c", kind: "trusted" }]);
  shot("pin", "trusted", renderTaskWindow(P, "p"), "宿主确认默认返回");
  P = panel.reduce(P, { type: "close", runId: "p", generation: 1, how: "system" });
  assert.deepEqual(P.tasks.p.end, { code: "PERMISSION_DENIED", phase: "call" });
  assert.deepEqual(P.queue, []);
});

test("focus order and keyboard: arrows, layered Esc, composition, and safe first focus in every host view", () => {
  let S = sel.selector(TEXT_SEL, "windows", ROWS);
  S = runAll(sel.reduce, S, [k("ArrowDown"), k("ArrowDown")]);
  const usable = sel.rows(S).usable.map((r) => r.script.install);
  assert.equal(S.focused?.install, usable[1]);
  S = runAll(sel.reduce, S, [k("ArrowUp"), k("ArrowUp")]);
  assert.equal(S.focused, null, "up from the first row returns to the search box");
  S = runAll(sel.reduce, S, [{ type: "compositionStart" }, { type: "compositionUpdate", text: "qu" }, k("Enter"), { type: "compositionEnd", text: "去掉" }, k("Enter", false)]);
  assert.deepEqual(S.launched, [], "the input method's Enter never launches");
  S = runAll(sel.reduce, S, [{ type: "type", query: "" }, k("ArrowDown"), k("ArrowRight"), { type: "toggleUnavailable" }]);
  assert.ok(S.expanded);
  S = runAll(sel.reduce, S, [k("Escape")]);
  assert.deepEqual([S.expanded, S.showUnavailable, S.open], [null, true, true]);
  S = runAll(sel.reduce, S, [k("Escape"), k("Escape")]);
  assert.equal(S.open, false, "Esc closes layer by layer");
  const views = [act.sendPreview({ to: ["a@example.test"], subject: "s", body: "b", attachments: [], account: "测试账号" }),
    act.grantPage({ service: "translate.demo", types: ["文字"], shown: "选中文字", canRemember: true }),
    act.trustPreview({ changed: "new", sources: ["tool.check"] }), act.consent({ loses: ["animation"] })];
  assert.deepEqual(views.map((d) => d.controls[d.focus].id), ["back", "deny", "cancel", "cancel"]);
  let C = act.crop({ width: 10, height: 10 }, { x: 0, y: 0, width: 20, height: 10 });
  assert.deepEqual(act.tabOrder(C), ["左", "上", "宽", "高", "取消"], "a disabled confirm is not in the tab order");
  C = runAll(act.reduce, C, [k("Tab", true)]);
  assert.equal(C.controls[C.focus].id, "cancel", "Shift+Tab from the first field wraps past the disabled control");
});

test("long text: a 1 MiB result is escaped in every view and copied whole", () => {
  const unit = "<b>行</b> & \"引号\"\n";
  const long = unit.repeat(Math.ceil(1_048_576 / unit.length));
  const S = sel.selector({ summary: "已选中文本 · 1,048,576 字", kind: "text", origin: "selection" }, "windows", ROWS);
  assert.ok(!sel.title(S).includes("<"), "the window title carries a summary, never the text");
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "l", script: "去掉首尾空白", input: "已选中文本", output: "panel", interactive: true, mainGen: 1 },
    { type: "finish", runId: "l", items: [{ label: "结果", text: long }] }]);
  const html = renderTaskWindow(P, "l");
  assert.ok(!html.includes("<b>行"), "no script text becomes markup");
  assert.ok(html.includes("&lt;b&gt;行&lt;/b&gt; &amp; &quot;引号&quot;"));
  P = panel.reduce(P, { type: "copyItem", runId: "l", generation: 1, index: 0 });
  assert.equal(P.clipboard[0].text, long, "the copy is the whole text, not the shown one");
  const R = act.reduce(act.results("甲", [{ label: "结果", text: long }]), { type: "click", id: "copy-0" });
  assert.equal(R.data.clipboard[0].length, long.length);
  shot("long", "window", renderTaskWindow(P, "l").slice(0, 4000) + "…", "长文本只截取证据前 4000 字", HOST);
});

test("permission prompts: high-tier trust, mail preview and grant scope all open safe and decide once", () => {
  const { launched } = choose(TEXT_SEL, "me.toolcheck");
  assert.equal(launched.next, "trustPreview");
  assert.equal(launched.checks[0], "此脚本可启动外部程序，运行前需要你核对并信任");
  assert.deepEqual(choose(TEXT_SEL, "me.toolcheck", "macos").launched, undefined, "a Windows-only script is not offered on macOS");
  let T = act.trustPreview({ changed: ["version", "tools"], sources: ["tool.check 2.1"] });
  shot("permission", "trust", renderDialog(T), "高权限信任预览");
  assert.match(renderDialog(T), /与上次信任的版本不同：版本、外部工具/);
  T = runAll(act.reduce, T, [{ type: "click", id: "trust" }, { type: "click", id: "trust" }]);
  assert.deepEqual([T.decision, T.log], [{ id: "trust" }, ["afterDecision"]]);
  const mailRows = ROWS.map((r) => (r.id === "example.mail" ? { ...r, configured: true } : r));
  assert.equal(choose(TEXT_SEL, "example.mail", "windows", mailRows).launched.next, "startThenPreviewEachSend");
  assert.equal(choose(TEXT_SEL, "example.mail").launched, undefined, "an unconfigured script cannot start");
  let M = act.sendPreview({ to: ["a@example.test"], cc: ["b@example.test"], subject: "周报", body: "正文", attachments: [], account: "测试账号" });
  shot("permission", "send", renderDialog(M), "发送预览默认返回", "测试邮箱，不外发");
  M = runAll(act.reduce, M, [k("Tab"), k("Tab"), k("Enter"), k("Enter")]);
  assert.deepEqual([M.decision, M.data.deliveries], [{ id: "confirm" }, 1], "a double Enter sends once");
  const G = act.grantPage({ service: "translate.demo", types: ["文字"], shown: "选中文字", canRemember: true });
  assert.deepEqual(act.tabOrder(G), ["拒绝", "仅本次", "记住此范围"]);
  assert.match(renderDialog(G), /离开设备后无法保证删除/);
  assert.equal(act.reduce(G, { type: "scriptControl", label: "全部允许" }).log[0], "refused:全部允许");
});
