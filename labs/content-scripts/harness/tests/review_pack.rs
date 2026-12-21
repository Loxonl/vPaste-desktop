//! P13-06: the reviewer pack's hand-written inputs stay true to the tree.
//! Every key counterexample names a test that exists, every in-process-only reason names a test
//! that exists, and the signoff page is blank and says the implementer must not sign (G-62-2).
use std::path::PathBuf;

fn lab() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..") }
fn read(rel: &str) -> String { std::fs::read_to_string(lab().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")) }
fn rows(rel: &str) -> Vec<Vec<String>> {
    read(rel).lines().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').map(String::from).collect()).collect()
}
fn defines(file: &str, test: &str) -> bool {
    let text = read(file);
    if file.ends_with(".rs") { text.contains(&format!("fn {test}(")) } else { text.contains(&format!("\"{test}\"")) }
}

#[test]
fn every_counterexample_names_an_existing_test() {
    let r = rows("harness/handover/review/counterexamples.tsv");
    assert!(r.len() >= 10, "重点反例太少：{}", r.len());
    for row in &r {
        assert_eq!(row.len(), 4, "{row:?}");
        assert!(row.iter().all(|c| !c.trim().is_empty()), "{row:?}");
        assert!(defines(&row[0], &row[1]), "{} 里找不到测试 {}", row[0], row[1]);
    }
}

#[test]
fn every_in_process_reason_names_an_existing_test() {
    for row in rows("harness/handover/review/inprocess-reasons.tsv") {
        assert_eq!(row.len(), 3, "{row:?}");
        let file = format!("harness/tests/{}.rs", row[0]);
        assert!(defines(&file, &row[1]), "{file} 里找不到测试 {}", row[1]);
        assert!(row[2].chars().count() >= 10, "说明太短：{row:?}");
    }
}

#[test]
fn the_signoff_page_is_blank_and_forbids_the_implementer() {
    let t = read("harness/handover/review/SIGNOFF-TEMPLATE.md");
    assert!(t.contains("**实现方不得签。**"));
    assert!(t.contains("由实现线程启动的任何会话"));
    for field in ["复核人", "与实现的关系声明", "复核的包摘要", "结论", "签字"] {
        let line = t.lines().find(|l| l.starts_with(&format!("| {field} |"))).unwrap_or_else(|| panic!("缺少 {field}"));
        assert!(line.contains("（空"), "{field} 必须留空：{line}");
    }
}

#[test]
fn the_unverified_list_keeps_the_review_and_the_platforms_open() {
    let r = rows("harness/handover/review/unverified.tsv");
    assert!(r.iter().any(|x| x[1].contains("G-62-2")));
    assert!(r.iter().any(|x| x[1].contains("Windows 与 macOS")));
    assert!(r.iter().all(|x| x.len() == 4 && x.iter().all(|c| !c.trim().is_empty())), "{r:?}");
}
