// P10-03: an update while a task still runs on the old version. The page says, before and
// after the switch, that the running task finishes on the version it started with (the host
// keeps that version's bytes until the task ends: catalog/tests/running_update.rs).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { library, reduce } from "../src/library.js";
import { renderLibrary } from "../src/render-library.js";

const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
const NOW = 1_800_000_000;
const e = CAT.entries.find((/** @type {any} */ x) => x.id === "local.trim" && x.version === "1.0.0");
/** @param {number} running */
const start = (running) => library({ installs: [{ install: "c-trim", origin: "curated", source: "official", id: "local.trim", name: e.name, version: "1.0.0",
  digest: e.canonicalSha256, previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: "", running }], catalog: CAT, now: NOW, lastCheck: NOW });
/** @param {any} s @param {any[]} es */
const run = (s, es) => es.reduce(reduce, s);

test("the update dialog says a running task finishes on the old version", () => {
  const s = run(start(2), [{ type: "tab", tab: "updates" }, { type: "update", install: "c-trim" }]);
  assert.match(renderLibrary(s), /进行中的 2 个任务继续用 1\.0\.0 完成，之后的运行使用 1\.1\.0/);
  assert.doesNotMatch(renderLibrary(run(start(0), [{ type: "tab", tab: "updates" }, { type: "update", install: "c-trim" }])), /进行中的/);
});

test("after the switch the running count stays and the notice names the old version", () => {
  const s = run(start(1), [{ type: "tab", tab: "updates" }, { type: "update", install: "c-trim" }, { type: "confirm" }, { type: "switched", ok: true }]);
  assert.equal(s.installs[0].version, "1.1.0");
  assert.equal(s.installs[0].running, 1, "the task is not cancelled by the update");
  assert.match(s.notice ?? "", /^已更新到 1\.1\.0/);
  assert.match(s.notice ?? "", /进行中的 1 个任务继续用 1\.0\.0 完成/);
  const none = run(start(0), [{ type: "tab", tab: "updates" }, { type: "update", install: "c-trim" }, { type: "confirm" }, { type: "switched", ok: true }]);
  assert.doesNotMatch(none.notice ?? "", /进行中/);
});
