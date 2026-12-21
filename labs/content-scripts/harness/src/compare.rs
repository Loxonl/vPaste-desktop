//! P13-04: compare the Windows and macOS evidence reports for the probe templates in
//! `harness/handover/probes/`.
//!
//! Inputs are synthetic or redacted only: the reports follow `EVIDENCE-TEMPLATE.md` (one TSV row
//! per probe, header = the template's fields in order), corpus ids must name files of
//! `probes/inputs/` with their recorded digest, and cells that look like a home directory or an
//! email address are refused as not redacted.
//!
//! Each probe and platform is put in exactly one class, so that a cloud simulation or a missing
//! row can never be read as a pass:
//! 未测 (no row, or nothing run), 模拟 (only simulated), 失败, 环境阻塞, 不适用,
//! 平台限定 (passed within a stated scope) and 真实通过 (passed on the real platform with every
//! minimal-evidence field filled). Problems (missing probes, version mismatch, invalid values,
//! a simulation written as a pass, incomplete evidence, unknown corpus) are listed separately and
//! make the exit status non-zero.
//!
//! P28-04: a report also names the design it was tested against (设计摘要, see
//! [`design_digest`]); mixed designs are a problem, a report in the P14 format (no design
//! column) is refused, a pass is checked for the platform it claims and for a simulation
//! written as a real observation, a scoped pass needs the same minimal evidence as a real one,
//! and the write-back gate stays closed unless the package and the design were pinned, so that
//! results gathered for an older candidate cannot sign a newer one.
use std::collections::{BTreeMap, BTreeSet};

/// Report columns, in the order of EVIDENCE-TEMPLATE.md.
pub const FIELDS: [&str; 22] = [
    "探针 ID", "实验 ID", "包摘要", "设计摘要", "系统及架构", "后端", "构建与签名", "目标应用版本", "授权初态", "语料 ID", "重复数",
    "阶段耗时", "副作用计数", "资源差值", "真实目标见证", "窗口变化", "回退", "首个分歧", "证据等级", "复现步骤", "已知限制",
    "结论",
];
pub const VERDICTS: [&str; 5] = ["通过", "失败", "待测", "环境阻塞", "不适用"];
pub const LEVELS: [&str; 4] = ["真实", "平台限定", "模拟", "未测"];
pub const PLATFORMS: [(&str, &str); 2] = [("windows", "-W"), ("macos", "-M")];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe { pub id: String, pub experiment: String, pub platform: String, pub inputs: BTreeSet<String>, pub minimal: Vec<String> }

pub type Row = BTreeMap<String, String>;

#[derive(Debug, Default)]
pub struct Outcome {
    /// (probe stem, platform) -> class
    pub classes: BTreeMap<(String, String), &'static str>,
    pub problems: Vec<String>,
    /// P28-04: whether the comparison was told which package and which design to expect.
    pub pinned_package: bool,
    pub pinned_design: bool,
}

/// What the reports must describe (P28-04). Both are full SHA-256 values.
#[derive(Clone, Copy, Debug, Default)]
pub struct Expect<'a> {
    pub package: Option<&'a str>,
    pub design: Option<&'a str>,
}

fn is_sha256(v: &str) -> bool { v.len() == 64 && v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }

/// P28-04: one digest for a design folder: the SHA-256 of the lines `SHA-256  name` of its
/// `*.md` files (not recursive), sorted by name as bytes. Both platforms and the cloud compute
/// the same value from the same 21 files, whatever the folder is called.
pub fn design_digest(dir: &std::path::Path) -> Result<(String, usize), String> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".md") && e.file_type().map_err(|e| e.to_string())?.is_file() { files.push(name); }
    }
    if files.is_empty() { return Err(format!("{}: 没有 .md 设计文件", dir.display())); }
    files.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
    let mut list = String::new();
    for f in &files {
        let b = std::fs::read(dir.join(f)).map_err(|e| format!("{f}: {e}"))?;
        list.push_str(&format!("{}  {f}\n", cs_contract::sha256_hex(&b)));
    }
    Ok((cs_contract::sha256_hex(list.as_bytes()), files.len()))
}

