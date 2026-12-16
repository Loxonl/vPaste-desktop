// @ts-check
// Browser glue for the offline preview. Keys go to the scenario's own reducer; the page only
// re-renders. Nothing is fetched, stored or sent.
import { scenarios, press } from "./scenarios.js";

const list = scenarios();
const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));
const pick = /** @type {HTMLSelectElement} */ ($("pv-scenario"));
for (const s of list) pick.add(new Option(s.title, s.id));
let current = list[0];

function draw() {
  $("pv-stage").innerHTML = current.view(current.state); // every dynamic string is escaped by the renderers
  const f = $("pv-stage").querySelector("[autofocus], [data-focused='true']");
  if (f instanceof HTMLElement) f.focus({ preventScroll: true });
}
pick.addEventListener("change", () => { current = /** @type {any} */ (list.find((s) => s.id === pick.value)); draw(); });
for (const [id, attr] of [["pv-theme", "data-theme"], ["pv-motion", "data-motion"]]) {
  $(id).addEventListener("change", (e) => {
    const v = /** @type {HTMLSelectElement} */ (e.target).value;
    if (v) document.documentElement.setAttribute(attr, v); else document.documentElement.removeAttribute(attr);
  });
}
$("pv-zoom").addEventListener("change", (e) => document.documentElement.style.setProperty("--cs-zoom", /** @type {HTMLSelectElement} */ (e.target).value));
$("pv-stage").addEventListener("keydown", (e) => {
  if (!["Tab", "Enter", " ", "Escape", "ArrowUp", "ArrowDown", "F6"].includes(e.key)) return;
  const next = press(current, e.key, e.shiftKey);
  if (next === current) return; // no reducer for keys here: leave the browser's own behaviour
  e.preventDefault();
  current = next;
  $("pv-log").textContent = `按键 ${e.key}${e.shiftKey ? "（Shift）" : ""}`;
  draw();
});
draw();
