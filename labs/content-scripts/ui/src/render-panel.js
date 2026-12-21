// @ts-check
/**
 * HTML for a task window and the task centre. The frame (title, source, tier, services,
 * pin, permissions, hide, close) and the footer actions are the host's; the script only
 * supplies text that is escaped into the content area. Progress is announced by step, not
 * by every tick, and with no known total the bar has no value (no invented percentage).
 */
import { EFFECT } from "./readings-text.js";
import { esc, el } from "./html.js";
import { centre, queueHead } from "./panel.js";
import { controls } from "./ask.js";

/**
 * P11-01: the parameter form. Labels and options come from the script and are escaped; the
 * buttons are the host's. The focused control carries data-focused so a view rebuild puts
 * focus back where the state machine says it is.
 * @param {string} runId @param {import("./ask.js").Form} f
 */
export function renderForm(runId, f) {
  const at = controls(f)[f.focus];
  const id = (/** @type {string} */ k) => `ask-${runId}-${k}`;
  const field = (/** @type {import("./ask.js").Field} */ x) => {
    const err = f.errors[x.key];
    const common = { id: id(x.key), "aria-required": x.required ? "true" : null, "aria-invalid": err ? "true" : null,
      "aria-describedby": err ? id(`${x.key}-err`) : null, "data-focused": at === x.key ? "true" : null };
    const v = f.values[x.key];
    let input;
    if (x.type === "boolean") input = el("input", { ...common, type: "checkbox", checked: v === true });
    else if (x.type === "choice") input = el("select", common, (x.required ? "" : el("option", { value: "", selected: v === null }, "（不选）"))
      + (x.options ?? []).map((o) => el("option", { value: o, selected: o === v }, esc(o))).join(""));
    else if (x.type === "text" && x.multiline) input = el("textarea", { ...common, rows: 3 }, esc(v ?? ""));
    else input = el("input", { ...common, type: "text", inputmode: x.type === "number" ? "decimal" : null, value: String(v ?? "") });
    return el("div", { class: "cs-field" }, el("label", { for: id(x.key) }, esc(x.label) + (x.required ? el("span", { "aria-hidden": "true" }, " *") : ""))
      + input + (err ? el("p", { id: id(`${x.key}-err`), class: "cs-error", role: "alert" }, esc(err)) : ""));
  };
  return el("form", { class: "cs-ask", "aria-labelledby": id("title"), novalidate: true },
    el("h2", { id: id("title") }, esc(f.title)) + f.fields.map(field).join("")
    + el("div", { class: "cs-actions" }, el("button", { type: "button", id: id("cancel"), "data-focused": at === "cancel" ? "true" : null }, "取消")
      + el("button", { type: "button", id: id("submit"), "data-focused": at === "submit" ? "true" : null }, "提交")));
}

const END_TEXT = /** @type {Record<string, string>} */ ({
  CANCELLED: "已取消。取消不会撤回已提交的动作。",
  TIMEOUT: "等待已超时，本次未提交。",
  PERMISSION_DENIED: "已拒绝本次确认，未提交的项目不会发送。",
  EFFECT_UNKNOWN: "外部动作状态未知，请核对回执，不会自动重试。",
  SERVICE_FAILED: "在线服务没有完成这次处理，没有内容被提交。",
  SCRIPT_ERROR: "脚本出错，已停止。没有写入任何内容。",
  STORE_FAILED: "结果没能保存，本机存储出错。没有写入剪贴板或原文。",
});
const STATE_TEXT = /** @type {Record<string, string>} */ (EFFECT);
/**
 * P4 F-11c: SEND_REJECTED covers two facts that read differently. If no send was handed
 * over (every row notSubmitted) the adapter did not take it: "发送未提交", never a claim
 * that the other side refused. A row that failed after handover is the service's refusal.
 * @param {import("./panel.js").Task} t
 */
