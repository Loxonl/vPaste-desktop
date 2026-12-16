//! Work order 21: authorization plan and exact-scope reuse, driven by the V3 scope-* traces.
use cs_contract::errors::Code;
use cs_contract::ports::{FileMeta, InputPayload};
use cs_core::input::{Origin, Retention};
use cs_core::policy::*;
use cs_fixtures::*;

const TR: (&str, &str) = ("process.translate", "translate.demo");

fn facts(origin: Origin, retention: Retention, kind: &'static str) -> RunFacts {
    RunFacts { user: "u".into(), install: "fixture.scope@1".into(), source_proof: "local".into(), package_digest: "d1".into(), version: "1.0.0".into(),
        review_unit: "ru1".into(), policy_revision: 7, account_revision: 1, origin, origin_app: "editor-A".into(), retention, original_kind: kind }
}
fn text(s: &str) -> InputPayload { InputPayload::Text(s.into()) }
fn files_named(n: &str) -> InputPayload { InputPayload::Files(vec![FileMeta { reference: "r".into(), name: n.into(), size: 1, mime: "text/plain".into(), digest: "x".into() }]) }

/// Store holding the remembered "text" grant of the traces (allowRemember:text on 春天).
fn text_grant(reg: &[ServiceReg]) -> GrantStore {
    let mut s = GrantStore::default();
    let mut a = Authorizer::new(facts(Origin::Selection, Retention::Save, "text"), reg, &text("春天"), false);
    a.ask(TR.0, TR.1, &mut s, Answer::Remember).unwrap();
    s
}

/// counts = [reads, starts, saved, prompts, serviceDelegations, previewRequests, automaticWrites]
fn expect(id: &str) -> (Vec<i64>, String) {
    let t = load_vectors(&design_dir()).traces;
    let e = find(&t, id).get("expect").unwrap().clone();
    (e.get("counts").unwrap().as_arr().unwrap().iter().map(|j| j.as_int().unwrap()).collect(), e.get("end").unwrap().as_str().unwrap().to_string())
}

/// A tiny driver for the scope fixture: grant check before start, then one translate call
/// (optionally after a host form answer). Returns (counts, end).
fn drive(input: InputPayload, retention: Retention, store: &mut GrantStore, before: Option<Answer>, answer_first: bool, at_call: Option<Answer>) -> (Vec<i64>, String) {
    let reg = test_registry();
    let mut a = Authorizer::new(facts(Origin::Selection, retention, kind_of(&input)), &reg, &input, false);
    let mut c = vec![1i64, 0, 0, 0, 0, 0, 0];
    // Start-time plan.
    match a.need(TR.0, TR.1, store) {
        Need::Reuse => {}
        Need::Ask { .. } => if a.ask(TR.0, TR.1, store, before.expect("prompt shown")).is_err() { c[3] = a.prompts as i64; return (c, "PERMISSION_DENIED".into()); },
        n => panic!("{n:?}"),
    }
    c[1] = 1;
    c[2] = if retention == Retention::Temporary { 0 } else { 1 };
    if answer_first { a.add(Cat::Answer); }
    // The call is re-evaluated with the categories held now.
    match a.need(TR.0, TR.1, store) {
        Need::Reuse => {}
        Need::Ask { .. } => if a.ask(TR.0, TR.1, store, at_call.expect("prompt shown")).is_err() { c[3] = a.prompts as i64; return (c, "PERMISSION_DENIED".into()); },
        n => panic!("{n:?}"),
    }
    c[4] = 1;
    a.add(Cat::ServiceResult("translate.demo".into()));
    c[3] = a.prompts as i64;
    (c, "OK".into())
}

#[test]
fn trace_scope_first() {
    let mut s = GrantStore::default();
    assert_eq!(drive(text("春天"), Retention::Save, &mut s, Some(Answer::Remember), false, None), expect("scope-first"));
    assert_eq!(s.len(), 1);
}

#[test]
fn trace_scope_reuse() {
    let reg = test_registry();
    let mut s = text_grant(&reg);
    assert_eq!(drive(text("春天"), Retention::Save, &mut s, None, false, None), expect("scope-reuse"));
}

