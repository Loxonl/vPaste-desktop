// @ts-check
// P24-05: the views of the main path, plus a main window whose history holds links the user
// never copied. Shared by test/net-p24.test.js and tools/netcheck.js.
import { readFileSync } from "node:fs";
import { shell, reduce, view } from "../src/shell.js";
import { mainWindow } from "../src/entry.js";
import { renderMain } from "../src/render-entry.js";

const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
const k = (/** @type {string} */ key, shift = false) => ({ type: "key", key, shift });
export const LINKS = ["https://example.test/track?id=1", "http://example.test/a.png", "//example.test/x", "ftp://example.test/f",
  "javascript:alert(1)", "data:image/png;base64,AAAA", "file:///etc/hosts", "<img src=\"https://example.test/p.gif\">",
  "\"><img src=https://example.test/q.gif>", "url(https://example.test/c.css)", "www.example.test", "mailto:a@example.invalid"];

/** Every view the shell reaches on the main path, as HTML. */
export function views() {
  /** @type {string[]} */ const out = [];
  let s = shell({ catalog: CAT });
  const steps = [k("F6"), k("Enter"), { type: "text", value: "译成" }, k("ArrowDown"), k("Enter"), k("Tab"), k("Enter"), { type: "host" }, k("Enter"), k("Enter"),
    { type: "host" }, { type: "host" }, { type: "go", to: "centre" }, { type: "go", to: "library" }, { type: "go", to: "main" }];
  out.push(view(s));
  for (const e of steps) { s = reduce(s, /** @type {any} */ (e)); out.push(view(s)); }
  out.push(renderMain(mainWindow(LINKS.map((l, i) => ({ id: `l${i}`, label: l })), { candidate: { show: "selection", kind: "text", count: LINKS[0].length } })));
  return out;
}

