//! Phase 2 D2: one external meaning for engine failures (16-protocol Q4). An engine that breaks
//! without evidence is not guessed as LIMIT_EXCEEDED: J's side is gone, the host sees EOF
//! between frames and records DISCONNECTED, unless an earlier terminal is already locked.
//! The crashing backend is a test double wrapped around the real QuickJS engine.
use cs_engine::{quickjs::QuickJs, Backend, Canceller, Limits, Outcome as EOut};
use cs_fixtures::*;
use cs_harness::*;
use std::path::PathBuf;
use std::time::Instant;

fn trim_package() -> String {
    k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"local.trim\"")).expect("local.trim sample")
}
fn fresh(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-q4-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Test double: the real engine, except call number `at` (0 = boot) breaks outside the script.
struct Crashing { inner: QuickJs, at: usize, calls: usize }
impl Crashing { fn new(at: usize) -> Self { Crashing { inner: QuickJs::new(Limits::default()), at, calls: 0 } } }
impl Backend for Crashing {
    fn name(&self) -> &'static str { "crashing-double" }
    fn canceller(&self) -> Canceller { self.inner.canceller() }
    fn boot(&mut self, b: &str, i: &str, s: &str, p: &str, o: &str, d: Instant) -> EOut {
        self.calls += 1;
        if self.calls - 1 == self.at { return EOut::Broken("simulated crash".into()); }
        self.inner.boot(b, i, s, p, o, d)
    }
    fn settle(&mut self, k: &str, t: &str, d: Instant) -> EOut {
        self.calls += 1;
        if self.calls - 1 == self.at { return EOut::Broken("simulated crash".into()); }
        self.inner.settle(k, t, d)
    }
}

fn run(case: &Case, at: usize) -> cs_harness::Outcome {
    let d = fresh(&format!("{}-{at}", case.name));
    let o = run_case(&mut Live::new(Crashing::new(at), &d, case), &trim_package(), case);
    let _ = std::fs::remove_dir_all(&d);
    o
}

#[test]
fn a_crash_at_boot_is_a_lost_connection_not_a_memory_error() {
    let o = run(&Case::new("crash-boot", "  a  b  "), 0);
    let e = o.error.clone().expect("an error terminal");
    assert_eq!(e.code.as_str(), "DISCONNECTED", "{o:?}");
    assert_ne!(e.code.as_str(), "LIMIT_EXCEEDED");
    assert!(!o.clean_eof);
    assert_eq!(o.delivery, "none", "nothing is written after a lost connection");
    assert_eq!(o.clipboard.text.as_str(), "old", "the clipboard is untouched");
}

#[test]
fn the_next_run_after_a_crash_is_clean() {
    let _ = run(&Case::new("crash-then", "  a  "), 0);
    let o = on_engines(&trim_package(), &Case::new("after-crash", "  a  "), "q4");
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "copied"));
    assert!(o.clean_eof);
}

#[test]
fn a_crash_after_cancel_keeps_the_earlier_terminal() {
    let mut c = Case::new("crash-after-cancel", "  a  b  ");
    c.during = During::Cancel;
    let base = on_engines(&trim_package(), &c, "q4");
    let base_code = base.error.as_ref().map(|e| e.code.as_str().to_string());
    // Crash at every later engine call: whatever was locked first stays.
    for at in 1..4 {
        let o = run(&c, at);
        let code = o.error.as_ref().map(|e| e.code.as_str().to_string());
        assert_ne!(code.as_deref(), Some("LIMIT_EXCEEDED"), "at {at}: {o:?}");
        if base_code.as_deref() == Some("CANCELLED") {
            assert_eq!(code.as_deref(), Some("CANCELLED"), "at {at}: the earlier terminal stays");
        }
        assert_eq!(o.clipboard.text.as_str(), "old", "at {at}: nothing written");
        eprintln!("crash at {at}: base {base_code:?} -> {code:?}, end {}", o.end);
    }
}

/// F-01 (independent review): J checks an argument before it sends a call (Q1 "JS 送出前")
/// and reports `fail {ARG_INVALID | LIMIT_EXCEEDED, call}` itself. The host must keep the
/// phase J reported: the finish it sends is `{code, call}` (a legal Q4 pair), never `{code,
/// run}`, which J would refuse and close on. Nothing is called, converted or written.
fn bad_arg_package(arg_setup: &str) -> String {
    let m = r#"{"id":"example.badarg","name":"参数自查","description":"向宿主传一个无效参数","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["files"],"output":"saveFile","permissions":[{"op":"ui"},{"op":"document.toPdf"}],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{arg_setup}\n  const f = await ctx.ui.order(bad);\n  const file = await ctx.document.toPdf({{ files: f }});\n  return {{ type: \"file\", file, suggestedName: \"x.pdf\" }};\n}}\n")
}

#[test]
fn an_argument_j_refuses_keeps_the_call_phase_end_to_end() {
    let cases = [
        ("accessor", "  const bad = []; Object.defineProperty(bad, \"length\", { value: 0, writable: true }); Object.defineProperty(bad, \"0\", { get() { return ctx.input.files[0]; }, enumerable: true, configurable: true });", "ARG_INVALID"),
        ("function", "  const bad = [function () { return 1; }];", "ARG_INVALID"),
        ("cyclic", "  const bad = []; bad.push(bad);", "ARG_INVALID"),
        ("oversized", "  const bad = [\"x\".repeat(16777216)];", "LIMIT_EXCEEDED"),
    ];
    for (id, setup, code) in cases {
        let o = on_engines(&bad_arg_package(setup), &Case::files(&format!("badarg-{id}"), vec![CaseFile { name: "one.png".into(), mime: "image/png".into(), bytes: b"png-bytes-of-A".to_vec(), pages: Some(1), actual: 1 }]), "q4");
        let fails: Vec<&FrameRec> = o.frames.iter().filter(|f| f.from == 'J' && f.body.contains("\"kind\":\"fail\"")).collect();
        assert_eq!(fails.len(), 1, "{id}: J reports the refusal itself: {:?}", o.frames);
        assert!(fails[0].body.contains(&format!("\"code\":\"{code}\"")) && fails[0].body.contains("\"phase\":\"call\""), "{id}: {}", fails[0].body);
        let finish = o.frames.iter().find(|f| f.from == 'H' && f.body.contains("\"kind\":\"finish\"")).unwrap_or_else(|| panic!("{id}: H finishes"));
        assert!(finish.body.contains(&format!("\"code\":\"{code}\"")) && finish.body.contains("\"phase\":\"call\""), "{id}: finish keeps J's phase: {}", finish.body);
        let e = o.error.expect("an error end");
        assert_eq!((e.code.as_str(), e.phase.as_str(), o.delivery, o.saved.len()), (code, "call", "none", 0), "{id}");
        assert!(!o.frames.iter().any(|f| f.from == 'J' && f.body.contains("\"kind\":\"call\"")), "{id}: no call left J");
        assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (17, "old"), "{id}");
    }
}
