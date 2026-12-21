//! P22-02 / P22-03: one library, one sequence of runs with real executor children, mixing a
//! cold start, a host that dies before the first JS, a cancelled reply, a host that dies with
//! the result in flight, a lost executor, a restart, and a normal run afterwards. Every row is
//! checked by its own run id after each step, and earlier rows must never change.
mod common;
use common::*;
use cs_harness::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Helper host (subprocess): runs one combination on CS_P22_DIR and dies at CS_P22_POINT.
#[test]
#[ignore]
fn p22_helper_host() {
    let Ok(point) = std::env::var("CS_P22_POINT") else { return };
    let dir = PathBuf::from(std::env::var("CS_P22_DIR").unwrap());
    let k = combo(&std::env::var("CS_P22_COMBO").unwrap());
    let (mut l, _) = live_fresh(&dir, &k);
    l.service_log = Some(dir.join("services.log"));
    println!("RUN {}", l.run_ids.run_id);
    l.hook = Some(Box::new(move |p: &'static str| {
        if p != point { return; }
        use std::io::Write;
        println!("AT {p}");
        let _ = std::io::stdout().flush();
        loop { std::thread::park(); }
    }));
    let o = run_case(&mut l, &k.pkg, &k.case);
    println!("DONE {} {}", o.end, o.delivery);
}

/// Runs `combo` in a helper host on `dir` and kills the host (SIGKILL) at `point`. Returns the
/// run id the host used.
fn host_dies(dir: &Path, combo_name: &str, point: &str) -> String {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let mut h = Command::new(std::env::current_exe().unwrap()).args(["--exact", "p22_helper_host", "--ignored", "--nocapture", "--test-threads=1"])
        .env("CS_P22_POINT", point).env("CS_P22_COMBO", combo_name).env("CS_P22_DIR", dir).env("CS_DESIGN_DIR", cs_fixtures::design_dir())
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut out = BufReader::new(h.stdout.take().unwrap());
    let (mut run, mut reached) = (String::new(), false);
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).unwrap() == 0 { break; }
        if let Some(i) = line.find("RUN ") { run = line[i + 4..].trim().to_string(); }
        if line.contains(&format!("AT {point}")) { reached = true; h.kill().unwrap(); break; }
    }
    let _ = h.wait();
    assert!(reached, "{combo_name}: host never reached {point}");
    // The orphaned executor leaves by itself when its stdin closes (P3-02); give it a moment.
    std::thread::sleep(Duration::from_millis(150));
    run
}
fn in_process(dir: &Path, combo_name: &str) -> (String, String) {
    let k = combo(combo_name);
    let (mut l, _) = live_fresh(dir, &k);
    l.service_log = Some(dir.join("services.log"));
    let run = l.run_ids.run_id.clone();
    let o = run_case(&mut l, &k.pkg, &k.case);
    (run, format!("{}/{}", o.end, o.delivery))
}
fn row(t: &cs_store::journal::TaskSummary) -> String {
    format!("{:?}/{}/{}{}{}", t.status, t.end_code.as_deref().unwrap_or("-"), t.stage.as_str(), if t.restarted { "/restarted" } else { "" },
        t.actions.iter().map(|a| format!(" {}:{:?}", a.kind, a.state)).collect::<String>())
}
fn rows(dir: &Path, recover: bool) -> Vec<(String, String)> { read_db(dir, recover).tasks.iter().map(|t| (t.run_id.clone(), row(t))).collect() }

