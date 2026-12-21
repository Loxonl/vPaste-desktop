//! P43: data and storage view, clean-ups, uninstall and reinstall.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_personal::glossary::{e, Target};
use cs_personal::inventory::*;
use cs_personal::{Experiments, InstallRef, Personal};
use cs_store::settings::{for_install, SettingsStore};

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn tidy_m() -> Json {
    let t = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/text/packages/example.tidy.vps")).unwrap();
    let line = t.lines().nth(1).unwrap().trim_start_matches("// @manifest ");
    j(line)
}
fn who(install: &str, origin: &str, digest: &str) -> InstallRef { InstallRef { install: install.into(), script_id: "example.tidy".into(), origin: origin.into(), version: "1.0.0".into(), digest: digest.into() } }

struct Lib { d: std::path::PathBuf, p: Personal, w: InstallRef, other: InstallRef, g: i64 }
fn setup(tag: &str) -> Lib {
    let d = std::env::temp_dir().join(format!("cs-p43-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("history.sqlite");
    let mut p = Personal::open(&path, Experiments::all()).unwrap();
    let w = who("inst-a", "local", "d1");
    let other = InstallRef { install: "inst-b".into(), script_id: "example.dedupe".into(), ..w.clone() };
    let m = tidy_m();
    SettingsStore::open(&path).unwrap().save(&for_install(&m, "inst-a"), &j(r#"{"bullet":"dash"}"#)).unwrap();
    let pre = p.preset_create(&w, &m, "会议纪要", &j(r#"{"bullet":"dash"}"#)).unwrap();
    p.sample_create(&w, Some(pre), "多行", "  周会\n", "- 周会\n").unwrap();
    p.sample_create(&w, None, "空行", "a\n\n\nb\n", "a\n\nb\n").unwrap();
    p.sample_create(&other, None, "别的工具", "x\nx\n", "x\n").unwrap();
    let g = p.glossary_create("固定替换", &[e("周会", "周例会")]).unwrap();
    p.glossary_bind(g, &Target::Tool("inst-a".into())).unwrap();
    p.glossary_bind(g, &Target::Preset(pre)).unwrap();
    p.glossary_bind(g, &Target::Tool("inst-b".into())).unwrap();
    Lib { d, p, w, other, g }
}

#[test]
fn p43_inventory_by_category_shared_counted_once() {
    let l = setup("inv");
    let inv = l.p.inventory(&l.w).unwrap();
    let cat = |c: &str| inv.items.iter().find(|i| i.category == c).unwrap().clone();
    assert_eq!(cat("普通设置").count, 1);
    assert_eq!((cat("常用动作").count, cat("我的样例").count), (1, 2));
    assert_eq!(cat("缓存").note, "无：本轮没有脚本缓存，也不新增缓存接口");
    assert_eq!(cat("凭据绑定").note, "未绑定");
    assert_eq!(cat("凭据绑定").bytes, None, "no invented size");
    assert_eq!(inv.shared.len(), 1, "the glossary bound twice to this tool is listed once");
    assert_eq!(inv.shared[0].3, 1, "one binding elsewhere");
    let own: usize = inv.items.iter().filter_map(|i| i.bytes).sum();
    assert_eq!(inv.own_bytes, own);
    assert!(inv.items.iter().all(|i| i.category != "词表引用" || i.bytes.is_none()), "shared bytes not added to the tool's own total");
    drop(l.p);
    std::fs::remove_dir_all(&l.d).unwrap(); // X-P43-1: the library directory was left behind
}

#[test]
fn p43_cleanups_plan_first_and_keep_everything_else() {
    let mut l = setup("clean");
    // Clearing the cache keeps samples.
    let p = l.p.clean_plan(&l.w, Action::ClearCache, 0).unwrap();
    assert_eq!(l.p.clean(&l.w, &p, false), Ok(0));
    assert_eq!(l.p.samples("inst-a").unwrap().len(), 2);
    // Deleting presets keeps glossaries (only the preset's binding goes) and samples.
    let p = l.p.clean_plan(&l.w, Action::DeletePresets, 1).unwrap();
    assert_eq!(p.objects, ["常用动作“会议纪要”"]);
    assert!(!p.recoverable);
    assert_eq!(p.in_flight, 1);
    l.p.clean(&l.w, &p, false).unwrap();
    assert!(l.p.glossary(l.g).is_ok());
    assert_eq!(l.p.glossary_bindings(l.g).unwrap(), vec![Target::Tool("inst-a".into()), Target::Tool("inst-b".into())]);
    assert_eq!(l.p.samples("inst-a").unwrap().len(), 2, "samples stay; the one that used the preset falls back to defaults");
    assert!(l.p.samples("inst-a").unwrap().iter().all(|s| s.preset.is_none()));
    // A stale plan is refused and the fresh one is returned.
    let p = l.p.clean_plan(&l.w, Action::DeleteSamples, 0).unwrap();
    l.p.sample_create(&l.w, None, "新的", "a", "a").unwrap();
    assert!(matches!(l.p.clean(&l.w, &p, false), Err(CleanError::Stale(ref n)) if n.objects.len() == 3));
    // A failure reports failure and changes nothing.
    let p = l.p.clean_plan(&l.w, Action::DeleteSamples, 0).unwrap();
    assert!(matches!(l.p.clean(&l.w, &p, true), Err(CleanError::Failed(_))));
    assert_eq!(l.p.samples("inst-a").unwrap().len(), 3);
    // Unbinding glossaries leaves the glossary and other tools' bindings.
    let p = l.p.clean_plan(&l.w, Action::UnbindGlossaries, 0).unwrap();
    l.p.clean(&l.w, &p, false).unwrap();
    assert_eq!(l.p.glossary_bindings(l.g).unwrap(), vec![Target::Tool("inst-b".into())]);
    // Reset settings: only this install's.
    let p = l.p.clean_plan(&l.w, Action::ResetSettings, 0).unwrap();
    assert_eq!(l.p.clean(&l.w, &p, false), Ok(1));
    // Counts after a restart are the same; the other tool is untouched.
    let before = l.p.inventory(&l.w).unwrap();
    drop(l.p);
    let p2 = Personal::open(&l.d.join("history.sqlite"), Experiments::all()).unwrap();
    assert_eq!(p2.inventory(&l.w).unwrap(), before);
    assert_eq!(p2.samples(&l.other.install).unwrap().len(), 1);
    drop(p2);
    std::fs::remove_dir_all(&l.d).unwrap();
}

#[test]
fn p43_in_flight_runs_keep_what_they_froze() {
    let mut l = setup("inflight");
    let frozen = l.p.glossary_freeze("inst-a", None).unwrap();
    let p = l.p.clean_plan(&l.w, Action::UnbindGlossaries, 1).unwrap();
    l.p.clean(&l.w, &p, false).unwrap();
    assert_eq!(frozen.apply("周会").unwrap().0, "周例会", "the running task finishes with its frozen glossary");
    assert!(l.p.glossary_freeze("inst-a", None).unwrap().glossaries.is_empty(), "the next run has none");
    drop(l.p);
    std::fs::remove_dir_all(&l.d).unwrap();
}

#[test]
fn p43_uninstall_keeps_unbound_data_and_only_the_same_identity_gets_it_back() {
    let mut l = setup("uninst");
    let bundle = l.p.uninstall(&l.w, true).unwrap().unwrap();
    assert!(l.p.samples("inst-a").unwrap().is_empty() && l.p.presets("inst-a").unwrap().is_empty());
    assert_eq!(l.p.glossary_bindings(l.g).unwrap(), vec![Target::Tool("inst-b".into())], "other tools' bindings stay");
    assert_eq!(l.p.unbound_for("example.tidy").unwrap().len(), 1);
    // A stranger with the same id: refused.
    for (o, dg) in [("private", "d1x"), ("curated:别的来源", "d1")] {
        assert_eq!(l.p.relink(bundle, &who("inst-x", o, dg), true), Err(RelinkError::OtherSource), "{o}");
    }
    // The same local script, changed code: only with the user's word.
    let back = who("inst-c", "local", "d2");
    assert_eq!(l.p.relink(bundle, &back, false), Err(RelinkError::NeedsConfirmation));
    assert_eq!(l.p.relink(bundle, &back, true), Ok((1, 2)));
    assert_eq!(l.p.samples("inst-c").unwrap().len(), 2);
    assert_eq!(l.p.presets("inst-c").unwrap()[0].state, "check", "relinked presets are checked first");
    assert_eq!(l.p.glossary_bindings(l.g).unwrap().len(), 3, "the tool and its preset bound again");
    assert!(l.p.unbound_for("example.tidy").unwrap().is_empty());
    // Uninstall without keeping: gone; nothing unbound.
    let w2 = who("inst-c", "local", "d2");
    assert_eq!(l.p.uninstall(&w2, false).unwrap(), None);
    assert!(l.p.unbound_for("example.tidy").unwrap().is_empty());
    drop(l.p);
    std::fs::remove_dir_all(&l.d).unwrap();
}

#[test]
fn p43_cleaning_leaves_history_and_ledgers_alone_and_writes_no_log() {
    let mut l = setup("ledgers");
    let c = rusqlite::Connection::open(l.d.join("history.sqlite")).unwrap();
    let count = |t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap();
    let before: Vec<i64> = ["records", "start_markers", "task_journal", "action_journal"].iter().map(|t| count(t)).collect();
    let tables_before: i64 = c.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0)).unwrap();
    for a in [Action::DeleteSamples, Action::DeletePresets, Action::UnbindGlossaries, Action::ResetSettings, Action::ClearCache] {
        let p = l.p.clean_plan(&l.w, a, 0).unwrap();
        l.p.clean(&l.w, &p, false).unwrap();
    }
    assert_eq!(["records", "start_markers", "task_journal", "action_journal"].iter().map(|t| count(t)).collect::<Vec<_>>(), before);
    assert_eq!(c.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).unwrap(), tables_before, "no clean-up log table");
    // No row anywhere still holds a deleted sample's text.
    let hits: i64 = c.query_row("SELECT count(*) FROM pl_unbound WHERE body LIKE '%周会%'", [], |r| r.get(0)).unwrap();
    assert_eq!(hits, 0);
    drop((c, l.p));
    std::fs::remove_dir_all(&l.d).unwrap();
}

#[test]
fn p43_view_fixture_is_current() {
    let l = setup("fx");
    let plans: Vec<Plan> = [Action::ResetSettings, Action::UnbindCredentials, Action::DeletePresets, Action::DeleteSamples, Action::UnbindGlossaries, Action::ClearCache]
        .iter().map(|a| l.p.clean_plan(&l.w, *a, if *a == Action::UnbindGlossaries { 1 } else { 0 }).unwrap()).collect();
    let fx = to_json(&l.p.inventory(&l.w).unwrap(), &plans);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/inventory.json");
    let text = cs_contract::json::encode_jcs(&fx) + "\n";
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    drop(l.p);
    std::fs::remove_dir_all(&l.d).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "inventory.json drifted");
}
