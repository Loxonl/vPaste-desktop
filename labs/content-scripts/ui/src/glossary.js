// @ts-check
/**
 * P42 (研究 A10): the glossary page (host managed). Same rules as personal/src/glossary.rs:
 * literal, case-sensitive, longest key at each position, one pass, all or nothing within the
 * limits. Bindings to tools and presets are explicit; a delete first shows what it affects.
 * Scripts never see this page's data.
 */
/** P47: the line a window shows after the host replaced text (same words as personal/src/glossary.rs applied_notice). */
export const appliedNotice = (/** @type {number} */ n) => `已按词表替换 ${n} 处。替换后的文字可能含有你写进词表的私人信息，复制或分享前请留意`;
/** P47: first version. No script reads a glossary; a continued step gets only the chosen text. */
export const SCOPE_NOTE = "脚本读不到词表，也列不出；替换由 vPaste 在工具运行后完成。“继续处理”只把你选的文字交给下一个工具，不附带词表或绑定";
export const LIM = { entries: 500, key: 200, value: 1000, total: 64 * 1024, name: 40 };
const enc = new TextEncoder();
const chars = (/** @type {string} */ s) => [...s].length;

/** @typedef {{ from: string, to: string }} Entry @typedef {{ id: number, name: string, entries: Entry[], revision: number }} Table */

/** @param {Entry[]} es @returns {{ ok: true, deletes: string[] } | { ok: false, error: string }} */
export function validate(es) {
  if (es.length > LIM.entries) return { ok: false, error: `一个词表最多 ${LIM.entries} 条` };
  const seen = new Set(), deletes = [];
  let total = 0;
  for (const [i, e] of es.entries()) {
    if (e.from === "") return { ok: false, error: `第 ${i + 1} 条的原文为空` };
    if (chars(e.from) > LIM.key) return { ok: false, error: `第 ${i + 1} 条的原文超过 ${LIM.key} 个字` };
    if (chars(e.to) > LIM.value) return { ok: false, error: `第 ${i + 1} 条的替换为超过 ${LIM.value} 个字` };
    if (seen.has(e.from)) return { ok: false, error: `原文“${e.from}”重复出现` };
    seen.add(e.from);
    if (e.to === "") deletes.push(e.from);
    total += enc.encode(e.from).length + enc.encode(e.to).length;
  }
  if (total > LIM.total) return { ok: false, error: `词表总大小超过 ${LIM.total / 1024} KB` };
  return { ok: true, deletes };
}

/** @param {Entry[]} es @param {string} text @returns {{ ok: true, text: string, count: number } | { ok: false, error: string }} */
export function replace(es, text) {
  const v = validate(es);
  if (!v.ok) return v;
  const keys = [...es].sort((a, b) => enc.encode(b.from).length - enc.encode(a.from).length);
  const limit = enc.encode(text).length * 4 + 64 * 1024;
  let out = "", n = 0, i = 0, size = 0;
  while (i < text.length) {
    const k = keys.find((e) => text.startsWith(e.from, i));
    if (k) { out += k.to; size += enc.encode(k.to).length; i += k.from.length; n += 1; }
    else { const c = String.fromCodePoint(/** @type {number} */ (text.codePointAt(i))); out += c; size += enc.encode(c).length; i += c.length; }
    if (size > limit) return { ok: false, error: "替换后文字增长过多，已停止，原文未改动" };
  }
  return { ok: true, text: out, count: n };
}

/** @param {{ tables: Table[], bindings: { g: number, kind: "tool" | "preset", target: string, label: string }[], on?: boolean }} p */
export function glossaryPage(p) {
  return { on: p.on ?? true, tables: p.tables.map((t) => ({ ...t, entries: t.entries.map((e) => ({ ...e })) })), bindings: [...p.bindings], query: "",
    /** @type {null | { id: number | null, name: string, rows: string, revision: number, error: string | null }} */ editing: null,
    /** @type {null | { id: number, text: string, result: any }} */ preview: null, /** @type {null | { id: number, impact: string[] }} */ confirmDelete: null,
    /** @type {string | null} */ notice: null, nextId: Math.max(0, ...p.tables.map((t) => t.id)) + 1 };
}
/** @typedef {ReturnType<typeof glossaryPage>} GState */

