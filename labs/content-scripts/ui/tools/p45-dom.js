// @ts-check
// P45-05: DOM evidence for the offline personal-library entry without a browser. For every
// scenario (5- and 30-tool library) and a few presses each, the rendered markup is parsed by
// jsdom and checked (unique ids, named controls, labelled fields, no active markup, no
// network); the tab order is recorded; and a static page per scenario is written (light,
// dark, 200%) that opens offline. Usage: CS_JSDOM=… node tools/p45-dom.js <out-dir>
import { readFileSync, writeFileSync, mkdirSync, copyFileSync } from "node:fs";
import { createRequire } from "node:module";
import { scenarios } from "../preview/personal-scenarios.js";
import { networkMarkup } from "../src/net-guard.js";

const out = process.argv[2];
if (!out || !process.env.CS_JSDOM) { console.error("usage: CS_JSDOM=<jsdom> node tools/p45-dom.js <out-dir>"); process.exit(2); }
const { JSDOM } = createRequire(import.meta.url)(process.env.CS_JSDOM);
mkdirSync(out, { recursive: true });
copyFileSync(new URL("../preview/styles.css", import.meta.url), `${out}/styles.css`);
const shell = readFileSync(new URL("../preview/personal.html", import.meta.url), "utf8").replace('<script type="module" src="personal.js"></script>\n', "");
/** Presses tried on each scenario, in order (only those the view offers are pressed). */
const TRY = ["run", "view", "why", "openAll", "pick", "selectDemo", "openPart", "chOpen", "runSamples", "viewDiff", "hint", "ask", "export", "import", "preview", "askDelete", "chLayout", "newer"];
let rows = "库\t场景\t步骤\t控件数\t制表顺序（前 8）\t问题\n", problems = 0, pages = 0;
/** @param {string} html */
function check(html) {
  const d = new JSDOM(`<!DOCTYPE html><body>${html}</body>`).window.document;
  const bad = [];
  const ids = [...d.querySelectorAll("[id]")].map((e) => e.id);
  if (new Set(ids).size !== ids.length) bad.push("重复 id");
  for (const b of d.querySelectorAll("button")) if (!(b.getAttribute("aria-label") ?? b.textContent ?? "").trim()) bad.push("按钮无名称");
  for (const f of d.querySelectorAll("input, textarea, select")) {
    const id = f.getAttribute("id");
    const named = f.getAttribute("aria-label") || (id && d.querySelector(`label[for="${id}"]`)) || f.closest("label");
    if (!named) bad.push(`${f.tagName.toLowerCase()} 无标签`);
  }
  if (d.querySelectorAll("script, style, iframe, object, embed, form").length) bad.push("含主动标记");
  for (const e of d.querySelectorAll("*")) for (const a of e.getAttributeNames()) if (a.startsWith("on")) bad.push(`内联处理器 ${a}`);
  if (networkMarkup(html).length) bad.push("含网络请求标记");
  const tab = [...d.querySelectorAll("button, input, select, textarea, a[href], [tabindex]")].filter((e) => e.getAttribute("tabindex") !== "-1")
    .map((e) => (e.getAttribute("aria-label") ?? e.textContent ?? e.getAttribute("type") ?? "").trim().slice(0, 12));
  return { bad, tab, controls: tab.length };
}
for (const lib of /** @type {const} */ (["five", "thirty"])) {
  for (const sc of scenarios(lib)) {
    let st = sc.state;
    /** @type {[string, string][]} */ const steps = [["打开", sc.view(st)]];
    for (const act of TRY) {
      const html = sc.view(st);
      const m = new RegExp(`data-act="${act}"(?: data-arg="([^"]*)")?`).exec(html);
      if (!m) continue;
      try { st = sc.reduce(st, { type: "act", act, arg: m[1] ?? null }); } catch (e) { steps.push([`按 ${act} 出错`, String(e)]); problems++; continue; }
      steps.push([`按 ${act}`, sc.view(st)]);
    }
    for (const [name, html] of steps) {
      const r = check(html);
      problems += r.bad.length;
      rows += `${lib}\t${sc.id}\t${name}\t${r.controls}\t${r.tab.slice(0, 8).join(" › ")}\t${r.bad.join("；") || "无"}\n`;
    }
    const last = steps[steps.length - 1][1];
    for (const [tag, attrs] of [["light", 'data-theme="light"'], ["dark", 'data-theme="dark"'], ["zoom200", 'style="--cs-zoom: 2"']]) {
      const page = shell.replace('<html lang="zh-CN">', `<html lang="zh-CN" ${attrs}>`).replace('<p class="cs-meta" id="pp-label" role="status"></p>', `<p class="cs-meta" id="pp-label" role="status">${sc.stage} · ${sc.title}（静态快照）</p>`)
        .replace('<main id="pp-view" aria-live="polite"></main>', `<main id="pp-view" aria-live="polite">${last}</main>`);
      writeFileSync(`${out}/${lib}-${sc.id}-${tag}.html`, page);
      pages++;
    }
  }
}
writeFileSync(`${out}/DOM-CHECKS.tsv`, rows);
console.log(`pages ${pages}, problems ${problems}`);
process.exit(problems ? 1 : 0);
