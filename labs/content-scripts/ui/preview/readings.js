// @ts-check
// P27-02: what the host reads back after a restart (journal::reading, store/src/journal.rs),
// one task per kind. Synthetic; shared by tools/trace.js and the preview scenarios.
import { READING, PROMPT } from "../src/readings-text.js";
/** P27-02 readings. @type {import("../src/panel.js").Restored[]} */
export const READINGS = [
  { runId: "r-a", script: "去掉首尾空白", lines: [{ request: null, kind: "task", reading: READING.OriginalOnly, prompt: PROMPT.taskOriginalOnly, retryOffered: true }] },
  { runId: "r-b", script: "对照大小写", lines: [{ request: null, kind: "task", reading: READING.Uncertain, prompt: PROMPT.taskUncertain, retryOffered: false }] },
  { runId: "r-c", script: "通知同事（模拟）", lines: [{ request: null, kind: "task", reading: READING.Succeeded, prompt: PROMPT.taskOk, retryOffered: false },
    { request: "q1", kind: "notify.send", reading: READING.ToConfirm, prompt: PROMPT.actUnknown, retryOffered: false }] },
  { runId: "r-t", script: "临时处理", temporary: true, lines: [{ request: null, kind: "task", reading: READING.OriginalOnly, prompt: PROMPT.taskOriginalOnly, retryOffered: true }] },
];
