// @ts-check
// P11-01/02/06: play fixed event sequences through the connected shell (src/shell.js) and
// write, for each step, the event and what the user sees afterwards. The same sequences are
// the shared expectation for the WebView, WinUI and macOS views (P11-06).
// Usage: node tools/trace.js <out-dir>
import { writeFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { shell, reduce } from "../src/shell.js";
import { READINGS } from "../preview/readings.js";
export { READINGS };

const k = (/** @type {string} */ key, shift = false) => ({ type: "key", key, shift });
const text = (/** @type {string} */ value) => ({ type: "text", value });
const host = { type: "host" };

/** Named sequences, all from the reset scene. Keyboard only, except text and the host's own steps. */
export const SEQUENCES = /** @type {Record<string, any[]>} */ ({
  "keyboard-translate": [k("F6"), k("Enter"), k("ArrowDown"), k("ArrowDown"), k("ArrowDown"), k("Enter"), k("Tab"), k("Enter"), host,
    k("ArrowDown"), k("Enter"), k(" "), k("Tab"), { type: "compose", phase: "start" }, k("Enter"), k("Escape"), { type: "compose", phase: "end", text: "【译】" },
    k("Enter"), k("Enter"), k("Enter"), host, host, k("Escape")],
  "refuse-grant": [k("F6"), k("Enter"), text("译成"), k("ArrowDown"), k("Enter"), k("Enter")],
  "selector-escape-layers": [k("F6"), k("Enter"), k("ArrowDown"), k("ArrowRight"), k("Escape"), k("Escape"), k("Escape")],
  "selector-ime": [k("F6"), k("Enter"), { type: "compose", phase: "start" }, k("Enter"), k("Escape"), { type: "compose", phase: "end", text: "对照" }, k("ArrowDown"), k("Enter"), host],
  "fast-copy": [k("F6"), k("Enter"), text("去掉"), k("ArrowDown"), k("Enter"), k("Tab")],
  "trust-cancel": [k("F6"), k("Enter"), text("工具"), k("ArrowDown"), k("Enter"), k("Tab"), k("Tab"), k("Escape")],
  "form-required": [k("F6"), k("Enter"), text("对照"), k("ArrowDown"), k("Enter"), host, k("Tab"), k("Tab"), k("Tab"), k("Enter")],
  "partial-failure": [k("F6"), k("Enter"), text("分批"), k("ArrowDown"), k("Enter"), k("Tab"), k("Enter"), host, host, host, host, k("Enter")],
  "leave-and-recover": [k("F6"), k("Enter"), text("对照"), k("ArrowDown"), k("Enter"), host, { type: "go", to: "library" }, k("ArrowRight"), { type: "go", to: "centre" }, { type: "recover", runId: "r1" }],
  "empty-result": [k("F6"), k("Enter"), text("提取"), k("ArrowDown"), k("Enter"), host, k("Enter")],
  "delivery-failed": [k("F6"), k("Enter"), text("纯文本"), k("ArrowDown"), k("Enter"), { type: "go", to: "centre" }],
  "target-changed": [k("F6"), k("Enter"), text("半角"), k("ArrowDown"), k("Enter"), host, k("Escape")],
  "pin-and-leave": [k("F6"), k("Enter"), text("对照"), k("ArrowDown"), k("Enter"), { type: "pin", on: true }, { type: "go", to: "library" }, { type: "recover", runId: "r1" }, { type: "pin", on: false }],
  "centre-keyboard": [k("F6"), k("Enter"), text("对照"), k("ArrowDown"), k("Enter"), host, { type: "go", to: "centre" }, k("Tab"), k("Tab"), k("Enter"), { type: "go", to: "centre" }, k("Escape")],
  "question-timeout": [k("F6"), k("Enter"), text("对照"), k("ArrowDown"), k("Enter"), host, { type: "tick", at: 200 }, k("Enter")],
  // P27-06: failure and recovery (P18 paths). Host readings are synthetic and match
  // journal::reading's wording (store/src/journal.rs).
  "record-unsaved": [k("F6"), k("Enter"), text("通知"), k("ArrowDown"), k("Enter"), k("Tab"), k("Enter"), host, host, host, k("Escape"), { type: "go", to: "centre" }],
  "restart-readings": [{ type: "restart", tasks: READINGS }, { type: "go", to: "centre" }, k("Tab"), k("Tab"), k("Tab"), k("Enter"), { type: "go", to: "centre" }, k("Tab"), k("Enter")],
  "exit-unknown": [k("F6"), k("Enter"), text("等待模拟服务回执"), k("ArrowDown"), k("Enter"), k("Tab"), k("Enter"), host, host, host, k("Escape"),
    { type: "exit" }, { type: "exitChoice", choice: "wait" }, { type: "exit" }, { type: "exitChoice", choice: "cancelAll" }, { type: "go", to: "centre" }],
});

/** @param {any[]} events */
export function play(events) { return events.reduce(reduce, shell()).trace; }

if (import.meta.url === `file://${process.argv[1]}`) {
  const out = process.argv[2] ?? ".";
  mkdirSync(out, { recursive: true });
  const rows = ["序列\t步\t事件\t阶段\t用户所见"];
  for (const [name, es] of Object.entries(SEQUENCES)) for (const t of play(es)) rows.push([name, t.n, t.event, t.stage, t.shows].join("\t"));
  writeFileSync(join(out, "trace.tsv"), rows.join("\n") + "\n");
  console.log(`${rows.length - 1} rows, ${Object.keys(SEQUENCES).length} sequences → ${join(out, "trace.tsv")}`);
}
