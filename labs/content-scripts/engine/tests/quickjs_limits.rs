//! D2: the default engine on its own (no V8 in the build). Heap cap, host cancel, deadline,
//! and what the next run looks like after each of them.
#![cfg(feature = "quickjs")]
use cs_contract::json::Json;
use cs_engine::{quickjs::QuickJs, Backend, Limits, Runner, Step};
use std::time::{Duration, Instant};

fn body(inner: &str) -> String { format!("async function run(ctx) {{\n{inner}\n}}\n") }
fn input(s: &str) -> Json { Json::obj(vec![("kind", Json::str("text")), ("text", Json::str(s))]) }
fn empty() -> Json { Json::obj(Vec::<(&str, Json)>::new()) }
const SMALL: Limits = Limits { heap_bytes: 16 << 20, stack_bytes: 1 << 20 };
const TRIM: &str = "  return { type: \"text\", text: ctx.input.text.trim() };";

fn run(e: QuickJs, src: &str, ms: u64) -> Vec<Step> { Runner::new(e, ms).start(src, &input(" a "), &empty(), "windows", &[]) }
fn trimmed() -> Vec<Step> { vec![Step::Result(Json::obj(vec![("text", Json::str("a")), ("type", Json::str("text"))]))] }

#[test]
fn heap_cap_is_limit_evidence_even_when_caught() {
    let grow = body("  const a = []; while (true) a.push(\"x\".repeat(64) + a.length);");
    assert_eq!(run(QuickJs::new(SMALL), &grow, 20_000), vec![Step::HeapLimit]);
    let caught = body("  try { const a = []; while (true) a.push(\"x\".repeat(64) + a.length); } catch (e) { return { type: \"text\", text: String(e) }; }");
    assert_eq!(run(QuickJs::new(SMALL), &caught, 20_000), vec![Step::HeapLimit]);
    // One huge request is refused at once; that is also the cap.
    let huge = body("  const b = \"x\".repeat(64 * 1024 * 1024); return { type: \"text\", text: String(b.length) };");
    assert_eq!(run(QuickJs::new(SMALL), &huge, 20_000), vec![Step::HeapLimit]);
}

#[test]
fn ordinary_errors_are_not_called_memory_errors() {
    // A thrown error, deep recursion and a forged "out of memory" message stay SCRIPT_ERROR:
    // only the allocator's refusal counts as the heap cap.
    for src in [
        body("  throw new Error(\"boom\");"),
        body("  function f(n) { return f(n + 1) + 1; }\n  return { type: \"text\", text: String(f(0)) };"),
        body("  throw new InternalError(\"out of memory\");"),
    ] {
        let s = run(QuickJs::new(SMALL), &src, 5_000);
        assert!(matches!(s.as_slice(), [Step::Fail(e)] if e.code == cs_contract::errors::Code::ScriptError), "{src}: {s:?}");
    }
}

#[test]
fn next_run_after_cap_deadline_or_cancel_is_clean() {
    let grow = body("  const a = []; while (true) a.push(\"x\".repeat(64) + a.length);");
    let spin = body("  while (true) {}");
    assert_eq!(run(QuickJs::new(SMALL), &grow, 20_000), vec![Step::HeapLimit]);
    assert_eq!(run(QuickJs::new(SMALL), &body(TRIM), 2_000), trimmed());
    assert_eq!(run(QuickJs::new(SMALL), &spin, 50), vec![Step::Interrupted]);
    assert_eq!(run(QuickJs::new(SMALL), &body(TRIM), 2_000), trimmed());
    let e = QuickJs::new(SMALL);
    e.canceller().cancel();
    assert_eq!(run(e, &spin, 60_000), vec![Step::Interrupted]);
    assert_eq!(run(QuickJs::new(SMALL), &body(TRIM), 2_000), trimmed());
}

