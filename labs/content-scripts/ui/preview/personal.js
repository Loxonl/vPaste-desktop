// @ts-check
// Browser glue for the personal-library preview. The page only re-renders what the scenario's
// reducer returns; nothing is fetched, stored or sent.
import { scenarios } from "./personal-scenarios.js";

const $ = (/** @type {string} */ id) => /** @type {HTMLElement} */ (document.getElementById(id));
const pick = /** @type {HTMLSelectElement} */ ($("pp-scenario"));
const libPick = /** @type {HTMLSelectElement} */ ($("pp-lib"));
let list = scenarios("five");
for (const s of list) pick.add(new Option(`${s.stage} · ${s.title}`, s.id));
let current = list[0];
function draw() {
  $("pp-label").textContent = `${current.stage} · ${current.title}`;
  $("pp-view").innerHTML = current.view(current.state); // every dynamic string is escaped by the renderers
}
pick.addEventListener("change", () => { current = /** @type {any} */ (list.find((s) => s.id === pick.value)); draw(); });
libPick.addEventListener("change", () => { list = scenarios(/** @type {any} */ (libPick.value)); current = /** @type {any} */ (list.find((s) => s.id === current.id) ?? list[0]); draw(); });
$("pp-view").addEventListener("click", (e) => {
  const t = /** @type {HTMLElement} */ (e.target).closest("[data-act]");
  if (!(t instanceof HTMLElement)) return;
  current = { ...current, state: current.reduce(current.state, { type: "act", act: t.dataset.act, arg: t.dataset.arg ?? null }) };
  draw();
});
$("pp-view").addEventListener("change", (e) => {
  const t = /** @type {HTMLElement} */ (e.target);
  const key = t.dataset.key ?? (t.id === "pp-ed-name" ? "name" : null);
  if (!key) return;
  current = { ...current, state: current.reduce(current.state, { type: "input", key, value: /** @type {HTMLInputElement} */ (t).value }) };
  draw();
});
for (const [id, attr] of [["pp-theme", "data-theme"]]) {
  $(id).addEventListener("change", (e) => {
    const v = /** @type {HTMLSelectElement} */ (e.target).value;
    if (v) document.documentElement.setAttribute(attr, v); else document.documentElement.removeAttribute(attr);
  });
}
$("pp-zoom").addEventListener("change", (e) => document.documentElement.style.setProperty("--cs-zoom", /** @type {HTMLSelectElement} */ (e.target).value));
draw();
