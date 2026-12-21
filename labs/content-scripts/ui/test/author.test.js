// @ts-check
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { author, reduce, boundary, fixPrompt, missingSettings, safeField } from "../src/author.js";
import { renderAuthor } from "../src/render-author.js";

/** @type {{ name: string, text: string, result: import("../src/author.js").ImportResult }[]} */
const IMPORTS = JSON.parse(readFileSync(new URL("./fixtures/import.json", import.meta.url), "utf8"));
const imp = (/** @type {string} */ name) => { const c = IMPORTS.find((x) => x.name === name); if (!c) throw new Error(name); return c; };
/** @param {import("../src/author.js").AuthorState} s @param {import("../src/author.js").AuthorEvent[]} es */
const run = (s, es) => es.reduce(reduce, s);
/** paste the fixture text, then feed the host's real import outcome @param {string} name */
const pasteImport = (name) => [{ type: /** @type {const} */ ("paste"), text: imp(name).text }, { type: /** @type {const} */ ("imported"), result: imp(name).result }];

test("one click copies the whole spec, byte for byte, as a host write that is never a selection", () => {
  const DESIGN = process.env.CS_DESIGN_DIR;
  if (!DESIGN) throw new Error("CS_DESIGN_DIR is not set: point it at the private design copy (see RERUN.md)");
  const SPEC = readFileSync(`${DESIGN}/vPaste脚本生成规范.md`, "utf8");
  const s = reduce(author(), { type: "copySpec", spec: SPEC });
  assert.equal(s.clipboard.length, 1);
  assert.equal(s.clipboard[0].text, SPEC, "nothing appended: no system info, recents, installed list or settings");
  assert.equal(s.clipboard[0].host, true);
  assert.match(renderAuthor(author()), /复制生成规范<\/button><span id="copy-spec-note">会替换当前剪贴板内容/);
  assert.equal(s.starts, 0);
});

test("the boundary takes only one raw script and never guesses from a chat", () => {
  const trim = imp("k5:local.trim").text;
  assert.deepEqual(boundary(trim), { ok: true });
  assert.equal(boundary("抱歉，我不能生成这个脚本。").kind, "explanation");
  assert.match(/** @type {any} */ (boundary("好的，下面是脚本：\n" + trim)).message, /应从第 1 行开始，现在在第 2 行/);
  assert.equal(/** @type {any} */ (boundary("```javascript\n" + trim + "```\n")).kind, "notOne", "fences are document layout, not part of a script");
  // P9-05: a text that starts with the header goes to the host, which alone decides; a second
  // header line is kept as the hint shown if the host refuses (two scripts: pick none).
  assert.equal(/** @type {any} */ (boundary(trim + "\n" + trim)).hint?.kind, "notOne", "two scripts: pick none");
  assert.equal(boundary(" \n").ok, false);
  assert.equal(/** @type {any} */ (boundary("x".repeat(2_097_153))).kind, "limit");
  // The pasted draft is kept for editing when the boundary refuses it.
  const s = reduce(author(), { type: "paste", text: "说明文字" });
  assert.deepEqual([s.step, s.draft?.text, s.problem?.message], ["start", "说明文字", "这段内容是说明，未导入脚本"]);
});

test("all six K5 samples import through the host and preview everything before saving", () => {
  for (const c of IMPORTS.filter((x) => x.name.startsWith("k5:"))) {
    const s = run(author(), pasteImport(c.name));
    assert.equal(s.step, "preview", c.name);
    const html = renderAuthor(s);
    assert.ok(html.includes(`<pre tabindex="0" aria-label="完整代码">`), c.name);
    assert.ok(html.includes("async function run(ctx) {"), "full code shown");
    assert.equal(s.starts, 0, "paste and preview never run");
  }
  const mail = renderAuthor(run(author(), pasteImport("k5:example.mail")));
  assert.match(mail, /通过 mail\.demo 发送邮件（每封发送前预览确认）/);
  assert.match(mail, /会向外发送邮件，每封发送前会预览/);
  const tr = renderAuthor(run(author(), pasteImport("k5:example.translate")));
  assert.match(tr, /交给在线服务 translate\.demo 翻译/);
  assert.match(renderAuthor(run(author(), pasteImport("k5:local.trim"))), /无额外权限，只在本机计算/);
});

