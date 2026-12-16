// @ts-check
// Keyboard record for the C4 exit evidence: for every scenario that takes keys, press a fixed
// sequence through its own reducer and write what has focus and what was decided after
// each key. Usage: node tools/keylog.js <out-file>
import { writeFileSync } from "node:fs";
import { scenarios, press } from "../preview/scenarios.js";
import { tabOrder } from "../src/actions.js";

/** @param {any} s */
function where(s) {
  if (s.controls) return `焦点=${tabOrder({ ...s, controls: s.controls.filter((/** @type {any} */ c) => !c.disabled) })[s.controls.filter((/** @type {any} */ c) => !c.disabled).indexOf(s.controls[s.focus])] ?? "无"} 裁决=${s.decision ? s.decision.id : (s.open === false ? "已关闭" : "无")}`;
  if (s.focus && "region" in s.focus) return `焦点=${s.focus.region}${"index" in s.focus ? `#${s.focus.index}` : ""} 粘贴=${s.pasted.join(",") || "无"} 选择器=${s.selector ? "开" : "关"}`;
  if ("installs" in s && "tab" in s) return `标签=${s.tab} 对话框=${s.dialog ? s.dialog.kind : "无"} 记录=${s.log.join(",") || "无"}`;
  if ("revision" in s) return `焦点=${s.focused ? s.focused.id : "搜索框"} 窗口=${s.open ? "开" : "关"} 启动=${s.launched.length}`;
  return "";
}
const SEQ = [["Tab", false], ["Tab", false], ["Tab", true], ["ArrowDown", false], ["ArrowDown", false], ["Enter", false], ["Escape", false]];
const rows = ["场景\t步骤\t按键\t结果"];
for (const sc of scenarios()) {
  if (!sc.toEvent("Tab", false)) continue;
  let cur = sc;
  rows.push(`${sc.id}\t0\t（打开）\t${where(cur.state)}`);
  (sc.keys ?? SEQ).forEach(([k, sh], i) => { cur = press(cur, /** @type {string} */ (k), /** @type {boolean} */ (sh)); rows.push(`${sc.id}\t${i + 1}\t${sh ? "Shift+" : ""}${k}\t${where(cur.state)}`); });
}
writeFileSync(process.argv[2] ?? "/dev/stdout", rows.join("\n") + "\n");
