//! P8-06: the scenario index. Each row takes a real author package (lab samples first, then
//! the published K5 samples, reused as they are) through the same steps a user would:
//! import (read-only preview with the real library code) → install into a throwaway
//! library → run the stored canonical text through the shared core on both engines plus
//! replay → result and delivery → restart (the library recovered from disk) → run again,
//! which must give the same trace. Nothing is written to any production directory: the
//! library lives in a temporary folder and is removed at the end.
//!
//! `SCENARIOS.tsv` beside this crate is the index; this test fails if it drifts. Set
//! `CS_SCENARIOS_WRITE=1` to rewrite it after an intended change.
use cs_catalog::library::{preview_text, Library, Origin};
use cs_catalog::review::Component;
use cs_catalog::sign::{Key, Role, Root};
use cs_contract::json::{Json, ParseOptions};
use cs_examples_text::*;
use cs_harness::*;
use std::path::PathBuf;

struct Row { id: &'static str, source: &'static str, package: String, case: Case, test: &'static str }

fn root() -> Root {
    let role = |p: &str, n: usize, t: usize| Role { keys: (0..n).map(|i| Key::synthetic(&format!("{p}-{i}")).public()).collect(), threshold: t };
    Root { version: 1, expires: 1_800_000_000 + 365 * 86400, root: role("root", 3, 2), catalog: role("catalog", 2, 1), review: role("review", 2, 1) }
}
fn host() -> Vec<Component> {
    vec![Component { key: "adapter.image".into(), kind: "adapter", version: "1.0.0".into(), reviewed: true },
         Component { key: "adapter.document".into(), kind: "adapter", version: "1.0.0".into(), reviewed: true }]
}
fn png() -> Vec<u8> {
    let c = |r, g, b| [r, g, b, 255u8];
    let px = vec![c(255, 0, 0), c(0, 255, 0), c(0, 0, 255), c(255, 255, 0), c(255, 0, 255), c(0, 255, 255), c(128, 128, 128), c(0, 0, 0), c(255, 0, 0), c(0, 255, 0), c(0, 0, 255), c(255, 255, 0)];
    cs_image::encode_png(&cs_image::Raster::new(4, 3, px), None)
}
fn rows() -> Vec<Row> {
    let text = |name: &str, input: &str| Case::new(name, input);
    let mut crop = Case::image("sc-crop", png());
    crop.answers = vec![Answer::Submit(cs_contract::json::parse(r#"{"x":1,"y":0,"width":2,"height":2}"#, &ParseOptions::WIRE).unwrap())];
    let mut pdf = Case::files("sc-pdf", ["one.png", "two.png"].iter().map(|n| CaseFile { name: n.to_string(), mime: "image/png".into(), bytes: n.as_bytes().to_vec(), pages: Some(1), actual: 1 }).collect());
    pdf.answers = vec![Answer::Submit(Json::Arr(vec![Json::str(source_ref(1)), Json::str(source_ref(0))]))];
    let mut ask = Case::new("sc-ask", "正文");
    ask.answers = vec![Answer::Submit(cs_contract::json::parse(r#"{"prefix":"【注】"}"#, &ParseOptions::WIRE).unwrap())];
    vec![
        Row { id: "S01", source: "lab", package: package("example.blanklines"), case: text("sc-blank", "甲\n\n\n乙\n"), test: "daily::blank_lines_*" },
        Row { id: "S02", source: "lab", package: package("example.dedupe"), case: text("sc-dedupe", "a\nb\na\n"), test: "daily::dedupe_*" },
        Row { id: "S03", source: "lab", package: package("example.join"), case: text("sc-join", "甲\n乙\n\n丙\n"), test: "daily::join_*" },
        Row { id: "S04", source: "lab", package: package("example.jsonfmt"), case: text("sc-json", "{\"名\":[1,2.50]}"), test: "daily::json_*" },
        Row { id: "S05", source: "K5", package: k5("local.trim"), case: text("sc-trim", "  a  "), test: "daily::trim_*, text::trim_*" },
        Row { id: "S06", source: "lab", package: package("example.prefix"), case: ask, test: "text::ask_*" },
        Row { id: "S07", source: "K5", package: k5("example.crop"), case: crop, test: "harness image.rs, save_folder.rs" },
        Row { id: "S08", source: "K5", package: k5("example.pdf"), case: pdf, test: "harness document.rs, chain.rs" },
    ]
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-scenarios-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}
fn cell(s: &str) -> String { s.replace(['\t', '\n'], " ") }

#[test]
fn every_scenario_imports_installs_runs_delivers_and_survives_a_restart() {
    let dir = tmp("library");
    let mut index = vec!["场景\t包\t来源\t权限\t预览提示\t输出\t用例\t结束\t交付\t重启后\t相关测试".to_string()];
    for r in rows() {
        // Import: read-only preview of the pasted text; nothing runs.
        let p = preview_text(&r.package, Origin::Private).unwrap_or_else(|e| panic!("{}: {e:?}", r.id));
        assert!(p.runnable, "{}", r.id);
        assert!(p.warnings.contains(&"来源未验证，不显示精选标记，作者名和图标不代表身份"), "{}", r.id);
        // Install a new local identity; run what the library stored, not the pasted text.
        let mut lib = Library::new(&dir, "windows", host(), root());
        let installed = lib.install(&p).unwrap();
        let digest = lib.get(&installed).unwrap().active.digest.clone();
        let stored = lib.read_package(&digest).expect("the stored package verifies");
        let first = on_both_engines(&stored, &r.case, "83");
        assert!(matches!(first.end.as_str(), "OK"), "{}: {} {:?}", r.id, first.end, first.error);
        // Restart: the library is read back from disk; the same install, the same package.
        drop(lib);
        let lib = Library::recover(&dir, "windows", host(), root());
        let back = lib.get(&installed).expect("the install survives a restart");
        assert_eq!((back.active.digest.as_str(), back.disabled.as_deref()), (digest.as_str(), None), "{}", r.id);
        let again_text = lib.read_package(&digest).unwrap();
        assert_eq!(again_text, stored);
        let mut again_case = r.case.clone();
        again_case.name = format!("{}-restart", r.case.name);
        let again = on_both_engines(&again_text, &again_case, "83");
        assert_eq!(encode(&again.summary()), encode(&first.summary()), "{}: the same trace after the restart", r.id);
        index.push([r.id, p.id.as_str(), r.source, &p.capabilities.join(","), &if p.warnings.len() > 1 { p.warnings[1..].join(";") } else { "来源未验证".to_string() },
            p.output.as_str(), r.case.name.as_str(), first.end.as_str(), first.delivery, "同一安装、同一摘要、同一轨迹", r.test].map(cell).join("\t"));
    }
    let _ = std::fs::remove_dir_all(&dir);
    let text = index.join("\n") + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("SCENARIOS.tsv");
    if std::env::var_os("CS_SCENARIOS_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "SCENARIOS.tsv drifted; rerun with CS_SCENARIOS_WRITE=1 after checking");
}

/// The lab samples stay in the private sample area: no file outside `labs/` in this
/// repository names any of them.
#[test]
fn lab_samples_are_not_in_any_production_directory() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..").canonicalize().unwrap();
    let ids = ["example.blanklines", "example.dedupe", "example.join", "example.jsonfmt", "example.prefix", "example.askecho"];
    let mut stack = vec![repo.clone()];
    let mut seen = 0;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let n = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if ["labs", "target", "node_modules", ".git"].contains(&n.as_str()) { continue; }
                stack.push(p);
            } else if let Ok(t) = std::fs::read_to_string(&p) {
                seen += 1;
                for id in ids { assert!(!t.contains(id), "{} names {id}", p.display()); }
            }
        }
    }
    assert!(seen > 0 || !repo.join("src-tauri").exists(), "the walk saw the repository");
}