#[test]
fn trace_scope_name_file_name_is_not_text() {
    let reg = test_registry();
    let mut s = text_grant(&reg);
    // Same string 春天, but as a file name: different original kind and category.
    assert_eq!(drive(files_named("春天"), Retention::Save, &mut s, Some(Answer::Deny), false, None), expect("scope-name"));
}

#[test]
fn trace_scope_answer_adds_a_category() {
    let reg = test_registry();
    let mut s = text_grant(&reg);
    assert_eq!(drive(text("春天"), Retention::Save, &mut s, None, true, Some(Answer::Deny)), expect("scope-answer"));
}

#[test]
fn trace_scope_temp_never_uses_remembered_grants() {
    let reg = test_registry();
    let mut s = text_grant(&reg);
    assert_eq!(drive(text("春天"), Retention::Temporary, &mut s, Some(Answer::Deny), false, None), expect("scope-temp"));
    // And "remember" in temporary mode stores nothing.
    let mut empty = GrantStore::default();
    let mut a = Authorizer::new(facts(Origin::Selection, Retention::Temporary, "text"), &reg, &text("x"), false);
    assert_eq!(a.need(TR.0, TR.1, &empty), Need::Ask { rememberable: false });
    a.ask(TR.0, TR.1, &mut empty, Answer::Remember).unwrap();
    assert!(empty.is_empty());
    assert_eq!(a.need(TR.0, TR.1, &empty), Need::Reuse, "valid for this run only");
}

#[test]
fn any_key_change_asks_again() {
    let reg = test_registry();
    let s = text_grant(&reg);
    let base = facts(Origin::Selection, Retention::Save, "text");
    let changes: Vec<(&str, RunFacts)> = vec![
        ("content", RunFacts { package_digest: "d2".into(), ..base.clone() }),
        ("version", RunFacts { version: "1.0.1".into(), ..base.clone() }),
        ("review unit", RunFacts { review_unit: "ru2".into(), ..base.clone() }),
        ("policy", RunFacts { policy_revision: 8, ..base.clone() }),
        ("account", RunFacts { account_revision: 2, ..base.clone() }),
        ("origin", RunFacts { origin: Origin::History, ..base.clone() }),
        ("origin app", RunFacts { origin_app: "editor-B".into(), ..base.clone() }),
        ("install", RunFacts { install: "other@1".into(), ..base.clone() }),
        ("source proof", RunFacts { source_proof: "catalog".into(), ..base.clone() }),
    ];
    let same = Authorizer::new(base.clone(), &reg, &text("另一段"), false);
    assert_eq!(same.need(TR.0, TR.1, &s), Need::Reuse, "content of the input itself is not part of the key");
    for (what, f) in changes {
        let a = Authorizer::new(f, &reg, &text("春天"), false);
        assert!(matches!(a.need(TR.0, TR.1, &s), Need::Ask { .. }), "{what}");
    }
    // Settings add a category.
    let a = Authorizer::new(base.clone(), &reg, &text("春天"), true);
    assert!(matches!(a.need(TR.0, TR.1, &s), Need::Ask { .. }));
    // Service policy revision change.
    let mut reg2 = test_registry();
    reg2[0].policy_revision = 2;
    let a = Authorizer::new(base.clone(), &reg2, &text("春天"), false);
    assert!(matches!(a.need(TR.0, TR.1, &s), Need::Ask { .. }));
    // Unverified source app: may run once, never remembered.
    let a = Authorizer::new(RunFacts { origin_app: String::new(), ..base }, &reg, &text("春天"), false);
    assert_eq!(a.need(TR.0, TR.1, &s), Need::Ask { rememberable: false });
}

#[test]
fn returned_translation_is_a_new_category_once() {
    let reg = test_registry();
    let mut s = GrantStore::default();
    let mut a = Authorizer::new(facts(Origin::Selection, Retention::Save, "text"), &reg, &text("春天"), false);
    a.ask(TR.0, TR.1, &mut s, Answer::Remember).unwrap();
    a.add(Cat::ServiceResult("translate.demo".into()));
    // Second call: same service's translation now possible in the text → ask again.
    assert!(matches!(a.need(TR.0, TR.1, &s), Need::Ask { .. }));
    a.ask(TR.0, TR.1, &mut s, Answer::Remember).unwrap();
    a.add(Cat::ServiceResult("translate.demo".into()));
    assert_eq!(a.need(TR.0, TR.1, &s), Need::Reuse, "same scope again is reused");
    assert_eq!(a.prompts, 2);
}

