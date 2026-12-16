//! P3-02: resources and host exit, in a test binary of their own so that no other test's
//! threads or descriptors move the counts.
//!
//! - After many runs (normal, cancelled, executor crash) the host has the same open
//!   descriptors and threads as before, and no child or temp directory is left.
//! - When the host process dies (SIGKILL, no finish), J sees its stdin close and exits by
//!   itself, whether it was waiting for a reply or busy in a loop.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_contract::package::{import_text, StructuralOnly};
use cs_fixtures::*;
use cs_harness::*;
use cs_wire::session::{Host, HostEvent};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn exe() -> PathBuf { PathBuf::from(env!("CARGO_BIN_EXE_cs-executor")) }
fn trim() -> String { k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"local.trim\"")).expect("local.trim sample") }
fn askecho() -> String { std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/text/packages/example.askecho.vps")).unwrap() }
fn looping() -> String {
    let m = r#"{"id":"example.loop","name":"不返回","description":"一直循环，用于时限","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  for (;;) {{}}\n}}\n")
}
/// The tests here measure process-wide counts: run them one at a time.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn count(dir: &str) -> usize { std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0) }
fn temp_dirs() -> usize {
    let me = format!("cs-p302h-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir()).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with(&me)).count()
}
/// Children of this process still present in /proc (running or zombie).
fn my_children() -> Vec<u32> {
    let me = std::process::id();
    std::fs::read_dir("/proc").unwrap().filter_map(Result::ok).filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|p| std::fs::read_to_string(format!("/proc/{p}/stat")).ok().and_then(|s| s.rsplit(')').next()?.split_whitespace().nth(1)?.parse::<u32>().ok()) == Some(me))
        .collect()
}
fn one(i: usize) -> Json {
    let d = std::env::temp_dir().join(format!("cs-p302h-{}-{i}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let mut c = Case::new(&format!("res-{i}"), "  a  ");
    if i % 3 == 1 { c.during = During::Cancel; }
    let fault = if i % 3 == 2 { Some("exit-after-start") } else { None };
    let mut live = Live::with_exec(Child::spawn(&exe(), RUN_ID, BUILD, fault), &d, &c);
    let o = run_case(&mut live, &trim(), &c);
    let want = match i % 3 { 0 => "OK", 1 => "CANCELLED", _ => "DISCONNECTED" };
    assert_eq!(o.end, want);
    let ev = live.exec.evidence();
    drop(live);
    std::fs::remove_dir_all(&d).unwrap();
    ev
}

#[test]
fn runs_release_their_process_descriptors_threads_and_temp_files() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // Warm up once (lazy statics, the design samples), then measure.
    let _ = one(0);
    let (fd0, th0) = (count("/proc/self/fd"), count("/proc/self/task"));
    let mut pids = std::collections::BTreeSet::new();
    for i in 0..30 { pids.insert(one(i).get("childPid").and_then(Json::as_int).unwrap()); }
    assert_eq!(pids.len(), 30, "one child per run");
    // Reader threads end when the child's pipes close; give them the reaping window.
    let deadline = Instant::now() + Duration::from_secs(5);
    while (count("/proc/self/fd") != fd0 || count("/proc/self/task") != th0) && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
    assert_eq!(count("/proc/self/fd"), fd0, "descriptors");
    assert_eq!(count("/proc/self/task"), th0, "threads");
    assert!(my_children().is_empty(), "no child or zombie left: {:?}", my_children());
    assert_eq!(temp_dirs(), 0);
    if let Some(dir) = std::env::var_os("CS_P3_TRACE_DIR") {
        std::fs::write(Path::new(&dir).join("p302-resources.txt"), format!("runs=30 distinctChildPids={} fdBefore={fd0} fdAfter={} threadsBefore={th0} threadsAfter={} leftoverChildren=0 leftoverTempDirs=0\n", pids.len(), count("/proc/self/fd"), count("/proc/self/task"))).unwrap();
    }
}

/// Helper host: started by the tests below as a separate process (this same test binary).
/// It starts J on a package and leaves it waiting (ask) or busy (loop), prints J's pid,
/// then blocks until it is killed. Never runs in a normal test pass.
#[test]
#[ignore]
fn helper_host() {
    let Ok(which) = std::env::var("CS_P302_HELPER") else { return };
    let src = if which == "ask" { askecho() } else { looping() };
    let pkg = import_text(&src, &StructuralOnly).unwrap();
    let mut x = Child::spawn(Path::new(&std::env::var("CS_P302_EXE").unwrap()), RUN_ID, BUILD, None);
    let mut h = Host::new(RUN_ID, BUILD, CHALLENGE, Box::new(|| "r".repeat(32)));
    let Next::Frame(ready) = x.hello(&h.hello(), Duration::from_secs(5)) else { panic!("no ready") };
    assert_eq!(h.receive(&ready), vec![HostEvent::Ready]);
    let start = cs_wire::Msg::Start { run_id: RUN_ID.into(), mode: "real".into(), platform: "windows".into(), source: pkg.canonical.clone(), package_digest: pkg.digest.clone(),
        input: parse(r#"{"text":"x"}"#, &ParseOptions::WIRE).unwrap(), settings: Json::obj(vec![]), max_calls: 8, run_ms: 600_000 };
    let n = x.send(&h.start(start), Duration::from_millis(if which == "ask" { 5_000 } else { 200 }));
    let state = match n { Next::Frame(_) => "waiting-for-reply", Next::Silent => "running-js", Next::Lost(_) => panic!("J left early") };
    println!("CHILD {} {state}", x.child_pid.unwrap());
    loop { std::thread::park(); }
}

fn host_dies_and_j_follows(which: &str) {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let me = std::env::current_exe().unwrap();
    let mut helper = Command::new(me).args(["--exact", "helper_host", "--ignored", "--nocapture", "--test-threads=1"])
        .env("CS_P302_HELPER", which).env("CS_P302_EXE", exe()).env("CS_DESIGN_DIR", design_dir())
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut out = BufReader::new(helper.stdout.take().unwrap());
    let mut line = String::new();
    let (child, state) = loop {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0, "helper ended before starting J");
        if let Some(rest) = line.find("CHILD ").map(|i| &line[i + 6..]) { let mut it = rest.split_whitespace(); break (it.next().unwrap().parse::<u32>().unwrap(), it.next().unwrap().to_string()); }
    };
    assert!(Path::new(&format!("/proc/{child}")).exists(), "J is alive while the host is");
    let t0 = Instant::now();
    helper.kill().unwrap(); // SIGKILL: no finish frame, no cleanup in the host.
    let _ = helper.wait();
    // J is reparented; it must exit by itself (stdin closed). Zombie = exited, not yet reaped
    // by whoever adopted it.
    let deadline = t0 + Duration::from_secs(10);
    let gone = loop {
        let st = std::fs::read_to_string(format!("/proc/{child}/stat")).ok();
        let exited = match &st { None => true, Some(s) => s.rsplit(')').next().and_then(|r| r.split_whitespace().next()) == Some("Z") };
        if exited { break Some(t0.elapsed()); }
        if Instant::now() > deadline { break None; }
        std::thread::sleep(Duration::from_millis(10));
    };
    let ms = gone.map(|d| d.as_millis());
    if let Some(dir) = std::env::var_os("CS_P3_TRACE_DIR") {
        std::fs::write(Path::new(&dir).join(format!("p302-host-exit-{which}.txt")), format!("helperHostPid={} childPid={child} childState={state} hostKilled=SIGKILL childExitedAfterMs={ms:?}\n", helper.id())).unwrap();
    }
    assert!(gone.is_some(), "J ({state}) still running 10s after its host died");
}

#[test]
fn j_waiting_for_a_reply_exits_when_its_host_dies() { host_dies_and_j_follows("ask"); }

#[test]
fn j_busy_in_a_loop_exits_when_its_host_dies() { host_dies_and_j_follows("loop"); }
