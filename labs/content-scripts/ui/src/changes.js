// @ts-check
/**
 * P36 (研究 A05): "查看变化", on demand, in the result window, the personal samples and the
 * version pages (one component).
 *
 * Only two texts the same task legitimately holds can be compared; if either is gone the view
 * says why and nothing is read again (no clipboard, no source app). The host computes the
 * changes (personal/src/diff.rs) for a token naming the task and its result revision; a late
 * answer for another token, or after the view was closed, is dropped. Closing releases the
 * answer. Nothing here is stored.
 */

/**
 * @typedef {{ runId: string, rev: number }} Token
 * @typedef {{ runId: string, rev: number, input: boolean, output: boolean, temporary?: boolean, released?: boolean, closed?: boolean }} Held
 */

export function changes() {
  return { status: /** @type {"closed" | "unavailable" | "waiting" | "shown" | "stale" | "cancelled"} */ ("closed"), why: /** @type {string | null} */ (null),
    /** @type {Token | null} */ token: null, /** @type {any} */ data: null, layout: /** @type {"split" | "single"} */ ("split"), marks: true,
    /** @type {number} */ at: -1, /** @type {any[]} */ outbound: [], dropped: 0 };
}
/** @typedef {ReturnType<typeof changes>} ChangesState */

/** Why two texts cannot be compared, or null. @param {Held} h */
export function unavailable(h) {
  if (h.closed) return "任务已关闭，原文和结果都已释放";
  if (h.released) return h.temporary ? "这是临时任务，原文已在完成后释放" : "原文已释放";
  if (!h.input) return "这次任务没有保留原文";
  if (!h.output) return "还没有结果，或结果已释放";
  return null;
}

/** Indexes of rows that are changes (for keyboard jumps). @param {any} data */
export function stops(data) { return data?.rows ? data.rows.flatMap((/** @type {any} */ r, /** @type {number} */ i) => (r.k === "same" || r.k === "skip" ? [] : [i])) : []; }

/**
 * @param {ChangesState} s
 * @param {{ type: "open", held: Held } | { type: "host", token: Token, data: any } | { type: "resultChanged", rev: number } | { type: "cancel" } | { type: "close" }
 *   | { type: "layout", to: "split" | "single" } | { type: "marks", on: boolean } | { type: "key", key: string, shift?: boolean }} e
 */
export function reduce(s, e) {
  const n = { ...s, outbound: [...s.outbound] };
  switch (e.type) {
    case "open": {
      const why = unavailable(e.held);
      if (why) return { ...n, status: "unavailable", why, token: null, data: null };
      n.token = { runId: e.held.runId, rev: e.held.rev };
      n.outbound.push({ compute: n.token });
      return { ...n, status: "waiting", why: null, data: null, at: -1 };
    }
    case "host":
      // Late, for another result, or after close: dropped, never shown.
      if (n.status !== "waiting" || !n.token || n.token.runId !== e.token.runId || n.token.rev !== e.token.rev) { n.dropped += 1; return n; }
      return { ...n, status: e.data.state === "cancelled" ? "cancelled" : "shown", data: e.data, at: -1 };
    case "resultChanged":
      if (!n.token || n.token.rev === e.rev) return n;
      return { ...n, status: "stale", why: "结果已更新，请重新查看变化", data: null, token: null };
    case "cancel":
      if (n.status !== "waiting" || !n.token) return n;
      n.outbound.push({ cancel: n.token });
      return { ...n, status: "cancelled", why: "已取消比较", token: null };
    case "close": return { ...changes(), layout: n.layout, marks: n.marks, outbound: n.outbound, dropped: n.dropped };
    case "layout": return { ...n, layout: e.to };
    case "marks": return { ...n, marks: e.on };
    case "key": {
      const st = stops(n.data);
      if (!st.length || (e.key !== "F7" && e.key !== "n" && e.key !== "p")) return n;
      const back = e.key === "p" || (e.key === "F7" && e.shift);
      const cur = st.indexOf(n.at);
      const next = back ? (cur <= 0 ? st[st.length - 1] : st[cur - 1]) : (cur < 0 || cur === st.length - 1 ? st[0] : st[cur + 1]);
      return { ...n, at: next };
    }
  }
  return n;
}

/** The screen-reader line: counts in words. @param {any} data */
export function spoken(data) {
  if (!data) return "";
  if (data.state === "same") return `两边相同，共 ${data.lines} 行`;
  if (data.state === "summary") return `内容较大，未逐行比较：原文 ${data.aLines} 行，结果 ${data.bLines} 行；开头 ${data.sameHead} 行相同，结尾 ${data.sameTail} 行相同`;
  if (data.state === "cancelled") return "比较已取消";
  const t = data.stats;
  return `修改 ${t.changed} 行，新增 ${t.added} 行，删除 ${t.removed} 行，相同 ${t.same} 行`;
}

/** Marks for what a reader cannot see (plain text; the renderer escapes it). @param {string} t @param {boolean} on */
export function mark(t, on) { return on ? t.replace(/ /g, "·").replace(/\t/g, "→").replace(/\u3000/g, "□") : t; }
/** @param {string} e line end name from the host @param {boolean} on */
export function endMark(e, on) { return !on ? "" : e === "LF" ? "↵" : e === "CRLF" ? "␍↵" : e === "CR" ? "␍" : "⌀"; }
