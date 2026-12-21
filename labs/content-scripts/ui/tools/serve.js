// @ts-check
// A tiny static server for the offline preview, for anyone with a browser. Binds to
// 127.0.0.1 only, serves ui/preview and ui/src read-only, no directory listing.
// Usage: node tools/serve.js [port]
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { join, normalize, extname, sep } from "node:path";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const TYPES = /** @type {Record<string, string>} */ ({ ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".css": "text/css; charset=utf-8" });

/** @param {string} url */
export function resolve(url) {
  const path = decodeURIComponent(new URL(url, "http://x").pathname);
  const rel = path === "/" ? "preview/index.html" : path.slice(1);
  const n = normalize(rel);
  if (n.startsWith("..") || !(n.startsWith("preview" + sep) || n.startsWith("src" + sep)) || !TYPES[extname(n)]) return null;
  return join(ROOT, n);
}

export function server() {
  return createServer(async (req, res) => {
    // The page links its stylesheet and script relatively, so it must be served from its own
    // folder: "/" redirects there rather than serving the page at the wrong address.
    if (req.method === "GET" && new URL(req.url ?? "/", "http://x").pathname === "/") { res.writeHead(302, { location: "/preview/index.html" }).end(); return; }
    const file = req.method === "GET" ? resolve(req.url ?? "/") : null;
    if (!file) { res.writeHead(404).end(); return; }
    try {
      const body = await readFile(file);
      res.writeHead(200, { "content-type": TYPES[extname(file)], "x-content-type-options": "nosniff", "cache-control": "no-store" }).end(body);
    } catch { res.writeHead(404).end(); }
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const port = Number(process.argv[2] ?? 8044);
  server().listen(port, "127.0.0.1", () => console.log(`preview at http://127.0.0.1:${port}/`));
}
