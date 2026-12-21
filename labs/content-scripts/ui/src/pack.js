// @ts-check
/**
 * P44 (研究 A12): export and import of the personal library pack (host does the work; this is
 * the dialog). Export: scripts chosen; aliases, order and presets go by default; samples and
 * glossaries only when ticked, with the plain-text warning; script sources only when chosen
 * separately. Import: the host's check comes first (what binds, what stays unbound); the user
 * picks how conflicts go (default: skip); the receipt says what happened.
 */
export function packDialog() {
  return { step: /** @type {"export" | "checked" | "done" | "failed"} */ ("export"), samples: false, glossaries: false, sources: false, conflict: /** @type {"skip" | "keepBoth" | "overwrite"} */ ("skip"),
    /** @type {string[]} */ notes: [], /** @type {any} */ receipt: null, /** @type {string | null} */ error: null, /** @type {any[]} */ outbound: [] };
}
/** @typedef {ReturnType<typeof packDialog>} PState */
/** @param {PState} s @param {any} e @returns {PState} */
export function reduce(s, e) {
  const n = { ...s, outbound: [...s.outbound] };
  switch (e.type) {
    case "tick": return { ...n, [e.what]: !(/** @type {any} */ (n)[e.what]) };
    case "export": n.outbound.push({ export: { samples: n.samples, glossaries: n.glossaries, sources: n.sources } }); return n;
    case "checked": return { ...n, step: "checked", notes: e.notes, error: null };
    case "conflict": return { ...n, conflict: e.to };
    case "import": n.outbound.push({ import: n.conflict }); return n;
    case "done": return { ...n, step: "done", receipt: e.receipt };
    case "failed": return { ...n, step: "failed", error: e.error };
  }
  return n;
}
