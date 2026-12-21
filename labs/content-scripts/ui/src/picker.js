// @ts-check
/**
 * P33 (研究 02) and P34 (研究 03): the selector with the personal library on. It is a separate
 * state machine so the existing selector (selector.js) stays byte-for-byte the same while the
 * experiment is off (P31-06).
 *
 * - Rows are scripts (keyed by install identity) and their presets ("preset:<id>"). A pin, an
 *   alias or a manual position only changes where a row appears and how it is found; it never
 *   makes a disabled, withdrawn, unavailable or "需要检查" row runnable (P33-02).
 * - Search tiers (P33-03): exact alias, exact name, prefix, substring, then description and
 *   input types. Within a tier: pinned, then manual order, then the catalog's order. An alias
 *   two rows share shows both; Enter never picks for the user.
 * - Reordering (P33-04) works by keyboard (Alt+↑/↓, Alt+Home/End) and by pointer (drop at an
 *   index); every change carries the order revision it was made on, and a window whose
 *   revision is stale reloads the latest order instead of overwriting it.
 * - Focus and input method rules are the selector's (D06/D08, P33-05): composition owns its
 *   keys, a row is acted on only in the revision it was focused in, and focus follows a row's
 *   key, never its index, so a reorder or a refresh can never make Enter hit another row.
 */
import { checks, title } from "./selector.js";
import { applicability } from "./applicable.js";

/**
 * @typedef {import("./selector.js").Script & { disabled?: string, update?: string }} Script
 * @typedef {{ id: number, install: string, name: string, state: "ok" | "check", reasons?: string[] }} PresetRef
 * @typedef {{ key: string, script: Script, preset: PresetRef | null, name: string, alias: string | null, pinned: boolean, usable: boolean, reasons: string[], tier: number, why: string | null }} PRow
 * @typedef {{ rev: number, order: string[], pins: string[], aliases: Record<string, string> }} OrderData
 */

/** P33-04: the host's order store (stand-in for cs-personal order.rs, same compare-and-set rule). */
export function orderHost(/** @type {Partial<OrderData>} */ d = {}) {
  /** @type {OrderData} */ const data = { rev: d.rev ?? 0, order: [...(d.order ?? [])], pins: [...(d.pins ?? [])], aliases: { ...(d.aliases ?? {}) } };
  return {
    read: () => ({ rev: data.rev, order: [...data.order], pins: [...data.pins], aliases: { ...data.aliases } }),
    /** @param {number} expect @param {OrderData} next @returns {boolean} */
    write(expect, next) {
      if (expect !== data.rev) return false;
      data.order = [...next.order]; data.pins = [...next.pins]; data.aliases = { ...next.aliases }; data.rev += 1;
      return true;
    },
  };
}

export const ALIAS_MAX = 20;

/**
 * @param {import("./selector.js").Input} input @param {string} platform @param {Script[]} catalog
 * @param {{ presets?: PresetRef[], order?: OrderData, recommend?: boolean, features?: any }} [p]
 */
export function picker(input, platform, catalog, p = {}) {
  const o = p.order ?? { rev: 0, order: [], pins: [], aliases: {} };
  return { input, platform, catalog, deps: 0, query: "", revision: 1, composing: false, imeKeyUp: /** @type {string | null} */ (null),
    /** @type {null | { key: string, revision: number }} */ focused: null, expanded: /** @type {string | null} */ (null), showUnavailable: false, open: true,
    /** @type {any[]} */ launched: [], /** @type {any[]} */ outbound: [], presets: p.presets ?? [],
    order: o, /** @type {string | null} */ notice: null, /** @type {{ expect: number, next: OrderData }[]} */ pending: [],
    recommend: p.recommend ?? false, features: p.features ?? null, why: false, /** @type {string | null} */ ignoreRecommend: null, editingAlias: /** @type {string | null} */ (null) };
}
/** @typedef {ReturnType<typeof picker>} PickerState */

/** The applicability judgement (applicable.js, P38) minus the type check, which decides
 * whether a script is listed at all. @param {Script} sc @param {PickerState} s */
function reasons(sc, s) { return applicability(sc, s.input, s.platform).filter((x) => x.code !== "type").map((x) => x.text); }

