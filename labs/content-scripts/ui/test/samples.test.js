// @ts-check
// P11-04: fixed samples (long Chinese, long English word, very long file name, several lines,
// empty, markup-like text) in every main view; control names, focus order, announcements,
// colour-token contrast, and the stylesheet rules that keep text inside a narrow or zoomed
// window. Layout itself is not measured here (no browser); see tools/samples.js pages.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { views, SAMPLES, DISPLAYS, page } from "../tools/samples.js";
import { report, themes } from "../tools/contrast.js";
import { form, controls } from "../src/ask.js";
import { renderForm } from "../src/render-panel.js";

const CSS = readFileSync(new URL("../preview/styles.css", import.meta.url), "utf8");
/** @param {string} h */

test("no sample escapes as markup in any view", () => {
  for (const v of views()) {
    assert.doesNotMatch(v.html, /<script|<b>/, v.id);
    assert.ok(!v.html.includes(SAMPLES.markup), `${v.id}: raw markup sample`);
  }
});

test("every control has a name; inputs are labelled by an existing element", () => {
  for (const v of views()) {
    for (const m of v.html.matchAll(/<button\b([^>]*)>([^<]*)<\/button>/g)) assert.ok(/aria-label="[^"]+"/.test(m[1]) || m[2].trim(), `${v.id}: unnamed button`);
    for (const m of v.html.matchAll(/<(input|select|textarea)\b([^>]*)>/g)) {
      const id = /\sid="([^"]+)"/.exec(m[2])?.[1];
      const named = /aria-label="[^"]+"/.test(m[2]) || (id && v.html.includes(`for="${id}"`)) || /aria-labelledby="[^"]+"/.test(m[2]);
      assert.ok(named, `${v.id}: unnamed ${m[1]}`);
    }
  }
});

test("the selection card's name says kind and count only, never the text", () => {
  const main = /** @type {any} */ (views().find((v) => v.id === "main")).html;
  const name = /aria-label="(选区卡片：[^"]*)"/.exec(main)?.[1] ?? "";
  assert.ok(name.length < 40, name);
  assert.ok(!name.includes("合成长中文"), name);
});

test("empty text and several lines stay visible as what they are", () => {
  const html = /** @type {any} */ (views().find((v) => v.id === "task-results")).html;
  assert.match(html, /（空内容）/);
  assert.ok(html.includes("第一行\n第二行\n\n第四行"), "line breaks are kept for pre-wrap");
  assert.match(CSS, /\.cs-results li > span:nth-child\(2\) \{[^}]*white-space: pre-wrap/);
  assert.match(/** @type {any} */ (views().find((v) => v.id === "task-empty")).html, /没有产生结果/);
});

test("focus order in the form is the fields in order, then 取消, then 提交, with long labels too", () => {
  const f = form("x", [{ key: "a", label: SAMPLES.zh.slice(0, 200), type: "text" }, { key: "b", label: SAMPLES.file, type: "choice", options: [SAMPLES.file] }, { key: "c", label: "c", type: "boolean" }]);
  const html = renderForm("r", f);
  const order = [...html.matchAll(/<(?:input|select|textarea|button)\b[^>]*\sid="ask-r-([a-z]+)"/g)].map((m) => m[1]);
  assert.deepEqual(order, controls(f));
});

test("what changes is announced: step, question, errors, end, result count, notices", () => {
  const byId = Object.fromEntries(views().map((v) => [v.id, v.html]));
  assert.match(byId["task-results"], /<p role="status">已完成 6 项<\/p>/);
  assert.match(byId["task-empty"], /role="status">脚本已结束，没有产生结果/);
  assert.match(byId["library"], /role="note"/);
});

test("colour tokens meet WCAG contrast in light and dark; the dark media query equals the dark override", () => {
  const bad = report().filter((r) => !r.ok);
  assert.deepEqual(bad, []);
  const t = themes();
  assert.deepEqual(t.media, t.dark);
});

test("the stylesheet keeps text inside narrow and zoomed windows", () => {
  const lengths = [...CSS.matchAll(/(-?\d*\.?\d+)(px|pt|vw|vh|cm|mm|in)\b/g)].map((m) => m[0]);
  assert.deepEqual(lengths.filter((x) => x !== "1px"), [], "lengths are rem/em so zoom scales them");
  assert.match(CSS, /font-size: calc\(100% \* var\(--cs-zoom\)\)/);
  assert.ok((CSS.match(/white-space: nowrap/g) ?? []).length === 1, "only the visually hidden class may refuse to wrap");
  for (const sel of [".cs-results li", ".cs-centre li", ".cs-blocked", "[role=\"alert\"]", ".cs-field label", "pre"]) assert.ok(CSS.includes(sel), sel);
  assert.match(CSS, /overflow-wrap: anywhere/);
  assert.match(CSS, /:root\[data-theme="dark"\] \{ color-scheme: dark; \}/, "form controls follow the page theme");
  assert.match(CSS, /input, select, textarea \{ background: var\(--cs-bg\); border: 0\.0625rem solid var\(--cs-muted\)/);
});

test("the sample pages cover both themes, 200% and a narrow window", () => {
  assert.deepEqual(DISPLAYS.map((d) => d.id), ["light-100", "dark-100", "light-200", "dark-200", "light-narrow", "dark-200-narrow"]);
  const v = views()[0];
  assert.match(page(v, DISPLAYS[5]), /data-theme="dark" style="--cs-zoom:2"[\s\S]*max-width:20rem/);
  assert.match(page(v, DISPLAYS[0]), /default-src 'none'/);
});