/// Review F-15 (P3-06): split into a deterministic default test and a wall-clock measure.
/// The default test only needs the cancel to stop a script that would otherwise spin for
/// the whole 60 s budget; its 30 s ceiling exists to fail instead of hanging.
fn cancel_lag() -> Duration {
    let e = QuickJs::new(SMALL);
    let c = e.canceller();
    let t = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(100)); let at = Instant::now(); c.cancel(); at });
    let s = run(e, &body("  while (true) {}"), 60_000);
    let done = Instant::now();
    let fired = t.join().unwrap();
    assert_eq!(s, vec![Step::Interrupted]);
    done.duration_since(fired)
}

#[test]
fn host_cancel_from_another_thread_stops_a_busy_script() {
    let lag = cancel_lag();
    eprintln!("D2 cancel lag: {lag:?}");
    assert!(lag < Duration::from_secs(30), "cancel took {lag:?}");
}

/// Wall-clock measure, run on purpose (`--ignored`) on a quiet machine: D2 asks for the
/// cancel to land within 250 ms. Not part of the default suite because a loaded CI machine
/// can miss a wall-clock bound without any defect.
#[test]
#[ignore = "wall clock: run with --ignored on a quiet machine"]
fn wall_clock_host_cancel_lands_within_250_ms() {
    let lag = cancel_lag();
    eprintln!("D2 cancel lag: {lag:?}");
    assert!(lag < Duration::from_millis(250), "cancel took {lag:?}");
}

#[test]
fn a_hundred_engines_in_a_row_release_their_memory() {
    // Each run gets a fresh engine; dropping it returns everything to the allocator, so the
    // engine-reported heap of a fresh engine is the same before and after.
    let before = QuickJs::new(SMALL).memory_used();
    for _ in 0..100 { assert_eq!(run(QuickJs::new(SMALL), &body(TRIM), 2_000), trimmed()); }
    let grow = body("  const a = []; while (true) a.push(\"x\".repeat(64) + a.length);");
    for _ in 0..5 { assert_eq!(run(QuickJs::new(SMALL), &grow, 20_000), vec![Step::HeapLimit]); }
    assert_eq!(QuickJs::new(SMALL).memory_used(), before);
}

/// Review F-02: J's interrupt is a backstop on the script's own running time. Time spent
/// outside the engine, waiting for a reply (a user answering ui.ask can take up to 120 s,
/// Q2/C5), does not count; the host ledger, which pauses runMs only for user waits and keeps
/// counting non-user IO, stays the authority on TIMEOUT.
#[test]
fn time_waiting_for_a_reply_does_not_count_against_the_script() {
    let ask = body("  const a = await ctx.ui.ask({ title: \"t\", fields: [] });\n  let n = 0; for (let i = 0; i < 200000; i++) n += i;\n  return { type: \"text\", text: String(n > 0) };");
    let mut r = Runner::new(QuickJs::new(Limits::default()), 300);
    let s = r.start(&ask, &input(" a "), &empty(), "windows", &["ui.ask"]);
    assert!(matches!(s.as_slice(), [Step::Call { op, .. }] if op == "ui.ask"), "{s:?}");
    std::thread::sleep(std::time::Duration::from_millis(450)); // longer than runMs
    let s = r.reply(&Json::obj(Vec::<(&str, Json)>::new()));
    assert_eq!(s, vec![Step::Result(Json::obj(vec![("text", Json::str("true")), ("type", Json::str("text"))]))]);
    // The script's own time still counts across calls: a loop after the reply is interrupted.
    let spin = body("  await ctx.ui.ask({ title: \"t\", fields: [] });\n  while (true) {}");
    let mut r = Runner::new(QuickJs::new(Limits::default()), 300);
    let _ = r.start(&spin, &input(" a "), &empty(), "windows", &["ui.ask"]);
    std::thread::sleep(std::time::Duration::from_millis(450));
    let t = std::time::Instant::now();
    assert_eq!(r.reply(&Json::obj(Vec::<(&str, Json)>::new())), vec![Step::Interrupted]);
    assert!(t.elapsed() >= std::time::Duration::from_millis(200), "the remaining budget was honoured: {:?}", t.elapsed());
}
