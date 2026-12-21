// @ts-check
/**
 * P31-05: the offline personal-library entry. Its data module is exactly what the Rust demo
 * fixture generates; every scenario renders in both synthetic libraries with no markup that
 * reaches the network.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build } from "../tools/personal-data.js";
import { scenarios } from "../preview/personal-scenarios.js";
import { networkMarkup } from "../src/net-guard.js";

test("personal-data.js is generated from the Rust fixture", () => {
  assert.equal(readFileSync(new URL("../preview/personal-data.js", import.meta.url), "utf8"), build());
});

test("every scenario renders offline in the 5- and 30-tool libraries", () => {
  for (const lib of /** @type {const} */ (["five", "thirty"])) {
    const list = scenarios(lib);
    assert.ok(list.length >= 1);
    for (const s of list) {
      const html = s.view(s.state);
      assert.ok(html.length > 20, s.id);
      assert.deepEqual(networkMarkup(html), [], `${lib}/${s.id}`);
    }
  }
  assert.match(scenarios("thirty")[0].view(scenarios("thirty")[0].state), /导入：来源未验证/);
});
