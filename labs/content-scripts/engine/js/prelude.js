// Trusted prelude shared by every engine. Evaluated once per run, before the package body.
// Captures intrinsics first, then hardens the realm, then returns {start, settle}.
// The only native capability it receives is `post(text)`, which hands one JSON text to J.
(function (post) {
  "use strict";
  const G = globalThis;
  const FnCall = Function.prototype.call, FnBind = Function.prototype.bind;
  const uncurry = (f) => FnBind.call(FnCall, f);
  const freeze = Object.freeze, getProto = Object.getPrototypeOf, defProp = Object.defineProperty;
  const getDesc = Object.getOwnPropertyDescriptor, ownKeys = Reflect.ownKeys, isArray = Array.isArray;
  const ObjectProto = Object.prototype, ArrayProto = Array.prototype;
  const jsonParse = JSON.parse, jsonStringify = JSON.stringify;
  const charCodeAt = uncurry(String.prototype.charCodeAt);
  // P12-05: the engine's own well-formedness check, captured before any script runs. The
  // interpreted loop below stays as the fallback for an engine without it.
  const isWellFormed = typeof String.prototype.isWellFormed === "function" ? uncurry(String.prototype.isWellFormed) : null;
  const hasOwn = uncurry(Object.prototype.hasOwnProperty);
  const isSafeInteger = Number.isSafeInteger, objectIs = Object.is;
  const PromiseCtor = Promise, then = uncurry(Promise.prototype.then);
  const TypeErrorCtor = TypeError;
  const MAX_TEXT = 16777216 - 4096;
  const MAX_DEPTH = 24;

  // ---- harden the realm --------------------------------------------------------------
  const ALLOWED = { Object: 1, Array: 1, String: 1, Number: 1, Boolean: 1, Math: 1, JSON: 1, RegExp: 1, Promise: 1,
    Error: 1, TypeError: 1, RangeError: 1, SyntaxError: 1, ReferenceError: 1, EvalError: 1, URIError: 1,
    AggregateError: 1, undefined: 1, NaN: 1, Infinity: 1, globalThis: 0 };
  const gk = ownKeys(G);
  for (let i = 0; i < gk.length; i++) {
    const k = gk[i];
    if (typeof k === "string" && ALLOWED[k] === 1) continue;
    const d = getDesc(G, k);
    if (d && d.configurable) delete G[k];
    else if (d && d.writable) G[k] = undefined;
  }
  delete Math.random;
  const LOCALE = ["toLocaleString", "toLocaleDateString", "toLocaleTimeString", "toLocaleUpperCase", "toLocaleLowerCase", "localeCompare"];
  const protos = [ObjectProto, ArrayProto, String.prototype, Number.prototype, Boolean.prototype, Error.prototype];
  for (let p = 0; p < protos.length; p++) for (let l = 0; l < LOCALE.length; l++) delete protos[p][LOCALE[l]];
  const thrower = function () { throw new TypeErrorCtor("code generation is not available"); };
  const kinds = [function () {}, async function () {}, function* () {}, async function* () {}];
  for (let i = 0; i < kinds.length; i++) {
    defProp(getProto(kinds[i]), "constructor", { value: thrower, writable: false, enumerable: false, configurable: false });
  }

  // ---- strict value transfer (Q1 "JS 送出前") ------------------------------------------
  const BAD = { bad: 1 }, BIG = { big: 1 };
  // Each UTF-16 unit encodes to at least one byte, so the length is a lower bound checked before scanning.
  function s_len(s) { return s.length; }
  function quote(s) {
    if (isWellFormed !== null) { if (!isWellFormed(s)) throw BAD; return jsonStringify(s); }
    for (let i = 0; i < s.length; i++) {
      const c = charCodeAt(s, i);
      if (c >= 0xd800 && c <= 0xdbff) {
        const n = i + 1 < s.length ? charCodeAt(s, i + 1) : 0;
        if (n >= 0xdc00 && n <= 0xdfff) { i++; continue; }
        throw BAD;
      }
      if (c >= 0xdc00 && c <= 0xdfff) throw BAD;
    }
    return jsonStringify(s); // primitive string: no toJSON lookup
  }
  function enc(v, depth, seen, budget) {
    const t = typeof v;
    if (v === null) return "null";
    if (t === "boolean") return v ? "true" : "false";
    if (t === "string") { if (budget.n + s_len(v) + 2 > MAX_TEXT) throw BIG; const q = quote(v); budget.n += q.length; if (budget.n > MAX_TEXT) throw BIG; return q; }
    if (t === "number") {
      if (!isSafeInteger(v) || objectIs(v, -0)) throw BAD;
      return "" + v;
    }
    if (t !== "object") throw BAD; // undefined, function, symbol, bigint
    if (depth > MAX_DEPTH) throw BAD;
    for (let s = seen; s !== null; s = s.n) if (s.v === v) throw BAD; // cycle
    const here = { v: v, n: seen };
    const keys = ownKeys(v);
    let out;
    if (isArray(v)) {
      if (getProto(v) !== ArrayProto) throw BAD;
      const ld = getDesc(v, "length");
      const len = ld.value;
      if (keys.length !== len + 1) throw BAD; // dense: indices + length only
      out = "[";
      for (let i = 0; i < len; i++) {
        const d = getDesc(v, "" + i);
        if (!d || !hasOwn(d, "value")) throw BAD; // hole or accessor
        out += (i ? "," : "") + enc(d.value, depth + 1, here, budget);
      }
      out += "]";
    } else {
      const p = getProto(v);
      if (p !== ObjectProto && p !== null) throw BAD;
      // Sort keys by UTF-16 code units for a canonical body (JCS).
      const ks = [];
      for (let i = 0; i < keys.length; i++) {
        const k = keys[i];
        if (typeof k !== "string") throw BAD; // symbol keys
        const d = getDesc(v, k);
        if (!hasOwn(d, "value") || !d.enumerable) throw BAD; // accessor or hidden
        defProp(ks, ks.length, { value: k, writable: true, enumerable: true, configurable: true });
      }
      for (let i = 1; i < ks.length; i++) { // insertion sort, no prototype calls
        const k = ks[i]; let j = i - 1;
        while (j >= 0 && ks[j] > k) { defProp(ks, j + 1, { value: ks[j], writable: true, enumerable: true, configurable: true }); j--; }
        defProp(ks, j + 1, { value: k, writable: true, enumerable: true, configurable: true });
      }
      out = "{";
      for (let i = 0; i < ks.length; i++) {
        const k = ks[i];
        out += (i ? "," : "") + quote(k) + ":" + enc(getDesc(v, k).value, depth + 1, here, budget);
      }
      out += "}";
    }
    budget.n += out.length;
    if (budget.n > MAX_TEXT) throw BIG;
    return out;
  }
  function deepFreeze(v) {
    if (v !== null && typeof v === "object") {
      const ks = ownKeys(v);
      for (let i = 0; i < ks.length; i++) deepFreeze(getDesc(v, ks[i]).value);
      freeze(v);
    }
    return v;
  }

  // ---- calls --------------------------------------------------------------------------
  let pending = false, done = false, resolveP = null, rejectP = null;
  const never = () => new PromiseCtor(function () {});
  function fail(code, phase) {
    if (done) return;
    done = true;
    post('{"t":"fail","code":"' + code + '","phase":"' + phase + '"}');
  }
  function apiCall(op, arg) {
    if (done) return never();
    if (pending) { fail("PROTOCOL_ERROR", "call"); return never(); }
    let text;
    try { text = enc(arg, 2, null, { n: 0 }); }
    catch (e) { fail(e === BIG ? "LIMIT_EXCEEDED" : "ARG_INVALID", "call"); return never(); }
    pending = true;
    post('{"t":"call","op":' + quote(op) + ',"args":' + text + "}");
    return new PromiseCtor(function (res, rej) { resolveP = res; rejectP = rej; });
  }
  const SERVICE_FAILED = freeze({ code: "SERVICE_FAILED", phase: "call", retryable: false });

  function settle(kind, text) {
    if (done || !pending) return;
    pending = false;
    const res = resolveP, rej = rejectP;
    resolveP = rejectP = null;
    if (kind === "reply") res(deepFreeze(jsonParse(text)));
    else rej(SERVICE_FAILED);
  }

  function start(inputText, settingsText, platform, opsText, run) {
    const ops = jsonParse(opsText);
    const ns = {};
    for (let i = 0; i < ops.length; i++) {
      const op = ops[i], dot = op.indexOf(".");
      const a = op.slice(0, dot), b = op.slice(dot + 1);
      if (!ns[a]) ns[a] = {};
      ns[a][b] = function (arg) { return apiCall(op, arg); };
    }
    const ctx = { input: deepFreeze(jsonParse(inputText)), settings: deepFreeze(jsonParse(settingsText)), platform: platform };
    const nk = ownKeys(ns);
    for (let i = 0; i < nk.length; i++) defProp(ctx, nk[i], { value: freeze(ns[nk[i]]), enumerable: true });
    freeze(ctx);
    let p;
    try { p = run(ctx); } catch (e) { fail("SCRIPT_ERROR", "run"); return; }
    then(p, function (value) {
      if (done) return;
      if (pending) { fail("PROTOCOL_ERROR", "call"); return; }
      let text;
      try { text = enc(value, 2, null, { n: 0 }); }
      catch (e) { fail(e === BIG ? "LIMIT_EXCEEDED" : "RESULT_INVALID", "run"); return; }
      done = true;
      post('{"t":"result","value":' + text + "}");
    }, function (e) {
      if (e === SERVICE_FAILED) fail("SERVICE_FAILED", "call");
      else fail("SCRIPT_ERROR", "run");
    });
  }
  return { start: start, settle: settle };
})
