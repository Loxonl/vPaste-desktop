// @ts-check
/** P44 (研究 A12): the pack dialog, and the sample pack the host wrote (fixtures/sample.vppack.json). */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { packDialog, reduce } from "../src/pack.js";
import { renderPack } from "../src/render-personal.js";

const RAW = readFileSync(new URL("./fixtures/sample.vppack.json", import.meta.url), "utf8").trim();
const PACK = JSON.parse(RAW);
const run = (/** @type {any} */ s, /** @type {any[]} */ es) => es.reduce(reduce, s);

test("the sample pack: versioned, every part listed with its digest, nothing sensitive", () => {
  assert.equal(PACK.format, "vpaste-personal-pack");
  assert.equal(PACK.version, 1);
  assert.deepEqual(PACK.manifest.map((/** @type {any} */ m) => m.name).sort(), Object.keys(PACK.files).sort());
  /** Canonical JSON as the host writes it (sorted keys; these parts hold only strings, small integers and booleans). @param {any} v @returns {string} */
  const canon = (v) => v === null || typeof v !== "object" ? JSON.stringify(v) : Array.isArray(v) ? `[${v.map(canon).join(",")}]`
    : `{${Object.keys(v).sort().map((k) => `${JSON.stringify(k)}:${canon(v[k])}`).join(",")}}`;
  for (const m of PACK.manifest) assert.equal(createHash("sha256").update(canon(PACK.files[m.name])).digest("hex"), m.sha256, m.name);
  for (const bad of ["acct", "credential", "grant", "a-tidy", "/tmp/", "history"]) assert.ok(!RAW.includes(bad), bad);
  assert.ok(PACK.files.presets.every((/** @type {any} */ p) => Object.values(p.overrides).every((v) => typeof v === "boolean" || typeof v === "string")));
});

test("export: optional parts only when ticked, with the plain-text warning", () => {
  let s = packDialog();
  assert.doesNotMatch(renderPack(s), /明文保存/);
  s = run(s, [{ type: "tick", what: "samples" }]);
  assert.match(renderPack(s), /明文保存/);
  s = run(s, [{ type: "export" }]);
  assert.deepEqual(s.outbound, [{ export: { samples: true, glossaries: false, sources: false } }]);
  assert.match(renderPack(s), /不会导出：凭据、账号、文件路径/);
});

test("import: check first, skip by default, receipt", () => {
  let s = run(packDialog(), [{ type: "checked", notes: ["脚本 3（example.blanklines）：本机没有同来源的安装，资料将以未绑定方式保留，不会下载或安装"] }]);
  assert.match(renderPack(s), /不会下载或安装/);
  s = run(s, [{ type: "import" }]);
  assert.deepEqual(s.outbound, [{ import: "skip" }]);
  s = run(s, [{ type: "done", receipt: { presets: 2, samples: 2, glossaries: 2, bindings: 2, aliases: 2, unbound: 1, skipped: 0, needs_check: 0, sources_for_review: 0 } }]);
  assert.match(renderPack(s), /导入完成：常用动作 2，样例 2，词表 2，词表绑定 2，别名 2，未绑定资料包 1/);
  assert.match(renderPack(run(packDialog(), [{ type: "failed", error: "导入没有完成，本机资料未改动" }])), /本机资料未改动/);
});
