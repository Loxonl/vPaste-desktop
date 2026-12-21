// @ts-check
// P11-06: the expected behaviour that the WebView, WinUI and macOS views share. Every sequence
// starts from the same reset scene and is played through the one state machine (src/shell.js);
// each step records the user's action, the stage, what the user sees afterwards, and which
// platform-specific checks that step touches. A native view passes when it reaches the same
// "sees" line after the same actions. What the state machine cannot prove (focus rings, input
// methods, screen readers, real windows, the clipboard) is listed per surface as pending.
// Usage: node tools/expect.js [out.json]   (default: test/fixtures/expected-behaviour.json)
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { SEQUENCES, play } from "./trace.js";

/** What each sequence is for, in one line. */
export const PURPOSE = /** @type {Record<string, string>} */ ({
  "keyboard-translate": "纯键盘：选区→选择器→授权→参数表单（含输入法）→结果→回到选区卡片",
  "refuse-grant": "拒绝授权：不启动，焦点回到选区卡片并说明原因",
  "selector-escape-layers": "Esc 逐层关闭：详情→选择器→主窗",
  "selector-ime": "选择器搜索框组字时 Enter/Esc 归输入法",
  "fast-copy": "快速完成：不弹任务窗，只发不抢焦点的通知",
  "trust-cancel": "高信任脚本确认：Esc 等同拒绝",
  "form-required": "必填项为空时不提交，焦点到第一个出错字段",
  "partial-failure": "部分完成：已提交的不撤回、不自动重试",
  "leave-and-recover": "离开页面时任务窗隐藏，任务中心找回且不延长倒计时",
  "empty-result": "空结果：说明原文与剪贴板都没改动",
  "delivery-failed": "结果已保存但写入剪贴板失败：留在任务中心，提示可逐条复制",
  "target-changed": "原选区已变化：不替换，结果留窗",
  "pin-and-leave": "固定的窗口在切换页面时保持显示",
  "centre-keyboard": "任务中心键盘：首个按钮取得焦点、Tab 循环、Enter 找回、Esc 返回",
  "question-timeout": "提问超时：过期后的回答不送达",
  "record-unsaved": "回执已到但结束记录写入失败：保留已知成功，只说明记录未保存，不说失败、不自动重试",
  "restart-readings": "重启后只按持久记录恢复：仅保存原文可重跑，中断的不确定不给重跑，委托动作待核实；临时任务不恢复、不自动开窗",
  "exit-unknown": "退出时仍有已交出未回执的动作：继续运行不改变；取消全部后该动作标为待核实，不当作失败或未提交",
});

/** Platform checks, and what each surface must confirm for them. */
export const CHECKS = /** @type {const} */ ({
  focus: { name: "焦点落点与焦点环", webview: "Tauri WebView2/WKWebView 中 DOM 焦点与 data-focused 一致、焦点环可见", winui: "原生控件 FocusState 与期望落点一致", macos: "firstResponder 与期望落点一致、焦点环可见" },
  ime: { name: "输入法组字", webview: "compositionstart/end 期间 Enter/Esc 不触发表单", winui: "TSF 组字期间 KeyDown 不触发提交", macos: "markedText 存在时 Enter/Esc 归输入法" },
  dialog: { name: "宿主确认对话框", webview: "不由网页绘制，仅显示宿主结果", winui: "ContentDialog 模态、初始焦点在安全按钮、Esc=拒绝", macos: "sheet/alert 模态、默认按钮非授权项、Esc=拒绝" },
  notice: { name: "不抢焦点的通知", webview: "role=status 播报且焦点不动", winui: "通知不夺取前台窗口焦点", macos: "通知不激活应用" },
  window: { name: "窗口隐藏、固定与找回", webview: "不适用（窗口由宿主管理）", winui: "任务窗隐藏/置顶/找回后的激活与 Z 序", macos: "NSPanel 隐藏/浮动层级/找回后的 key window" },
  timer: { name: "倒计时与超时", webview: "剩余秒数显示随 tick 更新", winui: "同左（宿主计时）", macos: "同左（宿主计时）" },
  delivery: { name: "剪贴板写入与选区替换", webview: "只显示宿主结果", winui: "剪贴板占用/选区变化时不覆盖", macos: "NSPasteboard 写入失败/选区变化时不覆盖" },
  lifecycle: { name: "退出与重启", webview: "不适用（进程由宿主管理）", winui: "关闭主窗/注销时的退出确认与重启后的任务中心只来自持久记录", macos: "⌘Q/注销时的退出确认与重启后的任务中心只来自持久记录" },
  announce: { name: "状态播报", webview: "aria-live/role=status/alert 被讲述人或旁白读出", winui: "UIA LiveRegion 通知", macos: "NSAccessibility 公告" },
});

