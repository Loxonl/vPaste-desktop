// @ts-check
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { library, reduce, curated, updates, blocked, freshness, SHARE_NOTE } from "../src/library.js";
import { renderLibrary } from "../src/render-library.js";

/** The catalog the real gate and publisher produced (work order 50), already verified by the host. */
const CAT = JSON.parse(readFileSync(new URL("./fixtures/catalog.json", import.meta.url), "utf8")).signed;
/** @type {{ name: string, text: string, result: any }[]} */
const IMPORTS = JSON.parse(readFileSync(new URL("./fixtures/import.json", import.meta.url), "utf8"));
const imp = (/** @type {string} */ n) => /** @type {any} */ (IMPORTS.find((x) => x.name === n));
const NOW = 1_800_000_000;
const entry = (/** @type {string} */ id, /** @type {string} */ v) => CAT.entries.find((/** @type {any} */ e) => e.id === id && e.version === v);
/** @param {import("../src/library.js").LibraryState} s @param {import("../src/library.js").LibraryEvent[]} es */
const run = (s, es) => es.reduce(reduce, s);

/** @param {string} id @param {string} v @param {Partial<import("../src/library.js").Install>} [more] @returns {import("../src/library.js").Install} */
function curatedInstall(id, v, more = {}) {
  const e = entry(id, v);
  return { install: `c-${id}`, origin: "curated", source: "official", id, name: e.name, version: v, digest: e.canonicalSha256, previous: null, disabled: null, grants: ["ui"], secrets: ["token"], settings: {}, text: "", running: 0, ...more };
}
/** @param {string} name @param {string} inst @returns {import("../src/library.js").Install} */
function localInstall(name, inst, origin = /** @type {"local" | "private"} */ ("local")) {
  const r = imp(name).result;
  return { install: inst, origin, id: r.manifest.id, name: r.manifest.name, version: r.manifest.version, digest: r.digest, previous: null, disabled: null, grants: [], secrets: [], settings: {}, text: r.canonical, running: 0 };
}

test("the curated tab lists the newest installable version and keeps author and review apart", () => {
  const s = library({ catalog: CAT, now: NOW, lastCheck: NOW - 60 });
  const ids = curated(s).map((e) => `${e.id}@${e.version}`).sort();
  assert.deepEqual(ids, ["example.crop@1.0.0", "example.pdf@1.0.0", "example.translate@1.0.0", "local.trim@1.1.0"], "delisted and revoked entries are not offered");
  const html = renderLibrary(reduce(s, { type: "tab", tab: "curated" }));
  assert.match(html, /<dt>作者<\/dt><dd>author-a<\/dd><dt>审核<\/dt><dd>已通过 · 2026-12-14 · 版本 1\.1\.0<\/dd>/);
  assert.deepEqual(curated(reduce(s, { type: "search", query: "PDF" })).map((e) => e.id).length <= 1, true);
  assert.equal(curated(reduce(s, { type: "search", query: "不存在的名字" })).length, 0);
});

test("installing a curated version previews it, runs nothing and is its own install", () => {
  let s = library({ catalog: CAT, now: NOW, lastCheck: NOW });
  s = run(s, [{ type: "tab", tab: "curated" }, { type: "installEntry", source: "official", id: "example.translate" }]);
  const html = renderLibrary(s);
  assert.match(html, /role="dialog"/);
  assert.match(html, /<dt>审核<\/dt><dd>reviewer-b · 2026-12-14<\/dd>/);
  assert.match(html, /<dt>服务<\/dt><dd>translate\.demo<\/dd>/);
  assert.match(html, /安装不会运行脚本/);
  s = reduce(s, { type: "confirm" });
  assert.equal(s.installs.length, 1);
  assert.equal(s.installs[0].origin, "curated");
  assert.equal(s.runs, 0);
  assert.equal(s.notice, "已安装此版本，需要时再运行");
  // Expired proof: no new install.
  const late = run(library({ catalog: CAT, now: CAT.expires + 1, lastCheck: NOW }), [{ type: "installEntry", source: "official", id: "example.translate" }]);
  assert.equal(late.dialog?.kind === "install" && late.dialog.problem, "精选证明已过期，联网刷新后才能安装");
  assert.equal(reduce(late, { type: "confirm" }).installs.length, 0);
});

