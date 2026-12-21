//! P20: SQLite and recovery fault matrix (probe stage).
mod common;
use common::*;
use cs_harness::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The other connection's thread, once the hook has started it (P29-05: joined, never slept on).
type Holder = std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>>;
/// Waits until the other connection has ended its transaction (no-op if the point was never reached).
fn release(h: &Holder) { if let Some(t) = h.lock().unwrap().take() { t.join().unwrap(); } }

/// Holds the library's write lock from another connection for `hold` once the run reaches
/// `point` (the hook returns only after the lock is really held).
fn hold_at(l: &mut Live<Child>, dir: &Path, point: &'static str, hold: Duration, exclusive: bool) -> Holder {
    hold_with(l, dir, point, hold, exclusive, "", "ROLLBACK")
}
/// As `hold_at`; `sql` runs inside the held transaction, which then ends with `end`.
fn hold_with(l: &mut Live<Child>, dir: &Path, point: &'static str, hold: Duration, exclusive: bool, sql: &'static str, end: &'static str) -> Holder {
    let db: PathBuf = dir.join("history.sqlite");
    let mut done = false;
    let holder: Holder = Default::default();
    let slot = holder.clone();
    l.hook = Some(Box::new(move |p| {
        if p != point || done { return; }
        done = true;
        let (tx, rx) = std::sync::mpsc::channel();
        let db = db.clone();
        let t = std::thread::spawn(move || {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.execute_batch(if exclusive { "BEGIN EXCLUSIVE" } else { "BEGIN IMMEDIATE" }).unwrap();
            if !sql.is_empty() { c.execute_batch(sql).unwrap(); }
            tx.send(()).unwrap();
            std::thread::sleep(hold);
            c.execute_batch(end).unwrap();
        });
        rx.recv().unwrap();
        *slot.lock().unwrap() = Some(t);
    }));
    holder
}

