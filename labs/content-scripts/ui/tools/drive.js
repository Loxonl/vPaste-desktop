// @ts-check
// P11-05: drive the real preview page (index.html + preview.js) in jsdom, with no browser.
// It loads the page's markup, gives preview.js a jsdom document, then sends the clicks and
// keys a person would, and reads back what the page shows: the stage, the focused element,
// the event log and the state trace. This checks structure and event wiring only. jsdom does
// no layout, painting or speech, so it signs off neither rendering nor screen reading.
// Usage: CS_JSDOM=/path/to/node_modules/jsdom node tools/drive.js [out.tsv]
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { SEQUENCES, play } from "./trace.js";

const jsdomPath = process.env.CS_JSDOM;
if (!jsdomPath) { console.error("set CS_JSDOM to a jsdom install (node_modules/jsdom)"); process.exit(2); }
const { JSDOM } = createRequire(import.meta.url)(jsdomPath);

const html = readFileSync(new URL("../preview/index.html", import.meta.url), "utf8").replace(/<script[^>]*><\/script>/, "");
const dom = new JSDOM(html, { url: "http://127.0.0.1/" });
const w = dom.window;
for (const k of ["window", "document", "HTMLElement", "HTMLSelectElement", "HTMLInputElement", "Option", "KeyboardEvent", "Event"]) /** @type {any} */ (globalThis)[k] = k === "window" ? w : w[k];
await import("../preview/preview.js");

const d = w.document;
const $ = (/** @type {string} */ id) => /** @type {any} */ (d.getElementById(id));
/** @type {string[]} */ const rows = ["步骤\t用户操作\t焦点\t舞台要点\t轨迹末行"];
let step = 0;
function look(/** @type {string} */ action) {
  const a = d.activeElement;
  const focus = a && a !== d.body ? `${a.tagName.toLowerCase()}${a.id ? "#" + a.id : ""} ${(a.getAttribute("aria-label") ?? a.textContent ?? "").trim().slice(0, 30)}` : "（无）";
  const stage = $("pv-stage");
  const gist = [stage.querySelector("[role=dialog] h2, h1, h2")?.textContent, stage.querySelector("[role=status], [role=alert]")?.textContent].filter(Boolean).join(" | ").replace(/\s+/g, " ").slice(0, 80);
  const last = $("pv-trace").lastElementChild?.textContent ?? "";
  rows.push(`${++step}\t${action}\t${focus}\t${gist}\t${last.replace(/\s+/g, " ").slice(0, 120)}`);
}
const key = (/** @type {string} */ k, shift = false) => { (d.activeElement && d.activeElement !== d.body ? d.activeElement : $("pv-stage")).dispatchEvent(new w.KeyboardEvent("keydown", { key: k, shiftKey: shift, bubbles: true, cancelable: true })); look(`按 ${k}${shift ? "（Shift）" : ""}`); };
const click = (/** @type {string} */ id) => { $(id).click(); look(`点 ${$(id).textContent}`); };
const type = (/** @type {string} */ t) => { $("pv-text").value = t; $("pv-send").click(); look(`送入“${t}”`); };

look("打开预览");
// The keyboard-translate sequence from tools/trace.js, as page actions. The page has no input
// method, so the composed text goes in through the toolbar's text box instead.
// Drop the Enter/Esc that the input method owned (they sit between compose start and end).
const seq = SEQUENCES["keyboard-translate"];
const s0 = seq.findIndex((e) => e.type === "compose");
const s1 = seq.findIndex((e, i) => i > s0 && e.type === "compose");
const pageEvents = [...seq.slice(0, s0), { type: "text", value: /** @type {any} */ (seq[s1]).text }, ...seq.slice(s1 + 1)];
for (const e of pageEvents) {
  if (e.type === "key") key(e.key, e.shift);
  else if (e.type === "host") click("pv-host");
  else if (e.type === "text") type(e.value);
}
// Then the task centre by keyboard: open it, move, act, leave.
click("pv-centre"); key("Tab"); key("Escape");
click("pv-reset");
// The page's own trace must equal the state machine's for the same events.
const expect = play(/** @type {any} */ ([...pageEvents, { type: "go", to: "centre" }, { type: "key", key: "Tab" }, { type: "key", key: "Escape" }, { type: "reset" }]));
const shown = [...$("pv-trace").children].map((li) => li.textContent);
const tail = expect.slice(-12).map((t) => `${t.event} → ${t.shows}`);
const same = JSON.stringify(shown) === JSON.stringify(tail.slice(-shown.length));
rows.push(`-\t页面轨迹与状态机一致\t${same}\t\t`);
// Switching scenario hides the journey toolbar; switching back restores it.
$("pv-scenario").value = $("pv-scenario").options[1].value; $("pv-scenario").dispatchEvent(new w.Event("change")); look("换到第二个场景");
rows.push(`-\t工具条隐藏\t${$("pv-shell").hidden}\t\t`);
$("pv-scenario").value = "journey"; $("pv-scenario").dispatchEvent(new w.Event("change")); look("换回连贯流程");
// Theme and zoom controls only set attributes; what they look like needs a browser.
$("pv-theme").value = "dark"; $("pv-theme").dispatchEvent(new w.Event("change"));
$("pv-zoom").value = "2"; $("pv-zoom").dispatchEvent(new w.Event("change"));
rows.push(`-\t主题/缩放\t${d.documentElement.getAttribute("data-theme")} ${d.documentElement.style.getPropertyValue("--cs-zoom")}\t\t`);
// P27-07: every short route through the page's own route picker and step button.
const { ROUTES } = await import("../preview/routes.js");
let routesOk = true;
for (const r of ROUTES) {
  $("pv-route").value = r.name; $("pv-route").dispatchEvent(new w.Event("change"));
  for (let i = 0; i < r.events.length; i++) $("pv-step").click();
  const line = $("pv-expect").textContent;
  const ok = line.includes(`第 ${r.events.length}/${r.events.length} 步`) && line.endsWith("一致") && !line.includes("不一致");
  routesOk &&= ok;
  rows.push(`-	路线 ${r.name}	${ok}	${r.events.length} 步	${line.slice(-60)}`);
}
writeFileSync(process.argv[2] ?? "/dev/stdout", rows.join("\n") + "\n");
if (!routesOk) { console.error("a route differs from its expectation in the page"); process.exit(1); }
if (!same) { console.error("page trace differs from the state machine"); process.exit(1); }
