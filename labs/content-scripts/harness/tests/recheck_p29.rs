//! P29 X-P29-2: the handover recheck (X-P19-2) had no test of its own. A source-policy change
//! committed after the intent is durable and before the adapter is called must void the
//! permit: nothing is handed over, the row reads as prepared, never as sent.
mod common;
use common::*;
use cs_harness::*;
use cs_tool::ToolScript;

fn policy_change_after_intent(tag: &str, k: &Combo) -> (Outcome, [u32; 3], String, String) {
    let dir = fresh(tag);
    let (mut l, _) = live_fresh(&dir, k);
    let db = dir.join("history.sqlite");
    let mut done = false;
    l.hook = Some(Box::new(move |p| if p == "intent" && !done {
        done = true;
        rusqlite::Connection::open(&db).unwrap().execute("UPDATE policy SET revision = revision + 1", []).unwrap();
    }));
    let o = run_case(&mut l, &k.pkg, &k.case);
    let calls = l.adapter_calls();
    drop(l);
    let journal = task_str(&read_db(&dir, false));
    let recovered = task_str(&read_db(&dir, true));
    std::fs::remove_dir_all(&dir).unwrap();
    println!("P29\t{tag}\tend={}\tdelivery={}\teffects={:?}\tcalls={calls:?}\tjournal={journal}\trecovered={recovered}", o.end, o.delivery, o.effects);
    (o, calls, journal, recovered)
}

#[test]
fn p29_policy_change_after_a_durable_mail_intent_hands_nothing_over() {
    let (o, calls, journal, recovered) = policy_change_after_intent("p29-recheck-mail", &combo("mail-accepted"));
    assert_eq!((o.end.as_str(), o.delivery, calls), ("REVOKED", "none", [0, 0, 0]));
    assert!(!journal.contains("mail.send:Accepted") && !journal.contains("mail.send:Pending"), "{journal}");
    assert!(!recovered.contains("mail.send:Accepted") && !recovered.contains("mail.send:Unknown"), "{recovered}");
}

#[test]
fn p29_policy_change_after_a_durable_tool_intent_starts_nothing() {
    let mut k = combo("not-taken");
    k.case.tool = Some(ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: Vec::new() });
    let (o, calls, _, _) = policy_change_after_intent("p29-recheck-tool", &k);
    assert_eq!((o.end.as_str(), calls), ("REVOKED", [0, 0, 0]));
}
