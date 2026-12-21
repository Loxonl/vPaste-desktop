// @ts-check
/**
 * P11-01: one connected path through the experimental UI, driven by the real state machines.
 *
 * The shell plays the host between the windows and nothing more: it opens the selector when
 * the main window asks for it, routes a launch to the grant page or the trust preview the
 * selector named, starts the task in the panel machine, and feeds the task the next step of
 * a synthetic run plan (progress, a parameter question, a result, a failure). Every key goes
 * to the reducer of the window that has focus; the shell never decides for a window. Each
 * event is recorded with what the user sees afterwards (`trace`), which is the state track the
 * three interfaces must reproduce (P11-06).
 *
 * `shell()` is the reset: the same synthetic scene every time. Nothing here reads a real
 * clipboard, a file, a credential or the network.
 */
import { EFFECT as EFFECT_TEXT } from "./readings-text.js";
import * as entry from "./entry.js";
import * as sel from "./selector.js";
import * as panel from "./panel.js";
import * as act from "./actions.js";
import * as lib from "./library.js";
import { controls as formControls } from "./ask.js";
import { renderMain, renderSelector } from "./render-entry.js";
import { renderTaskWindow, renderCentre, centreControls } from "./render-panel.js";
import { renderDialog } from "./render-actions.js";
import { renderLibrary } from "./render-library.js";
import { esc, el } from "./html.js";

export const NOW = 1_800_000_000;

/**
 * A synthetic run plan: what the simulated script does, step by step, when the host lets it.
 * @typedef {{ progress: string } | { ask: { title: string, fields: import("./ask.js").Field[] } } | { finish: { label: string, text: string }[], delivery?: import("./panel.js").Delivery, unsaved?: string }
 *   | { fail: { code: string, phase: string } } | { effect: { label: string, state: "accepted" | "notSubmitted" | "unknown" | "failed" } }} Step
 * @typedef {import("./selector.js").Script & { plan: Step[] }} DemoScript
 */

const base = { version: "1.0.0", platforms: ["windows", "macos"], tier: /** @type {"normal"} */ ("normal"), services: [], missing: [], configured: true, source: "本机" };

