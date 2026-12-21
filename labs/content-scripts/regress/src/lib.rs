//! Work order 60 (checks/core): compare a fresh evidence run with the recorded baseline.
//!
//! Every evidence file becomes one row: its name, the sha256 of its bytes and a short state
//! (end, delivery, effects, counts, files for a run; the line itself for an errata or gate
//! table; revision and entry count for a catalog). Comparing rows reports missing and extra
//! files, changed states and files whose bytes changed under an unchanged state, so a
//! deliberately altered simulated result is always caught, and the state column says what
//! changed. Volatile files (timings, large-input runs) are left out by name.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_contract::sha256_hex;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Files that differ from run to run or are too large to keep, by name.
pub fn volatile(name: &str) -> bool {
    name == "13-e06-timing.json" || name.starts_with("26-large-")
}

/// Prefixes this check owns: Rust replay evidence (26/30–34), interface pages and key logs
/// (44, 52), catalog (50), errata (60), the interface journey (61), the selector flows (62),
/// the text examples (70), the high-permission tool runs (k6) and the engine-failure runs (q4).
/// The last three were written but not compared before review finding F-15.
pub const PREFIXES: &[&str] = &["26-", "30-", "31-", "32-", "33-", "34-", "44-", "50-", "52-", "60-", "61-", "62-", "70-", "k6-", "q4-", "f11c-", "f12-"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row { pub sha256: String, pub state: String }
pub type Snapshot = BTreeMap<String, Row>;

fn one_line(v: Option<&Json>) -> String { v.map(encode_jcs).unwrap_or_else(|| "-".into()) }

/// The short state of one evidence file.
pub fn state(name: &str, bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    if name.ends_with(".tsv") {
        let lines: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
        if lines.len() > 20 { return format!("{} 行", lines.len()); }
        return lines.join(" | ").replace('\t', " ");
    }
    if name.ends_with(".html") {
        let between = |a: &str, b: &str| text.split_once(a).and_then(|(_, r)| r.split_once(b)).map(|(x, _)| x.to_string()).unwrap_or_default();
        return format!("page={} title={}", between("data-scenario=\"", "\""), between("<title>", "</title>"));
    }
    if name.ends_with(".css") { return format!("css {} 行", text.lines().count()); }
    const OPTS: ParseOptions = ParseOptions { max_depth: 64, forbidden_keys: &[], check_forbidden_chars: false };
    let Ok(v) = parse(&text, &OPTS) else { return "unparsable".into() };
    if let Some(s) = v.get("summary") {
        return format!("end={} delivery={} effects={} counts={} files={}", one_line(s.get("end")), one_line(s.get("delivery")),
            one_line(s.get("effects")), one_line(s.get("counts")), one_line(s.get("files")));
    }
    if let Some(b) = v.get("signed") {
        let n = b.get("entries").and_then(Json::as_arr).map(|a| a.len()).unwrap_or(0);
        return format!("revision={} entries={n} signatures={}", one_line(b.get("revision")), v.get("signatures").and_then(Json::as_arr).map(|a| a.len()).unwrap_or(0));
    }
    "json".into()
}

/// Read every owned, non-volatile evidence file in `dir`.
pub fn snapshot(dir: &Path) -> std::io::Result<Snapshot> {
    let mut out = Snapshot::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !PREFIXES.iter().any(|p| name.starts_with(p)) || volatile(&name) || !e.file_type()?.is_file() { continue; }
        let bytes = fs::read(e.path())?;
        out.insert(name.clone(), Row { sha256: sha256_hex(&bytes), state: state(&name, &bytes) });
    }
    Ok(out)
}

pub fn to_tsv(s: &Snapshot) -> String {
    let mut t = String::from("file\tsha256\tstate\n");
    for (k, r) in s { t.push_str(&format!("{k}\t{}\t{}\n", r.sha256, r.state)); }
    t
}
pub fn from_tsv(text: &str) -> Snapshot {
    text.lines().skip(1).filter(|l| !l.is_empty()).filter_map(|l| {
        let mut p = l.splitn(3, '\t');
        Some((p.next()?.to_string(), Row { sha256: p.next()?.to_string(), state: p.next().unwrap_or("").to_string() }))
    }).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Diff {
    Missing(String),
    Extra(String),
    State { file: String, was: String, now: String },
    Bytes(String),
}
impl std::fmt::Display for Diff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Diff::Missing(n) => write!(f, "缺少\t{n}"),
            Diff::Extra(n) => write!(f, "多出\t{n}"),
            Diff::State { file, was, now } => write!(f, "状态变化\t{file}\t原：{was}\t现：{now}"),
            Diff::Bytes(n) => write!(f, "内容变化（状态相同）\t{n}"),
        }
    }
}

