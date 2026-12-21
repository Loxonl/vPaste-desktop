// @ts-check
// DOM check without a browser (2026-12-15, no Chromium in the cloud: G-40-1). Parses every
// preview scenario, and every state its keyboard sequence reaches, with jsdom, then checks
// what a real DOM would make of the markup: ids and references, accessible names, landmarks,
// roles, the element that receives focus after each redraw, and the DOM's own Tab sequence
// against the state machine's. jsdom does no layout, so nothing about pixels, colour,
// zoom or motion is checked here.
// jsdom is not a dependency of this lab (D-40-1): pass its install with CS_JSDOM.
// Usage: CS_JSDOM=/path/to/node_modules/jsdom node tools/domcheck.js [out.tsv] [pages-dir]
import { writeFileSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { createRequire } from "node:module";
import { scenarios, press, page } from "../preview/scenarios.js";

const jsdomPath = process.env.CS_JSDOM;
if (!jsdomPath) { console.error("set CS_JSDOM to a jsdom install (node_modules/jsdom)"); process.exit(2); }
const { JSDOM } = createRequire(import.meta.url)(jsdomPath);

const FOCUSABLE = "a[href], button, input, select, textarea, summary, [tabindex]";
const IDREF = ["aria-labelledby", "aria-describedby", "aria-controls", "aria-activedescendant", "aria-owns", "for"];
const SELECTABLE = new Set(["option", "tab", "row", "gridcell", "columnheader", "rowheader", "treeitem"]);

/** @param {Element} e */
function hiddenOrInert(e) {
  for (let n = /** @type {Element | null} */ (e); n; n = n.parentElement) {
    if (n.hasAttribute("hidden") || n.hasAttribute("inert") || n.getAttribute("aria-hidden") === "true") return true;
    if (n.tagName === "DETAILS" && !n.hasAttribute("open") && !(e.tagName === "SUMMARY" && e.parentElement === n) && n !== e) return true;
  }
  return false;
}
/** @param {Element} e */
function focusable(e) {
  if (!e.matches(FOCUSABLE) || hiddenOrInert(e)) return false;
  if (e.hasAttribute("disabled")) return false;
  if (e.tagName === "SUMMARY" && e.parentElement?.tagName !== "DETAILS") return false;
  return true;
}
/** @param {Element} e */
const tabbable = (e) => focusable(e) && e.getAttribute("tabindex") !== "-1";
/** @param {Document} d @param {Element} e */
function name(d, e) {
  const lb = e.getAttribute("aria-labelledby");
  if (lb) return lb.split(/\s+/).map((id) => d.getElementById(id)?.textContent ?? "").join(" ").trim();
  const al = e.getAttribute("aria-label"); if (al && al.trim()) return al.trim();
  if (e.id) { const l = d.querySelector(`label[for="${e.id}"]`); if (l?.textContent?.trim()) return l.textContent.trim(); }
  const wrap = e.closest("label"); if (wrap && e.tagName !== "BUTTON") { const t = [...wrap.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent).join("").trim(); if (t) return t; }
  if (["BUTTON", "SUMMARY", "A"].includes(e.tagName) || ["option", "tab"].includes(e.getAttribute("role") ?? "")) {
    const t = [...e.childNodes].filter((n) => !(n.nodeType === 1 && /** @type {Element} */ (n).getAttribute("aria-hidden") === "true")).map((n) => n.textContent).join("").trim();
    if (t) return t;
  }
  return e.getAttribute("title")?.trim() ?? "";
}
/** Sequential focus order as the HTML spec defines it: positive tabindex first, then document order. @param {Document} d */
function tabSequence(d, root = d.body) {
  const all = [...root.querySelectorAll(FOCUSABLE)].filter(tabbable);
  const pos = all.filter((e) => Number(e.getAttribute("tabindex")) > 0).sort((a, b) => Number(a.getAttribute("tabindex")) - Number(b.getAttribute("tabindex")));
  return [...pos, ...all.filter((e) => !(Number(e.getAttribute("tabindex")) > 0))];
}

/**
 * Check one rendered state. Returns a list of problems, each [rule, detail].
 * @param {string} html @param {{ keyboard: boolean, controls?: string[] | null }} o
 */
export function check(html, o) {
  const d = new JSDOM(html).window.document;
  /** @type {[string, string][]} */ const out = [];
  const ids = new Map(); for (const e of d.querySelectorAll("[id]")) ids.set(e.id, (ids.get(e.id) ?? 0) + 1);
  for (const [id, n] of ids) if (n > 1) out.push(["id-unique", id]);
  for (const a of IDREF) for (const e of d.querySelectorAll(`[${a}]`)) for (const id of (e.getAttribute(a) ?? "").split(/\s+/).filter(Boolean)) if (!ids.has(id)) out.push(["idref", `${a}=${id}`]);
  for (const e of d.querySelectorAll(FOCUSABLE)) if (focusable(e) && !name(d, e) && e.tagName !== "PRE") out.push(["name", e.outerHTML.slice(0, 80)]);
  for (const e of d.querySelectorAll("pre[tabindex]")) if (!name(d, e)) out.push(["name", "pre[tabindex] 无名称"]);
  for (const e of d.querySelectorAll('[role="dialog"], [role="alertdialog"], [role="listbox"], [role="tablist"], [role="tabpanel"], section[aria-label], [role="searchbox"]')) if (!name(d, e)) out.push(["name", `${e.tagName.toLowerCase()} role=${e.getAttribute("role") ?? ""}`]);
  for (const m of d.querySelectorAll("main")) if (m.parentElement?.closest("main")) out.push(["landmark", "main 嵌套在 main 里"]);
  for (const e of d.querySelectorAll('[role="option"]')) if (!e.closest('[role="listbox"]')) out.push(["role", `option 不在 listbox 里：${e.id}`]);
  for (const e of d.querySelectorAll('[role="tab"]')) if (!e.closest('[role="tablist"]')) out.push(["role", `tab 不在 tablist 里：${e.id}`]);
  for (const e of d.querySelectorAll("[aria-selected]")) if (!SELECTABLE.has(e.getAttribute("role") ?? "")) out.push(["role", `aria-selected 用在 ${e.getAttribute("role") ?? e.tagName.toLowerCase()} 上`]);
  for (const e of d.querySelectorAll("button, a[href], input, select, textarea")) if (e.parentElement?.closest("button, a[href]")) out.push(["nesting", "交互元素嵌套在按钮或链接里"]);
  for (const l of d.querySelectorAll("label")) if (l.querySelectorAll("input, select, textarea, button").length > 1) out.push(["nesting", "一个 label 里有多个控件"]);
  // What preview.js (and a native host following it) focuses after each redraw.
  const marks = [...d.querySelectorAll("[autofocus], [data-focused='true']")];
  const uniq = [...new Set(marks)];
  if (uniq.length > 1) out.push(["focus", `重绘后有 ${uniq.length} 个焦点标记：${uniq.map((e) => e.id || e.tagName.toLowerCase()).join(",")}`]);
  const target = uniq[0];
  if (target && !focusable(target)) out.push(["focus", `焦点标记在不可聚焦元素上：${target.id || target.tagName.toLowerCase()}`]);
  if (o.keyboard && !target && !d.querySelector('[aria-activedescendant]')) out.push(["focus", "能接键盘的场景重绘后没有焦点落点，按键到不了状态机"]);
  for (const lb of d.querySelectorAll('[role="listbox"]')) {
    const sel = lb.querySelector('[role="option"][aria-selected="true"]');
    const owner = d.querySelector(`[aria-activedescendant][aria-controls~="${lb.id}"]`) ?? (lb.hasAttribute("aria-activedescendant") ? lb : null);
    if (o.keyboard && sel && !tabbable(sel) && !owner) out.push(["focus", `listbox“${name(d, lb)}”的当前项既不可聚焦也没有 aria-activedescendant 指向`]);
  }
  // The DOM's Tab sequence inside the stage against the state machine's order.
  if (o.controls) {
    // Controls render as act-<id> buttons, act-copy-<n> result buttons or crop-<id> boxes.
    const key = (/** @type {Element} */ e) => e.id.replace(/^(act|crop)-/, "");
    const want = o.controls;
    const seq = tabSequence(d).map(key).filter((k) => want.includes(k));
    if (seq.join("|") !== want.join("|")) out.push(["taborder", `DOM：${seq.join("→")}；状态机：${want.join("→")}`]);
  }
  return out;
}

/** @param {any} s */
const controlsOf = (s) => (s && Array.isArray(s.controls) && s.open !== false && !s.decision
  ? s.controls.filter((/** @type {any} */ c) => !c.disabled).map((/** @type {any} */ c, /** @type {number} */ i) => c.id) : null);
const SEQ = /** @type {[string, boolean][]} */ ([["Tab", false], ["Tab", false], ["Tab", true], ["ArrowDown", false], ["ArrowDown", false], ["Enter", false], ["Escape", false]]);

export function run() {
  /** @type {string[]} */ const rows = ["场景\t步骤\t按键\t规则\t说明"];
  let states = 0;
  for (const sc of scenarios()) {
    const keyboard = !!sc.toEvent("Tab", false) || !!sc.toEvent("ArrowRight", false);
    const visit = (/** @type {any} */ cur, /** @type {number} */ i, /** @type {string} */ k) => {
      states++;
      const open = cur.state && cur.state.open === false;
      for (const [rule, detail] of check(page(cur), { keyboard: keyboard && !open, controls: controlsOf(cur.state) })) rows.push(`${sc.id}\t${i}\t${k}\t${rule}\t${detail.replace(/\s+/g, " ")}`);
    };
    let cur = sc; visit(cur, 0, "（打开）");
    if (keyboard) (sc.keys ?? SEQ).forEach(([k, sh], i) => { cur = press(cur, k, sh); visit(cur, i + 1, `${sh ? "Shift+" : ""}${k}`); });
  }
  return { rows, states };
}

/** Static pages written by tools/snapshot.js (44-*, 52-*, 61-*) or tools/samples.js (view.display.html). @param {string} dir */
export function pages(dir) {
  /** @type {string[]} */ const rows = [];
  const files = readdirSync(dir).filter((f) => /^((44|52|61)-.*|[a-z-]+\.(light|dark)-[0-9a-z-]+)\.html$/.test(f)).sort();
  for (const f of files) for (const [rule, detail] of check(readFileSync(join(dir, f), "utf8"), { keyboard: false })) rows.push(`${f}\t-\t-\t${rule}\t${detail.replace(/\s+/g, " ")}`);
  return { rows, files: files.length };
}

const { rows, states } = run();
const dir = process.argv[3];
const p = dir ? pages(dir) : { rows: [], files: 0 };
writeFileSync(process.argv[2] ?? "/dev/stdout", [...rows, ...p.rows].join("\n") + "\n");
console.error(`states ${states} pages ${p.files} problems ${rows.length - 1 + p.rows.length}`);