/** @type {DemoScript[]} */
export const SCRIPTS = [
  { ...base, id: "local.trim", install: "i-trim", name: "去掉首尾空白", description: "保留正文内部的空格和换行", input: ["text"], output: "copyText",
    plan: [{ finish: [{ label: "结果", text: "会议纪要草稿" }] }] },
  { ...base, id: "local.compare", install: "i-compare", name: "对照大小写", description: "分别展示大写和小写结果", input: ["text"], output: "panel",
    plan: [{ progress: "读取文字" }, { ask: { title: "对照方式", fields: [
      { key: "mode", label: "显示", type: "choice", options: ["大写和小写", "只看大写"], required: true },
      { key: "note", label: "备注", type: "text" }] } },
    { progress: "生成对照" }, { finish: [{ label: "大写", text: "MEETING NOTES" }, { label: "小写", text: "meeting notes" }] }] },
  { ...base, id: "example.translate", install: "i-tr", name: "译成英文", description: "通过已配置的翻译服务处理文字（模拟）", input: ["text"], output: "panel",
    services: ["process.translate#translate.demo"],
    plan: [{ progress: "准备译文请求" }, { ask: { title: "翻译参数", fields: [
      { key: "tone", label: "语气", type: "choice", options: ["自然", "正式"], required: true, default: "自然" },
      { key: "keepLines", label: "保留换行", type: "boolean", default: true },
      { key: "prefix", label: "前缀", type: "text" }] } },
    { progress: "调用 translate.demo（模拟服务）" },
    { finish: [{ label: "商务版", text: "We will deliver on Friday." }, { label: "简洁版", text: "Friday delivery." }, { label: "直译版", text: "We deliver Friday." }] }] },
  { ...base, id: "example.partial", install: "i-partial", name: "分批发送摘要", description: "把摘要分两批交给模拟服务，第二批失败", input: ["text"], output: "panel",
    services: ["process.translate#translate.demo"],
    plan: [{ progress: "第 1 批" }, { effect: { label: "第 1 批", state: "accepted" } }, { progress: "第 2 批" }, { effect: { label: "第 2 批", state: "failed" } },
      { fail: { code: "SERVICE_FAILED", phase: "deliver" } }] },
  { ...base, id: "me.toolcheck", install: "i-tool", name: "工具检查", description: "用本机已绑定的检查工具处理文字", input: ["text"], output: "panel", tier: "high",
    plan: [{ progress: "启动检查工具（模拟）" }, { finish: [{ label: "检查结果", text: "没有发现问题" }] }] },
  // P11-03: the endings that need their own words.
  { ...base, id: "local.empty", install: "i-empty", name: "提取链接", description: "列出文字中的网址（这段没有）", input: ["text"], output: "panel",
    plan: [{ progress: "查找网址" }, { finish: [] }] },
  { ...base, id: "local.replace", install: "i-replace", name: "全角转半角并替换", description: "把结果替换回原选区", input: ["text"], output: "replaceText",
    plan: [{ progress: "转换" }, { finish: [{ label: "结果", text: "ABC 123" }], delivery: "targetChanged" }] },
  { ...base, id: "local.copyfail", install: "i-copyfail", name: "复制为纯文本", description: "结果直接写入剪贴板", input: ["text"], output: "copyText",
    plan: [{ finish: [{ label: "结果", text: "纯文本" }], delivery: "failed" }] },
  // P27-02 (P18 paths): a receipt arrives but the host cannot write the end row; a hand-over
  // whose receipt never comes.
  { ...base, id: "example.notify", install: "i-notify", name: "通知同事（模拟）", description: "把摘要交给模拟通知服务", input: ["text"], output: "panel",
    services: ["process.translate#translate.demo"],
    plan: [{ progress: "提交通知" }, { effect: { label: "通知 1", state: "accepted" } },
      { finish: [{ label: "回执", text: "模拟服务已受理" }], unsaved: "通知已受理。记录未保存，重启后可能显示为“不确定”，请先查看，不会自动重试" }] },
  { ...base, id: "example.handoff", install: "i-handoff", name: "交给模拟服务", description: "提交后等待模拟服务回执", input: ["text"], output: "panel",
    services: ["process.translate#translate.demo"],
    plan: [{ progress: "提交" }, { effect: { label: "提交 1", state: "unknown" } }, { progress: "等待回执" }] },
  { ...base, id: "example.mail", install: "i-mail", name: "发送选中文字", description: "预览后通过已绑定的邮箱发送文字", input: ["text"], output: "mailReceipt", configured: false, plan: [] },
];

