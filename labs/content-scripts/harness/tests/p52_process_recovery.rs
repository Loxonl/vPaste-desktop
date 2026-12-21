//! P52: recovery across real processes. Each case runs one task in a helper host (this test
//! binary started again) with the real QuickJS-NG executor as its child. The host stops at a
//! named sync point (Live::hook; no sleep decides anything) and then one of four things
//! happens:
//!   kill      the host is killed (SIGKILL): abnormal host exit;
//!   exit      the host runs the app's closing step and exits 0: normal host exit;
//!   kill-exec the host kills its executor (SIGKILL) and carries on: executor exit only;
//!   reopen    another process opens the library read-only while the host waits, then the
//!             host carries on: the database is only reopened, no process ends.
//! Afterwards two fresh processes, one after the other, open the same library and recover.
//! Nothing here simulates a power cut: a killed process leaves what SQLite had committed.
//!
//! An independent observation record is kept per case (process ids, sync point, how many
//! requests each stand-in received, what each recovery read). It holds no text of the task.
//! With $CS_P52_TRACE_DIR set it is written there as p52-<case>.tsv.
mod common;
use common::*;
use cs_contract::json::{encode_jcs, Json};
use cs_fixtures::*;
use cs_harness::wire11::pair;
use cs_harness::*;
use cs_services::Behavior;
use cs_store::journal::{reading, ActState, Journal};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Translate, then ask, then send mail: two external actions in one run.
fn two_actions() -> Combo {
    let m = r#"{"id":"lab.translate-then-mail","name":"翻译后发送","description":"先翻译再发送（实验）","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"mailReceipt","permissions":[{"op":"ui"},{"op":"process.translate","service":"translate.demo","types":["text"],"credential":"token"},{"op":"mail.send","service":"mail.demo","types":["text"],"credential":"account"}],"settings":[{"key":"token","label":"翻译服务凭据","type":"secret","required":true},{"key":"account","label":"邮箱账号凭据","type":"secret","required":true}],"dependencies":[],"assets":[]}"#;
    let body = r#"  const text = await ctx.process.translate({ service: "translate.demo", text: ctx.input.text, to: "en" });
  const draft = await ctx.ui.ask({ title: "填写草稿", fields: [{ key: "recipient", label: "收件地址", type: "text", required: true }] });
  const receipt = await ctx.mail.send({ service: "mail.demo", to: [draft.recipient], cc: [], bcc: [], subject: "分享文字", body: text, attachments: [] });
  return { type: "receipt", receipt };"#;
    let mut c = translate_case("p52-two", Behavior::Answer);
    c.mail = Some(Behavior::Answer);
    c.answers = vec![Answer::Submit(Json::str("once")), Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = vec![PreviewAct::Confirm];
    c.bind = vec!["token".into(), "account".into()];
    Combo { pkg: format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n"), case: c, fault: None, store: StoreFirst::Nothing }
}

/// What a case runs: the task, and whether the second intent write is refused.
fn task_of(name: &str) -> (Combo, Option<u32>) {
    if name.starts_with("mail-silent") { return (combo("taken-no-receipt"), None); }
    if name.starts_with("mail") { return (combo("mail-accepted"), None); }
    if name.starts_with("two-refused") { return (two_actions(), Some(2)); }
    if name.starts_with("two") { return (two_actions(), None); }
    panic!("no task for {name}")
}

/// The helper host. Started only by `host_run` below.
#[test]
#[ignore]
fn p52_helper_host() {
    let Ok(name) = std::env::var("CS_P52_CASE") else { return };
    let dir = std::path::PathBuf::from(std::env::var("CS_P52_DIR").unwrap());
    let stop = std::env::var("CS_P52_STOP").unwrap_or_default();
    let nth: u32 = std::env::var("CS_P52_NTH").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let then = std::env::var("CS_P52_THEN").unwrap_or_default();
    let paired = std::env::var("CS_P52_WIRE").as_deref() == Ok("1.1");
    let (k, refuse_from) = task_of(&name);
    let p = paired.then(|| pair(&exe()));
    let mut live = Live::spawn_fresh_paired(&exe(), &dir, &k.case, k.fault, &mut cs_harness::ids::OsIds::default(), p.as_ref()).unwrap();
    live.refuse_pending_from = refuse_from;
    live.service_log = Some(dir.join("services.log"));
    let jpid = live.exec.child_pid;
    println!("PIDS host={} exec={} wire={}", std::process::id(), jpid.map(|p| p.to_string()).unwrap_or_default(), live.host.wire().as_str());
    let _ = std::io::stdout().flush();
    let db = dir.join("history.sqlite");
    let mut seen = 0u32;
    live.hook = Some(Box::new(move |at: &'static str| {
        if at != stop { return; }
        seen += 1;
        if seen != nth { return; }
        println!("AT {at} {nth}");
        let _ = std::io::stdout().flush();
        match then.as_str() {
            "exit" => { Journal::open(&db).unwrap().close_for_exit().unwrap(); println!("CLOSED"); let _ = std::io::stdout().flush(); std::process::exit(0); }
            "kill-exec" => {
                let pid = jpid.expect("an executor pid");
                let _ = Command::new("kill").args(["-KILL", &pid.to_string()]).status();
                // The executor is this process's child: it stays a zombie until the host reaps it.
                let t0 = Instant::now();
                while !zombie_or_gone(pid) && t0.elapsed() < Duration::from_secs(10) { std::thread::sleep(Duration::from_millis(2)); }
                println!("EXEC-KILLED {}", zombie_or_gone(pid));
                let _ = std::io::stdout().flush();
            }
            "reopen" => {
                // Wait for the other process to finish its read-only look, then carry on.
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                println!("RESUMED");
                let _ = std::io::stdout().flush();
            }
            _ => loop { std::thread::park(); },
        }
    }));
    let o = run_case(&mut live, &k.pkg, &k.case);
    let calls = live.adapter_calls();
    let withheld = live.withheld_terminal.map(|e| format!("{}/{}", e.code.as_str(), e.phase.as_str())).unwrap_or_else(|| "-".into());
    let exit = live.exec.evidence().get("exit").and_then(Json::as_int).map(|n| n.to_string()).unwrap_or_else(|| "-".into());
    println!("DONE end={} delivery={} calls={} withheld={} execExit={}", o.end, o.delivery, encode_jcs(&Json::Arr(calls.iter().map(|n| Json::Int(*n as i64)).collect())), withheld, exit);
}

/// The recovery helper: a fresh process that opens the library, recovers and prints what it
/// reads. Started twice per case by `recover_in_new_process`.
#[test]
#[ignore]
fn p52_recover_helper() {
    let Some(dir) = std::env::var_os("CS_P52_RECOVER") else { return };
    let dir = std::path::PathBuf::from(dir);
    let db = read_db(&dir, true);
    let retry = db.tasks.iter().any(|t| reading(t)[0].retry_offered);
    println!("RECOVERED pid={}\ttask={}\trecords={}\tmarkers={}\tretry={}\tview={}", std::process::id(), task_str(&db), db.records, db.markers, retry, recovery_view(&db));
}

fn zombie_or_gone(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(s) => s.rsplit(')').next().and_then(|r| r.split_whitespace().next()) == Some("Z"),
    }
}

