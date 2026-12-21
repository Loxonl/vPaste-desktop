// P24-05 (lab tool): load every view of the main path in jsdom. A request interceptor counts
// each request and answers it with an empty body, so nothing reaches a dispatcher or leaves the
// process. A control page with a stylesheet link and a frame proves the counter counts.
// jsdom is not a dependency (D-40-1).
// Usage: CS_JSDOM=/path/to/node_modules/jsdom node tools/netcheck.js [out.tsv]
import { createRequire } from "node:module";
import { writeFileSync } from "node:fs";
import { views } from "../test/net-views.js";

const jsdomPath = process.env.CS_JSDOM;
if (!jsdomPath) { console.error("set CS_JSDOM to a jsdom install (node_modules/jsdom)"); process.exit(2); }
const { JSDOM, requestInterceptor } = createRequire(import.meta.url)(jsdomPath);
// Every request is counted and answered here with an empty body: none reaches a dispatcher.
async function load(html) {
  const urls = [];
  const dom = new JSDOM(`<!doctype html><html><head></head><body>${html}</body></html>`, {
    url: "https://host.invalid/", pretendToBeVisual: true,
    resources: { interceptors: [requestInterceptor((request) => { urls.push(request.url); return new Response("", { status: 204 }); })] },
  });
  await new Promise((ok) => (dom.window.document.readyState === "complete" ? ok() : dom.window.addEventListener("load", ok)));
  await new Promise((ok) => setTimeout(ok, 50));
  dom.window.close();
  return urls;
}
const rows = ["view\trequests\turls"];
const control = await load('<link rel="stylesheet" href="https://example.test/c.css"><iframe src="https://example.test/f"></iframe>');
rows.push(`control\t${control.length}\t${control.join(" ")}`);
let total = 0;
for (const [i, html] of views().entries()) { const u = await load(html); total += u.length; rows.push(`${i}\t${u.length}\t${u.join(" ")}`); }
const out = process.argv[2];
if (out) writeFileSync(out, rows.join("\n") + "\n");
console.log(rows.join("\n"));
if (control.length < 2) { console.error("the counter did not count the control page"); process.exit(1); }
if (total !== 0) { console.error(`views made ${total} requests`); process.exit(1); }