/** All entries for this input, before search. @param {PickerState} s @returns {PRow[]} */
export function entries(s) {
  /** @type {PRow[]} */ const out = [];
  for (const sc of s.catalog) {
    if (!sc.input.includes(s.input.kind)) continue;
    const r = reasons(sc, s);
    const mk = (/** @type {string} */ key, /** @type {PresetRef | null} */ pr) => {
      const rr = pr && pr.state !== "ok" ? [...r, "常用动作需要检查"] : r;
      out.push({ key, script: sc, preset: pr, name: pr ? pr.name : sc.name, alias: s.order.aliases[key] ?? null, pinned: s.order.pins.includes(key),
        usable: rr.length === 0, reasons: rr, tier: 9, why: null });
    };
    mk(sc.install, null);
    for (const pr of s.presets.filter((x) => x.install === sc.install)) mk(`preset:${pr.id}`, pr);
  }
  return out;
}

/** P33-03: the tier a row matches the query in (lower first); -1 for no match. @param {PRow} r @param {string} q */
export function tier(r, q) {
  if (!q) return 5;
  const a = (r.alias ?? "").toLowerCase(), n = r.name.toLowerCase(), base = r.script.name.toLowerCase();
  if (a && a === q) return 0;
  if (n === q) return 1;
  // A preset of a script whose name matches exactly comes right after the scripts themselves.
  if ((r.preset && base === q) || (a && a.startsWith(q)) || n.startsWith(q)) return 2;
  if ((a && a.includes(q)) || n.includes(q) || base.includes(q)) return 3;
  if ([r.script.description, ...r.script.input].some((t) => t.toLowerCase().includes(q))) return 4;
  return -1;
}

/** @param {PickerState} s @param {PRow[]} rows */
function arrange(s, rows) {
  const pos = (/** @type {string} */ k) => { const i = s.order.order.indexOf(k); return i < 0 ? Number.MAX_SAFE_INTEGER : i; };
  const cat = (/** @type {PRow} */ r) => s.catalog.indexOf(r.script) * 100 + (r.preset ? 1 + s.presets.indexOf(r.preset) : 0);
  return rows.sort((x, y) => x.tier - y.tier || Number(y.pinned) - Number(x.pinned) || pos(x.key) - pos(y.key) || cat(x) - cat(y));
}

/** Rows for the current query: usable first (in display order), then unavailable. @param {PickerState} s */
export function rows(s) {
  const q = s.query.trim().toLowerCase();
  const all = entries(s).map((r) => ({ ...r, tier: tier(r, q) })).filter((r) => r.tier >= 0);
  // P34 (研究 03) hook: without a query, recommended rows sit between pinned and the rest.
  const ranked = s.recommend && !q && s.ignoreRecommend !== s.input.summary && s.features ? recommendTiers(s, all) : all;
  const sorted = arrange(s, ranked);
  return { usable: sorted.filter((r) => r.usable), unavailable: sorted.filter((r) => !r.usable) };
}

/** Set by recommend.js (P34) so this module has no dependency on it. @type {(s: PickerState, rows: PRow[]) => PRow[]} */
let recommendTiers = (_s, rs) => rs;
/** @param {(s: PickerState, rows: PRow[]) => PRow[]} f */
export function useRecommender(f) { recommendTiers = f; }

/** Rows that share the query as an alias (shown together, never picked for the user). @param {PickerState} s */
export function aliasConflict(s) {
  const q = s.query.trim().toLowerCase();
  if (!q) return [];
  const hits = entries(s).filter((r) => (r.alias ?? "").toLowerCase() === q);
  return hits.length > 1 ? hits.map((r) => r.key) : [];
}

/** The order the user sees without a query, as keys (what a move rearranges). @param {PickerState} s */
function visibleOrder(s) { return arrange(s, entries(s).map((r) => ({ ...r, tier: 5 }))).map((r) => r.key); }