function endText(t) {
  const code = t.end?.code ?? "";
  // P11-03: some steps went through and some did not. Say which, and that nothing is redone
  // by itself, so the user does not run the whole script again and send twice.
  const ok = t.effects.filter((f) => f.state === "accepted").length;
  const bad = t.effects.filter((f) => f.state === "failed" || f.state === "notSubmitted").length;
  const unknown = t.effects.filter((f) => f.state === "unknown").length;
  if (code !== "SEND_REJECTED" && code !== "CANCELLED" && ok && (bad || unknown)) {
    return `部分完成：${ok} 项已提交${bad ? `，${bad} 项没有完成` : ""}${unknown ? `，${unknown} 项状态未知` : ""}。已提交的不会撤回，也不会自动重试；重新运行会再次提交全部内容，请先核对下面各项。`;
  }
  if (code === "SEND_REJECTED") {
    if (t.effects.some((f) => f.state === "failed")) return "邮件服务拒收了已提交的发送，不会自动重试。";
    if (t.effects.length && t.effects.every((f) => f.state === "notSubmitted")) return "发送未提交：本次没有交给邮件服务，不会自动重试。";
    return "发送未完成，请核对各项状态，不会自动重试。";
  }
  // R02 (E-P17-1 choice A): in call, STORE_FAILED means the intent could not be written and
  // nothing was handed over. It is not the deliver-phase "result not saved", and not uncertain.
  if (code === "STORE_FAILED" && t.end?.phase === "call" && !unknown) return "未提交：本机记录没能写入，本次没有交出任何动作，结果也没有写出，不会自动重试。可以稍后重新运行。";
  return END_TEXT[code] ?? "未完成";
}

/** @param {import("./panel.js").Task} t */
function frame(t) {
  const warn = [];
  if (t.tier === "high") warn.push(el("p", { class: "cs-warn", role: "note" }, "高权限：此脚本可启动外部程序"));
  for (const sv of t.services) warn.push(el("p", { class: "cs-warn", role: "note" }, `在线服务：${esc(sv)}`));
  return warn.join("") + el("p", { class: "cs-meta" }, `来源　${esc(t.source)} · ${t.tier === "high" ? "高权限" : "普通权限"}`)
    + el("p", { class: "cs-meta" }, `输入　${esc(t.input)} · 任务 ${esc(t.tag)}`);
}

/** @param {import("./panel.js").PanelState} s @param {import("./panel.js").Task} t @param {import("./panel.js").Win} w */
function body(s, t, w, mark = /** @type {string | null} */ (null)) {
  if (t.ask) {
    const left = Math.max(0, t.ask.deadline - s.now);
    if (t.ask.kind === "trusted") {
      if (queueHead(s) !== t.ask.requestId) return el("p", { role: "status", tabindex: -1, "aria-label": `排队等待确认，剩余 ${left} 秒`, "data-focused": mark }, `排队等待确认，剩余 ${left} 秒`);
      return el("section", { class: "cs-trusted", "aria-label": "宿主确认", "data-revision": w.revision },
        el("p", {}, `请核对后再决定，剩余 ${left} 秒`) + el("button", { type: "button", id: `back-${t.runId}`, autofocus: true }, "返回")
        + el("button", { type: "button", id: `confirm-${t.runId}` }, "确认"));
    }
    return el("section", { class: "cs-question", "data-revision": w.revision },
      el("p", { class: "cs-host-note", role: "note" }, "回答会交给脚本，请勿填写密码或密钥") + el("p", { tabindex: t.ask.form ? null : -1, "aria-label": t.ask.form ? null : `等待你回答，剩余 ${left} 秒`, "data-focused": t.ask.form ? null : mark }, `剩余 ${left} 秒`)
      + (t.ask.form ? renderForm(t.runId, t.ask.form) : ""));
  }
  if (t.status === "running") {
    const bar = t.total ? el("div", { role: "progressbar", "aria-label": "进度", "aria-valuemin": 0, "aria-valuemax": t.total, "aria-valuenow": t.doneSteps })
      : el("div", { role: "progressbar", "aria-label": "进度" });
    return el("p", { "aria-live": "polite", tabindex: -1, "aria-label": `当前步骤：${t.step}`, "data-focused": mark }, `当前步骤：${esc(t.step)}`) + bar;
  }
  let out = "";
  if (t.result) {
    out += el("ul", { class: "cs-results" }, t.result.items.map((it, i) => el("li", {},
      el("span", { class: "cs-label" }, esc(it.label)) + (it.text === "" ? el("span", { class: "cs-meta" }, "（空内容）") : el("span", {}, esc(it.text)))
      + el("button", { type: "button", "data-index": i, "aria-label": `${esc(t.tag)} · ${esc(it.label)} · 复制` }, "复制此条"))).join(""));
  }
  if (t.result && !t.result.items.length) out += el("p", { role: "status" }, "脚本已结束，没有产生结果。原文和剪贴板都没有改动。");
  if (t.delivery === "failed") out += el("p", { role: "alert" }, "结果已保存，但没能写入剪贴板。可以在上面逐条复制，不需要重新运行。");
  if (t.delivery === "targetChanged") out += el("p", { role: "alert" }, "原来的选区已经变化，没有替换。结果留在这个窗口，可以复制后自己粘贴。");
  if (t.end) out += el("p", { role: "alert" }, esc(endText(t)));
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
  // P11-02: the window always has one place for focus. A form or the head of the trusted
  // queue holds it. While the task runs it rests on the step line, which no key activates,
  // so a second Enter after 提交 does nothing; once the task ended it is on 完成, which only
  // closes the view (the result stays in the centre). Never on 取消任务.
  const held = !!t.ask && (!!t.ask.form || (t.ask.kind === "trusted" && queueHead(s) === t.ask.requestId));
  const finishedMark = !held && (t.status === "done" || t.status === "stopped") ? "true" : null;
  const bodyMark = !held && !finishedMark ? "true" : null;
  const foot = finished
    ? el("footer", {}, el("p", { role: "status" }, t.result ? `已完成 ${t.result.items.length} 项` : "已结束") + el("button", { type: "button" }, "查看任务") + el("button", { type: "button", "data-focused": finishedMark }, "完成"))
    : el("footer", {}, el("button", { type: "button" }, "隐藏") + el("button", { type: "button" }, "取消任务"));
  const pinNote = w.pinned ? el("p", { class: "cs-meta", role: "status" }, "已固定：切换到其他窗口时保持显示") : "";
  return el("div", { role: "dialog", "aria-label": `${title} · 任务 ${t.tag}`, "data-run": t.runId, "data-generation": w.generation, class: "cs-task" },
    head + pinNote + frame(t) + el("main", {}, body(s, t, w, bodyMark)) + foot);
}

