// @ts-check
/**
 * Work order 40, part 2: the separate "选择脚本" host window (P3).
 *
 * Search runs over the local catalog only (name, description, input types). Scripts that
 * can handle this input on this platform come first; the rest are under "查看不可用原因"
 * and can never be launched. Every change of query, composition or dependency snapshot
 * raises the list revision and drops the row focus; Enter acts only on a row the user
 * focused in the latest revision. Choosing a script never confirms a send or high trust:
 * those stay with the host's own later steps.
 */

/**
 * @typedef {{ id: string, version: string, install: string, name: string, description: string, input: string[], platforms: string[],
 *   tier: "normal" | "high", output: string, services: string[], missing: string[], configured: boolean, source: string }} Script
 * @typedef {{ summary: string, kind: "text" | "files" | "image", origin: "selection" | "history" | "temporary" }} Input
 * @typedef {{ script: Script, usable: boolean, reasons: string[] }} Row
 * @typedef {{ input: Input, platform: string, catalog: Script[], deps: number, query: string, revision: number, composing: boolean,
 *   imeKeyUp: string | null, focused: null | { id: string, install: string, revision: number }, expanded: string | null, showUnavailable: boolean,
 *   open: boolean, launched: { id: string, version: string, install: string, revision: number, next: string, checks: string[] }[], outbound: object[] }} SelState
 */

/** @param {Input} input @param {string} platform @param {Script[]} catalog @returns {SelState} */
export function selector(input, platform, catalog) {
  return { input, platform, catalog, deps: 0, query: "", revision: 1, composing: false, imeKeyUp: null, focused: null, expanded: null,
    showUnavailable: false, open: true, launched: [], outbound: [] };
}

/** The window title carries the input summary. @param {SelState} s */
export function title(s) { return `选择脚本 · ${s.input.summary}`; }

/** @param {Script} sc @param {SelState} s */
function reasons(sc, s) {
  const r = [];
  if (!sc.platforms.includes(s.platform)) r.push("仅支持另一平台");
  if (sc.missing.length) r.push(`缺少依赖：${sc.missing.join("、")}`);
  if (!sc.configured) r.push("尚未配置");
  return r;
}

/**
 * Rows for the current query: usable first, then unavailable. Scripts that do not take this
 * kind of input are not listed at all.
 * @param {SelState} s
 * @returns {{ usable: Row[], unavailable: Row[] }}
 */
export function rows(s) {
  const q = s.query.trim().toLowerCase();
  const hit = (/** @type {Script} */ sc) => !q || [sc.name, sc.description, ...sc.input].some((t) => t.toLowerCase().includes(q));
  const all = s.catalog.filter((sc) => sc.input.includes(s.input.kind) && hit(sc)).map((sc) => {
    const r = reasons(sc, s);
    return { script: sc, usable: r.length === 0, reasons: r };
  });
  return { usable: all.filter((r) => r.usable), unavailable: all.filter((r) => !r.usable) };
}

/** What the empty list offers. Neither action carries the query or the input. @param {SelState} s */
export function emptyActions(s) {
  if (rows(s).usable.length) return [];
  const a = [];
  if (s.query.trim() && (s.catalog.some((sc) => sc.input.includes(s.input.kind)))) a.push("clearSearch");
  a.push("goLibrary", "create");
  return a;
}

/** The host's start-time lines (P3 启动前检查) for one script. @param {Script} sc @param {Input} input */
export function checks(sc, input) {
  const keep = input.origin === "selection" ? "本次运行会将选中内容保存到历史" : input.origin === "history" ? "沿用历史原文" : "仅本次使用，不保存";
  const svc = sc.services.map((x) => (x.startsWith("process.translate") ? "使用翻译服务处理文本" : x.startsWith("mail.send") ? "发送前会预览本次邮件" : x));
  const out = { replaceText: "替换原选区", copyText: "复制到剪贴板", panel: "在面板中显示结果", saveFile: "另存为…", mailReceipt: "预览本次发送" }[sc.output] ?? sc.output;
  const lines = [...svc, out, keep];
  if (sc.tier === "high") lines.unshift("此脚本可启动外部程序，运行前需要你核对并信任");
  return lines;
}