#[test]
fn outside_registered_scope_is_refused_without_asking() {
    let reg = test_registry();
    let s = GrantStore::default();
    let f = facts(Origin::Selection, Retention::Save, "text");
    // Unregistered service or op.
    let a = Authorizer::new(f.clone(), &reg, &text("x"), false);
    assert_eq!(a.need("process.translate", "other.service", &s), Need::Reject(Code::PermissionDenied));
    assert_eq!(a.need("mail.send", "translate.demo", &s), Need::Reject(Code::PermissionDenied));
    // Image input, screenshot origin, tool output, another service's result: not for translate.demo.
    let img = InputPayload::Image { reference: "i".into(), width: 1, height: 1, mime: "image/png".into() };
    assert_eq!(Authorizer::new(facts(Origin::Selection, Retention::Save, "image"), &reg, &img, false).need(TR.0, TR.1, &s), Need::Reject(Code::PermissionDenied));
    assert_eq!(Authorizer::new(facts(Origin::Screenshot, Retention::Save, "text"), &reg, &text("x"), false).need(TR.0, TR.1, &s), Need::Reject(Code::PermissionDenied));
    for c in [Cat::ToolOutput, Cat::FileContent, Cat::ServiceResult("other".into())] {
        let mut a = Authorizer::new(f.clone(), &reg, &text("x"), false);
        a.add(c.clone());
        assert_eq!(a.need(TR.0, TR.1, &s), Need::Reject(Code::PermissionDenied), "{c:?}");
    }
    // Mail is never remembered: every send is a preview.
    let a = Authorizer::new(f, &reg, &text("x"), false);
    assert_eq!(a.plan(&[TR, ("mail.send", "mail.demo")], &s), vec![("process.translate#translate.demo".to_string(), Need::Ask { rememberable: true }), ("mail.send#mail.demo".to_string(), Need::Preview)]);
}

#[test]
fn revocation_never_revives() {
    let reg = test_registry();
    let mut s = text_grant(&reg);
    let a = Authorizer::new(facts(Origin::Selection, Retention::Save, "text"), &reg, &text("春天"), false);
    assert_eq!(a.need(TR.0, TR.1, &s), Need::Reuse);
    s.revoke_all();
    assert!(matches!(a.need(TR.0, TR.1, &s), Need::Ask { .. }));
}

#[test]
fn high_trust_is_per_version_and_content() {
    let mut t = HighTrust::default();
    t.trust("me.tool@1", "1.0.0", "d1");
    assert!(t.is_trusted("me.tool@1", "1.0.0", "d1"));
    assert!(!t.is_trusted("me.tool@1", "1.0.1", "d1"));
    assert!(!t.is_trusted("me.tool@1", "1.0.0", "d2"));
}

/// Review P2-D6 F-14 (P3-06): S4 says a rollback to an older package never inherits
/// trust. Trusting 1.0.1 replaces the trust in 1.0.0 for that installation; another
/// installation is unaffected. `cs_tool::TrustStore` has the same rule for the full
/// record (adapters/tool/tests/tool.rs, `trust_is_one_record_per_installation`).
#[test]
fn trusting_an_upgrade_does_not_keep_the_old_version_trusted() {
    let mut t = HighTrust::default();
    t.trust("me.tool@1", "1.0.0", "d1");
    t.trust("other@1", "1.0.0", "d1");
    t.trust("me.tool@1", "1.0.1", "d2");
    assert!(t.is_trusted("me.tool@1", "1.0.1", "d2"));
    assert!(!t.is_trusted("me.tool@1", "1.0.0", "d1"), "rolling back asks again");
    assert!(t.is_trusted("other@1", "1.0.0", "d1"));
}
