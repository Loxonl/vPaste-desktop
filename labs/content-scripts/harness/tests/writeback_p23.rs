//! P23-06: replacing the selection end to end, over a real executor child and the shared
//! host: the result goes back only into the very text the run was started on. A target that
//! changed, a selection the user moved to other text, another document, an editor that can
//! only take blind keystrokes, or an unreadable one keep the result in the window and leave
//! the target as it was; the user choosing "copy only" never touches the target. An old run's
//! result never lands in the text selected later, and the later run on that text writes once.
//! Targets are synthetic strings (no native editor here: native write-back stays 待测).
mod common;
use common::*;
use cs_contract::json::Json;
use cs_harness::*;

fn replace_pkg() -> String { trim().replacen(r#""output":"copyText""#, r#""output":"replaceText""#, 1) }
const DOC: &str = "前文  a  b  后文";
fn sel() -> (usize, usize) { let a = DOC.find("  a").unwrap(); (a, a + "  a  b  ".len()) }

fn go(name: &str, pkg: &str, target: Option<TargetCase>) -> (Outcome, Option<String>) {
    let dir = fresh(&format!("p23-wb-{name}"));
    let mut c = Case::new(name, "  a  b  ");
    c.target = target;
    let (mut l, _) = live_fresh(&dir, &Combo { pkg: pkg.to_string(), case: c.clone(), fault: None, store: StoreFirst::Nothing });
    let o = run_case(&mut l, pkg, &c);
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
    let after = o.stages.iter().find(|s| s.stage == "target").and_then(|s| s.detail.get("text")).and_then(Json::as_str).map(str::to_string);
    (o, after)
}
fn with(change: TargetChange) -> TargetCase { let mut t = TargetCase::field(DOC, sel()); t.change = change; t }
fn hold(o: &Outcome) -> String {
    o.stages.iter().find(|s| s.stage == "deliver").map(|s| cs_contract::json::encode_jcs(&s.detail)).unwrap_or_default()
}

#[test]
fn p23_replace_goes_back_only_into_the_text_it_was_started_on() {
    let pkg = replace_pkg();
    let mut log = String::from("case\tend\tdelivery\tdeliver\ttargetAfter\tclipboard\n");
    let mut row = |n: &str, o: &Outcome, a: &Option<String>| log.push_str(&format!("{n}\t{}\t{}\t{}\t{}\t{}\n", o.end, o.delivery, hold(o), a.clone().unwrap_or("-".into()), o.clipboard.text));

    // Unchanged target: one replacement, in place, nothing on the clipboard.
    let (o, a) = go("unchanged", &pkg, Some(with(TargetChange::None)));
    row("unchanged", &o, &a);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "replaced"), "{:?}", o.stages);
    assert_eq!(a.as_deref(), Some("前文a  b后文"));
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (17, "old"), "replacing does not use the clipboard");
    assert_eq!(o.counts[6], Some(1), "exactly one automatic write");

    // Everything else keeps the result in the window and the target as it was.
    for (n, ch) in [("switched-away", TargetChange::SwitchedAwayAndBack), ("edited", TargetChange::Edited), ("reselected", TargetChange::Reselected),
                    ("other-document", TargetChange::OtherDocument), ("blind-keys", TargetChange::BlindKeysOnly), ("unreadable", TargetChange::Unreadable)] {
        let t = with(ch);
        let (o, a) = go(n, &pkg, Some(t.clone()));
        row(n, &o, &a);
        assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref()), ("OK", "panel", Some("a  b")), "{n}: {}", hold(&o));
        assert_eq!(o.counts[6], Some(0), "{n}: no automatic write");
        assert!(!a.as_deref().unwrap_or("").contains("前文a"), "{n}: the result is never written: {a:?}");
        assert_eq!(o.clipboard.text, "old", "{n}: the clipboard is not used as a fallback");
    }

    // The user chose "copy only": the clipboard gets the result, the target is not touched.
    let (o, a) = go("copy-only", &trim(), Some(with(TargetChange::None)));
    row("copy-only", &o, &a);
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "copied", "a  b"));
    assert_eq!(a, None, "a copy run never binds or reads the target");

    // From a history card there is no selection: announced before the start, result shown only.
    let dir = fresh("p23-wb-card");
    let mut c = Case::new("card", "  a  b  ");
    c.source = Source::Card;
    c.accept_panel = true;
    c.target = Some(with(TargetChange::None));
    let (mut l, _) = live_fresh(&dir, &Combo { pkg: pkg.clone(), case: c.clone(), fault: None, store: StoreFirst::Nothing });
    let o = run_case(&mut l, &pkg, &c);
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
    row("from-card", &o, &None);
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "panel"), "{}", hold(&o));
    assert!(hold(&o).contains("NoSelection"), "{}", hold(&o));

    print!("{log}");
    if let Ok(d) = std::env::var("CS_P23_OUT") { std::fs::create_dir_all(&d).unwrap(); std::fs::write(std::path::Path::new(&d).join("p23-writeback.tsv"), &log).unwrap(); }
}

/// Run 1 starts on "  a  b  "; before it finishes the user selects other text and starts run 2
/// there. Run 1's result stays in its window; run 2 replaces its own selection once. The two
/// runs share one library, real children, and the target as it stands between them.
#[test]
fn p23_an_old_result_never_lands_in_text_selected_later() {
    let pkg = replace_pkg();
    let dir = fresh("p23-wb-two");
    let mut first = Case::new("first", "  a  b  ");
    first.target = Some(with(TargetChange::Reselected));
    let k = Combo { pkg: pkg.clone(), case: first.clone(), fault: None, store: StoreFirst::Nothing };
    let (mut l, _) = live_fresh(&dir, &k);
    let o1 = run_case(&mut l, &pkg, &first);
    drop(l);
    let after1 = o1.stages.iter().find(|s| s.stage == "target").and_then(|s| s.detail.get("text")).and_then(Json::as_str).unwrap().to_string();
    assert_eq!((o1.delivery, o1.panel.as_deref()), ("panel", Some("a  b")));
    assert_eq!(after1, DOC, "the text selected later is untouched by run 1");
    // Run 2 on the new selection ("  后文" at the end), started after the move.
    let at = after1.find("  后文").unwrap();
    let mut second = Case::new("second", "  后文");
    second.target = Some(TargetCase::field(&after1, (at, after1.len())));
    let (mut l, _) = live_fresh(&dir, &Combo { pkg: pkg.clone(), case: second.clone(), fault: None, store: StoreFirst::Nothing });
    let o2 = run_case(&mut l, &pkg, &second);
    let tasks = l.journal.summaries().unwrap();
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
    let after2 = o2.stages.iter().find(|s| s.stage == "target").and_then(|s| s.detail.get("text")).and_then(Json::as_str).unwrap().to_string();
    assert_eq!((o2.end.as_str(), o2.delivery), ("OK", "replaced"));
    assert_eq!(after2, "前文  a  b后文", "run 2 wrote its own selection once; run 1's result is nowhere");
    assert_eq!(tasks.len(), 2, "two tasks in one library");
}
