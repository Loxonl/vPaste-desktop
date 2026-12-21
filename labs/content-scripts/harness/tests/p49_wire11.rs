//! P49 (decision 2026-12-19): STORE_FAILED/call in the wire 1.1 experimental candidate. Only on
//! a path where both ends are confirmed by an explicit pairing test; wire 1 stays the default
//! and keeps E-P17-1 choice A (no illegal finish, STORE_FAILED/call and `withheld` on the
//! host's own record, the executor's channel closed). With the real QuickJS-NG child.
mod common;
use common::*;
use cs_contract::errors::{Code, Phase, WireVer};
use cs_contract::json::{encode_jcs, Json};
use cs_harness::wire11::{pair, Pairing};
use cs_harness::*;
use cs_services::Behavior;
use cs_tool::ToolScript;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A stand-in for an executor built before P49 (the acceptance layer also runs the real P46
/// binary): it has no `--wire-versions` (a usage error, as the old binary gives) and drops
/// `--wire`, so it serves the wire 1 table only.
fn old_exe(dir: &Path) -> PathBuf {
    // The acceptance layer points this at the real cs-executor built from P46-RC2.
    if let Some(real) = std::env::var_os("CS_OLD_EXECUTOR") { return PathBuf::from(real); }
    #[cfg(windows)]
    { wire_stub(dir, "old-executor", None, false, None) }
    #[cfg(not(windows))]
    {
        let p = dir.join("old-executor.sh");
        let real = exe();
        std::fs::write(&p, format!("#!/bin/sh\n# stand-in: executor without wire 1.1\nskip=0\nfor a do\n  shift\n  if [ \"$a\" = \"--wire-versions\" ]; then echo 'usage: --run-id <id> --build <id>' >&2; exit 64; fi\n  if [ \"$skip\" = 1 ]; then skip=0; continue; fi\n  if [ \"$a\" = \"--wire\" ]; then skip=1; continue; fi\n  set -- \"$@\" \"$a\"\ndone\nexec '{}' \"$@\"\n", real.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
}

struct R { o: Outcome, calls: [u32; 3], withheld: Option<String>, journal: String, view: String, exit: Option<i64>, diag: Vec<String>, wire: String }

fn go(dir: &Path, k: &Combo, exe: &Path, pairing: Option<&Pairing>, set: impl FnOnce(&mut Live<Child>)) -> R {
    let mut l = match pairing { Some(_) => Live::spawn_fresh_paired(exe, dir, &k.case, k.fault, &mut cs_harness::ids::OsIds::default(), pairing), None => Live::spawn_fresh(exe, dir, &k.case, k.fault, &mut cs_harness::ids::OsIds::default()) }.unwrap();
    let wire = l.host.wire().as_str().to_string();
    set(&mut l);
    let o = run_case(&mut l, &k.pkg, &k.case);
    let calls = l.adapter_calls();
    let withheld = l.withheld_terminal.map(|e| format!("{}/{}", e.code.as_str(), e.phase.as_str()));
    let exit = l.exec.evidence().get("exit").and_then(Json::as_int);
    let diag = l.exec.diagnostics();
    drop(l);
    let journal = task_str(&read_db(dir, false));
    let view = recovery_view(&read_db(dir, true));
    R { o, calls, withheld, journal, view, exit, diag, wire }
}
fn tool_combo() -> Combo { let mut k = combo("not-taken"); k.case.tool = Some(ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: Vec::new() }); k }
fn translate() -> Combo { Combo { pkg: translate_pkg(), case: translate_case("p49-tr", Behavior::Answer), fault: None, store: StoreFirst::Nothing } }
fn refuse_intent(l: &mut Live<Child>) { l.refuse_writes = vec!["pending"]; }

#[test]
fn p49_pairing_confirms_only_an_executor_that_serves_1_1() {
    let d = fresh("p49-pair");
    let new = pair(&exe());
    assert!(new.confirmed && new.probed && new.probe_exit == Some(0) && new.probe_finish_seen, "{}", encode_jcs(&new.to_json()));
    assert!(new.versions.split_whitespace().any(|v| v == "1.1-lab"));
    let old = pair(&old_exe(&d));
    // The query fails, so no probe run is made and no 1.1 code is ever sent to it.
    assert!(!old.confirmed && !old.probed && old.versions.is_empty(), "{}", encode_jcs(&old.to_json()));
    assert_eq!(Pairing::wire_for(Some(&new), &exe()), WireVer::V11Lab);
    assert_eq!(Pairing::wire_for(Some(&old), &old_exe(&d)), WireVer::V1);
    assert_eq!(Pairing::wire_for(None, &exe()), WireVer::V1, "no pairing: wire 1");
    assert_eq!(Pairing::wire_for(Some(&new), &old_exe(&d)), WireVer::V1, "a pairing belongs to one binary");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p49_four_host_and_executor_combinations() {
    let d0 = fresh("p49-combos");
    let old = old_exe(&d0);
    let paired_new = pair(&exe());
    let paired_old = pair(&old);
    let mut views = vec![];
    for (host_new, exec_new) in [(true, true), (true, false), (false, true), (false, false)] {
        let tag = format!("p49-h{}-j{}", if host_new { "new" } else { "old" }, if exec_new { "new" } else { "old" });
        let dir = fresh(&tag);
        let x = if exec_new { exe() } else { old.clone() };
        let p = if !host_new { None } else if exec_new { Some(&paired_new) } else { Some(&paired_old) };
        let r = go(&dir, &combo("mail-accepted"), &x, p, refuse_intent);
        println!("P49\t{tag}\twire={}\tend={}\tfinish={}\twithheld={:?}\texit={:?}\tcalls={:?}\tjournal={}\tview={}", r.wire, r.o.end, host_finished(&r.o), r.withheld, r.exit, r.calls, r.journal, r.view);
        // In every combination: nothing handed over, one end, read as 未提交, never retried.
        assert_eq!(r.calls, [0, 0, 0], "{tag}");
        assert_eq!((r.o.end.as_str(), r.o.delivery), ("STORE_FAILED", "none"), "{tag}");
        let e = r.o.error.unwrap();
        assert_eq!((e.code, e.phase), (Code::StoreFailed, Phase::Call), "{tag}");
        assert!(r.journal.starts_with("Done/STORE_FAILED/") && r.journal.matches("STORE_FAILED").count() == 1, "{tag}: {}", r.journal);
        assert!(!r.journal.contains("DISCONNECTED") && !r.view.contains("DISCONNECTED"), "{tag}");
        assert!(r.view.contains("未提交") && !r.view.contains("不确定"), "{tag}: {}", r.view);
        if host_new && exec_new {
            // 1.1 path: an ordinary finish carries STORE_FAILED/call; J ends cleanly.
            assert_eq!(r.wire, "1.1-lab");
            assert!(host_finished(&r.o) && r.withheld.is_none(), "{tag}");
            assert_eq!(r.exit, Some(0), "{tag}: {:?}", r.diag);
            assert!(r.diag.iter().any(|l| l.contains("recv kind=finish end=STORE_FAILED")), "{:?}", r.diag);
        } else {
            // wire 1 (choice A): no frame, withheld on the host, J sees EOF.
            assert_eq!(r.wire, "1");
            assert!(!host_finished(&r.o), "{tag}: no 1.1 code without a confirmed pairing");
            assert_eq!(r.withheld.as_deref(), Some("STORE_FAILED/call"), "{tag}");
            assert!(!r.diag.iter().any(|l| l.contains("recv kind=finish")), "{tag}: {:?}", r.diag);
        }
        views.push(r.view);
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(views.windows(2).all(|w| w[0] == w[1]), "the user reads the same in all four: {views:?}");
    std::fs::remove_dir_all(&d0).unwrap();
}

#[test]
fn p49_the_new_code_without_pairing_would_close_an_old_executor() {
    // Why the pairing matters: a host that sent the 1.1 code to an old executor (here forced,
    // bypassing the pairing) makes it refuse the frame and close. Nothing was handed over.
    let dir = fresh("p49-forced");
    let old = old_exe(&dir);
    let k = combo("mail-accepted");
    let ids = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap();
    let mut l = Live::with_ids(Child::spawn(&old, &ids.run_id, BUILD, None), &dir, &k.case, ids);
    l.host.set_wire(WireVer::V11Lab);
    refuse_intent(&mut l);
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!(l.adapter_calls(), [0, 0, 0]);
    assert!(host_finished(&o));
    assert_eq!(l.exec.evidence().get("exit").and_then(Json::as_int), Some(2), "{:?}", l.exec.diagnostics());
    assert!(l.exec.diagnostics().iter().any(|x| x.contains("refused host frame (shape)")), "{:?}", l.exec.diagnostics());
    drop(l);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn p49_every_gated_handover_gets_the_1_1_end_and_zero_adapter_calls() {
    let p = pair(&exe());
    for (tag, k, idx) in [("p49-mail", combo("mail-accepted"), 1usize), ("p49-translate", translate(), 0), ("p49-tool", tool_combo(), 2)] {
        let dir = fresh(tag);
        let r = go(&dir, &k, &exe(), Some(&p), refuse_intent);
        assert_eq!(r.calls[idx], 0, "{tag}");
        assert_eq!(r.o.end, "STORE_FAILED", "{tag}");
        assert!(host_finished(&r.o) && r.withheld.is_none() && r.exit == Some(0), "{tag}");
        assert!(r.view.contains("未提交"), "{tag}: {}", r.view);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn p49_the_script_cannot_catch_the_end_and_go_on() {
    let dir = fresh("p49-catch");
    let mut k = combo("mail-accepted");
    // The script wraps the send and, on any failure, asks again and tries a second send.
    k.pkg = k.pkg.replace("  const receipt = await ctx.mail.send({", "  let receipt;\n  try {\n  receipt = await ctx.mail.send({")
        .replace("    subject: \"分享文字\", body: ctx.input.text, attachments: []\n  });", "    subject: \"分享文字\", body: ctx.input.text, attachments: []\n  });\n  } catch (e) {\n    await ctx.ui.ask({ title: \"再试一次\", fields: [{ key: \"again\", label: \"再试\", type: \"text\", required: true }] });\n    receipt = await ctx.mail.send({ service: \"mail.demo\", to: [\"b@example.invalid\"], cc: [], bcc: [], subject: \"重发\", body: ctx.input.text, attachments: [] });\n  }");
    assert!(k.pkg.contains("catch (e)"), "the probe really wraps the send");
    let r = go(&dir, &k, &exe(), Some(&pair(&exe())), refuse_intent);
    assert_eq!(r.calls, [0, 0, 0], "no send, no second send");
    assert_eq!(r.o.asks, 1, "the catch branch never ran: no second ask");
    assert_eq!(r.o.late_bytes_discarded, 0, "J sent nothing after finish");
    assert_eq!((r.o.end.as_str(), r.exit), ("STORE_FAILED", Some(0)));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn p49_cancel_revoke_and_a_real_timeout_keep_their_codes() {
    let p = pair(&exe());
    for (e, code) in [(WaitEvent::Cancel, "CANCELLED"), (WaitEvent::Revoke, "REVOKED")] {
        let dir = fresh(&format!("p49-arb-{code}"));
        let r = go(&dir, &combo("mail-accepted"), &exe(), Some(&p), |l| l.handover_event = Some((1, e)));
        assert_eq!((r.o.end.as_str(), r.calls[1]), (code, 0));
        assert!(host_finished(&r.o) && r.withheld.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
    // A write lock held past the run's own deadline: TIMEOUT, not STORE_FAILED; nothing handed over.
    let dir = fresh("p49-deadline");
    let mut k = combo("mail-accepted");
    k.case.run_ms = 700;
    let db = dir.join("history.sqlite");
    let holder: std::sync::Arc<std::sync::Mutex<Option<std::thread::JoinHandle<()>>>> = Default::default();
    let slot = holder.clone();
    let r = go(&dir, &k, &exe(), Some(&p), move |l| {
        let mut done = false;
        l.hook = Some(Box::new(move |pt| {
            if pt != "intent-write" || done { return; }
            done = true;
            let (tx, rx) = std::sync::mpsc::channel();
            let db = db.clone();
            let t = std::thread::spawn(move || {
                let c = rusqlite::Connection::open(&db).unwrap();
                c.execute_batch("BEGIN IMMEDIATE").unwrap();
                tx.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(3000));
                c.execute_batch("ROLLBACK").unwrap();
            });
            rx.recv().unwrap();
            *slot.lock().unwrap() = Some(t);
        }));
    });
    if let Some(t) = holder.lock().unwrap().take() { t.join().unwrap(); }
    assert_eq!((r.o.end.as_str(), r.calls[1]), ("TIMEOUT", 0));
    assert!(host_finished(&r.o) && r.withheld.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn p49_handed_over_without_a_receipt_stays_uncertain_and_is_not_resent() {
    let dir = fresh("p49-silent");
    let r = go(&dir, &combo("taken-no-receipt"), &exe(), Some(&pair(&exe())), |_| {});
    assert_eq!(r.calls[1], 1, "handed over once, never again");
    assert!(r.withheld.is_none());
    assert!(!r.view.contains("未提交") && (r.view.contains("待确认") || r.view.contains("不确定")), "{}", r.view);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Translate, then ask, then mail: two delegated actions in one run.
fn two_actions() -> Combo {
    let m = r#"{"id":"lab.translate-then-mail","name":"翻译后发送","description":"先翻译再发送（实验）","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"mailReceipt","permissions":[{"op":"ui"},{"op":"process.translate","service":"translate.demo","types":["text"],"credential":"token"},{"op":"mail.send","service":"mail.demo","types":["text"],"credential":"account"}],"settings":[{"key":"token","label":"翻译服务凭据","type":"secret","required":true},{"key":"account","label":"邮箱账号凭据","type":"secret","required":true}],"dependencies":[],"assets":[]}"#;
    let body = r#"  const text = await ctx.process.translate({ service: "translate.demo", text: ctx.input.text, to: "en" });
  const draft = await ctx.ui.ask({ title: "填写草稿", fields: [{ key: "recipient", label: "收件地址", type: "text", required: true }] });
  const receipt = await ctx.mail.send({ service: "mail.demo", to: [draft.recipient], cc: [], bcc: [], subject: "分享文字", body: text, attachments: [] });
  return { type: "receipt", receipt };"#;
    let mut c = translate_case("p49-two", Behavior::Answer);
    c.mail = Some(Behavior::Answer);
    c.answers = vec![Answer::Submit(Json::str("once")), Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))];
    c.previews = vec![PreviewAct::Confirm];
    c.bind = vec!["token".into(), "account".into()];
    Combo { pkg: format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n"), case: c, fault: None, store: StoreFirst::Nothing }
}

#[test]
fn p49_first_action_handed_over_second_intent_fails_keeps_each_result() {
    let k = two_actions();
    // Control: without a fault both actions go through.
    let dir = fresh("p49-two-ok");
    let ok = go(&dir, &k, &exe(), Some(&pair(&exe())), |_| {});
    assert_eq!((ok.o.end.as_str(), ok.calls), ("OK", [1, 1, 0]), "{:?}", ok.o.stages);
    std::fs::remove_dir_all(&dir).unwrap();
    for paired in [true, false] {
        let tag = if paired { "p49-two-1.1" } else { "p49-two-wire1" };
        let dir = fresh(tag);
        let p = pair(&exe());
        let r = go(&dir, &k, &exe(), paired.then_some(&p), |l| l.refuse_pending_from = Some(2));
        println!("P49\t{tag}\tend={}\tcalls={:?}\tjournal={}\tview={}", r.o.end, r.calls, r.journal, r.view);
        assert_eq!(r.calls, [1, 0, 0], "{tag}: translate handed over once, mail never");
        assert_eq!(r.o.end, "STORE_FAILED", "{tag}");
        assert_eq!(host_finished(&r.o), paired, "{tag}");
        // Per action: the translation keeps its confirmed result, the mail was not submitted.
        assert!(r.journal.contains("process.translate:Accepted"), "{tag}: {}", r.journal);
        assert!(r.journal.contains("mail.send:Prepared") || r.journal.contains("mail.send:NotSubmitted"), "{tag}: {}", r.journal);
        // The run as a whole is not shown as 未提交.
        let task_line = r.view.split(" | ").next().unwrap();
        assert!(!task_line.contains("未提交"), "{tag}: {}", r.view);
        assert!(task_line.contains("见下方各项"), "{tag}: {task_line}");
        assert!(r.view.contains("明确成功") && r.view.contains("已准备"), "{tag}: {}", r.view);
        // Effects as the task window gets them: one accepted, one not submitted.
        println!("P49\t{tag}\teffects={:?}", r.o.effects);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn p49_restart_reads_the_same_as_the_session() {
    // After a 1.1 STORE_FAILED/call and after the two-action case, a fresh process reading the
    // library (recovery) shows exactly what the session showed: no DISCONNECTED, no 不确定.
    let p = pair(&exe());
    for (tag, k, two) in [("p49-restart-one", combo("mail-accepted"), false), ("p49-restart-two", two_actions(), true)] {
        let dir = fresh(tag);
        let r = go(&dir, &k, &exe(), Some(&p), |l| if two { l.refuse_pending_from = Some(2) } else { refuse_intent(l) });
        let again = recovery_view(&read_db(&dir, true));
        assert_eq!(again, r.view, "{tag}: a second recovery changes nothing");
        assert!(!again.contains("不确定") && !again.contains("DISCONNECTED"), "{tag}: {again}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn p49_the_session_note_keeps_the_earlier_action_when_the_end_row_is_lost_too() {
    // Second intent refused and the end row cannot be written either: the session's own note
    // (P18-02) is all the user sees until a restart. It must not say the whole run handed
    // nothing over when the translation was already confirmed.
    for paired in [true, false] {
        let dir = fresh(if paired { "p49-note-1.1" } else { "p49-note-wire1" });
        let p = pair(&exe());
        let k = two_actions();
        let mut l = match paired { true => Live::spawn_fresh_paired(&exe(), &dir, &k.case, None, &mut cs_harness::ids::OsIds::default(), Some(&p)), false => Live::spawn_fresh(&exe(), &dir, &k.case, None, &mut cs_harness::ids::OsIds::default()) }.unwrap();
        l.refuse_pending_from = Some(2);
        l.refuse_writes = vec!["status"];
        let o = run_case(&mut l, &k.pkg, &k.case);
        let note = l.session_note().unwrap_or_default();
        println!("P49NOTE\tpaired={paired}\tend={}\tcalls={:?}\tnote={note}", o.end, l.adapter_calls());
        assert_eq!(l.adapter_calls(), [1, 0, 0]);
        assert!(note.contains("已交出的") || note.contains("已确认受理") || note.contains("先前"), "the note keeps the earlier action: {note}");
        assert!(!note.starts_with("未交出（未发送 / 未执行），因为记录无法保存"), "not the whole run: {note}");
        drop(l);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
