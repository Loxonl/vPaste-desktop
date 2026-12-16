//! Work order 20: input sources, priority and probe counts.
use cs_contract::errors::Code;
use cs_contract::json;
use cs_contract::ports::*;
use cs_core::input::*;
use cs_fixtures::*;

fn wake(reason: Reason) -> Wake {
    Wake { id: "w1".into(), reason, source: "editor-A".into(), focus_epoch: 1, policy_revision: 7, clipboard_epoch: 17 }
}
fn ident(protected: bool) -> Fact<SourceIdentity> { Fact::Done(SourceIdentity { source: "editor-A".into(), focus_epoch: 1, protected }) }
const OPEN: Policy = Policy { revision: 7, paused: false, excluded: false };
const PAUSED: Policy = Policy { revision: 7, paused: true, excluded: false };
fn probe(p: &FakePlatform) -> [u64; 3] { [p.script.count("selection.probe"), p.script.count("selection.read"), p.script.count("selection.publish")] }
fn file(r: &str, name: &str) -> FileMeta { FileMeta { reference: r.into(), name: name.into(), size: 10, mime: "application/pdf".into(), digest: "d".into() } }
fn shot(epoch: u64, at: u64) -> ScreenshotCredential {
    ScreenshotCredential { image: InputPayload::Image { reference: "img1".into(), width: 2, height: 4, mime: "image/png".into() }, clipboard_epoch: epoch, policy_revision: 7, issued_ms: at, consumed: false }
}
fn now_of(i: &Input) -> Now {
    let b = &i.binding;
    Now { wake: b.wake.clone(), source: b.source.clone(), focus_epoch: b.focus_epoch, policy_revision: b.policy_revision, clipboard_epoch: b.clipboard_epoch, chain_intact: true }
}

fn trace_probe(id: &str) -> [u64; 3] {
    let t = load_vectors(&design_dir()).traces;
    let p = find(&t, id).get("expect").unwrap().get("probe").unwrap().as_arr().unwrap().iter().map(|j| j.as_int().unwrap() as u64).collect::<Vec<_>>();
    [p[0], p[1], p[2]]
}

