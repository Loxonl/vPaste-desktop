//! P3-04: the run journal under combined failures, with a real executor process and a
//! separate host process. Each combination runs in a helper host (this test binary started
//! again); reproducible sync points (Live::hook) stop it exactly at the named step, where it
//! is killed (Child::kill), or closes the way the app's exit does. Then this process — a new
//! process — reopens the same SQLite file, runs recovery and reads what is left. No sleeps
//! decide anything: the host stops at a hook and prints where it is.
//!
//! With $CS_P3_TRACE_DIR set, each combination writes p304-<case>.tsv (one table row).
mod common;
use common::*;
#[path = "common/observe.rs"]
mod observe;
use observe::Executor;
use cs_fixtures::*;
use cs_harness::*;
use cs_store::journal::{ActState, Journal, Status};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

/// The helper host. Started only by `host_run` below; ignored in a normal pass.
#[test]
#[ignore]
fn helper_host() {
    let Ok(name) = std::env::var("CS_P304_CASE") else { return };
    let dir = std::path::PathBuf::from(std::env::var("CS_P304_DIR").unwrap());
    let stop = std::env::var("CS_P304_STOP").unwrap_or_default();
    let then = std::env::var("CS_P304_THEN").unwrap_or_default();
    let k = combo(&name);
    let (mut live, _lock) = live(&dir, &k);
    println!("J {}", live.exec.child_pid.map(|p| p.to_string()).unwrap_or_default());
    // Hold the executor until the parent has acquired its observation handle.
    std::io::stdout().flush().unwrap();
    let mut ack = String::new();
    std::io::stdin().read_line(&mut ack).unwrap();
    assert_eq!(ack.trim(), "observed");
    let db = dir.join("history.sqlite");
    live.hook = Some(Box::new(move |p: &'static str| {
        if p != stop { return; }
        println!("AT {p}");
        use std::io::Write;
        let _ = std::io::stdout().flush();
        match then.as_str() {
            // The app's exit with live tasks ("取消后退出"), or an install-update: the same
            // closing step, then the process ends.
            "exit" | "upgrade" => { Journal::open(&db).unwrap().close_for_exit().unwrap(); println!("CLOSED"); let _ = std::io::stdout().flush(); std::process::exit(0); }
            _ => loop { std::thread::park(); },
        }
    }));
    let o = run_case(&mut live, &k.pkg, &k.case);
    println!("DONE end={} delivery={} counts={} effects={} received={:?}", o.end, o.delivery, cs_contract::json::encode_jcs(&o.counts_json()), o.effects.join(","), o.received);
}

struct HostRun { lines: Vec<String>, j_exited_ms: Option<u128>, killed: bool }

fn host_run(name: &str, dir: &Path, stop: &str, then: &str) -> HostRun {
    let me = std::env::current_exe().unwrap();
    let mut h = Command::new(me).args(["--exact", "helper_host", "--ignored", "--nocapture", "--test-threads=1"])
        .env("CS_P304_CASE", name).env("CS_P304_DIR", dir).env("CS_P304_STOP", stop).env("CS_P304_THEN", then).env("CS_DESIGN_DIR", design_dir())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut out = BufReader::new(h.stdout.take().unwrap());
    let mut lines = Vec::new();
    let mut observer = None;
    let mut killed = false;
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).unwrap() == 0 { break; }
        let line = line.trim_end().to_string();
        if let Some((_, rest)) = line.split_once("J ") {
            let pid = rest.split_whitespace().next().unwrap().parse().unwrap();
            observer = Some(Executor::watch(pid).expect("executor observation unavailable"));
            h.stdin.take().unwrap().write_all(b"observed\n").unwrap();
        }
        let at = line.contains("AT ");
        lines.push(line);
        if at && then == "kill" { h.kill().unwrap(); killed = true; break; }
    }
    let _ = h.wait();
    // The executor of a dead or exited host leaves by itself (its stdin closed).
    let j_exited_ms = observer.and_then(|j| j.wait_ms(Instant::now()));
    HostRun { lines, j_exited_ms, killed }
}

fn field<'a>(r: &'a HostRun, k: &str) -> String {
    r.lines.iter().find(|l| l.contains("DONE ")).and_then(|l| l.split_whitespace().find_map(|w| w.strip_prefix(&format!("{k}=")).map(String::from))).unwrap_or_else(|| "-".into())
}

