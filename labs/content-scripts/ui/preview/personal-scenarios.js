// @ts-check
/**
 * P31-05: the one offline demo entry for this round. Each scenario is a real state of the
 * personal-library state machines, reached through their own reducers; the browser page and
 * the tests use this module. Synthetic data only (personal-data.js, generated from Rust).
 */
import { PERSONAL, SAMPLES, DIFFS, IMPACT, CHAIN, GLOSSARY, INVENTORY } from "./personal-data.js";
import * as ds from "../src/datastore.js";
import * as pkd from "../src/pack.js";
import * as gl from "../src/glossary.js";
import * as drv from "../src/derived.js";
import * as im from "../src/impact.js";
import * as ch from "../src/changes.js";
import * as sm from "../src/samples.js";
import { renderToolList, renderPresets, renderPicker, renderSamples, renderChanges, renderImpact, renderResultWindow, renderGlossary, renderData, renderPack } from "../src/render-personal.js";
import * as pk from "../src/picker.js";
import "../src/recommend.js";
import * as presets from "../src/presets.js";

/** The tidy script's settings (same declarations as examples/text/packages/example.tidy.vps). */
export const TIDY_FIELDS = [
  { key: "trimLines", label: "去掉每行首尾空白", type: "boolean", default: true },
  { key: "keepIndent", label: "保留行首缩进", type: "boolean", default: false },
  { key: "collapseBlank", label: "合并连续空行", type: "boolean", default: true },
  { key: "bullet", label: "项目符号", type: "choice", options: ["none", "dash"], default: "none" },
  { key: "heading", label: "标题行（可空）", type: "text", default: "" },
];
/** Page events (data-act buttons, field changes) to preset events. @param {any} s @param {any} e */
function presetsReduce(s, e) {
  if (e.type === "input") {
    if (e.key === "name") return presets.reduce(s, { type: "name", value: e.value });
    if (e.value === "") return presets.reduce(s, { type: "unset", key: e.key });
    const f = s.fields.find((/** @type {any} */ x) => x.key === e.key);
    return presets.reduce(s, { type: "set", key: e.key, value: f?.type === "boolean" ? e.value === "true" : e.value });
  }
  const id = e.arg === null ? undefined : Number(e.arg);
  switch (e.act) {
    case "new": return presets.reduce(s, { type: "open", mode: "new" });
    case "edit": case "rename": case "copy": return presets.reduce(s, { type: "open", mode: e.act, id });
    case "restore": return presets.reduce(s, { type: "restore", id: /** @type {number} */ (id) });
    case "delete": return presets.reduce(s, { type: "delete", id: /** @type {number} */ (id) });
    case "choose": return presets.reduce(s, { type: "choose", id: id ?? null });
    case "save": case "cancel": case "confirmDelete": return presets.reduce(s, { type: e.act });
  }
  return s;
}

/** @typedef {{ id: string, title: string, stage: string, state: any, reduce: (s: any, e: any) => any, view: (s: any) => string }} PScenario */

