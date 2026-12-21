//! P39–P41 session rules (memory only), without a child: identity, inheritance, ranges,
//! stale offsets, limits, close.
use cs_personal::derived::*;

fn s(text: &str, temp: bool) -> Session { Session::open("win-1".into(), "run-parent", text, temp, Limits::default()) }
const OK: Result<(), String> = Ok(());

#[test]
fn p39_a_derived_run_carries_nothing_of_its_parent() {
    let mut w = s("一\n二\n", true);
    let r = w.begin(0, None, "i-dedupe", OK, "run-a".into()).unwrap();
    assert_eq!((r.parent_run.as_str(), r.parent_rev, r.input.as_str()), ("run-parent", 0, "一\n二\n"));
    assert!(r.temporary, "temporary is inherited");
    assert!(!r.may_write_back && r.grants.is_empty());
    assert_ne!(r.run_id, "run-parent");
    let mut n = s("x", false);
    assert!(!n.begin(0, None, "i", OK, "run-b".into()).unwrap().temporary);
    assert!(matches!(n.begin(0, None, "i-mail", Err("脚本需要发送邮件，样例里不能使用".into()), "run-c".into()), Err(DeriveError::NotTestable(_))));
}

#[test]
fn p40_ranges_keep_everything_else_and_respect_characters() {
    let t = "甲\n👨‍👩‍👧乙\r\n丙 \n";
    let mut w = s(t, false);
    assert_eq!(w.begin(0, Some((3, 3)), "i", OK, "r0".into()), Err(DeriveError::EmptySelection));
    assert_eq!(w.begin(0, Some((1, 2)), "i", OK, "r1".into()), Err(DeriveError::BadRange), "inside a character");
    let fam = t.find('👨').unwrap();
    assert_eq!(w.begin(0, Some((fam, fam + 4)), "i", OK, "r2".into()), Err(DeriveError::BadRange), "inside a joined emoji");
    let crlf = t.find('\r').unwrap();
    assert_eq!(w.begin(0, Some((0, crlf + 1)), "i", OK, "r3".into()), Err(DeriveError::BadRange), "between CR and LF");
    // The middle line, family included: only that part goes to the script.
    let (a, b) = (fam, crlf);
    let run = w.begin(0, Some((a, b)), "i", OK, "r4".into()).unwrap();
    assert_eq!(run.input, "👨‍👩‍👧乙");
    let Finished::Candidate { id, stale } = w.finish("r4", Ok("家".into())).unwrap() else { panic!() };
    assert!(!stale);
    let rev = w.apply(id).unwrap();
    let now = w.current().unwrap().1.to_string();
    assert_eq!(now, "甲\n家\r\n丙 \n");
    assert_eq!(&now[..a], &t[..a]);
    assert_eq!(&now[now.len() - (t.len() - b)..], &t[b..], "unselected parts exactly equal");
    assert_eq!(w.undo().unwrap(), rev - 1);
    assert_eq!(w.current().unwrap().1, t);
}

#[test]
fn p40_old_offsets_never_land_on_a_new_revision() {
    let mut w = s("a\nb\nc\n", false);
    w.begin(0, Some((2, 3)), "i", OK, "r1".into()).unwrap();
    w.edited("a\nB\nc\n").unwrap();
    let Finished::Candidate { id, stale } = w.finish("r1", Ok("x".into())).unwrap() else { panic!() };
    assert!(stale, "kept to look at, marked stale");
    assert_eq!(w.apply(id), Err(DeriveError::Stale { current: 1 }));
    assert_eq!(w.current().unwrap().1, "a\nB\nc\n", "failure leaves the text as it was");
    assert_eq!(w.begin(0, None, "i", OK, "r2".into()), Err(DeriveError::Stale { current: 1 }));
    assert_eq!(w.finish("nobody", Ok("x".into())), Err(DeriveError::UnknownRun));
    // A failed script leaves the text untouched.
    w.begin(1, Some((0, 1)), "i", OK, "r3".into()).unwrap();
    assert_eq!(w.finish("r3", Err("SCRIPT_ERROR".into())), Ok(Finished::Failed("SCRIPT_ERROR".into())));
    assert_eq!(w.current().unwrap().1, "a\nB\nc\n");
    // Cancelled: its late answer is dropped.
    w.begin(1, None, "i", OK, "r4".into()).unwrap();
    w.cancel("r4");
    assert_eq!(w.finish("r4", Ok("late".into())), Err(DeriveError::Cancelled));
    assert_eq!(w.current().unwrap().1, "a\nB\nc\n");
}

#[test]
fn p41_steps_are_bounded_and_close_releases_everything() {
    let mut w = Session::open("w".into(), "p", "x\n", false, Limits { max_steps: 2, max_bytes: 64, run_ms: 1000 });
    for i in 0..2 { let (r, _) = w.current().unwrap(); w.begin(r, None, "i", OK, format!("s{i}")).unwrap(); w.finish(&format!("s{i}"), Ok(format!("x{i}\n"))).unwrap(); }
    let (r, _) = w.current().unwrap();
    assert_eq!(w.begin(r, None, "i", OK, "s2".into()), Err(DeriveError::StepLimit(2)));
    assert_eq!(w.steps.iter().map(|s| s.state).collect::<Vec<_>>(), ["done", "done"], "no shown revision was dropped");
    let mut m = Session::open("m".into(), "p", &"y".repeat(40), false, Limits { max_steps: 8, max_bytes: 64, run_ms: 1000 });
    assert_eq!(m.begin(0, None, "i", OK, "big".into()), Err(DeriveError::MemoryLimit));
    w.close();
    assert_eq!(w.current(), None);
    assert_eq!(w.held_bytes(), 0);
    assert_eq!(w.begin(0, None, "i", OK, "z".into()), Err(DeriveError::Closed));
    let mut v = s("a", false);
    v.revoke_parent();
    assert_eq!(v.begin(0, None, "i", OK, "r".into()), Err(DeriveError::ParentRevoked));
}
