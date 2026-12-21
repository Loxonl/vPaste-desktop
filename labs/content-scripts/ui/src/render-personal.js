// @ts-check
/**
 * P31–P46: renderers for the personal tool library windows (lab). Every dynamic string goes
 * through esc(); content is plain text. Experimental entries are shown only when the state
 * says they are on.
 */
import { esc, el } from "./html.js";

/** P31-05: the synthetic library, with each install's source so same-name tools stay apart. @param {any[]} tools */
export function renderToolList(tools) {
  const rows = tools.map((t) => el("li", { "data-install": t.install },
    `${esc(t.name)} ` + el("span", { class: "cs-meta" }, `${esc(t.source)} · ${esc(t.version)}${t.update ? ` · 可更新到 ${esc(t.update)}` : ""}${t.disabled ? " · 已停用" : ""}${t.missing?.length ? ` · 缺少：${esc(t.missing.join("、"))}` : ""}`)));
  return el("section", { "aria-labelledby": "pp-lib-title" }, el("h2", { id: "pp-lib-title" }, `我的工具（${tools.length}）`) + el("ul", { class: "cs-list" }, rows.join("")));
}

const SRC = /** @type {Record<string, string>} */ ({ "常用动作": "常用动作", "脚本设置": "脚本设置", "默认": "脚本默认" });
/** @param {any} v */
const show = (v) => (v === true ? "开" : v === false ? "关" : v === null || v === "" ? "（空）" : String(v));

/** P32: "常用动作" in a script's settings page. @param {import("./presets.js").PresetsState} s */
export function renderPresets(s) {
  const { available, effective } = PRESETS;
  if (!s.on || !available(s.fields)) return ""; // hidden: nothing to save for this script
  const list = s.presets.map((p) => el("li", { "data-preset": p.id },
    el("span", { class: "cs-name" }, esc(p.name)) + (p.state === "check" ? el("span", { class: "cs-warn", role: "note" }, ` 需要检查：${esc(p.reasons.join("；"))}`) : "")
    + " " + ["choose:使用", "edit:编辑", "rename:重命名", "copy:复制", "restore:恢复默认", "delete:删除"].map((a) => {
      const [act, label] = a.split(":");
      return el("button", { type: "button", "data-act": act, "data-arg": p.id, disabled: act === "choose" && p.state !== "ok" ? true : null, "aria-label": `${label}“${p.name}”` }, label);
    }).join(" "))).join("");
  const chosen = s.presets.find((p) => p.id === s.chosen) ?? null;
  const eff = effective(s, chosen).map((r) => el("tr", {}, el("th", { scope: "row" }, esc(r.label)) + el("td", {}, esc(show(r.value))) + el("td", {}, esc(SRC[r.source] ?? r.source)))).join("");
  const ed = s.editor;
  const editor = ed ? el("div", { role: "group", class: "cs-ask", "aria-labelledby": "pp-ed-title" },
    el("h3", { id: "pp-ed-title" }, { new: "另存为常用动作", edit: "编辑常用动作", rename: "重命名", copy: "复制常用动作" }[ed.mode])
    + el("label", { for: "pp-ed-name" }, "名称") + el("input", { id: "pp-ed-name", type: "text", value: ed.name, maxlength: 80 })
    + (ed.mode === "rename" ? "" : s.fields.filter(PRESETS.keepable).map((f) => {
      const v = ed.values[f.key];
      const opts = f.type === "boolean" ? [["", "未设置（用脚本设置）"], ["true", "开"], ["false", "关"]] : [["", "未设置（用脚本设置）"], ...(f.options ?? []).map((o) => [o, o])];
      const cur = f.key in ed.values ? String(v) : "";
      return el("label", { for: `pp-f-${f.key}` }, esc(f.label)) + el("select", { id: `pp-f-${f.key}`, "data-key": f.key },
        opts.map(([val, text]) => el("option", { value: val, selected: val === cur ? true : null }, esc(text))).join(""));
    }).join(""))
    + (ed.error ? el("p", { class: "cs-error", role: "alert" }, esc(ed.error)) : "")
    + el("div", { class: "cs-actions" }, el("button", { type: "button", "data-act": "cancel" }, "取消") + el("button", { type: "button", "data-act": "save" }, "保存"))) : "";
  const del = s.confirmDelete ? el("div", { role: "alertdialog", "aria-labelledby": "pp-del" },
    el("p", { id: "pp-del" }, `只删除常用动作“${esc(s.presets.find((p) => p.id === s.confirmDelete?.id)?.name ?? "")}”。脚本、它的设置、历史${s.confirmDelete.others.length ? `和其他常用动作（${esc(s.confirmDelete.others.join("、"))}）` : ""}都保留。`)
    + el("button", { type: "button", "data-act": "cancel" }, "取消") + el("button", { type: "button", "data-act": "confirmDelete" }, "删除")) : "";
  return el("section", { "aria-labelledby": "pp-presets" },
    el("h2", { id: "pp-presets" }, `常用动作 · ${esc(s.script)}`)
    + el("p", { class: "cs-meta" }, "只保存你选的开关和选项；不保存文字、账号、路径或授权。")
    + el("ul", { class: "cs-list" }, list || el("li", {}, "还没有常用动作"))
    + el("button", { type: "button", "data-act": "new" }, "另存为常用动作")
    + editor + del
    + el("table", { "aria-label": "本次运行将使用的设置" }, el("caption", {}, chosen ? `使用“${esc(chosen.name)}”时` : "不用常用动作时") + el("tr", {}, el("th", { scope: "col" }, "设置") + el("th", { scope: "col" }, "值") + el("th", { scope: "col" }, "来自")) + eff)
    + (s.notice ? el("p", { role: "status" }, esc(s.notice)) : ""));
}
import * as PRESETS from "./presets.js";

