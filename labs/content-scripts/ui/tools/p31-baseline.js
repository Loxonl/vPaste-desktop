// P31-06 (lab tool): record what the existing selector, library page and task window render
// for a fixed set of synthetic states, before any personal-library entry exists. The UI test
// test/p31-compat.test.js renders the same states with every experiment off and compares.
// Usage: node tools/p31-baseline.js [out.json]
import { writeFileSync, readFileSync } from "node:fs";
import * as sel from "../src/selector.js";
import { renderSelector } from "../src/render-entry.js";
import { library } from "../src/library.js";
import { renderLibrary } from "../src/render-library.js";

const fx = JSON.parse(readFileSync(new URL("../test/fixtures/personal.json", import.meta.url), "utf8"));
export function states() {
  const out = [];
  for (const [name, cat] of [["five", fx.five], ["thirty", fx.thirty]]) {
    for (const [iname, input] of [["text", { summary: "多行文字", kind: "text", origin: "selection" }], ["files", { summary: "3 个文件", kind: "files", origin: "selection" }]]) {
      let s = sel.selector(/** @type {any} */ (input), "windows", cat);
      out.push([`${name}/${iname}/open`, renderSelector(s)]);
      s = sel.reduce(s, { type: "type", query: "整理" });
      out.push([`${name}/${iname}/query`, renderSelector(s)]);
      s = sel.reduce(s, { type: "key", key: "ArrowDown" });
      s = sel.reduce(s, { type: "toggleUnavailable" });
      out.push([`${name}/${iname}/focus`, renderSelector(s)]);
    }
  }
  out.push(["library/empty", renderLibrary(library({ now: 1000 }))]);
  return out;
}
if (import.meta.url === `file://${process.argv[1]}`) {
  writeFileSync(process.argv[2] ?? new URL("../test/fixtures/p31-baseline.json", import.meta.url), JSON.stringify(Object.fromEntries(states()), null, 1) + "\n");
}
