// @ts-check
/**
 * Work order 42: "脚本管理 → 新建" (F1 three steps, F2 pipeline, F3 settings, F4 optional
 * trial, F5 repair prompt).
 *
 * The boundary stage runs here: only an explicit paste or opened file is looked at, and only
 * text that is exactly one raw script goes on. Format, static and compatibility checks are
 * the host's import (contract + ES2022 pre-parse); their outcome arrives as an `imported`
 * fact. Saving only registers a version: no run, no trust. The repair prompt is built from
 * host-made fields only (stage, code, whitelisted field path, line, column, declared output);
 * input, secrets, paths, script text, script name and free error text never go in.
 */

export const LIMIT_RAW = 2_097_152; // bytes, same as contract::package::LIMIT_RAW
const HEADER = "// @vpaste-script 1";
export const OUTPUTS = ["copyText", "replaceText", "panel", "saveFile", "mailReceipt"];
const TOP = ["id", "name", "description", "version", "sdk", "platforms", "tier", "input", "output", "permissions", "settings", "dependencies", "assets"];
// Nested manifest keys, exactly those the import contract accepts (contract/src/package.rs;
// checked by cs-checks ui_fixtures author_field_table_matches_the_import_contract, P3 F-08).
const SUB = ["op", "service", "types", "credential", "key", "label", "type", "required", "options", "default", "kind", "platform", "version", "sha256", "data"];

export const OUTPUT_TEXT = /** @type {Record<string, string>} */ ({ copyText: "复制到剪贴板", replaceText: "替换原选区", panel: "在面板中显示", saveFile: "另存为文件", mailReceipt: "显示发送回执" });
const INPUT_TEXT = /** @type {Record<string, string>} */ ({ text: "文字", files: "文件", image: "图片" });

/**
 * @typedef {{ ok: true, manifest: any, digest: string, canonical: string, sdkProblem: string | null }
 *   | { ok: false, code: string, field: string | null, line: number | null, column: number | null }} ImportResult
 * @typedef {{ install: string, id: string, version: string, digest: string, manifest: any, runnable: boolean, trusted: boolean }} Installed
 * @typedef {{ stage: string, code: string, field: string | null, line: number | null, column: number | null, message: string, fixable: boolean, output?: string, kind?: string, fix?: string }} Problem
 * @typedef {{ step: "start" | "checking" | "preview" | "saved" | "done", installed: Installed[], draft: null | { text: string, via: "paste" | "file", hint?: { kind: "notOne", message: string, line: number } },
 *   problem: Problem | null, pkg: null | Extract<ImportResult, { ok: true }>, target: string, clipboard: { text: string, host: true }[],
 *   notices: string[], starts: number, simulated: number, trial: null | { mode: "模拟", rehearsed: string[], untested: string[] },
 *   settings: Record<string, Record<string, unknown>>, secrets: Record<string, Record<string, "已配置" | "未配置" | "需重绑">>,
 *   fix: null | { text: string, extras: { label: string, text: string, on: boolean }[] }, seq: number }} AuthorState
 */

/** @param {Installed[]} [installed] @returns {AuthorState} */
export function author(installed = []) {
  return { step: "start", installed, draft: null, problem: null, pkg: null, target: "new", clipboard: [], notices: [], starts: 0, simulated: 0,
    trial: null, settings: {}, secrets: {}, fix: null, seq: installed.length };
}

/**
 * F2 boundary: decide, without guessing, whether the paste is exactly one raw script.
 * P9-05: only what the host importer would certainly refuse is refused here (empty, over the
 * limit, or not starting with the script header). A text that starts with the header goes to
 * the host, which alone decides: a later header line or fence line may sit inside a comment of
 * a valid script. Such a line is kept as a hint, and if the host refuses the text, the hint
 * (two scripts, a fence) is the message shown, since it names the likelier cause.
 * @param {string} text
 * @returns {{ ok: true, hint?: { kind: "notOne", message: string, line: number } } | { ok: false, kind: "empty" | "limit" | "explanation" | "notOne", message: string, line?: number }}
 */
