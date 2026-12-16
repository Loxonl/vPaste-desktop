//! E06: the same cases on QuickJS and V8 in one process. Language results and error codes
//! must agree; where they do not, the divergence is asserted explicitly and recorded.
#![cfg(all(feature = "quickjs", feature = "v8"))]
use cs_contract::errors::{Code, Phase, WireError};
use cs_contract::json::{self, Json};
use cs_contract::package::{import_text, StructuralOnly};
use cs_engine::{ops_for, quickjs::QuickJs, v8engine::V8, Backend, Limits, Runner, Step};
use cs_fixtures::*;
use std::time::Instant;

fn empty() -> Json { Json::obj(Vec::<(&str, Json)>::new()) }
fn text_input(s: &str) -> Json { Json::obj(vec![("kind", Json::str("text")), ("text", Json::str(s))]) }
fn body(inner: &str) -> String { format!("async function run(ctx) {{\n{inner}\n}}\n") }
fn fail(c: Code, p: Phase) -> Step { Step::Fail(WireError::new(c, p)) }

/// Canned host replies per op (synthetic, no real effects).
fn canned(op: &str, args: &Json) -> Option<Json> {
    Some(match op {
        "process.translate" => Json::str("spring"),
        "ui.order" => args.clone(),
        "document.toPdf" | "image.transform" => Json::obj(vec![("ref", Json::str("55555555555555555555555555555555"))]),
        "ui.crop" => Json::obj(vec![("height", Json::Int(1)), ("width", Json::Int(2)), ("x", Json::Int(0)), ("y", Json::Int(3))]),
        "ui.ask" => Json::obj(vec![("recipient", Json::str("a@example.invalid"))]),
        "mail.send" => Json::obj(vec![("ref", Json::str("44444444444444444444444444444444"))]),
        "service.fail" => return None,
        _ => return None,
    })
}

/// Drive a run to its end with canned replies; returns the full step trace.
fn drive<B: Backend>(b: B, src: &str, input: &Json, ops: &[&str], run_ms: u64, fail_ops: &[&str]) -> (Vec<Step>, u128) {
    let t = Instant::now();
    let mut r = Runner::new(b, run_ms);
    let mut trace = Vec::new();
    let mut steps = r.start(src, input, &empty(), "windows", ops);
    loop {
        trace.extend(steps.iter().cloned());
        let Some(last) = steps.last().cloned() else { break };
        match last {
            Step::Call { op, args } if steps.len() == 1 => {
                steps = if fail_ops.contains(&op.as_str()) { r.service_failed() } else {
                    match canned(&op, &args) { Some(v) => r.reply(&v), None => r.service_failed() }
                };
            }
            _ => break,
        }
    }
    (trace, t.elapsed().as_micros())
}

fn both(src: &str, input: &Json, ops: &[&str], run_ms: u64) -> (Vec<Step>, Vec<Step>) {
    let (q, _) = drive(QuickJs::new(Limits::default()), src, input, ops, run_ms, &[]);
    let (v, _) = drive(V8::new(Limits::default()), src, input, ops, run_ms, &[]);
    (q, v)
}

fn same(src: &str, input: &Json, ops: &[&str]) -> Vec<Step> {
    let (q, v) = both(src, input, ops, 3000);
    assert_eq!(q, v, "engines differ for:\n{src}");
    q
}

#[test]
fn k5_samples_same_on_both() {
    let dir = design_dir();
    let inputs = [
        text_input("  a  b  "),
        text_input("春天"),
        Json::obj(vec![("kind", Json::str("files")), ("files", Json::Arr(vec![Json::obj(vec![("ref", Json::str("66666666666666666666666666666666"))])]))]),
        text_input("Ab"),
        Json::obj(vec![("kind", Json::str("image")), ("image", Json::obj(vec![("height", Json::Int(4)), ("mime", Json::str("image/png")), ("ref", Json::str("77777777777777777777777777777777")), ("width", Json::Int(2))]))]),
        text_input("周报"),
    ];
    let expect_calls = [0u32, 1, 2, 0, 2, 2];
    for (i, raw) in k5_samples(&dir).iter().enumerate() {
        let p = import_text(raw, &StructuralOnly).unwrap();
        let ops = ops_for(p.permissions());
        let trace = same(&p.body, &inputs[i], &ops);
        let calls = trace.iter().filter(|s| matches!(s, Step::Call { .. })).count() as u32;
        assert_eq!(calls, expect_calls[i], "{}", p.id());
        assert!(matches!(trace.last(), Some(Step::Result(_))), "{}: {trace:?}", p.id());
    }
}