#[test]
#[ignore]
fn probe_busy() {
    for (name, point) in [("mail-accepted", "intent-write"), ("mail-accepted", "js"), ("mail-accepted", "prepared"), ("mail-accepted", "settling"), ("trim-ok", "committed"), ("trim-ok", "js")] {
        for hold in [300u64, 7000] {
            let dir = fresh(&format!("p20-probe-{name}-{point}-{hold}"));
            let k = combo(name);
            let (mut l, _) = live_fresh(&dir, &k);
            let held = hold_at(&mut l, &dir, point, Duration::from_millis(hold), false);
            let t0 = Instant::now();
            let o = run_case(&mut l, &k.pkg, &k.case);
            let ms = t0.elapsed().as_millis();
            let calls = l.adapter_calls();
            let errs = l.journal_errors.clone();
            drop(l);
            release(&held);
            let db = read_db(&dir, true);
            println!("PROBE\t{name}\t{point}\thold={hold}\t{}/{}\t{ms}ms\tcalls={calls:?}\terrs={errs:?}\t{}", o.end, o.delivery, task_str(&db));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// P20-02 (X-P20-1): a short busy on the intent write waits outside the arbiter and then
/// hands over once, with nothing lost.
#[test]
fn p20_short_busy_at_intent_hands_over() {
    let dir = fresh("p20-short-busy-intent");
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    let held = hold_at(&mut l, &dir, "intent-write", Duration::from_millis(300), false);
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!((o.end.to_string(), o.delivery.to_string()), ("OK".to_string(), "receipt".to_string()), "errs={:?} log={:?}", l.journal_errors, l.start_log);
    assert_eq!(l.journal_errors, Vec::<&str>::new());
    release(&held);
    let _ = std::fs::remove_dir_all(&dir);
}

fn ends(o: &Outcome) -> (String, String) { (o.end.to_string(), o.delivery.to_string()) }
fn pair(a: &str, b: &str) -> (String, String) { (a.to_string(), b.to_string()) }
/// Waits for the other connection to let go, then reads (and recovers) the library.
fn after(dir: &Path, h: &Holder) -> String { release(h); task_str(&read_db(dir, true)) }

/// P20-02: a busy that outlasts the lab cap ends the intent write as STORE_FAILED (call,
/// E-P17-1), not TIMEOUT: nothing handed over, the mail adapter never called.
#[test]
fn p20_sustained_busy_at_intent_ends_store_failed_at_cap() {
    let dir = fresh("p20-cap-intent");
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    l.journal_wait_cap_ms = 600;
    let held = hold_at(&mut l, &dir, "intent-write", Duration::from_millis(2500), false);
    let t0 = Instant::now();
    let o = run_case(&mut l, &k.pkg, &k.case);
    let ms = t0.elapsed().as_millis();
    assert_eq!(ends(&o), pair("STORE_FAILED", "none"));
    assert_eq!(l.adapter_calls(), [0, 0, 0]);
    assert!(ms >= 600 && ms < 2500, "{ms} ms");
    assert!(l.journal_wait_log.iter().any(|x| x.starts_with("intent:") && x.ends_with("-> cap")), "{:?}", l.journal_wait_log);
    assert!(l.session_note().unwrap().contains("未交出"), "{:?}", l.session_note());
    drop(l);
    let t = after(&dir, &held);
    assert!(t.contains("mail.send:NotSubmitted") && !t.contains("Pending") && !t.contains("Unknown"), "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// P20-02: the run's own deadline, earlier than the cap, wins: TIMEOUT, nothing handed over.
#[test]
fn p20_run_deadline_earlier_than_cap_wins() {
    let dir = fresh("p20-deadline-intent");
    let mut k = combo("mail-accepted");
    k.case.run_ms = 700;
    let (mut l, _) = live_fresh(&dir, &k);
    let held = hold_at(&mut l, &dir, "intent-write", Duration::from_millis(3000), false);
    let t0 = Instant::now();
    let o = run_case(&mut l, &k.pkg, &k.case);
    let ms = t0.elapsed().as_millis();
    assert_eq!(o.end, "TIMEOUT", "{:?}", l.journal_wait_log);
    assert_eq!(l.adapter_calls(), [0, 0, 0]);
    // The decision came at the run deadline; the terminal record then waited for the lock
    // like any other write (outside the arbiter), so only the decision time is bounded here.
    let w = l.journal_wait_log.iter().find(|x| x.ends_with("-> run deadline")).unwrap_or_else(|| panic!("{:?}", l.journal_wait_log));
    let waited: u64 = w.split("waited ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    assert!(waited >= 400 && waited < 1500, "{w} (total {ms} ms)");
    drop(l);
    let t = after(&dir, &held);
    assert!(t.contains("mail.send:NotSubmitted"), "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// P20-02: a pause decided while the write waits wins at once, even though the other
/// connection still holds the lock: the pause never waits for the database.
#[test]
fn p20_pause_while_waiting_wins_at_once() {
    let dir = fresh("p20-pause-intent");
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    l.journal_wait_event = Some((1, WaitEvent::Pause));
    let held = hold_at(&mut l, &dir, "intent-write", Duration::from_millis(3000), false);
    let t0 = Instant::now();
    let o = run_case(&mut l, &k.pkg, &k.case);
    let ms = t0.elapsed().as_millis();
    assert_eq!(o.end, "REVOKED");
    assert_eq!(l.adapter_calls(), [0, 0, 0]);
    assert!(ms < 3000 + 1500, "{ms} ms");
    assert!(l.journal_wait_log.iter().any(|x| x.contains("write lock still held: true")), "{:?}", l.journal_wait_log);
    assert!(l.journal_wait_log.iter().any(|x| x.starts_with("intent:") && x.ends_with("-> REVOKED")), "{:?}", l.journal_wait_log);
    drop(l);
    let t = after(&dir, &held);
    assert!(t.contains("mail.send:NotSubmitted"), "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// P20-02: a policy change committed by the connection that held the lock voids the permit:
/// the re-check before the next attempt sees it and the handover loses.
#[test]
fn p20_policy_change_committed_during_wait_revokes() {
    let dir = fresh("p20-policy-intent");
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    let held = hold_with(&mut l, &dir, "intent-write", Duration::from_millis(300), false, "UPDATE policy SET revision=revision+1", "COMMIT");
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!(o.end, "REVOKED", "{:?}", l.journal_wait_log);
    assert_eq!(l.adapter_calls(), [0, 0, 0]);
    drop(l);
    let t = after(&dir, &held);
    assert!(t.contains("mail.send:NotSubmitted"), "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// P20-02: the final status write meets a short busy: it waits outside the arbiter and the
/// row is written; a busy past the cap leaves the known end in this session ("记录未保存").
#[test]
fn p20_busy_at_final_status() {
    let dir = fresh("p20-status-short");
    let k = combo("trim-ok");
    let (mut l, _) = live_fresh(&dir, &k);
    let held = hold_at(&mut l, &dir, "js", Duration::from_millis(300), false);
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!(ends(&o), pair("OK", "copied"));
    assert_eq!(l.journal_errors, Vec::<&str>::new(), "{:?}", l.journal_wait_log);
    drop(l);
    assert!(after(&dir, &held).starts_with("Done/OK"));
    let _ = std::fs::remove_dir_all(&dir);

    let dir = fresh("p20-status-cap");
    let (mut l, _) = live_fresh(&dir, &k);
    l.journal_wait_cap_ms = 500;
    let held = hold_at(&mut l, &dir, "js", Duration::from_millis(2000), false);
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!(ends(&o), pair("OK", "copied"));
    assert!(l.journal_errors.contains(&"status"));
    assert!(l.session_note().unwrap().contains("记录未保存"));
    drop(l);
    let t = after(&dir, &held);
    assert!(t.starts_with("Stopped/DISCONNECTED"), "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------------------
// P20-01/03/04/07: the phase × fault matrix. Every cell runs the mail-accepted combination
// (a send that needs a durable intent), injects one fault at one sync point, then reopens
// the same library from a new connection (in-process faults) or a new process (process
// faults), runs recovery twice and reads the services' own log for what really went out.
// ---------------------------------------------------------------------------------------

const POINTS: [&str; 9] = ["approving", "committed", "delegated", "started", "js", "prepared", "intent-write", "intent", "settling"];

fn calls_in(log: &Path) -> usize { std::fs::read_to_string(log).map(|s| s.lines().count()).unwrap_or(0) }

/// The rules every cell must keep, whatever the fault (returns the verdict for the table).
fn verdict(calls: usize, rec: &str, again: &str) -> Result<&'static str, String> {
    if calls > 1 { return Err(format!("sent {calls} times")); }
    if rec != again { return Err(format!("a second recovery changed {rec} -> {again}")); }
    if calls == 1 && rec.contains("mail.send:NotSubmitted") { return Err("sent, but recovery says 未发送".into()); }
    if calls == 1 && !(rec.contains("mail.send:Accepted") || rec.contains("mail.send:Unknown")) { return Err(format!("sent, but recovery shows {rec}")); }
    if calls == 0 && (rec.contains("mail.send:Accepted") || rec.contains("mail.send:Failed")) { return Err(format!("nothing sent, but recovery shows {rec}")); }
    Ok(if rec.contains("mail.send:Unknown") { "待核实" } else if rec.contains("mail.send:Accepted") { "已发送(有回执)" }
       else if rec.contains("mail.send:NotSubmitted") || rec == "无任务行" || !rec.contains("mail.send") { "未发送" } else { "其他" })
}

fn row_out(cols: &[String]) {
    if let Some(d) = std::env::var_os("CS_P20_OUT") {
        use std::io::Write;
        let p = Path::new(&d).join("p20-matrix.tsv");
        let new = !p.exists();
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).unwrap();
        if new { writeln!(f, "fault\tpoint\tend\tdelivery\tjournalErrors\trecovery\tverdict\tserviceCalls\tms\treplay").unwrap(); }
        writeln!(f, "{}", cols.join("\t")).unwrap();
    }
}

/// One in-process cell: `fault` is busy-short, busy-cap, readonly or full.
fn cell_inproc(fault: &str, point: &'static str) -> Result<String, String> {
    let dir = fresh(&format!("p20-m-{fault}-{point}"));
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    let log = dir.join("services.log");
    l.service_log = Some(log.clone());
    let mut held: Option<Holder> = None;
    match fault {
        "busy-short" => { held = Some(hold_at(&mut l, &dir, point, Duration::from_millis(300), false)); }
        "busy-cap" => { l.journal_wait_cap_ms = 500; held = Some(hold_at(&mut l, &dir, point, Duration::from_millis(1500), false)); }
        "readonly" => l.inject_at = Some((point, "query_only=1".into())),
        "full" => l.inject_at = Some((point, "fill".into())),
        _ => unreachable!(),
    }
    let t0 = Instant::now();
    let o = run_case(&mut l, &k.pkg, &k.case);
    let ms = t0.elapsed().as_millis();
    let errs = l.journal_errors.join(",");
    drop(l);
    if let Some(h) = &held { release(h); }
    let rec = task_str(&read_db(&dir, true));
    let again = task_str(&read_db(&dir, true));
    let calls = calls_in(&log);
    let v = verdict(calls, &rec, &again);
    row_out(&[fault.into(), point.into(), o.end.to_string(), o.delivery.to_string(), if errs.is_empty() { "-".into() } else { errs }, rec.clone(),
        v.clone().map(String::from).unwrap_or_else(|e| format!("FAIL {e}")), calls.to_string(), ms.to_string(),
        format!("cargo test -p cs-harness --test matrix_p20 -- --exact p20_matrix_inproc (cell {fault}@{point})")]);
    let _ = std::fs::remove_dir_all(&dir);
    v.map(|v| format!("{fault}@{point}: {}/{} {rec} calls={calls} {v}", o.end, o.delivery))
}

#[test]
fn p20_matrix_inproc() {
    let mut bad = Vec::new();
    let mut lines = Vec::new();
    for fault in ["busy-short", "busy-cap", "readonly", "full"] {
        for p in POINTS {
            if p == "started" && matches!(fault, "readonly" | "full") { continue; } // not a pragma point (hook inside the send)
            match cell_inproc(fault, p) { Ok(l) => lines.push(l), Err(e) => bad.push(format!("{fault}@{p}: {e}")) }
        }
    }
    for l in &lines { println!("{l}"); }
    assert!(bad.is_empty(), "{bad:#?}");
    // Spot checks the rules alone would not catch.
    let find = |k: &str| lines.iter().find(|l| l.starts_with(k)).cloned().unwrap_or_default();
    assert!(find("busy-short@intent-write:").contains("OK/receipt"), "{}", find("busy-short@intent-write:"));
    assert!(find("busy-cap@intent-write:").contains("STORE_FAILED") && find("busy-cap@intent-write:").contains("calls=0"));
    assert!(find("readonly@intent-write:").contains("STORE_FAILED") && find("readonly@intent-write:").contains("calls=0"));
    // "full": the file cannot grow, but these small rows still fit pages that exist (as on a
    // real full disk). Truthfully OK; the refused-write branch itself is the readonly row and
    // store/tests/journal.rs p20_full_write_is_refused_and_not_busy.
    assert!(find("full@intent-write:").contains("OK/receipt"));
}

/// The helper host for process cells (this binary started again); ignored in a normal pass.
#[test]
#[ignore]
fn p20_helper_host() {
    let Ok(point) = std::env::var("CS_P20_POINT") else { return };
    let then = std::env::var("CS_P20_THEN").unwrap();
    let dir = PathBuf::from(std::env::var("CS_P20_DIR").unwrap());
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    l.service_log = Some(dir.join("services.log"));
    let db = dir.join("history.sqlite");
    l.hook = Some(Box::new(move |p: &'static str| {
        if p != point { return; }
        use std::io::Write;
        println!("AT {p}");
        let _ = std::io::stdout().flush();
        match then.as_str() {
            "exit" | "upgrade" => {
                cs_store::journal::Journal::open_waiting(&db, Duration::from_secs(2)).unwrap().close_for_exit().unwrap();
                println!("CLOSED");
                let _ = std::io::stdout().flush();
                std::process::exit(0);
            }
            _ => loop { std::thread::park(); },
        }
    }));
    let o = run_case(&mut l, &k.pkg, &k.case);
    println!("DONE {} {}", o.end, o.delivery);
}

fn cell_process(then: &str, point: &str) -> Result<String, String> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let dir = fresh(&format!("p20-p-{then}-{point}"));
    let me = std::env::current_exe().unwrap();
    let t0 = Instant::now();
    let mut h = Command::new(me).args(["--exact", "p20_helper_host", "--ignored", "--nocapture", "--test-threads=1"])
        .env("CS_P20_POINT", point).env("CS_P20_THEN", then).env("CS_P20_DIR", &dir).env("CS_DESIGN_DIR", cs_fixtures::design_dir())
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut out = BufReader::new(h.stdout.take().unwrap());
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).unwrap() == 0 { break; }
        let at = line.contains("AT ");
        lines.push(line.trim_end().to_string());
        if at && then == "kill" { h.kill().unwrap(); break; }
    }
    let _ = h.wait();
    let ms = t0.elapsed().as_millis();
    let reached = lines.iter().any(|l| l.contains(&format!("AT {point}")));
    // The executor of a dead host leaves by itself; give it a moment before reading.
    std::thread::sleep(Duration::from_millis(100));
    if then == "upgrade" {
        // Stand-in for "the new version opens the library for the first time": schema
        // statements run again on the existing file (IF NOT EXISTS) before recovery.
        drop(cs_store::Store::open(&dir.join("history.sqlite")).unwrap());
    }
    let rec = task_str(&read_db(&dir, true));
    let again = task_str(&read_db(&dir, true));
    let calls = calls_in(&dir.join("services.log"));
    let v = if reached { verdict(calls, &rec, &again) } else { Err(format!("never reached {point}: {lines:?}")) };
    row_out(&[then.into(), point.into(), "-".into(), "-".into(), "-".into(), rec.clone(), v.clone().map(String::from).unwrap_or_else(|e| format!("FAIL {e}")),
        calls.to_string(), ms.to_string(), format!("cargo test -p cs-harness --test matrix_p20 -- --exact p20_matrix_process (cell {then}@{point})")]);
    let _ = std::fs::remove_dir_all(&dir);
    v.map(|v| format!("{then}@{point}: {rec} calls={calls} {v}"))
}

#[test]
fn p20_matrix_process() {
    let mut bad = Vec::new();
    let mut lines = Vec::new();
    for then in ["kill", "exit", "upgrade"] {
        for p in POINTS {
            match cell_process(then, p) { Ok(l) => lines.push(l), Err(e) => bad.push(format!("{then}@{p}: {e}")) }
        }
    }
    for l in &lines { println!("{l}"); }
    assert!(bad.is_empty(), "{bad:#?}");
    let find = |k: &str| lines.iter().find(|l| l.starts_with(k)).cloned().unwrap_or_default();
    assert!(find("kill@intent:").contains("mail.send:Unknown") && find("kill@intent:").contains("calls=0"), "{}", find("kill@intent:"));
    assert!(find("kill@approving:").contains("无任务行"));
    assert!(find("kill@settling:").contains("Done/OK") && find("kill@settling:").contains("calls=1"), "{}", find("kill@settling:"));
}