export function boundary(text) {
  if (new TextEncoder().encode(text).length > LIMIT_RAW) return { ok: false, kind: "limit", message: "内容超过导入上限" };
  const t = text.replace(/^﻿/, "");
  if (t.trim() === "") return { ok: false, kind: "empty", message: "没有可导入的内容" };
  const lines = t.split(/\r?\n/);
  const heads = lines.flatMap((l, i) => (l.startsWith("// @vpaste-script") ? [i + 1] : []));
  if (heads.length === 0) return { ok: false, kind: "explanation", message: "这段内容是说明，未导入脚本" };
  if (!t.startsWith(HEADER)) {
    const fence = lines.findIndex((l) => l.startsWith("```"));
    if (fence >= 0 && fence < heads[0] - 1) return { ok: false, kind: "notOne", message: `未识别到一个完整脚本：第 ${fence + 1} 行有文档围栏`, line: fence + 1 };
    return { ok: false, kind: "notOne", message: `未识别到一个完整脚本：脚本应从第 1 行开始，现在在第 ${heads[0]} 行`, line: heads[0] };
  }
  if (heads.length > 1) return { ok: true, hint: { kind: "notOne", message: `未识别到一个完整脚本：第 ${heads[0]} 行和第 ${heads[1]} 行各有一段`, line: heads[1] } };
  const i = lines.findIndex((l) => l.startsWith("```"));
  if (i >= 0) return { ok: true, hint: { kind: "notOne", message: `未识别到一个完整脚本：第 ${i + 1} 行有文档围栏`, line: i + 1 } };
  return { ok: true };
}

/** A field path is echoed only if every segment is a known manifest key or an index. @param {string | null} f */
export function safeField(f) {
  if (!f) return null;
  const segs = f.split("/").slice(1);
  if (segs.length === 0) return null;
  const ok = segs.every((s, i) => (i === 0 ? TOP.includes(s) : /^\d{1,3}$/.test(s) || SUB.includes(s)));
  return ok ? f : null;
}

/**
 * Where an import problem is, from the importer's own line and column, then what is wrong.
 * A field path is echoed only when every segment is known (see safeField).
 * @param {string | null} field @param {number | null} line @param {number | null} [column]
 */
export function importMessage(field, line, column = null) {
  const where = line ? `第 ${line} 行${column ? `第 ${column} 列` : ""}：` : "";
  const sf = safeField(field);
  if (sf === "/output") return `${where}output 不支持，选择 ${OUTPUTS.join("、")} 之一`;
  if (sf) return `${where}${sf.slice(1)} 不符合格式`;
  if (field) return `${where}清单含有未支持的字段`;
  return `${where}不符合脚本格式 1`;
}

/**
 * P9-01: every code the host can report, by who can act on it. "script": the package itself
 * must change, so a repair prompt may be offered. "local": the setup, a service, the disk,
 * the link to the executor or the user's own decision; guidance here, never a prompt that
 * asks an external AI to "fix" the script. Checked against contract ALL_CODES by cs-checks.
 * @type {Record<string, { owner: "script" | "local", message: string }>}
 */
export const CODE_OWNER = {
  FORMAT_INVALID: { owner: "script", message: "脚本格式不符合要求，需要修改脚本" },
  LIMIT_EXCEEDED: { owner: "script", message: "超出大小或数量上限，需要精简脚本或结果" },
  SCRIPT_ERROR: { owner: "script", message: "脚本运行时出错，需要修改脚本" },
  RESULT_INVALID: { owner: "script", message: "脚本返回的结果与声明的输出不符，需要修改脚本" },
  ARG_INVALID: { owner: "script", message: "脚本调用接口时参数不符合要求，需要修改脚本" },
  PERMISSION_DENIED: { owner: "local", message: "授权未通过，本次结束；如需继续请重新运行并允许" },
  SDK_UNSUPPORTED: { owner: "local", message: "宿主不支持该 SDK 版本，可保留为草稿" },
  PLATFORM_UNSUPPORTED: { owner: "local", message: "此平台不支持" },
  CAPABILITY_MISSING: { owner: "local", message: "缺少配置或凭据，去设置补全" },
  DEPENDENCY_MISSING: { owner: "local", message: "缺少依赖，按说明安装后点“重新检测”" },
  INPUT_CHANGED: { owner: "local", message: "输入已变化，请重新选择或领取已有结果" },
  STORE_FAILED: { owner: "local", message: "保存失败，没有写入，可以换个位置重新另存" },
  COMMIT_UNKNOWN: { owner: "local", message: "历史记录是否写入未知，请先查看历史再决定" },
  SERVICE_FAILED: { owner: "local", message: "在线服务没有完成处理，本次结束，可稍后再试" },
  SEND_REJECTED: { owner: "local", message: "邮件服务拒收这封信，没有发出，请核对收件人" },
  CONVERSION_FAILED: { owner: "local", message: "文件转换失败，请检查文件后重试" },
  TOOL_FAILED: { owner: "local", message: "外部程序的输出无法读取，本次结束" },
  EFFECT_UNKNOWN: { owner: "local", message: "发送状态未知，请先核对发件箱，不要重发" },
  CANCELLED: { owner: "local", message: "已取消，本次结束" },
  TIMEOUT: { owner: "local", message: "等待超时，本次未提交" },
  REVOKED: { owner: "local", message: "权限已撤回，本次结束" },
  PROTOCOL_ERROR: { owner: "local", message: "脚本运行环境出错，本次结束，可以重新运行" },
  DISCONNECTED: { owner: "local", message: "脚本运行环境意外退出，本次结束，可以重新运行" },
};

