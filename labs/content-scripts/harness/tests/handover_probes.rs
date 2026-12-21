//! P13-03: the dual-platform probe templates for E01–E06 and E11 (`harness/handover/probes/`).
//!
//! The templates are hand-written, so this test keeps them honest instead of generating them:
//! every experiment and every one of the seven categories has a probe on both platforms, each
//! probe names exactly one category (selection, screenshot attribution, panel focus, conditional
//! write-back, crash recovery, effective permission and release channel are never mixed in one
//! row), no required field is empty, every referenced checklist or E04 cell exists in the
//! generated probe package, every synthetic input exists with the recorded digest, and every
//! evidence field a probe asks for is defined in EVIDENCE-TEMPLATE.md.
use cs_contract::sha256_hex;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

fn lab() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..") }
fn read(rel: &str) -> String { std::fs::read_to_string(lab().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}")) }

const DIR: &str = "harness/handover/probes";
const EXPERIMENTS: [&str; 7] = ["E01", "E02", "E03", "E04", "E05", "E06", "E11"];
const CATEGORIES: [&str; 7] = ["选区", "截图归因", "面板焦点", "条件写回", "崩溃恢复", "有效权限", "发行渠道"];
const PLATFORMS: [(&str, &str); 2] = [("windows", "W"), ("macos", "M")];
const HEADER: [&str; 12] = ["id", "实验", "类别", "平台", "合成输入", "前置", "步骤", "预期", "失败分支", "最小证据", "关联已有项", "云端已有"];

struct Row(BTreeMap<&'static str, String>);
impl Row {
    fn get(&self, k: &str) -> &str { self.0.get(k).map(|s| s.as_str()).unwrap_or("") }
}

fn rows(problems: &mut Vec<String>) -> Vec<Row> {
    let text = read(&format!("{DIR}/probes.tsv"));
    let mut lines = text.lines();
    let head: Vec<&str> = lines.next().unwrap_or("").split('\t').collect();
    if head != HEADER {
        problems.push(format!("表头应为 {HEADER:?}，实为 {head:?}"));
        return Vec::new();
    }
    let mut out = Vec::new();
    for (n, l) in lines.enumerate() {
        if l.trim().is_empty() { continue; }
        let cells: Vec<&str> = l.split('\t').collect();
        if cells.len() != HEADER.len() {
            problems.push(format!("第 {} 行有 {} 列，应为 {}", n + 2, cells.len(), HEADER.len()));
            continue;
        }
        out.push(Row(HEADER.iter().copied().zip(cells.iter().map(|c| c.to_string())).collect()));
    }
    out
}

/// Ids of the generated probe package that a template may point at.
fn known_items() -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for f in ["harness/platform/probe/checklist.tsv", "harness/platform/probe/e04-four-cells.tsv"] {
        for l in read(f).lines().skip(1) {
            if let Some(id) = l.split('\t').next() { ids.insert(id.to_string()); }
        }
    }
    ids
}

/// Evidence field names defined in EVIDENCE-TEMPLATE.md as `- **NAME**：` lines.
fn evidence_fields() -> BTreeSet<String> {
    read(&format!("{DIR}/EVIDENCE-TEMPLATE.md"))
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- **"))
        .filter_map(|l| l.split("**").next())
        .map(|s| s.to_string())
        .collect()
}

/// `digest  name` lines of inputs/SHA256SUMS.
fn input_sums() -> BTreeMap<String, String> {
    read(&format!("{DIR}/inputs/SHA256SUMS"))
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(d, n)| (n.to_string(), d.to_string()))
        .collect()
}

