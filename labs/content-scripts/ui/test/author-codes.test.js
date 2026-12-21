// @ts-check
// P9-01: every error code the host can report has an owner in the author UI. Only the
// script's own mistakes get a repair prompt for the external AI; a disk, service, link or
// user decision gets local guidance and never a prompt that asks the AI to "fix" it.
import { test } from "node:test";
import assert from "node:assert/strict";
import { author, reduce, CODE_OWNER, importMessage } from "../src/author.js";
import { renderAuthor } from "../src/render-author.js";

const ALL = ["FORMAT_INVALID", "SDK_UNSUPPORTED", "LIMIT_EXCEEDED", "PERMISSION_DENIED", "PLATFORM_UNSUPPORTED", "CAPABILITY_MISSING",
  "DEPENDENCY_MISSING", "INPUT_CHANGED", "STORE_FAILED", "COMMIT_UNKNOWN", "SCRIPT_ERROR", "RESULT_INVALID", "ARG_INVALID", "SERVICE_FAILED",
  "SEND_REJECTED", "CONVERSION_FAILED", "TOOL_FAILED", "EFFECT_UNKNOWN", "CANCELLED", "TIMEOUT", "REVOKED", "PROTOCOL_ERROR", "DISCONNECTED"];
const SCRIPT = ["FORMAT_INVALID", "LIMIT_EXCEEDED", "SCRIPT_ERROR", "RESULT_INVALID", "ARG_INVALID"];

test("every code has exactly one owner and a message", () => {
  assert.deepEqual(Object.keys(CODE_OWNER).sort(), [...ALL].sort());
  for (const c of ALL) {
    const o = CODE_OWNER[c];
    assert.ok(o.owner === "script" || o.owner === "local", c);
    assert.ok(o.message.length > 0 && !/[A-Z_]{6,}/.test(o.message), `${c}: plain words, no code names`);
  }
});

test("only the script's own mistakes offer a repair prompt", () => {
  for (const code of ALL) {
    const s = [{ type: /** @type {const} */ ("runFailed"), stage: "运行", code }, { type: /** @type {const} */ ("previewFix") }].reduce(reduce, author());
    const want = SCRIPT.includes(code);
    assert.equal(s.problem?.fixable, want, code);
    assert.equal(s.fix !== null, want, code);
    assert.equal(renderAuthor(s).includes("预览修复提示词"), want, code);
  }
});

test("a permission the user turned down is not the script's fault; one refused at import is", () => {
  const ran = [{ type: /** @type {const} */ ("runFailed"), stage: "运行", code: "PERMISSION_DENIED" }].reduce(reduce, author());
  assert.equal(ran.problem?.fixable, false);
  assert.match(ran.problem?.message ?? "", /授权/);
  const imported = [{ type: /** @type {const} */ ("paste"), text: "// @vpaste-script 1\n" }, { type: /** @type {const} */ ("imported"), result: { ok: false, code: "PERMISSION_DENIED", field: "/tier", line: 2, column: 120 } }].reduce(reduce, author());
  assert.equal(imported.problem?.fixable, true);
});

test("an import message keeps the column the importer reported", () => {
  assert.equal(importMessage("/output", 2, 182), "第 2 行第 182 列：output 不支持，选择 copyText、replaceText、panel、saveFile、mailReceipt 之一");
  assert.equal(importMessage(null, 4, 3), "第 4 行第 3 列：不符合脚本格式 1");
  assert.equal(importMessage("/autorun", 2, 264), "第 2 行第 264 列：清单含有未支持的字段");
});
