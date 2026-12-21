// P27-07: the preview's short routes are the shared sequences, and playing one in the page's
// own modules (src/shell.js) shows, step by step, what the expectation file says.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build } from "../tools/routes.js";
import { ROUTES } from "../preview/routes.js";
import { shell, reduce } from "../src/shell.js";

test("preview/routes.js is generated from the shared sequences", () => {
  assert.equal(readFileSync(new URL("../preview/routes.js", import.meta.url), "utf8"), build(), "regenerate with node tools/routes.js");
  const exp = JSON.parse(readFileSync(new URL("fixtures/expected-behaviour.json", import.meta.url), "utf8"));
  assert.deepEqual(ROUTES.map((r) => r.name), exp.sequences.map((/** @type {any} */ s) => s.name));
  for (const r of ROUTES) assert.deepEqual(r.sees, exp.sequences.find((/** @type {any} */ s) => s.name === r.name).steps.map((/** @type {any} */ x) => x.sees), r.name);
});

test("each route, played one event at a time from a fresh shell, shows what it says", () => {
  for (const r of ROUTES) {
    let s = shell();
    assert.equal(s.trace.at(-1).shows, r.sees[0], `${r.name} @ 0`);
    r.events.forEach((e, i) => { s = reduce(s, e); assert.equal(s.trace.at(-1).shows, r.sees[i + 1], `${r.name} @ ${i + 1}`); });
  }
});

test("the page says the data is synthetic and the host is simulated", () => {
  const html = readFileSync(new URL("../preview/index.html", import.meta.url), "utf8");
  assert.match(html, /合成数据/);
  assert.match(html, /宿主.*模拟/);
  for (const id of ["pv-route", "pv-step", "pv-expect", "pv-restart", "pv-exit"]) assert.match(html, new RegExp(`id="${id}"`), id);
});