#[test]
fn texts_of_several_sizes() {
    let trim = body("  return { type: \"text\", text: ctx.input.text.trim() };");
    let unit = "中文 English 👩‍💻 混排\n";
    for n in [1024usize, 64 * 1024, 4 << 20] {
        let mut s = String::from("\u{3000}  ");
        while s.len() < n { s.push_str(unit); }
        s.push_str("  \n");
        let out = same(&trim, &text_input(&s), &[]);
        let want = s.trim_matches(|c: char| c.is_whitespace()).to_string();
        assert_eq!(out, vec![Step::Result(Json::obj(vec![("text", Json::str(&want)), ("type", Json::str("text"))]))], "size {n}");
    }
}

#[test]
fn forbidden_intrinsics_are_absent_on_both() {
    for probe in ["eval", "Function", "Date", "Intl", "Proxy", "Reflect", "SharedArrayBuffer", "Atomics", "WebAssembly", "globalThis", "BigInt", "WeakRef", "require", "process", "fetch", "XMLHttpRequest", "WebSocket", "std", "os", "print", "console", "setTimeout", "queueMicrotask", "scriptArgs", "Deno", "Buffer"] {
        let src = body(&format!("  return {{ type: \"text\", text: typeof {probe} }};"));
        let out = same(&src, &text_input(""), &[]);
        assert_eq!(out, vec![Step::Result(Json::obj(vec![("text", Json::str("undefined")), ("type", Json::str("text"))]))], "{probe}");
    }
    for expr in ["Math.random", "\"a\".localeCompare", "(1).toLocaleString", "[].toLocaleString"] {
        let src = body(&format!("  return {{ type: \"text\", text: typeof {expr} }};"));
        assert_eq!(same(&src, &text_input(""), &[]), vec![Step::Result(Json::obj(vec![("text", Json::str("undefined")), ("type", Json::str("text"))]))], "{expr}");
    }
    // Code construction through any function constructor throws on both.
    for ctor in ["(function(){})", "(async function(){})", "(function*(){})", "(async function*(){})"] {
        let src = body(&format!("  const C = {ctor}[\"constr\" + \"uctor\"];\n  return {{ type: \"text\", text: String(C(\"return 1\")) }};"));
        assert_eq!(same(&src, &text_input(""), &[]), vec![fail(Code::ScriptError, Phase::Run)], "{ctor}");
    }
}

