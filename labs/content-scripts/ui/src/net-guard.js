// @ts-check
/**
 * P24-05: markup that could make a view reach the network on its own when it is shown. A
 * history card or preview shows a link as text only; nothing in a host view may load or
 * prefetch a remote resource, so a link the user never copied causes no request by being
 * displayed. Bound images use `res:` references, which the host resolves locally.
 */
// R06 (S10): an attribute value may be written in double quotes, single quotes or without
// quotes (HTML attribute syntax). `val(not)` matches any of the three; `not` is a lookahead body
// that must fail at the value's first character (local references stay allowed).
const val = (/** @type {string} */ not) => `(?:"(?!${not})[^"]*"|'(?!${not})[^']*'|(?!${not}|["'])[^\\s>"'=\`]+)`;
const LOCAL = "res:|#";
// Only inside a start tag: escaped text such as "&lt;img src=…" in a card is not markup.
const IN_TAG = "(?<=<[a-z][^<>]*)";
const RULES = /** @type {[string, RegExp][]} */ ([
  ["src", new RegExp(`${IN_TAG}\\s(?:src|srcset|poster|data|background|formaction|action|ping|xlink:href)\\s*=\\s*${val(LOCAL)}`, "i")],
  ["href-remote", new RegExp(`${IN_TAG}\\shref\\s*=\\s*["']?(?:[a-z][a-z0-9+.-]*:)?\\/\\/`, "i")],
  ["href-scheme", new RegExp(`${IN_TAG}\\shref\\s*=\\s*["']?(?!#)[a-z][a-z0-9+.-]*:`, "i")],
  ["css-url", /(?<=<[a-z][^<>]*)\sstyle\s*=\s*(?:"[^"]*|'[^']*|[^\s>]*)url\(\s*['"]?(?!res:|#)/i],
  ["style-url", /<style[\s>][^<]*url\(\s*['"]?(?!res:|#)/i],
  ["tag", /<(?:img|iframe|frame|embed|object|link|script|video|audio|source|track|meta\s+http-equiv)(?=[\s>/])/i],
  ["import", /@import\b/i],
]);

/** The rules a rendered view breaks, each [rule, excerpt]. @param {string} html */
export function networkMarkup(html) {
  /** @type {[string, string][]} */ const out = [];
  for (const [name, re] of RULES) {
    const g = new RegExp(re.source, re.flags.includes("g") ? re.flags : re.flags + "g");
    for (const m of html.matchAll(g)) out.push([name, html.slice(Math.max(0, (m.index ?? 0) - 20), (m.index ?? 0) + m[0].length + 20)]);
  }
  return out;
}
