// @ts-check
// P12-03: results kept in windows, windows opened and closed many times, rebuilt, then
// released. Released results must leave memory; the panel's logs must stay bounded; an
// event's cost must not grow with how often windows were opened (small sizes; the full run
// is tools/memsoak.js, evidence in ev/p12-03).
import { test } from "node:test";
import assert from "node:assert/strict";
import { soak } from "../tools/memsoak.js";

test("released results leave memory and the logs stay bounded", () => {
  const rows = Object.fromEntries(soak({ tasks: 20, rounds: 4, kb: 32 }).map((r) => [r.stage, r]));
  const nocopy = Object.fromEntries(soak({ tasks: 20, rounds: 4, kb: 32, copies: false }).map((r) => [r.stage, r]));
  const more = Object.fromEntries(soak({ tasks: 20, rounds: 12, kb: 32 }).map((r) => [r.stage, r]));
  const held = rows["20 个结果留窗"], cycled = rows["反复开关 4 轮"], gone = rows["全部释放"];
  assert.ok(held.heapKb > 20 * 32, `the results are in memory while held: ${held.heapKb} KB`);
  // Copy requests carry the whole text for the host, but only the latest LOG_LIMIT stay:
  // three times as many rounds must not mean more memory.
  const c12 = more["反复开关 12 轮"].heapKb;
  assert.ok(c12 < cycled.heapKb * 1.25, `opening and closing more often adds nothing: 4 rounds ${cycled.heapKb} KB, 12 rounds ${c12} KB`);
  // Without copy requests waiting in the outbox, releasing gives the memory back.
  const h0 = nocopy["20 个结果留窗"].heapKb, g0 = nocopy["全部释放"].heapKb;
  assert.ok(g0 < h0 * 0.2, `releasing frees the results: ${h0} → ${g0} KB`);
  assert.equal(gone.held, 0);
  for (const k of ["dropped", "toasts", "clipboard"]) assert.ok(cycled[k] <= 32, `${k} is bounded: ${cycled[k]}`);
});