/** "原文 => 替换为" per line; "原文 =>" is an explicit delete. @param {string} rows @returns {Entry[] | string} */
export function parseRows(rows) {
  /** @type {Entry[]} */ const out = [];
  for (const [i, line] of rows.split("\n").entries()) {
    if (line.trim() === "") continue;
    const at = line.indexOf(" => ");
    const end = line.endsWith(" =>");
    if (at < 0 && !end) return `第 ${i + 1} 行缺少“ => ”`;
    out.push(at >= 0 ? { from: line.slice(0, at), to: line.slice(at + 4) } : { from: line.slice(0, -3), to: "" });
  }
  return out;
}
const rowsOf = (/** @type {Entry[]} */ es) => es.map((e) => `${e.from} =>${e.to === "" ? "" : " " + e.to}`).join("\n");

/** @param {GState} s @param {any} e @returns {GState} */
export function reduce(s, e) {
  const n = { ...s, tables: [...s.tables], bindings: [...s.bindings], notice: null };
  if (!n.on) return n;
  switch (e.type) {
    case "search": n.query = e.query; return n;
    case "add": n.editing = { id: null, name: "", rows: "", revision: 0, error: null }; return n;
    case "edit": { const t = n.tables.find((x) => x.id === e.id); if (t) n.editing = { id: t.id, name: t.name, rows: rowsOf(t.entries), revision: t.revision, error: null }; return n; }
    case "field": if (n.editing) n.editing = { ...n.editing, [e.key]: e.value, error: null }; return n;
    case "cancel": n.editing = null; n.confirmDelete = null; return n;
    case "save": {
      const ed = n.editing; if (!ed) return n;
      const name = ed.name.trim();
      const es = parseRows(ed.rows);
      const err = !name ? "请给词表起个名字" : chars(name) > LIM.name ? `名字最多 ${LIM.name} 个字` : typeof es === "string" ? es
        : n.tables.some((t) => t.name === name && t.id !== ed.id) ? "已有同名词表" : (() => { const v = validate(es); return v.ok ? null : v.error; })();
      if (err || typeof es === "string") { n.editing = { ...ed, error: err }; return n; }
      const cur = ed.id === null ? null : n.tables.find((t) => t.id === ed.id);
      if (cur && cur.revision !== ed.revision) { n.editing = { ...ed, error: "词表已在别处修改，已重新读取" }; return n; }
      if (cur) n.tables = n.tables.map((t) => (t.id === cur.id ? { ...t, name, entries: es, revision: t.revision + 1 } : t));
      else n.tables.push({ id: n.nextId++, name, entries: es, revision: 1 });
      const dels = /** @type {any} */ (validate(es)).deletes;
      n.editing = null; n.notice = dels.length ? `已保存；${dels.length} 条的替换为空，会删除这些文字` : "已保存";
      return n;
    }
    case "copy": { const t = n.tables.find((x) => x.id === e.id); if (t) { let name = `${t.name}（副本）`; for (let i = 2; n.tables.some((x) => x.name === name); i++) name = `${t.name}（副本 ${i}）`; n.tables.push({ id: n.nextId++, name, entries: t.entries.map((x) => ({ ...x })), revision: 1 }); } return n; }
    case "preview": { const t = n.tables.find((x) => x.id === e.id); if (t) n.preview = { id: t.id, text: e.text, result: replace(t.entries, e.text) }; return n; }
    case "askDelete": n.confirmDelete = { id: e.id, impact: n.bindings.filter((b) => b.g === e.id).map((b) => b.label) }; return n;
    case "delete": {
      const c = n.confirmDelete; if (!c || c.id !== e.id) return n;
      const now = n.bindings.filter((b) => b.g === e.id).map((b) => b.label);
      if (now.join("|") !== c.impact.join("|")) { n.confirmDelete = { id: e.id, impact: now }; n.notice = "绑定已变化，请再次确认影响"; return n; }
      n.tables = n.tables.filter((t) => t.id !== e.id); n.bindings = n.bindings.filter((b) => b.g !== e.id); n.confirmDelete = null;
      n.notice = c.impact.length ? `已删除，并解除了 ${c.impact.length} 个绑定` : "已删除";
      return n;
    }
    case "bind": if (!n.bindings.some((b) => b.g === e.g && b.kind === e.kind && b.target === e.target)) n.bindings.push({ g: e.g, kind: e.kind, target: e.target, label: e.label }); return n;
    case "unbind": n.bindings = n.bindings.filter((b) => !(b.g === e.g && b.kind === e.kind && b.target === e.target)); n.notice = "已解除这一项绑定，其他绑定不变"; return n;
  }
  return n;
}

/** @param {GState} s */
export function visible(s) {
  const q = s.query.trim().toLowerCase();
  return q ? s.tables.filter((t) => t.name.toLowerCase().includes(q) || t.entries.some((e) => e.from.toLowerCase().includes(q) || e.to.toLowerCase().includes(q))) : s.tables;
}
