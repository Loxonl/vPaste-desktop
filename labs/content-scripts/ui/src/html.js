// @ts-check
/** Minimal HTML helpers. Every dynamic string goes through `esc`; nothing is ever passed raw. */

/** @param {unknown} s */
export function esc(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c] ?? c);
}

/**
 * @param {string} tag
 * @param {Record<string, string | number | boolean | null | undefined>} attrs
 * @param {string} [inner] already-escaped inner HTML
 */
export function el(tag, attrs, inner = "") {
  const a = Object.entries(attrs)
    .filter(([, v]) => v !== false && v !== null && v !== undefined)
    .map(([k, v]) => (v === true ? ` ${k}` : ` ${k}="${esc(v)}"`))
    .join("");
  // Void elements take no end tag (an end tag is a parse error the browser drops).
  return VOID.has(tag) ? `<${tag}${a}>` : `<${tag}${a}>${inner}</${tag}>`;
}
const VOID = new Set(["input", "img", "br", "hr", "meta", "link"]);
