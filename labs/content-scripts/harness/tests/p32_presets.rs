//! P32 (研究 01): named presets, end to end with the real QuickJS-NG child process.
//! One text-tidy script ("文本整理", lab example), two presets: "会议纪要" and "保留代码缩进"
//! (renamed "代码"). Runs freeze their settings once before the start; editing a preset
//! while two runs are in flight changes neither; the next run uses the new revision.
mod common;
use common::*;
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_harness::*;
use cs_personal::presets::{available, PresetError};
use cs_personal::{Experiments, InstallRef, Personal};

fn tidy() -> String { std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/text/packages/example.tidy.vps")).unwrap() }
fn manifest(pkg: &str) -> Json { cs_contract::package::import_text(pkg, &cs_checks::Es2022Strict).unwrap().manifest }
fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn who(install: &str) -> InstallRef { InstallRef { install: install.into(), script_id: "example.tidy".into(), origin: "本机创建".into(), version: "1.0.0".into(), digest: "d1".into() } }
fn personal(tag: &str) -> (std::path::PathBuf, Personal) {
    let d = fresh(tag);
    let p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    (d, p)
}
const NOTES: &str = r#"{"bullet":"dash","collapseBlank":true,"keepIndent":false,"trimLines":true}"#;
const CODE: &str = r#"{"bullet":"none","collapseBlank":false,"keepIndent":true}"#;
const INPUT: &str = "  周会  \n\n\n    fn main() {}\n  行动项：发周报  \n";

/// One real run of the tidy script with a frozen snapshot.
fn run_with(tag: &str, frozen: Option<Json>) -> Outcome {
    let dir = fresh(tag);
    let k = Combo { pkg: tidy(), case: Case::new(tag, INPUT), fault: None, store: StoreFirst::Nothing };
    let (mut l, _) = live_fresh(&dir, &k);
    l.frozen_settings = frozen;
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    std::fs::remove_dir_all(&dir).unwrap();
    o
}

#[test]
fn p32_create_copy_rename_edit_restore_delete() {
    let m = manifest(&tidy());
    assert!(available(&m));
    assert!(!available(&manifest(&cs_examples_k5_trim())), "a script without switches or choices hides the entry");
    let (d, mut p) = personal("p32-crud");
    let w = who("inst-A");
    let notes = p.preset_create(&w, &m, "会议纪要", &j(NOTES)).unwrap();
    let code = p.preset_create(&w, &m, "保留代码缩进", &j(CODE)).unwrap();
    assert_eq!(p.preset_create(&w, &m, "会议纪要", &j("{}")), Err(PresetError::DuplicateName));
    let copy = p.preset_copy(notes, "会议纪要（副本）", &w, &m).unwrap();
    assert_ne!(copy, notes);
    let r = p.preset(code).unwrap().revision;
    p.preset_rename(code, r, "代码").unwrap();
    assert_eq!(p.preset(code).unwrap().name, "代码");
    // A second window that read the old revision is told to read again.
    assert_eq!(p.preset_rename(code, r, "另一个名字"), Err(PresetError::Stale));
    let r = p.preset(copy).unwrap().revision;
    p.preset_edit(copy, r, &m, &j(r#"{"bullet":"none","trimLines":false}"#)).unwrap();
    let c = p.preset(copy).unwrap();
    assert_eq!(encode_jcs(&c.overrides), r#"{"bullet":"none","trimLines":false}"#, "false is kept as a value");
    p.preset_restore(copy, c.revision, Some("trimLines")).unwrap();
    assert_eq!(encode_jcs(&p.preset(copy).unwrap().overrides), r#"{"bullet":"none"}"#, "restored key is unset, not false");
    p.preset_delete(copy).unwrap();
    assert_eq!(p.presets("inst-A").unwrap().iter().map(|x| x.name.clone()).collect::<Vec<_>>(), ["会议纪要", "代码"], "the others stay");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

fn cs_examples_k5_trim() -> String { cs_fixtures::k5_samples(&cs_fixtures::design_dir()).into_iter().find(|s| s.contains("\"id\":\"local.trim\"")).unwrap() }

#[test]
fn p32_only_explicit_safe_switches_and_choices() {
    let m = manifest(&tidy());
    let (d, mut p) = personal("p32-types");
    let w = who("inst-A");
    assert_eq!(p.preset_create(&w, &m, "带标题", &j(r#"{"heading":"周会纪要"}"#)), Err(PresetError::NotAllowed("heading".into())), "free text refused");
    assert_eq!(p.preset_create(&w, &m, "未知", &j(r#"{"account":"a@b"}"#)), Err(PresetError::UnknownKey("account".into())));
    assert_eq!(p.preset_create(&w, &m, "坏选项", &j(r#"{"bullet":"star"}"#)), Err(PresetError::BadValue("bullet".into())));
    assert_eq!(p.preset_create(&w, &m, "坏类型", &j(r#"{"trimLines":"yes"}"#)), Err(PresetError::BadValue("trimLines".into())));
    // A secret field is refused by its declared type, whatever its key is called.
    let secret = j(r#"{"id":"x","settings":[{"key":"mode","label":"令牌","type":"secret","required":false},{"key":"on","label":"开","type":"boolean","required":true,"default":false}]}"#);
    assert_eq!(p.preset_create(&w, &secret, "秘", &j(r#"{"mode":"t"}"#)), Err(PresetError::NotAllowed("mode".into())));
    assert_eq!(p.preset_create(&w, &m, "  ", &j("{}")), Err(PresetError::EmptyName));
    let long40: String = "长".repeat(40);
    assert!(p.preset_create(&w, &m, &long40, &j("{}")).is_ok(), "40 Chinese characters fit");
    assert_eq!(p.preset_create(&w, &m, &"长".repeat(41), &j("{}")), Err(PresetError::NameTooLong));
    assert!(p.preset_create(&w, &m, "空覆写", &j("{}")).is_ok(), "an empty preset is allowed (all from settings)");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p32_frozen_snapshot_runs_and_parallel_edit_does_not_leak() {
    let pkg = tidy();
    let m = manifest(&pkg);
    let (d, mut p) = personal("p32-run");
    let w = who("inst-A");
    let notes = p.preset_create(&w, &m, "会议纪要", &j(NOTES)).unwrap();
    let code = p.preset_create(&w, &m, "代码", &j(CODE)).unwrap();
    let saved = j(r#"{"heading":""}"#);
    let f_notes = p.freeze(&m, &saved, Some(notes), &w).unwrap();
    let f_code = p.freeze(&m, &saved, Some(code), &w).unwrap();
    // Effective values and where each came from.
    assert_eq!(f_notes.sources, [("bullet".into(), "preset"), ("collapseBlank".into(), "preset"), ("heading".into(), "saved"), ("keepIndent".into(), "preset"), ("trimLines".into(), "preset")]);
    assert!(f_code.sources.contains(&("trimLines".into(), "default")));
    // Edit "会议纪要" while both runs are in flight (after their freeze, before their start).
    let r = p.preset(notes).unwrap().revision;
    p.preset_edit(notes, r, &m, &j(r#"{"bullet":"none","collapseBlank":true,"trimLines":true}"#)).unwrap();
    let (a, b) = std::thread::scope(|s| {
        let ta = s.spawn(|| run_with("p32-par-notes", Some(f_notes.values.clone())));
        let tb = s.spawn(|| run_with("p32-par-code", Some(f_code.values.clone())));
        (ta.join().unwrap(), tb.join().unwrap())
    });
    println!("P32\tnotes={:?}\tcode={:?}", a.clipboard.text, b.clipboard.text);
    assert_eq!((a.end.as_str(), b.end.as_str()), ("OK", "OK"));
    assert_eq!(a.clipboard.text, "- 周会\n\n- fn main() {}\n- 行动项：发周报\n", "the in-flight run kept its frozen revision");
    assert_eq!(b.clipboard.text, "  周会\n\n\n    fn main() {}\n  行动项：发周报\n", "indentation kept, blank lines kept");
    // The next run uses the new revision.
    let f2 = p.freeze(&m, &saved, Some(notes), &w).unwrap();
    assert_eq!(f2.preset.unwrap().1, f_notes.preset.unwrap().1 + 1);
    let c = run_with("p32-next", Some(f2.values));
    assert_eq!(c.clipboard.text, "周会\n\nfn main() {}\n行动项：发周报\n");
    // No preset: the script's own settings, as before.
    let plain = run_with("p32-plain", None);
    assert_eq!(plain.clipboard.text, "周会\n\nfn main() {}\n行动项：发周报\n");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p32_version_change_marks_only_affected_presets() {
    let pkg = tidy();
    let old = manifest(&pkg);
    let (d, mut p) = personal("p32-version");
    let w = who("inst-A");
    let notes = p.preset_create(&w, &old, "会议纪要", &j(NOTES)).unwrap();
    let code = p.preset_create(&w, &old, "代码", &j(CODE)).unwrap();
    let trim_only = p.preset_create(&w, &old, "只去空白", &j(r#"{"trimLines":true}"#)).unwrap();
    // 1.1.0: the "dash" option is gone and keepIndent changed purpose.
    let new = manifest(&pkg.replace(r#""options":["none","dash"]"#, r#""options":["none","star"]"#)
        .replace("保留行首缩进", "保留行首缩进并转成空格").replace(r#""version":"1.0.0""#, r#""version":"1.1.0""#));
    let hit = p.presets_on_version("inst-A", &old, &new).unwrap();
    let ids: Vec<i64> = hit.iter().map(|(i, _)| *i).collect();
    println!("P32\tversion\t{hit:?}");
    assert_eq!(ids, [notes, code], "only the affected presets");
    assert!(hit[0].1.iter().any(|r| r.contains("dash")));
    assert!(hit[1].1.iter().any(|r| r.contains("用途")));
    assert_eq!(p.preset(trim_only).unwrap().state, "ok");
    assert!(matches!(p.freeze(&new, &j("{}"), Some(notes), &w), Err(PresetError::NeedsCheck(_))), "no silent fallback");
    assert!(p.freeze(&new, &j("{}"), Some(trim_only), &w).is_ok());
    // Reselect: editing against the new manifest makes it usable again.
    let r = p.preset(notes).unwrap().revision;
    p.preset_edit(notes, r, &new, &j(r#"{"bullet":"star","trimLines":true}"#)).unwrap();
    assert!(p.freeze(&new, &j("{}"), Some(notes), &w).is_ok());
    // Another source or a reinstall has a new install identity and inherits nothing.
    assert!(p.presets("inst-B").unwrap().is_empty());
    assert_eq!(p.freeze(&new, &j("{}"), Some(trim_only), &who("inst-B")), Err(PresetError::NotFound));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p32_restart_write_failure_and_delete_in_use() {
    let pkg = tidy();
    let m = manifest(&pkg);
    let (d, mut p) = personal("p32-restart");
    let w = who("inst-A");
    let notes = p.preset_create(&w, &m, "会议纪要", &j(NOTES)).unwrap();
    let keep = p.preset_create(&w, &m, "保留", &j(CODE)).unwrap();
    drop(p);
    // Restart: everything is read back as saved.
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    assert_eq!(p.presets("inst-A").unwrap().len(), 2);
    // A write that cannot get the lock fails and changes nothing.
    let holder = rusqlite::Connection::open(d.join("history.sqlite")).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let before = p.preset(notes).unwrap();
    assert!(matches!(p.preset_rename(notes, before.revision, "新名字"), Err(PresetError::Store(_))));
    holder.execute_batch("ROLLBACK").unwrap();
    assert_eq!(p.preset(notes).unwrap(), before);
    // Delete a preset a run is holding: the run keeps its frozen copy and finishes.
    let f = p.freeze(&m, &j("{}"), Some(notes), &w).unwrap();
    p.preset_delete(notes).unwrap();
    let o = run_with("p32-deleted-in-use", Some(f.values));
    assert_eq!((o.end.as_str(), o.clipboard.text.as_str()), ("OK", "- 周会\n\n- fn main() {}\n- 行动项：发周报\n"));
    assert_eq!(p.preset(keep).unwrap().name, "保留", "the other preset stays");
    assert_eq!(p.preset_delete(notes), Err(PresetError::NotFound));
    // Off: the entry does not exist.
    p.on = Experiments::none();
    assert_eq!(p.preset_create(&w, &m, "x", &j("{}")), Err(PresetError::Off));
    drop((p, holder));
    std::fs::remove_dir_all(&d).unwrap();
}