/// The platform a `系统及架构` cell names, if exactly one.
fn named_platform(v: &str) -> Option<&'static str> {
    let low = v.to_lowercase();
    let w = low.contains("windows");
    let m = low.contains("macos") || low.contains("mac os") || low.contains("os x");
    let other = ["linux", "wsl", "ubuntu", "debian", "云端", "容器"].iter().any(|x| low.contains(x));
    match (w, m, other) { (true, false, false) => Some("windows"), (false, true, false) => Some("macos"), _ => None }
}

/// Words that mean a cell describes a simulation, not an observation on the device.
const SIMULATED: [&str; 12] = ["模拟", "合成宿主", "假平台", "替身", "回放", "云端", "jsdom", "linux", "mock", "fake", "simulat", "replay"];

fn cells(line: &str) -> Vec<String> { line.split('\t').map(|c| c.trim().to_string()).collect() }

/// Parse `probes.tsv` (header row first).
pub fn probes(text: &str) -> Result<Vec<Probe>, String> {
    let mut lines = text.lines();
    let head = cells(lines.next().ok_or("probes.tsv 为空")?);
    let col = |n: &str| head.iter().position(|h| h == n).ok_or(format!("probes.tsv 缺少列 {n}"));
    let (i, e, p, inp, m) = (col("id")?, col("实验")?, col("平台")?, col("合成输入")?, col("最小证据")?);
    let mut out = Vec::new();
    for l in lines.filter(|l| !l.trim().is_empty()) {
        let c = cells(l);
        if c.len() != head.len() { return Err(format!("probes.tsv 行列数不符：{l}")); }
        let list = |s: &str| s.split(',').map(str::trim).filter(|x| !x.is_empty() && *x != "无").map(String::from).collect::<Vec<_>>();
        out.push(Probe { id: c[i].clone(), experiment: c[e].clone(), platform: c[p].clone(), inputs: list(&c[inp]).into_iter().collect(), minimal: list(&c[m]) });
    }
    Ok(out)
}

/// Parse `digest  name` lines.
pub fn sums(text: &str) -> BTreeMap<String, String> {
    text.lines().filter_map(|l| l.split_once("  ")).map(|(d, n)| (n.trim().to_string(), d.trim().to_string())).collect()
}

/// Parse one evidence report; the header must be exactly FIELDS.
pub fn report(name: &str, text: &str) -> Result<Vec<Row>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    let head = cells(lines.next().ok_or(format!("{name}: 空文件"))?);
    if head != FIELDS {
        let old: Vec<&str> = FIELDS.iter().copied().filter(|f| *f != "设计摘要").collect();
        if head == old {
            return Err(format!("{name}: 这是 P14 及更早格式的报告（没有设计摘要列）；旧结果不能签署新候选，请按当前 EVIDENCE-TEMPLATE.md 重新填写"));
        }
        return Err(format!("{name}: 表头必须与 EVIDENCE-TEMPLATE.md 的字段顺序一致"));
    }
    let mut out = Vec::new();
    for (n, l) in lines.enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let c = cells(l);
        if c.len() != FIELDS.len() { return Err(format!("{name}: 第 {} 行有 {} 列，应为 {}", n + 2, c.len(), FIELDS.len())); }
        out.push(FIELDS.iter().map(|f| f.to_string()).zip(c).collect());
    }
    Ok(out)
}

fn blank(v: &str) -> bool { v.is_empty() || v == "未测" || v == "-" }

