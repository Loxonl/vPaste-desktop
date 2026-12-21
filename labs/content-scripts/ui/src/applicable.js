// @ts-check
/**
 * P38 (研究 A07): the one applicability judgement. The picker decides what can run with it
 * and the diagnosis explains with it; there is no second copy of the rules. Each reason has
 * a code and a fixed text that names only kinds, counts and the needed step: never a path,
 * an account, a title, body text or a hidden source.
 */

/** Host limits for one run (same for every script). */
export const LIMITS = { files: 100, textChars: 1_000_000 };
const KIND = /** @type {Record<string, string>} */ ({ text: "文字", files: "文件", image: "图片" });

/** The category of each code, as the diagnosis groups them (P38-02). */
export const CATEGORY = /** @type {Record<string, string>} */ ({
  expired: "输入已过期", limit: "格式或数量限制", type: "类型不符", platform: "平台不支持", config: "配置缺失", deps: "缺依赖",
  revoked: "版本已撤回", disabled: "已停用", permission: "权限不足", preset: "常用动作需要检查", query: "搜索词不匹配",
});

/**
 * @typedef {import("./selector.js").Input & { count?: number, chars?: number, expired?: boolean }} PInput
 * @typedef {import("./selector.js").Script & { disabled?: string, update?: string, denied?: string }} PScript
 * @typedef {{ code: string, text: string }} Reason
 * @param {PScript} sc @param {PInput} input @param {string} platform @returns {Reason[]}
 */
export function applicability(sc, input, platform) {
  /** @type {Reason[]} */ const r = [];
  if (!sc.input.includes(input.kind)) r.push({ code: "type", text: `只处理${sc.input.map((k) => KIND[k] ?? k).join("、")}，这次是${KIND[input.kind] ?? input.kind}` });
  if (input.expired) r.push({ code: "expired", text: "输入已过期：请回到来源重新选择" });
  if (input.kind === "files" && (input.count ?? 0) > LIMITS.files) r.push({ code: "limit", text: `一次最多 ${LIMITS.files} 个文件，这次是 ${input.count} 个` });
  if (input.kind === "text" && (input.chars ?? 0) > LIMITS.textChars) r.push({ code: "limit", text: "文字超过单次处理上限" });
  if (sc.disabled === "revoked") r.push({ code: "revoked", text: "该版本已撤回" });
  else if (sc.disabled) r.push({ code: "disabled", text: "已停用" });
  if (!sc.platforms.includes(platform)) r.push({ code: "platform", text: "仅支持另一平台" });
  if (sc.missing.length) r.push({ code: "deps", text: `缺少依赖：${sc.missing.join("、")}` });
  if (!sc.configured) r.push({ code: "config", text: "尚未配置" });
  if (sc.denied) r.push({ code: "permission", text: `权限不足：${sc.denied}` });
  return r;
}
