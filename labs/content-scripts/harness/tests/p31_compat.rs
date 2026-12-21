//! P31-06: with the personal-library entries off (or on but unused), an old package keeps its
//! bytes and permissions, a run's frames, output and journal are the same as without the
//! personal library, and nothing from a run lands in the personal tables.
mod common;
use common::*;
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_harness::*;
use cs_personal::{Experiments, InstallRef, Personal};

fn tidy() -> String { std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/text/packages/example.tidy.vps")).unwrap() }
fn frames(o: &Outcome) -> Vec<String> {
    // Frames without the run id and the handshake challenge, which differ per run (P16).
    o.frames.iter().map(|f| { let mut v = parse(&f.body, &ParseOptions::WIRE).unwrap(); if let Json::Obj(kv) = &mut v { kv.retain(|(k, _)| k != "runId" && k != "challenge"); } format!("{}:{}", f.from, encode_jcs(&v)) }).collect()
}
fn run(tag: &str, pkg: &str, personal: Option<Experiments>) -> (Outcome, String, i64) {
    let dir = fresh(tag);
    if let Some(on) = personal {
        let mut p = Personal::open(&dir.join("history.sqlite"), on).unwrap();
        let m = cs_contract::package::import_text(pkg, &cs_checks::Es2022Strict).unwrap().manifest;
        let w = InstallRef { install: "inst-A".into(), script_id: "example.tidy".into(), origin: "本机创建".into(), version: "1.0.0".into(), digest: "d".into() };
        let _ = p.preset_create(&w, &m, "会议纪要", &parse(r#"{"bullet":"dash"}"#, &ParseOptions::WIRE).unwrap());
    }
    let k = Combo { pkg: pkg.to_string(), case: Case::new(tag, "  周会  \n\n\n行动项\n"), fault: None, store: StoreFirst::Nothing };
    let (mut l, _) = live_fresh(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    let journal = task_str(&read_db(&dir, false));
    let c = rusqlite::Connection::open(dir.join("history.sqlite")).unwrap();
    let personal_rows: i64 = ["pl_presets", "pl_samples", "pl_items", "pl_glossaries", "pl_bindings", "pl_unbound"].iter()
        .map(|t| c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap_or(0)).sum();
    drop(c);
    std::fs::remove_dir_all(&dir).unwrap();
    (o, journal, personal_rows)
}

#[test]
fn p31_entries_off_or_unused_change_nothing() {
    let pkg = tidy();
    let before = cs_contract::sha256_hex(pkg.as_bytes());
    let m = cs_contract::package::import_text(&pkg, &cs_checks::Es2022Strict).unwrap().manifest;
    let perms = encode_jcs(m.get("permissions").unwrap());
    let (a, ja, ra) = run("p31-compat-plain", &pkg, None);
    let (b, jb, rb) = run("p31-compat-off", &pkg, Some(Experiments::none()));
    let (c, jc, rc) = run("p31-compat-on-unused", &pkg, Some(Experiments::all()));
    assert_eq!((a.end.as_str(), a.clipboard.text.as_str()), ("OK", "周会\n\n行动项\n"));
    for (o, jn) in [(&b, &jb), (&c, &jc)] {
        assert_eq!(frames(o), frames(&a), "same frames");
        assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), (a.end.as_str(), a.delivery, a.clipboard.text.as_str()));
        assert_eq!(jn, &ja, "same journal");
        assert_eq!(o.counts_json(), a.counts_json());
    }
    assert_eq!((ra, rb, rc), (0, 0, 1), "off writes nothing; on keeps only the user's own preset, nothing from the run");
    assert_eq!(cs_contract::sha256_hex(pkg.as_bytes()), before, "package bytes unchanged");
    assert_eq!(encode_jcs(m.get("permissions").unwrap()), perms);
}