pub fn compare(base: &Snapshot, fresh: &Snapshot) -> Vec<Diff> {
    let mut d = Vec::new();
    for (k, b) in base {
        match fresh.get(k) {
            None => d.push(Diff::Missing(k.clone())),
            Some(f) if f.state != b.state => d.push(Diff::State { file: k.clone(), was: b.state.clone(), now: f.state.clone() }),
            Some(f) if f.sha256 != b.sha256 => d.push(Diff::Bytes(k.clone())),
            _ => {}
        }
    }
    for k in fresh.keys() { if !base.contains_key(k) { d.push(Diff::Extra(k.clone())); } }
    d
}

/// Counts per prefix, for the report.
pub fn counts(s: &Snapshot) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for k in s.keys() { *m.entry(k.split('-').next().unwrap_or("").to_string()).or_insert(0) += 1; }
    m
}

/// Totals from `cargo test` or `node --test` output: (passed, failed).
pub fn test_totals(log: &str) -> (u64, u64) {
    let (mut p, mut f) = (0, 0);
    for l in log.lines() {
        if let Some(rest) = l.strip_prefix("test result: ") {
            let num = |key: &str| rest.split(';').find_map(|x| x.trim().strip_suffix(key).map(|n| n.trim().trim_start_matches("ok.").trim_start_matches("FAILED.").trim().parse::<u64>().unwrap_or(0))).unwrap_or(0);
            p += num(" passed"); f += num(" failed");
        } else if let Some(n) = l.strip_prefix("# pass ").or_else(|| l.strip_prefix("\u{2139} pass ")) { p += n.trim().parse::<u64>().unwrap_or(0); }
        else if let Some(n) = l.strip_prefix("# fail ").or_else(|| l.strip_prefix("\u{2139} fail ")) { f += n.trim().parse::<u64>().unwrap_or(0); }
        // Node 22 prints TAP ("# pass") when output is not a terminal; Node 24, the version the
        // repository requires, prints the spec summary ("ℹ pass") everywhere. Read both.
    }
    (p, f)
}

/// Deliberate changes to a simulated result, applied to a copy of fresh evidence; each one
/// must be reported by `compare`. Returns (name, file changed) or None if no file fits.
pub type Mutation = (&'static str, fn(&Path) -> Option<String>);
pub fn mutations() -> Vec<Mutation> {
    fn edit(dir: &Path, prefix: &str, from: &str, to: &str) -> Option<String> {
        let mut names: Vec<_> = fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(prefix) && !volatile(n)).collect();
        names.sort();
        for n in names {
            let p = dir.join(&n);
            let t = fs::read_to_string(&p).ok()?;
            if t.contains(from) { fs::write(&p, t.replacen(from, to, 1)).ok()?; return Some(n); }
        }
        None
    }
    vec![
        ("送达效果 accepted→unknown", |d| edit(d, "33-", "\"effects\":[\"accepted\"]", "\"effects\":[\"unknown\"]")),
        ("终止原因 OK→CANCELLED", |d| edit(d, "30-", "\"end\":\"OK\"", "\"end\":\"CANCELLED\"")),
        ("交付 copied→none", |d| edit(d, "26-", "\"delivery\":\"copied\"", "\"delivery\":\"none\"")),
        ("帧内容改一个字", |d| edit(d, "31-", "\"kind\\\":\\\"ready\\\"", "\"kind\\\":\\\"reaby\\\"")),
        ("勘误快照 1→0", |d| edit(d, "60-errata-save-disk-failed-after", "[1,0,false]", "[0,0,false]")),
        ("目录修订号", |d| edit(d, "50-catalog", "\"revision\":3", "\"revision\":4")),
        ("删掉一个文件", |d| {
            let n = fs::read_dir(d).ok()?.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("32-") && !volatile(n)).min()?;
            fs::remove_file(d.join(&n)).ok()?; Some(n)
        }),
        ("多出一个文件", |d| { fs::write(d.join("34-extra-quickjs.json"), "{}").ok()?; Some("34-extra-quickjs.json".into()) }),
    ]
}
