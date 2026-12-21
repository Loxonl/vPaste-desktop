// @ts-check
/**
 * P32 (研究 01): "常用动作" in a script's settings page (lab state machine). The host keeps
 * presets (cs-personal, Rust); this page only edits what the host accepts. In the preview the
 * host is a stand-in with the same rules (marked as such on the page).
 *
 * - The entry is hidden when the script has no switch or choice (P32-01).
 * - The editor offers switches and choices only; each is three-state: 未设置 / 开 / 关 (or an
 *   option), so "false" and "not set" stay apart (P32-02). Text, secrets, accounts, paths and
 *   grants are never offered.
 * - Running with a preset shows the values that will apply and where each came from (P32-03).
 * - A preset the host marked "需要检查" shows its reasons and cannot be chosen to run (P32-05).
 */

/**
 * @typedef {{ key: string, label: string, type: string, options?: string[], default?: any }} Field
 * @typedef {{ id: number, name: string, overrides: Record<string, any>, revision: number, state: "ok" | "check", reasons: string[] }} Preset
 * @typedef {{ mode: "new" | "edit" | "rename" | "copy", id: number | null, name: string, values: Record<string, any>, revision: number | null, error: string | null }} Editor
 */

/** @param {Field} f */
export const keepable = (f) => f.type === "boolean" || f.type === "choice";
/** @param {Field[]} fields */
export const available = (fields) => fields.some(keepable);
export const NAME_MAX = 40;

/** @param {{ install: string, script: string, fields: Field[], saved: Record<string, any>, presets?: Preset[], on?: boolean }} o */
export function presetsPage(o) {
  return { install: o.install, script: o.script, fields: o.fields, saved: o.saved, presets: o.presets ?? [], on: o.on ?? false,
    /** @type {Editor | null} */ editor: null, /** @type {string | null} */ notice: null, /** @type {number | null} */ chosen: null,
    /** @type {{ id: number, others: string[] } | null} */ confirmDelete: null, next: 1 + Math.max(0, ...(o.presets ?? []).map((p) => p.id)) };
}
/** @typedef {ReturnType<typeof presetsPage>} PresetsState */

/** The values a run with `p` would use and the source of each (same rule as the host's freeze). @param {PresetsState} s @param {Preset | null} p */
export function effective(s, p) {
  return s.fields.map((f) => {
    if (p && f.key in p.overrides) return { key: f.key, label: f.label, value: p.overrides[f.key], source: "常用动作" };
    if (f.key in s.saved) return { key: f.key, label: f.label, value: s.saved[f.key], source: "脚本设置" };
    return { key: f.key, label: f.label, value: f.default ?? null, source: "默认" };
  });
}

/** Host stand-in rules (the Rust host is the authority; texts match PresetError::text). @param {PresetsState} s @param {Editor} ed */
function check(s, ed) {
  const n = ed.name.trim();
  if (!n) return "请填写名称";
  if ([...n].length > NAME_MAX) return `名称最多 ${NAME_MAX} 个字`;
  if (s.presets.some((p) => p.name === n && p.id !== (ed.mode === "rename" || ed.mode === "edit" ? ed.id : null))) return "已有同名常用动作";
  for (const [k, v] of Object.entries(ed.values)) {
    const f = s.fields.find((x) => x.key === k);
    if (!f) return `脚本没有设置项 ${k}`;
    if (!keepable(f)) return `${f.label} 不能保存到常用动作（只保存开关和选项）`;
    if (f.type === "boolean" && typeof v !== "boolean") return `${f.label} 的值不符合脚本声明`;
    if (f.type === "choice" && !(f.options ?? []).includes(v)) return `${f.label} 的值不符合脚本声明`;
  }
  return null;
}

/**
 * @typedef {{ type: "open", mode: Editor["mode"], id?: number } | { type: "name", value: string } | { type: "set", key: string, value: any } | { type: "unset", key: string }
 *   | { type: "save" } | { type: "cancel" } | { type: "restore", id: number, key?: string } | { type: "delete", id: number } | { type: "confirmDelete" }
 *   | { type: "choose", id: number | null } | { type: "hostVersion", marks: { id: number, reasons: string[] }[] }} PresetEvent
 */