struct HostRun { lines: Vec<String>, host_pid: String, exec_pid: Option<u32>, exec_gone_ms: Option<u128>, peek: Option<String> }

fn host_run(name: &str, dir: &Path, stop: &str, nth: u32, then: &str, wire: &str) -> HostRun {
    let me = std::env::current_exe().unwrap();
    let mut h = Command::new(me).args(["--exact", "p52_helper_host", "--ignored", "--nocapture", "--test-threads=1"])
        .env("CS_P52_CASE", name).env("CS_P52_DIR", dir).env("CS_P52_STOP", stop).env("CS_P52_NTH", nth.to_string()).env("CS_P52_THEN", then)
        .env("CS_P52_WIRE", wire).env("CS_DESIGN_DIR", design_dir())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = h.stdin.take();
    let mut out = BufReader::new(h.stdout.take().unwrap());
    let (mut lines, mut host_pid, mut exec_pid, mut peek) = (Vec::new(), String::new(), None, None);
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).unwrap() == 0 { break; }
        let line = line.trim_end().to_string();
        if let Some(rest) = line.split("PIDS ").nth(1) {
            for w in rest.split_whitespace() {
                if let Some(v) = w.strip_prefix("host=") { host_pid = v.to_string(); }
                if let Some(v) = w.strip_prefix("exec=") { exec_pid = v.parse().ok(); }
            }
        }
        let at = line.contains("AT ");
        lines.push(line);
        if at && then == "kill" { h.kill().unwrap(); break; }
        if at && then == "reopen" {
            // A read-only look from this (other) process while the host is still inside the run.
            let d = peek_db(dir);
            peek = Some(format!("{}\trecords={}", task_str(&d), d.records));
            if let Some(mut s) = stdin.take() { s.write_all(b"go\n").unwrap(); }
        }
    }
    let _ = h.wait();
    let t0 = Instant::now();
    let exec_gone_ms = exec_pid.and_then(|p| loop {
        if zombie_or_gone(p) { break Some(t0.elapsed().as_millis()); }
        if t0.elapsed() > Duration::from_secs(10) { break None; }
        std::thread::sleep(Duration::from_millis(5));
    });
    HostRun { lines, host_pid, exec_pid, exec_gone_ms, peek }
}