/** Import-time refusals are always the package's own (a low-declared tier is PERMISSION_DENIED there). @param {string} code @param {boolean} atImport */
function scriptOwned(code, atImport) { return atImport || CODE_OWNER[code]?.owner === "script"; }

/** @param {any} m */
export function previewFacts(m) {
  const perms = /** @type {any[]} */ (m.permissions).map((p) => {
    switch (p.op) {
      case "ui": return "运行中向你提问或确认";
      case "image.transform": return "在本机变换图片";
      case "document.toPdf": return "在本机合成 PDF";
      case "process.translate": return `交给在线服务 ${p.service} 翻译（首次询问，可记住）`;
      case "mail.send": return `通过 ${p.service} 发送邮件（每封发送前预览确认）`;
      case "local.exec": return `启动本机程序 ${p.key}（高权限，需核对并信任）`;
      default: return `其他操作 ${p.op}`;
    }
  });
  const risks = [];
  if (m.tier === "high") risks.push("此脚本可启动外部程序。程序可能读取其他文件或联网发送，vPaste 无法拦截每一次发送。只运行你信任并核对过的版本。");
  if (m.permissions.some((/** @type {any} */ p) => p.op === "mail.send")) risks.push("会向外发送邮件，每封发送前会预览");
  if (m.permissions.some((/** @type {any} */ p) => p.op === "process.translate")) risks.push("所示文字会交给在线服务，提供方可能留存");
  return { name: m.name, id: m.id, version: m.version, input: m.input.map((/** @type {string} */ i) => INPUT_TEXT[i] ?? i), output: OUTPUT_TEXT[m.output] ?? m.output,
    permissions: perms.length ? perms : ["无额外权限，只在本机计算"], risks, dependencies: m.dependencies, settings: m.settings };
}

/** Fields that changed against an installed version (L1 comparison). @param {any} a @param {any} b @param {string} da @param {string} db */
export function diff(a, b, da, db) {
  const keys = ["version", "tier", "platforms", "input", "output", "permissions", "settings", "dependencies", "assets"];
  const out = keys.filter((k) => JSON.stringify(a[k]) !== JSON.stringify(b[k]));
  if (da !== db) out.push("完整代码");
  return out;
}

/**
 * @typedef {{ type: "copySpec", spec: string } | { type: "paste", text: string, via?: "paste" | "file" } | { type: "imported", result: ImportResult }
 *   | { type: "edit" } | { type: "cancel" } | { type: "target", install: string } | { type: "save" } | { type: "done" } | { type: "trial" }
 *   | { type: "setSetting", key: string, value: unknown } | { type: "secretBound", key: string } | { type: "secretStale", key: string }
 *   | { type: "runFailed", stage: string, code: string, field?: string | null, output?: string }
 *   | { type: "previewFix" } | { type: "addExtra", label: string, text: string } | { type: "toggleExtra", index: number } | { type: "copyFix" }} AuthorEvent
 */

