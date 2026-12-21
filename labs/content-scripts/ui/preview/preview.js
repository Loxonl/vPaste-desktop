// @ts-check
// Browser glue for the offline preview. Keys go to the scenario's own reducer; the page only
// re-renders. Nothing is fetched, stored or sent.
import { scenarios, press } from "./scenarios.js";
import { ROUTES } from "./routes.js";
import { READINGS } from "./readings.js";
import { shell as freshShell } from "../src/shell.js";

const list = scenarios();
const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));
const pick = /** @type {HTMLSelectElement} */ ($("pv-scenario"));
for (const s of list) pick.add(new Option(s.title, s.id));
let current = list[0];
// P27-07: a route is one shared sequence played one event at a time, with what each step
// should show. Any other action leaves the route, since the comparison no longer holds.
const routePick = /** @type {HTMLSelectElement} */ ($("pv-route"));
for (const r of ROUTES) routePick.add(new Option(`${r.name} · ${r.purpose || "基本路径"}`, r.name));
/** @type {null | { name: string, purpose: string, events: any[], sees: string[] }} */
let route = null;
let at = 0;
function expectLine() {
  if (!route) { $("pv-expect").textContent = ""; return; }
  const want = route.sees[at], got = current.state.trace[current.state.trace.length - 1].shows;
  $("pv-expect").textContent = `${route.name} 第 ${at}/${route.events.length} 步 · 应显示：${want} · ${got === want ? "一致" : `不一致，当前：${got}`}`;
}
function leaveRoute() { if (route) { route = null; routePick.value = ""; $("pv-expect").textContent = "已离开路线，自由操作"; } }
routePick.addEventListener("change", () => {
  route = ROUTES.find((r) => r.name === routePick.value) ?? null;
  at = 0;
  if (route) { current = { .../** @type {any} */ (list.find((s) => s.id === "journey")), state: freshShell() }; pick.value = "journey"; }
  draw(); expectLine();
});
$("pv-step").addEventListener("click", () => {
  if (!route || at >= route.events.length) return;
  current = { ...current, state: current.reduce(current.state, route.events[at]) };
  at += 1;
  draw(); expectLine();
});

/** P11-01: the connected path takes text, the host's next step, page switches and a reset. @param {any} e */
function send(e) {
  if (current.id !== "journey") return;
  leaveRoute();
  current = { ...current, state: current.reduce(current.state, e) };
  draw();
}
$("pv-send").addEventListener("click", () => { const t = /** @type {HTMLInputElement} */ ($("pv-text")); send({ type: "text", value: t.value }); });
$("pv-host").addEventListener("click", () => send({ type: "host" }));
for (const to of ["main", "centre", "library"]) $(`pv-${to}`).addEventListener("click", () => send({ type: "go", to }));
$("pv-reset").addEventListener("click", () => send({ type: "reset" }));
$("pv-restart").addEventListener("click", () => send({ type: "restart", tasks: READINGS }));
$("pv-exit").addEventListener("click", () => send({ type: "exit" }));
$("pv-exit-wait").addEventListener("click", () => send({ type: "exitChoice", choice: "wait" }));
$("pv-exit-cancel").addEventListener("click", () => send({ type: "exitChoice", choice: "cancelAll" }));

function draw() {
  const journey = current.id === "journey";
  $("pv-shell").hidden = !journey;
  $("pv-trace").hidden = !journey;
  // Each trace line is built as text, never as markup.
  $("pv-trace").replaceChildren(...(journey ? current.state.trace.slice(-12) : []).map((/** @type {any} */ t) => {
    const li = document.createElement("li"); li.textContent = `${t.event} → ${t.shows}`; return li;
  }));
  $("pv-stage").innerHTML = current.view(current.state); // every dynamic string is escaped by the renderers
  const f = $("pv-stage").querySelector("[autofocus], [data-focused='true']");
  if (f instanceof HTMLElement) f.focus({ preventScroll: true });
}
pick.addEventListener("change", () => { leaveRoute(); current = /** @type {any} */ (list.find((s) => s.id === pick.value)); draw(); });
for (const [id, attr] of [["pv-theme", "data-theme"], ["pv-motion", "data-motion"]]) {
  $(id).addEventListener("change", (e) => {
    const v = /** @type {HTMLSelectElement} */ (e.target).value;
    if (v) document.documentElement.setAttribute(attr, v); else document.documentElement.removeAttribute(attr);
  });
}
$("pv-zoom").addEventListener("change", (e) => document.documentElement.style.setProperty("--cs-zoom", /** @type {HTMLSelectElement} */ (e.target).value));
$("pv-stage").addEventListener("keydown", (e) => {
  if (!["Tab", "Enter", " ", "Escape", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "F6"].includes(e.key)) return;
  const next = press(current, e.key, e.shiftKey);
  if (next === current) return; // no reducer for keys here: leave the browser's own behaviour
  e.preventDefault();
  leaveRoute();
  current = next;
  $("pv-log").textContent = `按键 ${e.key}${e.shiftKey ? "（Shift）" : ""}`;
  draw();
});
draw();