#[test]
fn value_transfer_rejections() {
    let cases = [
        ("extra undefined", "return { type: \"text\", text: \"x\", extra: undefined };"),
        ("unpaired surrogate", "return { type: \"text\", text: \"\\uD800\" };"),
        ("accessor", "const o = { type: \"text\" }; Object.defineProperty(o, \"text\", { get() { return \"x\"; }, enumerable: true }); return o;"),
        ("array hole", "return { type: \"panel\", items: [ , { label: \"a\", text: \"b\" }] };"),
        ("cycle", "const o = { type: \"text\", text: \"x\" }; o.self = o; return o;"),
        ("function", "return { type: \"text\", text: () => 1 };"),
        ("float", "return { type: \"text\", text: 1.5 };"),
        ("negative zero", "return { type: \"text\", text: -0 };"),
        ("symbol key", "return { type: \"text\", text: \"x\", [Object.getOwnPropertySymbols(Array.prototype)[0]]: 1 };"),
        ("hidden", "const o = { type: \"text\" }; Object.defineProperty(o, \"text\", { value: \"x\", enumerable: false }); return o;"),
        ("class instance", "class A { constructor() { this.type = \"text\"; this.text = \"x\"; } } return new A();"),
    ];
    for (name, inner) in cases {
        assert_eq!(same(&body(inner), &text_input(""), &[]), vec![fail(Code::ResultInvalid, Phase::Run)], "{name}");
    }
    // V4 "js-values": every rejection it lists is one of the cases above, except a null result,
    // which crosses the wire and is refused by the host at deliver (harness vectors_bind.rs).
    let v = find(&load_vectors(&design_dir()).boundaries, "js-values").clone();
    assert_eq!(v.get("expect").and_then(Json::as_str), Some("RESULT_INVALID"));
    for r in v.get("reject").unwrap().as_arr().unwrap() {
        let r = r.as_str().unwrap();
        assert!(r == "null instead of result" || cases.iter().any(|(n, _)| *n == r), "js-values lists {r} with no engine case");
    }
    // toJSON is never consulted.
    let src = body("return { type: \"text\", text: \"x\", toJSON() { return 1; } };");
    assert_eq!(same(&src, &text_input(""), &[]), vec![fail(Code::ResultInvalid, Phase::Run)]);
    let src = body("Object.prototype.toJSON = function () { return { type: \"text\", text: \"forged\" }; };\nreturn { type: \"text\", text: \"x\" };");
    assert_eq!(same(&src, &text_input(""), &[]), vec![Step::Result(Json::obj(vec![("text", Json::str("x")), ("type", Json::str("text"))]))]);
    // null is transferable; K4 shape is the host's check (RESULT_INVALID at deliver).
    assert_eq!(same(&body("return null;"), &text_input(""), &[]), vec![Step::Result(Json::Null)]);
    // Bad call argument → ARG_INVALID in call phase, no call sent.
    let src = body("await ctx.process.translate({ service: \"translate.demo\", text: undefined, to: \"en\" });\nreturn null;");
    assert_eq!(same(&src, &text_input(""), &["process.translate"]), vec![fail(Code::ArgInvalid, Phase::Call)]);
}

#[test]
fn call_discipline() {
    let ops = ["process.translate"];
    let t = "ctx.process.translate({ service: \"translate.demo\", text: \"a\", to: \"en\" })";
    // Second call before the first settles.
    let out = same(&body(&format!("  {t}; {t};\n  return null;")), &text_input(""), &ops);
    assert!(matches!(out.as_slice(), [Step::Call { .. }, Step::Fail(e)] if *e == WireError::new(Code::ProtocolError, Phase::Call)), "{out:?}");
    // Early return while a call is pending.
    let out = same(&body(&format!("  {t};\n  return null;")), &text_input(""), &ops);
    assert!(matches!(out.as_slice(), [Step::Call { .. }, Step::Fail(e)] if *e == WireError::new(Code::ProtocolError, Phase::Call)), "{out:?}");
    // Sequential awaits are fine.
    let out = same(&body(&format!("  const a = await {t};\n  const b = await {t};\n  return {{ type: \"text\", text: a + b }};")), &text_input(""), &ops);
    assert_eq!(out.iter().filter(|s| matches!(s, Step::Call { .. })).count(), 2);
    assert!(matches!(out.last(), Some(Step::Result(_))));
    // Unknown method is not present.
    let out = same(&body("  return { type: \"text\", text: typeof ctx.mail };"), &text_input(""), &ops);
    assert_eq!(out, vec![Step::Result(Json::obj(vec![("text", Json::str("undefined")), ("type", Json::str("text"))]))]);
}

