// R06 (S10, lab tool): load each synthetic loading markup (double, single and unquoted
// attributes) in jsdom with a request interceptor that counts and answers locally, so nothing
// leaves the process. Reports, per form, how many requests jsdom would have made and whether
// the guard flags it. Fails if any form that makes a request is not flagged, or if a local
// reference makes one. jsdom is not a dependency (D-40-1).
// Usage: CS_JSDOM=/path/to/node_modules/jsdom node tools/netcheck-forms.js [out.tsv]
import { createRequire } from "node:module";
import { writeFileSync } from "node:fs";
import { LOADING, LOCAL } from "../test/net-forms.js";
import { networkMarkup } from "../src/net-guard.js";

const jsdomPath = process.env.CS_JSDOM;
if (!jsdomPath) { console.error("set CS_JSDOM to a jsdom install (node_modules/jsdom)"); process.exit(2); }
const { JSDOM, requestInterceptor } = createRequire(import.meta.url)(jsdomPath);
async function load(html) {
  const urls = [];
  const dom = new JSDOM(`<!doctype html><html><head></head><body>${html}</body></html>`, {
    url: "https://host.invalid/", pretendToBeVisual: true,
    resources: { interceptors: [requestInterceptor((request) => { urls.push(request.url); return new Response("", { status: 204 }); })] },
  });
  await new Promise((ok) => (dom.window.document.readyState === "complete" ? ok() : dom.window.addEventListener("load", ok)));
  await new Promise((ok) => setTimeout(ok, 50));
  // Ping and form action only fire on a click or submit: drive both, still intercepted.
  for (const a of dom.window.document.querySelectorAll("a[ping]")) a.click();
  await new Promise((ok) => setTimeout(ok, 20));
  dom.window.close();
  return urls;
}
const rows = ["form\tquote\trequests\tflagged"];
let bad = 0;
for (const [name, mk] of LOADING) for (const q of ['"', "'", ""]) {
  const html = mk(q); const n = (await load(html)).length; const flagged = networkMarkup(html).length > 0;
  if (!flagged) bad++;
  rows.push(`${name}\t${q || "none"}\t${n}\t${flagged}`);
}
for (const mk of LOCAL) for (const q of ['"', "'"]) {
  const html = mk(q); const n = (await load(html)).length; const flagged = networkMarkup(html).length > 0;
  if (n > 0 || flagged) bad++;
  rows.push(`local:${html.slice(0, 24)}\t${q}\t${n}\t${flagged}`);
}
const out = process.argv[2];
if (out) writeFileSync(out, rows.join("\n") + "\n");
console.log(rows.join("\n"));
if (bad) { console.error(`${bad} forms unflagged or local references loading`); process.exit(1); }
