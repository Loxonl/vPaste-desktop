// @ts-check
/**
 * P40 (研究 A08) and P41 (研究 A09): the experimental result window's "处理选中部分" and
 * "继续处理". A view of the host's window session (personal/src/derived.rs): revisions of this
 * window's text, candidates for partial changes, and the steps taken. Every step is the
 * user's press; nothing is copied to the system clipboard, written back, saved to history or
 * retried. Requests carry the revision they were made on; an answer for an old revision, for
 * another window or after close is refused.
 */
import { applicability } from "./applicable.js";

export const MAX_STEPS = 8;
/** P53 (decision 2026-12-20): what the window says about glossaries. */
export const NO_GLOSSARY = "本步不套用词表：继续处理和处理选中部分只把本窗文字交给工具，不按任何词表替换，包括这个工具自己绑定的词表；本窗里根任务已替换的文字保持原样";
/** X-P53-1: step ids are unique per window instance, so two windows with the same name never share one. */
let INSTANCES = 0;

/** @param {{ id: string, text: string, temporary?: boolean, tools: any[], platform?: string }} p */
export function resultWindow(p) {
  return { id: p.id, inst: ++INSTANCES, revs: [p.text], cur: 0, temporary: p.temporary ?? false, tools: p.tools, platform: p.platform ?? "windows",
    /** @type {null | { start: number, end: number, rev: number }} */ sel: null, menu: /** @type {null | "part" | "all"} */ (null),
    /** @type {Record<string, { rev: number, range: [number, number] | null, tool: string }>} */ pending: {},
    /** @type {{ id: number, run: string, rev: number, range: [number, number], output: string, tool: string }[]} */ candidates: [],
    /** @type {{ run: string, tool: string, from: number, to: number | null, state: string }[]} */ steps: [],
    /** @type {string | null} */ notice: null, closed: false, seq: 0, /** @type {any[]} */ outbound: [], copied: 0, askCopy: false };
}
/** @typedef {ReturnType<typeof resultWindow>} RW */

/** Selection edges may not split what shows as one character (same rule as the host). @param {string} t @param {number} i */
export function edgeOk(t, i) {
  if (i <= 0 || i >= t.length) return true;
  const a = t.charCodeAt(i - 1), b = t.charCodeAt(i);
  if (a >= 0xd800 && a <= 0xdbff && b >= 0xdc00 && b <= 0xdfff) return false;
  if (t[i - 1] === "\r" && t[i] === "\n") return false;
  const next = /** @type {number} */ (t.codePointAt(i));
  const prev = /** @type {number} */ (t.codePointAt(i - (a >= 0xdc00 && a <= 0xdfff ? 2 : 1)));
  if (prev === 0x200d || next === 0x200d) return false;
  return !((next >= 0x300 && next <= 0x36f) || (next >= 0xfe00 && next <= 0xfe0f) || (next >= 0x1f3fb && next <= 0x1f3ff));
}

/** Tools offered for the current text (recomputed every time; P41-01). @param {RW} s */
export function menu(s) {
  const input = { summary: "", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("history") };
  return s.tools.map((t) => {
    const r = applicability(t, input, s.platform).map((x) => x.text);
    if (t.services?.length || (t.output !== "copyText" && t.output !== "replaceText" && t.output !== "panel")) r.push(t.services?.length ? "需要外部服务，不能在结果窗里继续处理" : "输出不是文字，不能在结果窗里继续处理");
    return { install: t.install, name: t.name, usable: r.length === 0, reasons: r, note: t.glossaryBound ? "不套用它绑定的词表" : null };
  });
}

/**
 * @param {RW} s
 * @param {{ type: "select", start: number, end: number } | { type: "open", mode: "part" | "all" } | { type: "pick", install: string } | { type: "host", run: string, out: { ok: string } | { err: string } }
 *   | { type: "apply", id: number } | { type: "undo" } | { type: "edit", text: string } | { type: "cancel", run: string } | { type: "close" } | { type: "copy", consent?: boolean } | { type: "copyCancel" }} e
 * @returns {RW}
 */
