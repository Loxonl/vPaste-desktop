// @ts-check
/**
 * P34 (研究 03): ordering by what the host recognised. The host (personal/src/detect.rs)
 * judges the input within its budgets and hands over only a state, categories and
 * install -> short reason; this module never sees the text. Without a query: pinned rows,
 * then recommended rows, then the rest; each row once. A pin or a recommendation never makes
 * a row runnable, and an unusable row is never recommended.
 */
import { useRecommender } from "./picker.js";

/**
 * @typedef {{ state: string, quiet: boolean, cats: string[], fits: Record<string, string> }} HostFeatures
 * @param {import("./picker.js").PickerState} s @param {import("./picker.js").PRow[]} rows
 */
export function recommendTiers(s, rows) {
  /** @type {HostFeatures | null} */ const f = s.features;
  if (!f || f.quiet) return rows;
  return rows.map((r) => {
    const why = r.usable ? f.fits[r.script.install] ?? null : null;
    if (r.pinned) return { ...r, tier: 5, why };
    return why ? { ...r, tier: 5.5, why } : { ...r, tier: 6 };
  });
}

useRecommender(recommendTiers);
