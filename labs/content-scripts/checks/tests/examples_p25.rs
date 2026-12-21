//! P25-01: one source per example. Every published example (07-sdk K5, the AI generation spec,
//! the short guide) is the single source for its id and version. Every other copy in the lab
//! (example packages, UI preview and fixtures, wire vectors, platform probe frames, the
//! simulated AI replies) is found by scanning, imported by the real importer, and compared by
//! the importer's canonical digest, so key order, BOM or CRLF do not count as drift but any
//! change to what runs does. A copy that differs on purpose must be listed in VARIANTS with its
//! reason; an unlisted difference fails. Writes p25-examples.tsv to CS_P25_OUT.
use cs_checks::author::check_text;
use cs_contract::json::{parse, Json, ParseOptions};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const HEADER: &str = "// @vpaste-script 1\n";
/// Files whose copies differ from the published example on purpose (each one a test input).
const VARIANTS: &[(&str, &str)] = &[
    ("ui/test/fixtures/import.json", "导入测试：逐项改动示例以触发拒绝、提示或升级比较"),
    ("ui/test/fixtures/lifecycle.json", "生命周期测试：升级前后的不同版本"),
    ("ui/test/fixtures/paths.json", "路径测试：作者修订前后与故障变体"),
    ("ui/preview/scenarios.js", "预览场景：在示例上做的演示改动"),
];

fn lab() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("..") }
fn design() -> PathBuf { PathBuf::from(std::env::var("CS_DESIGN_DIR").expect("CS_DESIGN_DIR (see RERUN.md)")) }

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let n = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() { if !["target", "node_modules", ".git"].contains(&n.as_str()) { files(&p, out); } }
        else if !n.ends_with(".rs") { out.push(p); }
    }
}

fn walk(v: &Json, out: &mut Vec<String>) {
    match v {
        Json::Str(s) => {
            if s.starts_with(HEADER) { out.push(s.clone()); }
            else if s.trim_start().starts_with('{') || s.trim_start().starts_with('[') { if let Ok(x) = parse(s.trim(), &ParseOptions::WIRE) { walk(&x, out); } }
        }
        Json::Arr(a) => for x in a { walk(x, out) },
        Json::Obj(o) => for (_, x) in o { walk(x, out) },
        _ => {}
    }
}

/// Every package text in a file: whole .vps/.txt files, Markdown fences, JSON values (whole
/// file, per line, per tab field, recursively through strings that hold JSON) and quoted
/// string literals in scripts.
fn texts(p: &Path, t: &str) -> Vec<String> {
    let mut out = vec![];
    let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    if ext == "vps" || ext == "txt" { if t.trim_start_matches('\u{feff}').starts_with("// @vpaste-script 1") { out.push(t.to_string()); } return out; }
    let mut rest = t;
    while let Some(a) = rest.find("```") {
        let after = &rest[a + 3..];
        let Some(nl) = after.find('\n') else { break };
        let body = &after[nl + 1..];
        let Some(end) = body.find("```") else { break };
        if body[..end].starts_with(HEADER) { out.push(body[..end].to_string()); }
        rest = &body[end + 3..];
    }
    if let Ok(v) = parse(t.trim(), &ParseOptions::WIRE) { walk(&v, &mut out); }
    for line in t.lines() { for f in line.split('\t') { let f = f.trim(); if f.starts_with('{') || f.starts_with('[') { if let Ok(v) = parse(f, &ParseOptions::WIRE) { walk(&v, &mut out); } } } }
    let pat = "\"// @vpaste-script 1\\n";
    let mut i = 0;
    while let Some(a) = t[i..].find(pat) {
        let s = i + a;
        let b = t.as_bytes();
        let mut k = s + 1;
        while k < b.len() && b[k] != b'"' && b[k] != b'\n' { if b[k] == b'\\' { k += 1; } k += 1; }
        if k < b.len() && b[k] == b'"' { if let Ok(Json::Str(x)) = parse(&t[s..=k], &ParseOptions::WIRE) { out.push(x); } }
        i = s + 1;
    }
    out.sort();
    out.dedup();
    out
}

struct Copy { file: String, id: String, version: String, digest: String }