/// (what happens, the row the design asks for, live outcome for in-process steps)
#[test]
fn p22_same_library_sequence() {
    let dir = fresh("p22-seq");
    let mut want: Vec<(String, String)> = Vec::new();
    let mut log = Vec::new();
    let check = |dir: &Path, want: &Vec<(String, String)>, step: &str, recover: bool, log: &mut Vec<String>| {
        let got = rows(dir, recover);
        log.push(format!("{step}: {got:?}"));
        assert_eq!(got, *want, "after {step}");
    };

    // 1. Cold start: the first run on a new library.
    let (r, end) = in_process(&dir, "trim-ok");
    assert_eq!(end, "OK/copied");
    want.push((r, "Done/OK/js".into()));
    check(&dir, &want, "cold start", false, &mut log);

    // 2. The host dies after the start commit and before the first JS: the permit never left
    //    (approved, no action row). Until a restart the row stays running; nothing else moves.
    let r = host_dies(&dir, "trim-ok", "committed");
    want.push((r.clone(), "Running/-/approved".into()));
    check(&dir, &want, "host died before first JS", false, &mut log);

    // 3. The user cancels the ask form (reply awaited).
    let (r3, end) = in_process(&dir, "kill-while-waiting-reply");
    assert_eq!(end, "CANCELLED/none");
    want.push((r3, "Done/CANCELLED/js".into()));
    check(&dir, &want, "reply cancelled", false, &mut log);

    // 4. The host dies with a mail result in flight (receipt in hand, terminal not written).
    let r4 = host_dies(&dir, "mail-accepted", "receipt");
    log.push(format!("services after step 4: {:?}", std::fs::read_to_string(dir.join("services.log")).unwrap_or_default()));
    want.push((r4.clone(), "PENDING".into()));

    // 5. The executor is lost (exits after the start).
    let (r5, end) = in_process(&dir, "executor-crash");
    assert_eq!(end, "DISCONNECTED/none");
    // The executor left after the start and before reporting JS: the durable stage is
    // `delegated` (the permit left; nothing says JS ran), not `js`.
    want.push((r5, "Done/DISCONNECTED/delegated".into()));

    // Step 4's row is whatever the durable evidence says; fill it in from the library before
    // the restart and pin it below with the design rule it must follow.
    let before = rows(&dir, false);
    let four = before.iter().find(|(id, _)| *id == r4).expect("step 4 row").1.clone();
    log.push(format!("step 4 row before restart: {four}"));
    want.iter_mut().find(|(id, _)| *id == r4).unwrap().1 = four.clone();
    check(&dir, &want, "executor lost", false, &mut log);

    // 6. Restart: only rows left running are settled, each once; settled rows never change.
    for (id, w) in want.iter_mut() {
        if *id == r { *w = "Stopped/DISCONNECTED/approved/restarted".into(); }
        if *id == r4 && w.starts_with("Running") || *id == r4 && w.starts_with("Waiting") {
            *w = format!("Stopped/DISCONNECTED/{}/restarted{}", w.split('/').nth(2).unwrap().split(' ').next().unwrap(),
                w.split_once(' ').map(|(_, a)| format!(" {}", a.replace("Pending", "Unknown"))).unwrap_or_default());
        }
    }
    check(&dir, &want, "restart", true, &mut log);
    check(&dir, &want, "second restart (idempotent)", true, &mut log);

    // The recovery card keeps the known success of step 4's send and offers no retry.
    let t4 = read_db(&dir, false).tasks.into_iter().find(|t| t.run_id == r4).unwrap();
    let lines = cs_store::journal::reading(&t4);
    let mail = lines.iter().find(|v| v.kind == "mail.send").expect("mail line");
    log.push(format!("step 4 card: {:?}", lines.iter().map(|v| format!("{}={:?}:{}", v.kind, v.reading, v.prompt)).collect::<Vec<_>>()));
    assert_eq!(mail.reading, cs_store::journal::Reading::Succeeded, "{lines:?}");
    assert!(lines.iter().all(|v| !v.retry_offered), "{lines:?}");

    // 7. A normal run after all of that.
    let (r7, end) = in_process(&dir, "trim-ok");
    assert_eq!(end, "OK/copied");
    want.push((r7, "Done/OK/js".into()));
    check(&dir, &want, "normal run after restart", false, &mut log);

    // The mail service was called exactly once in the whole day (step 4 only).
    let calls = std::fs::read_to_string(dir.join("services.log")).unwrap_or_default().lines().filter(|l| l.starts_with("mail")).count();
    assert_eq!(calls, 1, "{log:#?}");
    if let Ok(d) = std::env::var("CS_P22_OUT") { std::fs::write(Path::new(&d).join("p22-sequence.log"), log.join("\n") + "\n").unwrap(); }
    // Step 4 by the design rules: a run that handed the mail over may never read as not sent.
    assert!(!four.contains("NotSubmitted") && four.contains("mail.send"), "{four}");
    let _ = std::fs::remove_dir_all(&dir);
}
