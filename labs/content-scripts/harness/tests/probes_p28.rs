//! P28-03 / P28-05: a second, independent reading of the 36 dual-platform probes in
//! `harness/handover/probes/probes.tsv` (28 from P13 plus 8 from P28-05).
//!
//! `handover_probes.rs` checks coverage and references; this file checks what an engineer
//! follows on the device: steps numbered without gaps, “同上” only after a probe of the same
//! experiment and platform, failure branches that end in one of the five verdicts and never
//! in a pass, the identity fields every report needs, Windows and macOS twins that differ only
//! in platform wording, the S/U/X/A/M letters left undefined (待核) instead of guessed, every
//! write-back gate probe present on both sides, and the P28-05 probes for the P15–P26 fixes.
use cs_harness::compare::{probes, WRITEBACK_GATE};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn read(rel: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn table() -> Vec<BTreeMap<String, String>> {
    let text = read("harness/handover/probes/probes.tsv");
    let mut lines = text.lines();
    let head: Vec<String> = lines.next().unwrap().split('\t').map(String::from).collect();
    lines.filter(|l| !l.trim().is_empty()).map(|l| head.iter().cloned().zip(l.split('\t').map(String::from)).collect()).collect()
}

const CIRCLED: &str = "①②③④⑤⑥⑦⑧⑨⑩";
const IDENTITY: [&str; 7] = ["探针 ID", "实验 ID", "包摘要", "设计摘要", "系统及架构", "证据等级", "结论"];

fn steps(s: &str) -> Vec<char> { s.chars().filter(|c| CIRCLED.contains(*c)).collect() }

/// Every “通过” in a failure branch is negated (不能写成…通过, 不得推断为通过). A bare “不”
/// nearby is not enough: “读不到：记为通过” is a pass by mistake.
fn unnegated_pass(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    (0..chars.len().saturating_sub(1)).any(|i| {
        chars[i] == '通' && chars[i + 1] == '过' && {
            let before: String = chars[i.saturating_sub(8)..i].iter().collect();
            !["不能", "不得", "不可", "不算", "不会", "别"].iter().any(|n| before.contains(n))
        }
    })
}

fn check() -> Vec<String> {
    let rows = table();
    let mut p = Vec::new();
    let by_id: BTreeMap<&str, &BTreeMap<String, String>> = rows.iter().map(|r| (r["id"].as_str(), r)).collect();
    for (i, r) in rows.iter().enumerate() {
        let id = r["id"].as_str();
        let s = steps(&r["步骤"]);
        let want: Vec<char> = CIRCLED.chars().take(s.len()).collect();
        if s.len() < 2 || s != want { p.push(format!("{id}: 步骤编号应从①起连续，实为 {}", s.iter().collect::<String>())); }
        if r["前置"].contains("同上") {
            let ok = i > 0 && rows[i - 1]["实验"] == r["实验"] && rows[i - 1]["平台"] == r["平台"];
            if !ok { p.push(format!("{id}: 前置写“同上”，但上一行不是同一实验同一平台")); }
        }
        if !r["失败分支"].contains("失败") { p.push(format!("{id}: 失败分支没有写记为失败的情形")); }
        if unnegated_pass(&r["失败分支"]) { p.push(format!("{id}: 失败分支里出现未被否定的“通过”")); }
        let minimal: Vec<&str> = r["最小证据"].split(',').map(str::trim).collect();
        for f in IDENTITY {
            if !minimal.contains(&f) { p.push(format!("{id}: 最小证据缺身份字段 {f}")); }
        }
        for k in ["前置", "步骤"] {
            let t = &r[k];
            if t.contains("真实用户库") && !t.contains("不用真实用户库") { p.push(format!("{id}: {k} 指向真实用户库")); }
            if t.contains("填满") && !t.contains("不填满") { p.push(format!("{id}: {k} 要求填满磁盘")); }
        }
        for k in ["步骤", "预期", "失败分支", "最小证据"] {
            if r[k].contains("S/U/X/A/M") { p.push(format!("{id}: {k} 使用了含义未核实的 S/U/X/A/M 字母")); }
        }
        if let Some(stem) = id.strip_suffix("-W") {
            let Some(m) = by_id.get(format!("{stem}-M").as_str()) else { p.push(format!("{id}: 没有 macOS 对应探针")); continue };
            for k in ["实验", "类别", "合成输入", "最小证据", "云端已有"] {
                if r[k] != m[k] { p.push(format!("{stem}: 两端的 {k} 不同")); }
            }
            if r["关联已有项"].replace("-W", "-M") != m["关联已有项"] { p.push(format!("{stem}: 两端的关联已有项不对应")); }
            if steps(&r["步骤"]).len() != steps(&m["步骤"]).len() { p.push(format!("{stem}: 两端步骤数不同")); }
        }
    }
    let template = read("harness/handover/probes/EVIDENCE-TEMPLATE.md");
    if !(template.contains("S/U/X/A/M") && template.contains("不猜测")) {
        p.push("EVIDENCE-TEMPLATE.md 应保留 S/U/X/A/M 含义待核、不猜测的说明".into());
    }
    let parsed = probes(&read("harness/handover/probes/probes.tsv")).unwrap();
    for s in WRITEBACK_GATE {
        for suffix in ["-W", "-M"] {
            if !parsed.iter().any(|q| q.id == format!("{s}{suffix}")) { p.push(format!("写回门槛探针 {s}{suffix} 不存在")); }
        }
    }
    for s in ["E05-RUNID", "E05-INTENT-FAIL", "E05-RESTART-RECON", "E06-LIMITS"] {
        if !by_id.contains_key(format!("{s}-W").as_str()) { p.push(format!("P28-05 探针 {s} 缺失")); }
    }
    p
}

#[test]
fn every_probe_can_be_followed_and_cannot_conclude_a_pass_by_mistake() {
    let p = check();
    assert!(p.is_empty(), "探针问题 {} 处：\n{}", p.len(), p.join("\n"));
    assert_eq!(table().len(), 36);
}

#[test]
fn the_checks_catch_a_renumbered_step_and_a_bare_pass() {
    assert!(steps("①甲；③乙") != vec!['①', '②']);
    assert!(unnegated_pass("读不到：记为通过"));
    assert!(unnegated_pass("不一致时记为通过"));
    assert!(!unnegated_pass("读不到：记为失败，不能写成空选区通过"));
    assert!(!unnegated_pass("无法查看实际权限：写环境阻塞，不得推断为通过"));
}
