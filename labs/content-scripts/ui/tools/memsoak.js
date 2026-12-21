// @ts-check
// P12-03: results kept in windows for a long time, windows opened and closed again and again,
// rebuilt (updated), then released. Measures the JS heap after a forced collection at each
// stage, the size of the panel state, the lengths of its logs, and the time one event takes,
// and compares "every result still held" with "everything released". Pure model; no window
// system, no browser. Usage: node tools/memsoak.js [out.tsv] [tasks=200] [rounds=20] [kb=64]
import { writeFileSync } from "node:fs";
import { setFlagsFromString } from "node:v8";
import { runInNewContext } from "node:vm";
import { panels, reduce } from "../src/panel.js";

// A forced collection without a command-line flag, so the test runner can use this too.
setFlagsFromString("--expose-gc");
const gc = /** @type {() => void} */ (/** @type {any} */ (globalThis).gc ?? runInNewContext("gc"));

/** P12-05: a text the engine holds as one flat string, the way text read from the host
 * arrives. padEnd alone can leave a lazy string that takes almost no memory until something
 * reads it through, which hid the held results once the panel stopped copying them.
 * @param {string} t */
const flat = (t) => Buffer.from(t, "utf8").toString("utf8");

/** @param {{ tasks?: number, rounds?: number, kb?: number, copies?: boolean }} [o] copies: also ask for a copy in every round (default true) */
export function soak(o = {}) {
  const N = o.tasks ?? 200, R = o.rounds ?? 20, KB = o.kb ?? 64;
  /** @type {any[]} */ const rows = [];
  let s = panels();
  const heap = () => { gc(); gc(); return process.memoryUsage().heapUsed; };
  const base = heap();
  /** median microseconds of one event that changes nothing (a tick) */
  const tick = () => { const t = []; for (let i = 0; i < 15; i++) { const a = process.hrtime.bigint(); s = reduce(s, { type: "tick", at: s.now }); t.push(Number(process.hrtime.bigint() - a) / 1000); } t.sort((a, b) => a - b); return Math.round(t[7]); };
  const mark = (/** @type {string} */ stage) => {
    const live = Object.values(s.tasks).filter((t) => !t.released);
    rows.push({ stage, heapKb: Math.round((heap() - base) / 1024), stateKb: Math.round(JSON.stringify(s).length / 1024),
      tasks: Object.keys(s.tasks).length, held: live.filter((t) => t.result).length, windows: Object.keys(s.windows).length,
      dropped: s.dropped.length, toasts: s.toasts.length, clipboard: s.clipboard.length, tickUs: tick() });
  };
  mark("开始");
  for (let i = 0; i < N; i++) {
    const runId = `r${i}`;
    s = reduce(s, { type: "launch", runId, script: "合成", input: "合成输入", output: "panel", mainGen: 0 });
    s = reduce(s, { type: "finish", runId, items: [{ label: "结果", text: flat(`${i}`.padEnd(KB * 1024, "文")) }] });
  }
  mark(`${N} 个结果留窗`);
  for (let r = 0; r < R; r++) for (let i = 0; i < N; i++) {
    const runId = `r${i}`;
    s = reduce(s, { type: "recover", runId });
    const g = s.windows[runId].generation;
    if (o.copies !== false) s = reduce(s, { type: "copyItem", runId, generation: g, index: 0 });
    s = reduce(s, { type: "copyItem", runId, generation: g - 1, index: 0 }); // a stale copy from an old window: dropped
    s = reduce(s, { type: "close", runId, generation: g, how: "keyboard" });
  }
  mark(`反复开关 ${R} 轮`);
  for (let r = 0; r < R; r++) for (let i = 0; i < N; i++) { s = reduce(s, { type: "recover", runId: `r${i}` }); s = reduce(s, { type: "rebuild", runId: `r${i}` }); }
  mark(`更新重建 ${R} 轮`);
  for (let i = 0; i < N; i++) s = reduce(s, { type: "release", runId: `r${i}` });
  mark("全部释放");
  s = panels();
  mark("丢弃整个状态");
  return rows;
}

if (process.argv[1]?.endsWith("memsoak.js")) {
  const [out, n, r, kb] = process.argv.slice(2);
  const rows = soak({ tasks: Number(n ?? 200), rounds: Number(r ?? 20), kb: Number(kb ?? 64) });
  const cols = Object.keys(rows[0]);
  const tsv = [cols.join("\t"), ...rows.map((x) => cols.map((c) => x[c]).join("\t"))].join("\n") + "\n";
  if (out) writeFileSync(out, tsv); else process.stdout.write(tsv);
}
