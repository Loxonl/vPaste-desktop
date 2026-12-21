// @ts-check
// P33-06 (lab tool): with the synthetic 5- and 30-tool libraries, count the key events an
// automated walk needs to start a target action in the original selector and in the picker
// (pins, aliases, manual order), how often "first row after the query" is the wrong one, how
// long rows() takes, and whether focus stays on the same row across a refresh. These are
// automation step counts, not a study of people. Usage: node tools/p33-measure.js [out.tsv]
import { readFileSync, writeFileSync } from "node:fs";
import * as sel from "../src/selector.js";
import * as pk from "../src/picker.js";

const FX = JSON.parse(readFileSync(new URL("../test/fixtures/personal.json", import.meta.url), "utf8"));
const TEXT = { summary: "多行文字", kind: /** @type {const} */ ("text"), origin: /** @type {const} */ ("selection") };
const PRESETS = [{ id: 1, install: "i-tidy", name: "会议纪要", state: /** @type {const} */ ("ok") }, { id: 2, install: "i-tidy", name: "保留代码缩进", state: /** @type {const} */ ("ok") }];

/** Key events to reach `target` by arrows from the search box, plus Enter. @param {any[]} usable @param {(r: any) => boolean} hit */
const arrows = (usable, hit) => { const i = usable.findIndex(hit); return i < 0 ? null : i + 2; };
const rows = [["library", "target", "method", "keys", "firstRowWrong", "rowsMs"].join("\t")];
for (const lib of /** @type {const} */ (["five", "thirty"])) {
  const cat = FX[lib];
  for (const [target, query, alias] of [["i-url", "链接", "链"], ["i-x16", "首字母", "首"], ["i-json", "JSON", "j"]]) {
    if (!cat.some((/** @type {any} */ c) => c.install === target)) continue;
    // Original selector: no query (arrows) and a query.
    const s0 = sel.selector(TEXT, "windows", cat);
    rows.push([lib, target, "selector/arrows", arrows(sel.rows(s0).usable, (r) => r.script.install === target), "-", "-"].join("\t"));
    const s1 = sel.reduce(s0, { type: "type", query });
    const u1 = sel.rows(s1).usable;
    rows.push([lib, target, `selector/query "${query}"`, (arrows(u1, (r) => r.script.install === target) ?? 0) + [...query].length, String(u1[0]?.script.install !== target), "-"].join("\t"));
    // Picker: the same target pinned, and found by a short alias.
    const host = pk.orderHost();
    let p = pk.picker(TEXT, "windows", cat, { presets: PRESETS, order: host.read() });
    p = pk.sync(pk.reduce(p, { type: "pin", key: target, on: true }), host);
    rows.push([lib, target, "picker/pinned", arrows(pk.rows(p).usable, (r) => r.key === target), "-", "-"].join("\t"));
    p = pk.sync(pk.reduce(p, { type: "alias", key: target, alias }), host);
    const t0 = performance.now();
    for (let i = 0; i < 200; i++) pk.rows(pk.reduce(p, { type: "type", query: alias }));
    const ms = ((performance.now() - t0) / 200).toFixed(3);
    const p2 = pk.reduce(p, { type: "type", query: alias });
    const u2 = pk.rows(p2).usable;
    rows.push([lib, target, `picker/alias "${alias}"`, (arrows(u2, (r) => r.key === target) ?? 0) + [...alias].length, String(u2[0]?.key !== target), ms].join("\t"));
  }
  // Focus stability across a refresh (dependency snapshot) and a reorder.
  let s = sel.reduce(sel.selector(TEXT, "windows", cat), { type: "focusRow", id: "example.dedupe" });
  s = sel.reduce(s, { type: "deps", missing: {} });
  rows.push([lib, "i-dedupe", "selector/refresh keeps focus", "-", String(s.focused !== null), "-"].join("\t"));
  let q = pk.reduce(pk.picker(TEXT, "windows", cat, { presets: PRESETS }), { type: "focusRow", key: "i-dedupe" });
  q = pk.reduce(q, { type: "drop", key: "i-url", index: 0 });
  rows.push([lib, "i-dedupe", "picker/reorder keeps focus on the same row", "-", String(q.focused?.key === "i-dedupe" && q.focused?.revision === q.revision), "-"].join("\t"));
}
const out = process.argv[2];
if (out) writeFileSync(out, rows.join("\n") + "\n");
console.log(rows.join("\n"));