/**
 * @typedef {{ type: "type", query: string } | { type: "compositionStart" } | { type: "compositionUpdate", text: string } | { type: "compositionEnd", text: string }
 *   | { type: "deps", missing: Record<string, string[]> } | { type: "focusRow", key: string } | { type: "key", key: string, up?: boolean, repeat?: boolean, alt?: boolean }
 *   | { type: "toggleUnavailable" } | { type: "pin", key: string, on: boolean } | { type: "alias", key: string, alias: string | null }
 *   | { type: "drop", key: string, index: number } | { type: "hostOrder", data: OrderData } | { type: "hostRefused", data: OrderData } | { type: "hostAccepted", data: OrderData }
 *   | { type: "ignoreRecommend" } | { type: "features", data: any } | { type: "why" } | { type: "diag", name: string, arg?: string } | { type: "action", name: string }} PickerEvent
 */

/** A personal change: applied locally and queued for the host with the revision it was made on. @param {PickerState} n @param {OrderData} next @param {string} note */
function change(n, next, note) {
  n.pending.push({ expect: n.order.rev, next });
  n.order = { ...next, rev: n.order.rev };
  n.notice = note;
  const keep = n.focused?.key ?? null;
  n.revision += 1;
  // Focus follows the row's key into the new revision (a moved row stays the focused row).
  n.focused = keep ? { key: keep, revision: n.revision } : null;
}

/** @param {PickerState} s @param {PickerEvent} e @returns {PickerState} */
export function reduce(s, e) {
  if (!s.open) return s;
  const n = { ...s, launched: [...s.launched], outbound: [...s.outbound], pending: [...s.pending], notice: null };
  const bump = () => { n.revision += 1; n.focused = null; n.expanded = null; };
  switch (e.type) {
    case "type": n.query = e.query; bump(); return n;
    case "compositionStart": n.composing = true; bump(); return n;
    case "compositionUpdate": n.query = e.text; bump(); return n;
    case "compositionEnd": n.composing = false; n.query = e.text; bump(); return n;
    case "deps": n.catalog = n.catalog.map((sc) => (e.missing[sc.id] ? { ...sc, missing: e.missing[sc.id] } : sc)); n.deps += 1; bump(); return n;
    case "focusRow": {
      const { usable, unavailable } = rows(n);
      if ([...usable, ...(n.showUnavailable ? unavailable : [])].some((r) => r.key === e.key)) n.focused = { key: e.key, revision: n.revision };
      return n;
    }
    case "toggleUnavailable": n.showUnavailable = !n.showUnavailable; return n;
    case "why": n.why = !n.why; return n;
    case "diag":
      // P38-04: each action only opens something; nothing runs and no new selection is read.
      if (e.name === "clearSearch") { n.query = ""; bump(); }
      else if (e.name === "showAll") { n.showUnavailable = true; n.ignoreRecommend = n.input.summary; n.query = ""; bump(); }
      else if (e.name === "goConfig") n.outbound.push({ to: "settings", install: e.arg });
      else if (e.name === "recheck") n.outbound.push({ recheck: true });
      else if (e.name === "reselect") { n.outbound.push({ to: "source" }); n.open = false; }
      return n;
    case "features":
      // P34-05: a late result never moves rows under a user who already focused one.
      n.features = e.data;
      if (n.focused) n.ignoreRecommend = n.input.summary; else bump();
      return n;
    case "ignoreRecommend": n.ignoreRecommend = n.input.summary; bump(); n.notice = "本次不按推荐排序；搜索和原有输入不变"; return n;
    case "pin": {
      const pins = n.order.pins.filter((k) => k !== e.key);
      if (e.on) pins.push(e.key);
      change(n, { ...n.order, pins }, e.on ? "已固定" : "已取消固定");
      return n;
    }
    case "alias": {
      const a = e.alias === null ? "" : e.alias.trim();
      if ([...a].length > ALIAS_MAX) { n.notice = `别名最多 ${ALIAS_MAX} 个字`; return n; }
      const aliases = { ...n.order.aliases };
      if (a) aliases[e.key] = a; else delete aliases[e.key];
      const shared = a ? Object.entries(aliases).filter(([k, v]) => k !== e.key && v.toLowerCase() === a.toLowerCase()).length : 0;
      change(n, { ...n.order, aliases }, a ? (shared ? `已设别名“${a}”；另有 ${shared} 项用同一别名，搜索时会一起列出` : `已设别名“${a}”（只用于搜索，真实名称和来源照常显示）`) : "已去掉别名");
      return n;
    }
    case "drop": return move(n, e.key, e.index);
    case "hostAccepted": n.pending = n.pending.slice(1); n.order = { ...n.order, rev: e.data.rev }; return n;
    case "hostRefused":
    case "hostOrder":
      // Another window saved first: read the latest order and drop what was queued here.
      n.order = { ...e.data };
      n.pending = [];
      if (e.type === "hostRefused") n.notice = "顺序已在别处修改，已重新读取最新顺序；你刚才的调整没有覆盖它";
      { const keep = n.focused?.key ?? null; n.revision += 1; n.focused = keep ? { key: keep, revision: n.revision } : null; }
      return n;
    case "action":
      if (e.name === "clearSearch") { n.query = ""; bump(); }
      if (e.name === "goLibrary" || e.name === "create") n.outbound.push({ to: e.name });
      return n;
    case "key": return key(n, e);
  }
  return n;
}

