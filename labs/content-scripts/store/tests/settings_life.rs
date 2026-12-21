//! P10-04: settings over a script's life, on throwaway databases. Defaults are never frozen
//! into storage, invalid values (entered or found damaged on disk) never reach a start, a
//! failed write leaves the last complete state, a rollback brings back that version's own
//! values (design 11-library: "准备独立配置快照", A18/E10 "回退设置冲突"), and every
//! script — including two installs of the same id — has its own values and bindings
//! (08-privacy S5: isolated by install identity; A18: reinstall never restores a binding).
use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, Json};
use cs_fixtures::*;
use cs_store::settings::*;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cs-setlife-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    cs_fixtures::remove_at_end(&dir); // P14-01: no dirs left behind
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("settings.sqlite")
}
fn set(m: &mut Json, k: &str, v: Json) {
    if let Json::Obj(o) = m { if let Some(e) = o.iter_mut().find(|(x, _)| x == k) { e.1 = v; } else { o.push((k.into(), v)); } }
}
fn field_mut<'a>(m: &'a mut Json, key: &str) -> &'a mut Json {
    let Json::Obj(o) = m else { panic!() };
    let Json::Arr(fs) = &mut o.iter_mut().find(|(k, _)| k == "settings").unwrap().1 else { panic!() };
    fs.iter_mut().find(|f| f.get("key").and_then(Json::as_str) == Some(key)).unwrap()
}
fn drop_field(m: &mut Json, key: &str) {
    if let Json::Obj(o) = m { if let Some((_, Json::Arr(fs))) = o.iter_mut().find(|(k, _)| k == "settings") { fs.retain(|f| f.get("key").and_then(Json::as_str) != Some(key)); } }
}
fn manifest() -> Json { find(&load_vectors(&design_dir()).boundaries, "settings-all").get("manifest").unwrap().clone() }
fn with_id(id: &str) -> Json { let mut m = manifest(); set(&mut m, "id", Json::str(id)); m }
const KC: &str = "kc:synthetic-account-0001";
fn obj(kv: &[(&str, Json)]) -> Json { Json::Obj(kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()) }
fn ready(s: &SettingsStore, m: &Json) { s.bind(m, "token", KC).unwrap(); }

