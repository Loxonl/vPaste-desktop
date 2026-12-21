// @ts-check
import { READING } from "./readings-text.js";
import { form as askForm, reduce as askReduce } from "./ask.js";
/**
 * Work order 41: task windows and the task centre (W1 fast feedback, W2 per-window pin,
 * W3 interleaving and recovery, C5 confirmation queue).
 *
 * The host keeps every task by runId. A window is only a view: `generation` changes on each
 * rebuild, and anything an older generation sends (ready, close, a late answer) is dropped.
 * An answer counts only when it names this window's run, the current generation, the
 * current request and view revision, and arrives before the deadline. Hiding, closing a
 * progress frame and losing focus never cancel and never answer. Closing a trusted
 * confirmation is a refusal. Nothing here writes the clipboard by itself: only an explicit
 * "copy this item" in a visible, current window does, and it is counted.
 */

export const WAIT_SECONDS = 120;
const LABELS = ["甲", "乙", "丙", "丁", "戊", "己", "庚", "辛", "壬", "癸"];

/**
 * @typedef {{ label: string, state: "accepted" | "notSubmitted" | "unknown" | "failed" }} Effect
 * @typedef {{ requestId: string, kind: "question" | "choice" | "trusted", registeredAt: number, deadline: number, revision: number,
 *   form?: import("./ask.js").Form }} Ask
 * @typedef {{ runId: string, tag: string, script: string, source: string, tier: string, services: string[], created: number,
 *   input: string, temporary: boolean, output: string, interactive: boolean, mainGen: number,
 *   status: "running" | "waiting" | "done" | "stopped", step: string, total: number | null, doneSteps: number,
 *   ask: Ask | null, answers: { requestId: string, value: unknown }[], result: null | { items: { label: string, text: string }[] },
 *   effects: Effect[], end: null | { code: string, phase: string }, unread: boolean, released: boolean, centreNote: string | null, lastGeneration: number,
 *   delivery?: Delivery, retry?: boolean }} Task
 * @typedef {"done" | "failed" | "targetChanged"} Delivery P11-03: what happened to the result after it was saved
 * @typedef {{ runId: string, generation: number, visible: boolean, pinned: boolean, onTop: boolean, revision: number }} Win
 * @typedef {{ kind: "task", runId: string } | { kind: "chain", runId: string } | { kind: "main" } | { kind: "other" }} Focus
 * @typedef {{ now: number, seq: number, tasks: Record<string, Task>, windows: Record<string, Win>, focus: Focus,
 *   main: { visible: boolean, generation: number, collapses: number }, queue: string[], toasts: { text: string, runId: string }[],
 *   notifications: boolean, clipboard: { runId: string, text: string }[], autoWrites: number, dropped: string[], exitPrompt: null | { running: number, waiting: number, unsaved: number } }} PanelState
 */

/** @param {{ notifications?: boolean }} [o] @returns {PanelState} */
export function panels(o = {}) {
  return { now: 0, seq: 0, tasks: {}, windows: {}, focus: { kind: "main" }, main: { visible: true, generation: 1, collapses: 0 },
    queue: [], toasts: [], notifications: o.notifications ?? true, clipboard: [], autoWrites: 0, dropped: [], exitPrompt: null };
}

/** @param {PanelState} s @param {string} runId */
const visibleWin = (s, runId) => s.windows[runId]?.visible === true;

/** The one trusted request the host shows now: the head of its queue. @param {PanelState} s */
export function queueHead(s) { return s.queue[0] ?? null; }

