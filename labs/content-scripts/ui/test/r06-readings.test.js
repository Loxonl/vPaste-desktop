// @ts-check
/**
 * R06 (S13): the recovery wording has one source (store/src/readings.tsv). The UI module is a
 * generated product checked here against a fresh generation; the task window, the shell
 * summary, the restored rows and the preview read it instead of keeping copies.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { generate, SOURCE, TARGET } from "../tools/gen-readings.js";
import { READING, PROMPT, EFFECT } from "../src/readings-text.js";
import { READINGS } from "../preview/readings.js";

test("readings-text.js is exactly what the TSV generates", () => {
  assert.equal(readFileSync(TARGET, "utf8"), generate(readFileSync(SOURCE, "utf8")));
});

test("no copy of the wording is left in the sources that show it", () => {
  const texts = [...Object.values(READING), ...Object.values(EFFECT)];
  for (const f of ["../src/panel.js", "../src/render-panel.js", "../src/shell.js", "../preview/readings.js"]) {
    const src = readFileSync(new URL(f, import.meta.url), "utf8");
    for (const t of texts) assert.ok(!src.includes(`"${t}"`), `${f} still has its own "${t}"`);
  }
});

test("the preview rows use the shared readings and prompts", () => {
  const readings = new Set(Object.values(READING));
  const prompts = new Set(Object.values(PROMPT));
  for (const r of READINGS) for (const l of r.lines) {
    assert.ok(readings.has(l.reading), l.reading);
    assert.ok(prompts.has(l.prompt), l.prompt);
  }
});
