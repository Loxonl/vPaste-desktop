//! P17: the intent of every handover (mail, online processing, local tool) is durable before
//! the adapter is called. Each fake counts its own invocations (`calls`), independent of the
//! host's ledger and journal; that count is the evidence, not the action state.
mod common;
use common::*;
use cs_contract::errors::{allowed, Code, Phase};
use cs_harness::*;
use cs_services::Behavior;
use cs_tool::ToolScript;

struct R { o: Outcome, calls: [u32; 3], withheld: Option<String>, journal: String, recovered: String, refused: Vec<&'static str> }

fn go(tag: &str, k: &Combo, refuse: &[&'static str], event: Option<(u32, WaitEvent)>) -> R {
    let dir = fresh(tag);
    let (mut l, _) = live_fresh(&dir, k);
    l.refuse_writes = refuse.to_vec();
    l.handover_event = event;
    let o = run_case(&mut l, &k.pkg, &k.case);
    let calls = l.adapter_calls();
    let withheld = l.withheld_terminal.map(|e| format!("{}/{}", e.code.as_str(), e.phase.as_str()));
    let refused = l.journal_errors.clone();
    drop(l);
    let journal = task_str(&read_db(&dir, false));
    let recovered = task_str(&read_db(&dir, true));
    std::fs::remove_dir_all(&dir).unwrap();
    println!("P17\t{tag}\tend={}\tdelivery={}\teffects={:?}\tcalls={calls:?}\twithheld={withheld:?}\trefused={refused:?}\tjournal={journal}\trecovered={recovered}", o.end, o.delivery, o.effects);
    R { o, calls, withheld, journal, recovered, refused }
}
fn tool_combo(script: ToolScript) -> Combo { let mut k = combo("not-taken"); k.case.tool = Some(script); k }
fn ok_tool() -> ToolScript { ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: Vec::new() } }
/// Nothing illegal ever travels on the wire, whatever the host recorded.
fn wire_legal(r: &R) {
    if let Some(e) = &r.o.error { if !allowed(e.phase, e.code) { assert!(!host_finished(&r.o), "an illegal pair never goes into a finish frame"); } }
}

#[test]
fn p17_mail_matrix() {
    // Prepared row refused: display only, the send goes ahead once.
    let r = go("p17-mail-prepared", &combo("mail-accepted"), &["prepared"], None);
    assert_eq!((r.o.end.as_str(), r.calls[1]), ("OK", 1));
    // Pending refused: never handed over, adapter never called.
    let r = go("p17-mail-pending", &combo("mail-accepted"), &["pending"], None);
    assert_eq!((r.o.end.as_str(), r.o.delivery, r.calls[1]), ("STORE_FAILED", "none", 0));
    assert_eq!(r.o.effects, vec!["notSubmitted".to_string()]);
    assert_eq!(r.withheld.as_deref(), Some("STORE_FAILED/call"));
    assert!(!host_finished(&r.o), "no finish frame for a terminal wire 1 cannot carry");
    assert!(r.refused.contains(&"intent"));
    assert!(r.journal.contains("mail.send:NotSubmitted") && r.journal.contains("STORE_FAILED"), "{}", r.journal);
    assert!(r.recovered.contains("mail.send:NotSubmitted"), "{}", r.recovered);
    wire_legal(&r);
    // Same, with a double click on the confirmation: still zero.
    let mut k = combo("mail-accepted");
    k.case.previews = vec![PreviewAct::DoubleConfirm];
    let r = go("p17-mail-pending-double", &k, &["pending"], None);
    assert_eq!(r.calls[1], 0);
    // Double click, intent durable: exactly one send.
    let r = go("p17-mail-double", &k, &[], None);
    assert_eq!((r.o.end.as_str(), r.calls[1]), ("OK", 1));
    // Receipt row refused after the send: one send, run OK, the record stays pending and is
    // read as "待核实" after a restart (never as not sent).
    let r = go("p17-mail-receipt", &combo("mail-accepted"), &["receipt"], None);
    assert_eq!((r.o.end.as_str(), r.calls[1]), ("OK", 1));
    assert!(r.journal.contains("mail.send:Pending"), "{}", r.journal);
    assert!(r.recovered.contains("mail.send:Pending") || r.recovered.contains("mail.send:Unknown"), "{}", r.recovered);
    // Adapter proves not taken: called once, received nothing, SEND_REJECTED as before.
    let r = go("p17-mail-nottaken", &combo("mail-not-taken"), &[], None);
    assert_eq!((r.o.end.as_str(), r.calls[1], r.o.received[1]), ("SEND_REJECTED", 1, 0));
    // Silent after taking: one call, EFFECT_UNKNOWN, never resent.
    let r = go("p17-mail-silent", &combo("taken-no-receipt"), &[], None);
    assert_eq!(r.calls[1], 1);
    assert_ne!(r.o.end, "OK");
}

#[test]
fn p17_tool_matrix() {
    let r = go("p17-tool-ok", &tool_combo(ok_tool()), &[], None);
    assert_eq!((r.o.end.as_str(), r.calls[2]), ("OK", 1));
    let r = go("p17-tool-pending", &tool_combo(ok_tool()), &["pending"], None);
    assert_eq!((r.o.end.as_str(), r.calls[2]), ("STORE_FAILED", 0));
    assert_eq!(r.withheld.as_deref(), Some("STORE_FAILED/call"));
    wire_legal(&r);
    // Not started: the adapter was asked once and started nothing; the tool's own code.
    let r = go("p17-tool-notstarted", &tool_combo(ToolScript::NotStarted), &[], None);
    assert_eq!((r.o.end.as_str(), r.calls[2], r.o.tool.map(|t| t.1).unwrap_or(9)), ("DEPENDENCY_MISSING", 1, 0));
    // Exit 1 is an ordinary reply (failed action), never a mail code.
    let r = go("p17-tool-exit1", &tool_combo(ToolScript::Exit { code: 1, stdout: b"bad".to_vec(), stderr: Vec::new() }), &[], None);
    assert_eq!(r.calls[2], 1);
    assert!(!["SEND_REJECTED", "STORE_FAILED"].contains(&r.o.end.as_str()), "{}", r.o.end);
    // Receipt (exit) row refused: tool ran once, run as before.
    let r = go("p17-tool-receipt", &tool_combo(ok_tool()), &["receipt"], None);
    assert_eq!((r.o.end.as_str(), r.calls[2]), ("OK", 1));
}

#[test]
fn p17_translate_gate() {
    let k = Combo { pkg: translate_pkg(), case: translate_case("p17-tr", Behavior::Answer), fault: None, store: StoreFirst::Nothing };
    let r = go("p17-tr-ok", &k, &[], None);
    assert_eq!((r.o.end.as_str(), r.calls[0]), ("OK", 1));
    let r = go("p17-tr-pending", &k, &["pending"], None);
    assert_eq!((r.o.end.as_str(), r.calls[0]), ("STORE_FAILED", 0));
    wire_legal(&r);
}

/// P17-06: cancel, pause and input change arriving after the durable intent and before the
/// handover win; the row goes pending -> notSubmitted, the adapter is never called.
#[test]
fn p17_arbiter_between_intent_and_handover() {
    for (e, code) in [(WaitEvent::Cancel, "CANCELLED"), (WaitEvent::Pause, "REVOKED"), (WaitEvent::Revoke, "REVOKED")] {
        let r = go(&format!("p17-arb-{code}-{e:?}"), &combo("mail-accepted"), &[], Some((1, e)));
        assert_eq!((r.o.end.as_str(), r.calls[1]), (code, 0), "{e:?}");
        assert!(r.journal.contains("mail.send:NotSubmitted"), "{e:?}: {}", r.journal);
        let r = go(&format!("p17-arb-tool-{e:?}"), &tool_combo(ok_tool()), &[], Some((1, e)));
        assert_eq!((r.o.end.as_str(), r.calls[2]), (code, 0), "tool {e:?}");
    }
    let r = go("p17-arb-input", &combo("mail-accepted"), &[], Some((1, WaitEvent::InputChanged)));
    assert_eq!(r.calls[1], 0);
    assert!(allowed(Phase::Call, Code::parse(&r.o.end).unwrap()), "{}", r.o.end);
}

/// P17-07 / principles: a temporary run keeps its intent in memory only and is not blocked.
#[test]
fn p17_temporary_run_is_memory_only() {
    let mut k = combo("mail-accepted");
    k.case.source = Source::UseOnce;
    k.case.paused = true;
    let r = go("p17-temp", &k, &["pending"], None);
    assert_eq!((r.o.end.as_str(), r.calls[1]), ("OK", 1), "no journal row is involved for a temporary run");
    assert_eq!(r.journal, "无任务行");
}

/// P17-05 (C5 另存): the save's intent is durable before the product goes to the save proxy.
/// Refused: STORE_FAILED in deliver (legal there), notSubmitted, 0 handoffs, no file appears.
#[test]
fn p17_save_gate() {
    let mut k = combo("save-as-cancel");
    k.case.save = SaveChoice::Save;
    let r = go("p17-save-ok", &k, &[], None);
    assert_eq!((r.o.end.as_str(), r.o.delivery, r.o.saved.len(), r.o.folder.len()), ("OK", "saved", 1, 1));
    assert!(r.journal.contains("file.save:Accepted") && r.recovered.contains("file.save:Accepted"), "{}", r.journal);
    let r = go("p17-save-pending", &k, &["pending"], None);
    assert_eq!((r.o.end.as_str(), r.o.delivery, r.o.saved.len(), r.o.folder.len()), ("STORE_FAILED", "none", 0, 0));
    let e = r.o.error.unwrap();
    assert_eq!(e.phase, Phase::Deliver);
    assert!(allowed(e.phase, e.code), "STORE_FAILED is a legal deliver terminal");
    assert!(r.withheld.is_none() && host_finished(&r.o));
    assert!(r.o.stages.iter().any(|s| s.stage == "intent" && s.status == "refused"));
    // The receipt row refused after the write: the file exists, the record reads 待核实.
    let r = go("p17-save-receipt", &k, &["receipt"], None);
    assert_eq!((r.o.end.as_str(), r.o.delivery, r.o.folder.len()), ("OK", "saved", 1));
    assert!(r.recovered.contains("file.save:Unknown"), "{}", r.recovered);
}

/// P17-05 (C5 写回): a clipboard copy is neither gated nor journaled (as in P14); a refused
/// journal never blocks or undoes it (P18-02 keeps the session's copy fact).
#[test]
fn p17_copy_is_not_gated() {
    let k = combo("trim-ok");
    let r = go("p17-copy-ok", &k, &[], None);
    assert_eq!((r.o.end.as_str(), r.o.delivery), ("OK", "copied"));
    assert!(!r.journal.contains("text.copy"), "{}", r.journal);
    let r = go("p17-copy-pending", &k, &["pending", "receipt"], None);
    assert_eq!((r.o.end.as_str(), r.o.delivery, r.refused.len()), ("OK", "copied", 0));
}