/**
 * @typedef {{ type: "launch", runId: string, script: string, source?: string, tier?: string, services?: string[], input: string, temporary?: boolean, output: string, interactive?: boolean, total?: number | null, mainGen: number }
 *   | { type: "progress", runId: string, step: string, done?: number }
 *   | { type: "ask", runId: string, requestId: string, kind: Ask["kind"], title?: string, fields?: import("./ask.js").Field[] }
 *   | { type: "form", runId: string, generation: number, revision: number, ev: import("./ask.js").FormEvent, at?: number }
 *   | { type: "answer", runId: string, generation: number, requestId: string, revision: number, value: unknown, at?: number }
 *   | { type: "tick", at: number }
 *   | { type: "hide", runId: string }
 *   | { type: "close", runId: string, generation: number, how: "frame" | "system" | "keyboard" | "assistive" }
 *   | { type: "focus", to: Focus }
 *   | { type: "pin", runId: string, on: boolean, by?: "user" | "script" }
 *   | { type: "onTop", runId: string, on: boolean, by?: "user" | "script" }
 *   | { type: "recover", runId: string }
 *   | { type: "rebuild", runId: string }
 *   | { type: "ready", runId: string, generation: number }
 *   | { type: "effect", runId: string, effect: Effect }
 *   | { type: "finish", runId: string, items?: { label: string, text: string }[], fast?: boolean, delivery?: Delivery }
 *   | { type: "fail", runId: string, code: string, phase: string }
 *   | { type: "copyItem", runId: string, generation: number, index: number }
 *   | { type: "cancel", runId: string }
 *   | { type: "release", runId: string }
 *   | { type: "openMain" }
 *   | { type: "exit" } | { type: "exitChoice", choice: "wait" | "cancelAll" | "back" }
 *   | { type: "restored", tasks: Restored[] }
 *   | { type: "unsaved", runId: string, note: string }} PanelEvent
 * @typedef {{ runId: string, script: string, input?: string, temporary?: boolean,
 *   lines: { request: string | null, kind: string, reading: Reading, prompt: string, retryOffered: boolean }[] }} Restored
 * P18-05: one task rebuilt by the host from its durable rows after a restart (journal::reading).
 * @typedef {string} Reading one of READING in readings-text.js (R06, generated from store/src/readings.tsv)
 */

/**
 * @param {PanelState} s
 * @param {PanelEvent} e
 * @returns {PanelState}
 */
export function reduce(s, e) {
  /** @type {PanelState} */
  const n = copy(s);
  const r = step(n, e);
  // P12-03: the three logs are for the host to read and drain; only the latest entries stay.
  for (const k of /** @type {const} */ (["dropped", "toasts", "clipboard"])) if (r[k].length > LOG_LIMIT) r[k] = r[k].slice(-LOG_LIMIT);
  return r;
}

/** P12-05: values the panel froze when it made them (held results, copy requests). They are
 * shared between the state before and after an event, never changed in place, so an event no
 * longer copies every held result. @type {WeakSet<object>} */
const SHARED = new WeakSet();
/** @template T @param {T} v @returns {T} */
function share(v) { SHARED.add(/** @type {object} */ (v)); return Object.freeze(v); }
/** A deep copy of plain state, except for what the panel shared. @template T @param {T} v @returns {T} */
function copy(v) {
  if (v === null || typeof v !== "object" || SHARED.has(v)) return v;
  if (Array.isArray(v)) return /** @type {any} */ (v.map(copy));
  /** @type {any} */ const o = {};
  for (const k of Object.keys(v)) o[k] = copy(/** @type {any} */ (v)[k]);
  return o;
}

/** How many entries each of the panel's logs keeps (dropped events, notices, copy requests). */
export const LOG_LIMIT = 32;

