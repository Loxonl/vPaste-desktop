// P47: glossaries stay with the host in the first version; the window reminds the user that
// replaced text may hold private words. Same wording as the Rust side.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as G from "../src/glossary.js";
import { renderGlossary } from "../src/render-personal.js";

test("the applied notice has the same words as personal/src/glossary.rs", () => {
  const rs = readFileSync(new URL("../../personal/src/glossary.rs", import.meta.url), "utf8");
  const m = rs.match(/format!\("(已按词表替换 \{n\} 处[^"]*)"/);
  assert.ok(m, "applied_notice found in Rust");
  assert.equal(G.appliedNotice(3), m[1].replace("{n}", "3"));
  assert.match(G.appliedNotice(1), /私人信息/);
});

test("the glossary page says scripts cannot read it and warns about private words", () => {
  const html = renderGlossary({ on: true, tables: [{ id: 1, name: "固定替换", entries: [{ from: "周会", to: "周例会" }], revision: 1 }], bindings: [], query: "",
    preview: { id: 1, text: "周会", result: { ok: true, text: "周例会", count: 1 } } });
  assert.match(html, /脚本读不到词表，也列不出/);
  assert.match(html, /不附带词表或绑定/);
  assert.match(html, /私人信息/);
  assert.match(html, /已按词表替换 1 处/);
  assert.doesNotMatch(html, /glossary\.read/);
});