const CARDS = [{ id: "a", label: "会议纪要草稿" }, { id: "b", label: "第二张\n第二行" }, { id: "c", label: "https://example.test/x" }];
const INPUT = { summary: "已选中文本 · 6 字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };

/**
 * @typedef {"main" | "selector" | "gate" | "task" | "centre" | "library"} Stage
 * @typedef {{ stage: Stage, platform: string, main: import("./entry.js").MainState, sel: import("./selector.js").SelState | null,
 *   gate: null | { dialog: import("./actions.js").Dialog, script: DemoScript }, panels: import("./panel.js").PanelState,
 *   lib: any, runs: Record<string, { script: DemoScript, at: number }>, current: string | null, seq: number, notice: string, cf: number,
 *   trace: { n: number, event: string, stage: Stage, shows: string }[] }} Shell
 * @typedef {{ type: "key", key: string, shift?: boolean } | { type: "text", value: string } | { type: "compose", phase: "start" | "end", text?: string }
 *   | { type: "host" } | { type: "tick", at: number } | { type: "go", to: "main" | "centre" | "library" } | { type: "recover", runId: string }
 *   | { type: "release", runId: string } | { type: "pin", on: boolean } | { type: "reset" }
 *   | { type: "restart", tasks: any[] } | { type: "exit" } | { type: "exitChoice", choice: "cancelAll" | "wait" | "back" }} ShellEvent
 */

/** The reset: the same synthetic scene every time. @param {{ platform?: string, catalog?: any, installs?: any[] }} [o] @returns {Shell} */
export function shell(o = {}) {
  const main = entry.mainWindow(CARDS, { candidate: { show: "selection", kind: "text", count: 6 } });
  let l = lib.library({ now: NOW, installs: o.installs ?? [] });
  if (o.catalog) l = lib.reduce(l, { type: "catalog", catalog: o.catalog, now: NOW });
  /** @type {Shell} */
  const s = { stage: "main", platform: o.platform ?? "windows", main, sel: null, gate: null, panels: panel.panels(), lib: l, runs: {}, current: null, seq: 0, notice: "", cf: 0, trace: [] };
  s.trace.push({ n: 0, event: "重置", stage: "main", shows: shows(s) });
  return s;
}

/** @param {Shell} s @param {ShellEvent} e @returns {Shell} */
export function reduce(s, e) {
  if (e.type === "reset") return shell({ platform: s.platform, catalog: s.lib.catalog ?? undefined, installs: s.lib.installs });
  /** @type {Shell} */
  const n = { ...s, notice: "", trace: s.trace };
  const toasts = s.panels.toasts.length;
  step(n, e);
  // A new host notice (fast result, finished in the background) is shown once, without focus.
  if (!n.notice && n.panels.toasts.length > toasts) n.notice = n.panels.toasts[n.panels.toasts.length - 1].text;
  n.trace = [...s.trace, { n: s.trace.length, event: describe(e), stage: n.stage, shows: shows(n) }];
  return n;
}

/** @param {Shell} n @param {ShellEvent} e */
function step(n, e) {
  switch (e.type) {
    case "tick": n.panels = panel.reduce(n.panels, { type: "tick", at: e.at }); return;
    case "host": return hostStep(n);
    case "go": return go(n, e.to);
    case "recover": {
      n.panels = panel.reduce(n.panels, { type: "recover", runId: e.runId });
      if (n.panels.windows[e.runId]?.visible) { n.current = e.runId; n.stage = "task"; }
      return;
    }
    case "release": n.panels = panel.reduce(n.panels, { type: "release", runId: e.runId }); return;
    case "pin": if (n.stage === "task" && n.current) n.panels = panel.reduce(n.panels, { type: "pin", runId: n.current, on: e.on, by: "user" }); return;
    // P27-02: the app restarts. Nothing in memory survives; the task centre is rebuilt only
    // from the host's durable readings (journal::reading), and no window opens by itself.
    case "restart": {
      n.panels = panel.reduce(panel.panels(), { type: "restored", tasks: e.tasks });
      n.runs = {}; n.current = null; n.stage = "main"; n.cf = 0;
      return;
    }
    case "exit": n.panels = panel.reduce(n.panels, { type: "exit" }); return;
    case "exitChoice": n.panels = panel.reduce(n.panels, { type: "exitChoice", choice: e.choice }); return;
  }
  switch (n.stage) {
    case "main": return onMain(n, e);
    case "selector": return onSelector(n, e);
    case "gate": return onGate(n, e);
    case "task": return onTask(n, e);
    case "library":
      if (e.type !== "key") return;
      // Esc closes the library's own dialog first, then leaves the page like the task centre.
      if (e.key === "Escape" && !n.lib.dialog) return go(n, "main");
      n.lib = lib.reduce(n.lib, { type: "key", key: e.key, shift: e.shift });
      return;
    case "centre": return onCentre(n, e);
  }
}

/** @param {Shell} n @param {ShellEvent} e */
function onMain(n, e) {
  if (e.type === "compose") { n.main = entry.reduce(n.main, { type: e.phase === "start" ? "compositionStart" : "compositionEnd" }); return; }
  if (e.type !== "key") return;
  const opens = n.main.selector?.opens ?? 0;
  n.main = entry.reduce(n.main, { type: "key", key: e.key, shift: e.shift });
  if ((n.main.selector?.opens ?? 0) > opens) {
    n.sel = sel.selector(INPUT, n.platform, SCRIPTS);
    n.stage = "selector";
  }
}

/** @param {Shell} n */
function closeSelector(n) {
  n.sel = null;
  n.main = entry.reduce(n.main, { type: "closeSelector" });
  n.stage = "main";
}

/** @param {Shell} n @param {ShellEvent} e */
function onSelector(n, e) {
  const sv = /** @type {import("./selector.js").SelState} */ (n.sel);
  if (e.type === "text") { n.sel = sel.reduce(sv, { type: "type", query: e.value }); return; }
  if (e.type === "compose") {
    n.sel = sel.reduce(sv, e.phase === "start" ? { type: "compositionStart" } : { type: "compositionEnd", text: e.text ?? sv.query });
    return;
  }
  if (e.type !== "key") return;
  const before = sv.launched.length;
  const after = sel.reduce(sv, { type: "key", key: e.key });
  n.sel = after;
  if (!after.open) { closeSelector(n); return; }
  if (after.launched.length === before) return;
  const l = after.launched[after.launched.length - 1];
  const script = /** @type {DemoScript} */ (SCRIPTS.find((x) => x.install === l.install));
  closeSelector(n);
  if (l.next === "grantPage") {
    const [op, service] = script.services[0].includes("#") ? script.services[0].split("#") : [undefined, script.services[0]];
    // P24-02 (X-P24-1): the page names the categories in words and the action asked for.
    n.gate = { dialog: act.grantPage({ service, op, purpose: script.name, types: act.scopeWords(["original"]), shown: INPUT.summary, canRemember: INPUT.origin !== "temporary" }), script };
    n.stage = "gate";
  } else if (l.next === "trustPreview") {
    n.gate = { dialog: act.trustPreview({ changed: "new", sources: [`${script.name} · ${script.source} · ${script.version}`] }), script };
    n.stage = "gate";
  } else launch(n, script);
}

/** @param {Shell} n @param {ShellEvent} e */
function onGate(n, e) {
  if (e.type !== "key" || !n.gate) return;
  const d = act.reduce(n.gate.dialog, { type: "key", key: e.key, shift: e.shift });
  n.gate = { ...n.gate, dialog: d };
  if (!d.decision) return;
  const script = n.gate.script;
  n.gate = null;
  if (["once", "remember", "trust"].includes(d.decision.id)) launch(n, script);
  else { n.stage = "main"; n.notice = `未启动“${script.name}”：你没有同意`; }
}

/** @param {Shell} n @param {DemoScript} script */
function launch(n, script) {
  // Restored tasks can already own ids from an earlier session.
  do { n.seq += 1; } while (n.panels.tasks[`r${n.seq}`]);
  const runId = `r${n.seq}`;
  const interactive = script.output === "panel" || script.output === "replaceText" || script.plan.some((x) => "ask" in x);
  n.panels = panel.reduce(n.panels, { type: "focus", to: { kind: "main" } });
  n.panels = panel.reduce(n.panels, { type: "launch", runId, script: script.name, source: script.source, tier: script.tier,
    services: script.services.map((x) => x.split("#")[1] ?? x), input: INPUT.summary, output: script.output, interactive, mainGen: n.panels.main.generation });
  n.runs = { ...n.runs, [runId]: { script, at: 0 } };
  if (interactive) { n.current = runId; n.stage = "task"; hostStep(n, runId); } // the first step runs at once
  else { hostStep(n, runId); n.stage = "main"; } // fast output: no window, a notice only
}

/** Feed the next plan step of a run (the current one by default). @param {Shell} n @param {string} [id] */
function hostStep(n, id) {
  const runId = id ?? n.current ?? Object.keys(n.runs).find((r) => n.panels.tasks[r]?.status === "running");
  if (!runId) return;
  const r = n.runs[runId], t = n.panels.tasks[runId];
  if (!r || !t || t.status === "waiting" || t.status === "done" || t.status === "stopped") return; // a waiting run needs the user, not the host
  const st = r.script.plan[r.at];
  if (!st) return;
  n.runs = { ...n.runs, [runId]: { ...r, at: r.at + 1 } };
  if ("progress" in st) n.panels = panel.reduce(n.panels, { type: "progress", runId, step: st.progress });
  else if ("ask" in st) n.panels = panel.reduce(n.panels, { type: "ask", runId, requestId: `${runId}-q${r.at}`, kind: "question", title: st.ask.title, fields: st.ask.fields });
  else if ("effect" in st) n.panels = panel.reduce(n.panels, { type: "effect", runId, effect: st.effect });
  else if ("fail" in st) n.panels = panel.reduce(n.panels, { type: "fail", runId, code: st.fail.code, phase: st.fail.phase });
  else if ("finish" in st) {
    n.panels = panel.reduce(n.panels, { type: "finish", runId, items: st.finish, fast: r.script.output === "copyText", delivery: st.delivery });
    // P18-02: the end row could not be written; the known end stays, the note says so.
    if (st.unsaved) n.panels = panel.reduce(n.panels, { type: "unsaved", runId, note: st.unsaved });
  }
}

/** @param {Shell} n @param {ShellEvent} e */
function onTask(n, e) {
  const runId = /** @type {string} */ (n.current);
  const t = n.panels.tasks[runId], w = n.panels.windows[runId];
  if (!t || !w) { n.stage = "main"; return; }
  if (t.ask?.form) {
    const g = { runId, generation: w.generation, revision: w.revision };
    const f = t.ask.form;
    /** @type {import("./ask.js").FormEvent | null} */
    let ev = null;
    if (e.type === "key") ev = { type: "key", key: e.key, shift: e.shift };
    else if (e.type === "text") ev = { type: "input", key: formControls(f)[f.focus], value: e.value };
    else if (e.type === "compose") ev = e.phase === "start" ? { type: "compositionStart" } : { type: "compositionEnd", key: formControls(f)[f.focus], text: e.text ?? "" };
    if (ev) n.panels = panel.reduce(n.panels, { type: "form", ...g, ev });
    return;
  }
  if (e.type !== "key") return;
  if (e.key === "Escape") {
    // A running task keeps running in the centre; a finished one closes as a view only.
    n.panels = panel.reduce(n.panels, { type: "close", runId, generation: w.generation, how: "keyboard" });
    n.stage = "main";
  } else if (e.key === "Enter" && (t.status === "done" || t.status === "stopped")) {
    n.panels = panel.reduce(n.panels, { type: "close", runId, generation: w.generation, how: "keyboard" });
    n.stage = "main";
  }
}

/** @param {Shell} n @param {"main" | "centre" | "library"} to */
function go(n, to) {
  // Leaving for another page hides an unpinned task window; its task goes on in the centre.
  for (const w of Object.values(n.panels.windows)) if (w.visible && !w.pinned) n.panels = panel.reduce(n.panels, { type: "hide", runId: w.runId });
  if (n.sel) closeSelector(n);
  if (n.gate) { n.notice = `未启动“${n.gate.script.name}”：确认已关闭`; n.gate = null; }
  n.stage = to;
  if (to === "centre") n.cf = 0;
}

/** P11-05: keys in the task centre. Tab moves between buttons, arrows between rows, Enter or Space acts. @param {Shell} n @param {ShellEvent} e */
function onCentre(n, e) {
  if (e.type !== "key") return;
  const c = centreControls(n.panels);
  const at = Math.min(n.cf, Math.max(c.length - 1, 0));
  if (e.key === "Escape") return go(n, "main");
  if (!c.length) return;
  const row = c[at].row, rows = c[c.length - 1].row;
  const firstOf = (/** @type {number} */ r) => c.findIndex((x) => x.row === r);
  switch (e.key) {
    case "Tab": n.cf = (at + (e.shift ? c.length - 1 : 1)) % c.length; return;
    case "ArrowDown": n.cf = firstOf(Math.min(row + 1, rows)); return;
    case "ArrowUp": n.cf = firstOf(Math.max(row - 1, 0)); return;
    case "Home": n.cf = 0; return;
    case "End": n.cf = firstOf(rows); return;
    case "Enter": case " ": {
      const { runId, action } = c[at];
      if (action === "recover" || action === "view") {
        n.panels = panel.reduce(n.panels, { type: "recover", runId });
        if (n.panels.windows[runId]?.visible) { n.current = runId; n.stage = "task"; }
      } else if (action === "rerun") {
        // P18-05: re-running a task that provably never ran is a new operation started from
        // the main window by the user; nothing is resumed or replayed from the old row.
        // X-P27-1: say so, or the key press looks like it did nothing.
        const script = n.panels.tasks[runId]?.script ?? "脚本";
        go(n, "main");
        n.notice = `要重新运行“${script}”，请在主窗选中内容后再启动；原任务记录不变`;
        return;
      } else if (action === "cancel") n.panels = panel.reduce(n.panels, { type: "cancel", runId });
      else n.panels = panel.reduce(n.panels, { type: "release", runId });
      // Stay on the same place in the list; it may have become shorter.
      n.cf = Math.min(at, Math.max(centreControls(n.panels).length - 1, 0));
    }
  }
}

/** One line about what the user sees now: the stage, what has focus, the task state. @param {Shell} s */
export function shows(s) {
  const parts = [STAGE[s.stage]];
  if (s.stage === "main") parts.push(s.main.focus.region === "entry" ? "焦点：选区卡片" : s.main.focus.region === "history" ? `焦点：历史第 ${s.main.focus.index + 1} 张` : `焦点：${s.main.focus.region}`);
  if (s.stage === "selector" && s.sel) parts.push(s.sel.focused ? `焦点：${s.sel.catalog.find((x) => x.install === s.sel?.focused?.install)?.name}` : "焦点：搜索框");
  if (s.stage === "gate" && s.gate) parts.push(`焦点：${s.gate.dialog.controls[s.gate.dialog.focus].label}`);
  const t = s.current ? s.panels.tasks[s.current] : null;
  if (s.stage === "task" && t) {
    parts.push(`任务 ${t.tag}：${STATUS[t.status]} · ${t.step}`);
    if (t.ask?.form) {
      const f = t.ask.form, id = formControls(f)[f.focus];
      const fx = f.fields.find((x) => x.key === id);
      const v = fx ? f.values[fx.key] : undefined;
      const val = !fx ? "" : fx.type === "boolean" ? (v ? "（开）" : "（关）") : v === "" || v === null ? "（空）" : `（${v}）`;
      parts.push(`焦点：${fx?.label ?? (id === "submit" ? "提交" : "取消")}${val}`);
      const errs = Object.values(f.errors);
      if (errs.length) parts.push(`提示：${errs.join("；")}`);
    }
    else if (t.ask?.kind !== "trusted") parts.push(`焦点：${t.status === "done" || t.status === "stopped" ? "完成" : "当前步骤"}`);
    if (t.result) parts.push(t.result.items.length ? `结果 ${t.result.items.length} 项` : "没有结果");
    if (t.delivery === "failed") parts.push("结果已保存，未写入剪贴板");
    if (t.delivery === "targetChanged") parts.push("选区已变化，未替换，结果留窗");
    if (t.effects.length) parts.push(`效果 ${t.effects.map((f) => `${f.label}：${EFFECT[f.state]}`).join("、")}`);
    if (t.end) parts.push(`结束：${t.end.code}`);
    if (s.panels.windows[t.runId]?.pinned) parts.push("已固定");
  }
  if (s.stage === "library") parts.push(s.lib.dialog ? "焦点：对话框" : `焦点：${lib.TAB_TEXT[s.lib.tab]}页签`);
  if (s.stage === "centre") {
    const c = centreControls(s.panels);
    parts.push(c.length ? `焦点：${c[Math.min(s.cf, c.length - 1)].label}` : "焦点：没有任务");
    // P27-02: the focused row's host note (restored reading, record not saved) is what the
    // user reads next to the button.
    const note = c.length ? s.panels.tasks[c[Math.min(s.cf, c.length - 1)].runId]?.centreNote : null;
    if (note) parts.push(`说明：${note}`);
    const fx = c.length ? s.panels.tasks[c[Math.min(s.cf, c.length - 1)].runId]?.effects ?? [] : [];
    if (fx.length) parts.push(`效果 ${fx.map((f) => `${f.label}：${EFFECT[f.state]}`).join("、")}`);
  }
  const ex = s.panels.exitPrompt;
  if (ex) parts.push(`退出确认：运行 ${ex.running} · 等待 ${ex.waiting} · 结果未取 ${ex.unsaved}`);
  const c = panel.centre(s.panels);
  if (c.waiting.length + c.running.length + c.finished.length) parts.push(`任务中心 等待 ${c.waiting.length} · 运行 ${c.running.length} · 完成 ${c.finished.length}`);
  if (s.notice) parts.push(`提示：${s.notice}`);
  return parts.join(" | ");
}

const STAGE = { main: "主窗", selector: "选择脚本", gate: "宿主确认", task: "任务窗", centre: "任务中心", library: "脚本管理" };
const EFFECT = EFFECT_TEXT;
const STATUS = { running: "运行中", waiting: "等待你回答", done: "已完成", stopped: "已结束" };

/** @param {ShellEvent} e */
function describe(e) {
  switch (e.type) {
    case "key": return `按键 ${e.shift ? "Shift+" : ""}${e.key === " " ? "空格" : e.key}`;
    case "text": return `输入“${e.value}”`;
    case "compose": return e.phase === "start" ? "输入法开始组字" : `输入法上屏“${e.text ?? ""}”`;
    case "host": return "宿主执行下一步（模拟）";
    case "tick": return `时间到 ${e.at}`;
    case "go": return `打开${STAGE[e.to]}`;
    case "recover": return `找回 ${e.runId}`;
    case "release": return `释放 ${e.runId}`;
    case "pin": return e.on ? "固定窗口" : "取消固定";
    case "restart": return `重启应用（宿主读到 ${e.tasks.length} 条持久记录）`;
    case "exit": return "退出应用";
    case "exitChoice": return e.choice === "cancelAll" ? "选择：取消全部并退出" : e.choice === "wait" ? "选择：等任务完成" : "选择：返回";
    default: return e.type;
  }
}

/** The view for the stage that has focus, plus the shell's notice line. @param {Shell} s */
export function view(s) {
  let body = "";
  if (s.stage === "main") body = renderMain(s.main);
  else if (s.stage === "selector" && s.sel) body = renderSelector(s.sel);
  else if (s.stage === "gate" && s.gate) body = renderDialog(s.gate.dialog);
  else if (s.stage === "task" && s.current) body = renderTaskWindow(s.panels, s.current) || renderCentre(s.panels);
  else if (s.stage === "centre") body = renderCentre(s.panels, s.cf);
  else if (s.stage === "library") body = renderLibrary(s.lib);
  return el("div", { class: "cs-shell", "data-stage": s.stage }, body + (s.notice ? el("p", { class: "cs-notice", role: "status" }, esc(s.notice)) : ""));
}
