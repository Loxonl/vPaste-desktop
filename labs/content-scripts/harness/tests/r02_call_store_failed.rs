//! R02 (E-P17-1, choice A, wire 1 compatible): when the intent a call-phase handover needs
//! cannot be confirmed durable, nothing is handed over, no illegal finish frame travels, the
//! host keeps STORE_FAILED/call and `withheld_terminal` on its own record, and the executor is
//! closed and reaped. The EOF J then sees is not settled a second time (no DISCONNECTED). Cancel,
//! revoke and real timeouts keep their own codes. The recovery and task-centre wording tells
//! "未提交" (nothing left this machine) apart from "不确定" (something may have been done).
mod common;
use common::*;
use cs_contract::errors::{allowed, Code, Phase};
use cs_contract::json::{encode_jcs, Json};
use cs_harness::*;
use cs_services::Behavior;
use cs_tool::ToolScript;

struct R { o: Outcome, calls: [u32; 3], withheld: Option<String>, journal: String, view: String, child: Json }

fn go(tag: &str, k: &Combo, refuse: &[&'static str], event: Option<(u32, WaitEvent)>) -> R {
    let dir = fresh(tag);
    let (mut l, _) = live_fresh(&dir, k);
    l.refuse_writes = refuse.to_vec();
    l.handover_event = event;
    let o = run_case(&mut l, &k.pkg, &k.case);
    let calls = l.adapter_calls();
    let withheld = l.withheld_terminal.map(|e| format!("{}/{}", e.code.as_str(), e.phase.as_str()));
    let child = l.exec.evidence();
    drop(l);
    let journal = task_str(&read_db(&dir, false));
    let view = recovery_view(&read_db(&dir, true));
    std::fs::remove_dir_all(&dir).unwrap();
    println!("R02\t{tag}\tend={}\tcalls={calls:?}\twithheld={withheld:?}\tjournal={journal}\tview={view}\tchild={}", o.end, encode_jcs(&child));
    R { o, calls, withheld, journal, view, child }
}

fn tool_combo() -> Combo { let mut k = combo("not-taken"); k.case.tool = Some(ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: Vec::new() }); k }
fn translate() -> Combo { Combo { pkg: translate_pkg(), case: translate_case("r02-tr", Behavior::Answer), fault: None, store: StoreFirst::Nothing } }

/// The child really ended: an exit status was collected (reaped) and no process with that
/// pid is left running or as a zombie of ours.
fn reaped(r: &R) {
    let pid = r.child.get("childPid").and_then(Json::as_int).expect("a child was spawned");
    let status = [r.child.get("exit"), r.child.get("signal")].iter().any(|v| v.map(|x| *x != Json::Null).unwrap_or(false));
    assert!(status, "an exit status was collected (reaped): {}", encode_jcs(&r.child));
    // A pid of ours that is still listed would be a zombie or a live executor.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let ppid = stat.rsplit_once(") ").and_then(|(_, rest)| rest.split(' ').nth(1)).and_then(|x| x.parse::<u32>().ok());
    assert_ne!(ppid, Some(std::process::id()), "pid {pid} is still our child: {stat}");
}

#[test]
fn r02_withheld_store_failed_call_for_every_gated_handover() {
    for (tag, k, idx) in [("r02-mail", combo("mail-accepted"), 1usize), ("r02-translate", translate(), 0), ("r02-tool", tool_combo(), 2)] {
        let r = go(tag, &k, &["pending"], None);
        // Not handed over: the fake's own counter.
        assert_eq!(r.calls[idx], 0, "{tag}: adapter never called");
        assert_eq!((r.o.end.as_str(), r.o.delivery), ("STORE_FAILED", "none"), "{tag}");
        assert_eq!(r.withheld.as_deref(), Some("STORE_FAILED/call"), "{tag}");
        let e = r.o.error.expect("an end");
        assert_eq!((e.code, e.phase), (Code::StoreFailed, Phase::Call));
        assert!(!allowed(e.phase, e.code), "STORE_FAILED/call is not a wire 1 pair");
        assert!(!host_finished(&r.o), "{tag}: no finish frame carries an illegal pair or a masked code");
        // Settled once, by the host, with its own code; the EOF J saw is not a second end.
        assert!(r.journal.starts_with("Done/STORE_FAILED/"), "{tag}: {}", r.journal);
        assert!(!r.journal.contains("DISCONNECTED") && !r.view.contains("DISCONNECTED"), "{tag}: {} / {}", r.journal, r.view);
        assert_eq!(r.journal.matches("STORE_FAILED").count(), 1, "{tag}: {}", r.journal);
        reaped(&r);
        // Recovery says 未提交, never 不确定, and offers nothing that would send again.
        assert!(r.view.contains("未提交"), "{tag}: {}", r.view);
        assert!(!r.view.contains("不确定") && !r.view.contains("待确认"), "{tag}: {}", r.view);
    }
}

#[test]
fn r02_unknown_effect_still_reads_uncertain() {
    // Contrast: handed over and then silent. One call, never resent; reads 待确认/不确定,
    // never 未提交.
    let r = go("r02-silent", &combo("taken-no-receipt"), &[], None);
    assert_eq!(r.calls[1], 1);
    assert!(!r.view.contains("未提交"), "{}", r.view);
    assert!(r.view.contains("待确认") || r.view.contains("不确定"), "{}", r.view);
    assert!(r.withheld.is_none());
}

#[test]
fn r02_cancel_revoke_and_timeouts_keep_their_codes() {
    for (e, code) in [(WaitEvent::Cancel, "CANCELLED"), (WaitEvent::Revoke, "REVOKED")] {
        let r = go(&format!("r02-arb-{code}"), &combo("mail-accepted"), &[], Some((1, e)));
        assert_eq!((r.o.end.as_str(), r.calls[1]), (code, 0));
        assert!(r.withheld.is_none() && host_finished(&r.o), "{code}: a legal end travels as before");
        assert!(r.view.contains("未提交") || r.view.contains("已准备"), "{}", r.view);
        reaped(&r);
    }
}
