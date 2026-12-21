// @ts-check
/**
 * HTML for "脚本管理 → 新建". The full source is shown escaped inside <pre>, never run or
 * highlighted with markup from the package. Secret settings show only their state.
 */
import { esc, el } from "./html.js";
import { previewFacts, diff, missingSettings } from "./author.js";

/** @param {import("./author.js").AuthorState} s */
function steps(s) {
  return el("ol", { class: "cs-steps" },
    el("li", {}, el("button", { type: "button", id: "copy-spec", "aria-describedby": "copy-spec-note" }, "复制生成规范")
      + el("span", { id: "copy-spec-note" }, "会替换当前剪贴板内容"))
    + el("li", {}, "用自己的话向你选用的 AI 说明需求，用虚构例子即可，不必提供真实内容、路径或密钥")
    + el("li", {}, el("label", { for: "paste-box" }, "粘贴完整回答") + el("textarea", { id: "paste-box", "aria-describedby": "paste-note" }, s.draft ? esc(s.draft.text) : "")
      + el("span", { id: "paste-note" }, "粘贴本身不会运行")));
}

/** @param {import("./author.js").AuthorState} s */
function problem(s) {
  const p = s.problem;
  if (!p) return "";
  const where = p.line ? el("span", { class: "cs-where" }, `（第 ${p.line} 行${p.column ? `第 ${p.column} 列` : ""}）`) : "";
  const fix = p.fixable ? el("button", { type: "button", id: "preview-fix" }, "预览修复提示词") : "";
  return el("div", { role: "alert", class: "cs-problem", "data-code": p.code }, el("p", {}, `${esc(p.stage)}：${esc(p.message)}`) + where
    + (p.fix ? el("p", { class: "cs-fix" }, `改法：${esc(p.fix)}`) : "") + fix);
}

/** @param {import("./author.js").AuthorState} s */
function preview(s) {
  if (!s.pkg) return "";
  const m = s.pkg.manifest;
  const f = previewFacts(m);
  const same = s.installed.filter((x) => x.id === m.id);
  const list = (/** @type {string[]} */ xs) => el("ul", {}, xs.map((x) => el("li", {}, esc(x))).join(""));
  const target = same.length ? el("fieldset", {}, el("legend", {}, "保存方式")
    + el("label", {}, el("input", { type: "radio", name: "target", value: "new", checked: s.target === "new" }) + "另存为新脚本")
    + same.map((x) => el("label", {}, el("input", { type: "radio", name: "target", value: x.install, checked: s.target === x.install })
      + `替换已安装的 ${esc(x.version)}（变化：${esc(diff(x.manifest, m, x.digest, s.pkg?.digest ?? "").join("、") || "无")}）`)).join("")) : "";
  return el("section", { "aria-label": "导入预览" },
    el("h2", {}, esc(f.name)) + el("p", {}, `来源　${s.draft?.via === "file" ? "打开的文件" : "粘贴的内容"} · 版本 ${esc(f.version)}`)
    + (f.risks.length ? el("div", { role: "note", class: "cs-warn" }, list(f.risks)) : "")
    + el("p", {}, `输入　${esc(f.input.join("、"))}`) + el("p", {}, `输出　${esc(f.output)}`)
    + el("h3", {}, "权限") + list(f.permissions)
    + (f.dependencies.length ? el("h3", {}, "依赖") + list(f.dependencies.map((/** @type {any} */ d) => `${d.key}（最低 ${d.minimum ?? d.version ?? "-"}）`)) : "")
    + el("h3", {}, "完整代码") + el("pre", { tabindex: 0, "aria-label": "完整代码" }, esc(s.pkg.canonical))
    + target
    + el("div", {}, el("button", { type: "button", id: "save" }, s.problem ? "保存为不可运行草稿" : "保存") + el("button", { type: "button" }, "返回编辑") + el("button", { type: "button" }, "取消")));
}

/** @param {import("./author.js").AuthorState} s */
function saved(s) {
  const rec = s.installed.find((x) => x.install === s.target);
  if (!rec) return "";
  const fields = rec.manifest.settings.map((/** @type {any} */ f) => {
    const v = s.settings[rec.install]?.[f.key] ?? f.default;
    switch (f.type) {
      case "secret": return el("p", {}, `${esc(f.label)}：${esc(s.secrets[rec.install]?.[f.key] ?? "未配置")}` + el("button", { type: "button" }, "绑定账号"));
      case "boolean": return el("label", {}, el("input", { type: "checkbox", checked: v === true }) + esc(f.label));
      case "choice": return el("label", {}, esc(f.label) + el("select", { required: f.required }, f.options.map((/** @type {string} */ o) => el("option", { selected: o === v }, esc(o))).join("")));
      default: return el("label", {}, esc(f.label) + el("input", { type: "text", required: f.required, value: typeof v === "string" ? v : "" }));
    }
  }).join("");
  const missing = missingSettings(s, rec.install);
  const trial = s.trial ? el("section", { "aria-label": "模拟试运行" }, el("p", {}, "模拟") + el("p", {}, `已演练：${esc(s.trial.rehearsed.join("、"))}`)
    + el("p", {}, `未测：${esc(s.trial.untested.join("、"))}`)) : "";
  return el("section", { "aria-label": "已保存" }, el("p", { role: "status" }, `已保存 ${esc(rec.manifest.name)} ${esc(rec.version)}，未运行`)
    + (fields ? el("form", { "aria-label": "设置" }, fields) : "")
    + (missing.length ? el("p", {}, `真实运行前还需补全：${esc(missing.join("、"))}`) : "")
    + el("div", {}, el("button", { type: "button", id: "done" }, "完成") + (rec.runnable ? el("button", { type: "button", id: "trial" }, "试运行（模拟）") : "")) + trial);
}

/** @param {import("./author.js").AuthorState} s */
function fix(s) {
  if (!s.fix) return "";
  return el("section", { "aria-label": "修复提示词" }, el("pre", { tabindex: 0, "aria-label": "修复提示词全文" }, esc(s.fix.text))
    + s.fix.extras.map((x, i) => el("label", {}, el("input", { type: "checkbox", "data-index": i, checked: x.on }) + `${esc(x.label)}：${esc(x.text)}`)).join("")
    + el("button", { type: "button", id: "copy-fix" }, "复制"));
}

/** @param {import("./author.js").AuthorState} s */
export function renderAuthor(s) {
  const body = s.step === "preview" ? preview(s) : s.step === "saved" || s.step === "done" ? saved(s) : steps(s);
  const notice = s.notices.length ? el("p", { role: "status" }, esc(s.notices[s.notices.length - 1])) : "";
  return el("div", { class: "cs-author", "aria-label": "新建脚本" }, notice + problem(s) + body + fix(s));
}
