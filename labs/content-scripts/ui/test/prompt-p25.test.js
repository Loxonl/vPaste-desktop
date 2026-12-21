// @ts-check
// P25-06: the repair prompt the author screen copies is built from the host's import fact and
// never carries the script's own words. checks/tests/prompt_p25.rs writes the facts for eight
// typical mistakes in a script whose name, description, setting label and default, comment,
// string literal, identifiers and even an unknown manifest field carry synthetic markers.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { author, reduce } from "../src/author.js";

const F = JSON.parse(readFileSync(new URL("./fixtures/prompt.json", import.meta.url), "utf8"));

for (const c of F.cases) {
  test(`${c.name}: the copied repair prompt holds no marker`, () => {
    let s = reduce(author(), { type: "paste", text: c.text });
    s = reduce(s, { type: "imported", result: c.fact });
    assert.ok(s.problem, "a problem is shown");
    s = reduce(s, { type: "previewFix" });
    if (!s.fix) return; // not the script's fault: nothing to copy
    s = reduce(s, { type: "copyFix" });
    const copied = s.clipboard.at(-1)?.text ?? "";
    assert.match(copied, /请依照 vPaste 脚本格式 1/);
    for (const m of F.marks) assert.ok(!copied.includes(m), `${m} in ${copied}`);
  });
}

test("most of the eight mistakes are the script's own and give a prompt to copy", () => {
  const copied = F.cases.filter((/** @type {any} */ c) => {
    let s = reduce(author(), { type: "paste", text: c.text });
    s = reduce(reduce(s, { type: "imported", result: c.fact }), { type: "previewFix" });
    return Boolean(s.fix);
  }).map((/** @type {any} */ c) => c.name);
  assert.ok(copied.length >= 6, `copied: ${copied.join(", ")}`);
});
