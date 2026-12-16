// @ts-check
// Write every preview scenario as a static page, in light and dark, at 100% and 200%, and
// with reduced motion, plus an index. Usage: node tools/snapshot.js <out-dir> [tag=44] [id-prefix]
// (work order 52 writes its library pages with: node tools/snapshot.js <out-dir> 52 library-;
// a leading ! excludes instead, so 44 is: node tools/snapshot.js <out-dir> 44 !library-)
import { mkdirSync, writeFileSync, copyFileSync } from "node:fs";
import { join } from "node:path";
import { scenarios, page } from "../preview/scenarios.js";

const [out, tag = "44", only = ""] = process.argv.slice(2);
if (!out) { console.error("usage: node tools/snapshot.js <out-dir>"); process.exit(1); }
mkdirSync(out, { recursive: true });
copyFileSync(new URL("../preview/styles.css", import.meta.url), join(out, `${tag}-styles.css`));
const variants = [{ tag: "light", theme: "light" }, { tag: "dark", theme: "dark" }, { tag: "zoom200", theme: "light", zoom: 2 }, { tag: "reduce", theme: "dark", motion: "reduce" }];
const rows = [];
for (const sc of scenarios().filter((x) => (only.startsWith("!") ? !x.id.startsWith(only.slice(1)) : x.id.startsWith(only)))) {
  for (const v of variants) {
    const name = `${tag}-${sc.id}-${v.tag}.html`;
    writeFileSync(join(out, name), page(sc, { ...v, css: `${tag}-styles.css` }));
    rows.push(`${name}\t${sc.covers.join(",")}\t${sc.title}`);
  }
}
writeFileSync(join(out, `${tag}-index.tsv`), rows.join("\n") + "\n");
console.log(`wrote ${rows.length} pages to ${out}`);
