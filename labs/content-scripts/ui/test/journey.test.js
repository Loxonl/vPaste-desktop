// @ts-check
/**
 * Work order 61 (checks/ui): one pass through every interface state machine, in the order a
 * person meets them: generate a script and import it, import a shared one, run one from the
 * selection entry, keep two task windows going side by side, then update and roll back while
 * a run that started on the old version is still open. The test plays the host between the
 * machines (it copies installs into the selector and launches into the task windows), using
 * the Rust import results and the Rust-published catalog. With $CS_EVIDENCE_DIR set it writes
 * each step's markup (61-NN-*.html, not rendered: no browser here, G-40-1) and 61-journey.tsv.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import * as auth from "../src/author.js";
import * as entry from "../src/entry.js";
import * as sel from "../src/selector.js";
import * as panel from "../src/panel.js";
import * as lib from "../src/library.js";
import { renderAuthor } from "../src/render-author.js";
import { renderMain, renderSelector } from "../src/render-entry.js";
import { renderTaskWindow, renderCentre } from "../src/render-panel.js";
import { renderLibrary } from "../src/render-library.js";
import { page } from "../preview/scenarios.js";

const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
/** @type {{ name: string, text: string, result: any }[]} */
const IMPORTS = JSON.parse(readFileSync(new URL("./fixtures/import.json", import.meta.url), "utf8"));
const imp = (/** @type {string} */ n) => /** @type {any} */ (IMPORTS.find((x) => x.name === n));
const NOW = 1_800_000_000;
const k = (/** @type {string} */ key) => ({ type: /** @type {"key"} */ ("key"), key });
const runAll = (/** @type {any} */ r, /** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(r, s);

/** Host glue: the library's installs as selector rows (disabled ones are not offered). @param {lib.LibraryState} L */
function rowsFrom(L) {
  return L.installs.filter((i) => !i.disabled).map((i) => {
    const m = i.text ? JSON.parse(i.text.split("\n")[1].slice("// @manifest ".length)) : null;
    const e = m ?? CAT.entries.find((/** @type {any} */ x) => x.id === i.id && x.version === i.version);
    return { id: i.id, install: i.install, name: i.name, description: e.description ?? "", version: i.version, platforms: e.platforms, tier: e.tier,
      input: e.input, output: e.output, services: [], missing: [], configured: true, source: i.origin === "curated" ? "官方精选" : i.origin === "private" ? "私人导入" : "本机" };
  });
}

test("generate, import, run from the entry, two windows at once, then update and roll back", () => {
  /** @type {[string, string, string][]} */
  const steps = [];
  const shot = (/** @type {string} */ name, /** @type {string} */ html, /** @type {string} */ note) => steps.push([name, html, note]);

  // 1. Generate: copy the spec, paste what the AI wrote, preview, save. Nothing runs.
  let A = runAll(auth.reduce, auth.author(), [{ type: "copySpec", spec: "规范全文" }, { type: "paste", text: imp("k5:example.translate").text },
    { type: "imported", result: imp("k5:example.translate").result }]);
  assert.equal(A.step, "preview");
  shot("generate-preview", renderAuthor(A), "生成后导入预览");
  A = runAll(auth.reduce, A, [{ type: "save" }, { type: "done" }]);
  assert.equal(A.starts, 0, "saving never runs");
  const made = A.installed[0];

  // 2. The library: the generated script, a curated install, and a shared text imported privately.
  /** @type {lib.Install} */
  const generated = { install: made.install, origin: "local", id: made.id, name: made.manifest.name, version: made.version, digest: made.digest,
    previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: imp("k5:example.translate").result.canonical, running: 0 };
  const curatedEntry = CAT.entries.find((/** @type {any} */ e) => e.id === "local.trim" && e.version === "1.0.0");
  /** @type {lib.Install} */
  const curated = { install: "c-trim", origin: "curated", source: "official", id: "local.trim", name: curatedEntry.name, version: "1.0.0", digest: curatedEntry.canonicalSha256,
    previous: null, disabled: null, grants: ["ui"], secrets: [], settings: {}, text: imp("k5:local.trim").result.canonical, running: 0 };
  let L = runAll(lib.reduce, lib.library({ installs: [generated, curated], now: NOW }), [{ type: "catalog", catalog: CAT, now: NOW },
    { type: "import", text: imp("k5:local.trim").text, result: imp("k5:local.trim").result }]);
  shot("import-preview", renderLibrary(L), "私下导入只预览");
  L = lib.reduce(L, { type: "confirm" });
  assert.deepEqual(L.installs.map((i) => `${i.origin}:${i.id}@${i.version}`), ["local:example.translate@1.0.0", "curated:local.trim@1.0.0", "private:local.trim@1.0.0"]);
  assert.equal(L.runs, 0, "importing never runs");
  shot("library", renderLibrary(L), "三种来源并列");

  // 3. Active run: a selection shows the entry; F6, Enter opens the selector once.
  const text24 = { show: /** @type {const} */ ("selection"), kind: /** @type {const} */ ("text"), count: 24 };
  let E = runAll(entry.reduce, entry.mainWindow([{ id: "a", label: "会议纪要草稿" }], { candidate: text24 }), [k("F6"), k("Enter"), k("Enter")]);
  assert.equal(E.selector?.opens, 1);
  assert.deepEqual(E.pasted, []);
  shot("entry", renderMain(E), "选区入口");
  const input = { summary: "已选中文本 · 24 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
  let S = sel.selector(input, "windows", rowsFrom(L));
  const usable = sel.rows(S).usable.map((r) => r.script.install);
  assert.deepEqual(usable.sort(), ["c-trim", generated.install, "ui-1"].sort(), "all three installs are offered, each by its own identity");
  S = runAll(sel.reduce, S, [{ type: "focusRow", id: "local.trim" }, k("Enter")]);
  assert.equal(S.launched.length, 1);
  const first = S.launched[0];
  shot("selector", renderSelector(S), "选择器启动锁定身份");

  // 4. Two windows: 甲 is the generated translate script (asks, then three results);
  // 乙 is the trim run (fast copy). Hiding 甲 does not cancel it; 乙's fast finish opens nothing.
  const S2 = runAll(sel.reduce, sel.selector(input, "windows", rowsFrom(L)), [{ type: "focusRow", id: "example.translate" }, k("Enter")]);
  const second = S2.launched[0];
  assert.equal(second.install, generated.install);
  let P = runAll(panel.reduce, panel.panels(), [
    { type: "launch", runId: "r-jia", script: generated.name, input: "已选中文本", output: "panel", interactive: true, mainGen: 1, services: ["translate.demo"] },
    { type: "ask", runId: "r-jia", requestId: "q1", kind: "question" },
    { type: "hide", runId: "r-jia" },
    { type: "launch", runId: "r-yi", script: curated.name, input: "已选中文本", output: "copyText", interactive: false, mainGen: 1 },
    { type: "finish", runId: "r-yi", fast: true },
  ]);
  assert.equal(P.tasks["r-jia"].status, "waiting", "hidden, still waiting, not cancelled");
  assert.equal(P.windows["r-jia"].visible, false);
  assert.deepEqual(P.toasts.map((t) => t.text), ["已复制处理结果"]);
  assert.deepEqual(P.clipboard, [], "no window writes the clipboard on its own");
  shot("centre", renderCentre(P), "任务中心：甲等待、乙完成");
  P = panel.reduce(P, { type: "recover", runId: "r-jia" });
  const w = P.windows["r-jia"];
  assert.deepEqual([w.visible, w.generation], [true, 2], "recovered as a new view of the same run");
  P = panel.reduce(P, { type: "answer", runId: "r-jia", generation: 2, requestId: "q1", revision: w.revision, value: "en" });
  assert.equal(P.tasks["r-jia"].answers.length, 1, "the answer reached the run once");
  P = runAll(panel.reduce, P, [{ type: "finish", runId: "r-jia", items: [{ label: "商务版", text: "We will deliver on Friday." }, { label: "简洁版", text: "Friday delivery." }] }]);
  assert.equal(P.tasks["r-jia"].status, "done");
  shot("task-window", renderTaskWindow(P, "r-jia"), "找回甲后两条结果");
  P = panel.reduce(P, { type: "copyItem", runId: "r-jia", generation: 2, index: 1 });
  assert.deepEqual(P.clipboard, [{ runId: "r-jia", text: "Friday delivery." }], "only the explicit copy writes");

  // 5. Update while a run on 1.0.0 is open, then roll back. The open run keeps its version.
  L = { ...L, installs: L.installs.map((i) => (i.install === "c-trim" ? { ...i, running: 1 } : i)) };
  L = runAll(lib.reduce, L, [{ type: "tab", tab: "updates" }, { type: "update", install: "c-trim" }, { type: "confirm" }]);
  assert.equal(/** @type {any} */ (L.dialog)?.pending, true, "waits for the host to switch");
  shot("update-pending", renderLibrary(L), "等待宿主切换");
  L = lib.reduce(L, { type: "switched", ok: true });
  const up = /** @type {lib.Install} */ (L.installs.find((i) => i.install === "c-trim"));
  assert.equal(up.version, "1.1.0");
  assert.deepEqual(up.grants, [], "grants do not carry over");
  assert.equal(first.version, "1.0.0", "the run that started on 1.0.0 stays on 1.0.0");
  L = runAll(lib.reduce, L, [{ type: "tab", tab: "mine" }, { type: "rollback", install: "c-trim" }]);
  assert.equal(/** @type {any} */ (L.dialog)?.problem, null);
  shot("rollback", renderLibrary(L), "回退确认");
  L = lib.reduce(L, { type: "confirm" });
  const back = /** @type {lib.Install} */ (L.installs.find((i) => i.install === "c-trim"));
  assert.deepEqual([back.version, back.deferred, back.grants.length], ["1.0.0", "1.1.0", 0]);
  const S3 = sel.selector(input, "windows", rowsFrom(L));
  assert.equal(sel.rows(S3).usable.find((r) => r.script.install === "c-trim")?.script.version, "1.0.0");
  assert.equal(L.runs, 0, "the library never runs anything itself");

  if (process.env.CS_EVIDENCE_DIR) {
    const dir = process.env.CS_EVIDENCE_DIR;
    const rows = ["步骤\t文件\t说明\t渲染"];
    steps.forEach(([name, html, note], i) => {
      const file = `61-${String(i + 1).padStart(2, "0")}-${name}.html`;
      writeFileSync(join(dir, file), page(/** @type {any} */ ({ id: `journey-${name}`, title: note, view: () => html, state: null }), { css: "52-styles.css" }));
      rows.push(`${i + 1}\t${file}\t${note}\t未渲染（云端无浏览器，G-40-1）`);
    });
    writeFileSync(join(dir, "61-journey.tsv"), rows.join("\n") + "\n");
  }
});