/// Read-only, no recovery, no lock (the host is alive).
fn peek_db(dir: &Path) -> Db { peek(dir) }

fn recover_in_new_process(dir: &Path) -> (String, String) {
    let me = std::env::current_exe().unwrap();
    let out = Command::new(me).args(["--exact", "p52_recover_helper", "--ignored", "--nocapture", "--test-threads=1"])
        .env("CS_P52_RECOVER", dir).stderr(Stdio::null()).output().unwrap();
    let s = String::from_utf8_lossy(&out.stdout);
    let line = s.lines().find(|l| l.contains("RECOVERED ")).unwrap_or_else(|| panic!("no recovery line: {s}")).to_string();
    let pid = line.split("pid=").nth(1).and_then(|r| r.split('\t').next()).unwrap_or("").to_string();
    let rest = line.split_once('\t').map(|x| x.1.to_string()).unwrap_or_default();
    (pid, rest)
}

/// Requests each stand-in received, from the host's synced service log: [translate, mail].
fn received(dir: &Path) -> [usize; 2] {
    let s = std::fs::read_to_string(dir.join("services.log")).unwrap_or_default();
    [s.lines().filter(|l| l.starts_with("translate\t")).count(), s.lines().filter(|l| l.starts_with("mail\t")).count()]
}

fn done_field(r: &HostRun, k: &str) -> String {
    r.lines.iter().find(|l| l.contains("DONE ")).and_then(|l| l.split_whitespace().find_map(|w| w.strip_prefix(&format!("{k}=")).map(String::from))).unwrap_or_else(|| "-".into())
}

