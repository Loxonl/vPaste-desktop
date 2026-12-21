// @ts-check
/**
 * Work order 44: preview scenarios. Each one is a real state from the 40–43 state machines,
 * reached by replaying events through their own reducers, and stays interactive: `step`
 * feeds a keyboard or click event to the same reducer and `html` renders the result. The
 * browser page and the Node snapshot tool both use this module, so what the preview shows
 * is what the tests check. All data is synthetic.
 */
import * as entry from "../src/entry.js";
import * as sel from "../src/selector.js";
import * as panel from "../src/panel.js";
import * as auth from "../src/author.js";
import * as act from "../src/actions.js";
import { renderMain, renderSelector } from "../src/render-entry.js";
import { renderTaskWindow, renderCentre } from "../src/render-panel.js";
import { renderAuthor } from "../src/render-author.js";
import { renderDialog } from "../src/render-actions.js";
import * as lib from "../src/library.js";
import { renderLibrary } from "../src/render-library.js";
import { CATALOG, IMPORTS } from "./library-data.js";
import * as shellM from "../src/shell.js";
import { READINGS } from "./readings.js";

/** @typedef {{ id: string, title: string, covers: ("empty" | "busy" | "error" | "normal")[], state: any, reduce: (s: any, e: any) => any, view: (s: any) => string, toEvent: (key: string, shift: boolean) => any, keys?: [string, boolean][] }} Scenario */

