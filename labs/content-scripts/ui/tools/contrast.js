// @ts-check
// P11-04: WCAG 2.x contrast of the colour tokens in preview/styles.css, light and dark, for
// every pair the stylesheet actually draws. Text needs 4.5:1 (normal size), non-text parts a
// user must see (focus ring, progress fill, control borders) need 3:1. Pure arithmetic, no
// browser: what this cannot see (anti-aliasing, opacity on disabled controls, forced colours)
// stays with the real-render check.
// Usage: node tools/contrast.js [out.tsv]
import { readFileSync, writeFileSync } from "node:fs";

const CSS = readFileSync(new URL("../preview/styles.css", import.meta.url), "utf8");

/** @param {string} block */
function tokens(block) {
  /** @type {Record<string, string>} */
  const t = {};
  for (const m of block.matchAll(/--cs-([a-z-]+):\s*(#[0-9a-fA-F]{6})/g)) t[m[1]] = m[2].toLowerCase();
  return t;
}
/** The light tokens, the dark override and the dark media query (which must equal the override). */
export function themes() {
  const light = tokens(/** @type {string} */ (/:root\s*\{([^}]*)\}/.exec(CSS))[1]);
  const media = tokens(/** @type {string} */ (/@media \(prefers-color-scheme: dark\)\s*\{\s*:root:not\(\[data-theme="light"\]\)\s*\{([^}]*)\}/.exec(CSS))[1]);
  const dark = { ...light, ...tokens(/** @type {string} */ (/:root\[data-theme="dark"\]\s*\{([^}]*)\}/.exec(CSS))[1]) };
  return { light, dark, media: { ...light, ...media } };
}

/** @param {string} hex */
function lum(hex) {
  const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
}
/** @param {string} a @param {string} b */
export function ratio(a, b) { const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); }

/** [foreground, background, minimum, where it is drawn] */
export const PAIRS = /** @type {[string, string, number, string][]} */ ([
  ["fg", "bg", 4.5, "正文"], ["fg", "panel", 4.5, "对话框与任务窗正文"],
  ["muted", "bg", 4.5, "次要说明（页面）"], ["muted", "panel", 4.5, "次要说明（对话框）"],
  ["err", "bg", 4.5, "错误与拦截原因（页面）"], ["err", "panel", 4.5, "错误与 role=alert（对话框）"],
  ["accent", "panel", 4.5, "官方精选徽标文字"], ["accent", "bg", 4.5, "官方精选徽标文字（页面）"],
  ["warn-fg", "warn-bg", 4.5, "高权限与在线服务提示、来源未验证徽标"],
  ["bg", "accent", 4.5, "可用更新计数"],
  ["focus", "bg", 3, "焦点环（页面）"], ["focus", "panel", 3, "焦点环（对话框）"],
  ["accent", "line", 3, "进度条填充对轨道"],
]);

export function report() {
  const th = themes();
  /** @type {{ theme: string, fg: string, bg: string, ratio: number, min: number, ok: boolean, where: string }[]} */
  const rows = [];
  for (const [name, t] of /** @type {[string, Record<string, string>][]} */ (Object.entries(th))) {
    for (const [f, b, min, where] of PAIRS) {
      const r = ratio(t[f], t[b]);
      rows.push({ theme: name, fg: `${f} ${t[f]}`, bg: `${b} ${t[b]}`, ratio: Math.round(r * 100) / 100, min, ok: r >= min, where });
    }
  }
  return rows;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const rows = report();
  const tsv = ["主题\t前景\t背景\t对比度\t要求\t结论\t用途", ...rows.map((r) => [r.theme, r.fg, r.bg, r.ratio.toFixed(2), r.min, r.ok ? "达标" : "不达标", r.where].join("\t"))].join("\n") + "\n";
  if (process.argv[2]) writeFileSync(process.argv[2], tsv); else process.stdout.write(tsv);
}
