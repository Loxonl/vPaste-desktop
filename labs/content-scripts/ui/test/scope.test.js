// P8-05: the grant page says in words what the service would receive. The host's trace
// names categories (harness stage grant/shown detail.scope); the page turns each into a
// phrase, so file names, text and answers never read as the same permission.
import { test } from "node:test";
import assert from "node:assert/strict";
import { scopeWords, grantPage } from "../src/actions.js";

test("each category has its own words", () => {
  assert.deepEqual(scopeWords(["fileNameAttrs"]), ["文件名及属性"]);
  assert.deepEqual(scopeWords(["original"]), ["选中的原文"]);
  assert.deepEqual(scopeWords(["answer", "fileNameAttrs", "serviceResult:translate.demo"]), ["你填写的回答", "文件名及属性", "translate.demo 返回的结果"]);
  assert.deepEqual(scopeWords(["settings", "image", "fileContent", "toolOutput"]), ["脚本设置", "图片", "文件内容", "外部程序的输出"]);
});

test("an unknown category is never shown as something harmless", () => {
  assert.throws(() => scopeWords(["path"]), /unknown scope/);
  assert.throws(() => scopeWords(["serviceResult:"]), /unknown scope/);
});

test("the grant page carries the words, file names apart from text", () => {
  const names = grantPage({ service: "translate.demo", types: scopeWords(["fileNameAttrs"]), shown: "3 个文件的名字", canRemember: true });
  const text = grantPage({ service: "translate.demo", types: scopeWords(["original"]), shown: "选中文字", canRemember: true });
  assert.notDeepEqual(names.data.types, text.data.types);
});