const TEXT_IN = { summary: "已选中文本 · 4 行", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
export const DEMO_PRESETS = [{ id: 1, install: "i-tidy", name: "会议纪要", state: /** @type {const} */ ("ok") }, { id: 2, install: "i-tidy", name: "保留代码缩进", state: /** @type {const} */ ("ok") }];
/** P33: buttons on a picker row (the stand-in host accepts every change at once). @param {any} s @param {any} e */
function pickerReduce(s, e) {
  if (e.type === "input" && e.key === "query") return pk.reduce(s, { type: "type", query: e.value });
  const k = e.arg;
  const host = pk.orderHost(s.order);
  const go = (/** @type {any} */ ev) => pk.sync(pk.reduce(s, ev), host);
  switch (e.act) {
    case "pin": return go({ type: "pin", key: k, on: true });
    case "unpin": return go({ type: "pin", key: k, on: false });
    case "up": case "down": { const f = pk.reduce(s, { type: "focusRow", key: k }); return pk.sync(pk.reduce(f, { type: "key", key: e.act === "up" ? "ArrowUp" : "ArrowDown", alt: true }), host); }
    case "noRecommend": return pk.reduce(s, { type: "ignoreRecommend" });
    case "why": return pk.reduce(s, { type: "why" });
    case "diag": { const [name, arg] = String(k).split(":"); const n = pk.reduce(s, { type: "diag", name, arg }); return name === "recheck" ? pk.reduce(n, { type: "deps", missing: { "example.translate": [] } }) : n; }
    case "alias": return go({ type: "alias", key: k, alias: s.order.aliases[k] ? null : (k.startsWith("preset:") ? "代码" : "常用") });
  }
  return s;
}
/** P35: buttons on "我的样例"; "全部重新运行" shows the host's verdicts for the script as it stands
 * (the buggy one until "改用修订后的脚本"). @param {any} s @param {any} e */
function samplesReduce(s, e) {
  if (e.type === "input") return { ...sm.reduce(s, { type: "field", key: e.key, value: e.value }), pkg: s.pkg };
  const id = Number(e.arg);
  const ev = e.act === "run" ? { type: "results", results: SAMPLES[s.pkg].results, hint: SAMPLES[s.pkg].hint, hintWithSamples: SAMPLES[s.pkg].hintWithSamples }
    : e.act === "include" ? { type: "include", on: !s.hint?.include }
    : e.act === "revise" ? null
    : ["view", "edit", "copy", "delete", "accept"].includes(e.act) ? { type: e.act, id } : { type: e.act };
  if (!ev) return { ...s, pkg: "fixed", notice: "已改用修订后的脚本（同一安装，新版本代码），请全部重新运行" };
  return { ...sm.reduce(s, /** @type {any} */ (ev)), pkg: s.pkg };
}
const samplesView = (/** @type {any} */ s) => renderSamples(s) + (s.pkg === "buggy" ? `<p><button type="button" data-act="revise">改用修订后的脚本</button></p>` : "");
/** P36: a result window's "查看变化" over one held pair; the stand-in host answers at once.
 * "模拟结果更新" makes a newer result so a pending or shown view goes stale. @param {any} s @param {any} e */
function changesReduce(s, e) {
  const tok = { runId: "demo", rev: s.rev };
  const host = (/** @type {any} */ x) => (x.status === "waiting" ? ch.reduce(x, { type: "host", token: tok, data: DIFFS[s.case] }) : x);
  switch (e.act) {
    case "chOpen": return { ...s, view: host(ch.reduce(s.view, { type: "open", held: { ...s.held, rev: s.rev } })) };
    case "chClose": return { ...s, view: ch.reduce(s.view, { type: "close" }) };
    case "chLayout": return { ...s, view: ch.reduce(s.view, { type: "layout", to: s.view.layout === "split" ? "single" : "split" }) };
    case "chMarks": return { ...s, view: ch.reduce(s.view, { type: "marks", on: !s.view.marks }) };
    case "newer": return { ...s, rev: s.rev + 1, view: ch.reduce(s.view, { type: "resultChanged", rev: s.rev + 1 }) };
  }
  return s;
}
const changesView = (/** @type {any} */ s) => `<section aria-label="结果窗（替身）"><h2>${s.title}</h2><p><button type="button" data-act="chOpen">查看变化</button>`
  + `<button type="button" data-act="newer">模拟结果更新</button></p>${renderChanges(s.view, { a: s.a, b: s.b })}</section>`;
const CH = [["tidy", "结果窗：文本整理后的变化", { input: true, output: true }, "原文", "结果"], ["eol", "结果窗：只改了换行符", { input: true, output: true }, "原文", "结果"],
  ["emoji", "结果窗：表情与组合字符", { input: true, output: true }, "原文", "结果"], ["summary", "结果窗：超大文本只给摘要", { input: true, output: true }, "原文", "结果"],
  ["tidy", "结果窗：临时任务原文已释放", { input: true, output: true, temporary: true, released: true }, "原文", "结果"], ["sample", "我的样例：预期与这次结果", { input: true, output: true }, "预期", "这次结果"]];
/** P37: the stand-in host answers the impact page at once from the fixture. @param {any} s @param {any} e */
function impactReduce(s, e) {
  const ev = e.act === "viewDiff" ? { type: "viewDiff", id: Number(e.arg), data: IMPACT.sampleDiff } : e.act === "chClose" ? { type: "closeDiff" } : { type: e.act };
  let n = im.reduce(s, /** @type {any} */ (ev));
  if (e.act === "runSamples" && n.running) n = im.reduce(n, { type: "hostSamples", report: s.report === IMPACT.wider ? IMPACT.wider : IMPACT.after });
  if (e.act === "confirm" && n.decision === "confirming") n = im.reduce(n, { type: "hostApplied" });
  return n;
}
/** P40–P41: the stand-in host replays the real step results; a step it has no record of fails
 * visibly (nothing is computed in the page). "选中两行周会" selects the demo range. @param {any} s @param {any} e */
function windowReduce(s, e) {
  const acts = /** @type {Record<string, any>} */ ({ openPart: { type: "open", mode: "part" }, openAll: { type: "open", mode: "all" }, undo: { type: "undo" }, copy: { type: "copy" }, copyConfirm: { type: "copy", consent: true }, copyCancel: { type: "copyCancel" },
    pick: { type: "pick", install: e.arg }, apply: { type: "apply", id: Number(e.arg) } });
  if (e.act === "selectDemo") { const t = s.revs[s.cur]; const a = t.indexOf("周会\n"), b = t.indexOf("行动项"); return a >= 0 && b > a ? drv.reduce(s, { type: "select", start: a, end: b }) : { ...s, notice: "当前结果里没有示例选区" }; }
  let n = acts[e.act] ? drv.reduce(s, acts[e.act]) : s;
  if (e.act === "pick" && n.outbound.length > s.outbound.length) {
    const o = n.outbound.at(-1);
    const id = s.tools.find((/** @type {any} */ t) => t.install === o.tool)?.id;
    const r = CHAIN.runs.find((/** @type {any} */ x) => x.tool === id && x.input === o.input);
    n = drv.reduce(n, { type: "host", run: o.run, out: r ? { ok: r.output } : { err: "演示没有这一步的记录" } });
  }
  return n;
}
const windowView = (/** @type {any} */ s) => renderResultWindow(s) + `<p><button type="button" data-act="selectDemo">选中两行“周会”</button></p>`;
/** P42: the glossary page with the three demo tables; "预览" uses the demo tool's output. @param {any} s @param {any} e */
function glossaryReduce(s, e) {
  if (e.type === "input") return gl.reduce(s, e.key === "query" ? { type: "search", query: e.value } : { type: "field", key: e.key, value: e.value });
  const id = Number(String(e.arg).split(":")[0]);
  if (e.act === "unbind") { const [g, kind, target] = String(e.arg).split(":"); return gl.reduce(s, { type: "unbind", g: Number(g), kind, target }); }
  if (e.act === "preview") return gl.reduce(s, { type: "preview", id, text: GLOSSARY.scriptOutput });
  return gl.reduce(s, ["edit", "copy", "askDelete", "delete"].includes(e.act) ? { type: e.act, id } : { type: e.act });
}
const GL_TABLES = [{ id: 1, name: "合成术语", entries: [{ from: "上下文窗口", to: "context window" }], revision: 1 }, { id: 2, name: "品牌名称", entries: [{ from: "vpaste", to: "vPaste" }], revision: 1 },
  { id: 3, name: "固定替换", entries: [{ from: "周会", to: "周例会" }, { from: "发周报", to: "提交周报" }], revision: 1 }];
const GL_BIND = [{ g: 3, kind: "tool", target: "i-tidy", label: "文本整理" }, { g: 3, kind: "tool", target: "i-dedupe", label: "按行去重" }, { g: 1, kind: "preset", target: "1", label: "常用动作“会议纪要”" }];
/** P34 demo inputs: [fixture input, label, kind]. The host's judgement comes from the fixture. @type {[string, string, "text" | "files"][]} */
const REC = [["url", "一个网址", "text"], ["multiline", "多行文本", "text"], ["json", "JSON 文本", "text"], ["jsonPart", "JSON 残片（不推荐）", "text"],
  ["lookalike", "相似网址（不推荐）", "text"], ["images", "多张图片", "files"], ["files", "混合文件（不推荐）", "files"]];
/** @param {"five" | "thirty"} lib @returns {PScenario[]} */
export function scenarios(lib = "five") {
  const tools = PERSONAL[lib];
  return [
    { id: "library", title: "工具库（合成）", stage: "P31", state: { tools }, reduce: (s) => s, view: (s) => renderToolList(s.tools) },
    { id: "presets", title: "常用动作：会议纪要与代码", stage: "P32", reduce: presetsReduce, view: renderPresets,
      state: presets.presetsPage({ install: "i-tidy", script: "文本整理", fields: TIDY_FIELDS, saved: { heading: "" }, on: true,
        presets: [{ id: 1, name: "会议纪要", overrides: { bullet: "dash", collapseBlank: true, keepIndent: false, trimLines: true }, revision: 1, state: "ok", reasons: [] },
          { id: 2, name: "代码", overrides: { bullet: "none", collapseBlank: false, keepIndent: true }, revision: 2, state: "ok", reasons: [] }] }) },
    { id: "picker", title: "选择器：固定、别名、手动排序", stage: "P33", reduce: pickerReduce, view: renderPicker,
      state: pk.picker(TEXT_IN, "windows", tools, { presets: DEMO_PRESETS, order: { rev: 0, order: [], pins: ["preset:1"], aliases: { "preset:2": "代码" } } }) },
    { id: "samples", title: "我的样例：按行去重（含一个有错的版本）", stage: "P35", reduce: samplesReduce, view: samplesView,
      state: { ...sm.samplesPage({ script: SAMPLES.script, samples: SAMPLES.samples }), pkg: "buggy" } },
    { id: "samples-untestable", title: "我的样例：不可测试的脚本", stage: "P35", reduce: (/** @type {any} */ s) => s, view: renderSamples,
      state: sm.samplesPage({ script: { install: "i-mail", name: "发邮件（模拟）", source: "官方精选" }, samples: [], testable: SAMPLES.untestable }) },
    { id: "why", title: "选择器：为什么找不到这个工具", stage: "P38", reduce: pickerReduce, view: renderPicker,
      state: pk.reduce(pk.reduce(pk.picker(TEXT_IN, "windows", [...tools, { ...tools[3], install: "i-cfg", id: "example.needcfg", name: "待配置", configured: false }],
        { presets: DEMO_PRESETS, order: { rev: 0, order: [], pins: [], aliases: {} } }), { type: "type", query: "翻译" }), { type: "why" }) },
    { id: "why-expired", title: "选择器：输入已过期", stage: "P38", reduce: pickerReduce, view: renderPicker,
      state: pk.reduce(pk.picker({ ...TEXT_IN, expired: true }, "windows", tools, { presets: [] }), { type: "why" }) },
    { id: "result-window", title: "结果窗：继续处理与处理选中部分（临时任务）", stage: "P41", reduce: windowReduce, view: windowView,
      state: drv.resultWindow({ id: "demo", text: CHAIN.start, temporary: true, tools: PERSONAL.thirty.filter((/** @type {any} */ t) => ["i-blank", "i-dedupe", "i-tidy", "i-mail", "i-pdf", "i-tr", "i-off"].includes(t.install)) }) },
    { id: "glossary", title: "词表：三个示例与绑定", stage: "P42", reduce: glossaryReduce, view: renderGlossary, state: gl.glossaryPage({ tables: GL_TABLES, bindings: /** @type {any} */ (GL_BIND) }) },
    { id: "data", title: "数据与存储：文本整理", stage: "P43", view: renderData, state: ds.dataPage(INVENTORY, "文本整理"),
      reduce: (/** @type {any} */ s, /** @type {any} */ e) => {
        const n = ds.reduce(s, e.act === "ask" ? { type: "ask", action: e.arg } : { type: e.act });
        // The stand-in host only confirms; the real effects are the Rust tests' (p43_inventory).
        return e.act === "confirm" ? ds.reduce(n, { type: "hostDone", inv: s.inv, action: s.asking?.action ?? "", count: s.asking?.objects.length ?? 0 }) : n;
      } },
    { id: "pack", title: "备份与迁移：导出与导入", stage: "P44", view: renderPack, state: pkd.packDialog(),
      reduce: (/** @type {any} */ s, /** @type {any} */ e) => {
        if (e.act === "tick") return pkd.reduce(s, { type: "tick", what: e.arg });
        if (e.act === "conflict") return pkd.reduce(s, { type: "conflict", to: e.arg });
        // The stand-in host replays the checkpoint D numbers from personal/tests/p44_pack.rs.
        if (e.act === "export") return pkd.reduce(pkd.reduce(s, { type: "export" }), { type: "checked", notes: ["脚本 1：关联到本机安装 example.tidy", "脚本 2：关联到本机安装 example.jsonfmt",
          "脚本 3（example.blanklines）：本机没有同来源的安装，资料将以未绑定方式保留，不会下载或安装", ...(s.samples ? ["含我的样例（明文）"] : []), ...(s.glossaries ? ["含词表（明文）"] : [])] });
        if (e.act === "import") return pkd.reduce(pkd.reduce(s, { type: "import" }), { type: "done", receipt: { presets: 2, samples: s.samples ? 2 : 0, glossaries: s.glossaries ? 2 : 0, bindings: s.glossaries ? 2 : 0, aliases: 2, unbound: 1, skipped: 0, needs_check: 0, sources_for_review: s.sources ? 1 : 0 } });
        return s;
      } },
    { id: "impact", title: "更新影响：文本整理 1.0.0 → 1.1.0", stage: "P37", reduce: impactReduce, view: renderImpact, state: im.impactPage(IMPACT.before) },
    { id: "impact-wider", title: "更新影响：权限扩大但样例结果相同", stage: "P37", reduce: impactReduce, view: renderImpact, state: im.impactPage(IMPACT.wider) },
    ...CH.map(([k, title, held, a, b], i) => ({ id: `changes-${i}`, title: String(title), stage: "P36", reduce: changesReduce, view: changesView,
      state: { case: k, title, held: { runId: "demo", rev: 1, ...(/** @type {any} */ (held)) }, rev: 1, a, b, view: ch.changes() } })),
    ...REC.map(([input, label, kind]) => ({ id: `rec-${input}`, title: `按内容推荐：${label}`, stage: "P34", reduce: pickerReduce, view: renderPicker,
      state: pk.picker({ summary: kind === "files" ? "已选中文件 · 3 项" : "已选中文本", kind, origin: "selection" }, "windows", tools,
        { presets: DEMO_PRESETS, recommend: true, features: PERSONAL.recommend[lib][input], order: { rev: 0, order: [], pins: ["preset:1"], aliases: {} } }) })),
  ];
}
