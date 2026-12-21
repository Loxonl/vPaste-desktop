// @ts-check
// P9-03: the author UI shows the same explanation the offline check (`cs-check`) prints: the
// host's kind label and fixed repair example, carried in the Rust import fixture. The UI does
// not keep a second rule table for it, and neither the screen's fix line nor the repair
// prompt carries text from the script.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { author, reduce, fixPrompt } from "../src/author.js";
import { renderAuthor } from "../src/render-author.js";

const IMPORTS = JSON.parse(readFileSync(new URL("./fixtures/import.json", import.meta.url), "utf8"));
const imp = (/** @type {string} */ n) => IMPORTS.find((/** @type {any} */ x) => x.name === n);
const load = (/** @type {string} */ n) => [{ type: /** @type {const} */ ("paste"), text: imp(n).text }, { type: /** @type {const} */ ("imported"), result: imp(n).result }].reduce(reduce, author());

test("every rejected fixture carries the host's explanation", () => {
  for (const x of IMPORTS.filter((/** @type {any} */ x) => !x.result.ok || x.result.sdkProblem)) {
    const e = x.result.explain;
    assert.ok(e && typeof e.fix === "string" && e.fix.length > 0 && typeof e.label === "string", x.name);
  }
  for (const x of IMPORTS.filter((/** @type {any} */ x) => x.result.ok && !x.result.sdkProblem)) assert.equal(x.result.explain, null, x.name);
});

test("the problem shows the host's fix and the prompt carries it, never script text", () => {
  for (const [name, want, kind] of [["bad-output", "mailReceipt", "字段"], ["unknown-field", "删除这个字段", "字段"], ["eval-in-body", "不能动态求值", "函数正文"],
    ["extra-top-level", "run 里面", "函数正文"], ["dup-key", "每个键只写一次", "清单语法"]]) {
    const s = load(name);
    assert.equal(s.problem?.kind, kind, name);
    assert.ok(s.problem?.fix?.includes(want), `${name}: ${s.problem?.fix}`);
    assert.ok(renderAuthor(s).includes(`改法：`), name);
    const p = fixPrompt(/** @type {any} */ (s.problem));
    assert.ok(p.includes(want), name);
    for (const banned of ["autorun", "clipboardAll", "local.trim", "去掉首尾空白", "async function", "eval(\"1\")"]) assert.ok(!p.includes(banned), `${name}: ${banned}`);
  }
});

test("an SDK the host cannot run shows the version fix", () => {
  const s = load("sdk-1.9");
  assert.equal(s.problem?.code, "SDK_UNSUPPORTED");
  assert.ok(s.problem?.fix?.includes("\"sdk\":\"1.0\""));
});
