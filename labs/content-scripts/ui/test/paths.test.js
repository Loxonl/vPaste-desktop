// @ts-check
// P9-05: the author screen is the fifth reader of the corpus that catalog/tests/paths.rs puts
// through the offline check, directory import, host prepare and curated gate. The fixture
// carries the host's own import fact for each text (`author::host_import_fact`) and the
// verdict the four Rust paths agree on; the screen must reach the same verdict: rejected,
// draft (imports, the host SDK cannot run it) or imported. The UI's own boundary step may
// stop a paste early only when the host would reject it too.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { author, reduce, boundary } from "../src/author.js";

const CASES = JSON.parse(readFileSync(new URL("./fixtures/paths.json", import.meta.url), "utf8"));

/** @param {any} x */
function screen(x) {
  let s = reduce(author(), { type: "paste", text: x.text });
  if (s.step === "checking") s = reduce(s, { type: "imported", result: x.fact });
  return s;
}
/** @param {any} s */
function verdict(s) {
  if (s.pkg && !s.problem) return "imported";
  if (s.pkg && s.problem?.code === "SDK_UNSUPPORTED") return "draft";
  return "rejected";
}

test("the corpus covers every verdict", () => {
  for (const v of ["rejected", "draft", "imported"]) assert.ok(CASES.some((/** @type {any} */ x) => x.verdict === v), v);
});

test("the author screen agrees with the four host paths on every package", () => {
  const off = [];
  for (const x of CASES) {
    const s = screen(x);
    if (verdict(s) !== x.verdict) off.push(`${x.name}: screen ${verdict(s)}, host ${x.verdict}${s.problem ? ` (${s.problem.stage}: ${s.problem.message})` : ""}`);
  }
  assert.deepEqual(off, []);
});

test("the boundary step never refuses what the host would import", () => {
  for (const x of CASES.filter((/** @type {any} */ x) => x.fact.ok)) assert.equal(boundary(x.text).ok, true, x.name);
});

test("every refusal says where and what to change", () => {
  for (const x of CASES.filter((/** @type {any} */ x) => x.verdict !== "imported")) {
    const s = screen(x);
    assert.ok(s.problem && s.problem.message.length > 0, x.name);
    if (s.problem.stage !== "边界") assert.ok(typeof s.problem.fix === "string" && s.problem.fix.length > 0, `${x.name}: no fix`);
  }
});