/// Cells that look like they carry identifying material rather than a redacted summary.
fn unredacted(v: &str) -> Option<&'static str> {
    let low = v.to_ascii_lowercase();
    if low.contains(":\\users\\") || low.contains("/users/") || low.contains("/home/") { return Some("用户目录路径"); }
    if v.split(|c: char| c.is_whitespace() || c == ',' || c == '，' || c == '；').any(|w| {
        let w = w.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '@' && c != '.');
        match w.split_once('@') { Some((a, b)) => !a.is_empty() && b.contains('.') && !b.starts_with('.'), None => false }
    }) {
        return Some("邮件地址");
    }
    None
}

fn stem(id: &str) -> &str { id.trim_end_matches("-W").trim_end_matches("-M") }

/// Classify every probe on both platforms and list the problems.
/// `expect_package`: the package digest both sides must report, when known.
pub fn compare(probes: &[Probe], sums: &BTreeMap<String, String>, reports: &[(String, Vec<Row>)], expect_package: Option<&str>) -> Outcome {
    compare_with(probes, sums, reports, Expect { package: expect_package, design: None })
}

/// [`compare`] with both the package and the design pinned (P28-04).
pub fn compare_with(probes: &[Probe], sums: &BTreeMap<String, String>, reports: &[(String, Vec<Row>)], expect: Expect) -> Outcome {
    let expect_package = expect.package;
    let mut o = Outcome { pinned_package: expect.package.is_some(), pinned_design: expect.design.is_some(), ..Outcome::default() };
    for (what, v) in [("期望包摘要", expect.package), ("期望设计摘要", expect.design)] {
        if let Some(v) = v { if !is_sha256(v) { o.problems.push(format!("{what} {v} 不是完整的 SHA-256（64 位小写十六进制）")); } }
    }
    let mut design: BTreeMap<String, BTreeSet<String>> = BTreeMap::new(); // digest -> reports
    let by_id: BTreeMap<&str, &Probe> = probes.iter().map(|p| (p.id.as_str(), p)).collect();
    let mut seen: BTreeMap<String, String> = BTreeMap::new(); // probe id -> report name
    let mut package: BTreeMap<String, BTreeSet<String>> = BTreeMap::new(); // digest -> reports
    for (name, rows) in reports {
        let mut sides = BTreeSet::new();
        for r in rows {
            let id = r["探针 ID"].as_str();
            let who = format!("{name} {id}");
            let Some(p) = by_id.get(id) else {
                o.problems.push(format!("{who}: 未知探针"));
                continue;
            };
            sides.insert(p.platform.clone());
            if let Some(prev) = seen.insert(id.to_string(), name.clone()) {
                o.problems.push(format!("{who}: 重复（已在 {prev} 出现）"));
                continue;
            }
            if r["实验 ID"] != p.experiment { o.problems.push(format!("{who}: 实验 ID {} 与探针的 {} 不符", r["实验 ID"], p.experiment)); }
            package.entry(r["包摘要"].clone()).or_default().insert(name.clone());
            design.entry(r["设计摘要"].clone()).or_default().insert(name.clone());
            for (f, v) in r {
                if let Some(what) = unredacted(v) { o.problems.push(format!("{who}: 字段 {f} 含{what}，未脱敏")); }
            }
            for c in r["语料 ID"].split(',').map(str::trim).filter(|c| !c.is_empty() && *c != "无" && *c != "未测") {
                match c.split_once('=') {
                    None => o.problems.push(format!("{who}: 语料 ID {c} 应写成 文件名=SHA-256")),
                    Some((file, digest)) => match sums.get(file.trim()) {
                        None => o.problems.push(format!("{who}: 语料 {file} 不是登记的合成输入")),
                        Some(want) if want != digest.trim() => o.problems.push(format!("{who}: 语料 {file} 摘要与 SHA256SUMS 不符")),
                        Some(_) if !p.inputs.contains(file.trim()) => o.problems.push(format!("{who}: 语料 {file} 不在该探针声明的合成输入中")),
                        Some(_) => {}
                    },
                }
            }
            let (verdict, level) = (r["结论"].as_str(), r["证据等级"].as_str());
            let verdict_ok = VERDICTS.contains(&verdict) || verdict.starts_with("不适用");
            if !verdict_ok { o.problems.push(format!("{who}: 结论 {verdict} 不是五种之一")); }
            if !LEVELS.contains(&level) { o.problems.push(format!("{who}: 证据等级 {level} 不是 真实/平台限定/模拟/未测")); }
            // P28-04: a pass must have been observed on the platform it is for, and cells that
            // describe a simulation cannot back a real or scoped pass.
            let claims_pass = verdict == "通过" && (level == "真实" || level == "平台限定");
            if claims_pass {
                match named_platform(&r["系统及架构"]) {
                    Some(pl) if pl == p.platform => {}
                    _ => o.problems.push(format!("{who}: 系统及架构“{}”不是 {} 实机，不能写成{level}通过", r["系统及架构"], p.platform)),
                }
                for f in ["后端", "真实目标见证"] {
                    let low = r[f].to_lowercase();
                    if let Some(w) = SIMULATED.iter().find(|w| low.contains(*w)) {
                        o.problems.push(format!("{who}: 字段 {f} 含“{w}”，模拟或云端结果不能写成{level}通过"));
                    }
                }
            }
            let class: &'static str = match (verdict, level) {
                ("通过", "模拟") | ("通过", "未测") => {
                    o.problems.push(format!("{who}: 证据等级为{level}，结论不能写通过"));
                    if level == "模拟" { "模拟" } else { "未测" }
                }
                ("通过", "平台限定") => {
                    let missing: Vec<&str> = p.minimal.iter().map(String::as_str).filter(|f| r.get(*f).map_or(true, |v| blank(v))).collect();
                    if blank(&r["已知限制"]) { o.problems.push(format!("{who}: 平台限定通过须在已知限制写明适用范围")); }
                    if missing.is_empty() {
                        "平台限定"
                    } else {
                        o.problems.push(format!("{who}: 写成平台限定通过但最小证据缺 {}", missing.join("、")));
                        "未测"
                    }
                }
                ("通过", "真实") => {
                    let missing: Vec<&str> = p.minimal.iter().map(String::as_str).filter(|f| r.get(*f).map_or(true, |v| blank(v))).collect();
                    if missing.is_empty() {
                        "真实通过"
                    } else {
                        o.problems.push(format!("{who}: 写成真实通过但最小证据缺 {}", missing.join("、")));
                        "未测"
                    }
                }
                ("失败", _) => "失败",
                ("环境阻塞", _) => "环境阻塞",
                (v, _) if v.starts_with("不适用") => {
                    if v == "不适用" && blank(&r["已知限制"]) { o.problems.push(format!("{who}: 不适用须给出理由")); }
                    "不适用"
                }
                (_, "模拟") => "模拟",
                _ => "未测",
            };
            o.classes.insert((stem(id).to_string(), p.platform.clone()), class);
        }
        if sides.len() > 1 { o.problems.push(format!("{name}: 一份报告混有两端的探针")); }
    }
    if package.len() > 1 {
        let list: Vec<String> = package.iter().map(|(d, n)| format!("{} ← {}", if d.is_empty() { "（空）" } else { d }, n.iter().cloned().collect::<Vec<_>>().join("、"))).collect();
        o.problems.push(format!("版本错配：包摘要不一致：{}", list.join("；")));
    }
    if let Some(want) = expect_package {
        for (d, n) in &package {
            if d != want { o.problems.push(format!("版本错配：{} 的包摘要不是期望的 {want}", n.iter().cloned().collect::<Vec<_>>().join("、"))); }
        }
    }
    if design.len() > 1 {
        let list: Vec<String> = design.iter().map(|(d, n)| format!("{} ← {}", if d.is_empty() { "（空）" } else { d }, n.iter().cloned().collect::<Vec<_>>().join("、"))).collect();
        o.problems.push(format!("设计版本混用：设计摘要不一致：{}", list.join("；")));
    }
    if let Some(want) = expect.design {
        for (d, n) in &design {
            if d != want { o.problems.push(format!("设计版本不符：{} 的设计摘要不是期望的 {want}", n.iter().cloned().collect::<Vec<_>>().join("、"))); }
        }
    }
    for p in probes {
        let key = (stem(&p.id).to_string(), p.platform.clone());
        if !o.classes.contains_key(&key) && !seen.contains_key(&p.id) {
            if reports.iter().any(|(_, rows)| rows.iter().any(|r| by_id.get(r["探针 ID"].as_str()).map_or(false, |q| q.platform == p.platform))) {
                o.problems.push(format!("缺项：{} 没有交回", p.id));
            }
            o.classes.insert(key, "未测");
        }
    }
    o
}