/**
 * @param {AuthorState} s
 * @param {AuthorEvent} e
 * @returns {AuthorState}
 */
export function reduce(s, e) {
  /** @type {AuthorState} */
  const n = structuredClone(s);
  switch (e.type) {
    case "copySpec":
      // The exact document, nothing appended; marked as the host's own write so the
      // clipboard monitor never takes it as a selection or a history item.
      n.clipboard.push({ text: e.spec, host: true });
      n.notices.push("已复制生成规范，剪贴板原有内容已被替换");
      return n;
    case "paste": {
      const b = boundary(e.text);
      n.draft = { text: e.text, via: e.via ?? "paste", ...(b.ok && b.hint ? { hint: b.hint } : {}) };
      n.pkg = null; n.fix = null;
      if (!b.ok) {
        n.problem = { stage: "边界", code: b.kind === "limit" ? "LIMIT_EXCEEDED" : "FORMAT_INVALID", field: null, line: b.line ?? null, column: null,
          message: b.message, fixable: false };
        n.step = "start";
        return n;
      }
      n.problem = null; n.step = "checking";
      return n;
    }
    case "imported": {
      if (n.step !== "checking") return n;
      const r = e.result;
      if (!r.ok) {
        const hint = n.draft?.hint;
        n.problem = { stage: "格式", code: r.code, field: r.field, line: r.line, column: r.column, message: hint ? hint.message : importMessage(r.field, r.line, r.column), fixable: scriptOwned(r.code, true), ...hostFix(r.explain) };
        n.step = "start"; // the draft stays; nothing installed changes
        return n;
      }
      n.pkg = r; n.step = "preview";
      n.problem = r.sdkProblem ? { stage: "兼容和来源", code: r.sdkProblem, field: "/sdk", line: 2, column: null, message: CODE_OWNER[r.sdkProblem]?.message ?? "不兼容", fixable: false, ...hostFix(r.explain) } : null;
      n.target = "new"; // replacing needs an explicit choice
      return n;
    }
    case "edit":
      n.step = "start"; n.pkg = null;
      return n;
    case "cancel":
      return { ...n, step: "start", draft: null, pkg: null, problem: null, fix: null };
    case "target": {
      if (n.step !== "preview" || !n.pkg) return n;
      const it = n.installed.find((x) => x.install === e.install);
      if (e.install === "new" || (it && it.id === n.pkg.manifest.id)) n.target = e.install;
      return n;
    }
    case "save": {
      if (n.step !== "preview" || !n.pkg) return n;
      const m = n.pkg.manifest;
      /** @type {Installed} */
      const rec = { install: "", id: m.id, version: m.version, digest: n.pkg.digest, manifest: m, runnable: !n.pkg.sdkProblem, trusted: false };
      if (n.target === "new") {
        n.seq += 1; rec.install = `install-${n.seq}`;
        n.installed.push(rec);
      } else {
        const i = n.installed.findIndex((x) => x.install === n.target);
        rec.install = n.target;
        n.installed[i] = rec; // a new version of that install; trust and secrets are not carried over
        delete n.secrets[n.target];
      }
      n.step = "saved"; n.draft = null; n.target = rec.install;
      return n;
    }
    case "done":
      if (n.step === "saved") n.step = "done";
      return n;
    case "trial": {
      if (n.step !== "saved") return n;
      const rec = n.installed.find((x) => x.install === n.target);
      if (!rec || !rec.runnable) return n;
      // Simulation: synthetic input and permissions, real local JS only; never a real start.
      const ops = rec.manifest.permissions.map((/** @type {any} */ p) => p.op);
      const adapters = ["ui", "image.transform", "document.toPdf", "process.translate", "mail.send"];
      n.trial = { mode: "模拟", rehearsed: ["合成输入", "本地计算", ...ops.filter((/** @type {string} */ o) => adapters.includes(o)).map((/** @type {string} */ o) => `${o}（假回执）`)],
        untested: ["真实剪贴板与历史", "真实网络与凭据", "真实文件写入", ...ops.filter((/** @type {string} */ o) => !adapters.includes(o)).map((/** @type {string} */ o) => `${o}（无模拟适配器，停在此步）`)] };
      n.simulated += 1;
      return n;
    }
    case "setSetting": {
      const rec = n.installed.find((x) => x.install === n.target);
      const f = rec?.manifest.settings.find((/** @type {any} */ x) => x.key === e.key);
      if (!rec || !f || f.type === "secret") return n; // secrets never pass through this form
      (n.settings[rec.install] ??= {})[e.key] = e.value;
      return n;
    }
    case "secretBound":
    case "secretStale": {
      const rec = n.installed.find((x) => x.install === n.target);
      if (!rec) return n;
      (n.secrets[rec.install] ??= {})[e.key] = e.type === "secretBound" ? "已配置" : "需重绑";
      return n;
    }
    case "runFailed": {
      const fixable = scriptOwned(e.code, false);
      n.problem = { stage: e.stage, code: e.code, field: e.field ?? null, line: null, column: null, message: CODE_OWNER[e.code]?.message ?? "本次未完成", fixable, output: e.output };
      n.fix = null;
      return n;
    }
    case "previewFix": {
      if (!n.problem?.fixable) return n;
      n.fix = { text: fixPrompt(n.problem), extras: [] };
      return n;
    }
    case "addExtra":
      if (n.fix) n.fix.extras.push({ label: e.label, text: e.text, on: true });
      return n;
    case "toggleExtra":
      if (n.fix?.extras[e.index]) n.fix.extras[e.index].on = !n.fix.extras[e.index].on;
      return n;
    case "copyFix": {
      if (!n.fix) return n;
      const extra = n.fix.extras.filter((x) => x.on).map((x) => `${x.label}：${x.text}`);
      n.clipboard.push({ text: [n.fix.text, ...extra].join("\n"), host: true });
      n.notices.push("已复制修复提示词，剪贴板原有内容已被替换");
      return n;
    }
  }
}

