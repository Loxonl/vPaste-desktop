// X-P26-2: the library page must remember a revocation the way the host does
// (catalog/tests/trust_rotation.rs "a revocation is remembered when a later catalog leaves it
// out"): a later catalog that no longer carries the notice does not make the revoked version
// startable, offered or a rollback target again. (Across restarts the host keeps the list;
// the page is fed from it.)
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { library, reduce, curated, blocked } from "../src/library.js";
import { renderLibrary } from "../src/render-library.js";

const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
const NOW = 1_800_000_000;
const entry = (/** @type {string} */ id, /** @type {string} */ v) => CAT.entries.find((/** @type {any} */ e) => e.id === id && e.version === v);
/** @param {string} id @param {string} v @param {any} [more] @returns {any} */
const cur = (id, v, more = {}) => ({ install: `c-${id}`, origin: "curated", source: "official", id, name: entry(id, v).name, version: v, digest: entry(id, v).canonicalSha256,
  previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: "", running: 0, ...more });
const trimmed = (/** @type {number} */ rev) => ({ ...CAT, revision: rev, revoked: CAT.revoked.filter((/** @type {any} */ r) => !(r.id === "example.mail" && r.version === "1.0.0")) });

test("x-p26-2: a later catalog without the notice does not bring a revoked install back", () => {
  assert.ok(CAT.revoked.some((/** @type {any} */ r) => r.id === "example.mail" && r.version === "1.0.0"), "fixture: example.mail 1.0.0 is revoked");
  let s = library({ installs: [cur("example.mail", "1.0.0")], catalog: null, now: NOW });
  s = reduce(s, { type: "catalog", catalog: CAT, now: NOW + 1 });
  assert.equal(s.installs[0].disabled, "revoked");
  s = reduce(s, { type: "catalog", catalog: trimmed(CAT.revision + 1), now: NOW + 2 });
  assert.equal(s.installs[0].disabled, "revoked", "the notice is gone from the newer catalog, the revocation is not");
  assert.match(String(blocked(s, s.installs[0])), /^发布已撤回/);
  assert.match(renderLibrary(s), /发布已撤回/);
});

test("x-p26-2: a remembered revocation still blocks a rollback to that version and a fresh install of it", () => {
  const prev = { version: "1.0.0", digest: entry("local.trim", "1.0.0").canonicalSha256 };
  const rev = { ...CAT, revision: CAT.revision + 1, revoked: [...CAT.revoked, { source: "official", id: "local.trim", version: "1.0.0" }] };
  let s = library({ installs: [cur("local.trim", "1.1.0", { previous: prev })], catalog: CAT, now: NOW, lastCheck: NOW });
  s = reduce(s, { type: "catalog", catalog: rev, now: NOW + 1 });
  s = reduce(s, { type: "catalog", catalog: { ...CAT, revision: CAT.revision + 2 }, now: NOW + 2 });
  s = reduce(s, { type: "rollback", install: "c-local.trim" });
  assert.equal(s.dialog?.kind === "rollback" && s.dialog.problem, "1.0.0 已撤回，不能回退到这个版本");
  assert.ok(!curated(s).some((/** @type {any} */ e) => e.id === "local.trim" && e.version === "1.0.0"), "not offered for a fresh install either");
});
