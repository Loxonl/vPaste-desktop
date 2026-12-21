//! P23-05: names turned into text do not widen an online grant. A grant remembered for file
//! names (category 文件名及属性, original kind "files") does not cover the same words once they
//! are plain text (category 选中的原文, kind "text"), nor file content; each needs its own ask,
//! and a refusal there sends nothing. The reverse direction is covered by policy.rs
//! (trace_scope_name_file_name_is_not_text).
use cs_contract::ports::{FileMeta, InputPayload};
use cs_core::input::{Origin, Retention};
use cs_core::policy::*;

const TR: (&str, &str) = ("process.translate", "translate.demo");
fn facts(kind: &'static str) -> RunFacts {
    RunFacts { user: "u".into(), install: "fixture.scope@1".into(), source_proof: "local".into(), package_digest: "d1".into(), version: "1.0.0".into(),
        review_unit: "ru1".into(), policy_revision: 7, account_revision: 1, origin: Origin::Selection, origin_app: "editor-A".into(), retention: Retention::Save, original_kind: kind }
}
fn files_named(n: &str) -> InputPayload { InputPayload::Files(vec![FileMeta { reference: "r".into(), name: n.into(), size: 1, mime: "text/plain".into(), digest: "x".into() }]) }

#[test]
fn p23_a_file_name_grant_does_not_cover_the_names_as_text() {
    let reg = test_registry();
    let mut s = GrantStore::default();
    let mut a = Authorizer::new(facts("files"), &reg, &files_named("春天.txt"), false);
    assert!(matches!(a.need(TR.0, TR.1, &s), Need::Ask { .. }));
    a.ask(TR.0, TR.1, &mut s, Answer::Remember).unwrap();
    assert_eq!(a.need(TR.0, TR.1, &s), Need::Reuse, "the file-name grant is reused for file names");
    let grants = s.len();
    // The same words, now plain text (the user copied the names out): ask again.
    let mut t = Authorizer::new(facts("text"), &reg, &InputPayload::Text("春天.txt".into()), false);
    assert!(matches!(t.need(TR.0, TR.1, &s), Need::Ask { .. }), "names as text are a new category");
    assert!(t.ask(TR.0, TR.1, &mut s, Answer::Deny).is_err(), "refused: nothing is sent");
    assert_eq!(s.len(), grants, "a refusal stores nothing and removes nothing");
    // And a second file-name run still reuses only its own grant.
    let b = Authorizer::new(facts("files"), &reg, &files_named("春天.txt"), false);
    assert_eq!(b.need(TR.0, TR.1, &s), Need::Reuse);
}
