// @ts-check
// R06 (S10): synthetic loading markup in the three legal attribute forms (shared by the test and tools/netcheck.js).
/** Each loading markup in the three legal attribute forms. */
export const LOADING = [
  ["img src", (/** @type {string} */ q) => `<img src=${q}https://x.test/a${q}>`],
  ["iframe src", (q) => `<iframe SRC = ${q}https://x.test/f${q}></iframe>`],
  ["a href", (q) => `<a href=${q}https://x.test/p${q}>x</a>`],
  ["a href //", (q) => `<a href=${q}//x.test/p${q}>x</a>`],
  ["link href", (q) => `<link rel=${q}prefetch${q} href=${q}https://x.test/c${q}>`],
  ["form action", (q) => `<form action=${q}https://x.test/s${q}></form>`],
  ["a ping", (q) => `<a ping=${q}https://x.test/t${q} href=${q}#a${q}>x</a>`],
  ["style url", (q) => q === "" ? `<div style=background:url(https://x.test/b)>x</div>` : `<div style=${q}background:url(https://x.test/b)${q}>x</div>`],
  ["video poster", (q) => `<video poster=${q}https://x.test/v${q}></video>`],
];
export const LOCAL = [
  (/** @type {string} */ q) => `<a href=${q}#top${q}>x</a>`,
  (q) => `<span data-ref=${q}res:abc${q}>x</span>`,
  (q) => `<p title=${q}https://x.test shown as text${q}>https://x.test</p>`,
];