/** @param {PickerState} n @param {string} k @param {number} to */
function move(n, k, to) {
  const ord = visibleOrder(n);
  const from = ord.indexOf(k);
  if (from < 0) return n;
  const at = Math.max(0, Math.min(ord.length - 1, to));
  if (at === from) { n.notice = at === 0 ? "已在最前" : at === ord.length - 1 ? "已在最后" : "位置未变"; return n; }
  ord.splice(from, 1);
  ord.splice(at, 0, k);
  change(n, { ...n.order, order: ord }, `已移到第 ${at + 1} 位（共 ${ord.length} 项）`);
  return n;
}

/** @param {PickerState} n @param {{ key: string, up?: boolean, repeat?: boolean, alt?: boolean }} e */
function key(n, e) {
  if (n.composing) { if (!e.up) n.imeKeyUp = e.key; return n; }
  if (e.up) { if (n.imeKeyUp === e.key) n.imeKeyUp = null; return n; }
  if (e.repeat && n.imeKeyUp === e.key) return n;
  n.imeKeyUp = null;
  const { usable, unavailable } = rows(n);
  const vis = [...usable, ...(n.showUnavailable ? unavailable : [])];
  const f = n.focused && n.focused.revision === n.revision ? n.focused : null;
  if (e.alt && f && ["ArrowUp", "ArrowDown", "Home", "End"].includes(e.key)) {
    if (n.query.trim()) { n.notice = "清除搜索后才能调整顺序"; return n; }
    const at = visibleOrder(n).indexOf(f.key);
    const to = e.key === "ArrowUp" ? at - 1 : e.key === "ArrowDown" ? at + 1 : e.key === "Home" ? 0 : Number.MAX_SAFE_INTEGER;
    return move(n, f.key, to);
  }
  if (e.key === "Escape") {
    if (n.expanded) { n.expanded = null; return n; }
    if (n.showUnavailable) { n.showUnavailable = false; return n; }
    n.open = false; return n;
  }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const at = f ? vis.findIndex((r) => r.key === f.key) : -1;
    const to = e.key === "ArrowDown" ? Math.min(at + 1, vis.length - 1) : at - 1;
    n.expanded = null;
    n.focused = to >= 0 && vis[to] ? { key: vis[to].key, revision: n.revision } : null;
    return n;
  }
  if (e.key === "ArrowRight" && f) { n.expanded = f.key; return n; }
  if (e.key === "Enter") {
    if (!f) return n;
    const r = usable.find((x) => x.key === f.key);
    if (!r) return n; // a pin, an alias or a recommendation never makes a row runnable
    const sc = r.script;
    const next = sc.tier === "high" ? "trustPreview" : sc.services.some((x) => x.startsWith("mail.send")) ? "startThenPreviewEachSend" : sc.services.length ? "grantPage" : "start";
    n.launched.push({ id: sc.id, version: sc.version, install: sc.install, preset: r.preset?.id ?? null, revision: n.revision, next, checks: checks(sc, n.input) });
    return n;
  }
  return n;
}

export { title };

/** Send what is queued to the host, one change at a time, and apply its answer. @param {PickerState} s @param {ReturnType<typeof orderHost>} host */
export function sync(s, host) {
  let n = s;
  while (n.pending.length) {
    const p = n.pending[0];
    n = host.write(p.expect, p.next) ? reduce(n, { type: "hostAccepted", data: host.read() }) : reduce(n, { type: "hostRefused", data: host.read() });
  }
  return n;
}
