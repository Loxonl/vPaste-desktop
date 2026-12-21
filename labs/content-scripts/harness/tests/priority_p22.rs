//! P22-06: where a failure comes from decides its code, never a guess. Over a real executor
//! child: a heap cap hit inside the engine (J reports it with evidence) is LIMIT_EXCEEDED;
//! the child killed from outside while JS runs (as an out-of-memory killer would) is a lost
//! connection, not a limit and not a timeout; a deadline that fires first stays TIMEOUT even
//! though the child is then killed; bytes that are not a frame are PROTOCOL_ERROR with the
//! phase the run was in. Each row records code, phase and who saw it (J's own `fail` or the
//! host), and nothing is written in any of them.
mod common;
use common::*;
use cs_harness::*;

fn my_children() -> Vec<i32> {
    let me = std::process::id();
    std::fs::read_dir("/proc").unwrap().filter_map(Result::ok).filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .filter(|p| std::fs::read_to_string(format!("/proc/{p}/stat")).ok().and_then(|s| s.rsplit(')').next()?.split_whitespace().nth(1)?.parse::<u32>().ok()) == Some(me))
        .collect()
}
fn hog() -> String {
    let m = r#"{"id":"example.hog","name":"占内存","description":"一直申请内存，用于上限","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  const a = [];\n  for (;;) {{ try {{ a.push(new Array(1 << 16).fill(a.length)); }} catch (e) {{}} }}\n}}\n")
}

struct Row { code: String, phase: String, source: &'static str, exit: Option<i64>, signal: Option<i64>, delivery: &'static str, clip: String }
fn go(tag: &str, pkg: &str, mut case: Case, fault: Option<&'static str>, kill_at: Option<&'static str>) -> Row {
    let dir = fresh(&format!("p22-prio-{tag}"));
    case.name = tag.into();
    let mut l = Live::with_exec(Child::spawn(&exe(), RUN_ID, BUILD, fault), &dir, &case);
    if let Some(at) = kill_at {
        l.hook = Some(Box::new(move |p| if p == at {
            std::thread::sleep(std::time::Duration::from_millis(150));
            for c in my_children() { unsafe { libc_kill(c, 9); } }
        }));
    }
    let o = run_case(&mut l, pkg, &case);
    let ev = l.exec.evidence();
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
    if let Ok(d) = std::env::var("CS_P22_TRAJ") {
        // P22-07: one minimal trajectory per case, frames and stages only (synthetic input).
        let mut t = format!("case {tag}\nend {} delivery {} exit {:?} signal {:?}\n", o.end, o.delivery, ev.get("exit").and_then(cs_contract::json::Json::as_int), ev.get("signal").and_then(cs_contract::json::Json::as_int));
        for s in &o.stages { t.push_str(&format!("stage {} {}\n", s.stage, s.status)); }
        for f in &o.frames { t.push_str(&format!("frame {} {}\n", f.from, f.body)); }
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(std::path::Path::new(&d).join(format!("{tag}.traj")), t).unwrap();
    }
    let Some(e) = o.error.clone() else {
        return Row { code: o.end.clone(), phase: "-".into(), source: "-", exit: ev.get("exit").and_then(cs_contract::json::Json::as_int), signal: None, delivery: o.delivery, clip: o.clipboard.text.clone() };
    };
    let jfail = o.frames.iter().any(|f| f.from == 'J' && f.body.contains("\"kind\":\"fail\""));
    Row { code: e.code.as_str().into(), phase: e.phase.as_str().into(), source: if jfail { "J" } else { "host" }, exit: ev.get("exit").and_then(cs_contract::json::Json::as_int), signal: ev.get("signal").and_then(cs_contract::json::Json::as_int), delivery: o.delivery, clip: o.clipboard.text.clone() }
}
extern "C" { #[link_name = "kill"] fn libc_kill(pid: i32, sig: i32) -> i32; }

#[test]
fn p22_failure_source_decides_the_code() {
    let mut log = String::from("case\tcode\tphase\tsource\texit\tsignal\tdelivery\n");
    let mut rows = Vec::new();
    let normal = go("normal", &trim(), Case::new("x", "  a  "), None, None);
    assert_eq!((normal.code.as_str(), normal.delivery, normal.clip.as_str()), ("OK", "copied", "a"), "the normal trajectory");
    let mut c = Case::new("x", "  a  ");
    c.run_ms = 20_000;
    rows.push(("heap-cap", go("heap-cap", &hog(), c.clone(), None, None)));
    rows.push(("killed-while-js", go("killed-while-js", &looping(), c.clone(), None, Some("started"))));
    let mut t = Case::new("x", "  a  ");
    t.run_ms = 300;
    rows.push(("deadline-first", go("deadline-first", &looping(), t.clone(), None, None)));
    rows.push(("deadline-then-hang", go("deadline-then-hang", &trim(), t, Some("hang-after-start"), None)));
    rows.push(("garbage", go("garbage", &trim(), Case::new("x", "  a  "), Some("garbage-after-start"), None)));
    rows.push(("exit-after-start", go("exit-after-start", &trim(), Case::new("x", "  a  "), Some("exit-after-start"), None)));
    for (n, r) in &rows {
        log.push_str(&format!("{n}\t{}\t{}\t{}\t{:?}\t{:?}\t{}\n", r.code, r.phase, r.source, r.exit, r.signal, r.delivery));
        assert_eq!((r.delivery, r.clip.as_str()), ("none", "old"), "{n}: nothing written");
    }
    print!("{log}");
    if let Ok(d) = std::env::var("CS_P22_OUT") { std::fs::write(std::path::Path::new(&d).join("p22-priority.tsv"), &log).unwrap(); }
    let get = |n: &str| { let r = &rows.iter().find(|x| x.0 == n).unwrap().1; (r.code.as_str(), r.phase.as_str(), r.source) };
    assert_eq!(get("heap-cap"), ("LIMIT_EXCEEDED", "run", "J"), "a cap hit inside the engine is reported by J with its evidence");
    assert_eq!(get("killed-while-js").0, "DISCONNECTED", "killed from outside: never guessed as a limit or a timeout");
    assert_eq!(get("killed-while-js").2, "host");
    assert_eq!(rows.iter().find(|x| x.0 == "killed-while-js").unwrap().1.signal, Some(9), "the kill signal is kept as evidence");
    assert_eq!(get("deadline-first"), ("TIMEOUT", "run", "host"));
    assert_eq!(get("deadline-then-hang").0, "TIMEOUT", "the deadline is locked before the child is killed");
    assert_eq!(get("garbage").0, "PROTOCOL_ERROR");
    assert_eq!(get("garbage").2, "host");
    assert_eq!(get("exit-after-start").0, "DISCONNECTED");
}