test("format errors keep the draft, point at line and column, and never touch the installed version", () => {
  let s = run(author(), [...pasteImport("k5:local.trim"), { type: "save" }]);
  const before = structuredClone(s.installed);
  s = run(s, pasteImport("bad-output"));
  assert.equal(s.step, "start");
  assert.equal(s.draft?.text, imp("bad-output").text);
  assert.match(s.problem?.message ?? "", /^第 2 行第 182 列：output 不支持，选择 copyText、replaceText、panel、saveFile、mailReceipt 之一$/);
  assert.deepEqual(s.installed, before);
  const html = renderAuthor(s);
  assert.match(html, /（第 2 行第 182 列）/);
  // Unknown keys come from the pasted text: only a fixed category is shown, never the key.
  const u = run(author(), pasteImport("unknown-field"));
  const alert = renderAuthor(u).match(/<div role="alert"[^]*?<\/div>/)?.[0] ?? "";
  assert.ok(alert.includes("清单含有未支持的字段") && !alert.includes("autorun"), "the user's own draft may show it; the diagnostic never echoes it");
  assert.match(u.problem?.message ?? "", /清单含有未支持的字段/);
  for (const name of ["dup-key", "extra-top-level", "eval-in-body"]) assert.equal(run(author(), pasteImport(name)).problem?.code, "FORMAT_INVALID", name);
});

test("an unsupported SDK can be kept only as a draft that cannot run", () => {
  let s = run(author(), pasteImport("sdk-1.9"));
  assert.equal(s.problem?.code, "SDK_UNSUPPORTED");
  assert.match(renderAuthor(s), /保存为不可运行草稿/);
  s = run(s, [{ type: "save" }, { type: "trial" }]);
  assert.equal(s.installed[0].runnable, false);
  assert.equal(s.trial, null);
  assert.ok(!renderAuthor(s).includes("试运行"));
});

test("saving registers a version only; 完成 means zero starts; replacing needs an explicit choice", () => {
  let s = run(author(), [...pasteImport("k5:local.trim"), { type: "save" }, { type: "done" }]);
  assert.deepEqual([s.step, s.starts, s.simulated, s.installed[0].trusted], ["done", 0, 0, false]);
  // A second version with the same id defaults to a new install, with the diff on show.
  s = run(s, pasteImport("trim-v2"));
  assert.equal(s.target, "new");
  const html = renderAuthor(s);
  assert.match(html, /替换已安装的 1\.0\.0（变化：version、完整代码）/);
  assert.match(html, /<input type="radio" name="target" value="new" checked>/);
  s = reduce(s, { type: "save" });
  assert.deepEqual(s.installed.map((x) => [x.install, x.version]), [["install-1", "1.0.0"], ["install-2", "1.1.0"]]);
  // Explicit replace of install-1 keeps the install identity and drops its secrets.
  s = run(s, [...pasteImport("trim-v2"), { type: "target", install: "install-1" }, { type: "save" }]);
  assert.deepEqual(s.installed.map((x) => [x.install, x.version]), [["install-1", "1.1.0"], ["install-2", "1.1.0"]]);
  // Another script's install cannot be the replace target.
  const other = run(author(), [...pasteImport("k5:local.compare"), { type: "save" }, ...pasteImport("k5:local.trim"), { type: "target", install: "install-1" }]);
  assert.equal(other.target, "new");
  // Cancel and back-to-edit leave the installed list alone.
  const c = run(author(), [...pasteImport("k5:local.trim"), { type: "cancel" }]);
  assert.deepEqual([c.installed, c.draft, c.step], [[], null, "start"]);
});

test("the optional trial is simulation only and lists what it did not test", () => {
  let s = run(author(), [...pasteImport("k5:example.mail"), { type: "save" }, { type: "trial" }]);
  assert.equal(s.trial?.mode, "模拟");
  assert.ok(s.trial?.rehearsed.includes("mail.send（假回执）"));
  assert.ok(s.trial?.untested.includes("真实网络与凭据"));
  assert.deepEqual([s.starts, s.simulated], [0, 1]);
  assert.match(renderAuthor(s), /<p>模拟<\/p>/);
});

