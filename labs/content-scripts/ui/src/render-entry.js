// @ts-check
/**
 * HTML for the main window strip and the selector window. Accessible names carry the kind
 * and count only; no full text is ever exposed for a screen reader to announce. Without a
 * candidate nothing is drawn at all: no empty card and no invisible hit area.
 */
import { esc, el } from "./html.js";
import { summary } from "./entry.js";
import { rows, title, emptyActions, checks } from "./selector.js";

/** @param {import("./entry.js").MainState} s */
export function renderEntry(s) {
  if (s.candidate.show === "none") return "";
  const text = summary(s.candidate);
  const focused = s.focus.region === "entry";
  return el("button", {
    id: "cs-entry", type: "button", class: `cs-entry${focused ? " is-focused" : ""}`,
    "aria-label": `选区卡片：${text}`, "aria-describedby": "cs-entry-hint", "data-kind": s.candidate.show, "data-focused": focused ? "true" : null,
  }, `${esc(text)}<span aria-hidden="true"> ›</span>`) + el("span", { id: "cs-entry-hint", class: "cs-visually-hidden" }, "按 Enter 或空格选择脚本，Esc 回到历史卡片");
}

/** @param {import("./entry.js").MainState} s */
export function renderMain(s) {
  const cards = s.cards.map((c, i) => el("li", {
    role: "option", id: `card-${c.id}`, "aria-selected": s.focus.region === "history" && s.focus.index === i ? "true" : "false",
    class: "cs-card",
  }, esc(c.label))).join("");
  const notice = s.notice ? el("p", { role: "status", class: "cs-notice" }, esc(s.notice)) : "";
  // The list itself holds keyboard focus and points at the current card, so keys reach the
  // host's reducer and a screen reader hears which card is current.
  const onList = s.focus.region === "history";
  const current = onList ? s.cards[/** @type {{ index: number }} */ (s.focus).index] : undefined;
  return el("div", { class: "cs-main" }, renderEntry(s) + notice + el("ul", { role: "listbox", "aria-label": "历史", class: "cs-history", id: "cs-history",
    tabindex: onList ? 0 : -1, "aria-activedescendant": current ? `card-${current.id}` : null, "data-focused": onList ? "true" : null }, cards));
}

/** @param {import("./selector.js").SelState} s */
export function renderSelector(s) {
  if (!s.open) return "";
  const { usable, unavailable } = rows(s);
  const all = [...usable, ...unavailable];
  // Two installs can share a script id; the DOM id must still name one row.
  const rid = (/** @type {import("./selector.js").Script} */ sc) => (all.filter((r) => r.script.id === sc.id).length > 1 ? `row-${sc.id}--${sc.install}` : `row-${sc.id}`);
  const focusedRow = s.focused && s.focused.revision === s.revision ? all.find((r) => r.script.install === s.focused?.install) : undefined;
  const row = (/** @type {import("./selector.js").Row} */ r) => {
    const sc = r.script;
    const focused = focusedRow?.script === sc;
    const meta = [sc.source, sc.platforms.join(" / "), sc.tier === "high" ? "高权限" : "普通", ...checks(sc, s.input).slice(-2)].join(" · ");
    const detail = s.expanded === sc.install ? el("div", { class: "cs-detail" }, checks(sc, s.input).map((c) => el("p", {}, esc(c))).join("")) : "";
    const why = r.usable ? "" : el("p", { class: "cs-why" }, esc(r.reasons.join("；")));
    return el("li", { role: "option", id: rid(sc), "aria-selected": focused ? "true" : "false", "aria-disabled": r.usable ? null : "true", class: "cs-row" },
      el("span", { class: "cs-name" }, esc(sc.name)) + el("span", { class: "cs-meta" }, esc(meta)) + why + detail);
  };
  const empty = emptyActions(s).map((a) => el("button", { type: "button", "data-action": a }, { clearSearch: "清除搜索", goLibrary: "去精选库", create: "自己创建" }[a] ?? a)).join("");
  const more = unavailable.length
    ? el("details", { open: s.showUnavailable }, el("summary", {}, `查看不可用原因（${unavailable.length}）`) + el("ul", { role: "listbox", "aria-label": "不可用", id: "cs-unavailable" }, unavailable.map(row).join("")))
    : "";
  return el("section", { role: "dialog", "aria-modal": "true", "aria-label": title(s), class: "cs-selector", "data-revision": s.revision },
    el("h1", {}, esc(title(s)))
    + el("input", { type: "search", role: "searchbox", "aria-label": "搜索本机脚本", value: s.query, "data-focused": "true",
      "aria-controls": [usable.length ? "cs-usable" : "", unavailable.length ? "cs-unavailable" : ""].filter(Boolean).join(" ") || null,
      "aria-activedescendant": focusedRow ? rid(focusedRow.script) : null })
    + (usable.length ? el("ul", { role: "listbox", "aria-label": "可用脚本", id: "cs-usable" }, usable.map(row).join("")) : el("div", { class: "cs-empty" }, el("p", {}, "没有能处理这项输入的脚本") + empty))
    + more);
}
