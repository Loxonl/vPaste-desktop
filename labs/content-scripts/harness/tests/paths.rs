//! P9-05: one corpus of packages goes through the four paths a script can take before it
//! runs, and every path must give the same answer for accept, draft and start:
//!
//! - offline check   `cs_checks::author::check_bytes` (what `cs-check` prints)
//! - directory import `library::preview_file` + `Library::install` + `Library::can_start`
//! - host prepare    the lab host's own `run_case`, up to the handshake (both engines)
//! - curated gate    `review::gate`, on the format and SDK dimension only (it rejects
//!   high tier, local.exec, assets and tool dependencies by policy, which is designed)
//!
//! The author UI is the fifth reader of the same facts: with `CS_UI_FIXTURES=write` this test
//! writes `ui/test/fixtures/paths.json` (host facts from `author::host_import_fact`), and
//! `ui/test/paths.test.js` drives the author screen with them.
//!
//! The verdict for one platform is one of: rejected (does not import), draft (imports, the
//! host SDK cannot run it), notHere (imports and runs, but not on this platform) and runs.
//! Differences found while writing this (P9-05 README) are pinned by name below.
#[path = "../../catalog/tests/common/mod.rs"]
mod common;

use common::*;
use cs_catalog::library::{preview_file, Library, Origin, Why};
use cs_catalog::review::Verdict;
use cs_checks::author;
use cs_contract::json::{encode_jcs as encode, Json};