/// Runs one combination, reopens the file in this process, and checks the expectation.
fn check(name: &str, stop: &str, then: &str, want_end: &str, want_task: &str, want_records: i64, want_markers: i64, note: &str) -> (Db, String) {
    let dir = fresh(&format!("r-{name}"));
    let r = host_run(name, &dir, stop, then);
    assert!(r.j_exited_ms.is_some(), "{name}: executor still running after its host ended: {:?}", r.lines);
    if !stop.is_empty() { assert!(r.lines.iter().any(|l| l.contains(&format!("AT {stop}"))), "{name}: never reached {stop}: {:?}", r.lines); }
    let before = read_db(&dir, false);
    let db = read_db(&dir, true); // a new process opens the same file and recovers
    let again = read_db(&dir, true);
    assert_eq!(task_str(&again), task_str(&db), "{name}: a second recovery changes nothing");
    let end = field(&r, "end");
    let row = vec![
        ("case", name.to_string()), ("input", format!("stop={} then={}", if stop.is_empty() { "-" } else { stop }, if then.is_empty() { "-" } else { then })),
        ("expected", format!("end={want_end} task={want_task} records={want_records} markers={want_markers}")),
        ("actual", format!("end={end} task={} records={} markers={}", task_str(&db), db.records, db.markers)),
        ("counts", field(&r, "counts")), ("effects", field(&r, "effects")), ("received", r.lines.iter().find(|l| l.contains("DONE ")).and_then(|l| l.split("received=").nth(1)).unwrap_or("-").to_string()),
        ("beforeRecovery", task_str(&before)), ("hostKilled", r.killed.to_string()), ("executorExitedAfterMs", format!("{:?}", r.j_exited_ms)), ("note", note.to_string()),
        ("evidence", format!("evidence/p3-04/rows/p304-{name}.tsv")),
    ];
    table_row(&row);
    assert_eq!(end, want_end, "{name}: {:?}", r.lines);
    assert_eq!(task_str(&db), want_task, "{name}");
    assert_eq!((db.records, db.markers), (want_records, want_markers), "{name}");
    let _ = std::fs::remove_dir_all(&dir);
    (db, end)
}

