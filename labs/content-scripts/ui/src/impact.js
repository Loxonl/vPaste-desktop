// @ts-check
/**
 * P37 (研究 A06): the version page's "会影响我的哪些用法". The host's report lists each
 * preset (不受影响 / 需检查 / 失去依赖 / 绑定需重建, with fields and reasons) and each sample.
 * Samples run only when the user presses the button, in isolation, and only under the trial
 * permission. Confirming needs a report the host still holds as current; a stale one is
 * re-verified first. A passing sample never stands in for the permission review: added
 * permissions are always listed and always need the confirmation.
 */
import { changes, reduce as chReduce } from "./changes.js";

/** @param {any} report @param {{ trial?: boolean }} [o] */
export function impactPage(report, o = {}) {
  return { report, trial: o.trial ?? true, stale: false, running: false, decision: /** @type {null | "cancelled" | "confirming" | "updated" | "failed"} */ (null),
    /** @type {string | null} */ notice: null, /** @type {any[]} */ outbound: [], view: changes(), /** @type {number | null} */ viewing: null };
}
/** @typedef {ReturnType<typeof impactPage>} ImpactState */

/**
 * @param {ImpactState} s
 * @param {{ type: "runSamples" } | { type: "hostSamples", report: any } | { type: "changed" } | { type: "viewDiff", id: number, data: any } | { type: "closeDiff" }
 *   | { type: "cancel" } | { type: "confirm" } | { type: "hostReport", report: any } | { type: "hostApplied" } | { type: "hostFailed" }} e
 * @returns {ImpactState}
 */
export function reduce(s, e) {
  const n = { ...s, outbound: [...s.outbound], notice: null };
  if (n.decision === "cancelled" || n.decision === "updated") return n;
  switch (e.type) {
    case "runSamples":
      if (!n.trial) { n.notice = "没有试运行许可：候选版本不会加载，样例结果待验证"; return n; }
      n.running = true; n.outbound.push({ runSamples: n.report.binding }); return n;
    case "hostSamples": if (!n.running || e.report.binding !== n.report.binding) return n; return { ...n, running: false, report: e.report };
    case "changed": n.stale = true; n.notice = "常用动作、样例、版本或权限已变化，这份报告已失效"; return n;
    case "viewDiff": {
      n.viewing = e.id;
      const held = { runId: `sample-${e.id}`, rev: 1, input: true, output: true };
      n.view = chReduce(chReduce(changes(), { type: "open", held }), { type: "host", token: { runId: held.runId, rev: 1 }, data: e.data });
      return n;
    }
    case "closeDiff": n.viewing = null; n.view = chReduce(n.view, { type: "close" }); return n;
    case "cancel": n.decision = "cancelled"; n.notice = "已取消更新，仍使用当前版本；常用动作和样例都没有改动"; return n;
    case "confirm":
      if (n.stale) { n.outbound.push({ recheck: true }); n.notice = "报告已失效，先重新核实再更新"; return n; }
      n.decision = "confirming"; n.outbound.push({ apply: n.report.binding }); return n;
    case "hostReport": return { ...n, report: e.report, stale: false, running: false };
    case "hostApplied": n.decision = "updated"; n.notice = `已更新到 ${n.report.to}；需检查的常用动作已标出，样例保持原样`; return n;
    case "hostFailed": n.decision = "failed"; n.notice = "更新没有完成，已回到原版本；常用动作和样例都没有改动"; return n;
  }
  return n;
}