#[test]
fn a_default_is_used_but_never_stored() {
    let s = SettingsStore::open(&tmp("default")).unwrap();
    let m = manifest();
    s.save(&m, &obj(&[])).unwrap();
    ready(&s, &m);
    assert_eq!(s.project(&m).unwrap().get("tone").and_then(Json::as_str), Some("自然"));
    assert!(s.export(&m).get("settings").unwrap().get("tone").is_none(), "an untouched default is not a stored choice");
    // The next version changes the default: an untouched field follows it.
    let mut m2 = manifest();
    set(field_mut(&mut m2, "tone"), "default", Json::str("正式"));
    assert_eq!(s.project(&m2).unwrap().get("tone").and_then(Json::as_str), Some("正式"));
    // A choice equal to the old default is the user's own and beats the new default.
    s.save(&m2, &obj(&[("tone", Json::str("自然"))])).unwrap();
    assert_eq!(s.project(&m2).unwrap().get("tone").and_then(Json::as_str), Some("自然"));
    assert_eq!(encode_jcs(s.export(&m2).get("settings").unwrap()), r#"{"tone":"自然"}"#);
}

#[test]
fn an_invalid_value_in_one_save_stores_nothing_from_that_save() {
    let s = SettingsStore::open(&tmp("invalid")).unwrap();
    let m = manifest();
    s.save(&m, &obj(&[("prefix", Json::str("[A]"))])).unwrap();
    let r = s.save(&m, &obj(&[("prefix", Json::str("[B]")), ("tone", Json::str("不存在"))]));
    assert_eq!(r, Err(SaveError::Reselect("tone".into())));
    assert_eq!(encode_jcs(s.export(&m).get("settings").unwrap()), r#"{"prefix":"[A]"}"#, "the valid half of a refused save is not kept");
}

#[test]
fn a_damaged_stored_row_blocks_the_start_instead_of_crashing() {
    let s = SettingsStore::open(&tmp("damaged")).unwrap();
    let m = manifest();
    s.save(&m, &obj(&[("prefix", Json::str("[A]"))])).unwrap();
    ready(&s, &m);
    s.conn.execute("UPDATE script_settings SET ordinary='{\"prefix\":' WHERE 1", []).unwrap();
    let b = s.project(&m).unwrap_err();
    assert!(matches!(b, Blocked::Store(_)), "{b:?}");
    assert_eq!(b.code(), Some(Code::StoreFailed));
    // A stored value of the wrong type (written by an older host) is a new choice, not a crash.
    s.conn.execute("UPDATE script_settings SET ordinary='{\"keepLines\":\"false\"}' WHERE 1", []).unwrap();
    assert_eq!(s.project(&m).unwrap_err(), Blocked::Invalid("keepLines".into()));
    // Saving again repairs it.
    s.save(&m, &obj(&[("keepLines", Json::Bool(true))])).unwrap();
    assert_eq!(s.project(&m).unwrap().get("keepLines"), Some(&Json::Bool(true)));
}

#[test]
fn a_write_that_fails_midway_keeps_the_last_complete_state() {
    let s = SettingsStore::open(&tmp("midway")).unwrap();
    let m = manifest();
    s.save(&m, &obj(&[("prefix", Json::str("[A]")), ("tone", Json::str("正式"))])).unwrap();
    ready(&s, &m);
    // The update changes the service (the binding must be redone) and drops "正式".
    let mut m2 = manifest();
    if let Json::Obj(o) = &mut m2 { if let Some((_, Json::Arr(ps))) = o.iter_mut().find(|(k, _)| k == "permissions") { set(&mut ps[0], "service", Json::str("translate.other")); } }
    set(field_mut(&mut m2, "tone"), "options", Json::Arr(vec![Json::str("自然"), Json::str("简洁")]));
    s.conn.execute_batch("CREATE TRIGGER synthetic_fail BEFORE UPDATE ON script_settings BEGIN SELECT RAISE(ABORT, 'synthetic disk error'); END;").unwrap();
    let b = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.project(&m2))).expect("a storage error is an answer, not a crash");
    assert!(matches!(b, Err(Blocked::Store(_))), "{b:?}");
    assert!(matches!(s.save(&m, &obj(&[("prefix", Json::str("[B]"))])), Err(SaveError::Store(_))));
    s.conn.execute_batch("DROP TRIGGER synthetic_fail;").unwrap();
    assert_eq!(s.status(&m, "token"), CredStatus::Configured, "the half-done migration marked nothing");
    assert_eq!(encode_jcs(&s.project(&m).unwrap()), r#"{"keepLines":true,"prefix":"[A]","tone":"正式"}"#);
    // Retried after the fault: the migration now applies as a whole.
    assert_eq!(s.project(&m2).unwrap_err(), Blocked::Reselect("tone".into()));
    assert_eq!(s.status(&m2, "token"), CredStatus::NeedsRebind);
}

#[test]
fn a_rollback_brings_back_that_versions_own_values() {
    let s = SettingsStore::open(&tmp("rollback")).unwrap();
    let v1 = manifest();
    s.save(&v1, &obj(&[("keepLines", Json::Bool(false)), ("prefix", Json::str("[A]")), ("tone", Json::str("正式"))])).unwrap();
    ready(&s, &v1);
    // v2: keepLines becomes text, prefix is dropped, "正式" is no longer offered.
    let mut v2 = manifest();
    set(field_mut(&mut v2, "keepLines"), "type", Json::str("text"));
    set(field_mut(&mut v2, "keepLines"), "default", Json::str("yes"));
    drop_field(&mut v2, "prefix");
    set(field_mut(&mut v2, "tone"), "options", Json::Arr(vec![Json::str("自然"), Json::str("简洁")]));
    assert_eq!(s.migrate(&v2).unwrap(), vec!["keepLines".to_string(), "tone".to_string()]);
    s.save(&v2, &obj(&[("keepLines", Json::str("no")), ("tone", Json::str("简洁"))])).unwrap();
    assert!(s.project(&v2).is_ok());
    // Back to v1: its own snapshot, not v2's values and not silent defaults.
    assert_eq!(encode_jcs(&s.project(&v1).unwrap()), r#"{"keepLines":false,"prefix":"[A]","tone":"正式"}"#);
    // Forward again: v2's own values (kept as the other snapshot), nothing to re-pick.
    assert_eq!(encode_jcs(&s.project(&v2).unwrap()), r#"{"keepLines":"no","tone":"简洁"}"#);
}

#[test]
fn a_rollback_never_brings_back_a_binding() {
    let s = SettingsStore::open(&tmp("rollback-bind")).unwrap();
    let v1 = manifest();
    s.save(&v1, &obj(&[])).unwrap();
    ready(&s, &v1);
    let mut v2 = manifest();
    if let Json::Obj(o) = &mut v2 { if let Some((_, Json::Arr(ps))) = o.iter_mut().find(|(k, _)| k == "permissions") { set(&mut ps[0], "service", Json::str("translate.other")); } }
    assert_eq!(s.status(&v2, "token"), CredStatus::NeedsRebind);
    assert_eq!(s.status(&v1, "token"), CredStatus::NeedsRebind, "going back does not re-arm the old binding");
}

#[test]
fn different_scripts_never_see_each_others_values() {
    let s = SettingsStore::open(&tmp("isolation")).unwrap();
    let (a, b) = (with_id("fixture.a"), with_id("fixture.b"));
    s.save(&a, &obj(&[("prefix", Json::str("[A]"))])).unwrap();
    s.save(&b, &obj(&[("prefix", Json::str("[B]"))])).unwrap();
    ready(&s, &a);
    assert_eq!(s.status(&b, "token"), CredStatus::NotConfigured);
    assert_eq!(s.project(&a).unwrap().get("prefix").and_then(Json::as_str), Some("[A]"));
    s.clear(&a).unwrap();
    s.unbind(&a).unwrap();
    assert!(s.export(&a).get("settings").unwrap().as_obj().unwrap().is_empty());
    assert_eq!(s.status(&a, "token"), CredStatus::NotConfigured);
    assert_eq!(encode_jcs(s.export(&b).get("settings").unwrap()), r#"{"prefix":"[B]"}"#, "clearing one script touches no other");
}

#[test]
fn two_installs_of_the_same_id_are_separate_and_a_reinstall_starts_empty() {
    let s = SettingsStore::open(&tmp("installs")).unwrap();
    let curated = for_install(&manifest(), "inst-0001");
    let copy = for_install(&manifest(), "inst-0002");
    s.save(&curated, &obj(&[("prefix", Json::str("[精选]"))])).unwrap();
    ready(&s, &curated);
    assert_eq!(s.status(&copy, "token"), CredStatus::NotConfigured, "a private copy never uses the curated install's account");
    assert!(s.export(&copy).get("settings").unwrap().as_obj().unwrap().is_empty());
    assert_eq!(s.export(&curated).get("id").and_then(Json::as_str), Some("fixture.settings"), "export shows the script id, not the local install");
    assert!(!encode_jcs(&s.export(&curated)).contains("inst-0001"));
    // Remove the curated install entirely, then install the same script again (a new identity).
    s.forget(&curated).unwrap();
    let again = for_install(&manifest(), "inst-0003");
    assert_eq!(s.status(&again, "token"), CredStatus::NotConfigured, "A18: a reinstall does not restore the binding");
    assert!(s.export(&again).get("settings").unwrap().as_obj().unwrap().is_empty());
    let n: i64 = s.conn.query_row("SELECT COUNT(*) FROM script_settings WHERE script_id LIKE 'inst-0001%'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "nothing of the removed install is left");
}

#[test]
fn a_package_cannot_carry_the_hosts_install_scope() {
    let text = cs_fixtures::k5_samples(&design_dir()).into_iter().next().unwrap();
    let forged = text.replacen("// @manifest {", "// @manifest {\"$install\":\"inst-0001\",", 1);
    assert_ne!(forged, text);
    assert!(cs_contract::package::import_text(&text, &cs_contract::package::StructuralOnly).is_ok());
    assert!(cs_contract::package::import_text(&forged, &cs_contract::package::StructuralOnly).is_err(), "the scope key is the host's alone");
}