/** @param {PanelState} n a fresh copy, changed in place @param {PanelEvent} e @returns {PanelState} */
function step(n, e) {
  const t = "runId" in e ? n.tasks[e.runId] : undefined;
  const w = "runId" in e ? n.windows[e.runId] : undefined;
  const drop = (/** @type {string} */ why) => { n.dropped.push(why); return n; };

  /** Stop a task; its window shows the end, its pending question leaves the queue. @param {Task} x @param {string} code @param {string} phase */
  const stop = (x, code, phase) => {
    if (x.ask) n.queue = n.queue.filter((r) => r !== x.ask?.requestId);
    x.ask = null; x.status = "stopped"; x.end = { code, phase };
    if (!visibleWin(n, x.runId)) x.unread = true;
  };

  switch (e.type) {
    case "launch": {
      if (n.tasks[e.runId]) return drop("duplicateRun");
      const tag = LABELS[n.seq] ?? `任务${n.seq + 1}`;
      n.seq += 1;
      n.tasks[e.runId] = { runId: e.runId, tag, script: e.script, source: e.source ?? "本机", tier: e.tier ?? "normal", services: e.services ?? [],
        created: n.now, input: e.temporary ? "临时输入" : e.input, temporary: e.temporary ?? false, output: e.output, interactive: e.interactive ?? false,
        mainGen: e.mainGen, status: "running", step: "准备", total: e.total ?? null, doneSteps: 0, ask: null, answers: [], result: null,
        effects: [], end: null, unread: false, released: false, centreNote: null, lastGeneration: 0 };
      // Collapse the main window only if it is still the generation that launched this run
      // and still focused; a lost focus means no flash back, a reopened main is left alone.
      if (n.main.visible && n.main.generation === e.mainGen && n.focus.kind === "main") {
        n.main.visible = false; n.main.collapses += 1; n.focus = { kind: "other" };
      }
      // Only interactive runs get a window at once; a fast operation never opens one.
      if (e.interactive) {
        for (const x of Object.values(n.windows)) if (x.visible && !x.pinned) x.visible = false;
        n.windows[e.runId] = { runId: e.runId, generation: 1, visible: true, pinned: false, onTop: false, revision: 1 };
        n.focus = { kind: "task", runId: e.runId };
      }
      return n;
    }
    case "progress": {
      if (!t || t.status === "stopped" || t.status === "done") return drop("progressAfterEnd");
      t.step = e.step;
      if (e.done !== undefined) t.doneSteps = e.done;
      return n;
    }
    case "ask": {
      if (!t || t.ask || t.status !== "running") return drop("askRejected");
      t.ask = { requestId: e.requestId, kind: e.kind, registeredAt: n.now, deadline: n.now + WAIT_SECONDS, revision: w?.revision ?? 1 };
      // P11-01: a parameter question carries fields; the host draws and owns the form.
      if (e.fields && e.kind !== "trusted") t.ask.form = askForm(e.title ?? "脚本提问", e.fields);
      t.status = "waiting";
      if (e.kind === "trusted") n.queue.push(e.requestId);
      // Never pull a window forward: if the user is elsewhere this only marks "waiting".
      if (!(n.focus.kind === "task" && n.focus.runId === e.runId) && !visibleWin(n, e.runId)) t.unread = true;
      return n;
    }
    case "answer": {
      if (!t || !w || !t.ask) return drop("noQuestion");
      if (!w.visible) return drop("hiddenWindow");
      if (e.generation !== w.generation) return drop("oldGeneration");
      if (e.requestId !== t.ask.requestId) return drop("otherRequest");
      if (e.revision !== w.revision) return drop("oldRevision");
      // The click's own time decides, even before the next tick has expired the request.
      if (Math.max(n.now, e.at ?? n.now) >= t.ask.deadline) return drop("expired");
      if (t.ask.kind === "trusted" && queueHead(n) !== t.ask.requestId) return drop("notHeadOfQueue");
      t.answers.push({ requestId: t.ask.requestId, value: e.value });
      if (t.ask.kind === "trusted") n.queue = n.queue.filter((r) => r !== t.ask?.requestId);
      t.ask = null; t.status = "running";
      return n;
    }
    case "form": {
      // The form answers through the same gate as a plain answer: this window, this
      // generation and revision, before the deadline. Keys on a stale view are dropped.
      if (!t || !w || !t.ask?.form) return drop("noForm");
      if (!w.visible) return drop("hiddenWindow");
      if (e.generation !== w.generation) return drop("oldGeneration");
      if (e.revision !== w.revision) return drop("oldRevision");
      if (Math.max(n.now, e.at ?? n.now) >= t.ask.deadline) return drop("expired");
      const f = askReduce(t.ask.form, e.ev);
      t.ask = { ...t.ask, form: f };
      if (f.outcome) {
        t.answers.push({ requestId: t.ask.requestId, value: f.outcome });
        t.ask = null; t.status = "running";
      }
      return n;
    }
    case "tick": {
      n.now = e.at;
      for (const x of Object.values(n.tasks)) {
        if (x.ask && n.now >= x.ask.deadline) {
          const trusted = x.ask.kind === "trusted";
          stop(x, "TIMEOUT", trusted ? "deliver" : "call");
          if (trusted) x.centreNote = "确认已超时，本次未提交";
        }
      }
      return n;
    }
    case "hide": {
      if (!w) return drop("noWindow");
      w.visible = false;
      if (n.focus.kind === "task" && n.focus.runId === e.runId) n.focus = { kind: "other" };
      return n;
    }
    case "close": {
      if (!t || !w) return drop("noWindow");
      if (e.generation !== w.generation) return drop("oldGeneration");
      // Closing a trusted confirmation that is on screen is a refusal of this confirmation.
      if (t.ask?.kind === "trusted" && w.visible && queueHead(n) === t.ask.requestId) {
        stop(t, "PERMISSION_DENIED", "call");
        w.visible = false;
        return n;
      }
      if (t.status === "done" || t.status === "stopped") {
        // A finished window is released as a view; the result stays claimable in the centre.
        // Its generation is remembered so a later view never reuses it (P2-D5: a late reply
        // from the closed view must not reach the recovered one).
        t.lastGeneration = Math.max(t.lastGeneration, w.generation);
        delete n.windows[e.runId];
        if (t.result && !t.released) t.unread = true;
      } else {
        w.visible = false; // Progress or an ordinary question: same as hide, keeps waiting.
      }
      if (n.focus.kind === "task" && n.focus.runId === e.runId) n.focus = { kind: "other" };
      return n;
    }
    case "focus": {
      n.focus = e.to;
      for (const x of Object.values(n.windows)) {
        if (!x.visible || x.pinned) continue;
        const stays = (e.to.kind === "task" || e.to.kind === "chain") && e.to.runId === x.runId;
        if (!stays) x.visible = false; // Unpinned task windows hide when they lose focus.
      }
      return n;
    }
    case "pin":
    case "onTop": {
      if (!w) return drop("noWindow");
      if (e.by === "script") return drop("scriptCannotToggle");
      if (e.type === "pin") w.pinned = e.on; else w.onTop = e.on; // independent; on-top never pins
      return n;
    }
    case "recover": {
      if (!t || t.released) return drop("released");
      const prev = n.windows[e.runId];
      n.windows[e.runId] = { runId: e.runId, generation: Math.max(prev?.generation ?? 0, t.lastGeneration) + 1, visible: true, pinned: prev?.pinned ?? false,
        onTop: prev?.onTop ?? false, revision: (prev?.revision ?? 0) + 1 };
      // The request and its deadline stay as they were: reopening never extends.
      if (t.ask) t.ask.revision = n.windows[e.runId].revision;
      t.unread = false;
      for (const x of Object.values(n.windows)) if (x.runId !== e.runId && x.visible && !x.pinned) x.visible = false;
      n.focus = { kind: "task", runId: e.runId };
      return n;
    }
    case "rebuild": {
      if (!w) return drop("noWindow");
      w.generation += 1; w.revision += 1;
      if (t?.ask) t.ask.revision = w.revision;
      return n;
    }
    case "ready": {
      if (!w || e.generation !== w.generation) return drop("oldGeneration");
      return n;
    }
    case "effect": {
      if (!t) return drop("noRun");
      t.effects.push(e.effect);
      return n;
    }
    case "receipt": {
      // P7-05 (05-core C5): a late trusted receipt for the same run and action corrects only
      // an unknown row, in place. The end stays as it was decided; no notice, no delivery.
      if (!t) return drop("noRun");
      const f = t.effects.find((x) => x.label === e.label || x.label === `${e.label}（待核实）`);
      if (!f) return drop("receiptNoRow");
      if (f.state !== "unknown") return drop("receiptNotUnknown");
      f.label = e.label; f.state = e.accepted ? "accepted" : "failed";
      return n;
    }
    case "finish": {
      if (!t || t.status === "stopped" || t.status === "done") return drop("finishAfterEnd");
      t.status = "done"; t.step = "已完成"; t.ask = null;
      t.result = e.items ? share({ items: share(e.items.map((x) => share({ ...x }))) }) : null;
      t.delivery = e.delivery ?? "done";
      if (t.delivery !== "done") {
        // P11-03: the result is saved but did not reach the clipboard or the target. It is
        // never retried and never sent again by itself; it waits where the user can copy it.
        // A visible window stays as it is; a hidden or fast run does not pull a window forward.
        if (!visibleWin(n, t.runId)) {
          t.unread = true;
          n.toasts.push({ text: `${t.script}：结果没有送达，已留在任务中心`, runId: t.runId });
        }
      } else if (e.fast) {
        // Fast feedback: a non-focusing notice; no progress, result or main window.
        n.toasts.push({ text: "已复制处理结果", runId: t.runId });
      } else if (!visibleWin(n, t.runId)) {
        // A hidden task never forces its window open: a notice without input, or unread.
        if (n.notifications) n.toasts.push({ text: `${t.script} 已完成`, runId: t.runId });
        t.unread = true;
      }
      return n;
    }
    case "fail": {
      if (!t || t.status === "stopped" || t.status === "done") return drop("failAfterEnd");
      stop(t, e.code, e.phase);
      if (!visibleWin(n, t.runId) && n.notifications) n.toasts.push({ text: `${t.script} 未完成`, runId: t.runId });
      return n;
    }
    case "copyItem": {
      if (!t || !w || !w.visible) return drop("hiddenWindow");
      if (e.generation !== w.generation) return drop("oldGeneration");
      const item = t.result?.items[e.index];
      if (!item || t.released) return drop("noItem");
      n.clipboard.push(share({ runId: t.runId, text: item.text })); // a new explicit intent, not an automatic write
      return n;
    }
    case "cancel": {
      if (!t || t.status === "stopped" || t.status === "done") return drop("cancelAfterEnd");
      stop(t, "CANCELLED", t.ask ? "call" : "run");
      // Cancel is not a rollback: submitted and unknown effects stay as they are.
      return n;
    }
    case "release": {
      if (!t) return drop("noRun");
      t.released = true; t.unread = false;
      delete n.windows[e.runId]; // the pin goes with the release
      // P12-03: what was released leaves memory: the result, the answers given and its
      // notices. A copy the person already asked for still goes to the host (the outbox).
      t.result = null; t.answers = []; t.ask = null;
      n.toasts = n.toasts.filter((x) => x.runId !== e.runId);
      return n;
    }
    case "openMain": {
      n.main = { visible: true, generation: n.main.generation + 1, collapses: n.main.collapses };
      n.focus = { kind: "main" };
      for (const x of Object.values(n.windows)) if (x.visible && !x.pinned) x.visible = false;
      return n;
    }
    case "restored": {
      // P18-05: after a restart the host rebuilds finished rows from durable evidence only.
      // No window, no result (windows do not survive a restart), nothing resumes; a temporary
      // run never gets a card.
      /** @type {Record<Reading, Effect["state"]>} */
      const STATE = { [READING.OriginalOnly]: "notSubmitted", [READING.Prepared]: "notSubmitted", [READING.ToConfirm]: "unknown", [READING.Succeeded]: "accepted", [READING.Failed]: "failed", [READING.Uncertain]: "unknown" };
      for (const r of e.tasks) {
        if (r.temporary) { n.dropped.push("temporaryNotRestored"); continue; }
        if (n.tasks[r.runId]) { n.dropped.push("duplicateRun"); continue; }
        const head = r.lines.find((l) => l.request === null);
        if (!head) { n.dropped.push("noTaskLine"); continue; }
        const tag = LABELS[n.seq] ?? `任务${n.seq + 1}`;
        n.seq += 1;
        n.tasks[r.runId] = { runId: r.runId, tag, script: r.script, source: "本机", tier: "normal", services: [], created: n.now,
          input: r.input ?? "已保存的原文", temporary: false, output: "", interactive: false, mainGen: 0, status: head.reading === READING.Succeeded ? "done" : "stopped",
          step: `重启后恢复：${head.reading}`, total: null, doneSteps: 0, ask: null, answers: [], result: null,
          effects: r.lines.filter((l) => l.request !== null).map((l) => ({ label: `${l.kind}：${l.prompt}`, state: STATE[l.reading] })),
          end: null, unread: true, released: false, centreNote: head.prompt, lastGeneration: 0, retry: head.retryOffered };
      }
      return n;
    }
    case "unsaved": {
      // P18-02: the end row could not be written. The known fact stays (a copy stays copied);
      // the note only says the record was not saved, never "failed".
      if (!t || (t.status !== "done" && t.status !== "stopped")) return drop("unsavedBeforeEnd");
      t.centreNote = e.note;
      return n;
    }
    case "exit": {
      const all = Object.values(n.tasks);
      n.exitPrompt = { running: all.filter((x) => x.status === "running").length, waiting: all.filter((x) => x.status === "waiting").length,
        unsaved: all.filter((x) => x.status === "done" && x.result && !x.released).length };
      return n;
    }
    case "exitChoice": {
      if (!n.exitPrompt) return drop("noPrompt");
      n.exitPrompt = null;
      if (e.choice !== "cancelAll") return n;
      for (const x of Object.values(n.tasks)) {
        if (x.status === "running" || x.status === "waiting") stop(x, "CANCELLED", "run");
        // Delegated effects without a receipt are flagged for checking, never dropped.
        x.effects = x.effects.map((f) => (f.state === "unknown" ? { ...f, label: `${f.label}（待核实）` } : f));
      }
      // Temporary sessions do not survive the app.
      for (const id of Object.keys(n.tasks)) if (n.tasks[id].temporary) { delete n.tasks[id]; delete n.windows[id]; }
      return n;
    }
  }
}

/**
 * Task centre groups (W3): waiting, running, finished. Rows carry only host facts.
 * @param {PanelState} s
 */
export function centre(s) {
  const rows = Object.values(s.tasks).filter((t) => !t.released).map((t) => ({
    runId: t.runId, tag: t.tag, script: t.script, created: t.created, input: t.input, step: t.step,
    effects: t.effects, unread: t.unread, note: t.centreNote, end: t.end,
    actions: t.status === "done" || t.status === "stopped" ? (t.result ? ["view", "release"] : t.retry ? ["view", "rerun"] : ["view"]) : ["recover", "cancel"],
  }));
  const of = (/** @type {Task["status"][]} */ st) => rows.filter((r) => st.includes(s.tasks[r.runId].status));
  return { waiting: of(["waiting"]), running: of(["running"]), finished: of(["done", "stopped"]) };
}
