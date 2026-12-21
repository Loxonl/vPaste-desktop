//! P6-01: an explicit child-process mode for every case that goes through [`crate::on_engines`].
//!
//! `CS_BOUNDARY=child` plus `CS_EXECUTOR=<path to cs-executor>` makes every such case run a
//! third time with the executor J as its own process (one per run), next to the in-process run
//! and the tape replay. The child run must be a real child (two pids, reaped, no spawn error)
//! and must give the same public result and the same frames byte for byte; any difference
//! fails the test. There is no fallback: `CS_BOUNDARY=child` without `CS_EXECUTOR`, an unknown
//! mode, or a spawn failure all fail loudly instead of quietly using the in-process path.
//!
//! With `CS_BOUNDARY_DIR` set, every `on_engines` call appends one row to `paths.tsv` (which
//! boundaries the case actually crossed) and every child run writes `child-<prefix>-<case>.json`
//! (pids, exit, boundary events, frame kinds and digests, the child's content-free diagnostics).
use crate::exec::{Child, ExecSide};
use crate::{encode, run_case, Case, FrameRec, Live, Outcome, BUILD, RUN_ID};
use cs_contract::json::{parse, Json, ParseOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The executor to use for the extra child run, if the explicit mode is on.
pub fn mode() -> Option<PathBuf> {
    match std::env::var("CS_BOUNDARY").ok().as_deref() {
        None | Some("") | Some("inprocess") => None,
        Some("child") => Some(PathBuf::from(std::env::var_os("CS_EXECUTOR").expect(
            "CS_BOUNDARY=child needs CS_EXECUTOR=<path to the built cs-executor>; there is no in-process fallback"))),
        Some(other) => panic!("CS_BOUNDARY={other}: only `child` or `inprocess` are known"),
    }
}

pub struct ChildRun { pub o: Outcome, pub ev: Json, pub diag: Vec<String>, pub trace: Vec<String> }

fn fresh(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-boundary-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs `case` with J as a child process of this process, in a fresh throwaway directory.
pub fn run_in_child(exe: &Path, pkg: &str, case: &Case, tag: &str) -> ChildRun {
    let d = fresh(&format!("{tag}-{}", case.name));
    let mut live = Live::with_exec(Child::spawn(exe, RUN_ID, BUILD, None), &d, case);
    let o = run_case(&mut live, pkg, case);
    // finish() reaped the child inside run_case. A case the host refused before any frame
    // (noRun) never talks to J: reap that idle child here so its exit is in the evidence.
    live.exec.close_unused();
    let ev = live.exec.evidence();
    let diag = live.exec.diagnostics();
    let trace = live.exec.trace.iter().map(|t| format!("+{}ms {}", t.at_ms, t.what)).collect();
    drop(live);
    let _ = std::fs::remove_dir_all(&d);
    ChildRun { o, ev, diag, trace }
}

fn int(ev: &Json, k: &str) -> Option<i64> { ev.get(k).and_then(Json::as_int) }

/// Proof that the run crossed a real process boundary and the child is gone (no fallback).
pub fn real_child_problems(ev: &Json) -> Vec<String> {
    let mut p = Vec::new();
    if ev.get("mode").and_then(Json::as_str) != Some("childProcess") { p.push(format!("mode is not childProcess: {}", encode(ev))); }
    if !matches!(ev.get("spawnError"), Some(Json::Null) | None) { p.push(format!("spawn failed: {}", encode(ev))); }
    let (h, c) = (int(ev, "hostPid"), int(ev, "childPid"));
    match (h, c) {
        (Some(h), Some(c)) if h > 0 && c > 0 && h != c && h == std::process::id() as i64 => {}
        _ => p.push(format!("pids do not show two processes: host={h:?} child={c:?}")),
    }
    if int(ev, "exit").is_none() && matches!(ev.get("signal"), Some(Json::Null) | None) { p.push("child was not reaped (no exit status)".into()); }
    p
}

fn kind(f: &FrameRec) -> String { parse(&f.body, &ParseOptions::WIRE).ok().and_then(|v| v.get("kind").and_then(Json::as_str).map(String::from)).unwrap_or_else(|| "?".into()) }
pub fn kinds(o: &Outcome) -> Vec<String> { o.frames.iter().map(|f| format!("{}:{}", f.from, kind(f))).collect() }

/// Everything that must be identical across the boundary. Nothing is normalised here: the
/// harness uses fixed run ids, builds and challenges, so no field is expected to differ.
pub fn differences(inproc: &Outcome, child: &Outcome) -> Vec<String> {
    let mut d = Vec::new();
    if encode(&inproc.summary()) != encode(&child.summary()) { d.push(format!("summary: in-process {} / child {}", encode(&inproc.summary()), encode(&child.summary()))); }
    let a: Vec<_> = inproc.frames.iter().map(|f| format!("{}{}", f.from, f.sha256)).collect();
    let b: Vec<_> = child.frames.iter().map(|f| format!("{}{}", f.from, f.sha256)).collect();
    if a != b { d.push(format!("frames: in-process {:?} / child {:?}", kinds(inproc), kinds(child))); }
    if inproc.late_bytes_discarded != child.late_bytes_discarded { d.push(format!("late bytes: {} / {}", inproc.late_bytes_discarded, child.late_bytes_discarded)); }
    if inproc.clean_eof != child.clean_eof { d.push(format!("clean eof: {} / {}", inproc.clean_eof, child.clean_eof)); }
    d
}

/// P6-04: who owns which state, as seen on the wire. The host owns input, permissions, the
/// budget, every form/preview/trust prompt and the final verdict; J owns only the script's own
/// execution. So J may only say ready/call/result/fail, the host only hello/start/reply/error/
/// finish; the host replies to calls and never more often; a J frame that crosses the host's
/// finish is never delivered;
/// and form or preview interaction (blocked submissions, edits, refusals) never reaches J.
pub fn ownership_problems(o: &Outcome) -> Vec<String> {
    let mut p = Vec::new();
    let ks: Vec<(char, String)> = o.frames.iter().map(|f| (f.from, kind(f))).collect();
    for (from, k) in &ks {
        let ok = match from { 'J' => ["ready", "call", "result", "fail"].contains(&k.as_str()), 'H' => ["hello", "start", "reply", "error", "finish"].contains(&k.as_str()), _ => false };
        if !ok { p.push(format!("{from} sent {k}: not its state to report")); }
    }
    let calls = ks.iter().filter(|(f, k)| *f == 'J' && k == "call").count();
    let replies = ks.iter().filter(|(f, k)| *f == 'H' && (k == "reply" || k == "error")).count();
    if replies > calls { p.push(format!("host answered {replies} times to {calls} calls")); }
    // The host's finish is its last word. J may still have a frame in flight (a result that
    // crossed a cancel or revoke): it is recorded, but the verdict was already made without it.
    if let Some(i) = ks.iter().position(|(f, k)| *f == 'H' && k == "finish") {
        let after = &ks[i + 1..];
        if after.iter().any(|(f, _)| *f == 'H') { p.push("the host spoke after its finish".into()); }
        if !after.is_empty() && o.delivery != "none" { p.push(format!("a frame after the host's finish, yet delivery {}", o.delivery)); }
    }
    let asks = o.stages.iter().filter(|s| s.stage == "ask" && (s.status == "blocked")).count();
    if asks > 0 && replies > calls { p.push("a blocked submission reached J".into()); }
    p
}

fn append(dir: &Path, file: &str, header: &str, line: &str) {
    let p = dir.join(file);
    let new = !p.exists();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).unwrap();
    // One write per line: parallel test threads never interleave inside a line.
    let mut s = String::new();
    if new { s.push_str(header); s.push('\n'); }
    s.push_str(line); s.push('\n');
    f.write_all(s.as_bytes()).unwrap();
}

/// Records which boundaries a case crossed (always, when CS_BOUNDARY_DIR is set).
pub fn note_paths(prefix: &str, case: &Case, o: &Outcome, child: Option<&ChildRun>) {
    let Some(dir) = std::env::var_os("CS_BOUNDARY_DIR") else { return };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let paths = if child.is_some() { "inProcess+replay+childProcess" } else { "inProcess+replay" };
    let (hp, cp, ex) = child.map(|c| (int(&c.ev, "hostPid").unwrap_or(-1), int(&c.ev, "childPid").unwrap_or(-1), int(&c.ev, "exit").map(|n| n.to_string()).unwrap_or_else(|| "-".into()))).unwrap_or((-1, -1, "-".into()));
    let digest = |o: &Outcome| cs_contract::sha256_hex(encode(&o.summary()).as_bytes())[..16].to_string();
    let csum = child.map(|c| digest(&c.o)).unwrap_or_else(|| "-".into());
    append(&dir, "paths.tsv", "prefix\tcase\tpaths\tend\tdelivery\tcounts\tframes\thostPid\tchildPid\tchildExit\tsummary(inProcess=replay)\tsummary(child)",
        &format!("{prefix}\t{}\t{paths}\t{}\t{}\t{}\t{}\t{hp}\t{cp}\t{ex}\t{}\t{csum}", case.name, o.end, o.delivery, encode(&o.counts_json()), o.frames.len(), digest(o)));
    if let Some(c) = child {
        let j = Json::obj(vec![
            ("case", Json::str(&case.name)), ("prefix", Json::str(prefix)), ("boundary", c.ev.clone()),
            ("events", Json::Arr(c.trace.iter().map(|s| Json::str(s)).collect())),
            ("frames", Json::Arr(c.o.frames.iter().map(|f| Json::obj(vec![("from", Json::str(f.from.to_string())), ("kind", Json::str(kind(f))), ("sha256", Json::str(&f.sha256))])).collect())),
            ("childDiagnostics", Json::Arr(c.diag.iter().map(|s| Json::str(s)).collect())),
            ("summary", c.o.summary()), ("lateBytes", Json::Int(c.o.late_bytes_discarded as i64)), ("cleanEof", Json::Bool(c.o.clean_eof)),
        ]);
        // Two tests may share a case name: keep both records (create_new never overwrites).
        let body = encode(&j) + "\n";
        for n in 1.. {
            let name = if n == 1 { format!("child-{prefix}-{}.json", case.name) } else { format!("child-{prefix}-{}-{n}.json", case.name) };
            match std::fs::OpenOptions::new().write(true).create_new(true).open(dir.join(name)) {
                Ok(mut f) => { f.write_all(body.as_bytes()).unwrap(); break; }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        }
    }
}

/// The explicit mode's check, called by `on_engines` after the in-process run.
pub fn check(prefix: &str, package_text: &str, case: &Case, inproc: &Outcome) {
    let child = mode().map(|exe| run_in_child(&exe, package_text, case, prefix));
    note_paths(prefix, case, inproc, child.as_ref());
    if let Some(c) = child {
        let p = real_child_problems(&c.ev);
        assert!(p.is_empty(), "{prefix}-{}: not a real child run: {p:?}", case.name);
        if c.o.frames.is_empty() {
            assert!(!c.trace.iter().any(|t| t.contains("H->J")), "{prefix}-{}: no frames, yet the host wrote to J: {:?}", case.name, c.trace);
        }
        let d = differences(inproc, &c.o);
        assert!(d.is_empty(), "{prefix}-{}: in-process and child differ: {d:#?}\nchild events: {:#?}", case.name, c.trace);
        let own = ownership_problems(&c.o);
        assert!(own.is_empty(), "{prefix}-{}: {own:?}", case.name);
    }
}

/// P13-06: with `CS_EXEC_LOG=<dir>` set, every host-and-executor pairing (`Live::with_exec`)
/// appends `test\tmode\tbinary` to `<dir>/exec-<pid>.tsv`, where `test` is the libtest thread
/// name (the test's path) and `mode` is `inProcess` or `childProcess`. Running the suites with
/// `CS_BOUNDARY=child` and this log shows which cases still only ever run J in process.
/// Off (and free) when the variable is not set.
pub fn note_exec(mode: &str) {
    let Some(dir) = std::env::var_os("CS_EXEC_LOG") else { return };
    let dir = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir);
    let test = std::thread::current().name().unwrap_or("?").to_string();
    let bin = std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_else(|| "?".into());
    let bin = bin.rsplit_once('-').map(|(a, _)| a.to_string()).unwrap_or(bin);
    append(&dir, &format!("exec-{}.tsv", std::process::id()), "test\tmode\tbinary", &format!("{test}\t{mode}\t{bin}"));
}
