// @ts-check
/**
 * P31-06: with every personal-library experiment off, the selector and the library page render
 * exactly what they rendered before this round (test/fixtures/p31-baseline.json was recorded
 * by tools/p31-baseline.js before any new entry existed; its digest is kept in the private
 * evidence). Synthetic states only.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { states } from "../tools/p31-baseline.js";

test("experiments off: the existing windows render byte for byte as before", () => {
  const base = JSON.parse(readFileSync(new URL("./fixtures/p31-baseline.json", import.meta.url), "utf8"));
  const now = Object.fromEntries(states());
  assert.deepEqual(Object.keys(now), Object.keys(base));
  for (const k of Object.keys(base)) assert.equal(now[k], base[k], k);
});