struct Want { task: &'static str, received: [usize; 2], records: i64 }

/// One case: run, interrupt, recover twice in new processes, and check.
fn case(name: &str, stop: &str, nth: u32, then: &str, wire: &str, want: Want, note: &str) {
    let tag = format!("{name}-{}", wire.replace('.', "_"));
    let dir = fresh(&format!("p52-{tag}"));
    let r = host_run(name, &dir, stop, nth, then, wire);
    if !stop.is_empty() { assert!(r.lines.iter().any(|l| l.contains(&format!("AT {stop} {nth}"))), "{tag}: never reached {stop} #{nth}: {:?}", r.lines); }
    assert!(r.exec_gone_ms.is_some(), "{tag}: executor still running after the run: {:?}", r.lines);
    if then == "kill-exec" { assert!(r.lines.iter().any(|l| l == "EXEC-KILLED true"), "{tag}: {:?}", r.lines); }
    let handed = received(&dir);
    let (pid1, first) = recover_in_new_process(&dir);
    let (pid2, second) = recover_in_new_process(&dir);
    let after = received(&dir);
    let db = read_db(&dir, false);
    let obs = [
        ("case", tag.clone()), ("wire", wire.into()), ("stop", if stop.is_empty() { "-".into() } else { format!("{stop}#{nth}") }), ("interrupt", match then { "kill" => "宿主异常退出（SIGKILL）", "exit" => "宿主正常退出（关闭步骤后 exit 0）", "kill-exec" => "执行器异常退出（SIGKILL），宿主继续", "reopen" => "仅重开数据库（另一进程只读打开），不退出进程", _ => "无中断（对照）" }.into()),
        ("hostPid", r.host_pid.clone()), ("execPid", r.exec_pid.map(|p| p.to_string()).unwrap_or_default()), ("execGoneMs", format!("{:?}", r.exec_gone_ms)),
        ("end", done_field(&r, "end")), ("withheld", done_field(&r, "withheld")), ("execExit", done_field(&r, "execExit")),
        ("standInReceived", format!("translate={} mail={}", handed[0], handed[1])), ("readOnlyAtStop", r.peek.clone().unwrap_or_else(|| "-".into())),
        ("recovery1", format!("pid={pid1}\t{first}")), ("recovery2", format!("pid={pid2}\t{second}")),
        ("receivedAfterRecoveries", format!("translate={} mail={}", after[0], after[1])), ("note", note.into()),
    ];
    if let Some(d) = std::env::var_os("CS_P52_TRACE_DIR") {
        let line = obs.iter().map(|(k, v)| format!("{k}={}", v.replace(['\t', '\n'], " "))).collect::<Vec<_>>().join("\t");
        std::fs::write(Path::new(&d).join(format!("p52-{tag}.tsv")), line + "\n").unwrap();
    }
    println!("P52\t{}", obs.iter().map(|(k, v)| format!("{k}={}", v.replace('\t', " "))).collect::<Vec<_>>().join("\t"));
    // Four different processes: host, executor, two recoveries.
    let pids = [r.host_pid.clone(), r.exec_pid.map(|p| p.to_string()).unwrap_or_default(), pid1.clone(), pid2.clone()];
    assert!(pids.iter().all(|p| !p.is_empty()) && (0..4).all(|i| (i + 1..4).all(|j| pids[i] != pids[j])), "{tag}: processes {pids:?}");
    // Two recoveries read the same; recovery hands nothing over again.
    assert_eq!(first.split('\t').skip(1).collect::<Vec<_>>(), second.split('\t').skip(1).collect::<Vec<_>>(), "{tag}: the second recovery changed something");
    assert_eq!(after, handed, "{tag}: a recovery reached a stand-in");
    // What a stand-in received is never read back as "not submitted".
    for t in &db.tasks {
        for a in &t.actions {
            let i = if a.kind.starts_with("mail") { 1 } else { 0 };
            if handed[i] > 0 { assert!(!matches!(a.state, ActState::NotSubmitted | ActState::Prepared), "{tag}: {} reached the stand-in but reads {:?}", a.kind, a.state); }
            if a.state == ActState::NotSubmitted { assert_eq!(handed[i], 0, "{tag}: {} reads not submitted but the stand-in has it", a.kind); }
            assert!(handed[i] <= 1, "{tag}: {} handed over {} times", a.kind, handed[i]);
        }
    }
    assert_eq!(handed.iter().copied().max().unwrap_or(0) <= 1, true, "{tag}: a duplicate delivery {handed:?}");
    // The root original: exactly one row once committed, never two.
    assert_eq!(db.records, want.records, "{tag}");
    assert_eq!(db.markers, want.records, "{tag}");
    assert_eq!((task_str(&db).as_str(), handed), (want.task, want.received), "{tag}: {:?}", r.lines);
    // A read-only look while the host is alive changes nothing it later writes.
    if then == "reopen" { assert!(r.peek.as_deref().map_or(false, |p| !p.contains("restarted")), "{tag}: {:?}", r.peek); }
    let _ = std::fs::remove_dir_all(&dir);
}

fn both(f: impl Fn(&str)) { for w in ["1", "1.1"] { f(w); } }

// ---- one action (mail with a receipt)
#[test] fn p52_before_the_root_original_commits() { both(|w| case("mail-a", "approving", 1, "kill", w, Want { task: "无任务行", received: [0, 0], records: 0 }, "根原文提交前宿主被杀")); }
#[test] fn p52_after_the_root_original_commits() {
    both(|w| case("mail-b", "committed", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/approved/restarted", received: [0, 0], records: 1 }, "根原文已提交、未启动脚本：宿主被杀"));
    both(|w| case("mail-b-exit", "committed", 1, "exit", w, Want { task: "Stopped/CANCELLED/approved/restarted", received: [0, 0], records: 1 }, "根原文已提交：正常退出"));
}
#[test] fn p52_before_the_intent_is_durable() {
    both(|w| case("mail-c", "intent-write", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted mail.send:NotSubmitted", received: [0, 0], records: 1 }, "意图写入前：只有已准备行，证明未交出"));
    both(|w| case("mail-c-exit", "intent-write", 1, "exit", w, Want { task: "Stopped/CANCELLED/js/restarted mail.send:NotSubmitted", received: [0, 0], records: 1 }, "意图写入前：正常退出"));
}
#[test] fn p52_after_the_intent_is_durable() {
    both(|w| case("mail-d", "intent", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted mail.send:Unknown", received: [0, 0], records: 1 }, "意图已落盘、尚未交出：读作待核实，不读作未提交"));
    both(|w| case("mail-d-exit", "intent", 1, "exit", w, Want { task: "Stopped/CANCELLED/js/restarted mail.send:Unknown", received: [0, 0], records: 1 }, "意图已落盘：正常退出"));
}
#[test] fn p52_the_stand_in_has_it_and_no_receipt_is_durable() {
    both(|w| case("mail-e", "service-returned", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted mail.send:Unknown", received: [0, 1], records: 1 }, "替身已接收并在内存答复，回执未落盘"));
    both(|w| case("mail-silent-e", "service-returned", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted mail.send:Unknown", received: [0, 1], records: 1 }, "替身已接收、没有回执"));
    both(|w| case("mail-e-exit", "service-returned", 1, "exit", w, Want { task: "Stopped/CANCELLED/js/restarted mail.send:Unknown", received: [0, 1], records: 1 }, "替身已接收：正常退出"));
}
#[test] fn p52_the_receipt_is_durable_and_the_end_is_not() {
    both(|w| case("mail-f", "receipt", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted mail.send:Accepted", received: [0, 1], records: 1 }, "回执已落盘、终态未落盘"));
    both(|w| case("mail-f-exit", "receipt", 1, "exit", w, Want { task: "Stopped/CANCELLED/js/restarted mail.send:Accepted", received: [0, 1], records: 1 }, "回执已落盘：正常退出"));
    both(|w| case("mail-g", "settling", 1, "kill", w, Want { task: "Done/OK/js mail.send:Accepted", received: [0, 1], records: 1 }, "终态已落盘后宿主被杀"));
}
// ---- executor exit and a mere reopen, one action
#[test] fn p52_the_executor_dies_and_the_host_carries_on() {
    both(|w| case("mail-x-intent", "intent", 1, "kill-exec", w, Want { task: XEXEC_INTENT, received: [0, 1], records: 1 }, "意图已落盘时执行器被杀，宿主继续"));
    both(|w| case("mail-x-receipt", "receipt", 1, "kill-exec", w, Want { task: XEXEC_RECEIPT, received: [0, 1], records: 1 }, "回执已落盘时执行器被杀，宿主继续"));
}
#[test] fn p52_a_reopen_while_the_host_runs_changes_nothing() {
    both(|w| case("mail-r-intent", "intent", 1, "reopen", w, Want { task: "Done/OK/js mail.send:Accepted", received: [0, 1], records: 1 }, "意图已落盘时另一进程只读打开库"));
    both(|w| case("mail-r-receipt", "receipt", 1, "reopen", w, Want { task: "Done/OK/js mail.send:Accepted", received: [0, 1], records: 1 }, "回执已落盘时另一进程只读打开库"));
}
// ---- two actions: the first is handed over, the second intent cannot be stored
#[test] fn p52_two_actions_without_a_fault() { both(|w| case("two-ok", "", 1, "", w, Want { task: "Done/OK/js process.translate:Accepted mail.send:Accepted", received: [1, 1], records: 1 }, "对照：两个动作都完成")); }
#[test] fn p52_the_first_action_stands_when_the_second_intent_fails() {
    both(|w| case("two-refused", "", 1, "", w, Want { task: "Done/STORE_FAILED/js process.translate:Accepted mail.send:NotSubmitted", received: [1, 0], records: 1 }, "第二个动作意图写失败，运行正常结束"));
    both(|w| case("two-refused-kill", "intent-refused", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted process.translate:Accepted mail.send:NotSubmitted", received: [1, 0], records: 1 }, "第二个意图写失败后、终态前宿主被杀"));
    both(|w| case("two-refused-exit", "intent-refused", 1, "exit", w, Want { task: "Stopped/CANCELLED/js/restarted process.translate:Accepted mail.send:NotSubmitted", received: [1, 0], records: 1 }, "第二个意图写失败后正常退出"));
    both(|w| case("two-refused-settled", "settling", 1, "kill", w, Want { task: "Done/STORE_FAILED/js process.translate:Accepted mail.send:NotSubmitted", received: [1, 0], records: 1 }, "终态落盘后宿主被杀"));
}
#[test] fn p52_the_first_action_interrupted_in_a_two_action_run() {
    both(|w| case("two-first-e", "service-returned", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted process.translate:Unknown", received: [1, 0], records: 1 }, "首个动作替身已接收、回执未落盘"));
    both(|w| case("two-first-f", "receipt", 1, "kill", w, Want { task: "Stopped/DISCONNECTED/js/restarted process.translate:Accepted", received: [1, 0], records: 1 }, "首个动作回执已落盘、第二个未开始"));
}

// The executor dies after the host has a durable intent: the handover is the host's own step,
// so it still happens once and its receipt is recorded as it came; the run then ends
// DISCONNECTED when the host next talks to the executor. Nothing is handed over twice.
const XEXEC_INTENT: &str = "Done/DISCONNECTED/js mail.send:Accepted";
// The receipt row of a single action becomes durable in the run's last ledger sync, after the
// executor's result has already arrived; an executor that dies there has done its part, so the
// run ends OK with the receipt (the host's own terminal, C3).
const XEXEC_RECEIPT: &str = "Done/OK/js mail.send:Accepted";
