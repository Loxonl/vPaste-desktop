// @ts-check
/**
 * HTML for a task window and the task centre. The frame (title, source, tier, services,
 * pin, permissions, hide, close) and the footer actions are the host's; the script only
 * supplies text that is escaped into the content area. Progress is announced by step, not
 * by every tick, and with no known total the bar has no value (no invented percentage).
 */
import { esc, el } from "./html.js";
import { centre, queueHead } from "./panel.js";

const END_TEXT = /** @type {Record<string, string>} */ ({
  CANCELLED: "已取消。取消不会撤回已提交的动作。",
  TIMEOUT: "等待已超时，本次未提交。",
  PERMISSION_DENIED: "已拒绝本次确认，未提交的项目不会发送。",
  EFFECT_UNKNOWN: "外部动作状态未知，请核对回执，不会自动重试。",
});
const STATE_TEXT = /** @type {Record<string, string>} */ ({ accepted: "已提交", notSubmitted: "未提交", unknown: "状态未知", failed: "失败" });

/** @param {import("./panel.js").Task} t */
function frame(t) {
  const warn = [];
  if (t.tier === "high") warn.push(el("p", { class: "cs-warn", role: "note" }, "高权限：此脚本可启动外部程序"));
  for (const sv of t.services) warn.push(el("p", { class: "cs-warn", role: "note" }, `在线服务：${esc(sv)}`));
  return warn.join("") + el("p", { class: "cs-meta" }, `来源　${esc(t.source)} · ${t.tier === "high" ? "高权限" : "普通权限"}`)
    + el("p", { class: "cs-meta" }, `输入　${esc(t.input)} · 任务 ${esc(t.tag)}`);
}

/** @param {import("./panel.js").PanelState} s @param {import("./panel.js").Task} t @param {import("./panel.js").Win} w */
function body(s, t, w) {
  if (t.ask) {
    const left = Math.max(0, t.ask.deadline - s.now);
    if (t.ask.kind === "trusted") {
      if (queueHead(s) !== t.ask.requestId) return el("p", { role: "status" }, `排队等待确认，剩余 ${left} 秒`);
      return el("section", { class: "cs-trusted", "aria-label": "宿主确认", "data-revision": w.revision },
        el("p", {}, `请核对后再决定，剩余 ${left} 秒`) + el("button", { type: "button", id: `back-${t.runId}`, autofocus: true }, "返回")
        + el("button", { type: "button", id: `confirm-${t.runId}` }, "确认"));
    }
    return el("section", { class: "cs-question", "data-revision": w.revision },
      el("p", { class: "cs-host-note", role: "note" }, "回答会交给脚本，请勿填写密码或密钥") + el("p", {}, `剩余 ${left} 秒`));
  }
  if (t.status === "running") {
    const bar = t.total ? el("div", { role: "progressbar", "aria-label": "进度", "aria-valuemin": 0, "aria-valuemax": t.total, "aria-valuenow": t.doneSteps })
      : el("div", { role: "progressbar", "aria-label": "进度" });
    return el("p", { "aria-live": "polite" }, `当前步骤：${esc(t.step)}`) + bar;
  }
  let out = "";
  if (t.result) {
    out += el("ul", { class: "cs-results" }, t.result.items.map((it, i) => el("li", {},
      el("span", { class: "cs-label" }, esc(it.label)) + el("span", {}, esc(it.text))
      + el("button", { type: "button", "data-index": i, "aria-label": `${esc(t.tag)} · ${esc(it.label)} · 复制` }, "复制此条"))).join(""));
  }
  if (t.end) out += el("p", { role: "alert" }, esc(END_TEXT[t.end.code] ?? "未完成"));
  if (t.effects.length) {
    out += el("ul", { class: "cs-effects", "aria-label": "已产生的效果" },
      t.effects.map((f) => el("li", { "data-state": f.state }, `${esc(f.label)}：${STATE_TEXT[f.state]}`)).join(""));
  }
  return out;
}

/** @param {import("./panel.js").PanelState} s @param {string} runId */
export function renderTaskWindow(s, runId) {
  const t = s.tasks[runId];
  const w = s.windows[runId];
  if (!t || !w || !w.visible) return "";
  const title = `vPaste · ${t.script}`;
  const head = el("header", { class: "cs-frame" }, el("h1", {}, esc(title))
    + el("button", { type: "button", "aria-pressed": w.pinned ? "true" : "false" }, "固定此窗口")
    + el("button", { type: "button" }, "权限") + el("button", { type: "button" }, "隐藏") + el("button", { type: "button", "aria-label": "关闭" }, "关闭"));
  const finished = t.status === "done" || t.status === "stopped";
  const foot = finished
    ? el("footer", {}, el("p", {}, t.result ? `已完成 ${t.result.items.length} 项` : "已结束") + el("button", { type: "button" }, "查看任务") + el("button", { type: "button" }, "完成"))
    : el("footer", {}, el("button", { type: "button" }, "隐藏") + el("button", { type: "button" }, "取消任务"));
  return el("div", { role: "dialog", "aria-label": `${title} · 任务 ${t.tag}`, "data-run": t.runId, "data-generation": w.generation, class: "cs-task" },
    head + frame(t) + el("main", {}, body(s, t, w)) + foot);
}

/** @param {import("./panel.js").PanelState} s */
export function renderCentre(s) {
  const c = centre(s);
  const NAMES = { recover: "找回", cancel: "取消", view: "查看结果", release: "释放" };
  /** @param {string} name @param {ReturnType<typeof centre>["waiting"]} rows */
  const group = (name, rows) => el("section", { "aria-label": name }, el("h2", {}, `${name}（${rows.length}）`)
    + el("ul", {}, rows.map((r) => el("li", { "data-run": r.runId, "data-unread": r.unread ? "true" : "false" },
      `${esc(r.script)} · 任务 ${esc(r.tag)} · ${esc(r.input)} · ${esc(r.step)}` + (r.note ? el("span", { role: "note" }, ` ${esc(r.note)}`) : "")
      + r.actions.map((a) => el("button", { type: "button", "aria-label": `${NAMES[a]}任务 ${esc(r.tag)}` }, NAMES[a])).join(""))).join("")));
  return el("div", { class: "cs-centre", "aria-label": "脚本任务" }, group("等待操作", c.waiting) + group("运行中", c.running) + group("已完成", c.finished));
}
