// @ts-check
// P11-04/05: fixed text samples (long Chinese, a long English word, a very long file name,
// several lines, empty, markup-like text) put through the real reducers and renderers, and
// written as static pages in light and dark, at 100% and 200% and in a narrow window, so
// anyone with a browser can open them offline. Usage: node tools/samples.js <out-dir>
import { writeFileSync, mkdirSync, copyFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { join } from "node:path";
import * as panel from "../src/panel.js";
import * as sel from "../src/selector.js";
import * as entry from "../src/entry.js";
import * as lib from "../src/library.js";
import { renderTaskWindow, renderCentre } from "../src/render-panel.js";
import { renderSelector, renderMain } from "../src/render-entry.js";
import { renderLibrary } from "../src/render-library.js";
import { SCRIPTS, NOW } from "../src/shell.js";

const zh = "本段为合成长中文样本，用于检查换行、截断与读屏播报。".repeat(24);
const word = `Pneumonoultramicroscopicsilicovolcanoconiosis${"X".repeat(160)}`;
const file = `${"季度经营分析报告-最终确认版-请勿外传-".repeat(6)}v12.final.pdf`;
export const SAMPLES = {
  zh, en: `${word} and then a normal English sentence that should wrap at spaces in a narrow window.`,
  file, lines: "第一行\n第二行\n\n第四行（前面有一个空行）\n\tTab 开头的第五行", empty: "",
  markup: "<script>alert(1)</script> & \"引号\" <b>粗体</b>",
};

/** The views under test, each a real state. @returns {{ id: string, title: string, html: string }[]} */
export function views() {
  const items = Object.entries(SAMPLES).map(([k, v]) => ({ label: k === "file" ? file : `样本 ${k}`, text: v }));
  let p = panel.panels();
  p = panel.reduce(p, { type: "launch", runId: "s1", script: `长名称脚本 ${zh.slice(0, 60)}`, input: file, output: "panel", interactive: true, mainGen: 1, services: [word] });
  p = panel.reduce(p, { type: "ask", runId: "s1", requestId: "q", kind: "question", title: zh.slice(0, 80), fields: [
    { key: "a", label: zh.slice(0, 120), type: "text", required: true, default: word },
    { key: "b", label: "方式", type: "choice", options: [file, "短选项"], required: true },
    { key: "c", label: "多行备注", type: "text", multiline: true, default: SAMPLES.lines }] });
  const asking = p;
  p = panel.reduce(p, { type: "form", runId: "s1", generation: 1, revision: 1, ev: { type: "key", key: "Escape" } });
  p = panel.reduce(p, { type: "effect", runId: "s1", effect: { label: file, state: "accepted" } });
  p = panel.reduce(p, { type: "finish", runId: "s1", items });
  let q = panel.reduce(p, { type: "launch", runId: "s2", script: "空结果", input: SAMPLES.markup, output: "panel", interactive: true, mainGen: 1 });
  q = panel.reduce(q, { type: "finish", runId: "s2", items: [] });
  const scripts = SCRIPTS.map((x, i) => (i === 1 ? { ...x, name: `${zh.slice(0, 40)}${word}`, description: SAMPLES.lines } : x));
  const s = sel.selector({ summary: `已选中文本 · ${zh.length} 字`, kind: "text", origin: "selection" }, "windows", scripts);
  const m = entry.mainWindow([{ id: "a", label: zh }, { id: "b", label: SAMPLES.lines }, { id: "c", label: file }], { candidate: { show: "selection", kind: "text", count: zh.length } });
  const l = lib.library({ now: NOW, installs: [{ install: "x", origin: "private", id: "x.long", name: `${zh.slice(0, 50)}${word}`, version: "1.0.0", digest: "0".repeat(64),
    previous: null, disabled: "broken", grants: [], secrets: [], settings: {}, text: SAMPLES.markup, running: 0, recovery: `删除后重新安装 ${file}`, pending: [word], unbound: [] }] });
  return [
    { id: "task-ask", title: "任务窗 · 长标签参数提问", html: renderTaskWindow(asking, "s1") },
    { id: "task-results", title: "任务窗 · 六类样本结果", html: renderTaskWindow(p, "s1") },
    { id: "task-empty", title: "任务窗 · 空结果", html: renderTaskWindow(q, "s2") },
    { id: "centre", title: "任务中心 · 长输入名", html: renderCentre(q) },
    { id: "selector", title: "选择器 · 长名称与多行说明", html: renderSelector(s) },
    { id: "main", title: "主窗 · 长卡片", html: renderMain(m) },
    { id: "library", title: "脚本管理 · 长名称与恢复路径", html: renderLibrary(l) },
  ];
}

export const DISPLAYS = [
  { id: "light-100", theme: "light", zoom: 1, width: null }, { id: "dark-100", theme: "dark", zoom: 1, width: null },
  { id: "light-200", theme: "light", zoom: 2, width: null }, { id: "dark-200", theme: "dark", zoom: 2, width: null },
  { id: "light-narrow", theme: "light", zoom: 1, width: "20rem" }, { id: "dark-200-narrow", theme: "dark", zoom: 2, width: "20rem" },
];

/** @param {{ title: string, html: string }} v @param {typeof DISPLAYS[number]} d */
export function page(v, d) {
  const style = [d.zoom !== 1 ? `--cs-zoom:${d.zoom}` : ""].filter(Boolean).join(";");
  return `<!DOCTYPE html>\n<html lang="zh-CN" data-theme="${d.theme}"${style ? ` style="${style}"` : ""}>\n<head>\n<meta charset="utf-8">\n<meta name="viewport" content="width=device-width, initial-scale=1">\n` +
    `<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'self' 'unsafe-inline'">\n<title>${v.title} · ${d.id}</title>\n<link rel="stylesheet" href="styles.css">\n</head>\n<body>\n` +
    `<div class="cs-stage"${d.width ? ` style="max-width:${d.width}"` : ""}>\n${v.html}\n</div>\n</body>\n</html>\n`;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const out = process.argv[2] ?? "samples";
  mkdirSync(out, { recursive: true });
  copyFileSync(new URL("../preview/styles.css", import.meta.url), join(out, "styles.css"));
  const list = [];
  for (const v of views()) for (const d of DISPLAYS) { const f = `${v.id}.${d.id}.html`; writeFileSync(join(out, f), page(v, d)); list.push(`<li><a href="${f}">${v.title} · ${d.id}</a></li>`); }
  writeFileSync(join(out, "index.html"), `<!DOCTYPE html>\n<html lang="zh-CN">\n<head><meta charset="utf-8"><title>P11-04 固定样本</title><link rel="stylesheet" href="styles.css"></head>\n<body><div class="cs-stage"><h1>P11-04 固定样本（离线打开）</h1><ul>${list.join("")}</ul></div></body></html>\n`);
  console.log(`${list.length} pages → ${out}`);
}