test("an update shows the difference, switches only after the host confirms and drops grants", () => {
  let s = library({ installs: [curatedInstall("local.trim", "1.0.0")], catalog: CAT, now: NOW, lastCheck: NOW });
  assert.equal(updates(s).length, 1);
  assert.match(renderLibrary(s), /aria-label="1 个可用更新"/);
  s = run(s, [{ type: "tab", tab: "updates" }, { type: "update", install: "c-local.trim" }]);
  assert.equal(s.dialog?.kind, "update");
  s = reduce(s, { type: "confirm" });
  assert.equal(s.dialog?.kind === "update" && s.dialog.pending, true);
  assert.equal(s.installs[0].version, "1.0.0", "nothing switches before the host reports");
  const failed = reduce(s, { type: "switched", ok: false });
  assert.equal(failed.installs[0].version, "1.0.0");
  assert.equal(failed.notice, "更新没有完成，仍在使用 1.0.0");
  s = reduce(s, { type: "switched", ok: true });
  const i = s.installs[0];
  assert.deepEqual([i.version, i.previous?.version, i.grants.length, i.secrets.length], ["1.1.0", "1.0.0", 0, 0]);
});

test("a newer catalog keeps the target being confirmed, but a revoked target voids it", () => {
  const base = run(library({ installs: [curatedInstall("local.trim", "1.0.0")], catalog: CAT, now: NOW, lastCheck: NOW }), [{ type: "update", install: "c-local.trim" }]);
  const v12 = { ...entry("local.trim", "1.1.0"), version: "1.2.0", unit: "f".repeat(64), canonicalSha256: "e".repeat(64) };
  const s = reduce(base, { type: "catalog", catalog: { ...CAT, revision: 4, entries: [...CAT.entries, v12] }, now: NOW + 5 });
  assert.equal(s.dialog?.kind === "update" && s.dialog.entry.version, "1.1.0");
  assert.equal(s.dialog?.kind === "update" && s.dialog.problem, null);
  const r = reduce(base, { type: "catalog", catalog: { ...CAT, revision: 4, revoked: [...CAT.revoked, { source: "official", id: "local.trim", version: "1.1.0" }] }, now: NOW + 5 });
  assert.equal(r.dialog?.kind === "update" && r.dialog.problem, "目标版本已变化或被撤回，请重新查看");
  assert.equal(reduce(r, { type: "confirm" }).dialog?.kind === "update" && reduce(r, { type: "confirm" }).dialog?.pending, false);
});

test("rollback is a separate choice, checked against revocation and expiry", () => {
  const prev = { version: "1.0.0", digest: entry("local.trim", "1.0.0").canonicalSha256 };
  let s = library({ installs: [curatedInstall("local.trim", "1.1.0", { previous: prev, digest: entry("local.trim", "1.1.0").canonicalSha256 })], catalog: CAT, now: NOW, lastCheck: NOW });
  s = run(s, [{ type: "rollback", install: "c-local.trim" }]);
  assert.match(renderLibrary(s), /回退是一次单独的版本选择/);
  s = reduce(s, { type: "confirm" });
  const i = s.installs[0];
  assert.deepEqual([i.version, i.previous?.version, i.deferred, i.grants.length], ["1.0.0", "1.1.0", "1.1.0", 0]);
  assert.equal(updates(s).length, 1, "the next check can still offer the newer version");
  assert.match(renderLibrary(reduce(s, { type: "tab", tab: "updates" })), /1\.0\.0 → 1\.1\.0 · 已暂缓/);

  const revokedPrev = { ...CAT, revoked: [...CAT.revoked, { source: "official", id: "local.trim", version: "1.0.0" }] };
  let r = library({ installs: [curatedInstall("local.trim", "1.1.0", { previous: prev })], catalog: revokedPrev, now: NOW, lastCheck: NOW });
  r = run(r, [{ type: "rollback", install: "c-local.trim" }, { type: "confirm" }]);
  assert.equal(r.installs[0].version, "1.1.0");
  assert.equal(r.dialog?.kind === "rollback" && r.dialog.problem, "1.0.0 已撤回，不能回退到这个版本");
  let x = library({ installs: [curatedInstall("local.trim", "1.1.0", { previous: prev })], catalog: CAT, now: CAT.expires, lastCheck: NOW });
  x = run(x, [{ type: "rollback", install: "c-local.trim" }]);
  assert.equal(x.dialog?.kind === "rollback" && x.dialog.problem, "精选证明已过期，联网刷新后才能回退");
  const none = run(library({ installs: [localInstall("k5:local.trim", "p1")], now: NOW }), [{ type: "rollback", install: "p1" }]);
  assert.equal(none.dialog?.kind === "rollback" && none.dialog.problem, "没有可回退的已验证版本");
});

