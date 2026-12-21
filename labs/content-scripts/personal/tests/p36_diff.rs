//! P36: host line diff with character views, budgets and exact sides.
use cs_personal::diff::*;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

fn d(a: &str, b: &str) -> Diff { diff(a, b, Budget::default(), &AtomicBool::new(false)) }
fn ops(a: &str, b: &str) -> (Vec<Op>, Stats) { match d(a, b) { Diff::Changes { ops, stats } => { assert_eq!(sides(a, b, &ops), (a.to_string(), b.to_string())); (ops, stats) } x => panic!("{x:?}") } }
fn st(same: usize, added: usize, removed: usize, changed: usize) -> Stats { Stats { same, added, removed, changed } }

#[test]
fn p36_the_named_cases() {
    assert_eq!(d("a\nb\n", "a\nb\n"), Diff::Same { lines: 2 });
    assert_eq!(d("", ""), Diff::Same { lines: 0 });
    assert_eq!(ops("", "新\n").1, st(0, 1, 0, 0), "empty input");
    assert_eq!(ops("旧\n", "").1, st(0, 0, 1, 0), "empty output");
    // Line ends only: a change, named as such, bytes untouched.
    let (o, s) = ops("a\nb\n", "a\r\nb\r\n");
    assert_eq!(s, st(0, 0, 0, 2));
    let j = cs_contract::json::encode_jcs(&to_json("a\nb\n", "a\r\nb\r\n", &d("a\nb\n", "a\r\nb\r\n"), 3));
    assert!(j.contains("只差换行符") && j.contains("CRLF") && j.contains("\"LF\""), "{j}");
    assert!(matches!(&o[0], Op::Mod { chars: Some(c), .. } if c.contains(&Seg::Add("\r".into()))));
    // Emoji and joined sequences stay whole characters in the character view.
    let (o, _) = ops("大家点赞👍收到\n", "大家点赞👨‍👩‍👧收到\n");
    if let Op::Mod { chars: Some(c), .. } = &o[0] { assert!(c.iter().any(|s| matches!(s, Seg::Del(t) if t == "👍"))); } else { panic!() }
    // Mixed line ends.
    let (_, s) = ops("a\r\nb\nc\r", "a\r\nb\r\nc\r");
    assert_eq!(s, st(2, 0, 0, 1));
    // Code indentation.
    let (o, s) = ops("fn main() {\n    x();\n}\n", "fn main() {\n        x();\n}\n");
    assert_eq!(s, st(2, 0, 0, 1));
    assert!(matches!(&o[1], Op::Mod { chars: Some(c), .. } if c.contains(&Seg::Add("    ".into()))));
    // Deleting the end, and an unterminated last line.
    assert_eq!(ops("一\n二\n三\n", "一\n二\n").1, st(2, 0, 1, 0));
    assert_eq!(ops("一\n二", "一\n二\n").1, st(1, 0, 0, 1));
    // Insertions in the middle keep alignment.
    assert_eq!(ops("a\nb\nc\n", "a\nx\nb\nc\n").1, st(3, 1, 0, 0));
}