const PLATFORMS: [&str; 2] = ["windows", "macos"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum V { Rejected, Draft, NotHere, Runs }

impl V {
    fn as_str(self) -> &'static str { match self { V::Rejected => "rejected", V::Draft => "draft", V::NotHere => "notHere", V::Runs => "runs" } }
}

const BASE_M: &str = r#"{"id":"me.paths","name":"路径对齐","description":"把文字原样显示在面板","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"panel","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
const BASE_B: &str = "async function run(ctx) {\n  return { type: \"panel\", items: [{ label: \"原文\", text: ctx.input.text }] };\n}\n";

fn pkg(m: &str, b: &str) -> String { format!("// @vpaste-script 1\n// @manifest {m}\n{b}") }
fn base() -> String { pkg(BASE_M, BASE_B) }
fn m(from: &str, to: &str) -> String { assert!(BASE_M.contains(from), "{from}"); pkg(&BASE_M.replace(from, to), BASE_B) }
fn b(body: &str) -> String { pkg(BASE_M, body) }

/// The corpus: (name, bytes, goes in the UI fixture).
fn corpus() -> Vec<(String, Vec<u8>, bool)> {
    let mut v: Vec<(String, Vec<u8>, bool)> = Vec::new();
    let mut t = |n: &str, s: String| v.push((n.into(), s.into_bytes(), true));
    t("base", base());
    t("sdk-1.9", m(r#""sdk":"1.0""#, r#""sdk":"1.9""#));
    t("sdk-2.0", m(r#""sdk":"1.0""#, r#""sdk":"2.0""#));
    t("script-2", base().replacen("// @vpaste-script 1", "// @vpaste-script 2", 1));
    t("bad-output", m(r#""output":"panel""#, r#""output":"mail""#));
    t("unknown-field", m(r#""assets":[]}"#, r#""assets":[],"color":"red"}"#));
    t("dup-key", m(r#""assets":[]}"#, r#""assets":[],"name":"x"}"#));
    t("set-in-body", b("async function run(ctx) {\n  const s = new Set();\n  return { type: \"panel\", items: [{ label: \"a\", text: String(s.size) }] };\n}\n"));
    t("helper-fn", format!("{}function helper() {{ return 1; }}\n", base()));
    t("trailing-code", format!("{}const X = 1;\n", base()));
    t("no-final-lf", base().trim_end_matches('\n').to_string());
    t("crlf", base().replace('\n', "\r\n"));
    t("bom", format!("\u{feff}{}", base()));
    t("trailing-blank", format!("{}\n", base()));
    t("exec-normal", m(r#""permissions":[]"#, r#""permissions":[{"op":"local.exec","key":"toolA"}]"#));
    // D1: a line inside a block comment that starts with a document fence.
    t("fence-in-comment", b("async function run(ctx) {\n  /* 输入示例：\n```\n甲\n```\n  */\n  return { type: \"panel\", items: [{ label: \"原文\", text: ctx.input.text }] };\n}\n"));
    // D2: a comment line in the body that starts with the script header text.
    t("head-comment", b("async function run(ctx) {\n// @vpaste-script 1 写在第一行，这里只是注释\n  return { type: \"panel\", items: [{ label: \"原文\", text: ctx.input.text }] };\n}\n"));
    // D4: one platform only.
    t("macos-only", m(r#""platforms":["windows","macos"]"#, r#""platforms":["macos"]"#));
    t("windows-only", m(r#""platforms":["windows","macos"]"#, r#""platforms":["windows"]"#));
    t("sdk-1.9-macos-only", pkg(&BASE_M.replace(r#""sdk":"1.0""#, r#""sdk":"1.9""#).replace(r#""platforms":["windows","macos"]"#, r#""platforms":["macos"]"#), BASE_B));
    t("two-scripts", format!("{}{}", base(), base()));
    t("explanation", "抱歉，这个需求需要联网，我不能生成脚本。\n".into());
    t("preamble", format!("好的，下面是脚本：\n{}", base()));
    t("fenced", format!("```javascript\n{}```\n", base()));
    t("empty", String::new());
    for (i, s) in samples().into_iter().enumerate() { t(&format!("k5-{}", i + 1), s); }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../checks/tests/ai-guide");
    let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().into_string().unwrap()).filter(|n| n.ends_with(".txt")).collect();
    names.sort();
    for n in names { t(&format!("ai-{}", n.trim_end_matches(".txt")), std::fs::read_to_string(dir.join(&n)).unwrap()); }
    let g = cs_fixtures::read(&cs_fixtures::design_dir(), "vPaste脚本生成说明-简版.md");
    let s = &g[g.find("## 完整示例").unwrap()..];
    let s = &s[s.find("```javascript\n").unwrap() + 14..];
    t("guide-example", s[..s.find("```").unwrap()].to_string());
    // Bytes the UI cannot hold as a paste: checked by the four Rust paths only.
    let mut bad = base().into_bytes();
    bad.insert(60, 0xff);
    v.push(("invalid-utf8".into(), bad, false));
    let mut big = base();
    big.insert_str(big.rfind('}').unwrap(), &format!("  // {}\n", "x".repeat(2_100_000)));
    v.push(("oversized".into(), big.into_bytes(), false));
    v
}

fn platforms(m: &Json) -> Vec<String> {
    m.get("platforms").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).map(String::from).collect()
}

fn offline(bytes: &[u8], p: &str) -> (V, author::Report) {
    let r = author::check_bytes(bytes);
    let v = if !r.accepted { V::Rejected } else if !r.runnable { V::Draft } else if !platforms(r.manifest.as_ref().unwrap()).iter().any(|x| x == p) { V::NotHere } else { V::Runs };
    (v, r)
}

fn directory(bytes: &[u8], p: &'static str, name: &str) -> (V, bool) {
    let pv = match preview_file(bytes, Origin::Private) { Ok(pv) => pv, Err(_) => return (V::Rejected, false) };
    let dir = std::env::temp_dir().join(format!("cs-paths-{}-{name}-{p}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let k = keys();
    let mut lib = Library::new(&dir, p, host(&registry()), root(&k));
    let inst = lib.install(&pv).unwrap_or_else(|w| panic!("{name}: preview accepted, install refused: {w:?}"));
    let v = match lib.can_start(&inst, NOW) {
        Ok(()) => V::Runs,
        Err(Why::Sdk) => V::Draft,
        Err(Why::Platform) => V::NotHere,
        Err(w) => panic!("{name}/{p}: unexpected start refusal {w:?}"),
    };
    let _ = std::fs::remove_dir_all(&dir);
    (v, pv.runnable)
}

/// The lab host's own run up to the handshake; `None` if the case stops for another reason
/// before the prepare check (wrong input kind, a setting it cannot fill, a tool it lacks).
fn host_prepare(text: &str, p: &'static str, name: &str) -> Result<V, String> {
    let mut c = cs_harness::Case::new(&format!("p95-{name}-{p}"), "甲\n 乙 \n\n丙");
    c.platform = p;
    c.accept_panel = true;
    let o = cs_harness::on_both_engines(text, &c, "86");
    for s in &o.stages {
        if s.stage == "prepare" && s.status == "refused" {
            return match s.detail.as_str() { Some("SDK_UNSUPPORTED") => Ok(V::Draft), Some("PLATFORM_UNSUPPORTED") => Ok(V::NotHere), d => Err(format!("prepare refused {d:?}")) };
        }
        if s.stage == "handshake" { return Ok(V::Runs); }
    }
    Err(o.stages.last().map(|s| format!("{}:{}", s.stage, s.status)).unwrap_or_default())
}

/// The curated gate on the format and SDK dimension: rejected / draft / anything else.
fn gate_format(bytes: &[u8]) -> V {
    let mut sub = submission("");
    sub.raw = bytes.to_vec();
    sub.public_source = bytes.to_vec();
    match run_gate(&sub, &registry(), &[]) {
        Verdict::Rejected(f) if f.iter().any(|x| x.reason == "格式不合规") => V::Rejected,
        Verdict::Rejected(f) | Verdict::Quarantined(f) if f.iter().any(|x| x.field.as_deref() == Some("/sdk")) => V::Draft,
        _ => V::Runs,
    }
}

fn collapse(v: V) -> V { if v == V::NotHere { V::Runs } else { v } }

#[test]
fn four_paths_agree_on_accept_draft_and_start() {
    let mut rows = vec!["name\tplatform\toffline\tdirectory\thost\tgate".to_string()];
    let mut diffs = Vec::new();
    let mut ui = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (name, bytes, in_ui) in corpus() {
        let g = gate_format(&bytes);
        for p in PLATFORMS {
            let (o, rep) = offline(&bytes, p);
            seen.insert(o.as_str());
            let (d, shown) = directory(&bytes, p, &name);
            if d != V::Rejected && shown != (d != V::Draft) { diffs.push(format!("{name}/{p}: the preview says runnable={shown}, the start check says {}", d.as_str())); }
            let h = if rep.accepted { host_prepare(std::str::from_utf8(&bytes).unwrap(), p, &name) } else { Ok(V::Rejected) };
            let hs = match &h { Ok(v) => v.as_str().to_string(), Err(e) => format!("n/a({e})") };
            rows.push(format!("{name}\t{p}\t{}\t{}\t{hs}\t{}", o.as_str(), d.as_str(), g.as_str()));
            if d != o { diffs.push(format!("{name}/{p}: offline {} vs directory {}", o.as_str(), d.as_str())); }
            if let Ok(h) = h { if h != o { diffs.push(format!("{name}/{p}: offline {} vs host {}", o.as_str(), h.as_str())); } }
            if collapse(g) != collapse(o) && !(g == V::Runs && o == V::Runs) {
                diffs.push(format!("{name}/{p}: offline {} vs gate {}", o.as_str(), g.as_str()));
            }
        }
        if in_ui {
            let text = String::from_utf8(bytes.clone()).unwrap();
            let (o, _) = offline(&bytes, "windows");
            let verdict = match o { V::Rejected => "rejected", V::Draft => "draft", _ => "imported" };
            ui.push(Json::obj(vec![("fact", author::host_import_fact(&text)), ("name", Json::str(&name)), ("text", Json::str(&text)), ("verdict", Json::str(verdict))]));
        }
    }
    let matrix = rows.join("\n") + "\n";
    if let Ok(d) = std::env::var("CS_REPORT_DIR") { std::fs::write(std::path::Path::new(&d).join("paths-matrix.tsv"), &matrix).unwrap(); }
    if std::env::var("CS_UI_FIXTURES").as_deref() == Ok("write") {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/paths.json");
        std::fs::write(p, encode(&Json::Arr(ui)) + "\n").unwrap();
    }
    for want in ["rejected", "draft", "notHere", "runs"] { assert!(seen.contains(want), "the corpus has no {want} case"); }
    assert!(diffs.is_empty(), "paths disagree:\n{}\n\n{matrix}", diffs.join("\n"));
}

#[test]
fn the_ui_fixture_is_current() {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/paths.json");
    let have = std::fs::read_to_string(&p).unwrap_or_default();
    let want: Vec<Json> = corpus().into_iter().filter(|c| c.2).map(|(name, bytes, _)| {
        let text = String::from_utf8(bytes.clone()).unwrap();
        let (o, _) = offline(&bytes, "windows");
        let verdict = match o { V::Rejected => "rejected", V::Draft => "draft", _ => "imported" };
        Json::obj(vec![("fact", author::host_import_fact(&text)), ("name", Json::str(&name)), ("text", Json::str(&text)), ("verdict", Json::str(verdict))])
    }).collect();
    assert_eq!(have, encode(&Json::Arr(want)) + "\n", "ui/test/fixtures/paths.json is stale: run with CS_UI_FIXTURES=write");
}