const CENTRE_NAMES = { recover: "找回", cancel: "取消", view: "查看结果", release: "释放", rerun: "重新运行" };

/**
 * P11-05: the centre's buttons in reading order (waiting, running, finished; each row's
 * actions left to right). The shell keeps an index into this list as the centre's focus.
 * @param {import("./panel.js").PanelState} s
 */
export function centreControls(s) {
  const c = centre(s);
  return [...c.waiting, ...c.running, ...c.finished].flatMap((r, row) => r.actions.map((a) => ({ runId: r.runId, action: a, row, label: `${CENTRE_NAMES[a]}任务 ${r.tag}` })));
}

/** @param {import("./panel.js").PanelState} s @param {number | null} [focus] index into centreControls(s); null leaves focus to the host */
export function renderCentre(s, focus = null) {
  const c = centre(s);
  const marks = centreControls(s);
  const at = focus === null || !marks.length ? null : marks[Math.min(focus, marks.length - 1)];
  /** @param {string} name @param {ReturnType<typeof centre>["waiting"]} rows */
  const group = (name, rows) => el("section", { "aria-label": name }, el("h2", {}, `${name}（${rows.length}）`)
    + el("ul", {}, rows.map((r) => el("li", { "data-run": r.runId, "data-unread": r.unread ? "true" : "false" },
      `${esc(r.script)} · 任务 ${esc(r.tag)} · ${esc(r.input)} · ${esc(r.step)}` + (r.note ? el("span", { role: "note" }, ` ${esc(r.note)}`) : "")
      + r.actions.map((a) => el("button", { type: "button", "aria-label": `${CENTRE_NAMES[a]}任务 ${esc(r.tag)}`,
        "data-focused": at && at.runId === r.runId && at.action === a ? "true" : null }, CENTRE_NAMES[a])).join(""))).join("")));
  // With nothing to act on, the centre itself takes focus so the keyboard user hears that it is empty.
  const empty = focus !== null && !marks.length;
  return el("div", { class: "cs-centre", "aria-label": empty ? "脚本任务，没有任务" : "脚本任务", tabindex: empty ? -1 : null, "data-focused": empty ? "true" : null },
    group("等待操作", c.waiting) + group("运行中", c.running) + group("已完成", c.finished));
}
