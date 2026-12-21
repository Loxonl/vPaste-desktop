//! P25-02 / P25-03 / P25-07: the offline author practice set (checks/tests/author-practice).
//! Ten synthetic requests: simple clean-up, merging items, an image, a form, an offline panel,
//! a restricted online capability, one unsupported need rewritten to a supported one, and three
//! unsupported needs answered in words. Every package and every reply is hand-written for
//! practice (no model was called); REQUESTS.tsv says so. Statically, with the real importer:
//! each legal package imports and runs with no finding; each typical mistake is reported at its
//! own line and column, with its kind, code and field, and a concrete fix; the fixed version
//! keeps the id, raises the version and has no finding; an explanation carries no script mark
//! and says why and what to do instead. Running the packages is harness/tests/practice_p25.rs.
use cs_checks::author::{check_text, Level};
use cs_contract::json::Json;
use std::path::{Path, PathBuf};

fn dir() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/author-practice") }
fn read(n: &str) -> String { std::fs::read_to_string(dir().join(n)).unwrap_or_else(|_| panic!("{n}")) }
/// id and version from line 2 as written (an error file's manifest may be the very thing the
/// checker refuses, so it is read here with the plain JSON parser).
fn idv(t: &str) -> (String, String) {
    let line = t.lines().nth(1).unwrap().strip_prefix("// @manifest ").unwrap();
    let m = cs_contract::json::parse(line, &cs_contract::json::ParseOptions::WIRE).unwrap();
    let g = |k: &str| m.get(k).and_then(Json::as_str).unwrap().to_string();
    (g("id"), g("version"))
}

#[test]
fn p25_practice_set_reports_each_mistake_where_it_is_and_the_fix_passes() {
    let tsv = read("REQUESTS.tsv");
    assert!(read("README.md").contains("人工编写"), "the set says it is hand-written");
    let mut kinds = std::collections::BTreeSet::new();
    for line in tsv.lines().skip(1) {
        let c: Vec<&str> = line.split('\t').collect();
        let (id, cat, legal, error, expect, eline, needle, fixed) = (c[0], c[1], c[4], c[5], c[6], c[7], c[8], c[9]);
        kinds.insert(cat.to_string());
        if expect == "explanation" {
            let t = read(fixed);
            let r = check_text(&t);
            assert!(!r.accepted && !t.contains("@vpaste-script") && !t.contains("```"), "{id}");
            assert!(t.contains("不能") && t.contains("可以换一种做法"), "{id}: says why and what instead");
            continue;
        }
        if legal != "-" {
            let r = check_text(&read(legal));
            assert!(r.accepted && r.runnable && r.findings.is_empty(), "{id} legal: {:?}", r.findings);
        }
        let et = read(error);
        let r = check_text(&et);
        let parts: Vec<&str> = expect.split(':').collect();
        let f = &r.findings[0];
        assert_eq!(f.kind.as_str(), parts[1], "{id} kind");
        match parts[0] {
            "rejected" => {
                assert!(!r.accepted && f.level == Level::Error, "{id}");
                assert_eq!(f.code, Some(parts[2]), "{id} code");
                if let Some(field) = parts.get(3) { assert_eq!(f.field.as_deref(), Some(*field), "{id} field"); }
            }
            "hint" => assert!(r.accepted && r.runnable && f.level == Level::Hint, "{id}"),
            other => panic!("{other}"),
        }
        let n: usize = eline.parse().unwrap();
        let l = et.lines().nth(n - 1).unwrap();
        let col = l[..l.find(needle).unwrap_or_else(|| panic!("{id}: needle"))].chars().count() + 1;
        assert_eq!((f.line, f.column), (Some(n), Some(col)), "{id} place");
        assert!(!f.fix.is_empty() && f.fix != f.message, "{id}: a fix, not the message again");
        let p = r.repair_prompt().unwrap();
        assert!(p.contains(&format!("第 {n} 行第 {col} 列")) && p.contains(&f.fix), "{id}: the repair prompt carries the place and the fix");
        let ft = read(fixed);
        let rf = check_text(&ft);
        assert!(rf.accepted && rf.runnable && rf.findings.is_empty(), "{id} fixed: {:?}", rf.findings);
        let (a, b) = (idv(&et), idv(&ft));
        assert_eq!(a.0, b.0, "{id}: same id");
        assert!(b.1 > a.1, "{id}: version goes up");
    }
    for k in ["简单清理", "多项合并", "图像", "表单", "离线面板", "受限在线", "不支持"] { assert!(kinds.contains(k), "{k}"); }
}

/// P25-04: the offline checker cannot run a script: the crate has no engine at all, and a
/// script whose top level would loop forever or throw is checked like any other text.
#[test]
fn p25_the_static_check_never_runs_the_script() {
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    for e in ["cs-engine", "cs-executor", "cs-harness", "rquickjs", "v8"] { assert!(!toml.contains(e), "{e}"); }
    let legal = read("p01-legal.vps");
    let hostile = legal.replace("async function run(ctx) {", "async function run(ctx) {\n  for (;;) {}\n  throw new Error(\"never\");");
    let t = std::time::Instant::now();
    let r = check_text(&hostile);
    assert!(r.accepted, "{:?}", r.findings);
    assert!(t.elapsed() < std::time::Duration::from_secs(5), "the check did not wait on the body");
}
