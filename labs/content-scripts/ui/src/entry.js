// @ts-check
/**
 * Work order 40, part 1: the main window's top entry and its keyboard ownership (P1, P2, P5).
 *
 * Pure functions over plain objects. The platform probe reports facts; nothing here reads
 * content, and the summary carries only kind and count. The main window keeps its own
 * history behaviour: the entry never moves focus by itself, Enter on a history card always
 * pastes that card through the original path, and a right-click binds exactly the card that
 * was clicked, however the list changes afterwards.
 */

/**
 * @typedef {{ status: "valid" | "empty" | "drift" | "unknown" | "expired", kind?: "text" | "files" | "image", count?: number }} ReadFact
 * @typedef {{ userInvoked: boolean, source: "safe" | "password" | "protected" | "unknown", paused?: boolean, excluded?: boolean,
 *   read?: ReadFact, screenshot?: { sameEpoch: boolean, fresh: boolean, attributable: boolean } }} ProbeFacts
 * @typedef {{ show: "none", why: string } | { show: "tempOnly" } | { show: "selection" | "screenshot", kind: "text" | "files" | "image", count: number }} Candidate
 */

/**
 * P2: what the top of the main window may show for one user-initiated show.
 * @param {ProbeFacts} f
 * @returns {Candidate}
 */
export function candidate(f) {
  if (!f.userInvoked) return { show: "none", why: "notInvoked" };
  if (f.source !== "safe") return { show: "none", why: f.source };
  // Paused or excluded: only the "use once" hint, without reading anything.
  if (f.paused || f.excluded) return { show: "tempOnly" };
  const r = f.read ?? { status: "unknown" };
  if (r.status === "valid" && r.kind && (r.count ?? 0) > 0) return { show: "selection", kind: r.kind, count: /** @type {number} */ (r.count) };
  if (r.status === "empty") {
    const s = f.screenshot;
    // A screenshot fills in only when attributable, same clipboard epoch and fresh.
    if (s && s.sameEpoch && s.fresh && s.attributable) return { show: "screenshot", kind: "image", count: 1 };
    return { show: "none", why: "empty" };
  }
  // Drift, unknown, expired, refused or timed out are never read as "empty".
  return { show: "none", why: r.status };
}

/**
 * The safe short summary: type and count only, never content, file names or paths.
 * @param {Candidate} c
 */
export function summary(c) {
  switch (c.show) {
    case "none": return "";
    case "tempOnly": return "外部选区 · 暂停中，可仅本次使用";
    case "screenshot": return "刚刚截图";
    case "selection":
      if (c.kind === "text") return `已选中文本 · ${c.count} 字`;
      if (c.kind === "files") return `已选中文件 · ${c.count} 项`;
      return "已选中图片";
  }
}

/**
 * @typedef {{ id: string, label: string }} Card
 * @typedef {{ region: "history", index: number } | { region: "entry", back: number } | { region: "search" } | { region: "none" }} Focus
 * @typedef {{
 *   cards: Card[], quickSelect: boolean, f6Bound: boolean, focus: Focus, candidate: Candidate, entryStale: boolean,
 *   composing: boolean, popup: null | "menu" | "preview" | "dialog", menu: null | { cardId: string },
 *   selector: null | { origin: "selection" | "history", cardId?: string, opens: number },
 *   pasted: string[], passthrough: string[], searchEnters: number, notice: string
 * }} MainState
 */

/** @param {Card[]} cards @param {Partial<MainState>} [over] @returns {MainState} */
export function mainWindow(cards, over = {}) {
  return { cards, quickSelect: true, f6Bound: false, focus: { region: "history", index: 0 }, candidate: { show: "none", why: "notInvoked" },
    entryStale: false, composing: false, popup: null, menu: null, selector: null, pasted: [], passthrough: [], searchEnters: 0, notice: "", ...over };
}

const MENU_ORIGINAL = ["copy", "pastePlain", "tags", "delete"];
/** The history card menu: the original items stay, one entry is added. */
export const MENU_ITEMS = [...MENU_ORIGINAL, "runScript"];