test("settings: ordinary fields fill in, secrets only show their state and never enter the form", () => {
  let s = run(author(), [...pasteImport("k5:example.translate"), { type: "save" }]);
  assert.deepEqual(missingSettings(s, "install-1"), ["token"]);
  assert.match(renderAuthor(s), /翻译服务凭据：未配置<button type="button">绑定账号<\/button>/);
  s = reduce(s, { type: "setSetting", key: "token", value: "sk-should-not-store" });
  assert.deepEqual(s.settings, {}, "a secret cannot be typed into the ordinary form");
  assert.ok(!JSON.stringify(s).includes("sk-should-not-store"));
  s = reduce(s, { type: "secretBound", key: "token" });
  assert.deepEqual(missingSettings(s, "install-1"), []);
  s = reduce(s, { type: "secretStale", key: "token" });
  assert.match(renderAuthor(s), /翻译服务凭据：需重绑/);
});

test("repair prompt: only host facts; local guidance instead for errors that are not the script's", () => {
  // The design's own example.
  let s = run(author(), [...pasteImport("k5:local.compare"), { type: "save" }, { type: "runFailed", stage: "结果检查", code: "RESULT_INVALID", output: "panel" }, { type: "previewFix" }]);
  assert.equal(s.fix?.text, "请依照 vPaste 脚本格式 1、SDK 1.0 判断下列问题。\n校验阶段为结果检查，错误码 RESULT_INVALID。\n声明输出为 panel，items 应为非空数组，发现返回类型不符。\n可修复时只返回一段完整脚本，递增版本，不附解释。不可行时只解释原因。\n不要扩大权限、改变输出目的或猜测未列出的能力。信息不足请先提问。");
  // Extras are the user's own ticked lines and can be removed before copying.
  s = run(s, [{ type: "addExtra", label: "虚构复现", text: "输入 abc 后点运行" }, { type: "addExtra", label: "补充", text: "删掉这条" }, { type: "toggleExtra", index: 1 }, { type: "copyFix" }]);
  assert.equal(s.clipboard.at(-1)?.text.split("\n").at(-1), "虚构复现：输入 abc 后点运行");
  assert.ok(!s.clipboard.at(-1)?.text.includes("删掉这条"));
  // Excluded by default: script name, input, paths, body, unknown keys.
  const f = run(author(), [...pasteImport("unknown-field"), { type: "previewFix" }]).fix?.text ?? "";
  for (const banned of ["autorun", "去掉首尾空白", "local.trim", "async function", "/home", "trim()"]) assert.ok(!f.includes(banned), banned);
  assert.match(f, /第 2 行第 264 列清单含有未支持的字段。/);
  assert.match(fixPrompt({ stage: "格式", code: "FORMAT_INVALID", field: "/output", line: 2, column: 182, message: "", fixable: true }), /output 不支持，可选 copyText/);
  assert.equal(safeField("/permissions/0/service"), "/permissions/0/service");
  assert.equal(safeField("/permissions/0/../secret"), null);
  // F-08: dependency and asset keys are echoed; keys the contract never accepts are not.
  assert.equal(safeField("/dependencies/0/version"), "/dependencies/0/version");
  assert.equal(safeField("/assets/1/sha256"), "/assets/1/sha256");
  assert.equal(safeField("/dependencies/0/minimum"), null);
  assert.equal(safeField("/assets/0/digest"), null);
  for (const code of ["CAPABILITY_MISSING", "INPUT_CHANGED", "CANCELLED", "EFFECT_UNKNOWN"]) {
    const l = run(author(), [{ type: "runFailed", stage: "运行", code }, { type: "previewFix" }]);
    assert.deepEqual([l.problem?.fixable, l.fix], [false, null], code);
    assert.ok(!renderAuthor(l).includes("预览修复提示词"), code);
  }
});
