// @ts-check
// P34-06: the first three rows for each demo input, with and without recommendation, and the
// expected category, so a misjudgement shows up as a mismatch. Writes a TSV (argv[2]).
import { readFileSync, writeFileSync } from "node:fs";
import { picker, rows } from "../src/picker.js";
import "../src/recommend.js";

const FX = JSON.parse(readFileSync(new URL("../test/fixtures/personal.json", import.meta.url), "utf8"));
const EXPECT = { paragraph: [], multiline: ["multiline"], url: ["url"], json: ["json"], files: [], images: ["images"], jsonPart: [], lookalike: [], code: ["multiline"], blank: [] };
let out = "library\tinput\texpected\thost cats\tstate\tmisjudged\ttop3 off\ttop3 on\n";
let bad = 0;
for (const lib of ["five", "thirty"]) {
  for (const [name, inp] of Object.entries(FX.inputs)) {
    const kind = inp.kind === "files" ? "files" : "text";
    const input = { summary: "x", kind, origin: /** @type {const} */ ("selection") };
    const f = FX.recommend[lib][name];
    const top = (/** @type {boolean} */ on) => rows(picker(/** @type {any} */ (input), "windows", FX[lib], { recommend: on, features: f })).usable.slice(0, 3)
      .map((r) => r.key + (r.why ? `(${r.why})` : "")).join(", ");
    const exp = /** @type {any} */ (EXPECT)[name] ?? [];
    const mis = JSON.stringify(exp) !== JSON.stringify(f.cats);
    if (mis) bad += 1;
    out += `${lib}\t${name}\t${exp.join("+") || "-"}\t${f.cats.join("+") || "-"}\t${f.state}\t${mis}\t${top(false)}\t${top(true)}\n`;
  }
}
writeFileSync(process.argv[2] ?? "/dev/stdout", out);
console.log(`misjudged: ${bad}`);