/** @param {PresetsState} s @param {PresetEvent} e @returns {PresetsState} */
export function reduce(s, e) {
  if (!s.on || !available(s.fields)) return s; // entry off or hidden: nothing to act on
  const n = { ...s, presets: s.presets.map((p) => ({ ...p })), notice: null };
  const find = (/** @type {number | null | undefined} */ id) => n.presets.find((p) => p.id === id) ?? null;
  switch (e.type) {
    case "open": {
      const p = find(e.id);
      if (e.mode !== "new" && !p) return n;
      n.editor = { mode: e.mode, id: p?.id ?? null, name: e.mode === "copy" ? `${p?.name}（副本）` : (p?.name ?? ""), values: { ...(p?.overrides ?? {}) }, revision: p?.revision ?? null, error: null };
      return n;
    }
    case "name": if (n.editor) n.editor = { ...n.editor, name: e.value, error: null }; return n;
    case "set": {
      const f = n.fields.find((x) => x.key === e.key);
      if (n.editor && f && keepable(f)) n.editor = { ...n.editor, values: { ...n.editor.values, [e.key]: e.value }, error: null };
      return n;
    }
    case "unset": if (n.editor) { const v = { ...n.editor.values }; delete v[e.key]; n.editor = { ...n.editor, values: v }; } return n;
    case "cancel": n.editor = null; n.confirmDelete = null; return n;
    case "save": {
      const ed = n.editor;
      if (!ed) return n;
      const err = check(n, ed);
      if (err) { n.editor = { ...ed, error: err }; return n; }
      const name = ed.name.trim();
      if (ed.mode === "new" || ed.mode === "copy") { n.presets.push({ id: n.next, name, overrides: { ...ed.values }, revision: 1, state: "ok", reasons: [] }); n.next += 1; n.notice = `已保存常用动作“${name}”`; }
      else {
        const p = find(ed.id);
        if (!p) { n.editor = { ...ed, error: "找不到这个常用动作" }; return n; }
        if (p.revision !== ed.revision) { n.editor = { ...ed, error: "常用动作已在别处修改，请重新打开" }; return n; }
        if (ed.mode === "rename") p.name = name; else { p.overrides = { ...ed.values }; p.state = "ok"; p.reasons = []; }
        p.revision += 1;
        n.notice = `已更新“${p.name}”`;
      }
      n.editor = null;
      return n;
    }
    case "restore": {
      const p = find(e.id);
      if (!p) return n;
      if (e.key) { const o = { ...p.overrides }; delete o[e.key]; p.overrides = o; } else p.overrides = {};
      p.revision += 1;
      n.notice = e.key ? "已恢复这一项为脚本设置" : `“${p.name}”已恢复为脚本设置`;
      return n;
    }
    case "delete": {
      const p = find(e.id);
      if (!p) return n;
      // The impact shown first: only this preset goes; the script, its settings, history and
      // the other presets stay.
      n.confirmDelete = { id: p.id, others: n.presets.filter((x) => x.id !== p.id).map((x) => x.name) };
      return n;
    }
    case "confirmDelete": {
      const c = n.confirmDelete;
      if (!c) return n;
      const p = find(c.id);
      n.presets = n.presets.filter((x) => x.id !== c.id);
      if (n.chosen === c.id) n.chosen = null;
      n.confirmDelete = null;
      n.notice = `已删除常用动作“${p?.name ?? ""}”。脚本、它的设置和历史都没有改动`;
      return n;
    }
    case "choose": {
      const p = find(e.id);
      if (e.id !== null && (!p || p.state !== "ok")) { n.notice = p ? `“${p.name}”需要检查：${p.reasons.join("；")}` : "找不到这个常用动作"; return n; }
      n.chosen = e.id;
      return n;
    }
    case "hostVersion":
      for (const m of e.marks) { const p = find(m.id); if (p) { p.state = "check"; p.reasons = m.reasons; } }
      if (e.marks.length) n.notice = `脚本已更新：${e.marks.length} 个常用动作需要检查`;
      return n;
  }
  return n;
}