const cards = [{ id: "a", label: "会议纪要草稿" }, { id: "b", label: "第二张\n第二行" }, { id: "c", label: "https://example.test/x" }];
const textIn = { summary: "已选中文本 · 24 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
const base = { version: "1.0.0", platforms: ["windows", "macos"], tier: /** @type {"normal"} */ ("normal"), services: [], missing: [], configured: true, source: "本机" };
const catalog = [
  { ...base, id: "local.trim", install: "i-trim", name: "去掉首尾空白", description: "保留正文内部的空格和换行", input: ["text"], output: "copyText" },
  { ...base, id: "local.compare", install: "i-compare", name: "对照大小写", description: "分别展示大写和小写结果", input: ["text"], output: "panel" },
  { ...base, id: "example.translate", install: "i-tr", name: "译成英文并替换", description: "通过已配置的翻译服务处理文字", input: ["text"], output: "replaceText", services: ["process.translate#translate.demo"] },
  { ...base, id: "example.mail", install: "i-mail", name: "发送选中文字", description: "预览后通过已绑定的邮箱发送文字", input: ["text"], output: "mailReceipt", configured: false },
  { ...base, id: "me.toolcheck", install: "i-tool", name: "工具检查", description: "用本机已绑定的检查工具处理文字", input: ["text"], output: "panel", tier: "high", platforms: ["windows"] },
];
const three = [{ label: "商务版", text: "We will deliver on Friday." }, { label: "简洁版", text: "Friday delivery." }, { label: "直译版", text: "We deliver Friday." }];
const jia = { type: "launch", runId: "r-jia", script: "翻译对照", input: "历史文字", output: "panel", interactive: true, mainGen: 1, services: ["translate.demo"] };
const trimText = "// @vpaste-script 1\n// @manifest {\"id\":\"local.trim\",\"name\":\"去掉首尾空白\",\"description\":\"保留正文内部的空格和换行\",\"version\":\"1.0.0\",\"sdk\":\"1.0\",\"platforms\":[\"windows\",\"macos\"],\"tier\":\"normal\",\"input\":[\"text\"],\"output\":\"copyText\",\"permissions\":[],\"settings\":[],\"dependencies\":[],\"assets\":[]}\nasync function run(ctx) {\n  return { kind: \"text\", text: ctx.input.text.trim() };\n}\n";
const trimManifest = JSON.parse(trimText.split("\n")[1].slice("// @manifest ".length));

/** @param {(s: any, e: any) => any} r @param {any} s @param {any[]} es */
const replay = (r, s, es) => es.reduce(r, s);
const keyEv = (/** @type {string} */ key, /** @type {boolean} */ shift) => ({ type: "key", key, shift });

/** @param {any} s @param {string} runId */
const panelView = (s, runId) => renderTaskWindow(s, runId) || renderCentre(s);

/** @returns {Scenario[]} */
// Work order 52: the library page, fed with the catalog the Rust gate published (version
// 1.1.0 of local.trim, example.mail revoked, local.compare delisted) and Rust import results.
const NOW = 1_800_000_000;
const imp = (/** @type {string} */ n) => /** @type {any} */ (IMPORTS.find((x) => x.name === n));
const centry = (/** @type {string} */ id, /** @type {string} */ v) => CATALOG.entries.find((/** @type {any} */ e) => e.id === id && e.version === v);
/** @param {string} id @param {string} v @param {Partial<lib.Install>} [more] @returns {lib.Install} */
const cinst = (id, v, more = {}) => ({ install: `c-${id}`, origin: "curated", source: "official", id, name: centry(id, v).name, version: v, digest: centry(id, v).canonicalSha256,
  previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: imp("k5:local.trim").result.canonical, running: 0, ...more });
/** @param {string} n @param {string} inst @param {"local" | "private"} origin @param {Partial<lib.Install>} [more] @returns {lib.Install} */
const linst = (n, inst, origin, more = {}) => { const r = imp(n).result; return { install: inst, origin, id: r.manifest.id, name: r.manifest.name, version: r.manifest.version, digest: r.digest,
  previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: r.canonical, running: 0, ...more }; };
const leaky = imp("k5:local.trim").result.canonical.replace("return {", "const token = \"Q2hpbmEtc3ludGhldGljLXRva2VuLTAwMQ\";\n  return {");
const shelf = () => [cinst("local.trim", "1.0.0"), cinst("example.mail", "1.0.0"), linst("k5:example.translate", "p-tr", "private"), linst("k5:local.trim", "l-trim", "local", { running: 1 })];
const libAt = (/** @type {any} */ o, /** @type {any[]} */ es) => replay(lib.reduce, lib.library({ now: NOW, ...o }), es);
const got = [{ type: "catalog", catalog: CATALOG, now: NOW }];
const libKey = (/** @type {string} */ key, /** @type {boolean} */ shift) => ({ type: "key", key, shift });
const LIB_KEYS = /** @type {[string, boolean][]} */ ([["ArrowRight", false], ["ArrowRight", false], ["ArrowRight", false], ["Home", false], ["End", false], ["ArrowLeft", false], ["Escape", false]]);
/** @param {string} id @param {string} title @param {Scenario["covers"]} covers @param {any} state @returns {Scenario} */
const libScene = (id, title, covers, state) => ({ id, title, covers, state, reduce: lib.reduce, view: renderLibrary, toEvent: libKey, keys: LIB_KEYS });

export function scenarios() {
  const p = panel.panels();
  return [
    // P11-01: the connected path. Same reducers as every scene below; the toolbar adds text
    // input, the host's next step, page switches and the reset.
    { id: "journey", title: "连贯流程 · 选区到结果（可交互，可重置）", covers: ["normal"], state: shellM.shell({ catalog: CATALOG }), reduce: shellM.reduce, view: shellM.view, toEvent: keyEv,
      keys: [["F6", false], ["Enter", false], ["ArrowDown", false], ["ArrowDown", false], ["ArrowDown", false], ["Enter", false], ["Tab", false], ["Enter", false], ["Escape", false]] },
    { id: "entry-none", title: "主窗 · 无候选（空）", covers: ["empty"], state: entry.mainWindow(cards), reduce: entry.reduce, view: renderMain, toEvent: keyEv },
    { id: "entry-text", title: "主窗 · 选中文字", covers: ["normal"], state: entry.mainWindow(cards, { candidate: { show: "selection", kind: "text", count: 24 } }), reduce: entry.reduce, view: renderMain, toEvent: keyEv },
    { id: "entry-paused", title: "主窗 · 暂停中仅本次", covers: ["normal"], state: entry.mainWindow(cards, { candidate: { show: "tempOnly" } }), reduce: entry.reduce, view: renderMain, toEvent: keyEv },
    { id: "selector-list", title: "选择器 · 可用与不可用", covers: ["normal"], state: sel.selector(textIn, "macos", catalog), reduce: sel.reduce, view: renderSelector, toEvent: keyEv },
    { id: "selector-empty", title: "选择器 · 搜索无结果（空）", covers: ["empty"], state: replay(sel.reduce, sel.selector(textIn, "macos", catalog), [{ type: "type", query: "没有这样的脚本" }]), reduce: sel.reduce, view: renderSelector, toEvent: keyEv },
    { id: "panel-busy", title: "任务窗 · 无总量进度（忙）", covers: ["busy"], state: replay(panel.reduce, p, [jia, { type: "progress", runId: "r-jia", step: "翻译第 1 段" }]), reduce: panel.reduce, view: (s) => panelView(s, "r-jia"), toEvent: () => null },
    { id: "panel-busy-total", title: "任务窗 · 有总量进度（忙）", covers: ["busy"], state: replay(panel.reduce, p, [{ ...jia, total: 3 }, { type: "progress", runId: "r-jia", step: "第 2 / 3 步", done: 2 }]), reduce: panel.reduce, view: (s) => panelView(s, "r-jia"), toEvent: () => null },
    { id: "panel-question", title: "任务窗 · 普通问题", covers: ["normal"], state: replay(panel.reduce, p, [jia, { type: "ask", runId: "r-jia", requestId: "q1", kind: "question" }, { type: "tick", at: 30 }]), reduce: panel.reduce, view: (s) => panelView(s, "r-jia"), toEvent: () => null },
    { id: "panel-results", title: "任务窗 · 三条译文", covers: ["normal"], state: replay(panel.reduce, p, [jia, { type: "finish", runId: "r-jia", items: three }]), reduce: panel.reduce, view: (s) => panelView(s, "r-jia"), toEvent: () => null },
    { id: "panel-timeout", title: "任务窗 · 确认超时（错误）", covers: ["error"], state: replay(panel.reduce, p, [jia, { type: "ask", runId: "r-jia", requestId: "c1", kind: "trusted" }, { type: "tick", at: 120 }]), reduce: panel.reduce, view: (s) => panelView(s, "r-jia"), toEvent: () => null },
    { id: "panel-cancelled", title: "任务窗 · 取消后效果如实（错误）", covers: ["error"], state: replay(panel.reduce, p, [jia, { type: "effect", runId: "r-jia", effect: { label: "邮件 1", state: "accepted" } }, { type: "effect", runId: "r-jia", effect: { label: "邮件 2", state: "unknown" } }, { type: "cancel", runId: "r-jia" }]), reduce: panel.reduce, view: (s) => panelView(s, "r-jia"), toEvent: () => null },
    { id: "centre-empty", title: "任务中心 · 无任务（空）", covers: ["empty"], state: p, reduce: panel.reduce, view: renderCentre, toEvent: () => null },
    { id: "centre-mixed", title: "任务中心 · 等待、运行、完成", covers: ["normal", "busy"], state: replay(panel.reduce, p, [jia, { type: "ask", runId: "r-jia", requestId: "q", kind: "question" }, { type: "hide", runId: "r-jia" },
      { type: "launch", runId: "r-yi", script: "裁剪并压缩", input: "已选中图片", output: "saveFile", interactive: true, mainGen: 1 }, { type: "hide", runId: "r-yi" },
      { type: "launch", runId: "r-bing", script: "对照大小写", input: "临时输入", temporary: true, output: "panel", interactive: true, mainGen: 1 }, { type: "finish", runId: "r-bing", items: three }, { type: "close", runId: "r-bing", generation: 1, how: "frame" }]),
      reduce: panel.reduce, view: renderCentre, toEvent: () => null },
    // P27-02: after a restart (durable readings only) and a finished run whose record was not saved.
    { id: "centre-restored", title: "任务中心 · 重启后按记录恢复", covers: ["normal", "error"], state: replay(panel.reduce, p, [{ type: "restored", tasks: READINGS }]),
      reduce: panel.reduce, view: (s) => renderCentre(s, 0), toEvent: () => null },
    { id: "centre-unsaved", title: "任务中心 · 已受理但记录未保存（错误）", covers: ["error"], state: replay(panel.reduce, p, [
      { type: "launch", runId: "r-n", script: "通知同事（模拟）", input: "已选中文本", output: "panel", interactive: true, mainGen: 1 },
      { type: "effect", runId: "r-n", effect: { label: "通知 1", state: "accepted" } }, { type: "finish", runId: "r-n", items: [{ label: "回执", text: "模拟服务已受理" }] },
      { type: "unsaved", runId: "r-n", note: "通知已受理。记录未保存，重启后可能显示为“不确定”，请先查看，不会自动重试" }, { type: "hide", runId: "r-n" }]),
      reduce: panel.reduce, view: (s) => renderCentre(s, 0), toEvent: () => null },
    { id: "author-start", title: "新建脚本 · 三步引导（空）", covers: ["empty"], state: auth.author(), reduce: auth.reduce, view: renderAuthor, toEvent: () => null },
    { id: "author-explanation", title: "新建脚本 · 粘贴了说明（错误）", covers: ["error"], state: replay(auth.reduce, auth.author(), [{ type: "paste", text: "抱歉，我不能生成这个脚本。" }]), reduce: auth.reduce, view: renderAuthor, toEvent: () => null },
    { id: "author-format", title: "新建脚本 · 格式错误与修复提示（错误）", covers: ["error"], state: replay(auth.reduce, auth.author(), [{ type: "paste", text: trimText.replace("copyText", "clipboardAll") },
      { type: "imported", result: { ok: false, code: "FORMAT_INVALID", field: "/output", line: 2, column: 182 } }, { type: "previewFix" }]), reduce: auth.reduce, view: renderAuthor, toEvent: () => null },
    { id: "author-preview", title: "新建脚本 · 导入预览", covers: ["normal"], state: replay(auth.reduce, auth.author(), [{ type: "paste", text: trimText },
      { type: "imported", result: { ok: true, manifest: trimManifest, digest: "0".repeat(64), canonical: trimText, sdkProblem: null } }]), reduce: auth.reduce, view: renderAuthor, toEvent: () => null },
    { id: "crop", title: "裁剪 · 数字选框", covers: ["normal"], state: act.crop({ width: 400, height: 300 }, { x: 10, y: 20, width: 200, height: 100 }), reduce: act.reduce, view: (s) => renderDialog(s, { scale: 0.5 }), toEvent: keyEv },
    { id: "crop-invalid", title: "裁剪 · 越界不可确认（错误）", covers: ["error"], state: act.crop({ width: 400, height: 300 }, { x: 300, y: 0, width: 200, height: 100 }), reduce: act.reduce, view: (s) => renderDialog(s, { scale: 0.5 }), toEvent: keyEv },
    { id: "results", title: "结果 · 多译文与另存", covers: ["normal"], state: act.results("甲", three, { saveAs: true }), reduce: act.reduce, view: (s) => renderDialog(s), toEvent: keyEv },
    { id: "send", title: "可信确认 · 发送预览", covers: ["normal"], state: act.sendPreview({ to: ["a@example.test", "b@example.test"], cc: ["c@example.test"], subject: "周报", body: "第一行\n第二行", attachments: ["报告.pdf"], account: "合成账号 A" }), reduce: act.reduce, view: (s) => renderDialog(s), toEvent: keyEv },
    { id: "grant", title: "可信确认 · 在线处理授权", covers: ["normal"], state: act.grantPage({ service: "translate.demo", types: ["text"], shown: "选中文字", canRemember: true }), reduce: act.reduce, view: (s) => renderDialog(s), toEvent: keyEv },
    { id: "trust", title: "可信确认 · 高权限信任预览", covers: ["normal"], state: act.trustPreview({ changed: ["version", "packageDigest"], sources: ["toolA · 合成发布者 · 1.2.0"] }), reduce: act.reduce, view: (s) => renderDialog(s), toEvent: keyEv },
    { id: "consent", title: "可信确认 · 转换丢透明", covers: ["normal"], state: act.consent({ loses: ["transparency"] }), reduce: act.reduce, view: (s) => renderDialog(s), toEvent: keyEv },
    libScene("library-empty", "脚本管理 · 还没有脚本、从未检查（空）", ["empty"], lib.library({ now: NOW })),
    libScene("library-mine", "脚本管理 · 我的脚本与撤回禁用", ["normal"], libAt({ installs: shelf() }, got)),
    libScene("library-curated", "脚本管理 · 官方精选", ["normal"], libAt({ installs: shelf() }, [...got, { type: "tab", tab: "curated" }])),
    libScene("library-updates", "脚本管理 · 可用更新", ["normal"], libAt({ installs: shelf() }, [...got, { type: "tab", tab: "updates" }])),
    libScene("library-update", "脚本管理 · 更新差异", ["normal"], libAt({ installs: shelf() }, [...got, { type: "update", install: "c-local.trim" }])),
    libScene("library-update-pending", "脚本管理 · 等待宿主切换版本（忙）", ["busy"], libAt({ installs: shelf() }, [...got, { type: "update", install: "c-local.trim" }, { type: "confirm" }])),
    libScene("library-update-voided", "脚本管理 · 目标被撤回（错误）", ["error"], libAt({ installs: shelf() }, [...got, { type: "update", install: "c-local.trim" },
      { type: "catalog", catalog: { ...CATALOG, revision: CATALOG.revision + 1, revoked: [...CATALOG.revoked, { source: "official", id: "local.trim", version: "1.1.0" }] }, now: NOW + 60 }])),
    libScene("library-offline-expired", "脚本管理 · 离线且证明过期（错误）", ["error"], { ...libAt({ installs: shelf() }, [...got, { type: "online", on: false }]), now: CATALOG.expires }),
    libScene("library-rollback-refused", "脚本管理 · 回退被拒（错误）", ["error"], libAt({ installs: [cinst("local.trim", "1.1.0", { previous: { version: "0.9.0", digest: "synthetic-0.9.0" } })] }, [...got, { type: "rollback", install: "c-local.trim" }])),
    libScene("library-share-blocked", "脚本管理 · 疑似凭据不能分享（错误）", ["error"], libAt({ installs: [linst("k5:local.trim", "l-trim", "local", { text: leaky })] }, [...got, { type: "share", install: "l-trim" }])),
    libScene("library-remove", "脚本管理 · 删除需先结束任务（错误）", ["error"], libAt({ installs: shelf() }, [...got, { type: "remove", install: "l-trim" }, { type: "removeToggle", part: "script" }, { type: "confirm" }])),
    libScene("library-import", "脚本管理 · 导入预览不运行", ["normal"], libAt({ installs: shelf() }, [...got, { type: "import", text: imp("k5:local.trim").text, result: imp("k5:local.trim").result }])),
    libScene("library-import-bad", "脚本管理 · 导入格式错误（错误）", ["error"], libAt({}, [{ type: "import", text: imp("bad-output").text, result: imp("bad-output").result }])),
  ];
}

/** Feed one key to a scenario's own reducer. @param {Scenario} sc @param {string} key @param {boolean} [shift] */
export function press(sc, key, shift = false) {
  const ev = sc.toEvent(key, shift);
  return ev ? { ...sc, state: sc.reduce(sc.state, ev) } : sc;
}

/** Wrap a scenario as a standalone page with the given display settings. @param {Scenario} sc @param {{ theme?: string, zoom?: number, motion?: string, css?: string }} o */
export function page(sc, o = {}) {
  const attrs = [o.theme ? ` data-theme="${o.theme}"` : "", o.motion ? ` data-motion="${o.motion}"` : "", o.zoom && o.zoom !== 1 ? ` style="--cs-zoom:${o.zoom}"` : ""].join("");
  const css = o.css ? `<link rel="stylesheet" href="${o.css}">` : "";
  return `<!DOCTYPE html>\n<html lang="zh-CN"${attrs}>\n<head>\n<meta charset="utf-8">\n<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'self' 'unsafe-inline'; img-src 'self'">\n<title>${sc.title}</title>\n${css}\n</head>\n<body>\n<div class="cs-stage" data-scenario="${sc.id}">\n${sc.view(sc.state)}\n</div>\n</body>\n</html>\n`;
}