fn check() -> Vec<String> {
    let mut p = Vec::new();
    let rows = rows(&mut p);
    if rows.is_empty() {
        p.push("probes.tsv 没有任何探针行".into());
        return p;
    }
    let known = known_items();
    let fields = evidence_fields();
    let sums = input_sums();
    let mut seen = BTreeSet::new();
    let mut cover_exp = BTreeSet::new();
    let mut cover_cat = BTreeSet::new();
    for r in &rows {
        let id = r.get("id");
        if !seen.insert(id.to_string()) { p.push(format!("{id}: id 重复")); }
        for k in HEADER {
            if r.get(k).trim().is_empty() { p.push(format!("{id}: 字段 {k} 为空")); }
        }
        let exp = r.get("实验");
        if !EXPERIMENTS.contains(&exp) { p.push(format!("{id}: 实验 {exp} 不在 E01–E06、E11 内")); }
        let cat = r.get("类别");
        if !CATEGORIES.contains(&cat) { p.push(format!("{id}: 类别必须是七类之一且只能一个，实为 {cat}")); }
        let plat = r.get("平台");
        match PLATFORMS.iter().find(|(n, _)| *n == plat) {
            None => p.push(format!("{id}: 平台 {plat} 不是 windows 或 macos")),
            Some((_, suffix)) => {
                if !id.ends_with(&format!("-{suffix}")) { p.push(format!("{id}: id 后缀与平台 {plat} 不符")); }
                if !id.starts_with(&format!("{exp}-")) { p.push(format!("{id}: id 应以实验编号 {exp} 开头")); }
            }
        }
        cover_exp.insert((exp.to_string(), plat.to_string()));
        cover_cat.insert((cat.to_string(), plat.to_string()));
        for item in r.get("关联已有项").split(',').map(str::trim).filter(|s| !s.is_empty() && *s != "无") {
            if !known.contains(item) { p.push(format!("{id}: 关联已有项 {item} 不在 checklist 或 E04 四格中")); }
        }
        for input in r.get("合成输入").split(',').map(str::trim).filter(|s| !s.is_empty() && *s != "无") {
            match sums.get(input) {
                None => p.push(format!("{id}: 合成输入 {input} 未登记在 inputs/SHA256SUMS")),
                Some(want) => match std::fs::read(lab().join(DIR).join("inputs").join(input)) {
                    Err(e) => p.push(format!("{id}: 合成输入 {input} 读不到：{e}")),
                    Ok(b) if &sha256_hex(&b) != want => p.push(format!("{id}: 合成输入 {input} 摘要不符")),
                    Ok(_) => {}
                },
            }
        }
        for f in r.get("最小证据").split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if !fields.contains(f) { p.push(format!("{id}: 最小证据字段 {f} 未在 EVIDENCE-TEMPLATE.md 定义")); }
        }
        // A single probe must not claim a cloud pass: the cloud column can only describe
        // what was simulated, and the status of a platform item is decided on the device.
        if r.get("云端已有").contains("通过") && !r.get("云端已有").contains("不代表") {
            p.push(format!("{id}: 云端已有不得写成通过"));
        }
    }
    for e in EXPERIMENTS {
        for (plat, _) in PLATFORMS {
            if !cover_exp.contains(&(e.to_string(), plat.to_string())) { p.push(format!("缺少 {e} 在 {plat} 的探针")); }
        }
    }
    for c in CATEGORIES {
        for (plat, _) in PLATFORMS {
            if !cover_cat.contains(&(c.to_string(), plat.to_string())) { p.push(format!("缺少类别 {c} 在 {plat} 的探针")); }
        }
    }
    // Both platforms get the same probe set: each Windows probe has its macOS twin.
    let stems = |s: &str| rows.iter().filter(|r| r.get("id").ends_with(s)).map(|r| r.get("id").trim_end_matches(s).to_string()).collect::<BTreeSet<_>>();
    let (w, m) = (stems("-W"), stems("-M"));
    for only in w.symmetric_difference(&m) { p.push(format!("{only}: 只有一端有探针")); }
    for f in ["探针 ID", "实验 ID", "包摘要", "系统及架构", "证据等级", "结论"] {
        if !fields.contains(f) { p.push(format!("EVIDENCE-TEMPLATE.md 缺少必备字段 {f}")); }
    }
    p
}

#[test]
fn probe_templates_cover_every_experiment_category_and_platform() {
    let p = check();
    assert!(p.is_empty(), "探针模板问题 {} 处：\n{}", p.len(), p.join("\n"));
}
