// @ts-check
// P24-05: links that reached history without the user copying them (a page, a mail, a
// selection) are shown as text in every view the user can reach; no view carries markup that
// would load, prefetch or ping a remote resource. The jsdom check with a counting resource
// loader is tools/netcheck.js (not a dependency of the test run).
import { test } from "node:test";
import assert from "node:assert/strict";
import { networkMarkup } from "../src/net-guard.js";
import { views } from "./net-views.js";
test("no reachable view carries markup that reaches the network on its own", () => {
  const all = views();
  assert.ok(all.length > 10);
  for (const [i, html] of all.entries()) assert.deepEqual(networkMarkup(html), [], `view ${i}`);
  const main = all.at(-1) ?? "";
  assert.match(main, /https:\/\/example\.test\/track\?id=1/, "the link is shown as text");
  assert.match(main, /&lt;img src=/, "markup in a card is escaped");
});

test("the guard itself sees each kind of loading markup", () => {
  for (const bad of ['<img src="https://x.test/a">', '<a href="https://x.test">x</a>', '<a href="//x.test">x</a>', '<div style="background:url(https://x.test/a)">',
    '<link rel="prefetch" href="https://x.test">', '<style>p{background:url(https://x.test/a)}</style>', '<iframe src="https://x.test"></iframe>', '<form action="https://x.test">', '<a ping="https://x.test" href="#">'])
    assert.notDeepEqual(networkMarkup(bad), [], bad);
  for (const ok of ['<a href="#x">x</a>', '<img-like data-ref="res:abc">', '<p>https://x.test</p>']) assert.deepEqual(networkMarkup(ok), [], ok);
});
