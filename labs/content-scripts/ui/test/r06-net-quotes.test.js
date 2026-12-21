// @ts-check
/**
 * R06 (S10): the network guard must see loading markup however the attribute is written:
 * double quotes, single quotes or no quotes, with or without spaces around "=" and in any
 * letter case. Local references (res:, #) stay allowed in every form. The jsdom request count
 * for the same synthetic pages is tools/netcheck.js (S10 section).
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { networkMarkup } from "../src/net-guard.js";

import { LOADING, LOCAL } from "./net-forms.js";

test("every loading markup is seen in double, single and unquoted form", () => {
  const missed = [];
  for (const [name, mk] of LOADING) for (const q of ['"', "'", ""]) {
    const html = /** @type {(q: string) => string} */ (mk)(q);
    if (networkMarkup(html).length === 0) missed.push(`${name} [${q || "unquoted"}] ${html}`);
  }
  assert.deepEqual(missed, []);
});

test("local references and links shown as text stay allowed in every form", () => {
  for (const mk of LOCAL) for (const q of ['"', "'", ""]) {
    const html = mk(q);
    // An unquoted title with spaces is not valid HTML for one attribute; skip that form only.
    if (q === "" && html.includes("shown as text")) continue;
    assert.deepEqual(networkMarkup(html), [], html);
  }
});
