//! P13-04: the dual-platform comparison entry, proven on two synthetic reports
//! (`harness/handover/compare-samples/`) that hide two missing probes and a version mismatch.
use cs_harness::compare::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

fn lab() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..") }
fn read(rel: &str) -> String { std::fs::read_to_string(lab().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")) }
fn probe_list() -> Vec<Probe> { probes(&read("harness/handover/probes/probes.tsv")).unwrap() }
fn sum_list() -> BTreeMap<String, String> { sums(&read("harness/handover/probes/inputs/SHA256SUMS")) }
fn sample(name: &str) -> (String, Vec<Row>) {
    (name.to_string(), report(name, &read(&format!("harness/handover/compare-samples/{name}"))).unwrap())
}
fn expected() -> String { read("harness/handover/compare-samples/EXPECTED-PACKAGE").trim().to_string() }
fn class(o: &Outcome, stem: &str, p: &str) -> &'static str { o.classes[&(stem.to_string(), p.to_string())] }

/// A report row for `id` with every field 未测 apart from what `set` gives.
fn row(id: &str, exp: &str, set: &[(&str, &str)]) -> Row {
    let mut r: Row = FIELDS.iter().map(|f| (f.to_string(), "未测".to_string())).collect();
    r.insert("探针 ID".into(), id.into());
    r.insert("实验 ID".into(), exp.into());
    r.insert("包摘要".into(), "a".repeat(64));
    r.insert("设计摘要".into(), "b".repeat(64)); // P28-04
    r.insert("证据等级".into(), "未测".into());
    r.insert("结论".into(), "待测".into());
    for (k, v) in set { r.insert(k.to_string(), v.to_string()); }
    r
}
/// One complete, untested report per platform.
fn untested(plat_suffix: &str) -> Vec<Row> {
    probe_list().iter().filter(|p| p.id.ends_with(plat_suffix)).map(|p| row(&p.id, &p.experiment, &[])).collect()
}

#[test]
fn report_fields_follow_the_evidence_template() {
    let fields: Vec<String> = read("harness/handover/probes/EVIDENCE-TEMPLATE.md")
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- **"))
        .filter_map(|l| l.split("**").next())
        .map(String::from)
        .collect();
    assert_eq!(fields, FIELDS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
}

#[test]
fn the_two_synthetic_reports_show_missing_items_and_a_version_mismatch() {
    let o = compare(&probe_list(), &sum_list(), &[sample("windows.tsv"), sample("macos.tsv")], Some(&expected()));
    let has = |s: &str| o.problems.iter().filter(|p| p.contains(s)).count();
    assert_eq!(has("缺项：E05-TXN-CRASH-M"), 1, "{:#?}", o.problems);
    assert_eq!(has("缺项：E11-UPGRADE-M"), 1, "{:#?}", o.problems);
    assert_eq!(has("缺项"), 2, "{:#?}", o.problems);
    assert_eq!(has("版本错配：包摘要不一致"), 1, "{:#?}", o.problems);
    assert_eq!(has("版本错配：macos.tsv 的包摘要不是期望的"), 1, "{:#?}", o.problems);
    assert_eq!(has("E06-PERM-EFFECTIVE-W: 证据等级为模拟，结论不能写通过"), 1);
    assert_eq!(has("E01-SEL-NEG-M: 写成真实通过但最小证据缺"), 1);
    // P28-04 (approved change, raw output in evidence/p28): a scoped pass now
    // also needs its minimal evidence, so the sample's E01-SEL-NEG-W is flagged.
    assert_eq!(has("E01-SEL-NEG-W: 写成平台限定通过但最小证据缺"), 1);
    assert_eq!(o.problems.len(), 7, "{:#?}", o.problems);
    // Every class appears, and none of the weaker ones is counted as a pass.
    assert_eq!(class(&o, "E01-SEL-TEXT", "windows"), "真实通过");
    assert_eq!(class(&o, "E01-SEL-TEXT", "macos"), "失败");
    assert_eq!(class(&o, "E01-SEL-NEG", "windows"), "未测"); // P28-04: was 平台限定 before minimal evidence was required
    assert_eq!(class(&o, "E01-SEL-NEG", "macos"), "未测");
    assert_eq!(class(&o, "E02-SHOT-POS", "windows"), "失败");
    assert_eq!(class(&o, "E03-RAISE-GEOM", "windows"), "模拟");
    assert_eq!(class(&o, "E06-PERM-EFFECTIVE", "windows"), "模拟");
    assert_eq!(class(&o, "E04-COPY", "windows"), "环境阻塞");
    assert_eq!(class(&o, "E05-TXN-CRASH", "macos"), "未测");
    let t = table(&o);
    assert!(t.lines().any(|l| l.starts_with("E01-SEL-TEXT\t真实通过\t失败\t两端不一致")), "{t}");
    assert_eq!(t.lines().count(), 1 + 18); // P28-05: four more probes per platform
}

#[test]
fn complete_untested_reports_have_no_problem_and_nothing_passes() {
    let o = compare(&probe_list(), &sum_list(), &[("w".into(), untested("-W")), ("m".into(), untested("-M"))], None);
    assert!(o.problems.is_empty(), "{:#?}", o.problems);
    assert_eq!(o.classes.len(), 36); // P28-05: 28 + 8
    assert!(o.classes.values().all(|c| *c == "未测"));
}

#[test]
fn unredacted_cells_and_foreign_corpus_are_refused() {
    let sums = sum_list();
    let plain = format!("plain.txt={}", sums["plain.txt"]);
    let mut w = untested("-W");
    let set = |rows: &mut Vec<Row>, id: &str, k: &str, v: &str| {
        rows.iter_mut().find(|r| r["探针 ID"] == id).unwrap().insert(k.into(), v.into());
    };
    set(&mut w, "E01-SEL-TEXT-W", "复现步骤", r"打开 C:\Users\someone\Desktop\a.txt");
    set(&mut w, "E01-SEL-NEG-W", "已知限制", "联系 someone@example.com");
    set(&mut w, "E01-FOCUS-KEYS-W", "语料 ID", "real-clipboard.txt=00");
    set(&mut w, "E02-SHOT-POS-W", "语料 ID", &plain); // registered, but not one of this probe's inputs
    set(&mut w, "E02-SHOT-NEG-W", "语料 ID", "plain.txt=0000");
    set(&mut w, "E03-RAISE-GEOM-W", "结论", "差不多");
    set(&mut w, "E04-COPY-W", "证据等级", "听说");
    set(&mut w, "E04-REPLACE-W", "结论", "不适用"); // without a reason
    set(&mut w, "E05-TXN-CRASH-W", "实验 ID", "E04");
    let o = compare(&probe_list(), &sums, &[("w".into(), w)], None);
    let has = |s: &str| o.problems.iter().any(|p| p.contains(s));
    for want in [
        "E01-SEL-TEXT-W: 字段 复现步骤 含用户目录路径",
        "E01-SEL-NEG-W: 字段 已知限制 含邮件地址",
        "E01-FOCUS-KEYS-W: 语料 real-clipboard.txt 不是登记的合成输入",
        "E02-SHOT-POS-W: 语料 plain.txt 不在该探针声明的合成输入中",
        "E02-SHOT-NEG-W: 语料 plain.txt 摘要与 SHA256SUMS 不符",
        "E03-RAISE-GEOM-W: 结论 差不多 不是五种之一",
        "E04-COPY-W: 证据等级 听说",
        "E04-REPLACE-W: 不适用须给出理由",
        "E05-TXN-CRASH-W: 实验 ID E04 与探针的 E05 不符",
    ] {
        assert!(has(want), "缺少问题 {want}：{:#?}", o.problems);
    }
    assert_eq!(o.problems.len(), 9, "{:#?}", o.problems);
}

#[test]
fn duplicates_unknown_probes_and_mixed_platforms_are_refused() {
    let mut w = untested("-W");
    w.push(w[0].clone());
    w.push(row("E99-NOPE-W", "E99", &[]));
    w.push(row("E01-SEL-TEXT-M", "E01", &[]));
    let o = compare(&probe_list(), &sum_list(), &[("w".into(), w)], None);
    let has = |s: &str| o.problems.iter().any(|p| p.contains(s));
    assert!(has("E01-SEL-TEXT-W: 重复"), "{:#?}", o.problems);
    assert!(has("E99-NOPE-W: 未知探针"));
    assert!(has("w: 一份报告混有两端的探针"));
}

#[test]
fn a_report_with_the_wrong_header_is_unusable() {
    assert!(report("x", "探针 ID\t结论\nE01-SEL-TEXT-W\t通过\n").is_err());
    let good = FIELDS.join("\t");
    assert!(report("x", &format!("\u{feff}{good}\n")).unwrap().is_empty(), "a UTF-8 BOM from Windows tools is accepted");
    assert!(report("x", &format!("{good}\r\n")).is_ok(), "CRLF is accepted");
}

#[test]
fn the_entry_exits_3_on_problems_and_0_on_a_clean_pair() {
    let bin = env!("CARGO_BIN_EXE_cs-compare");
    let dir = lab().join("harness/handover/probes");
    let samples = lab().join("harness/handover/compare-samples");
    let out = Command::new(bin)
        .args(["--probes", dir.to_str().unwrap(), "--expect", &expected()])
        .arg(samples.join("windows.tsv"))
        .arg(samples.join("macos.tsv"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(3), "{text}");
    assert!(text.contains("问题\t7"), "{text}"); // P28-04: was 6

    let tmp = std::env::temp_dir().join(format!("cs-compare-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    for (name, suffix) in [("w.tsv", "-W"), ("m.tsv", "-M")] {
        let rows = untested(suffix);
        let body: Vec<String> = rows.iter().map(|r| FIELDS.iter().map(|f| r[*f].clone()).collect::<Vec<_>>().join("\t")).collect();
        std::fs::write(tmp.join(name), format!("{}\n{}\n", FIELDS.join("\t"), body.join("\n"))).unwrap();
    }
    let out = Command::new(bin).args(["--probes", dir.to_str().unwrap()]).arg(tmp.join("w.tsv")).arg(tmp.join("m.tsv")).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    let out = Command::new(bin).args(["--probes", dir.to_str().unwrap()]).arg(tmp.join("missing.tsv")).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    std::fs::remove_dir_all(&tmp).unwrap();
}

/// P13-05: real selection write-back stays closed until E01, both E04 paths and E06 have passed
/// on that platform with no problem left in the comparison.
#[test]
fn the_writeback_gate_opens_only_on_real_passes_without_problems() {
    let sums_all = sum_list();
    let passed = |suffix: &str, scoped: &[&str]| -> Vec<Row> {
        probe_list()
            .iter()
            .filter(|p| p.id.ends_with(suffix))
            .map(|p| {
                let stem = p.id.trim_end_matches(suffix);
                if !WRITEBACK_GATE.contains(&stem) { return row(&p.id, &p.experiment, &[]); }
                let mut set: Vec<(&str, &str)> = p.minimal.iter().map(|f| (f.as_str(), "合成：已填")).collect();
                set.retain(|(f, _)| !["探针 ID", "实验 ID", "包摘要", "设计摘要", "系统及架构", "语料 ID"].contains(f));
                // P28-04: a pass names the platform it was observed on.
                set.push(("系统及架构", if suffix == "-W" { "Windows 11 x64（合成报告）" } else { "macOS 15 arm64（合成报告）" }));
                set.push(("结论", "通过"));
                set.push(("证据等级", if scoped.contains(&stem) { "平台限定" } else { "真实" }));
                set.push(("已知限制", "合成：仅限某系统版本"));
                let corpus = p.inputs.iter().map(|n| format!("{n}={}", sums_all[n])).collect::<Vec<_>>().join(",");
                let mut r = row(&p.id, &p.experiment, &set);
                r.insert("语料 ID".into(), if corpus.is_empty() { "无".into() } else { corpus });
                r
            })
            .collect()
    };
    let (probes, sums) = (probe_list(), sum_list());
    // P28-04: the gate is only decided for a pinned package and design (the rows carry a…64 and b…64).
    let (pkg, design) = ("a".repeat(64), "b".repeat(64));
    let pin = Expect { package: Some(&pkg), design: Some(&design) };
    let compare = |p: &[Probe], s: &BTreeMap<String, String>, r: &[(String, Vec<Row>)], _: Option<&str>| compare_with(p, s, r, pin);
    // Both untested: closed on both sides, every gate probe named.
    let o = compare(&probes, &sums, &[("w".into(), untested("-W")), ("m".into(), untested("-M"))], None);
    let why = writeback_gate(&o, "windows").unwrap_err();
    assert_eq!(why.len(), WRITEBACK_GATE.len(), "{why:#?}");
    // Windows gate passed, macOS untested: open on Windows only.
    let o = compare(&probes, &sums, &[("w".into(), passed("-W", &[])), ("m".into(), untested("-M"))], None);
    assert_eq!(writeback_gate(&o, "windows"), Ok(vec![]), "{:#?}", o.problems);
    assert!(writeback_gate(&o, "macos").is_err());
    // A scoped pass opens it only within that scope, and says so.
    let o = compare(&probes, &sums, &[("w".into(), passed("-W", &["E04-COPY"]))], None);
    assert_eq!(writeback_gate(&o, "windows"), Ok(vec!["E04-COPY".to_string()]));
    // One gate probe failed: closed.
    let mut w = passed("-W", &[]);
    w.iter_mut().find(|r| r["探针 ID"] == "E04-REPLACE-W").unwrap().insert("结论".into(), "失败".into());
    let o = compare(&probes, &sums, &[("w".into(), w)], None);
    assert_eq!(writeback_gate(&o, "windows"), Err(vec!["E04-REPLACE 在 windows 为失败".to_string()]));
    // Everything passed but the comparison has a problem (a probe missing): closed.
    let mut w = passed("-W", &[]);
    w.retain(|r| r["探针 ID"] != "E11-UPGRADE-W");
    let o = compare(&probes, &sums, &[("w".into(), w)], None);
    let why = writeback_gate(&o, "windows").unwrap_err();
    assert!(why[0].contains("比对仍有 1 个问题"), "{why:#?}");
    assert!(writeback_gate(&o, "linux").is_err());
}

#[test]
fn the_entry_exits_4_while_the_writeback_gate_is_closed() {
    let bin = env!("CARGO_BIN_EXE_cs-compare");
    let dir = lab().join("harness/handover/probes");
    let samples = lab().join("harness/handover/compare-samples");
    let out = Command::new(bin).args(["--probes", dir.to_str().unwrap(), "--gate", "windows"]).arg(samples.join("windows.tsv")).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(4), "{text}");
    assert!(text.contains("写回门槛\twindows\t未满足") && text.contains("E04-COPY 在 windows 为环境阻塞"), "{text}");
}