#[test]
fn p36_budgets_summarise_never_same() {
    let never_same = |x: Diff| { assert!(!matches!(x, Diff::Same { .. } | Diff::Changes { .. }), "{x:?}"); x };
    let big_a = "行\n".repeat(30_000);
    let big_b = big_a.clone() + "尾\n";
    assert!(matches!(never_same(d(&big_a, &big_b)), Diff::Summary { why: "lines", same_head: 30_000, .. }));
    // Repeated long lines, all of them changed: too many edits.
    let a: String = (0..6_000).map(|i| format!("{}{}\n", "长".repeat(200), i % 2)).collect();
    let b: String = (0..6_000).map(|i| format!("{}{}\n", "长".repeat(200), 2 + i % 3)).collect();
    assert!(matches!(never_same(diff(&a, &b, Budget { max_edits: 100, ..Budget::default() }, &AtomicBool::new(false))), Diff::Summary { why: "edits", .. }));
    // A very long single line: a line change without a character view.
    let (o, _) = ops(&"x".repeat(100_000), &("x".repeat(99_999) + "y"));
    assert!(matches!(&o[0], Op::Mod { chars: None, .. }));
    // Time and cancel.
    let a: String = (0..20_000).map(|i| format!("{i}\n")).collect();
    let b: String = (0..20_000).map(|i| format!("{}\n", i * 7 % 20_000)).collect();
    assert!(matches!(never_same(diff(&a, &b, Budget { time: Duration::ZERO, max_edits: 100_000, ..Budget::default() }, &AtomicBool::new(false))), Diff::Summary { why: "time", .. }));
    assert_eq!(diff(&a, &b, Budget { max_edits: 100_000, ..Budget::default() }, &AtomicBool::new(true)), Diff::Cancelled);
}

#[test]
fn p36_random_pairs_rebuild_exactly() {
    let mut seed: u64 = 0x5eed;
    let mut next = || { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (seed >> 33) as usize };
    let words = ["a", "b", "甲", "😀", " ", "\t", "", "x y"];
    let eols = ["\n", "\r\n", "\r", ""];
    for _ in 0..300 {
        let (n1, n2) = (next() % 12, next() % 12);
        let mut gen = |n: usize| -> String { (0..n).map(|_| format!("{}{}", words[next() % words.len()], eols[next() % 3])).collect::<String>() + eols[next() % 4] };
        let (a, b) = (gen(n1), gen(n2));
        match d(&a, &b) {
            Diff::Same { .. } => assert_eq!(a, b),
            Diff::Changes { ops, stats } => {
                assert_ne!(a, b);
                assert_eq!(sides(&a, &b, &ops), (a.clone(), b.clone()));
                assert_eq!(stats.same + stats.removed + stats.changed, lines(&a).len());
                assert_eq!(stats.same + stats.added + stats.changed, lines(&b).len());
            }
            x => panic!("{x:?}"),
        }
    }
}

/// The offline view's data (ui/test/fixtures/diffs.json): each named case as the host sends it.
#[test]
fn p36_view_fixture_is_current() {
    use cs_contract::json::{encode_jcs, Json};
    let cases: [(&str, &str, &str); 10] = [
        ("same", "周会\n行动项\n", "周会\n行动项\n"),
        ("emptyOut", "周会\n", ""),
        ("eol", "a\nb\n", "a\r\nb\r\n"),
        ("emoji", "大家点赞👍收到\n好\n", "大家点赞👨‍👩‍👧收到\n好\n"),
        ("mixed", "a\r\nb\nc\r", "a\r\nb\r\nc\r"),
        ("indent", "fn main() {\n    x();\n}\n", "fn main() {\n        x();\n}\n"),
        ("tail", "一\n二\n三\n", "一\n二\n"),
        ("tidy", "  周会  \n\n\n    fn main() {}\n  行动项：发周报  \n", "- 周会\n\n- fn main() {}\n- 行动项：发周报\n"),
        ("sample", "Apple\napple\nAPPLE\n", "Apple\n"),
        ("long", &"相同的一行\n".repeat(40), &("相同的一行\n".repeat(20) + "改过的一行\n" + &"相同的一行\n".repeat(19))),
    ];
    let mut kv: Vec<(String, Json)> = cases.iter().map(|(k, a, b)| (k.to_string(), to_json(a, b, &d(a, b), 3))).collect();
    let big = "行\n".repeat(30_000);
    kv.push(("summary".into(), to_json(&big, &(big.clone() + "尾\n"), &d(&big, &(big.clone() + "尾\n")), 3)));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/diffs.json");
    let text = encode_jcs(&Json::Obj(kv)) + "\n";
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "diffs.json drifted: rerun with CS_FIXTURES_WRITE=1 after checking");
}
