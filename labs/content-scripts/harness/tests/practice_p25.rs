//! P25-03 / P25-04: every legal and fixed package of the practice set
//! (checks/tests/author-practice) goes the same way a user's would: offline check, directory
//! import and preview, install, first run on both engines with a synthetic input, through the
//! shared host. The digest is the same at every step; the result is the one REQUESTS.tsv names.
#[path = "../../catalog/tests/common/mod.rs"]
mod common;
use common::*;
use cs_catalog::library::{preview_file, Library, Origin};
use cs_checks::author;
use cs_contract::json::Json;
use cs_harness::*;
use cs_services::Behavior;
use std::path::{Path, PathBuf};

fn dir() -> PathBuf { Path::new(env!("CARGO_MANIFEST_DIR")).join("../checks/tests/author-practice") }
fn unesc(s: &str) -> String { s.replace("\\n", "\n").replace("\\t", "\t") }
fn png(w: u32, h: u32) -> Vec<u8> { cs_image::encode_png(&cs_image::Raster::new(w, h, vec![[10u8, 20, 30, 255]; (w * h) as usize]), None) }

fn case(name: &str, spec: &str) -> Case {
    let mut c: Option<Case> = None;
    let mut answers = vec![];
    let mut translate = false;
    let mut replace = false;
    for part in spec.split(';') {
        let (k, v) = part.split_once(':').unwrap_or((part, ""));
        match k {
            "text" => c = Some(Case::new(name, &unesc(v))),
            "image" => { let (w, h) = v.split_once('x').unwrap(); c = Some(Case::image(name, png(w.parse().unwrap(), h.parse().unwrap()))); }
            "ask" => { let (key, val) = v.split_once('=').unwrap(); answers.push(Answer::Submit(Json::Obj(vec![(key.to_string(), Json::str(val))]))); }
            "translate" => translate = true,
            // The selection the run was started on, unchanged while it runs (P23-06).
            "replace" => replace = true,
            other => panic!("{other}"),
        }
    }
    let mut c = c.unwrap();
    if replace { let n = c.input.len(); c.target = Some(TargetCase::field(&c.input.clone(), (0, n))); }
    if translate { c.mode = RunMode::Real; c.translate = Some(Behavior::Answer); c.bind = vec!["token".into()]; answers.insert(0, Answer::Submit(Json::str("once"))); }
    c.answers = answers;
    c
}

fn check(id: &str, o: &Outcome, want: &str) {
    assert_eq!(o.end, "OK", "{id}: {:?}", o.error);
    let (k, v) = want.split_once(':').unwrap();
    assert_eq!(o.delivery, match k { "panel" => "panel", "saved" => "saved", "replaced" => "replaced", _ => "copied" }, "{id}");
    match k {
        "copied" => assert_eq!(o.clipboard.text, unesc(v), "{id}"),
        "replaced" => {
            let after = o.stages.iter().find(|s| s.stage == "target").and_then(|s| s.detail.get("text")).and_then(Json::as_str).unwrap_or_default();
            assert!(after.contains(v), "{id}: the selection now reads {after:?}");
            assert_eq!(o.clipboard.text, "old", "{id}: replacing does not use the clipboard");
        }
        "panel" => {
            let got: Vec<String> = o.items.iter().map(|i| format!("{}={}", i.label, i.text)).collect();
            assert_eq!(got.join(";"), v, "{id}");
        }
        "saved" => {
            let (name, dims) = v.split_once(':').unwrap();
            let f = o.saved.first().unwrap_or_else(|| panic!("{id}: nothing saved"));
            assert_eq!(f.name, name, "{id}");
            let d = cs_image::decode(&f.bytes, &cs_image::Limits::default()).unwrap();
            assert_eq!(format!("{}x{}", d.raster.width, d.raster.height), dims, "{id}");
        }
        other => panic!("{other}"),
    }
}

#[test]
fn p25_practice_packages_go_the_users_way_and_run() {
    let tsv = std::fs::read_to_string(dir().join("REQUESTS.tsv")).unwrap();
    let mut ran = 0;
    let mut rows = vec!["练习\t文件\t离线检查摘要\t安装\t启动检查\t首次运行（两引擎）".to_string()];
    for line in tsv.lines().skip(1) {
        let c: Vec<&str> = line.split('\t').collect();
        let (id, legal, fixed, input, want) = (c[0], c[4], c[9], c[10], c[11]);
        if input == "-" { continue; }
        for file in [legal, fixed].into_iter().filter(|f| *f != "-") {
            let text = std::fs::read_to_string(dir().join(file)).unwrap();
            // Offline check (never runs the script).
            let r = author::check_text(&text);
            assert!(r.accepted && r.runnable && r.findings.is_empty(), "{file}");
            let digest = r.digest.clone().unwrap();
            // Directory import preview and install into a fresh library; the start check passes.
            let lib_dir = std::env::temp_dir().join(format!("cs-p25-practice-{}-{file}", std::process::id()));
            let _ = std::fs::remove_dir_all(&lib_dir);
            let mut lib = Library::new(&lib_dir, "windows", host(&registry()), root(&keys()));
            let pv = preview_file(text.as_bytes(), Origin::Private).unwrap_or_else(|e| panic!("{file}: preview {e:?}"));
            assert!(pv.runnable, "{file}");
            assert_eq!(pv.digest, digest, "{file}: preview digest");
            let inst = lib.install(&pv).unwrap_or_else(|e| panic!("{file}: install {e:?}"));
            if text.contains("\"type\":\"secret\"") { lib.bind_secret(&inst, "token").unwrap(); }
            lib.can_start(&inst, NOW).unwrap_or_else(|e| panic!("{file}: start check {e:?}"));
            let pkg = lib.read_package(&digest).unwrap_or_else(|| panic!("{file}: the library holds the same bytes"));
            assert_eq!(author::check_text(&pkg).digest.as_deref(), Some(digest.as_str()), "{file}: installed digest");
            // First run on both engines.
            let o = on_both_engines(&pkg, &case(&format!("p25-{file}"), input), "p25p");
            check(file, &o, want);
            rows.push(format!("{id}\t{file}\t{}\t{inst}\t通过\t{} {} {}", &digest[..12], o.end, o.delivery, want));
            ran += 1;
            let _ = std::fs::remove_dir_all(&lib_dir);
        }
    }
    assert!(ran >= 13, "{ran}");
    if let Ok(d) = std::env::var("CS_P25_OUT") { std::fs::write(Path::new(&d).join("p25-practice-run.tsv"), rows.join("\n") + "\n").unwrap(); }
}
