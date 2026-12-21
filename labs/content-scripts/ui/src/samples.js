// @ts-check
/**
 * P35 (研究 04): "我的样例" on the script's management page and in the author page.
 *
 * The user types invented inputs and the result they expect; nothing is ever taken from a
 * selection, history or a temporary task (there is no event for it). Runs are the host's
 * (real child, simulation, isolated); this page only shows their verdicts. An expectation is
 * replaced only with a result the user has opened, for the revision they opened it on. The
 * repair hint shows the failures' structure; the invented samples are added only after the
 * user has looked at the hint and ticked them in. Nothing here is sent anywhere.
 * Author samples: format 1 manifests carry none, so that list is empty and stays apart.
 */

/**
 * @typedef {{ id: number, name: string, input: string, expected: string, preset: number | null, revision: number }} Sample
 * @typedef {{ verdict: { state: string, line?: number, column?: number, kind?: string, expectedLen?: number, gotLen?: number, code?: string, reason?: string, reasons?: string[] }, output: string | null, revision: number }} Result
 */

/** @param {{ script: { install: string, name: string, source: string }, samples: Sample[], testable?: string | null, on?: boolean }} p */
export function samplesPage(p) {
  return { script: p.script, on: p.on ?? true, untestable: p.testable ?? null, samples: p.samples.map((s) => ({ ...s })),
    /** @type {Record<string, Result>} */ results: {}, /** @type {null | { id: number | null, name: string, input: string, expected: string, revision: number, error: string | null }} */ editing: null,
    /** @type {number | null} */ viewing: null, /** @type {null | { include: boolean, text: string, withSamples: string }} */ hint: null,
    /** @type {string | null} */ notice: null, /** @type {string[]} */ copied: [], hintText: "", hintWithSamples: "", /** @type {Sample[]} */ author: [], nextId: Math.max(0, ...p.samples.map((s) => s.id)) + 1 };
}
/** @typedef {ReturnType<typeof samplesPage>} SamplesState */

const NAME_MAX = 40, TEXT_MAX = 16 * 1024;

/**
 * @param {SamplesState} s
 * @param {{ type: "add" } | { type: "edit", id: number } | { type: "field", key: "name" | "input" | "expected", value: string } | { type: "save" } | { type: "cancel" }
 *   | { type: "copy", id: number } | { type: "delete", id: number } | { type: "results", results: Record<string, Result>, hint: string, hintWithSamples: string }
 *   | { type: "view", id: number } | { type: "accept", id: number } | { type: "hint" } | { type: "include", on: boolean } | { type: "copyHint" } | { type: "closeHint" }} e
 * @returns {SamplesState}
 */
export function reduce(s, e) {
  const n = { ...s, samples: [...s.samples], copied: [...s.copied], notice: null };
  switch (e.type) {
    case "add": if (!n.on || n.untestable) return n; n.editing = { id: null, name: "", input: "", expected: "", revision: 0, error: null }; return n;
    case "edit": { const x = n.samples.find((y) => y.id === e.id); if (x) n.editing = { id: x.id, name: x.name, input: x.input, expected: x.expected, revision: x.revision, error: null }; return n; }
    case "field": if (n.editing) n.editing = { ...n.editing, [e.key]: e.value, error: null }; return n;
    case "cancel": n.editing = null; return n;
    case "save": {
      const ed = n.editing;
      if (!ed) return n;
      const name = ed.name.trim();
      const err = !name ? "请给样例起个名字" : [...name].length > NAME_MAX ? `名字最多 ${NAME_MAX} 个字`
        : new TextEncoder().encode(ed.input).length > TEXT_MAX || new TextEncoder().encode(ed.expected).length > TEXT_MAX ? `输入或预期最多 ${TEXT_MAX / 1024} KB`
        : n.samples.some((x) => x.name === name && x.id !== ed.id) ? "这个脚本已有同名样例" : null;
      if (err) { n.editing = { ...ed, error: err }; return n; }
      if (ed.id === null) n.samples.push({ id: n.nextId++, name, input: ed.input, expected: ed.expected, preset: null, revision: 1 });
      else n.samples = n.samples.map((x) => (x.id === ed.id ? { ...x, name, input: ed.input, expected: ed.expected, revision: x.revision + 1 } : x));
      n.editing = null; n.notice = "样例已保存，需要重新运行才有结果";
      return n;
    }
    case "copy": {
      const x = n.samples.find((y) => y.id === e.id);
      if (!x) return n;
      let name = `${x.name}（副本）`; for (let i = 2; n.samples.some((y) => y.name === name); i++) name = `${x.name}（副本 ${i}）`;
      n.samples.push({ ...x, id: n.nextId++, name, revision: 1 });
      return n;
    }
    case "delete": n.samples = n.samples.filter((x) => x.id !== e.id); { const r = { ...n.results }; delete r[e.id]; n.results = r; } if (n.viewing === e.id) n.viewing = null; n.notice = "样例已删除"; return n;
    case "results": n.results = e.results; n.hint = null; n.viewing = null; n.notice = summary(n); n.hintText = e.hint; n.hintWithSamples = e.hintWithSamples; return n;
    case "view": n.viewing = n.results[e.id] ? e.id : null; return n;
    case "accept": {
      const x = n.samples.find((y) => y.id === e.id), r = n.results[e.id];
      // Only a result the user opened, from the run of this very revision.
      if (!x || !r || r.output === null || n.viewing !== e.id || r.revision !== x.revision) { n.notice = "先查看这次的结果，再决定是否用它替换预期"; return n; }
      n.samples = n.samples.map((y) => (y.id === e.id ? { ...y, expected: /** @type {string} */ (r.output), revision: y.revision + 1 } : y));
      const rr = { ...n.results }; delete rr[e.id]; n.results = rr; n.viewing = null;
      n.notice = `已用这次结果替换“${x.name}”的预期`;
      return n;
    }
    case "hint": n.hint = { include: false, text: n.hintText, withSamples: n.hintWithSamples }; return n;
    case "include": if (n.hint) n.hint = { ...n.hint, include: e.on }; return n;
    case "copyHint": if (n.hint) { n.copied.push(n.hint.include ? n.hint.withSamples : n.hint.text); n.notice = "修复提示已复制，只在你的剪贴板里"; } return n;
    case "closeHint": n.hint = null; return n;
  }
  return n;
}

/** @param {SamplesState} s */
export function summary(s) {
  const rs = s.samples.map((x) => s.results[x.id]).filter(Boolean);
  const pass = rs.filter((r) => r.verdict.state === "通过").length;
  return `${s.samples.length} 个样例：${pass} 个通过，${rs.length - pass} 个未通过` + (rs.length < s.samples.length ? `，${s.samples.length - rs.length} 个尚未运行` : "");
}

/** Visible marks for text a reader cannot see (P35-04: spaces, tabs, line ends, empty). @param {string} t */
export function visible(t) {
  if (t === "") return "（空）";
  return t.replace(/ /g, "·").replace(/\t/g, "→").replace(/\n/g, "↵\n");
}
