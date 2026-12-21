// @ts-check
/**
 * P43 (研究 A11): "数据与存储" on a script's details page. Shows the host's inventory and
 * asks the host for a clean-up plan before any change; the confirmation sends back the plan's
 * token, so a plan that changed in between is refused and shown again. Each dangerous action
 * is confirmed on its own. Nothing here keeps a log of what was removed.
 */
/** @param {any} inv @param {string} name */
export function dataPage(inv, name) {
  return { inv, name, /** @type {any} */ asking: null, /** @type {string | null} */ notice: null, /** @type {any[]} */ outbound: [] };
}
/** @typedef {ReturnType<typeof dataPage>} DState */

/** @param {number | null} b */
export function size(b) { return b === null ? "不计量" : b < 1024 ? `${b} 字节` : `${(b / 1024).toFixed(1)} KB`; }

/** @param {DState} s @param {any} e @returns {DState} */
export function reduce(s, e) {
  const n = { ...s, outbound: [...s.outbound], notice: null };
  switch (e.type) {
    case "ask": { const p = n.inv.plans.find((/** @type {any} */ x) => x.action === e.action); n.asking = p ?? null; return n; }
    case "cancel": n.asking = null; return n;
    case "confirm": if (!n.asking) return n; n.outbound.push({ clean: n.asking.action, token: n.asking.token }); n.notice = "正在处理…"; return n;
    case "hostDone": n.inv = e.inv; n.asking = null; n.notice = `${e.action}：已完成（${e.count} 项）`; return n;
    case "hostStale": n.asking = e.plan; n.notice = "内容已变化，请按最新的影响范围再确认一次"; return n;
    case "hostFailed": n.asking = null; n.notice = `${e.action}没有完成，内容未改动`; return n;
  }
  return n;
}