export function reduce(s, e) {
  if (s.closed) return e.type === "host" ? { ...s, notice: "结果窗已关闭，迟到的结果已丢弃" } : s;
  const n = { ...s, revs: [...s.revs], candidates: [...s.candidates], steps: s.steps.map((x) => ({ ...x })), outbound: [...s.outbound], pending: { ...s.pending }, notice: null };
  const text = n.revs[n.cur];
  switch (e.type) {
    case "select": n.sel = e.start === e.end ? null : { start: Math.min(e.start, e.end), end: Math.max(e.start, e.end), rev: n.cur }; return n;
    case "open":
      if (e.mode === "part" && !n.sel) { n.notice = "请先选中要处理的文字"; return n; } // never falls back to the whole text
      n.menu = e.mode; return n;
    case "pick": {
      const m = menu(n).find((x) => x.install === e.install);
      if (!m || !m.usable) { n.notice = m ? `不能用“${m.name}”继续处理：${m.reasons.join("；")}` : "没有这个工具"; return n; }
      if (n.steps.filter((x) => x.state === "done").length + Object.keys(n.pending).length >= MAX_STEPS) { n.notice = `这个结果窗最多连续处理 ${MAX_STEPS} 步，请复制结果后在新任务里继续`; return n; }
      /** @type {[number, number] | null} */ let range = null;
      if (n.menu === "part") {
        if (!n.sel || n.sel.rev !== n.cur) { n.notice = "结果已变化，旧的选区不再适用，请重新选择"; n.menu = null; return n; }
        if (!edgeOk(text, n.sel.start) || !edgeOk(text, n.sel.end)) { n.notice = "选区把一个字符拆开了，请调整选区"; return n; }
        range = [n.sel.start, n.sel.end];
      }
      const run = `${n.id}#${n.inst}-step-${++n.seq}`;
      n.pending[run] = { rev: n.cur, range, tool: e.install };
      n.steps.push({ run, tool: m.name, from: n.cur, to: null, state: "运行中" });
      n.outbound.push({ run, tool: e.install, input: range ? text.slice(range[0], range[1]) : text, temporary: n.temporary, grants: [], writeBack: false });
      n.menu = null;
      return n;
    }
    case "host": {
      const p = n.pending[e.run];
      if (!p) { n.notice = "这个结果不属于当前结果窗，已忽略"; return n; }
      delete n.pending[e.run];
      const st = /** @type {any} */ (n.steps.find((x) => x.run === e.run));
      if ("err" in e.out) { st.state = `失败（${e.out.err}），内容未改动`; return n; }
      if (p.range) {
        n.candidates.push({ id: n.seq * 100 + n.candidates.length, run: e.run, rev: p.rev, range: p.range, output: e.out.ok, tool: st.tool });
        st.state = p.rev === n.cur ? "待确认" : "待确认（结果已变化，不能直接应用）";
        return n;
      }
      if (p.rev !== n.cur) { st.state = "已作废：上一步已改变"; return n; }
      n.revs = [...n.revs.slice(0, n.cur + 1), e.out.ok]; n.cur += 1; st.state = "完成，未套用词表"; st.to = n.cur;
      return n;
    }
    case "apply": {
      const c = n.candidates.find((x) => x.id === e.id);
      if (!c) return n;
      if (c.rev !== n.cur) { n.notice = "结果已变化，旧的选区不再适用，请重新选择"; return n; }
      const base = n.revs[c.rev];
      n.revs = [...n.revs.slice(0, n.cur + 1), base.slice(0, c.range[0]) + c.output + base.slice(c.range[1])]; n.cur += 1;
      n.candidates = n.candidates.filter((x) => x.id !== e.id); n.sel = null;
      const st = n.steps.find((x) => x.run === c.run); if (st) { st.state = "完成，未套用词表"; st.to = n.cur; }
      return n;
    }
    case "undo": if (n.cur > 0) { n.cur -= 1; n.sel = null; n.notice = "已撤销到上一步（只影响本窗）"; } return n;
    case "edit": n.revs = [...n.revs.slice(0, n.cur + 1), e.text]; n.cur += 1; n.sel = null; return n;
    case "cancel": { const st = n.steps.find((x) => x.run === e.run); if (st && n.pending[e.run]) { delete n.pending[e.run]; st.state = "已取消"; } return n; }
    // P48: the existing explicit-copy rule. A temporary window first asks for consent (D32
    // table): the system history, cloud clipboard and other apps may take the text; it never
    // flows back into vPaste history either way.
    case "copy":
      if (n.temporary && !e.consent) { n.askCopy = true; n.notice = null; return n; }
      n.askCopy = false; n.copied += 1; n.outbound.push({ copy: true, consent: !!e.consent });
      n.notice = n.temporary ? "已复制（临时任务：这段文字不会进入 vPaste 历史）" : "已复制当前结果（会替换系统剪贴板）";
      return n;
    case "copyCancel": n.askCopy = false; n.notice = "没有复制"; return n;
    case "close": return { ...resultWindow({ id: n.id, text: "", tools: [] }), closed: true, outbound: n.outbound, steps: [] };
  }
  return n;
}