/**
 * P27-06: what a native view may do differently for each check, and what to record so a
 * reviewer can tell an allowed difference from a failure. A "sees" line itself never differs.
 */
export const ALLOWED = /** @type {const} */ ({
  focus: { allowed: "焦点环的样式与颜色；窗口内滚动位置", observe: "每步记录获得焦点控件的可访问名称（UIA Name / AXTitle / aria-label），与 sees 的“焦点：”一致" },
  ime: { allowed: "候选窗位置与外观；不同输入法上屏用的键（回车或空格）", observe: "组字期间按 Enter/Esc 后表单、选择器和任务数都不变；记录所用输入法及版本" },
  dialog: { allowed: "按钮按平台习惯排列（macOS 默认按钮在右）；标题栏与图标", observe: "初始焦点在安全按钮，默认按钮不是授权项；Esc 等同拒绝；记录按钮顺序截图" },
  notice: { allowed: "系统通知或应用内提示；显示时长", observe: "提示出现前后前台窗口与焦点不变；文字与 sees 的“提示：”一致" },
  window: { allowed: "置顶实现方式（Topmost / NSPanel 层级）；窗口位置与动画", observe: "隐藏、固定、找回后窗口是否可见、是否为活动窗口；记录 Z 序" },
  timer: { allowed: "剩余秒数刷新频率（不慢于每秒一次），向下取整", observe: "超时只以宿主时钟为准；过期后提交不送达；记录剩余秒数与宿主时间" },
  delivery: { allowed: "系统剪贴板错误的原始文字不显示", observe: "剪贴板被占用或选区已变时原内容不被覆盖；记录写入前后的剪贴板序号" },
  lifecycle: { allowed: "退出确认用系统表单或应用对话框；系统强制注销或关机可以不弹确认，此时按“取消全部”路径处理", observe: "退出确认中的运行、等待、结果未取数量与 sees 一致；重启后任务中心只含持久记录且不自动开窗" },
  announce: { allowed: "读屏可附加控件类型和位置等平台用语，啰嗦程度可不同", observe: "读出内容包含本步 sees 新增的状态文字；记录读屏软件、版本与原始输出" },
});

/** Which checks one step touches. @param {any} e @param {{ stage: string, shows: string }} t */
export function touches(e, t) {
  /** @type {(keyof typeof CHECKS)[]} */ const c = [];
  if (e.type === "key" || e.type === "go" || e.type === "recover") c.push("focus");
  if (e.type === "compose" || (e.type === "text" && t.stage !== "selector")) c.push("ime");
  if (t.stage === "gate") c.push("dialog");
  if (/提示：/.test(t.shows)) c.push("notice");
  if (e.type === "pin" || e.type === "recover" || (e.type === "go" && /任务/.test(t.shows))) c.push("window");
  if (e.type === "tick" || /过期|超时/.test(t.shows)) c.push("timer");
  if (/未写入剪贴板|未替换/.test(t.shows)) c.push("delivery");
  if (e.type === "host" || /结束：|结果 \d+ 项|没有结果|提示：|说明：/.test(t.shows)) c.push("announce");
  if (e.type === "restart" || e.type === "exit" || e.type === "exitChoice") c.push("lifecycle");
  return [...new Set(c)];
}

export function build() {
  const sequences = Object.entries(SEQUENCES).map(([name, events]) => {
    const trace = play(events);
    return {
      name, purpose: PURPOSE[name] ?? "",
      steps: trace.map((t, i) => ({ n: t.n, action: t.event, stage: t.stage, sees: t.shows, checks: i === 0 ? [] : touches(events[i - 1], t) })),
    };
  });
  const pending = Object.fromEntries(Object.entries(CHECKS).map(([k, v]) => [k, { ...v, ...ALLOWED[/** @type {keyof typeof ALLOWED} */ (k)], steps: sequences.reduce((a, s) => a + s.steps.filter((x) => x.checks.includes(/** @type {any} */ (k))).length, 0) }]));
  return { version: 1, initial: sequences[0].steps[0].sees, rule: "相同初态、相同事件序列；原生界面在每一步之后应显示与 sees 相同的内容",
    differences: "sees 行逐字一致；只有 pending 中各项 allowed 所列的方面可以不同，其余不同都按失败记录，并附 observe 所列记录", sequences, pending };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const out = process.argv[2] ?? fileURLToPath(new URL("../test/fixtures/expected-behaviour.json", import.meta.url));
  const b = build();
  writeFileSync(out, JSON.stringify(b, null, 1) + "\n");
  console.log(`${b.sequences.length} sequences, ${b.sequences.reduce((a, s) => a + s.steps.length, 0)} steps → ${out}`);
}