fn scan(root: &Path, label: &str) -> (Vec<Copy>, Vec<String>) {
    let mut fs = vec![];
    files(root, &mut fs);
    fs.sort();
    let (mut copies, mut refused) = (vec![], vec![]);
    for p in fs {
        let Ok(t) = std::fs::read_to_string(&p) else { continue };
        if !t.contains("@vpaste-script 1") { continue; }
        let rel = format!("{label}{}", p.strip_prefix(root).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"));
        for x in texts(&p, &t) {
            let r = check_text(&x);
            match (&r.digest, &r.manifest) {
                (Some(d), Some(m)) => copies.push(Copy {
                    file: rel.clone(),
                    id: m.get("id").and_then(Json::as_str).unwrap_or("?").into(),
                    version: m.get("version").and_then(Json::as_str).unwrap_or("?").into(),
                    digest: d.clone(),
                }),
                _ => refused.push(rel.clone()),
            }
        }
    }
    (copies, refused)
}

#[test]
fn p25_every_copy_of_a_published_example_matches_its_single_source() {
    let (pubs, refused_pub) = scan(&design(), "design/");
    assert!(refused_pub.is_empty(), "a published example the importer refuses: {refused_pub:?}");
    // The single source: one digest per (id, version) across the published documents.
    let mut source: BTreeMap<(String, String), (String, Vec<String>)> = BTreeMap::new();
    for c in &pubs {
        let e = source.entry((c.id.clone(), c.version.clone())).or_insert((c.digest.clone(), vec![]));
        assert_eq!(e.0, c.digest, "published example {} {} differs between documents ({} vs {:?})", c.id, c.version, c.file, e.1);
        if !e.1.contains(&c.file) { e.1.push(c.file.clone()); }
    }
    let ids: Vec<&str> = source.keys().map(|(i, _)| i.as_str()).collect();
    assert_eq!(ids, ["example.crop", "example.mail", "example.pdf", "example.translate", "local.compare", "local.split-items", "local.trim"], "the published examples (the six K5 samples and the short guide's example)");
    let (copies, _) = scan(&lab(), "lab/");
    let mut rows = vec!["示例\t版本\t唯一来源\t副本位置\t结论".to_string()];
    let mut drift = vec![];
    for ((id, v), (d, src)) in &source {
        let mut same: Vec<&str> = vec![];
        let mut diff: Vec<&str> = vec![];
        for c in copies.iter().filter(|c| &c.id == id && &c.version == v) {
            if &c.digest == d { if !same.contains(&c.file.as_str()) { same.push(&c.file); } }
            else if VARIANTS.iter().any(|(f, _)| c.file == format!("lab/{f}")) { if !diff.contains(&c.file.as_str()) { diff.push(&c.file); } }
            else { drift.push(format!("{id} {v} in {}", c.file)); }
        }
        rows.push(format!("{id}\t{v}\t{}\t{}\t{}", src.join(" "), if same.is_empty() { "-".into() } else { same.join(" ") },
            if diff.is_empty() { "一致".to_string() } else { format!("一致；另有有意变体：{}", diff.join(" ")) }));
    }
    let txt = rows.join("\n") + "\n";
    println!("{txt}");
    if let Ok(o) = std::env::var("CS_P25_OUT") { std::fs::write(Path::new(&o).join("p25-examples.tsv"), &txt).unwrap(); }
    assert!(drift.is_empty(), "examples drifted from their single source: {drift:?}");
}

/// The scanner itself: a changed copy outside the variant list is caught, a reformatted one
/// (manifest keys reordered, CRLF, BOM) is not.
#[test]
fn p25_drift_scanner_controls() {
    let (pubs, _) = scan(&design(), "design/");
    let trim = pubs.iter().find(|c| c.id == "local.trim").unwrap();
    let k5 = cs_fixtures::k5_samples(&cs_fixtures::design_dir()).into_iter().find(|s| s.contains("\"id\":\"local.trim\"")).unwrap();
    let crlf = format!("\u{feff}{}", k5.replace('\n', "\r\n"));
    assert_eq!(check_text(&crlf).digest.as_deref(), Some(trim.digest.as_str()), "BOM and CRLF are not drift");
    let changed = k5.replacen("trim()", "trimStart()", 1);
    assert_ne!(changed, k5);
    assert_ne!(check_text(&changed).digest.as_deref(), Some(trim.digest.as_str()), "a body change is drift");
    let p = std::env::temp_dir().join(format!("cs-p25-{}.json", std::process::id()));
    std::fs::write(&p, encode_list(&[&changed])).unwrap();
    let t = std::fs::read_to_string(&p).unwrap();
    let got = texts(&p, &t);
    let _ = std::fs::remove_file(&p);
    assert_eq!(got, vec![changed.clone()], "found inside JSON");
}
fn encode_list(xs: &[&str]) -> String { cs_contract::json::encode_jcs(&Json::Arr(xs.iter().map(|x| Json::str(*x)).collect())) }
