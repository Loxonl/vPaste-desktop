// @ts-check
/**
 * P38 (研究 A07): "为什么找不到这个工具". Built from the picker's own state with the same
 * applicability judgement (applicable.js) and the same search tiers (picker.js), so what is
 * explained is exactly what the picker would run. It reads nothing new: only the input's
 * kind and count, and only the reasons the host already gave. A source that is paused or
 * excluded is not looked at further. Actions only open things for the user; none runs a
 * script, reads a new selection or is remembered.
 */
import { applicability, CATEGORY } from "./applicable.js";
import { entries, tier } from "./picker.js";

const KIND = /** @type {Record<string, string>} */ ({ text: "文字", files: "文件", image: "图片" });
const ORDER = Object.keys(CATEGORY);

/** @param {import("./picker.js").PickerState} s */
export function whyNot(s) {
  const q = s.query.trim().toLowerCase();
  /** @type {Record<string, { key: string, name: string, source: string, text: string }[]>} */ const by = {};
  const add = (/** @type {string} */ code, /** @type {any} */ it) => { (by[code] ??= []).push(it); };
  for (const sc of s.catalog) {
    const r = applicability(sc, s.input, s.platform);
    const type = r.find((x) => x.code === "type");
    if (type) add("type", { key: sc.install, name: sc.name, source: sc.source, text: type.text });
  }
  for (const row of entries(s)) {
    if (!row.usable) {
      const r = applicability(row.script, s.input, s.platform).filter((x) => x.code !== "type");
      const codes = r.length ? r : [{ code: "preset", text: "常用动作需要检查" }];
      // One line per row, under its first (most decisive) reason; all reasons are shown.
      add(codes[0].code, { key: row.key, name: row.name, source: row.script.source, text: codes.map((x) => x.text).concat(r.length && row.reasons.length > r.length ? ["常用动作需要检查"] : []).join("；") });
    } else if (q && tier(row, q) < 0) add("query", { key: row.key, name: row.name, source: row.script.source, text: `名称、别名和说明都不含“${s.query.trim()}”` });
  }
  const groups = ORDER.filter((c) => by[c]?.length).map((c) => ({ code: c, label: CATEGORY[c], items: by[c] }));
  const n = s.input.count ? ` · ${s.input.count} 项` : "";
  const lines = [`这次是${KIND[s.input.kind] ?? s.input.kind}${n}`];
  if (s.input.origin === "temporary") lines.push("来源已暂停或被排除：只按类型判断，没有读取内容");
  /** @type {{ act: string, label: string, arg?: string }[]} */ const actions = [];
  if (q) actions.push({ act: "clearSearch", label: "清除搜索" });
  if (by.query?.length || groups.some((g) => g.code !== "type" && g.code !== "query")) actions.push({ act: "showAll", label: "查看全部适用项" });
  for (const it of by.config ?? []) actions.push({ act: "goConfig", label: `前往配置“${it.name}”`, arg: it.key });
  if (by.deps?.length) actions.push({ act: "recheck", label: "重新检测依赖" });
  if (by.expired?.length || by.limit?.length || by.type?.length) actions.push({ act: "reselect", label: "回到来源重新选择" });
  return { lines, groups, actions };
}