/// The side-by-side table: probe stem, one class per platform, and a note when the two disagree.
pub fn table(o: &Outcome) -> String {
    let mut out = String::from("探针\twindows\tmacos\t说明\n");
    let stems: BTreeSet<&String> = o.classes.keys().map(|(s, _)| s).collect();
    for s in stems {
        let get = |p: &str| *o.classes.get(&(s.clone(), p.to_string())).unwrap_or(&"未测");
        let (w, m) = (get("windows"), get("macos"));
        let pass = |c: &str| c == "真实通过" || c == "平台限定";
        let note = if (pass(w) && m == "失败") || (pass(m) && w == "失败") { "两端不一致" } else { "" };
        out.push_str(&format!("{s}\t{w}\t{m}\t{note}\n"));
    }
    out
}

/// The probes that must have passed on a platform before real selection write-back
/// (selection → local.trim → conditional write-back) may be tried there: real selection reading
/// and its negatives (E01), every E04 cell of both write paths (G-14-1, G-24-1), and the executor's
/// effective permission and teardown (E06). Scoped passes count only within their stated scope.
/// P28-05 adds the target-platform checks of the P15–P26 fixes: unique run ids in one library,
/// no delegation when the intent was not written, restart reconciliation, and the executor's
/// limits after many runs.
pub const WRITEBACK_GATE: [&str; 10] = [
    "E01-SEL-TEXT", "E01-SEL-NEG", "E04-COPY", "E04-REPLACE", "E05-RUNID", "E05-INTENT-FAIL", "E05-RESTART-RECON", "E06-PERM-EFFECTIVE", "E06-REAP", "E06-LIMITS",
];