#[test]
fn service_failure_catchable_or_fails_the_run() {
    let ops = ["process.translate"];
    let t = "ctx.process.translate({ service: \"translate.demo\", text: \"a\", to: \"en\" })";
    for b in [true, false] {
        let caught = body(&format!("  try {{ await {t}; }} catch (e) {{ return {{ type: \"text\", text: e.code }}; }}\n  return null;"));
        let uncaught = body(&format!("  await {t};\n  return null;"));
        let src = if b { caught } else { uncaught };
        let (q, _) = drive(QuickJs::new(Limits::default()), &src, &text_input(""), &ops, 2000, &["process.translate"]);
        let (v, _) = drive(V8::new(Limits::default()), &src, &text_input(""), &ops, 2000, &["process.translate"]);
        assert_eq!(q, v);
        let last = q.last().unwrap().clone();
        if b { assert_eq!(last, Step::Result(Json::obj(vec![("text", Json::str("SERVICE_FAILED")), ("type", Json::str("text"))]))); }
        else { assert_eq!(last, fail(Code::ServiceFailed, Phase::Call)); }
    }
}

#[test]
fn long_loop_is_interrupted_on_time() {
    let src = body("  while (true) {}");
    for (name, out, us) in [
        { let (o, t) = drive(QuickJs::new(Limits::default()), &src, &text_input(""), &[], 300, &[]); ("quickjs", o, t) },
        { let (o, t) = drive(V8::new(Limits::default()), &src, &text_input(""), &[], 300, &[]); ("v8", o, t) },
    ] {
        assert_eq!(out, vec![Step::Interrupted], "{name}");
        assert!(us >= 300_000 && us < 1_500_000, "{name} interrupted after {us} µs");
    }
}

#[test]
fn never_settling_await_is_idle() {
    assert_eq!(same(&body("  await new Promise(() => {});\n  return null;"), &text_input(""), &[]), vec![Step::Idle]);
}

#[test]
fn deep_recursion() {
    // Uncaught: both SCRIPT_ERROR.
    let src = body("  function f(n) { return f(n + 1) + 1; }\n  return { type: \"text\", text: String(f(0)) };");
    assert_eq!(same(&src, &text_input(""), &[]), vec![fail(Code::ScriptError, Phase::Run)]);
    // Caught: record the error type each engine raises (divergence check).
    let src = body("  function f(n) { return f(n + 1) + 1; }\n  try { f(0); } catch (e) { return { type: \"text\", text: e instanceof RangeError ? \"RangeError\" : e.name }; }\n  return null;");
    let (q, v) = both(&src, &text_input(""), &[], 3000);
    let name = |s: &[Step]| match s { [Step::Result(j)] => j.get("text").and_then(Json::as_str).unwrap().to_string(), _ => format!("{s:?}") };
    eprintln!("E06 deep recursion caught: quickjs={} v8={}", name(&q), name(&v));
    assert_eq!(name(&v), "RangeError");
    assert!(name(&q) == "RangeError" || name(&q) == "InternalError");
}

#[test]
fn oversize_result_is_limit_exceeded() {
    let src = body("  let s = \"x\"; while (s.length < 17 * 1024 * 1024) s = s + s;\n  return { type: \"text\", text: s };");
    let (q, v) = both(&src, &text_input(""), &[], 5000);
    let lim = vec![fail(Code::LimitExceeded, Phase::Run)];
    // Either the transfer cap or the heap cap stops it; never a result.
    for (n, o) in [("quickjs", &q), ("v8", &v)] {
        assert!(*o == lim || *o == vec![Step::HeapLimit], "{n}: {o:?}");
    }
    eprintln!("E06 oversize result: quickjs={q:?} v8={v:?}");
}