/**
 * @typedef {{ type: "type", query: string } | { type: "compositionStart" } | { type: "compositionUpdate", text: string } | { type: "compositionEnd", text: string }
 *   | { type: "deps", missing: Record<string, string[]> } | { type: "focusRow", id: string, install?: string } | { type: "key", key: string, up?: boolean, repeat?: boolean }
 *   | { type: "toggleUnavailable" } | { type: "action", name: string }} SelEvent
 */

/** @param {SelState} s @param {SelEvent} e @returns {SelState} */
export function reduce(s, e) {
  if (!s.open) return s;
  const n = { ...s, launched: [...s.launched], outbound: [...s.outbound] };
  const bump = () => { n.revision += 1; n.focused = null; n.expanded = null; };
  switch (e.type) {
    case "type": n.query = e.query; bump(); return n;
    case "compositionStart": n.composing = true; bump(); return n;
    case "compositionUpdate": n.query = e.text; bump(); return n;
    case "compositionEnd": n.composing = false; n.query = e.text; bump(); return n;
    case "deps":
      // Only the newest dependency snapshot counts.
      n.catalog = n.catalog.map((sc) => (e.missing[sc.id] ? { ...sc, missing: e.missing[sc.id] } : sc));
      n.deps += 1; bump(); return n;
    case "focusRow": {
      // Two installs may share a script id (an import of a curated script stays a separate
      // private install), so a row is the install; an id alone picks the first such row.
      const r = [...rows(n).usable, ...(n.showUnavailable ? rows(n).unavailable : [])].find((x) => x.script.id === e.id && (e.install === undefined || x.script.install === e.install));
      if (r) n.focused = { id: r.script.id, install: r.script.install, revision: n.revision };
      return n;
    }
    case "toggleUnavailable": n.showUnavailable = !n.showUnavailable; return n;
    case "action":
      if (e.name === "clearSearch") { n.query = ""; bump(); }
      // Going to the library or to authoring sends nothing: no query, no input, no file names.
      if (e.name === "goLibrary" || e.name === "create") n.outbound.push({ to: e.name });
      return n;
    case "key": return key(n, e);
  }
}

/** @param {SelState} n @param {{ key: string, up?: boolean, repeat?: boolean }} e */
function key(n, e) {
  // The input method owns Esc / commit-Enter during composition, and the matching key-up.
  if (n.composing) { if (!e.up) n.imeKeyUp = e.key; return n; }
  if (e.up) { if (n.imeKeyUp === e.key) n.imeKeyUp = null; return n; }
  if (e.repeat && n.imeKeyUp === e.key) return n;
  n.imeKeyUp = null;
  if (e.key === "Escape") {
    // Close layer by layer: details, the unavailable section, then the window.
    if (n.expanded) { n.expanded = null; return n; }
    if (n.showUnavailable) { n.showUnavailable = false; return n; }
    n.open = false; return n;
  }
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    // Up and down move through the visible rows; up from the first goes back to the search box.
    const vis = [...rows(n).usable, ...(n.showUnavailable ? rows(n).unavailable : [])].map((x) => x.script);
    const f = n.focused;
    const at = f && f.revision === n.revision ? vis.findIndex((sc) => sc.install === f.install) : -1;
    const to = e.key === "ArrowDown" ? Math.min(at + 1, vis.length - 1) : at - 1;
    n.expanded = null;
    n.focused = to >= 0 && vis[to] ? { id: vis[to].id, install: vis[to].install, revision: n.revision } : null;
    return n;
  }
  if (e.key === "ArrowRight" && n.focused) { n.expanded = n.focused.install; return n; }
  if (e.key === "Enter") {
    const f = n.focused;
    if (!f || f.revision !== n.revision) return n;
    const r = rows(n).usable.find((x) => x.script.install === f.install);
    if (!r) return n; // unavailable rows can never be launched
    const sc = r.script;
    // Lock revision, install identity and version. The next host step is never an implied yes.
    const next = sc.tier === "high" ? "trustPreview" : sc.services.some((x) => x.startsWith("mail.send")) ? "startThenPreviewEachSend" : sc.services.length ? "grantPage" : "start";
    n.launched.push({ id: sc.id, version: sc.version, install: sc.install, revision: n.revision, next, checks: checks(sc, n.input) });
    return n;
  }
  return n;
}