test("revocation, risk disable and lifts apply on receipt and explain themselves", () => {
  const trim = localInstall("k5:local.trim", "p-trim", "private");
  let s = library({ installs: [curatedInstall("example.mail", "1.0.0"), trim, localInstall("k5:local.compare", "p-cmp")], catalog: { ...CAT, revoked: [] }, now: NOW, lastCheck: NOW });
  s = reduce(s, { type: "catalog", catalog: CAT, now: NOW + 1 });
  assert.equal(s.installs[0].disabled, "revoked");
  assert.match(String(blocked(s, s.installs[0])), /^发布已撤回/);
  assert.equal(s.installs[1].disabled, null, "a private copy does not inherit a release revocation");
  s = reduce(s, { type: "catalog", catalog: { ...CAT, revision: 4, riskDisabled: [trim.digest] }, now: NOW + 2 });
  assert.equal(s.installs[1].disabled, "risk");
  assert.equal(s.installs[2].disabled, null);
  assert.match(renderLibrary(s), /内容风险禁用/);
  s = reduce(s, { type: "disable", install: "p-trim", on: false });
  assert.equal(s.installs[1].disabled, "risk", "the user cannot switch a risk disable off");
  s = reduce(s, { type: "catalog", catalog: { ...CAT, revision: 5, lifted: [trim.digest] }, now: NOW + 3 });
  assert.equal(s.installs[1].disabled, null);
});

test("sharing copies only the stored package and blocks suspected secrets", () => {
  const tr = localInstall("k5:example.translate", "p-tr");
  let s = library({ installs: [{ ...tr, settings: { note: "我的备注" }, secrets: ["token"], grants: ["process.translate"] }], now: NOW });
  s = reduce(s, { type: "share", install: "p-tr" });
  assert.deepEqual(s.clipboard, [{ text: tr.text, host: true }]);
  assert.equal(s.notice, SHARE_NOTE);
  assert.ok(!s.clipboard[0].text.includes("我的备注"));
  const leaky = { ...tr, install: "p-leak", text: tr.text.replace("async function run(ctx) {", "async function run(ctx) {\n  const k = \"sk-abcdefghijklmnopqrstuvwx\";") };
  const b = reduce(library({ installs: [leaky], now: NOW }), { type: "share", install: "p-leak" });
  assert.equal(b.clipboard.length, 0);
  assert.equal(b.dialog?.kind, "shareBlocked");
});

test("delete is three separate choices and waits for running tasks", () => {
  const a = { ...localInstall("k5:example.translate", "a"), settings: { note: "x" }, secrets: ["token"], running: 1 };
  const b = localInstall("k5:local.trim", "b");
  let s = run(library({ installs: [a, b], now: NOW }), [{ type: "remove", install: "a" }, { type: "confirm" }]);
  assert.equal(s.dialog?.kind === "remove" && s.dialog.problem, "请选择要删除的内容");
  s = run(s, [{ type: "removeToggle", part: "script" }, { type: "confirm" }]);
  assert.equal(s.dialog?.kind === "remove" && s.dialog.problem, "先结束这个脚本进行中的任务");
  s = run(s, [{ type: "removeToggle", part: "script" }, { type: "removeToggle", part: "secrets" }, { type: "confirm" }]);
  assert.deepEqual([s.installs.length, s.installs[0].secrets.length, s.installs[0].settings.note], [2, 0, "x"]);
  assert.equal(s.notice, "已删除凭据绑定。剪贴板历史和其他脚本未受影响");
  s = run(s, [{ type: "remove", install: "b" }, { type: "removeToggle", part: "script" }, { type: "confirm" }]);
  assert.deepEqual(s.installs.map((i) => i.install), ["a"]);
});

