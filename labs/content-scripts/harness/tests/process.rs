//! P3-02: local.trim with the executor J in its own process (cs-executor), one child per run.
//! The host keeps input, permissions, budget, actions and the final verdict; J only runs the
//! approved task. Every test here goes through a real child process; a spawn failure is
//! reported as such and never replaced by the in-process path.
//!
//! With $CS_P3_TRACE_DIR set, each run writes p302-<case>.json: host and child pids, the
//! boundary events, frame kinds/sizes/digests, the child's diagnostics and the summary.
use cs_contract::json::{encode_jcs as encode, parse, Json, ParseOptions};
use cs_engine::{quickjs::QuickJs, Limits};
use cs_fixtures::*;
use cs_harness::*;
use std::path::{Path, PathBuf};

fn exe() -> PathBuf { PathBuf::from(env!("CARGO_BIN_EXE_cs-executor")) }
fn trim() -> String { k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"local.trim\"")).expect("local.trim sample") }
fn askecho() -> String { std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/text/packages/example.askecho.vps")).unwrap() }
fn looping() -> String {
    let m = r#"{"id":"example.loop","name":"不返回","description":"一直循环，用于时限","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  for (;;) {{}}\n}}\n")
}
fn fresh(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p302-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Ran { o: Outcome, ev: Json, diag: Vec<String>, trace: Vec<String> }

fn kind(f: &FrameRec) -> String { parse(&f.body, &ParseOptions::WIRE).ok().and_then(|v| v.get("kind").and_then(Json::as_str).map(String::from)).unwrap_or_else(|| "?".into()) }

fn in_child(pkg: &str, case: &Case, fault: Option<&str>, exe_path: &Path) -> Ran {
    let d = fresh(&format!("c-{}", case.name));
    let mut live = Live::with_exec(Child::spawn(exe_path, RUN_ID, BUILD, fault), &d, case);
    let o = run_case(&mut live, pkg, case);
    let ev = live.exec.evidence();
    let diag = live.exec.diagnostics();
    let trace: Vec<String> = live.exec.trace.iter().map(|t| format!("+{}ms {}", t.at_ms, t.what)).collect();
    drop(live);
    let _ = std::fs::remove_dir_all(&d);
    let r = Ran { o, ev, diag, trace };
    if let Some(dir) = std::env::var_os("CS_P3_TRACE_DIR") {
        let j = Json::obj(vec![
            ("case", Json::str(&case.name)), ("fault", fault.map(Json::str).unwrap_or(Json::Null)), ("boundary", r.ev.clone()),
            ("events", Json::Arr(r.trace.iter().map(|s| Json::str(s)).collect())),
            ("frames", Json::Arr(r.o.frames.iter().map(|f| Json::obj(vec![("from", Json::str(f.from.to_string())), ("kind", Json::str(kind(f))), ("sha256", Json::str(&f.sha256))])).collect())),
            ("childDiagnostics", Json::Arr(r.diag.iter().map(|s| Json::str(s)).collect())),
            ("summary", r.o.summary()), ("lateBytes", Json::Int(r.o.late_bytes_discarded as i64)), ("cleanEof", Json::Bool(r.o.clean_eof)),
        ]);
        std::fs::write(Path::new(&dir).join(format!("p302-{}.json", case.name)), encode(&j) + "\n").unwrap();
    }
    r
}
fn child(pkg: &str, case: &Case, fault: Option<&str>) -> Ran { in_child(pkg, case, fault, &exe()) }
fn inproc(pkg: &str, case: &Case) -> Outcome {
    let d = fresh(&format!("i-{}", case.name));
    let o = run_case(&mut Live::new(QuickJs::new(Limits::default()), &d, case), pkg, case);
    let _ = std::fs::remove_dir_all(&d);
    o
}
fn shas(o: &Outcome) -> Vec<String> { o.frames.iter().map(|f| format!("{}{}", f.from, f.sha256)).collect() }
fn pid(ev: &Json, k: &str) -> i64 { ev.get(k).and_then(Json::as_int).unwrap_or(-1) }

/// Old path (J in the test process) and new path (J as a child) give the same public result,
/// the same frames byte for byte, the same action counts and the same terminal state.
fn same_as_in_process(pkg: &str, case: &Case) -> Ran {
    let old = inproc(pkg, case);
    let new = child(pkg, case, None);
    assert_eq!(encode(&new.o.summary()), encode(&old.summary()), "{}: summary differs across the boundary", case.name);
    assert_eq!(shas(&new.o), shas(&old), "{}: frames differ across the boundary", case.name);
    assert_eq!((new.o.late_bytes_discarded, new.o.clean_eof), (old.late_bytes_discarded, old.clean_eof), "{}", case.name);
    assert_eq!((new.o.clipboard.epoch, new.o.clipboard.text.as_str()), (old.clipboard.epoch, old.clipboard.text.as_str()), "{}", case.name);
    // A real process boundary: two different pids, the child reaped with its own status.
    let (h, c) = (pid(&new.ev, "hostPid"), pid(&new.ev, "childPid"));
    assert!(h > 0 && c > 0 && h != c, "{}: {:?}", case.name, new.ev);
    assert_eq!(h as u32, std::process::id());
    assert_eq!(new.ev.get("mode").and_then(Json::as_str), Some("childProcess"));
    new
}

/// No input text, settings or result ever reaches the child's diagnostics.
fn no_content(r: &Ran, secrets: &[&str]) {
    for line in &r.diag { for s in secrets { assert!(!line.contains(s), "diagnostics leak content: {line}"); } }
}

#[test]
fn trim_basic_runs_in_a_child_process() {
    let c = Case::new("trim-basic", "  a  b  ");
    let r = same_as_in_process(&trim(), &c);
    assert_eq!((r.o.end.as_str(), r.o.delivery), ("OK", "copied"));
    assert_eq!(r.o.counts_json(), parse("[1,1,1,0,0,0,1]", &ParseOptions::WIRE).unwrap());
    assert_eq!((r.o.clipboard.epoch, r.o.clipboard.text.as_str()), (18, "a  b"));
    assert!(r.o.clean_eof);
    assert_eq!(r.ev.get("exit").and_then(Json::as_int), Some(0), "{:?}", r.ev);
    let kinds: Vec<String> = r.o.frames.iter().map(|f| format!("{}:{}", f.from, kind(f))).collect();
    assert_eq!(kinds, ["H:hello", "J:ready", "H:start", "J:result", "H:finish"]);
    assert!(r.diag.iter().any(|l| l.contains("engine=quickjs-ng")), "{:?}", r.diag);
    no_content(&r, &["a  b"]);
}

#[test]
fn v3_local_trim_cases_match_across_the_boundary() {
    let mut cases = vec![Case::new("chinese-whitespace", "\u{3000}中文 English\u{3000}"), Case::new("empty-result", "   "), Case::new("large", &format!(" {} ", "中文 English 👩‍💻\n".repeat(2_000)))];
    let mut t = Case::new("temporary", "  t  "); t.source = Source::UseOnce; cases.push(t);
    let mut s = Case::new("second-copy", "  a  "); s.during = During::UserCopy("B".into()); cases.push(s);
    let mut p = Case::new("pause-after", "  a  "); p.during = During::Revoke; cases.push(p);
    for c in &cases { let _ = same_as_in_process(&trim(), c); }
}

#[test]
fn cancel_with_the_result_in_flight_discards_it_and_delivers_nothing() {
    // The result frame was already written by the child when the user cancelled: it arrives
    // after the terminal is locked, is discarded, and is never delivered (no second delivery).
    let mut c = Case::new("cancel-in-flight", "  a  b  ");
    c.during = During::Cancel;
    let r = same_as_in_process(&trim(), &c);
    assert_eq!((r.o.end.as_str(), r.o.delivery), ("CANCELLED", "none"));
    assert!(r.o.late_bytes_discarded > 0, "the in-flight result is counted as late");
    assert_eq!(r.o.clipboard.text.as_str(), "old");
    assert_eq!(r.ev.get("exit").and_then(Json::as_int), Some(0));
}

#[test]
fn cancel_while_waiting_for_the_host_settles_once_and_the_child_exits() {
    let mut c = Case::new("ask-cancel", "x");
    c.answers = vec![Answer::Cancel];
    let r = same_as_in_process(&askecho(), &c);
    assert_eq!(r.o.end, "CANCELLED");
    assert_eq!(r.o.late_bytes_discarded, 0, "J was waiting for a reply: nothing in flight");
    assert!(r.o.clean_eof);
    assert_eq!(r.ev.get("exit").and_then(Json::as_int), Some(0));
    let kinds: Vec<String> = r.o.frames.iter().map(|f| format!("{}:{}", f.from, kind(f))).collect();
    assert_eq!(kinds, ["H:hello", "J:ready", "H:start", "J:call", "H:finish"]);
}

#[test]
fn ask_and_answer_cross_the_boundary() {
    let mut c = Case::new("ask-answer", "x");
    c.answers = vec![Answer::Submit(parse(r#"{"prefix":"p","tone":"正式","keepLines":false}"#, &ParseOptions::WIRE).unwrap())];
    c.accept_panel = true;
    let r = same_as_in_process(&askecho(), &c);
    assert_eq!(r.o.end, "OK");
}

#[test]
fn a_spawn_failure_is_reported_and_never_falls_back() {
    let c = Case::new("spawn-failure", "  a  ");
    let r = in_child(&trim(), &c, None, Path::new("/nonexistent/cs-executor"));
    assert_eq!(r.o.error.map(|e| (e.code.as_str(), e.phase.as_str())), Some(("DISCONNECTED", "prepare")), "{:?}", r.o.stages);
    assert!(r.ev.get("spawnError").and_then(Json::as_str).is_some());
    assert_eq!(r.o.counts[1], Some(0), "never started");
    assert_eq!(r.o.counts[2], Some(0), "zero commits (Q2)");
    assert_eq!(r.o.clipboard.text.as_str(), "old");
    assert!(r.o.frames.iter().all(|f| f.from == 'H'), "no J frame came from anywhere: no in-process fallback");
    // The next normal task succeeds.
    let ok = child(&trim(), &Case::new("after-spawn-failure", "  a  "), None);
    assert_eq!(ok.o.end, "OK");
}

#[test]
fn exit_before_ready_is_a_failed_start_with_zero_commits() {
    let r = child(&trim(), &Case::new("exit-before-ready", "  a  "), Some("exit-before-ready"));
    assert_eq!(r.o.error.map(|e| (e.code.as_str(), e.phase.as_str())), Some(("DISCONNECTED", "prepare")));
    assert_eq!((r.o.counts[1], r.o.counts[2]), (Some(0), Some(0)));
    assert_eq!(r.ev.get("exit").and_then(Json::as_int), Some(cs_executor::exit::FAULT as i64));
    assert!(!r.o.clean_eof);
}

#[test]
fn no_ready_within_the_handshake_window_is_timeout_without_start() {
    let r = child(&trim(), &Case::new("hang-at-hello", "  a  "), Some("hang-at-hello"));
    assert_eq!(r.o.error.map(|e| (e.code.as_str(), e.phase.as_str())), Some(("TIMEOUT", "prepare")));
    assert_eq!((r.o.counts[1], r.o.counts[2]), (Some(0), Some(0)));
    assert!(r.trace.iter().any(|t| t.contains("silent for 5000ms")), "{:?}", r.trace);
    assert!(r.ev.get("exit").and_then(Json::as_int).is_some(), "reaped: {:?}", r.ev);
}

#[test]
fn an_executor_that_dies_while_running_is_a_lost_connection() {
    let c = Case::new("exit-after-start", "  a  b  ");
    let r = child(&trim(), &c, Some("exit-after-start"));
    assert_eq!(r.o.error.map(|e| e.code.as_str()), Some("DISCONNECTED"));
    assert_ne!(r.o.error.map(|e| e.code.as_str()), Some("LIMIT_EXCEEDED"), "Q4: never guessed as a limit");
    assert_eq!(r.o.counts[1], Some(1), "started once");
    assert_eq!(r.o.counts[2], Some(1), "the original was saved before start");
    assert_eq!(r.o.delivery, "none");
    assert_eq!(r.o.clipboard.text.as_str(), "old", "nothing delivered");
    assert!(!r.o.clean_eof);
    assert_eq!(r.ev.get("exit").and_then(Json::as_int), Some(cs_executor::exit::FAULT as i64));
    // The next normal task succeeds.
    assert_eq!(child(&trim(), &Case::new("after-exit", "  a  "), None).o.end, "OK");
}

#[test]
fn an_executor_that_dies_while_waiting_for_the_host_is_a_lost_connection() {
    let mut c = Case::new("exit-after-call", "x");
    c.answers = vec![Answer::Submit(parse(r#"{"tone":"自然"}"#, &ParseOptions::WIRE).unwrap())];
    c.accept_panel = true;
    let r = child(&askecho(), &c, Some("exit-after-first-frame"));
    assert_eq!(r.o.error.map(|e| e.code.as_str()), Some("DISCONNECTED"), "{:?}", r.o.stages);
    assert_eq!(r.o.delivery, "none");
}

#[test]
fn bytes_that_are_not_a_frame_are_a_protocol_error() {
    let r = child(&trim(), &Case::new("garbage-after-start", "  a  "), Some("garbage-after-start"));
    assert_eq!(r.o.error.map(|e| e.code.as_str()), Some("PROTOCOL_ERROR"));
    assert_eq!(r.o.delivery, "none");
    assert_eq!(r.o.clipboard.text.as_str(), "old");
}

#[test]
fn no_response_after_start_is_timeout_and_the_child_is_reaped() {
    let mut c = Case::new("hang-after-start", "  a  ");
    c.run_ms = 300;
    let r = child(&trim(), &c, Some("hang-after-start"));
    assert_eq!(r.o.error.map(|e| e.code.as_str()), Some("TIMEOUT"), "{:?}", r.o.stages);
    assert_eq!(r.o.delivery, "none");
    assert_eq!(r.ev.get("exit").and_then(Json::as_int), Some(0), "J leaves on finish: {:?}", r.ev);
}

#[test]
fn a_script_that_never_returns_hits_the_deadline_in_the_child() {
    let mut c = Case::new("loop-timeout", "  a  ");
    c.run_ms = 300;
    let r = same_as_in_process(&looping(), &c);
    assert_eq!(r.o.error.map(|e| e.code.as_str()), Some("TIMEOUT"));
    assert!(r.diag.iter().any(|l| l.contains("engine interrupted")), "{:?}", r.diag);
    assert_eq!(r.ev.get("exit").and_then(Json::as_int), Some(0));
}

#[test]
fn f10_host_refuses_an_unsupported_sdk_before_anything_starts() {
    let pkg = trim().replace(r#""sdk":"1.0""#, r#""sdk":"2.0""#);
    let r = child(&pkg, &Case::new("sdk-host", "  a  "), None);
    assert_eq!(r.o.error.map(|e| (e.code.as_str(), e.phase.as_str())), Some(("SDK_UNSUPPORTED", "prepare")));
    assert_eq!((r.o.counts[1], r.o.counts[2]), (Some(0), Some(0)));
    assert!(r.o.frames.is_empty(), "no handshake, no start");
}

/// The J backstop: even if a start names an unsupported SDK, J refuses and closes; no JS runs.
#[test]
fn f10_executor_backstop_refuses_start_with_unsupported_sdk() {
    use cs_contract::package::{import_text, StructuralOnly};
    use cs_wire::session::{Host, HostEvent};
    let pkg = import_text(&trim().replace(r#""sdk":"1.0""#, r#""sdk":"2.0""#), &StructuralOnly).unwrap();
    let mut x = Child::spawn(&exe(), RUN_ID, BUILD, None);
    let mut h = Host::new(RUN_ID, BUILD, CHALLENGE, Box::new(|| "r".repeat(32)));
    let w = std::time::Duration::from_millis(5_000);
    let Next::Frame(ready) = x.hello(&h.hello(), w) else { panic!("no ready") };
    assert_eq!(h.receive(&ready), vec![HostEvent::Ready]);
    let start = cs_wire::Msg::Start { run_id: RUN_ID.into(), mode: "real".into(), platform: "windows".into(), source: pkg.canonical.clone(), package_digest: pkg.digest.clone(),
        input: parse(r#"{"text":"  a  "}"#, &ParseOptions::WIRE).unwrap(), settings: Json::obj(vec![]), max_calls: 8, run_ms: 10_000 };
    let n = x.send(&h.start(start), w);
    assert_eq!(n, Next::Lost(Vec::new()), "J closes without any frame");
    assert_eq!(h.eof(), HostEvent::Locked(cs_contract::errors::Code::Disconnected));
    let _ = x.finish(None);
    let diag = x.diagnostics();
    assert!(diag.iter().any(|l| l.contains("refused host frame (sdk)")), "{diag:?}");
    assert!(!diag.iter().any(|l| l.contains("recv kind=start") || l.contains("send kind=result") || l.contains("send kind=call")), "no JS ran: {diag:?}");
    assert_eq!(x.evidence().get("exit").and_then(Json::as_int), Some(cs_executor::exit::CLOSED as i64));
}

/// J answers a hello for an SDK it cannot serve with prepare SDK_UNSUPPORTED, never ready.
#[test]
fn f10_executor_answers_an_unsupported_hello_with_sdk_unsupported() {
    let body = r#"{"build":"test-02","challenge":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","kind":"hello","runId":"11111111111111111111111111111111","sdk":"2.0","wire":1}"#;
    let mut f = (body.len() as u32).to_be_bytes().to_vec();
    f.extend(body.as_bytes());
    let mut x = Child::spawn(&exe(), RUN_ID, BUILD, None);
    let Next::Frame(r) = x.hello(&f, std::time::Duration::from_millis(5_000)) else { panic!("no answer") };
    let v = parse(std::str::from_utf8(&r[4..]).unwrap(), &ParseOptions::WIRE).unwrap();
    assert_eq!(v.get("kind").and_then(Json::as_str), Some("fail"));
    assert_eq!(v.get("error").and_then(|e| e.get("code")).and_then(Json::as_str), Some("SDK_UNSUPPORTED"));
    assert_eq!(v.get("error").and_then(|e| e.get("phase")).and_then(Json::as_str), Some("prepare"));
    let fin = r#"{"delivery":"none","end":"SDK_UNSUPPORTED","error":{"code":"SDK_UNSUPPORTED","phase":"prepare","retryable":false},"kind":"finish","runId":"11111111111111111111111111111111"}"#;
    let mut ff = (fin.len() as u32).to_be_bytes().to_vec();
    ff.extend(fin.as_bytes());
    let e = x.finish(Some(&ff));
    assert!(e.clean, "J waits for finish, then exits 0: {:?}", x.evidence());
}

#[test]
fn repeated_runs_each_get_their_own_child_and_release_it() {
    let mut pids = std::collections::BTreeSet::new();
    for i in 0..12 {
        let mut c = Case::new(&format!("repeat-{i}"), "  a  ");
        if i % 3 == 1 { c.during = During::Cancel; }
        let r = child(&trim(), &c, if i % 4 == 3 { Some("exit-after-start") } else { None });
        let p = pid(&r.ev, "childPid");
        assert!(pids.insert(p), "a new process per run, no pool");
        assert!(r.ev.get("exit").and_then(Json::as_int).is_some() || r.ev.get("signal").and_then(Json::as_int).is_some(), "reaped: {:?}", r.ev);
        // Reaped: the pid no longer names a child of ours (no zombie left behind).
        let stat = std::fs::read_to_string(format!("/proc/{p}/stat")).unwrap_or_default();
        assert!(stat.is_empty() || !stat.contains(&format!(" {} ", std::process::id())), "child {p} still present: {stat}");
    }
}

#[test]
fn heap_refusal_cannot_deliver_or_poison_the_next_executor() {
    let pkg = looping().replace("for (;;) {}", r#"
  try { return { type: "text", text: "x".repeat(96 * 1024 * 1024) }; }
  catch (e) { return { type: "text", text: "unexpected" }; }"#);
    let failed = child(&pkg, &Case::new("caught-cap", "synthetic"), None);
    assert_eq!(failed.o.error.map(|e| e.code.as_str()), Some("LIMIT_EXCEEDED"));
    assert_eq!((failed.o.delivery, failed.o.clipboard.text.as_str()), ("none", "old"));
    assert!(boundary::real_child_problems(&failed.ev).is_empty(), "{:?}", failed.ev);

    let next = child(&trim(), &Case::new("after-cap", "  clean  "), None);
    assert!(boundary::real_child_problems(&next.ev).is_empty(), "{:?}", next.ev);
    assert_eq!((next.o.end.as_str(), next.o.clipboard.text.as_str()), ("OK", "clean"));
}
