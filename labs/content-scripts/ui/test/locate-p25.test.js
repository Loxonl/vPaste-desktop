// @ts-check
// P25-05: the author screen shows the same line and column as the offline checker for text
// with Chinese, CRLF, a BOM, emoji, combining accents, tabs and a very long line. The column
// counts characters (code points) on the line the person sees; the fixture is written by
// checks/tests/locate_p25.rs from the real importer.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { author, reduce } from "../src/author.js";
import { renderAuthor } from "../src/render-author.js";

const CASES = JSON.parse(readFileSync(new URL("./fixtures/locate.json", import.meta.url), "utf8"));

for (const c of CASES) {
  test(`${c.name}: the screen points where the checker points`, () => {
    let s = reduce(author(), { type: "paste", text: c.text });
    assert.equal(s.step, "checking");
    s = reduce(s, { type: "imported", result: c.fact });
    assert.equal(s.problem?.line, c.line);
    assert.equal(s.problem?.column, c.column);
    assert.match(renderAuthor(s), new RegExp(`第 ${c.line} 行第 ${c.column} 列`));
    // The column is in characters on the line as shown: BOM and CR are not on the line.
    const line = c.text.replace(/^\uFEFF/, "").split(/\r?\n/)[c.line - 1];
    assert.ok([...line].slice(c.column - 1).join("").startsWith(c.needle), "code points");
    if (c.utf16Column !== c.column) assert.ok(!line.slice(c.column - 1).startsWith(c.needle), "a UTF-16 index would point elsewhere");
  });
}