/** P33/P34: the selector with the personal library on. @param {import("./picker.js").PickerState} s */
export function renderPicker(s) {
  if (!s.open) return "";
  const { usable, unavailable } = PICK.rows(s);
  const conflict = PICK.aliasConflict(s);
  const rid = (/** @type {string} */ k) => `pk-${k.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
  const f = s.focused && s.focused.revision === s.revision ? s.focused.key : null;
  const row = (/** @type {import("./picker.js").PRow} */ r) => {
    const sc = r.script;
    const what = r.preset ? `常用动作 · ${sc.name}` : sc.name;
    const meta = [r.alias ? `别名：${r.alias}` : "", what === r.name ? "" : what, sc.source, sc.version].filter(Boolean).join(" · ");
    return el("li", { role: "option", id: rid(r.key), "aria-selected": r.key === f ? "true" : "false", "aria-disabled": r.usable ? null : "true", class: "cs-row", "data-key": r.key },
      (r.pinned ? el("span", { class: "cs-pin", "aria-label": "已固定" }, "📌 ") : "") + el("span", { class: "cs-name" }, esc(r.name)) + el("span", { class: "cs-meta" }, " " + esc(meta))
      + (r.why ? el("span", { class: "cs-why-rec" }, ` · 推荐：${esc(r.why)}`) : "")
      + (r.usable ? "" : el("p", { class: "cs-why" }, esc(r.reasons.join("；"))))
      + " " + el("button", { type: "button", "data-act": r.pinned ? "unpin" : "pin", "data-arg": r.key, "aria-label": `${r.pinned ? "取消固定" : "固定"}“${r.name}”` }, r.pinned ? "取消固定" : "固定")
      + el("button", { type: "button", "data-act": "up", "data-arg": r.key, "aria-label": `上移“${r.name}”` }, "上移")
      + el("button", { type: "button", "data-act": "down", "data-arg": r.key, "aria-label": `下移“${r.name}”` }, "下移")
      + el("button", { type: "button", "data-act": "alias", "data-arg": r.key, "aria-label": `为“${r.name}”设别名` }, "别名"));
  };
  return el("section", { role: "dialog", "aria-modal": "true", "aria-label": PICK.title(/** @type {any} */ (s)), class: "cs-selector", "data-revision": s.revision },
    el("h1", {}, esc(PICK.title(/** @type {any} */ (s))))
    + el("input", { type: "search", role: "searchbox", "aria-label": "搜索本机脚本、常用动作或别名", value: s.query, "data-focused": "true", "aria-activedescendant": f ? rid(f) : null })
    + (conflict.length > 1 ? el("p", { role: "status" }, `别名“${esc(s.query.trim())}”对应 ${conflict.length} 项，请选择其中一项`) : "")
    + (s.notice ? el("p", { role: "status" }, esc(s.notice)) : "")
    + (usable.some((r) => r.why) ? el("p", { class: "cs-meta" }, "已按内容类型把可能合适的动作排在固定项之后；理由只说类型，不显示内容。"
      + " " + el("button", { type: "button", "data-act": "noRecommend" }, "本次不按推荐排序")) : "")
    + (usable.length ? el("ul", { role: "listbox", "aria-label": "可用", id: "pk-usable" }, usable.map(row).join("")) : el("div", { class: "cs-empty" }, el("p", {}, s.query.trim() ? "没有与搜索匹配的可用工具" : "没有能处理这项输入的脚本")))
    + (unavailable.length ? el("details", { open: s.showUnavailable }, el("summary", {}, `查看不可用原因（${unavailable.length}）`) + el("ul", { role: "listbox", "aria-label": "不可用" }, unavailable.map(row).join(""))) : "")
    + (unavailable.length || !usable.length || s.query.trim() || s.why ? el("button", { type: "button", "data-act": "why" }, s.why ? "收起诊断" : "为什么找不到这个工具") : "")
    + (s.why ? renderWhy(DIAG.whyNot(s)) : "")
    + el("p", { class: "cs-meta" }, "Alt+↑/↓ 调整顺序；固定和别名只影响排列和搜索，不改变能否运行。"));
}
import * as PICK from "./picker.js";
import * as DIAG from "./diagnose.js";
/** P38: the diagnosis block (plain text; only kinds, counts and reasons). @param {ReturnType<typeof DIAG.whyNot>} d */
export function renderWhy(d) {
  return el("section", { "aria-label": "为什么找不到这个工具", class: "cs-why-box" },
    d.lines.map((l) => el("p", {}, esc(l))).join("")
    + d.groups.map((g) => el("h4", {}, `${esc(g.label)}（${g.items.length}）`) + el("ul", {}, g.items.map((it) => el("li", {}, `${esc(it.name)} · ${esc(it.source)}：${esc(it.text)}`)).join(""))).join("")
    + (d.groups.length ? "" : el("p", {}, "所有适用的工具都已列出"))
    + el("p", {}, d.actions.map((a) => el("button", { type: "button", "data-act": "diag", "data-arg": a.act + (a.arg ? `:${a.arg}` : "") }, esc(a.label))).join("")));
}

/** P35: "我的样例" for one script (management page; the author page shows the same block). @param {import("./samples.js").SamplesState} s */
export function renderSamples(s) {
  const head = el("h2", { id: "pp-samples-title" }, `我的样例 · ${esc(s.script.name)}`) + el("p", { class: "cs-meta" }, `${esc(s.script.source)} · 只用你手写的虚构输入；不会从选区、历史或临时任务取样；运行是隔离的模拟，不写历史、不复制、不发送`);
  if (!s.on) return el("section", { "aria-labelledby": "pp-samples-title" }, head + el("p", {}, "“我的样例”未开启"));
  if (s.untestable) return el("section", { "aria-labelledby": "pp-samples-title" }, head + el("p", { role: "status" }, `不能用样例测试：${esc(s.untestable)}`));
  const row = (/** @type {import("./samples.js").Sample} */ x) => {
    const r = s.results[x.id];
    const v = r?.verdict;
    const where = v && v.line ? `第 ${v.line} 行第 ${v.column} 列起，${esc(v.kind ?? "")}（预期 ${v.expectedLen} 字，结果 ${v.gotLen} 字）` : v?.code ? `错误码 ${esc(v.code)}` : v?.reasons ? esc(v.reasons.join("；")) : v?.reason ? esc(v.reason) : "";
    const open = s.viewing === x.id && r;
    return el("li", { "data-sample": String(x.id) }, el("span", { class: "cs-name" }, esc(x.name)) + " "
      + el("span", { class: "cs-meta", role: "status" }, r ? `${esc(v.state)}${where ? "：" + where : ""}${r.revision !== x.revision ? "（样例已改，需重新运行）" : ""}` : "尚未运行")
      + " " + (r ? el("button", { type: "button", "data-act": "view", "data-arg": String(x.id) }, "查看结果") : "")
      + el("button", { type: "button", "data-act": "edit", "data-arg": String(x.id) }, "编辑") + el("button", { type: "button", "data-act": "copy", "data-arg": String(x.id) }, "复制")
      + el("button", { type: "button", "data-act": "delete", "data-arg": String(x.id), "aria-label": `删除样例“${x.name}”` }, "删除")
      + (open ? el("div", { class: "cs-compare" },
        el("p", {}, "输入") + el("pre", {}, esc(visible(x.input))) + el("p", {}, "预期") + el("pre", {}, esc(visible(x.expected)))
        + el("p", {}, "这次结果") + el("pre", {}, r.output === null ? "（没有结果）" : esc(visible(r.output)))
        + (r.output !== null && v.state !== "通过" && r.revision === x.revision ? el("button", { type: "button", "data-act": "accept", "data-arg": String(x.id) }, "用这次结果替换预期") : "")) : ""));
  };
  const ed = s.editing;
  const editor = ed ? el("div", { role: "group", "aria-label": ed.id === null ? "新样例" : "编辑样例" },
    el("label", { for: "pp-s-name" }, "名称") + el("input", { id: "pp-s-name", value: ed.name, "data-key": "name" })
    + el("label", { for: "pp-s-input" }, "输入（请写虚构内容）") + el("textarea", { id: "pp-s-input", "data-key": "input" }, esc(ed.input))
    + el("label", { for: "pp-s-exp" }, "预期结果") + el("textarea", { id: "pp-s-exp", "data-key": "expected" }, esc(ed.expected))
    + (ed.error ? el("p", { role: "alert" }, esc(ed.error)) : "")
    + el("button", { type: "button", "data-act": "save" }, "保存") + el("button", { type: "button", "data-act": "cancel" }, "取消")) : "";
  const anyFail = Object.values(s.results).some((r) => r.verdict.state !== "通过");
  const hint = s.hint ? el("div", { role: "dialog", "aria-label": "修复提示预览" },
    el("pre", {}, esc(s.hint.include ? s.hint.withSamples : s.hint.text))
    + el("label", {}, el("input", { type: "checkbox", "data-act": "include", checked: s.hint.include }) + " 附上上面的虚构样例")
    + el("p", { class: "cs-meta" }, "提示只复制到你的剪贴板，不会发送给任何 AI 或服务。")
    + el("button", { type: "button", "data-act": "copyHint" }, "复制提示") + el("button", { type: "button", "data-act": "closeHint" }, "关闭")) : "";
  return el("section", { "aria-labelledby": "pp-samples-title" }, head
    + (s.notice ? el("p", { role: "status" }, esc(s.notice)) : "")
    + (s.samples.length ? el("ul", { class: "cs-list" }, s.samples.map(row).join("")) : el("p", {}, "还没有样例。写一段虚构输入和你期望的结果，以后改脚本时可以一键重跑。"))
    + el("button", { type: "button", "data-act": "add" }, "新建样例") + el("button", { type: "button", "data-act": "run" }, "全部重新运行")
    + (anyFail && !s.hint ? el("button", { type: "button", "data-act": "hint" }, "生成修复提示") : "")
    + editor + hint
    + el("h3", {}, "作者内置样例") + el("p", { class: "cs-meta" }, s.author.length ? "" : "这个脚本包没有内置样例（格式 1 不含样例字段）。你的样例与脚本包分开保存，更新脚本不会覆盖它们。"));
}
import { visible } from "./samples.js";

const KIND = /** @type {Record<string, string>} */ ({ same: "相同", del: "删除", add: "新增", mod: "修改" });
/**
 * P36: the changes view. Text labels next to every row (not colour alone), whitespace and line
 * ends made visible, plain text only. `narrow` forces one column.
 * @param {import("./changes.js").ChangesState} s @param {{ narrow?: boolean, a?: string, b?: string }} [o]
 */
export function renderChanges(s, o = {}) {
  const a = o.a ?? "原文", b = o.b ?? "结果";
  const head = el("h3", { id: "pp-ch-title" }, `查看变化：${esc(a)} → ${esc(b)}`);
  const wrap = (/** @type {string} */ body) => el("section", { "aria-labelledby": "pp-ch-title", class: "cs-changes" }, head + body + el("button", { type: "button", "data-act": "chClose" }, "关闭"));
  if (s.status === "closed") return "";
  if (s.status === "unavailable" || s.status === "stale") return wrap(el("p", { role: "status" }, `无法比较：${esc(s.why ?? "")}`) + (s.status === "stale" ? el("button", { type: "button", "data-act": "chOpen" }, "重新查看变化") : ""));
  if (s.status === "waiting") return wrap(el("p", { role: "status" }, "正在比较…") + el("button", { type: "button", "data-act": "chCancel" }, "取消比较"));
  if (s.status === "cancelled") return wrap(el("p", { role: "status" }, "比较已取消，没有结果"));
  const d = s.data;
  const status = el("p", { role: "status" }, esc(PCH.spoken(d)));
  if (d.state === "same") return wrap(status);
  if (d.state === "summary") return wrap(status + el("p", {}, "内容超出比较上限，以上只是摘要，不代表中间部分相同；摘要不能复制为结果。"));
  const single = o.narrow || s.layout === "single";
  const m = (/** @type {string} */ t) => esc(PCH.mark(t, s.marks));
  const chars = (/** @type {any[]} */ cs, /** @type {"a" | "b"} */ side) => cs.filter((c) => c[0] === "=" || c[0] === (side === "a" ? "-" : "+"))
    .map((c) => (c[0] === "=" ? m(c[1].replace(/\r?\n$|\r$/, "")) : el(side === "a" ? "del" : "ins", {}, `[${side === "a" ? "删" : "增"}:${m(c[1].replace(/\r?\n$|\r$/, ""))}]`))).join("");
  const cell = (/** @type {any} */ r, /** @type {"a" | "b"} */ side) => {
    const t = side === "a" ? r.at : r.bt, e = side === "a" ? r.ae : r.be, num = side === "a" ? r.a : r.b;
    if (t === undefined) return el("td", {}, "");
    return el("td", {}, `${num} ` + (r.chars ? chars(r.chars, side) : m(t)) + el("span", { class: "cs-meta" }, PCH.endMark(e, s.marks)));
  };
  const rows = d.rows.map((/** @type {any} */ r, /** @type {number} */ i) => {
    const cur = i === s.at ? { "aria-current": "true" } : {};
    if (r.k === "skip") return el("tr", {}, el("td", { colspan: single ? "2" : "3" }, `…… 省略 ${r.n} 行相同内容`));
    const label = el("th", { scope: "row" }, KIND[r.k] + (r.note ? `（${esc(r.note)}）` : ""));
    if (single) {
      const parts = r.k === "mod" ? cell(r, "a") + "" : r.k === "del" ? cell(r, "a") : cell(r, "b");
      return r.k === "mod" ? el("tr", cur, label + cell(r, "a")) + el("tr", {}, el("th", { scope: "row" }, "改为") + cell(r, "b")) : el("tr", cur, label + parts);
    }
    return el("tr", cur, label + cell(r, "a") + cell(r, "b"));
  }).join("");
  const tools = el("p", {}, el("button", { type: "button", "data-act": "chLayout" }, single ? "并排显示" : "单列显示")
    + el("button", { type: "button", "data-act": "chMarks" }, s.marks ? "隐藏空白标记" : "显示空白标记")
    + el("span", { class: "cs-meta" }, " F7 或 n 下一处变化，Shift+F7 或 p 上一处"));
  return wrap(status + tools + el("table", { "aria-label": `${a}与${b}的逐行变化` },
    (single ? "" : el("thead", {}, el("tr", {}, el("th", {}, "变化") + el("th", {}, esc(a)) + el("th", {}, esc(b))))) + el("tbody", {}, rows)));
}
import * as PCH from "./changes.js";

/** P37: the version page's impact section. @param {import("./impact.js").ImpactState} s */
export function renderImpact(s) {
  const r = s.report;
  const p = (/** @type {any} */ x) => el("li", {}, `${esc(x.name)}：` + el("strong", {}, esc(x.state)) + (x.reasons.length ? el("ul", {}, x.reasons.map((/** @type {string} */ w) => el("li", {}, esc(w))).join("")) : ""));
  const sm = (/** @type {any} */ x) => el("li", {}, `${esc(x.name)}：${esc(x.state)}`
    + (x.changed ? " " + el("button", { type: "button", "data-act": "viewDiff", "data-arg": String(x.id) }, "查看结果变化") : ""));
  const done = s.decision === "cancelled" || s.decision === "updated";
  return el("section", { "aria-labelledby": "pp-imp-title" },
    el("h2", { id: "pp-imp-title" }, `更新到 ${esc(r.to)} 会影响我的哪些用法（当前 ${esc(r.from)}）`)
    + (s.notice ? el("p", { role: "status" }, esc(s.notice)) : "")
    + (r.oldBlocked ? el("p", {}, `旧版本不会运行：${esc(r.oldBlocked)}`) : "")
    + el("h3", {}, "权限") + (r.permsAdded.length ? el("p", { role: "alert" }, `新版本新增权限：${esc(r.permsAdded.join("、"))}。样例结果相同也不代表这项权限可以接受，需要你确认。`) : el("p", {}, "权限没有增加"))
    + el("h3", {}, `常用动作（${r.presets.length}）`) + el("ul", {}, r.presets.map(p).join(""))
    + el("h3", {}, `我的样例（${r.samples.length}）`) + el("ul", {}, r.samples.map(sm).join(""))
    + (done ? "" : el("p", {}, (r.samples.length ? el("button", { type: "button", "data-act": "runSamples", disabled: s.running }, s.running ? "正在隔离运行…" : "用我的样例试新旧版本") : "")
      + el("button", { type: "button", "data-act": "cancel" }, "取消更新") + el("button", { type: "button", "data-act": "confirm" }, s.stale ? "重新核实" : "确认更新")))
    + renderChanges(s.view, { a: "旧版本结果", b: "新版本结果" }));
}

/** P40–P41: the experimental result window. @param {import("./derived.js").RW} s */
export function renderResultWindow(s) {
  if (s.closed) return el("p", { role: "status" }, "结果窗已关闭，内容已释放");
  const text = s.revs[s.cur];
  const sel = s.sel && s.sel.rev === s.cur ? s.sel : null;
  const shown = sel ? esc(text.slice(0, sel.start)) + el("mark", {}, esc(text.slice(sel.start, sel.end))) + esc(text.slice(sel.end)) : esc(text);
  const m = s.menu ? el("ul", { "aria-label": s.menu === "part" ? "处理选中部分" : "继续处理" }, DRV.menu(s).map((x) => el("li", {},
    el("button", { type: "button", "data-act": "pick", "data-arg": x.install, "aria-disabled": x.usable ? null : "true" }, esc(x.name)) + (x.usable ? (x.note ? el("span", { class: "cs-meta" }, " " + esc(x.note)) : "") : el("span", { class: "cs-meta" }, " " + esc(x.reasons.join("；")))))).join("")) : "";
  const cands = s.candidates.map((c) => el("div", { class: "cs-candidate" }, el("p", {}, `“${esc(c.tool)}”对选中部分的结果：`) + el("pre", {}, esc(c.output))
    + (c.rev === s.cur ? el("button", { type: "button", "data-act": "apply", "data-arg": String(c.id) }, "应用到本窗") : el("p", { role: "status" }, "结果已变化，不能用旧选区应用，请重新选择")))).join("");
  return el("section", { "aria-labelledby": "pp-rw-title" },
    el("h2", { id: "pp-rw-title" }, `结果窗（实验）· 第 ${s.cur} 版`) + el("p", { class: "cs-meta" }, (s.temporary ? "临时任务：本窗内容不保存，" : "") + "每一步都只在本窗内，不写历史、不改原选区、不写系统剪贴板") + el("p", { class: "cs-meta" }, esc(DRV.NO_GLOSSARY))
    + (s.notice ? el("p", { role: "status" }, esc(s.notice)) : "")
    + el("pre", { "aria-label": "当前结果" }, shown)
    + el("p", {}, (sel ? `已选中 ${sel.end - sel.start} 个字符 ` : "未选中文字 ")
      + el("button", { type: "button", "data-act": "openPart", "aria-disabled": sel ? null : "true" }, "处理选中部分")
      + el("button", { type: "button", "data-act": "openAll" }, "继续处理整份结果")
      + el("button", { type: "button", "data-act": "undo", "aria-disabled": s.cur > 0 ? null : "true" }, "撤销上一步")
      + el("button", { type: "button", "data-act": "copy" }, "复制当前结果"))
    + (s.askCopy ? el("div", { role: "alertdialog", "aria-label": "复制前确认" }, el("p", {}, "这是临时任务的结果。复制后，系统剪贴板历史、云剪贴板和其他应用可能取得这段文字；它不会进入 vPaste 历史。")
      + el("button", { type: "button", "data-act": "copyConfirm" }, "仍要复制") + el("button", { type: "button", "data-act": "copyCancel" }, "不复制")) : "")
    + m + cands
    + (s.steps.length ? el("h3", {}, "最近步骤") + el("ol", {}, s.steps.map((x) => el("li", {}, `${esc(x.tool)}：第 ${x.from} 版${x.to === null ? "" : ` → 第 ${x.to} 版`}，${esc(x.state)}`)).join("")) : ""));
}
import * as DRV from "./derived.js";

/** P42: the glossary page. @param {import("./glossary.js").GState} s */
export function renderGlossary(s) {
  if (!s.on) return el("section", {}, el("h2", {}, "词表") + el("p", {}, "词表未开启"));
  const table = (/** @type {import("./glossary.js").Table} */ t) => {
    const bs = s.bindings.filter((b) => b.g === t.id);
    return el("li", { "data-glossary": String(t.id) }, el("strong", {}, esc(t.name)) + el("span", { class: "cs-meta" }, ` · ${t.entries.length} 条 · 第 ${t.revision} 版`)
      + el("ul", {}, t.entries.slice(0, 5).map((e) => el("li", {}, `${esc(e.from)} → ${e.to === "" ? "（删除）" : esc(e.to)}`)).join("") + (t.entries.length > 5 ? el("li", {}, `另有 ${t.entries.length - 5} 条`) : ""))
      + el("p", {}, `绑定：${bs.length ? bs.map((b) => esc(b.label) + " " + el("button", { type: "button", "data-act": "unbind", "data-arg": `${t.id}:${b.kind}:${b.target}`, "aria-label": `解除“${b.label}”的绑定` }, "解除")).join("、") : "无"}`)
      + el("button", { type: "button", "data-act": "edit", "data-arg": String(t.id) }, "编辑") + el("button", { type: "button", "data-act": "copy", "data-arg": String(t.id) }, "复制")
      + el("button", { type: "button", "data-act": "preview", "data-arg": String(t.id) }, "用示例文字预览")
      + el("button", { type: "button", "data-act": "askDelete", "data-arg": String(t.id), "aria-label": `删除词表“${t.name}”` }, "删除")
      + (s.preview?.id === t.id ? el("div", { class: "cs-compare" }, el("p", {}, "示例") + el("pre", {}, esc(s.preview.text))
        + (s.preview.result.ok ? el("p", {}, `替换 ${s.preview.result.count} 处后`) + el("p", { class: "cs-meta" }, esc(GLS.appliedNotice(s.preview.result.count))) + el("pre", {}, esc(s.preview.result.text)) : el("p", { role: "alert" }, esc(s.preview.result.error)))) : "")
      + (s.confirmDelete?.id === t.id ? el("div", { role: "alertdialog", "aria-label": "删除前确认" }, el("p", {}, s.confirmDelete.impact.length ? `删除后这些绑定会一起解除：${esc(s.confirmDelete.impact.join("、"))}` : "这个词表没有绑定")
        + el("button", { type: "button", "data-act": "delete", "data-arg": String(t.id) }, "确认删除") + el("button", { type: "button", "data-act": "cancel" }, "取消")) : ""));
  };
  const ed = s.editing;
  return el("section", { "aria-labelledby": "pp-gl-title" }, el("h2", { id: "pp-gl-title" }, "词表")
    + el("p", { class: "cs-meta" }, "按原文逐字替换：区分大小写，同一位置取最长的原文，只替换一遍。不支持正则或模板。" + GLS.SCOPE_NOTE + "。替换后的文字可能含有你写进词表的私人信息，复制或分享前请留意。")
    + (s.notice ? el("p", { role: "status" }, esc(s.notice)) : "")
    + el("input", { type: "search", "aria-label": "搜索词表名称、原文或替换为", value: s.query, "data-key": "query" })
    + el("ul", { class: "cs-list" }, GLS.visible(s).map(table).join("")) + el("button", { type: "button", "data-act": "add" }, "新建词表")
    + (ed ? el("div", { role: "group", "aria-label": ed.id === null ? "新词表" : "编辑词表" }, el("label", { for: "pp-g-name" }, "名称") + el("input", { id: "pp-g-name", "data-key": "name", value: ed.name })
      + el("label", { for: "pp-g-rows" }, "每行一条：原文 => 替换为（替换为留空表示删除）") + el("textarea", { id: "pp-g-rows", "data-key": "rows" }, esc(ed.rows))
      + (ed.error ? el("p", { role: "alert" }, esc(ed.error)) : "") + el("button", { type: "button", "data-act": "save" }, "保存") + el("button", { type: "button", "data-act": "cancel" }, "取消")) : ""));
}
import * as GLS from "./glossary.js";

/** P43: "数据与存储". @param {import("./datastore.js").DState} s */
export function renderData(s) {
  const inv = s.inv;
  const rows = inv.items.map((/** @type {any} */ i) => el("tr", {}, el("th", { scope: "row" }, esc(i.category)) + el("td", {}, String(i.count)) + el("td", {}, DST.size(i.bytes)) + el("td", {}, esc(i.note)))).join("");
  const plan = s.asking ? el("div", { role: "alertdialog", "aria-label": `${s.asking.action}前确认` },
    el("p", {}, `${esc(s.asking.action)}会影响：${s.asking.objects.length ? esc(s.asking.objects.join("、")) : "没有可处理的内容"}`)
    + el("p", {}, s.asking.recoverable ? "之后可以重新设置。" : "删除后无法恢复。")
    + (s.asking.inFlight ? el("p", {}, `有 ${s.asking.inFlight} 个任务正在运行，它们会用开始时的内容运行完。`) : "")
    + el("button", { type: "button", "data-act": "confirm" }, `确认${esc(s.asking.action)}`) + el("button", { type: "button", "data-act": "cancel" }, "取消")) : "";
  return el("section", { "aria-labelledby": "pp-data-title" }, el("h2", { id: "pp-data-title" }, `数据与存储 · ${esc(s.name)}`)
    + (s.notice ? el("p", { role: "status" }, esc(s.notice)) : "")
    + el("table", { "aria-label": "按类别" }, el("thead", {}, el("tr", {}, el("th", {}, "类别") + el("th", {}, "数量") + el("th", {}, "逻辑大小") + el("th", {}, "说明"))) + el("tbody", {}, rows))
    + el("p", {}, `本工具独占：${DST.size(inv.ownBytes)}（按保存的值计算，不是磁盘占用）`)
    + (inv.shared.length ? el("h3", {}, "共享") + el("ul", {}, inv.shared.map((/** @type {any} */ g) => el("li", {}, `词表“${esc(g.name)}”：${DST.size(g.bytes)}，另有 ${g.elsewhere} 处在用；只计一次`)).join("")) : "")
    + el("p", {}, inv.plans.map((/** @type {any} */ p) => el("button", { type: "button", "data-act": "ask", "data-arg": p.action }, esc(p.action))).join(""))
    + plan + el("p", { class: "cs-meta" }, "卸载时可以保留这些个人资料；重新安装同一来源的脚本时，由你选择是否重新关联。"));
}
import * as DST from "./datastore.js";

const RC = /** @type {Record<string, string>} */ ({ presets: "常用动作", samples: "样例", glossaries: "词表", bindings: "词表绑定", aliases: "别名", unbound: "未绑定资料包", skipped: "跳过（已存在）", needs_check: "需检查的常用动作", sources_for_review: "待审查的脚本源码" });
/** P44: the pack dialog. @param {import("./pack.js").PState} s */
export function renderPack(s) {
  const box = (/** @type {string} */ k, /** @type {string} */ label, /** @type {boolean} */ on) => el("label", {}, el("input", { type: "checkbox", "data-act": "tick", "data-arg": k, checked: on }) + " " + label);
  const exportPart = el("h3", {}, "导出") + el("p", {}, "默认包含：所选脚本的引用（来源、版本与代码摘要）、别名、顺序、常用动作。")
    + el("p", {}, box("samples", "同时导出我的样例", s.samples) + " " + box("glossaries", "同时导出词表", s.glossaries) + " " + box("sources", "附带脚本源码（导入时仍需审查）", s.sources))
    + (s.samples || s.glossaries ? el("p", { role: "alert" }, "样例和词表以明文保存在资料包里，请只放虚构或可公开的内容。") : "")
    + el("p", { class: "cs-meta" }, "不会导出：凭据、账号、文件路径、设备绑定、信任、授权、原文历史、任务日志、临时内容和缓存。校验值只能核对内容未改动，不能证明来源。")
    + el("button", { type: "button", "data-act": "export" }, "导出资料包");
  const importPart = el("h3", {}, "导入") + (s.step === "checked" ? el("ul", {}, s.notes.map((x) => el("li", {}, esc(x))).join(""))
    + el("p", {}, ["skip", "keepBoth", "overwrite"].map((c) => el("label", {}, el("input", { type: "radio", name: "pp-conflict", "data-act": "conflict", "data-arg": c, checked: s.conflict === c }) + " " + ({ skip: "已存在的跳过（默认）", keepBoth: "保留两份", overwrite: "覆盖已存在的" })[c])).join(" "))
    + el("button", { type: "button", "data-act": "import" }, "导入") : el("p", {}, "选择资料包后先检查，再决定是否导入。"))
    + (s.step === "done" ? el("p", { role: "status" }, "导入完成：" + Object.entries(s.receipt).filter(([, v]) => v).map(([k, v]) => `${RC[k] ?? k} ${v}`).join("，")) : "")
    + (s.step === "failed" ? el("p", { role: "alert" }, esc(s.error ?? "")) : "");
  return el("section", { "aria-labelledby": "pp-pack-title" }, el("h2", { id: "pp-pack-title" }, "备份与迁移") + exportPart + importPart);
}
