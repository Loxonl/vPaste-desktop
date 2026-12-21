//! P44: offline backup and migration pack; checkpoint D.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_personal::glossary::{e, Target};
use cs_personal::order::OrderData;
use cs_personal::pack::*;
use cs_personal::{Experiments, InstallRef, Personal};
use cs_store::settings::{for_install, SettingsStore};

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn manifest(name: &str) -> Json {
    let t = std::fs::read_to_string(format!("{}/../examples/text/packages/{name}.vps", env!("CARGO_MANIFEST_DIR"))).unwrap();
    j(t.lines().nth(1).unwrap().trim_start_matches("// @manifest "))
}
fn w(install: &str, id: &str, origin: &str, digest: &str) -> InstallRef { InstallRef { install: install.into(), script_id: id.into(), origin: origin.into(), version: "1.0.0".into(), digest: digest.into() } }
fn lib(tag: &str) -> (std::path::PathBuf, Personal) {
    let d = std::env::temp_dir().join(format!("cs-p44-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    (d, p)
}
/// Every personal table as text, ids left out (they differ between libraries).
fn personal_view(p: &Personal, installs: &[InstallRef]) -> String {
    let mut out = String::new();
    for w in installs {
        for x in p.presets(&w.install).unwrap() { out += &format!("P {} {} {} {}\n", w.script_id, x.name, encode_jcs(&x.overrides), x.state); }
        for x in p.samples(&w.install).unwrap() { out += &format!("S {} {} {:?} {:?} {}\n", w.script_id, x.name, x.input, x.expected, x.preset.is_some()); }
    }
    for g in p.glossaries().unwrap() {
        let mut b: Vec<String> = p.glossary_bindings(g.id).unwrap().iter().map(|t| match t { Target::Tool(i) => installs.iter().find(|w| &w.install == i).map(|w| w.script_id.clone()).unwrap_or_default(), Target::Preset(_) => "preset".into() }).collect();
        b.sort();
        out += &format!("G {} {:?} {:?}\n", g.name, g.entries, b);
    }
    let o = p.order_read().unwrap();
    let name = |k: &str| match k.strip_prefix("preset:") { Some(_) => "preset".to_string(), None => installs.iter().find(|w| w.install == k).map(|w| w.script_id.clone()).unwrap_or_default() };
    let mut al: Vec<String> = o.aliases.iter().map(|(k, a)| format!("{}={a}", name(k))).collect(); al.sort();
    let mut pins: Vec<String> = o.pins.iter().map(|k| name(k)).collect(); pins.sort();
    out += &format!("A {al:?} pins {pins:?}\n");
    out
}

const TIDY: &str = "demo:example.tidy@1.0.0";
fn library_a(tag: &str) -> (std::path::PathBuf, Personal, Vec<InstallRef>) {
    let (d, mut p) = lib(&format!("A-{tag}"));
    let a = vec![w("a-tidy", "example.tidy", "local", TIDY), w("a-json", "example.jsonfmt", "curated:官方精选", "x1"), w("a-blank", "example.blanklines", "private", "u1")];
    let mt = manifest("example.tidy");
    let path = d.join("history.sqlite");
    let ss = SettingsStore::open(&path).unwrap();
    ss.save(&for_install(&mt, "a-tidy"), &j(r#"{"bullet":"dash"}"#)).unwrap();
    let notes = p.preset_create(&a[0], &mt, "会议纪要", &j(r#"{"bullet":"dash","collapseBlank":true}"#)).unwrap();
    p.preset_create(&a[0], &mt, "代码", &j(r#"{"keepIndent":true}"#)).unwrap();
    p.sample_create(&a[0], Some(notes), "多行", "  周会\n", "- 周会\n").unwrap();
    p.sample_create(&a[1], None, "对象", "{\"a\":1}", "{\n  \"a\": 1\n}\n").unwrap();
    p.sample_create(&a[2], None, "空行", "a\n\n\nb\n", "a\n\nb\n").unwrap();
    let g = p.glossary_create("固定替换", &[e("周会", "周例会")]).unwrap();
    p.glossary_bind(g, &Target::Tool("a-tidy".into())).unwrap();
    p.glossary_bind(g, &Target::Preset(notes)).unwrap();
    p.glossary_create("没绑定的表", &[e("x", "y")]).unwrap();
    p.order_write(0, &OrderData { rev: 0, order: vec!["a-json".into(), "a-tidy".into()], pins: vec![format!("preset:{notes}")], aliases: vec![("a-tidy".into(), "整理".into()), ("a-json".into(), "j".into())].into_iter().collect() }).unwrap();
    // A secret, a grant-like record and history that must never travel.
    p.conn.execute_batch("INSERT INTO credential_refs(script_id, key, service, purpose, account_ref, needs_rebind) VALUES ('a-tidy/example.tidy','account','mail.demo','send','acct-secret-ref-7f3',0);").unwrap();
    (d, p, a)
}

#[test]
fn p44_checkpoint_d_round_trip_and_nothing_sensitive() {
    let (da, a_lib, a) = library_a("ckd");
    let all = Choice { installs: a.clone(), samples: true, glossaries: true, sources: vec![] };
    let text = a_lib.export_pack(&all).unwrap();
    for bad in ["acct-secret-ref", "a-tidy", "a-json", da.to_str().unwrap(), "credential", "grant", "history.sqlite", "run-"] { assert!(!text.contains(bad), "pack holds {bad}"); }
    // Into an empty library B with the same curated and local scripts (other install ids),
    // and a different unverified script with the same id.
    let (db, mut b_lib) = lib("B");
    let b = vec![w("b-tidy", "example.tidy", "local", TIDY), w("b-json", "example.jsonfmt", "curated:官方精选", "x2"), w("b-blank", "example.blanklines", "private", "u2")];
    let (_, notes) = b_lib.check_pack(&text, &b).unwrap();
    assert!(notes.iter().any(|n| n.contains("不会下载或安装")));
    let rc = b_lib.import_pack(&text, &b, Conflict::Skip, None).unwrap();
    assert_eq!((rc.presets, rc.samples, rc.glossaries, rc.unbound), (2, 2, 2, 1));
    let va = personal_view(&a_lib, &a[..2]);
    let vb = personal_view(&b_lib, &b[..2]);
    assert_eq!(va, vb, "same choices in B");
    // The unverified script with the same id got nothing; its data is unbound.
    assert!(b_lib.samples("b-blank").unwrap().is_empty());
    assert_eq!(b_lib.unbound_for("example.blanklines").unwrap().len(), 1);
    // Credentials, settings and grants: zero.
    let c = rusqlite::Connection::open(db.join("history.sqlite")).unwrap();
    for t in ["credential_refs", "script_settings", "records", "task_journal"] {
        let n: i64 = c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap_or(0);
        assert_eq!(n, 0, "{t}");
    }
    // And back from B into a fresh copy of A's installs: the same again.
    let back = b_lib.export_pack(&Choice { installs: b[..2].to_vec(), samples: true, glossaries: true, sources: vec![] }).unwrap();
    let (dc, mut c_lib) = lib("C");
    c_lib.import_pack(&back, &a, Conflict::Skip, None).unwrap();
    assert_eq!(personal_view(&c_lib, &a[..2]), va);
    drop((a_lib, b_lib, c_lib, c));
    for d in [da, db, dc] { std::fs::remove_dir_all(&d).unwrap(); }
}

#[test]
fn p44_optional_parts_only_when_ticked_and_sources_only_for_review() {
    let (da, p, a) = library_a("opt");
    let text = p.export_pack(&Choice { installs: a.clone(), ..Default::default() }).unwrap();
    assert!(!text.contains("周会") && !text.contains("固定替换"), "samples and glossaries not ticked");
    let src = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/text/packages/example.tidy.vps")).unwrap();
    let with = p.export_pack(&Choice { installs: a.clone(), sources: vec![("example.tidy".into(), src)], ..Default::default() }).unwrap();
    let (db, mut b) = lib("src");
    let rc = b.import_pack(&with, &[], Conflict::Skip, None).unwrap();
    assert_eq!(rc.sources_for_review, 1);
    assert_eq!((rc.presets, rc.unbound), (0, 1), "nothing installed; the presets wait unbound");
    drop((p, b));
    for d in [da, db] { std::fs::remove_dir_all(&d).unwrap(); }
}

#[test]
fn p44_conflicts_repeats_damage_and_interruption() {
    let (da, a_lib, a) = library_a("conf");
    let text = a_lib.export_pack(&Choice { installs: a.clone(), samples: true, glossaries: true, sources: vec![] }).unwrap();
    let (db, mut b) = lib("conf");
    let bi = vec![w("b-tidy", "example.tidy", "local", TIDY)];
    b.import_pack(&text, &bi, Conflict::Skip, None).unwrap();
    let once = personal_view(&b, &bi);
    let rc = b.import_pack(&text, &bi, Conflict::Skip, None).unwrap();
    assert_eq!(personal_view(&b, &bi), once, "the same pack twice changes nothing");
    assert!(rc.skipped > 0);
    b.import_pack(&text, &bi, Conflict::KeepBoth, None).unwrap();
    assert!(b.presets("b-tidy").unwrap().iter().any(|p| p.name == "会议纪要（导入）"));
    // Version differs: presets kept but must be checked.
    let (dc, mut c) = lib("ver");
    let newer = vec![InstallRef { version: "1.1.0".into(), ..w("c-tidy", "example.tidy", "local", TIDY) }];
    let rc = c.import_pack(&text, &newer, Conflict::Skip, None).unwrap();
    assert_eq!(rc.needs_check, 2);
    assert!(c.presets("c-tidy").unwrap().iter().all(|p| p.state == "check"));
    // Damage and wrong versions are refused before anything is written.
    let (dd, mut dl) = lib("bad");
    let tampered = text.replacen("周会", "周末", 1);
    assert!(matches!(dl.import_pack(&tampered, &bi, Conflict::Skip, None), Err(PackError::Digest(_))));
    let v2 = text.replacen("\"version\":1", "\"version\":2", 1);
    assert_eq!(dl.import_pack(&v2, &bi, Conflict::Skip, None), Err(PackError::Version(2)));
    assert!(matches!(dl.import_pack("{}", &bi, Conflict::Skip, None), Err(PackError::Format(_))));
    assert_eq!(dl.import_pack(&"x".repeat(MAX_BYTES + 1), &bi, Conflict::Skip, None), Err(PackError::TooLarge));
    // A bad reference (with consistent digests) is refused too.
    let mut pj = parse(&text, &ParseOptions::WIRE).unwrap();
    if let Json::Obj(o) = &mut pj {
        let files = o.iter_mut().find(|(k, _)| k == "files").unwrap();
        if let Json::Obj(f) = &mut files.1 { if let Some((_, Json::Arr(ps))) = f.iter_mut().find(|(k, _)| k == "presets") { if let Json::Obj(p0) = &mut ps[0] { p0.iter_mut().find(|(k, _)| k == "script").unwrap().1 = Json::Int(9); } } }
        let files_now = o.iter().find(|(k, _)| k == "files").unwrap().1.clone();
        let man = files_now.as_obj().unwrap().iter().map(|(n, v)| { let t = encode_jcs(v); Json::obj(vec![("name", Json::str(n)), ("sha256", Json::str(cs_contract::sha256_hex(t.as_bytes()))), ("bytes", Json::Int(t.len() as i64))]) }).collect();
        o.iter_mut().find(|(k, _)| k == "manifest").unwrap().1 = Json::Arr(man);
    }
    assert!(matches!(dl.import_pack(&encode_jcs(&pj), &bi, Conflict::Skip, None), Err(PackError::Reference(_))));
    // Interrupted half way: nothing stays.
    let before = personal_view(&dl, &bi);
    for k in 1..=4 { assert!(matches!(dl.import_pack(&text, &bi, Conflict::Skip, Some(k)), Err(PackError::Store(_)))); }
    assert_eq!(personal_view(&dl, &bi), before);
    assert!(dl.unbound_for("example.blanklines").unwrap().is_empty(), "no half set of bindings or bundles");
    drop((a_lib, b, c, dl));
    for d in [da, db, dc, dd] { std::fs::remove_dir_all(&d).unwrap(); }
}

/// A sample pack with nothing sensitive in it, kept for review (ui/test/fixtures/sample.vppack.json).
#[test]
fn p44_sample_pack_is_current() {
    let (da, a_lib, a) = library_a("fx");
    let text = a_lib.export_pack(&Choice { installs: a[..2].to_vec(), samples: true, glossaries: true, sources: vec![] }).unwrap() + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/sample.vppack.json");
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    drop(a_lib);
    std::fs::remove_dir_all(&da).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "sample pack drifted");
}

#[test]
fn p44_files_go_through_a_temporary_name() {
    let (da, p, a) = library_a("file");
    let text = p.export_pack(&Choice { installs: a, ..Default::default() }).unwrap();
    let out = write_pack(&da, "我的工具库.vppack", &text).unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), text);
    assert!(std::fs::read_dir(&da).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".part")));
    drop(p);
    std::fs::remove_dir_all(&da).unwrap();
}

/// X-P46-1: a script with the same id from another source never inherits pack data, in either
/// direction (curated pack row → local install, local pack row → other source with the same digest).
#[test]
fn p44_same_id_from_another_source_inherits_nothing() {
    let (da, a_lib, a) = library_a("src");
    let text = a_lib.export_pack(&Choice { installs: a.clone(), samples: true, glossaries: true, sources: vec![] }).unwrap();
    let (db, mut b_lib) = lib("B-src");
    let b = vec![w("b-tidy", "example.tidy", "private", TIDY), w("b-json", "example.jsonfmt", "local", "x1"), w("b-blank", "example.blanklines", "local", "u1")];
    let rc = b_lib.import_pack(&text, &b, Conflict::Skip, None).unwrap();
    assert_eq!((rc.presets, rc.samples, rc.bindings, rc.aliases, rc.unbound), (0, 0, 0, 0, 3), "{rc:?}");
    for x in &b {
        assert!(b_lib.presets(&x.install).unwrap().is_empty(), "{} got presets", x.script_id);
        assert!(b_lib.samples(&x.install).unwrap().is_empty(), "{} got samples", x.script_id);
    }
    let o = b_lib.order_read().unwrap();
    assert!(o.aliases.is_empty() && o.pins.is_empty(), "{o:?}");
    for id in ["example.tidy", "example.jsonfmt", "example.blanklines"] { assert_eq!(b_lib.unbound_for(id).unwrap().len(), 1, "{id}"); }
    drop((a_lib, b_lib));
    for d in [da, db] { std::fs::remove_dir_all(&d).unwrap(); }
}