/**
 * @typedef {{ type: "key", key: string, shift?: boolean } | { type: "candidate", c: Candidate } | { type: "candidateGone" }
 *   | { type: "focusSearch" } | { type: "compositionStart" } | { type: "compositionEnd" } | { type: "focusEntryAction" }
 *   | { type: "clickEntry", stillValid: boolean } | { type: "contextMenu", cardId: string } | { type: "menuSelect", item: string, stillValid?: boolean }
 *   | { type: "refresh", cards: Card[] } | { type: "closeSelector" }} MainEvent
 */

/**
 * @param {MainState} s
 * @param {MainEvent} e
 * @returns {MainState}
 */
export function reduce(s, e) {
  const n = { ...s, pasted: [...s.pasted], passthrough: [...s.passthrough] };
  const visible = n.candidate.show !== "none";
  switch (e.type) {
    case "candidate":
      // A late or early summary never takes focus.
      n.candidate = e.c; n.entryStale = false; return n;
    case "candidateGone":
      n.candidate = { show: "none", why: "gone" };
      if (n.focus.region === "entry") n.entryStale = true;
      return n;
    case "focusSearch": n.focus = { region: "search" }; return n;
    case "compositionStart": n.composing = true; return n;
    case "compositionEnd": n.composing = false; return n;
    case "focusEntryAction":
      // The menu / screen-reader action "聚焦选区卡片": unavailable without a candidate.
      if (visible && n.focus.region === "history") n.focus = { region: "entry", back: n.focus.index };
      return n;
    case "clickEntry": return openFromEntry(n, e.stillValid);
    case "contextMenu":
      // Binds exactly the card under the pointer, by identity, not by list position.
      n.menu = { cardId: e.cardId }; n.popup = "menu"; return n;
    case "menuSelect": {
      const m = n.menu; n.menu = null; n.popup = null;
      if (!m) return n;
      if (e.item === "runScript") {
        if (e.stillValid === false) { n.notice = "这张卡片已失效，请重新选择"; return n; }
        n.selector = { origin: "history", cardId: m.cardId, opens: (s.selector?.opens ?? 0) + 1 };
      }
      return n;
    }
    case "refresh": {
      // Keep focus on the same card by identity; the bound menu card is untouched.
      if (n.focus.region === "history") {
        const id = s.cards[s.focus.region === "history" ? s.focus.index : 0]?.id;
        const i = e.cards.findIndex((c) => c.id === id);
        n.focus = { region: "history", index: i >= 0 ? i : 0 };
      }
      n.cards = e.cards; return n;
    }
    case "closeSelector": {
      n.selector = null; return n;
    }
    case "key": return key(n, e.key, !!e.shift);
  }
}

/** @param {MainState} n @param {boolean} stillValid */
function openFromEntry(n, stillValid) {
  if (n.candidate.show === "none") return n;
  if (!stillValid) { n.notice = "选区已变化，请回到原应用重新选择"; return n; }
  if (n.selector) return n; // only once
  n.selector = { origin: "selection", opens: 1 };
  return n;
}

/** @param {MainState} n @param {string} k @param {boolean} shift */
function key(n, k, shift) {
  const f = n.focus;
  // The input method consumes Esc and Enter while composing; nothing passes through.
  if (n.composing) return n;
  if (f.region === "entry") {
    if (n.entryStale) { n.focus = { region: "none" }; n.entryStale = false; return n; } // cleared, key not passed on
    if (k === "Enter" || k === " ") return openFromEntry(n, true);
    if (k === "Escape") { n.focus = { region: "history", index: f.back }; return n; }
    return n;
  }
  if (f.region === "search") {
    if (k === "Enter") n.searchEnters += 1; // original search dispatch
    return n;
  }
  if (f.region !== "history") return n;
  if (n.popup) { n.passthrough.push(k); return n; } // menus, preview and dialogs keep their own keys
  if (k === "F6") {
    if (n.f6Bound) { n.passthrough.push(k); return n; }
    if (n.candidate.show !== "none") n.focus = { region: "entry", back: f.index };
    return n;
  }
  if (!n.quickSelect) { n.passthrough.push(shift ? `Shift+${k}` : k); return n; }
  if (k === "Tab") {
    const i = Math.min(Math.max(f.index + (shift ? -1 : 1), 0), n.cards.length - 1);
    n.focus = { region: "history", index: i };
    return n;
  }
  if (k === "Enter") { const c = n.cards[f.index]; if (c) n.pasted.push(c.id); return n; }
  if (k === " ") { n.popup = "preview"; return n; }
  return n;
}