#[test] fn trim_ok() { check("trim-ok", "", "", "OK", "Done/OK/js", 1, 1, "对照：正常完成"); }
#[test] fn budget_expiry() { check("budget-expiry", "", "", "TIMEOUT", "Done/TIMEOUT/delegated", 1, 1, "脚本死循环；J 从未应答 start"); }
// P4 F-12 (decision P4-2): was STORE_FAILED without retry in P3; now busy retries outside the arbiter until the start's deadline.
#[test] fn sqlite_busy_at_commit() { check("sqlite-busy", "", "", "TIMEOUT", "无任务行", 0, 0, "另一连接全程持写锁；提交段不等锁，撤出后在裁决区外等待、复核、再试，到启动截止 TIMEOUT，什么也不写"); }
#[test] fn revoked_before_commit() { check("revoked-before-commit", "", "", "REVOKED", "无任务行", 0, 0, "策略版本先变，提交段内复核"); }
#[test] fn paused_while_running() { check("paused-while-running", "", "", "REVOKED", "Done/REVOKED/js", 1, 1, "运行中暂停/撤销"); }
#[test] fn cancel_with_result_in_flight() { check("cancel-in-flight", "", "", "CANCELLED", "Done/CANCELLED/js", 1, 1, "结果在途时取消，迟到结果丢弃"); }
#[test] fn host_killed_before_commit() { check("kill-before-commit", "approving", "kill", "-", "无任务行", 0, 0, "提交前宿主被强杀"); }
#[test] fn host_killed_after_commit() { check("kill-after-commit", "committed", "kill", "-", "Stopped/DISCONNECTED/approved/restarted", 1, 1, "原件与启动标记已提交，start 未发出：已保存不等于已执行"); }
#[test] fn host_killed_while_js_runs() { check("kill-while-js-runs", "started", "kill", "-", "Stopped/DISCONNECTED/delegated/restarted", 1, 1, "start 已写给 J，J 在跑死循环"); }
#[test] fn host_killed_while_waiting_for_a_reply() { check("kill-while-waiting-reply", "js", "kill", "-", "Stopped/DISCONNECTED/js/restarted", 1, 1, "J 已发 ui.ask，等宿主答复"); }
#[test] fn app_exit_while_waiting_for_a_reply() { check("exit-while-waiting-reply", "js", "exit", "-", "Stopped/CANCELLED/js/restarted", 1, 1, "取消后退出（正常退出）"); }
#[test] fn upgrade_while_waiting_for_a_reply() { check("upgrade-while-waiting-reply", "js", "upgrade", "-", "Stopped/CANCELLED/js/restarted", 1, 1, "平台替身：安装更新以“关闭步骤 + 新进程重开同一库”代替"); }
#[test] fn host_killed_before_delegation() { check("kill-before-delegation", "prepared", "kill", "-", "Stopped/DISCONNECTED/js/restarted mail.send:NotSubmitted", 1, 1, "发送预览已显示、未确认"); }
#[test] fn host_killed_after_intent_before_handover() {
    // Pending was written and the host died before handing over: it reads as 待核实, never as
    // 未发送 (the journal cannot tell whether the handover happened).
    let (db, _) = check("kill-after-intent", "intent", "kill", "-", "Stopped/DISCONNECTED/js/restarted mail.send:Unknown", 1, 1, "意图已落盘、尚未交给服务；重启显示待核实");
    assert!(db.tasks[0].actions[0].to_verify());
}
/// P4 F-11c across a restart: a send the adapter did not take is notSubmitted after the
/// run, and recovery in a new process leaves it so (it is final, never re-sent).
#[test] fn not_taken_send_then_restart() { check("mail-not-taken", "", "", "SEND_REJECTED", "Done/SEND_REJECTED/js mail.send:NotSubmitted", 1, 1, "适配器证明未接管：立即结束、未提交；重开后不变"); }
/// The host dies after the intent, before the adapter's answer: nothing proves "not taken",
/// so the row reads 待核实 (unknown), never 未提交.
#[test] fn host_killed_before_the_not_taken_answer() {
    let (db, _) = check("kill-before-not-taken-answer", "intent", "kill", "-", "Stopped/DISCONNECTED/js/restarted mail.send:Unknown", 1, 1, "意图已落盘、适配器尚未答复即被强杀：不能据此记未提交");
    assert!(db.tasks[0].actions[0].to_verify());
}
#[test] fn taken_without_receipt_then_late_receipt() {
    let name = "taken-no-receipt";
    let dir = fresh(&format!("r-{name}"));
    let r = host_run(name, &dir, "", "");
    assert_eq!(field(&r, "end"), "EFFECT_UNKNOWN");
    let db = read_db(&dir, true);
    assert_eq!(task_str(&db), "Done/EFFECT_UNKNOWN/js mail.send:Unknown");
    // A late trusted receipt only corrects the row; the task's terminal stays as locked and
    // nothing is handed over again (this process has no service at all).
    let j = Journal::open(&dir.join("history.sqlite")).unwrap();
    let req = db.tasks[0].actions[0].request.clone();
    assert!(j.action(RUN_ID, &req, "mail.send", ActState::Accepted, &db.tasks[0].actions[0].check_value).unwrap());
    assert!(!j.action(RUN_ID, &req, "mail.send", ActState::Pending, "x").unwrap(), "a replay cannot reopen it");
    let after = read_db(&dir, true);
    assert_eq!(task_str(&after), "Done/EFFECT_UNKNOWN/js mail.send:Accepted");
    assert_eq!(after.tasks[0].status, Status::Done);
    table_row(&[("case", name.into()), ("input", "stop=- then=-; 之后补到迟到回执".into()), ("expected", "end=EFFECT_UNKNOWN task=Done/EFFECT_UNKNOWN/js mail.send:Unknown → 迟到回执后 Accepted，终态不变".into()),
        ("actual", format!("end={} task={} → {} records={} markers={}", field(&r, "end"), task_str(&db), task_str(&after), after.records, after.markers)), ("counts", field(&r, "counts")), ("effects", field(&r, "effects")),
        ("received", r.lines.iter().find(|l| l.contains("DONE ")).and_then(|l| l.split("received=").nth(1)).unwrap_or("-").to_string()),
        ("beforeRecovery", "-".into()), ("hostKilled", "false".into()), ("executorExitedAfterMs", format!("{:?}", r.j_exited_ms)), ("note", "已交出无回执；迟到回执只更正行，不重新执行".into()), ("evidence", format!("evidence/p3-04/rows/p304-{name}.tsv"))]);
    let _ = std::fs::remove_dir_all(&dir);
}
#[test] fn mail_accepted() { check("mail-accepted", "", "", "OK", "Done/OK/js mail.send:Accepted", 1, 1, "对照：发送一次并有回执"); }
#[test] fn tool_not_taken() { check("not-taken", "", "", "DEPENDENCY_MISSING", "Done/DEPENDENCY_MISSING/js local.exec:NotSubmitted", 1, 1, "工具未能启动：先记待处理，明确未接收后改为未提交"); }
#[test] fn save_as_cancelled() { check("save-as-cancel", "", "", "CANCELLED", "Done/CANCELLED/js/unsaved", 1, 1, "另存对话框取消；结果留待取用（未保存标记）"); }
#[test] fn temporary_run_killed() { check("temporary-kill", "started", "kill", "-", "无任务行", 0, 0, "临时任务只在内存"); }
#[test] fn executor_crash_then_reopen() { check("executor-crash", "", "", "DISCONNECTED", "Done/DISCONNECTED/delegated", 1, 1, "执行器收到 start 后异常退出（86）"); }
#[test] fn commit_unknown_applied() { check("commit-unknown-applied", "", "", "COMMIT_UNKNOWN", "Done/COMMIT_UNKNOWN/approved", 1, 1, "提交结果未知，按启动标记核实：已提交；不重发、不启动"); }
#[test] fn commit_unknown_rolled_back() { check("commit-unknown-rolled-back", "", "", "COMMIT_UNKNOWN", "无任务行", 0, 0, "提交结果未知，按启动标记核实：未提交"); }