#[test]
fn heap_exhaustion_does_not_kill_the_host() {
    let src = body("  const a = []; while (true) a.push({ k: \"x\".repeat(64) + a.length });");
    let small = Limits { heap_bytes: 32 << 20, stack_bytes: 1 << 20 };
    let (q, _) = drive(QuickJs::new(small), &src, &text_input(""), &[], 20_000, &[]);
    let (v, _) = drive(V8::new(small), &src, &text_input(""), &[], 20_000, &[]);
    eprintln!("E06 heap exhaustion: quickjs={q:?} v8={v:?}");
    // G-13-1 resolved by Q4 evidence: both engines observe the heap cap themselves (QuickJS: a
    // refused allocation in the capped allocator; V8: the near-heap-limit callback) and stop
    // the run, so both report HeapLimit, which J sends as LIMIT_EXCEEDED in the run phase.
    assert_eq!(q, vec![Step::HeapLimit]);
    assert_eq!(v, vec![Step::HeapLimit]);
    // Catching QuickJS's out-of-memory error does not turn the cap into a normal result.
    let caught = body("  try { const a = []; while (true) a.push(\"x\".repeat(64) + a.length); } catch (e) { return { type: \"text\", text: \"caught\" }; }");
    let (q, _) = drive(QuickJs::new(small), &caught, &text_input(""), &[], 20_000, &[]);
    let (v, _) = drive(V8::new(small), &caught, &text_input(""), &[], 20_000, &[]);
    assert_eq!((q, v), (vec![Step::HeapLimit], vec![Step::HeapLimit]));
    // The host can still create and use a fresh engine afterwards.
    assert_eq!(same(&body("return null;"), &text_input(""), &[]), vec![Step::Result(Json::Null)]);
}

#[test]
fn ctx_is_read_only() {
    let src = body("  ctx.input.text = \"changed\";\n  return null;");
    assert_eq!(same(&src, &text_input("a"), &[]), vec![fail(Code::ScriptError, Phase::Run)]);
    let src = body("  return { type: \"text\", text: ctx.platform + \":\" + Object.isFrozen(ctx) + Object.isFrozen(ctx.input) };");
    assert_eq!(same(&src, &text_input("a"), &[]), vec![Step::Result(Json::obj(vec![("text", Json::str("windows:truetrue")), ("type", Json::str("text"))]))]);
}

/// Timing and memory evidence (written when CS_EVIDENCE_DIR is set).
#[test]
fn evidence_timing_and_memory() {
    let trim = body("  return { type: \"text\", text: ctx.input.text.trim() };");
    let mut rows = Vec::new();
    for n in [1024usize, 64 * 1024, 1 << 20, 4 << 20] {
        let s = "中文 English 👩‍💻\n".repeat(n / 24 + 1);
        for engine in ["quickjs", "v8"] {
            let mut ms = Vec::new();
            for _ in 0..5 {
                let t = Instant::now();
                let out = if engine == "quickjs" { drive(QuickJs::new(Limits::default()), &trim, &text_input(&s), &[], 10_000, &[]).0 }
                    else { drive(V8::new(Limits::default()), &trim, &text_input(&s), &[], 10_000, &[]).0 };
                assert!(matches!(out.as_slice(), [Step::Result(_)]));
                ms.push(t.elapsed().as_micros());
            }
            ms.sort();
            rows.push(Json::obj(vec![("engine", Json::str(engine)), ("inputBytes", Json::Int(s.len() as i64)),
                ("medianMicros", Json::Int(ms[2] as i64)), ("maxMicros", Json::Int(ms[4] as i64))]));
        }
    }
    let mut qe = QuickJs::new(Limits::default());
    let _ = qe.boot(&trim, &json::encode_jcs(&text_input("a")), "{}", "windows", "[]", Instant::now() + std::time::Duration::from_secs(1));
    let mut ve = V8::new(Limits::default());
    let _ = ve.boot(&trim, &json::encode_jcs(&text_input("a")), "{}", "windows", "[]", Instant::now() + std::time::Duration::from_secs(1));
    let mem = Json::obj(vec![("quickjsMemoryUsedAfterBoot", Json::Int(qe.memory_used())), ("v8UsedHeapAfterBoot", Json::Int(ve.heap_used() as i64))]);
    let doc = Json::obj(vec![("case", Json::str("E06 local.trim timing")), ("runs", Json::Int(5)), ("rows", Json::Arr(rows)), ("memory", mem)]);
    eprintln!("{}", json::encode_jcs(&doc));
    if let Some(d) = std::env::var_os("CS_EVIDENCE_DIR") {
        std::fs::write(std::path::Path::new(&d).join("13-e06-timing.json"), json::encode_jcs(&doc) + "\n").unwrap();
    }
}
