//! P28-04 / P28-07: the comparison entry refuses evidence that does not describe this candidate.
//!
//! Each test builds synthetic reports (no device was used) and checks one way an old, simulated
//! or incomplete result could otherwise open real selection write-back: results for another
//! package or design, a report in the P14 format, a scoped pass without its minimal evidence, a
//! pass observed on Linux or in a simulation, and a design folder whose digest changed.
use cs_harness::compare::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

fn lab() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..") }
fn read(rel: &str) -> String { std::fs::read_to_string(lab().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")) }
fn probe_list() -> Vec<Probe> { probes(&read("harness/handover/probes/probes.tsv")).unwrap() }
fn sum_list() -> BTreeMap<String, String> { sums(&read("harness/handover/probes/inputs/SHA256SUMS")) }

const PKG: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const OLD_PKG: &str = "c10fafb68eff2f1d63769489c836e200090f75bb785671c23815e717bc14a5bb";
const DESIGN: &str = "2222222222222222222222222222222222222222222222222222222222222222";

fn system(suffix: &str) -> &'static str { if suffix == "-W" { "Windows 11 23H2 x64（合成报告）" } else { "macOS 15.2 arm64（合成报告）" } }

/// A complete synthetic report for one platform: every gate probe passed for real with every
/// minimal field filled, every other probe untested.
fn passed(suffix: &str, pkg: &str, design: &str) -> Vec<Row> {
    let sums = sum_list();
    probe_list()
        .iter()
        .filter(|p| p.id.ends_with(suffix))
        .map(|p| {
            let mut r: Row = FIELDS.iter().map(|f| (f.to_string(), "未测".to_string())).collect();
            r.insert("探针 ID".into(), p.id.clone());
            r.insert("实验 ID".into(), p.experiment.clone());
            r.insert("包摘要".into(), pkg.into());
            r.insert("设计摘要".into(), design.into());
            r.insert("结论".into(), "待测".into());
            if WRITEBACK_GATE.contains(&p.id.trim_end_matches(suffix)) {
                for f in &p.minimal { r.insert(f.clone(), "合成：已填".into()); }
                r.insert("探针 ID".into(), p.id.clone());
                r.insert("实验 ID".into(), p.experiment.clone());
                r.insert("包摘要".into(), pkg.into());
                r.insert("设计摘要".into(), design.into());
                r.insert("系统及架构".into(), system(suffix).into());
                r.insert("后端".into(), "QuickJS-NG".into());
                r.insert("真实目标见证".into(), "合成：文档保存后摘要一致".into());
                let corpus = p.inputs.iter().map(|n| format!("{n}={}", sums[n])).collect::<Vec<_>>().join(",");
                r.insert("语料 ID".into(), if corpus.is_empty() { "无".into() } else { corpus });
                r.insert("证据等级".into(), "真实".into());
                r.insert("结论".into(), "通过".into());
            }
            r
        })
        .collect()
}

fn pinned(pkg: &str, design: &str) -> Expect<'static> {
    Expect { package: Some(Box::leak(pkg.to_string().into_boxed_str())), design: Some(Box::leak(design.to_string().into_boxed_str())) }
}

fn set(rows: &mut [Row], id: &str, k: &str, v: &str) { rows.iter_mut().find(|r| r["探针 ID"] == id).unwrap().insert(k.into(), v.into()); }

#[test]
fn a_complete_pass_opens_the_gate_only_when_package_and_design_are_pinned() {
    let (probes, sums) = (probe_list(), sum_list());
    let w = vec![("w".to_string(), passed("-W", PKG, DESIGN))];
    let o = compare_with(&probes, &sums, &w, pinned(PKG, DESIGN));
    assert!(o.problems.is_empty(), "{:#?}", o.problems);
    assert_eq!(writeback_gate(&o, "windows"), Ok(vec![]));
    // The same reports, nothing pinned: closed, with both reasons.
    let o = compare_with(&probes, &sums, &w, Expect::default());
    let why = writeback_gate(&o, "windows").unwrap_err();
    assert!(why.iter().any(|w| w.contains("没有指定期望包摘要")) && why.iter().any(|w| w.contains("没有指定期望设计摘要")), "{why:#?}");
    assert_eq!(why.len(), 2, "{why:#?}");
}

#[test]
fn results_for_an_older_package_or_another_design_cannot_sign_this_candidate() {
    let (probes, sums) = (probe_list(), sum_list());
    // Every gate probe passed, but for the P14 package: the comparison names it and the gate stays closed.
    let old = vec![("w".to_string(), passed("-W", OLD_PKG, DESIGN))];
    let o = compare_with(&probes, &sums, &old, pinned(PKG, DESIGN));
    assert!(o.problems.iter().any(|p| p.contains("版本错配：w 的包摘要不是期望的")), "{:#?}", o.problems);
    assert!(writeback_gate(&o, "windows").is_err());
    // Tested against another design version.
    let other = vec![("w".to_string(), passed("-W", PKG, &"3".repeat(64)))];
    let o = compare_with(&probes, &sums, &other, pinned(PKG, DESIGN));
    assert!(o.problems.iter().any(|p| p.contains("设计版本不符")), "{:#?}", o.problems);
    assert!(writeback_gate(&o, "windows").is_err());
    // Two designs mixed in one comparison, even with nothing pinned.
    let mut w = passed("-W", PKG, DESIGN);
    set(&mut w, "E04-COPY-W", "设计摘要", &"3".repeat(64));
    let o = compare_with(&probes, &sums, &[("w".into(), w), ("m".into(), passed("-M", PKG, DESIGN))], Expect::default());
    assert!(o.problems.iter().any(|p| p.contains("设计版本混用")), "{:#?}", o.problems);
    // A pinned value that is not a full digest is itself a problem.
    let o = compare_with(&probes, &sums, &[("w".into(), passed("-W", "630eec", DESIGN))], pinned("630eec", DESIGN));
    assert!(o.problems.iter().any(|p| p.contains("不是完整的 SHA-256")), "{:#?}", o.problems);
}

#[test]
fn a_report_in_the_p14_format_is_refused_with_the_reason() {
    let old: Vec<&str> = FIELDS.iter().copied().filter(|f| *f != "设计摘要").collect();
    let e = report("w.tsv", &format!("{}\n", old.join("\t"))).unwrap_err();
    assert!(e.contains("P14 及更早格式") && e.contains("不能签署新候选"), "{e}");
}

#[test]
fn a_scoped_pass_needs_the_same_minimal_evidence_as_a_real_one() {
    let (probes, sums) = (probe_list(), sum_list());
    let mut w = passed("-W", PKG, DESIGN);
    set(&mut w, "E04-REPLACE-W", "证据等级", "平台限定");
    set(&mut w, "E04-REPLACE-W", "已知限制", "合成：仅限记事本 11");
    set(&mut w, "E04-REPLACE-W", "真实目标见证", "未测");
    let o = compare_with(&probes, &sums, &[("w".into(), w)], pinned(PKG, DESIGN));
    assert!(o.problems.iter().any(|p| p.contains("E04-REPLACE-W: 写成平台限定通过但最小证据缺 真实目标见证")), "{:#?}", o.problems);
    assert_eq!(o.classes[&("E04-REPLACE".to_string(), "windows".to_string())], "未测");
    assert!(writeback_gate(&o, "windows").is_err());
}

#[test]
fn a_pass_observed_on_linux_or_in_a_simulation_is_not_a_device_pass() {
    let (probes, sums) = (probe_list(), sum_list());
    for (field, value, want) in [
        ("系统及架构", "Ubuntu 24.04 x64（云端）", "不是 windows 实机"),
        ("系统及架构", "macOS 15 arm64", "不是 windows 实机"),
        ("系统及架构", "Windows 11 on WSL", "不是 windows 实机"),
        ("后端", "QuickJS-NG，合成宿主", "含“合成宿主”"),
        ("真实目标见证", "jsdom 页面结构一致", "含“jsdom”"),
        ("真实目标见证", "云端回放与实机一致", "含“回放”"),
    ] {
        let mut w = passed("-W", PKG, DESIGN);
        set(&mut w, "E01-SEL-TEXT-W", field, value);
        let o = compare_with(&probes, &sums, &[("w".into(), w)], pinned(PKG, DESIGN));
        assert!(o.problems.iter().any(|p| p.starts_with("w E01-SEL-TEXT-W") && p.contains(want)), "{field}={value}: {:#?}", o.problems);
        assert!(writeback_gate(&o, "windows").is_err(), "{field}={value}");
    }
}

#[test]
fn the_design_digest_follows_the_files_not_the_folder() {
    let base = std::env::temp_dir().join(format!("cs-design-{}", std::process::id()));
    let (a, b) = (base.join("甲 目录"), base.join("b"));
    for d in [&a, &b] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("01-decisions.md"), "合成设计一\n").unwrap();
        std::fs::write(d.join("vPaste脚本生成规范.md"), "合成设计二\n").unwrap();
    }
    std::fs::write(b.join("notes.txt"), "不是设计文件\n").unwrap();
    let (da, na) = design_digest(&a).unwrap();
    let (db, nb) = design_digest(&b).unwrap();
    assert_eq!((da.as_str(), na), (db.as_str(), nb), "folder name and non-.md files do not matter");
    std::fs::write(b.join("01-decisions.md"), "合成设计一（改）\n").unwrap();
    assert_ne!(design_digest(&b).unwrap().0, da);
    assert!(design_digest(&base.join("空")).is_err());
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn the_entry_keeps_the_gate_closed_unless_package_and_design_are_given() {
    let bin = env!("CARGO_BIN_EXE_cs-compare");
    let dir = lab().join("harness/handover/probes");
    let tmp = std::env::temp_dir().join(format!("cs-compare-p28-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let rows = passed("-W", PKG, DESIGN);
    let body: Vec<String> = rows.iter().map(|r| FIELDS.iter().map(|f| r[*f].clone()).collect::<Vec<_>>().join("\t")).collect();
    std::fs::write(tmp.join("w.tsv"), format!("{}\n{}\n", FIELDS.join("\t"), body.join("\n"))).unwrap();
    let run = |extra: &[&str]| {
        let out = Command::new(bin).args(["--probes", dir.to_str().unwrap(), "--gate", "windows"]).args(extra).arg(tmp.join("w.tsv")).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let (code, text) = run(&[]);
    assert_eq!(code, Some(4), "{text}");
    assert!(text.contains("没有指定期望包摘要") && text.contains("没有指定期望设计摘要"), "{text}");
    let (code, text) = run(&["--expect", PKG]);
    assert_eq!(code, Some(4), "{text}");
    let (code, text) = run(&["--expect", PKG, "--design", DESIGN]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("写回门槛\twindows\t满足"), "{text}");
    let (code, text) = run(&["--expect", OLD_PKG, "--design", DESIGN]);
    assert_eq!(code, Some(4), "{text}");
    let out = Command::new(bin).args(["--design-digest", tmp.to_str().unwrap()]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "a folder without .md files has no design digest");
    let out = Command::new(bin).args(["--design-digest", dir.to_str().unwrap()]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0));
    assert!(text.split('\t').next().map_or(false, |d| d.len() == 64), "{text}");
    std::fs::remove_dir_all(&tmp).unwrap();
}

/// P28-07: a full rehearsal on synthetic dual reports. Starting from two reports that open the
/// gate on both platforms, break exactly one precondition at a time and check that the gate of
/// that platform never opens. This does not replace the independent review (G-62-2).
#[test]
fn every_single_failed_precondition_keeps_the_gate_closed() {
    let (probes, sums) = (probe_list(), sum_list());
    let base = || vec![("w".to_string(), passed("-W", PKG, DESIGN)), ("m".to_string(), passed("-M", PKG, DESIGN))];
    for plat in ["windows", "macos"] {
        let o = compare_with(&probes, &sums, &base(), pinned(PKG, DESIGN));
        assert_eq!(writeback_gate(&o, plat), Ok(vec![]), "{plat}: {:#?}", o.problems);
    }
    let mut cases = 0;
    for (plat, suffix, idx) in [("windows", "-W", 0usize), ("macos", "-M", 1usize)] {
        for stem in WRITEBACK_GATE {
            let id = format!("{stem}{suffix}");
            let probe = probes.iter().find(|p| p.id == id).unwrap();
            let gap = probe.minimal.iter().find(|f| !["探针 ID", "实验 ID", "包摘要", "设计摘要", "系统及架构", "证据等级", "结论", "语料 ID"].contains(&f.as_str())).unwrap().clone();
            let edits: Vec<(&str, Vec<(&str, &str)>)> = vec![
                ("未测", vec![("证据等级", "未测"), ("结论", "待测")]),
                ("模拟写成通过", vec![("证据等级", "模拟")]),
                ("失败", vec![("结论", "失败")]),
                ("环境阻塞", vec![("结论", "环境阻塞")]),
                ("不适用", vec![("结论", "不适用（合成：没有该应用）")]),
                ("平台限定缺证据", vec![("证据等级", "平台限定"), ("已知限制", "合成：仅某版本"), (gap.as_str(), "未测")]),
                ("在 Linux 上观察", vec![("系统及架构", "Linux x86_64（云端）")]),
                ("模拟见证", vec![("真实目标见证", "合成宿主回放")]),
                ("旧包", vec![("包摘要", OLD_PKG)]),
                ("别的设计", vec![("设计摘要", "4444444444444444444444444444444444444444444444444444444444444444")]),
                ("实验号不符", vec![("实验 ID", "E99")]),
                ("未脱敏", vec![("复现步骤", r"打开 C:\Users\someone\a.txt")]),
            ];
            for (what, set_cells) in edits {
                let mut reports = base();
                for (k, v) in &set_cells { set(&mut reports[idx].1, &id, k, v); }
                let o = compare_with(&probes, &sums, &reports, pinned(PKG, DESIGN));
                assert!(writeback_gate(&o, plat).is_err(), "{id} {what}: 门槛误开 {:#?}", o.problems);
                cases += 1;
            }
            // The row is missing altogether.
            let mut reports = base();
            reports[idx].1.retain(|r| r["探针 ID"] != id);
            let o = compare_with(&probes, &sums, &reports, pinned(PKG, DESIGN));
            assert!(writeback_gate(&o, plat).is_err(), "{id} 缺行: 门槛误开");
            // The same row twice.
            let mut reports = base();
            let dup = reports[idx].1.iter().find(|r| r["探针 ID"] == id).unwrap().clone();
            reports[idx].1.push(dup);
            let o = compare_with(&probes, &sums, &reports, pinned(PKG, DESIGN));
            assert!(writeback_gate(&o, plat).is_err(), "{id} 重复: 门槛误开");
            cases += 2;
        }
    }
    assert_eq!(cases, 2 * WRITEBACK_GATE.len() * 14);
}
