//! P35-04/05: exact comparison, located differences, and the repair hint's two levels.
use cs_personal::samples::*;

fn s(name: &str, input: &str, expected: &str) -> Sample { Sample { id: 1, install: "i".into(), script_id: "x".into(), preset: None, name: name.into(), input: input.into(), expected: expected.into(), revision: 1 } }

#[test]
fn p35_exact_compare_keeps_every_difference() {
    assert_eq!(compare("", ""), Verdict::Pass);
    assert!(matches!(compare("", "\n"), Verdict::Differs { kind: DiffKind::TrailingNewline, .. }));
    assert!(matches!(compare("a\nb\n", "a\nb"), Verdict::Differs { line: 2, column: 2, kind: DiffKind::TrailingNewline, .. }));
    assert!(matches!(compare("a b", "a  b"), Verdict::Differs { line: 1, column: 3, kind: DiffKind::Whitespace, .. }));
    assert!(matches!(compare("café", "cafe\u{301}"), Verdict::Differs { line: 1, column: 4, kind: DiffKind::Unicode, .. }));
    assert!(matches!(compare("ABC", "ＡBC"), Verdict::Differs { line: 1, column: 1, kind: DiffKind::Unicode, .. }));
    assert!(matches!(compare("一\n二\n三\n", "一\n二\n"), Verdict::Differs { line: 3, column: 1, kind: DiffKind::Missing, .. }));
    assert!(matches!(compare("一\n", "一\n二\n"), Verdict::Differs { line: 2, kind: DiffKind::Extra, .. }));
    assert!(matches!(compare("甲乙丙", "甲丁丙"), Verdict::Differs { line: 1, column: 2, kind: DiffKind::Text, expected_len: 3, got_len: 3 }));
    assert_ne!(compare("x", "X"), Verdict::Pass, "case counts");
}

#[test]
fn p35_hint_shows_structure_and_samples_only_on_request() {
    let a = s("大小写", "Apple\napple\n秘密客户名\n", "Apple\napple\n秘密客户名\n");
    let b = s("保序", "b\na\n", "b\na\n");
    let va = compare(&a.expected, "Apple\n秘密客户名\n");
    let plain = fix_hint("按行去重", &[(&a, &va), (&b, &Verdict::Pass)], false);
    assert!(plain.contains("1 个未通过") && plain.contains("大小写") && plain.contains("第 2 行"), "{plain}");
    assert!(!plain.contains("Apple") && !plain.contains("秘密客户名"), "no sample text by default: {plain}");
    let with = fix_hint("按行去重", &[(&a, &va)], true);
    assert!(with.contains("秘密客户名") && with.contains("虚构"));
}

/// X-P46-3: taking the result as the new expectation is refused when the sample changed after the
/// result was shown (an old view never overwrites a newer edit); the current view is accepted once.
#[test]
fn p35_accept_refuses_a_view_of_an_older_revision() {
    use cs_personal::{Experiments, InstallRef, Personal};
    let d = std::env::temp_dir().join(format!("cs-p35c-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let who = InstallRef { install: "i".into(), script_id: "x".into(), origin: "local".into(), version: "1.0.0".into(), digest: "d".into() };
    let id = p.sample_create(&who, None, "多行", "a\n", "A\n").unwrap();
    let old = Viewed { sample: id, revision: 1, output: "旧结果\n".into() };
    p.sample_edit(id, 1, "多行", "a\n", "用户刚改的预期\n", None).unwrap();
    assert_eq!(p.sample_accept(&old), Err(SampleError::Stale));
    assert_eq!(p.sample(id).unwrap().expected, "用户刚改的预期\n");
    let cur = Viewed { sample: id, revision: 2, output: "新结果\n".into() };
    p.sample_accept(&cur).unwrap();
    let now = p.sample(id).unwrap();
    assert_eq!((now.expected.as_str(), now.revision), ("新结果\n", 3));
    assert_eq!(p.sample_accept(&cur), Err(SampleError::Stale), "the same view cannot be taken twice");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

/// P51-04 / X-P51-2: the stale check comes first. A view of an older revision is refused as stale
/// even when its output is also too long, and refusing it does not advance the library clock
/// (M12a, once called equivalent, returned TooLong here and ticked the clock).
#[test]
fn p51_a_stale_view_is_refused_as_stale_before_any_other_check() {
    use cs_personal::{Experiments, InstallRef, Personal};
    let d = std::env::temp_dir().join(format!("cs-p51s-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let who = InstallRef { install: "i".into(), script_id: "x".into(), origin: "local".into(), version: "1.0.0".into(), digest: "d".into() };
    let id = p.sample_create(&who, None, "多行", "a\n", "A\n").unwrap();
    p.sample_edit(id, 1, "多行", "a\n", "用户刚改的预期\n", None).unwrap();
    let clock = p.now;
    let old_and_long = Viewed { sample: id, revision: 1, output: "长".repeat(TEXT_MAX) };
    assert_eq!(p.sample_accept(&old_and_long), Err(SampleError::Stale));
    assert_eq!(p.now, clock, "a refused view leaves the clock where it was");
    let s = p.sample(id).unwrap();
    assert_eq!((s.expected.as_str(), s.revision), ("用户刚改的预期\n", 2));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}
