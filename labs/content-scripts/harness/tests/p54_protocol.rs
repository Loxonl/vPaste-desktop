//! P54 (decision 2026-12-20): wire 1.1-lab stays behind the explicit pairing; the formal
//! handshake, the SDK, the manifest format and the default wire 1 do not change. This file
//! checks the pairing against executors that do not declare a version, declare an unknown
//! one, claim 1.1 but fail the probe, pass it, or change after pairing; that an old end never
//! gets the new frame in a real run and that a run is never re-run on another table; and it
//! puts the P52 faults on both tables side by side. Real QuickJS-NG child; with
//! $CS_OLD_EXECUTOR the "undeclared" executor is the real P46-RC2 binary.
mod common;
use common::*;
use cs_contract::errors::WireVer;
use cs_contract::json::{encode_jcs, Json};
use cs_harness::wire11::{file_sha256, pair, Pairing};
use cs_harness::*;
use cs_services::Behavior;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A stand-in executor: a wrapper around the real one. `versions` is what it answers to
/// `--wire-versions` (None: it does not know the flag, as the P46 binary); `keep_wire` passes
/// `--wire` on (false: dropped, so it serves the wire 1 table only); `fault` is added to every
/// run it starts.
fn wrapper(dir: &Path, name: &str, versions: Option<&str>, keep_wire: bool, fault: Option<&str>) -> PathBuf {
    if name == "undeclared" { if let Some(real) = std::env::var_os("CS_OLD_EXECUTOR") { return PathBuf::from(real); } }
    #[cfg(windows)]
    { wire_stub(dir, name, versions, keep_wire, fault) }
    #[cfg(not(windows))]
    {
        let p = dir.join(format!("{name}.sh"));
        let ver = match versions { None => "echo 'usage: --run-id <id> --build <id>' >&2; exit 64".to_string(), Some(v) => format!("echo '{v}'; exit 0") };
        let drop_wire = if keep_wire { "" } else { "  if [ \"$a\" = \"--wire\" ]; then skip=1; continue; fi\n" };
        let extra = fault.map(|f| format!(" --fault {f}")).unwrap_or_default();
        std::fs::write(&p, format!("#!/bin/sh\n# stand-in executor: {name}\nskip=0\nfor a do\n  shift\n  if [ \"$a\" = \"--wire-versions\" ]; then {ver}; fi\n  if [ \"$skip\" = 1 ]; then skip=0; continue; fi\n{drop_wire}  set -- \"$@\" \"$a\"\ndone\nexec '{}' \"$@\"{extra}\n", exe().display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
}

struct R { end: String, finish: bool, withheld: Option<String>, exit: Option<i64>, calls: [u32; 3], journal: String, view: String, note: String, diag: Vec<String>, wire: String }

fn go(dir: &Path, k: &Combo, x: &Path, pairing: Option<&Pairing>, set: impl FnOnce(&mut Live<Child>)) -> R {
    let mut l = match pairing { Some(_) => Live::spawn_fresh_paired(x, dir, &k.case, k.fault, &mut cs_harness::ids::OsIds::default(), pairing), None => Live::spawn_fresh(x, dir, &k.case, k.fault, &mut cs_harness::ids::OsIds::default()) }.unwrap();
    let wire = l.host.wire().as_str().to_string();
    set(&mut l);
    let o = run_case(&mut l, &k.pkg, &k.case);
    let ev = l.exec.evidence();
    let r = R {
        end: o.error.map(|e| format!("{}/{}", e.code.as_str(), e.phase.as_str())).unwrap_or_else(|| o.end.clone()),
        finish: host_finished(&o), withheld: l.withheld_terminal.map(|e| format!("{}/{}", e.code.as_str(), e.phase.as_str())),
        exit: ev.get("exit").and_then(Json::as_int), calls: l.adapter_calls(), journal: String::new(), view: String::new(),
        note: l.session_note().unwrap_or_default(), diag: l.exec.diagnostics(), wire,
    };
    drop(l);
    R { journal: task_str(&read_db(dir, false)), view: recovery_view(&read_db(dir, true)), ..r }
}
fn refuse_intent(l: &mut Live<Child>) { l.refuse_writes = vec!["pending"]; }
fn got_new_frame(diag: &[String]) -> bool { diag.iter().any(|l| l.contains("recv kind=finish end=STORE_FAILED")) }

#[test]
fn p54_pairing_outcomes_and_what_a_real_run_then_sends() {
    let d = fresh("p54-pair");
    let new = exe();
    let cases: Vec<(&str, PathBuf, bool, bool)> = vec![
        // name, executor, probed, confirmed
        ("undeclared", wrapper(&d, "undeclared", None, false, None), false, false),
        ("unknown-version", wrapper(&d, "unknown-version", Some("1 2.0"), false, None), false, false),
        ("empty-answer", wrapper(&d, "empty-answer", Some(""), false, None), false, false),
        ("claims-1.1-serves-1", wrapper(&d, "claims-1.1-serves-1", Some("1 1.1-lab"), false, None), true, false),
        ("claims-1.1-crashes", wrapper(&d, "claims-1.1-crashes", Some("1 1.1-lab"), true, Some("exit-after-start")), true, false),
        ("new", new.clone(), true, true),
    ];
    for (name, x, probed, confirmed) in &cases {
        let p = pair(x);
        println!("P54\tpair\t{name}\t{}", encode_jcs(&p.to_json()));
        assert_eq!((p.probed, p.confirmed), (*probed, *confirmed), "{name}: {}", encode_jcs(&p.to_json()));
        let want = if *confirmed { WireVer::V11Lab } else { WireVer::V1 };
        assert_eq!(Pairing::wire_for(Some(&p), x), want, "{name}");
        // A real run with whatever the pairing gave: an executor that is not confirmed never
        // gets the new code; the host keeps STORE_FAILED/call to itself and hands nothing over.
        let dir = fresh(&format!("p54-run-{name}"));
        let r = go(&dir, &combo("mail-accepted"), x, Some(&p), refuse_intent);
        println!("P54\trun\t{name}\twire={}\tend={}\tfinish={}\twithheld={:?}\texit={:?}\tcalls={:?}\tjournal={}", r.wire, r.end, r.finish, r.withheld, r.exit, r.calls, r.journal);
        assert_eq!(r.calls, [0, 0, 0], "{name}");
        // The crashing stand-in also crashes in the real run, before any action is asked for.
        let want_journal = if *name == "claims-1.1-crashes" { "Done/DISCONNECTED/delegated" } else { "Done/STORE_FAILED/js mail.send:NotSubmitted" };
        assert_eq!(r.journal, want_journal, "{name}");
        if *confirmed {
            assert!(r.wire == "1.1-lab" && r.finish && r.withheld.is_none() && got_new_frame(&r.diag) && r.exit == Some(0), "{name}: {:?}", r.diag);
        } else if *name == "claims-1.1-crashes" {
            assert!(r.wire == "1" && !r.finish && r.withheld.is_none() && !got_new_frame(&r.diag) && r.exit == Some(86), "{name}: {:?}", r.diag);
        } else {
            assert_eq!(r.wire, "1", "{name}");
            assert!(!r.finish && r.withheld.as_deref() == Some("STORE_FAILED/call") && !got_new_frame(&r.diag), "{name}: {:?}", r.diag);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p54_a_pairing_lapses_when_the_executor_changes() {
    let d = fresh("p54-lapse");
    let x = d.join(format!("cs-executor-copy{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(exe(), &x).unwrap();
    let p = pair(&x);
    assert!(p.confirmed);
    assert_eq!(Pairing::wire_for(Some(&p), &x), WireVer::V11Lab);
    // The file at the same path is replaced by an executor that serves wire 1 only.
    let old = wrapper(&d, "replacement", None, false, None);
    std::fs::copy(&old, &x).unwrap();
    assert_ne!(file_sha256(&x).unwrap(), p.exe_sha256);
    assert_eq!(Pairing::wire_for(Some(&p), &x), WireVer::V1, "the pairing belongs to the old bytes");
    let dir = fresh("p54-lapse-run");
    let r = go(&dir, &combo("mail-accepted"), &x, Some(&p), refuse_intent);
    assert_eq!(r.wire, "1");
    assert!(!r.finish && !got_new_frame(&r.diag) && r.calls == [0, 0, 0], "{:?}", r.diag);
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&d).unwrap();
}

/// No downgrade by re-running: the code table is fixed before hello, and a run has one
/// executor. A run that the executor refuses ends there; it is not started again on wire 1.
#[test]
#[should_panic(expected = "the code table is fixed before hello")]
fn p54_the_table_cannot_change_once_a_session_has_started() {
    let ids = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap();
    let mut n = 0u32;
    let mut h = cs_wire::session::Host::new(&ids.run_id, BUILD, &ids.challenge, Box::new(move || { n += 1; format!("{:032x}", n) }));
    let _ = h.hello();
    h.set_wire(WireVer::V11Lab);
}
#[test]
fn p54_a_refused_run_is_not_run_again_on_another_table() {
    // Forced (bypassing the pairing) onto an executor that serves wire 1: it refuses the frame,
    // the run ends, and the library holds one task from one executor.
    let d = fresh("p54-forced");
    let old = wrapper(&d, "undeclared", None, false, None);
    let k = combo("mail-accepted");
    let ids = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap();
    let mut l = Live::with_ids(Child::spawn(&old, &ids.run_id, BUILD, None), &d, &k.case, ids);
    l.host.set_wire(WireVer::V11Lab);
    refuse_intent(&mut l);
    let o = run_case(&mut l, &k.pkg, &k.case);
    let ev = l.exec.evidence();
    assert_eq!(ev.get("exit").and_then(Json::as_int), Some(2));
    assert_eq!(l.adapter_calls(), [0, 0, 0]);
    drop(l);
    let db = read_db(&d, true);
    assert_eq!(db.tasks.len(), 1, "one run, one task row");
    assert_eq!(o.end, "STORE_FAILED");
    std::fs::remove_dir_all(&d).unwrap();
}

/// The P52 faults on both tables. The user's record and reading must be the same on wire 1 and
/// 1.1; only the store failure before a handover differs on the wire (1.1: an ordinary finish
/// and exit 0; wire 1: no frame, withheld, the executor closed).
#[test]
fn p54_faults_side_by_side_on_wire_1_and_1_1() {
    let p = pair(&exe());
    assert!(p.confirmed);
    type Setup = Box<dyn Fn(&Path) -> (Combo, Box<dyn FnOnce(&mut Live<Child>)>)>;
    let lock_past_deadline = |db: PathBuf| -> Box<dyn FnOnce(&mut Live<Child>)> {
        Box::new(move |l: &mut Live<Child>| {
            let mut done = false;
            l.hook = Some(Box::new(move |pt| {
                if pt != "intent-write" || done { return; }
                done = true;
                let (tx, rx) = std::sync::mpsc::channel();
                let db = db.clone();
                std::thread::spawn(move || {
                    let c = rusqlite::Connection::open(&db).unwrap();
                    c.execute_batch("BEGIN IMMEDIATE").unwrap();
                    tx.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(3000));
                    c.execute_batch("ROLLBACK").unwrap();
                });
                rx.recv().unwrap();
            }));
        })
    };
    let faults: Vec<(&str, &str, Setup)> = vec![
        ("取消（交出前）", "CANCELLED", Box::new(|_| (combo("mail-accepted"), Box::new(|l: &mut Live<Child>| l.handover_event = Some((1, WaitEvent::Cancel)))))),
        ("撤销（交出前）", "REVOKED", Box::new(|_| (combo("mail-accepted"), Box::new(|l: &mut Live<Child>| l.handover_event = Some((1, WaitEvent::Revoke)))))),
        ("真正超时（写锁拖过运行截止）", "TIMEOUT", Box::new(move |d| { let mut k = combo("mail-accepted"); k.case.run_ms = 700; (k, lock_past_deadline(d.join("history.sqlite"))) })),
        ("交出前记录失败（单动作）", "STORE_FAILED", Box::new(|_| (combo("mail-accepted"), Box::new(refuse_intent)))),
        ("交出后无回执（结果未知）", "EFFECT_UNKNOWN", Box::new(|_| (combo("taken-no-receipt"), Box::new(|_: &mut Live<Child>| {})))),
        ("第二个动作记录失败（多动作）", "STORE_FAILED", Box::new(|_| (two_actions(), Box::new(|l: &mut Live<Child>| l.refuse_pending_from = Some(2))))),
    ];
    for (name, code, setup) in &faults {
        let mut rows = vec![];
        for paired in [false, true] {
            let dir = fresh(&format!("p54-f-{code}-{paired}-{}", name.len()));
            let (k, set) = setup(&dir);
            let r = go(&dir, &k, &exe(), paired.then_some(&p), set);
            println!("P54\tfault\t{name}\twire={}\tend={}\tfinish={}\twithheld={:?}\texit={:?}\tcalls={:?}\tjournal={}\tview={}\tnote={}", r.wire, r.end, r.finish, r.withheld, r.exit, r.calls, r.journal, r.view, r.note);
            assert!(r.end.starts_with(code), "{name} wire {}: {}", r.wire, r.end);
            rows.push(r);
            std::fs::remove_dir_all(&dir).unwrap();
        }
        let (w1, w11) = (&rows[0], &rows[1]);
        assert_eq!((w1.wire.as_str(), w11.wire.as_str()), ("1", "1.1-lab"));
        // Same for the user on both tables: record, recovery reading, session note, handovers.
        assert_eq!((&w1.end, &w1.journal, &w1.view, &w1.note, w1.calls), (&w11.end, &w11.journal, &w11.view, &w11.note, w11.calls), "{name}");
        if *code == "STORE_FAILED" {
            assert!(!w1.finish && w1.withheld.as_deref() == Some("STORE_FAILED/call") && !got_new_frame(&w1.diag), "{name}: wire 1 keeps it to the host");
            assert!(w11.finish && w11.withheld.is_none() && got_new_frame(&w11.diag) && w11.exit == Some(0), "{name}: 1.1 ends the executor cleanly");
        } else {
            // Every other end is an ordinary finish on both tables.
            assert!(w1.finish && w11.finish && w1.withheld.is_none() && w11.withheld.is_none(), "{name}");
            assert_eq!(w1.exit, w11.exit, "{name}");
        }
    }
}

fn two_actions() -> Combo {
    let m = r#"{"id":"lab.translate-then-mail","name":"翻译后发送","description":"先翻译再发送（实验）","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"mailReceipt","permissions":[{"op":"ui"},{"op":"process.translate","service":"translate.demo","types":["text"],"credential":"token"},{"op":"mail.send","service":"mail.demo","types":["text"],"credential":"account"}],"settings":[{"key":"token","label":"翻译服务凭据","type":"secret","required":true},{"key":"account","label":"邮箱账号凭据","type":"secret","required":true}],"dependencies":[],"assets":[]}"#;
    let body = r#"  const text = await ctx.process.translate({ service: "translate.demo", text: ctx.input.text, to: "en" });
  const draft = await ctx.ui.ask({ title: "填写草稿", fields: [{ key: "recipient", label: "收件地址", type: "text", required: true }] });
  const receipt = await ctx.mail.send({ service: "mail.demo", to: [draft.recipient], cc: [], bcc: [], subject: "分享文字", body: text, attachments: [] });
  return { type: "receipt", receipt };"#;
    let mut c = translate_case("p54-two", Behavior::Answer);
    c.mail = Some(Behavior::Answer);
    c.answers = vec![Answer::Submit(Json::str("once")), Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = vec![PreviewAct::Confirm];
    c.bind = vec!["token".into(), "account".into()];
    Combo { pkg: format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n"), case: c, fault: None, store: StoreFirst::Nothing }
}
