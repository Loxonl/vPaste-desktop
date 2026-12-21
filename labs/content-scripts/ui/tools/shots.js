// @ts-check
// P27-05: fixed-size screenshots and an interaction log of the offline preview, for a machine
// that has a browser. NOT RUN in the lab (there is no browser there); nothing in the test
// suite depends on it, and jsdom output is never a rendering result.
//
// Needs Playwright with Chromium already installed on that machine (this file installs
// nothing). Usage, from labs/content-scripts/ui:
//   node tools/serve.js 8044 &
//   node tools/shots.js http://127.0.0.1:8044/ out-dir [playwright-module-path]
// Writes out-dir/<scenario>-<size>-<theme>.png, out-dir/route-<name>-<step>.png and
// out-dir/shots.tsv (file, scenario or route, step, size, theme, zoom, what the page said).
import { mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const [base, out, pw = "playwright"] = process.argv.slice(2);
if (!base || !out) { console.error("usage: node tools/shots.js <preview-url> <out-dir> [playwright-module]"); process.exit(2); }
const { chromium } = createRequire(import.meta.url)(pw);
mkdirSync(out, { recursive: true });

/** Fixed sizes: a normal window, a narrow one, and 200% zoom. */
const SIZES = [{ id: "1280", width: 1280, height: 800, zoom: "1" }, { id: "narrow", width: 360, height: 640, zoom: "1" }, { id: "zoom200", width: 1280, height: 800, zoom: "2" }];
const THEMES = ["light", "dark"];
const rows = ["文件\t场景或路线\t步\t尺寸\t主题\t缩放\t页面说明"];

const browser = await chromium.launch();
try {
  for (const size of SIZES) for (const theme of THEMES) {
    const page = await browser.newPage({ viewport: { width: size.width, height: size.height } });
    await page.goto(base);
    await page.selectOption("#pv-theme", theme);
    await page.selectOption("#pv-zoom", size.zoom);
    const ids = await page.$$eval("#pv-scenario option", (o) => o.map((x) => /** @type {HTMLOptionElement} */ (x).value));
    for (const id of ids) {
      await page.selectOption("#pv-scenario", id);
      const file = `${id}-${size.id}-${theme}.png`;
      await page.screenshot({ path: join(out, file), fullPage: true });
      rows.push(`${file}\t${id}\t-\t${size.width}x${size.height}\t${theme}\t${size.zoom}\t`);
    }
    // Routes: one picture per step at the normal size and light theme only.
    if (size.id === "1280" && theme === "light") {
      const routes = await page.$$eval("#pv-route option", (o) => o.map((x) => /** @type {HTMLOptionElement} */ (x).value).filter(Boolean));
      for (const r of routes) {
        await page.selectOption("#pv-route", r);
        for (let i = 0; ; i++) {
          const said = await page.textContent("#pv-expect");
          const file = `route-${r}-${String(i).padStart(2, "0")}.png`;
          await page.screenshot({ path: join(out, file), fullPage: true });
          rows.push(`${file}\t${r}\t${i}\t${size.width}x${size.height}\t${theme}\t${size.zoom}\t${(said ?? "").replace(/\s+/g, " ")}`);
          if (!said || said.includes(`第 ${i}/${i} 步`) || i > 40) break;
          await page.click("#pv-step");
        }
      }
    }
    await page.close();
  }
} finally { await browser.close(); }
writeFileSync(join(out, "shots.tsv"), rows.join("\n") + "\n");
console.log(`${rows.length - 1} pictures → ${out}`);