test("imports preview without running and always become new private installs", () => {
  let s = library({ installs: [curatedInstall("local.trim", "1.1.0")], catalog: CAT, now: NOW, lastCheck: NOW });
  const t = imp("k5:local.trim");
  s = reduce(s, { type: "import", text: t.text, result: t.result });
  assert.match(renderLibrary(s), /来源未验证。即使名称或 ID 与精选相同/);
  s = run(s, [{ type: "confirm" }, { type: "import", text: t.text, result: t.result }, { type: "confirm" }]);
  assert.deepEqual(s.installs.map((i) => `${i.origin}:${i.id}`), ["curated:local.trim", "private:local.trim", "private:local.trim"]);
  assert.notEqual(s.installs[1].install, s.installs[2].install);
  assert.equal(s.runs, 0);
  const bad = imp("bad-output");
  const b = run(library({ now: NOW }), [{ type: "import", text: bad.text, result: bad.result }]);
  assert.match(renderLibrary(b), /格式不合规：\/output（第 2 行）/);
  assert.equal(reduce(b, { type: "confirm" }).installs.length, 0);
});

test("offline, never checked and expired states are explained; local scripts keep working", () => {
  assert.equal(freshness(library({ now: NOW })), "尚未检查精选目录。已安装的脚本离线也能使用");
  const off = library({ catalog: CAT, now: NOW + 3600, lastCheck: NOW, online: false });
  assert.equal(freshness(off), "离线 · 上次成功检查 2027-01-15 08:00 UTC。之后的撤回和风险通知还看不到");
  const exp = library({ installs: [curatedInstall("local.trim", "1.1.0"), localInstall("k5:local.trim", "p")], catalog: CAT, now: CAT.expires, lastCheck: NOW, online: false });
  assert.match(freshness(exp), /^精选证明已过期/);
  assert.match(String(blocked(exp, exp.installs[0])), /^精选证明已过期/);
  assert.equal(blocked(exp, exp.installs[1]), null);
  assert.match(renderLibrary(library({ now: NOW })), /还没有脚本。可以新建、导入文本或单个 \.vpscript 文件/);
});

test("tabs follow the keyboard, Escape cancels, and the markup is accessible and escaped", () => {
  let s = library({ installs: [{ ...localInstall("k5:local.trim", "p"), name: "<b>x</b>" }], catalog: CAT, now: NOW, lastCheck: NOW });
  s = run(s, [{ type: "key", key: "ArrowRight" }]);
  assert.equal(s.tab, "curated");
  s = run(s, [{ type: "key", key: "ArrowLeft" }, { type: "key", key: "ArrowLeft" }]);
  assert.equal(s.tab, "updates");
  s = run(s, [{ type: "key", key: "Home" }, { type: "source", install: "p" }, { type: "key", key: "ArrowRight" }]);
  assert.equal(s.tab, "mine", "arrows do nothing behind a dialog");
  s = reduce(s, { type: "key", key: "Escape" });
  assert.equal(s.dialog, null);
  assert.deepEqual(s.log, ["escape:cancel"]);
  const html = renderLibrary(s);
  assert.match(html, /role="tablist"/);
  assert.match(html, /<button type="button" role="tab" id="tab-mine" aria-controls="panel-mine" aria-selected="true" tabindex="0" data-focused="true">/);
  assert.match(html, /id="tab-curated" aria-controls="panel-curated" aria-selected="false" tabindex="-1"/);
  assert.match(html, /&lt;b&gt;x&lt;\/b&gt;/);
  assert.ok(!html.includes("<b>x</b>"));
  assert.match(html, /cs-origin-local">本机创建/);
  assert.ok(!html.includes("cs-origin-curated"), "no curated badge on a local script");
  assert.ok(!/<script|\son[a-z]+=/i.test(html));
});