/** Settings still needed before a real run: required ordinary fields unset, secrets not bound. @param {AuthorState} s @param {string} install */
export function missingSettings(s, install) {
  const rec = s.installed.find((x) => x.install === install);
  if (!rec) return [];
  return rec.manifest.settings.filter((/** @type {any} */ f) => f.required && (f.type === "secret"
    ? (s.secrets[install]?.[f.key] ?? "未配置") !== "已配置"
    : (s.settings[install]?.[f.key] ?? f.default) === undefined)).map((/** @type {any} */ f) => f.key);
}

/**
 * P9-03: the host's explanation (the same one `cs-check` prints): a kind label and a fixed
 * repair example. Both are host constants; script text never reaches them.
 * @param {any} e
 */
function hostFix(e) {
  return e && typeof e.fix === "string" && typeof e.label === "string" ? { kind: e.label, fix: e.fix } : {};
}

/**
 * F5: only host-generated facts. A field path is echoed only when every segment is known;
 * otherwise a fixed category stands in for it.
 * @param {Problem} p
 */
export function fixPrompt(p) {
  const lines = ["请依照 vPaste 脚本格式 1、SDK 1.0 判断下列问题。", `校验阶段为${p.stage}，错误码 ${p.code}。`];
  if (p.code === "RESULT_INVALID" && p.output === "panel") lines.push("声明输出为 panel，items 应为非空数组，发现返回类型不符。");
  else if (p.code === "RESULT_INVALID" && p.output && OUTPUTS.includes(p.output)) lines.push(`声明输出为 ${p.output}，发现返回类型不符。`);
  else {
    const sf = safeField(p.field);
    const at = p.line ? `第 ${p.line} 行${p.column ? `第 ${p.column} 列` : ""}` : "";
    if (sf === "/output") lines.push(`${at} output 不支持，可选 ${OUTPUTS.join("、")}。`);
    else if (sf) lines.push(`${at}字段 ${sf} 不符合要求。`);
    else if (p.field) lines.push(`${at}清单含有未支持的字段。`);
    else if (at) lines.push(`${at}不符合脚本格式。`);
  }
  if (p.fix) lines.push(`问题类别为${p.kind ?? "格式"}。改法：${p.fix}`);
  lines.push("可修复时只返回一段完整脚本，递增版本，不附解释。不可行时只解释原因。", "不要扩大权限、改变输出目的或猜测未列出的能力。信息不足请先提问。");
  return lines.join("\n");
}