#[test]
fn trace_trim_basic_probe_counts() {
    let p = FakePlatform::default();
    p.script.push("selection.probe", ident(false));
    p.script.push("selection.read", Fact::Done(InputPayload::Text("  a  b  ".into())));
    p.script.push("selection.publish", Fact::Done(()));
    let Candidate::Ready(i) = candidate(&p, &wake(Reason::User), &OPEN, None, 0, &Limits::default()) else { panic!() };
    assert_eq!((i.origin, i.retention), (Origin::Selection, Retention::Save));
    // The click rechecks the host's own chain; no further adapter call.
    revalidate(&i, &now_of(&i)).unwrap();
    assert_eq!(json::encode_jcs(&projection(&i.payload)), r#"{"kind":"text","text":"  a  b  "}"#);
    assert_eq!(probe(&p), trace_probe("trim-basic"));
}

#[test]
fn trace_password_denied_probe_counts() {
    let p = FakePlatform::default();
    p.script.always("selection.probe", ident(true));
    let w = wake(Reason::User);
    assert_eq!(candidate(&p, &w, &PAUSED, None, 0, &Limits::default()), Candidate::None(Why::Protected));
    assert_eq!(allow_once(&p, &w, &PAUSED, &Limits::default()), Err(Why::Protected));
    assert_eq!(probe(&p), trace_probe("password-denied"));
}

#[test]
fn trace_startup_and_other_non_gestures_never_probe() {
    for r in [Reason::Updater, Reason::Login, Reason::Restart, Reason::Rebuild, Reason::Notification, Reason::Refocus, Reason::Reorder, Reason::EditorReturn] {
        let p = FakePlatform::default();
        assert_eq!(candidate(&p, &wake(r), &OPEN, Some(&shot(17, 0)), 0, &Limits::default()), Candidate::None(Why::NotUserGesture));
        assert_eq!(allow_once(&p, &wake(r), &OPEN, &Limits::default()), Err(Why::NotUserGesture));
        assert_eq!(probe(&p), trace_probe("startup"), "{r:?}");
    }
}

#[test]
fn unknown_protection_or_drift_reads_nothing() {
    for (answer, why) in [(Fact::Unknown, Why::ProtectionUnknown), (Fact::Refused(Code::CapabilityMissing), Why::ProtectionUnknown),
        (Fact::Done(SourceIdentity { source: "other".into(), focus_epoch: 1, protected: false }), Why::Drift),
        (Fact::Done(SourceIdentity { source: "editor-A".into(), focus_epoch: 2, protected: false }), Why::Drift)] {
        let p = FakePlatform::default();
        p.script.push("selection.probe", answer);
        assert_eq!(candidate(&p, &wake(Reason::User), &OPEN, None, 0, &Limits::default()), Candidate::None(why));
        assert_eq!(probe(&p), [1, 0, 0]);
    }
}

#[test]
fn paused_shows_hint_only_then_use_once_reads_once_and_saves_nothing() {
    let p = FakePlatform::default();
    p.script.always("selection.probe", ident(false));
    let w = wake(Reason::User);
    assert_eq!(candidate(&p, &w, &PAUSED, None, 0, &Limits::default()), Candidate::TemporaryOnly { wake: "w1".into() });
    assert_eq!(probe(&p), [1, 0, 0]);
    p.script.push("selection.read", Fact::Done(InputPayload::Text("  a  b  ".into())));
    let i = allow_once(&p, &w, &PAUSED, &Limits::default()).unwrap();
    assert_eq!(i.retention, Retention::Temporary);
    assert_eq!(probe(&p), [2, 1, 0]);
    // Excluded source behaves the same.
    let p = FakePlatform::default();
    p.script.always("selection.probe", ident(false));
    assert!(matches!(candidate(&p, &w, &Policy { revision: 7, paused: false, excluded: true }, None, 0, &Limits::default()), Candidate::TemporaryOnly { .. }));
}

#[test]
fn use_once_fails_closed() {
    let w = wake(Reason::User);
    // Policy changed since the wake.
    let p = FakePlatform::default();
    p.script.always("selection.probe", ident(false));
    assert_eq!(allow_once(&p, &w, &Policy { revision: 8, paused: true, excluded: false }, &Limits::default()), Err(Why::Stale));
    assert_eq!(probe(&p), [1, 0, 0]);
    // Empty, unknown or refused read: stop, never fall back to a screenshot.
    for (ans, why) in [(Fact::Done(InputPayload::Text(String::new())), Why::Empty), (Fact::Unknown, Why::ReadUnknown), (Fact::Refused(Code::InputChanged), Why::Refused(Code::InputChanged))] {
        let p = FakePlatform::default();
        p.script.always("selection.probe", ident(false));
        p.script.push("selection.read", ans);
        assert_eq!(allow_once(&p, &w, &PAUSED, &Limits::default()), Err(why));
    }
}

#[test]
fn selection_beats_a_fresh_screenshot() {
    let p = FakePlatform::default();
    p.script.push("selection.probe", ident(false));
    p.script.push("selection.read", Fact::Done(InputPayload::Text("x".into())));
    p.script.push("selection.publish", Fact::Done(()));
    let Candidate::Ready(i) = candidate(&p, &wake(Reason::User), &OPEN, Some(&shot(17, 1_000)), 1_500, &Limits::default()) else { panic!() };
    assert_eq!(i.origin, Origin::Selection);
}

#[test]
fn screenshot_only_when_reliably_empty_same_generation_and_fresh() {
    let run = |read: Fact<InputPayload>, s: ScreenshotCredential, now: u64, lim: &Limits| {
        let p = FakePlatform::default();
        p.script.push("selection.probe", ident(false));
        p.script.push("selection.read", read);
        p.script.push("selection.publish", Fact::Done(()));
        (candidate(&p, &wake(Reason::User), &OPEN, Some(&s), now, lim), probe(&p))
    };
    let empty = || Fact::Done(InputPayload::Text(String::new()));
    let lim3 = Limits::default();
    let lim8 = Limits { screenshot_fresh_ms: 8_000, ..Limits::default() };
    let (c, pr) = run(empty(), shot(17, 1_000), 4_000, &lim3);
    assert!(matches!(c, Candidate::Ready(Input { origin: Origin::Screenshot, .. })), "{c:?}");
    assert_eq!(pr, [1, 1, 1]);
    assert_eq!(run(empty(), shot(17, 1_000), 4_001, &lim3).0, Candidate::None(Why::Empty));
    assert!(matches!(run(empty(), shot(17, 1_000), 9_000, &lim8).0, Candidate::Ready(_)));
    assert_eq!(run(empty(), shot(16, 1_000), 1_500, &lim3).0, Candidate::None(Why::Empty), "other clipboard generation");
    assert_eq!(run(empty(), ScreenshotCredential { consumed: true, ..shot(17, 1_000) }, 1_500, &lim3).0, Candidate::None(Why::Empty));
    assert_eq!(run(empty(), ScreenshotCredential { policy_revision: 6, ..shot(17, 1_000) }, 1_500, &lim3).0, Candidate::None(Why::Empty));
    // Unknown or refused reads are not "empty".
    assert_eq!(run(Fact::Unknown, shot(17, 1_000), 1_500, &lim3).0, Candidate::None(Why::ReadUnknown));
    assert_eq!(run(Fact::Refused(Code::CapabilityMissing), shot(17, 1_000), 1_500, &lim3).0, Candidate::None(Why::Refused(Code::CapabilityMissing)));
    // A screenshot candidate dies with its clipboard generation.
    let Candidate::Ready(i) = run(empty(), shot(17, 1_000), 1_500, &lim3).0 else { panic!() };
    assert_eq!(revalidate(&i, &Now { clipboard_epoch: 18, ..now_of(&i) }), Err(Why::Stale));
}

#[test]
fn external_multi_file_selection_is_one_ordered_input() {
    let p = FakePlatform::default();
    p.script.push("selection.probe", ident(false));
    p.script.push("selection.read", Fact::Done(InputPayload::Files(vec![file("r3", "C.pdf"), file("r1", "A.pdf"), file("r2", "B.pdf")])));
    p.script.push("selection.publish", Fact::Done(()));
    let Candidate::Ready(i) = candidate(&p, &wake(Reason::User), &OPEN, None, 0, &Limits::default()) else { panic!() };
    let names: Vec<_> = projection(&i.payload).get("files").unwrap().as_arr().unwrap().iter().map(|f| f.get("name").unwrap().as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["C.pdf", "A.pdf", "B.pdf"], "provider order kept");
    assert_eq!(summary(&i.payload), "files:3");
    // One file is still an array.
    let one = projection(&InputPayload::Files(vec![file("r1", "A.pdf")]));
    assert_eq!(json::encode_jcs(&one), r#"{"files":[{"mime":"application/pdf","name":"A.pdf","ref":"r1","size":10}],"kind":"files"}"#);
}

#[test]
fn one_multi_file_card_is_one_input() {
    let p = FakePlatform::default();
    let rec = HistoryRecord { id: 5, revision: 2, payload: InputPayload::Files(vec![file("a", "A"), file("b", "B"), file("c", "C")]), no_auto_egress: false, source: "files".into() };
    p.script.push("history.readCard", Fact::Done(rec.clone()));
    let i = from_card(&p, &wake(Reason::User), 5, 2, &OPEN, &Limits::default()).unwrap();
    assert_eq!((i.origin, i.retention, i.binding.card), (Origin::History, Retention::Existing, Some((5, 2))));
    assert_eq!(single(vec![i.clone()]).unwrap(), i);
    // Two cards, two wakes, or nothing: refused.
    assert_eq!(single(vec![i.clone(), i.clone()]), Err(Why::NotOneInput));
    assert_eq!(single(vec![]), Err(Why::NotOneInput));
    // Paused: the same card runs as a temporary task.
    p.script.push("history.readCard", Fact::Done(rec.clone()));
    assert_eq!(from_card(&p, &wake(Reason::User), 5, 2, &PAUSED, &Limits::default()).unwrap().retention, Retention::Temporary);
    // Revision changed under us, empty list, unreadable: stop.
    p.script.push("history.readCard", Fact::Done(HistoryRecord { revision: 3, ..rec.clone() }));
    assert_eq!(from_card(&p, &wake(Reason::User), 5, 2, &OPEN, &Limits::default()), Err(Why::Stale));
    p.script.push("history.readCard", Fact::Done(HistoryRecord { payload: InputPayload::Files(vec![]), ..rec.clone() }));
    assert_eq!(from_card(&p, &wake(Reason::User), 5, 2, &OPEN, &Limits::default()), Err(Why::Invalid(Invalid::NoFiles)));
    p.script.push("history.readCard", Fact::<HistoryRecord>::Unknown);
    assert_eq!(from_card(&p, &wake(Reason::User), 5, 2, &OPEN, &Limits::default()), Err(Why::ReadUnknown));
    // A card read never touches the selection adapter.
    assert_eq!(probe(&p), [0, 0, 0]);
}

#[test]
fn projections_refuse_what_they_cannot_state() {
    let l = Limits { max_text_bytes: 8, max_files: 2, ..Limits::default() };
    let f = |n: &str, m: &str| InputPayload::Files(vec![FileMeta { mime: m.into(), ..file("r", n) }]);
    assert_eq!(validate(&InputPayload::Text("123456789".into()), &l), Err(Invalid::TooLong));
    assert_eq!(validate(&InputPayload::Text("12345678".into()), &l), Ok(()));
    assert_eq!(validate(&f("a/b.pdf", "application/pdf"), &l), Err(Invalid::BadName));
    assert_eq!(validate(&f("..", "application/pdf"), &l), Err(Invalid::BadName));
    assert_eq!(validate(&f("a\\b", "application/pdf"), &l), Err(Invalid::BadName));
    assert_eq!(validate(&f("a.pdf", "Application/PDF"), &l), Err(Invalid::BadMime));
    assert_eq!(validate(&f("a.bin", "application/octet-stream"), &l), Ok(()));
    assert_eq!(validate(&InputPayload::Files(vec![file("r", "a"), file("r", "b")]), &l), Err(Invalid::DuplicateRef));
    assert_eq!(validate(&InputPayload::Files(vec![file("1", "a"), file("2", "b"), file("3", "c")]), &l), Err(Invalid::TooManyFiles));
    assert_eq!(validate(&InputPayload::Files(vec![FileMeta { size: MAX_SAFE + 1, ..file("r", "a") }]), &l), Err(Invalid::BadSize));
    let img = |w, h, m: &str| InputPayload::Image { reference: "i".into(), width: w, height: h, mime: m.into() };
    assert_eq!(validate(&img(0, 4, "image/png"), &l), Err(Invalid::BadImage));
    assert_eq!(validate(&img(2, 4, "application/pdf"), &l), Err(Invalid::BadMime));
    assert_eq!(validate(&img(2, 4, "image/png"), &l), Ok(()));
    // Summaries carry type and count only.
    assert_eq!(summary(&InputPayload::Text("机密 内容".into())), "text:5");
}

#[test]
fn click_revalidation_rejects_any_drift() {
    let p = FakePlatform::default();
    p.script.push("selection.probe", ident(false));
    p.script.push("selection.read", Fact::Done(InputPayload::Text("x".into())));
    p.script.push("selection.publish", Fact::Done(()));
    let Candidate::Ready(i) = candidate(&p, &wake(Reason::User), &OPEN, None, 0, &Limits::default()) else { panic!() };
    let base = now_of(&i);
    for bad in [Now { wake: "w2".into(), ..base.clone() }, Now { source: "x".into(), ..base.clone() }, Now { focus_epoch: 2, ..base.clone() },
        Now { policy_revision: 8, ..base.clone() }, Now { chain_intact: false, ..base.clone() }] {
        assert_eq!(revalidate(&i, &bad), Err(Why::Stale), "{bad:?}");
    }
    // A selection candidate is not tied to the clipboard generation (a copy elsewhere only
    // affects automatic write-back later, see I4).
    revalidate(&i, &Now { clipboard_epoch: 18, ..base }).unwrap();
}

#[test]
fn unpublished_summary_is_no_candidate() {
    let p = FakePlatform::default();
    p.script.push("selection.probe", ident(false));
    p.script.push("selection.read", Fact::Done(InputPayload::Text("x".into())));
    p.script.push("selection.publish", Fact::<()>::Unknown);
    assert_eq!(candidate(&p, &wake(Reason::User), &OPEN, None, 0, &Limits::default()), Candidate::None(Why::ReadUnknown));
    assert_eq!(probe(&p), [1, 1, 1]);
}