/// `Ok(scoped)` when the write-back gate is open on `platform` (with the probes that passed only
/// within a stated scope), `Err(reasons)` otherwise. Any problem in the compared reports keeps
/// the gate closed, since a missing item or a version mismatch means the evidence does not
/// describe one package.
pub fn writeback_gate(o: &Outcome, platform: &str) -> Result<Vec<String>, Vec<String>> {
    let mut why = Vec::new();
    let mut scoped = Vec::new();
    if !PLATFORMS.iter().any(|(p, _)| *p == platform) { return Err(vec![format!("未知平台 {platform}")]); }
    if !o.problems.is_empty() { why.push(format!("比对仍有 {} 个问题，先解决", o.problems.len())); }
    if !o.pinned_package { why.push("没有指定期望包摘要（--expect）：别的候选的结果不能签署本候选".into()); }
    if !o.pinned_design { why.push("没有指定期望设计摘要（--design）：别的设计版本的结果不能签署本候选".into()); }
    for s in WRITEBACK_GATE {
        match o.classes.get(&(s.to_string(), platform.to_string())).copied().unwrap_or("未测") {
            "真实通过" => {}
            "平台限定" => scoped.push(s.to_string()),
            c => why.push(format!("{s} 在 {platform} 为{c}")),
        }
    }
    if why.is_empty() { Ok(scoped) } else { Err(why) }
}
