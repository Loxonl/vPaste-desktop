// @ts-check
/**
 * P11-01/02: the parameter question a running script puts with `ctx.ui.ask` (SDK 1.0 field
 * types text / choice / boolean / number). The host draws the form; the script only supplies
 * labels and options, which are escaped as text. Keyboard rules:
 * - First focus is the first field, never the submit button.
 * - Tab / Shift+Tab walk the fields, then 取消, then 提交, and wrap.
 * - Enter in a field moves to the next field (from the last field to 提交); only Enter or Space
 *   on 提交 submits, so a stray Enter never sends half a form.
 * - Up / Down change a choice, Space toggles a boolean.
 * - While an input method is composing, Enter and Esc belong to the input method.
 * - Esc cancels the question (the script gets a cancel, not empty values).
 * - A required field left empty keeps the form open, says which field, and moves focus there.
 * - After a submit or cancel nothing else counts, so a double Enter answers once.
 */

/**
 * @typedef {{ key: string, label: string, type: "text" | "choice" | "boolean" | "number", required?: boolean, options?: string[], default?: unknown, multiline?: boolean }} Field
 * @typedef {{ title: string, fields: Field[], values: Record<string, unknown>, focus: number, composing: boolean, errors: Record<string, string>,
 *   outcome: null | { submitted: Record<string, unknown> } | { cancelled: true }, log: string[] }} Form
 * @typedef {{ type: "key", key: string, shift?: boolean } | { type: "input", key: string, value: string } | { type: "compositionStart" }
 *   | { type: "compositionEnd", key: string, text: string } | { type: "click", id: string }} FormEvent
 */

const TYPES = ["text", "choice", "boolean", "number"];

/** @param {string} title @param {Field[]} fields @returns {Form} */
export function form(title, fields) {
  if (!Array.isArray(fields) || !fields.length) throw new Error("a question needs at least one field");
  const seen = new Set();
  for (const f of fields) {
    if (!TYPES.includes(f.type)) throw new Error(`unknown field type ${f.type}`);
    if (seen.has(f.key)) throw new Error(`duplicate field ${f.key}`);
    if (f.type === "choice" && !(f.options ?? []).length) throw new Error(`choice ${f.key} has no options`);
    seen.add(f.key);
  }
  /** @type {Record<string, unknown>} */
  const values = {};
  for (const f of fields) {
    values[f.key] = f.default !== undefined ? f.default
      : f.type === "boolean" ? false : f.type === "choice" ? (f.required ? (f.options ?? [])[0] : null) : "";
  }
  return { title, fields, values, focus: 0, composing: false, errors: {}, outcome: null, log: [] };
}

/** The controls in Tab order: every field, then 取消, then 提交. @param {Form} f */
export function controls(f) { return [...f.fields.map((x) => x.key), "cancel", "submit"]; }

/** @param {Form} f */
export function focusedId(f) { return controls(f)[f.focus]; }

/** @param {Form} f @returns {Record<string, string>} */
export function validate(f) {
  /** @type {Record<string, string>} */
  const e = {};
  for (const x of f.fields) {
    const v = f.values[x.key];
    if (x.type === "number" && v !== "" && v !== null && !Number.isFinite(Number(v))) e[x.key] = `${x.label}需要是数字`;
    else if (x.required && (v === "" || v === null || v === undefined)) e[x.key] = `请填写${x.label}`;
  }
  return e;
}

/** @param {Form} f @param {FormEvent} e @returns {Form} */
export function reduce(f, e) {
  /** @type {Form} */
  const n = structuredClone(f);
  if (n.outcome) { n.log.push("afterAnswer"); return n; }
  const ids = controls(n);
  const field = n.fields[n.focus];
  const submit = () => {
    n.errors = validate(n);
    const bad = n.fields.findIndex((x) => n.errors[x.key]);
    if (bad >= 0) { n.focus = bad; n.log.push(`invalid:${n.fields[bad].key}`); return; }
    /** @type {Record<string, unknown>} */
    const out = {};
    for (const x of n.fields) out[x.key] = x.type === "number" && n.values[x.key] !== "" ? Number(n.values[x.key]) : n.values[x.key];
    n.outcome = { submitted: out };
  };
  /** @param {string} id */
  const act = (id) => { if (id === "submit") submit(); else if (id === "cancel") n.outcome = { cancelled: true }; };
  switch (e.type) {
    case "compositionStart": n.composing = true; return n;
    case "compositionEnd": {
      n.composing = false;
      const x = n.fields.find((y) => y.key === e.key);
      if (x && (x.type === "text" || x.type === "number")) { n.values[e.key] = e.text; delete n.errors[e.key]; }
      return n;
    }
    case "input": {
      const x = n.fields.find((y) => y.key === e.key);
      if (!x || x.type === "boolean") return n;
      if (x.type === "choice" && !(x.options ?? []).includes(e.value)) { n.log.push(`notAnOption:${e.key}`); return n; }
      n.values[e.key] = e.value; delete n.errors[e.key];
      return n;
    }
    case "click": {
      const at = ids.indexOf(e.id);
      if (at < 0) return n;
      n.focus = at;
      act(e.id);
      return n;
    }
    case "key": {
      if (n.composing) { n.log.push(`ime:${e.key}`); return n; } // the input method owns the key
      if (e.key === "Tab") { n.focus = (n.focus + (e.shift ? -1 : 1) + ids.length) % ids.length; return n; }
      if (e.key === "Escape") { n.outcome = { cancelled: true }; return n; }
      if (field && field.type === "choice" && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        const opts = field.options ?? [];
        const at = opts.indexOf(/** @type {string} */ (n.values[field.key]));
        n.values[field.key] = opts[(at + (e.key === "ArrowDown" ? 1 : -1) + opts.length) % opts.length];
        delete n.errors[field.key];
        return n;
      }
      if (field && field.type === "boolean" && e.key === " ") { n.values[field.key] = !n.values[field.key]; return n; }
      if (e.key === "Enter") {
        // A multi-line text field keeps Enter for a new line; elsewhere Enter in a field moves on.
        if (field) { if (!(field.type === "text" && field.multiline)) n.focus = n.focus + 1 < n.fields.length ? n.focus + 1 : ids.indexOf("submit"); return n; }
        act(ids[n.focus]);
        return n;
      }
      if (e.key === " " && !field) { act(ids[n.focus]); return n; }
      return n;
    }
  }
  return n;
}
