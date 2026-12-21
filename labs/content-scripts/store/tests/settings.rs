//! Work order 25: settings store against V4 settings-all / settings-omitted / removedOption,
//! plus migration, credential references and export.
use cs_contract::json::{encode_jcs, Json};
use cs_fixtures::*;
use cs_store::settings::*;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cs-settings-{}-{name}", std::process::id()));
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
fn perm_mut(m: &mut Json, i: usize) -> &mut Json {
    let Json::Obj(o) = m else { panic!() };
    let Json::Arr(ps) = &mut o.iter_mut().find(|(k, _)| k == "permissions").unwrap().1 else { panic!() };
    &mut ps[i]
}
fn boundary(id: &str) -> Json { find(&load_vectors(&design_dir()).boundaries, id).clone() }
fn manifest() -> Json { boundary("settings-all").get("manifest").unwrap().clone() }
const KC: &str = "kc:synthetic-account-0001";

#[test]
fn settings_all_projection() {
    let b = boundary("settings-all");
    let m = manifest();
    let s = SettingsStore::open(&tmp("all")).unwrap();
    s.save(&m, b.get("user").unwrap()).unwrap();
    for k in b.get("syntheticBound").unwrap().as_arr().unwrap() { s.bind(&m, k.as_str().unwrap(), KC).unwrap(); }
    let got = s.project(&m).unwrap();
    assert_eq!(encode_jcs(&got), encode_jcs(b.get("expectedSettings").unwrap()), "explicit false and optional empty string kept");
    assert!(got.get("token").is_none(), "secrets never reach ctx.settings");
}

#[test]
fn settings_omitted_projection() {
    let b = boundary("settings-omitted");
    let m = manifest();
    let s = SettingsStore::open(&tmp("omitted")).unwrap();
    s.save(&m, b.get("user").unwrap()).unwrap();
    s.bind(&m, "token", KC).unwrap();
    let got = s.project(&m).unwrap();
    assert_eq!(encode_jcs(&got), encode_jcs(b.get("expectedSettings").unwrap()));
    for k in b.get("absent").unwrap().as_arr().unwrap() { assert!(got.get(k.as_str().unwrap()).is_none()); }
}

#[test]
fn unbound_service_is_locked() {
    let b = boundary("settings-all");
    let m = manifest();
    let s = SettingsStore::open(&tmp("locked")).unwrap();
    s.save(&m, b.get("user").unwrap()).unwrap();
    let e = s.project(&m).unwrap_err();
    assert_eq!(e, Blocked::Capability("token".into()));
    assert_eq!(e.code().unwrap().as_str(), b.get("locked").and_then(Json::as_str).unwrap());
    // Even when the secret field is optional, a declared service is a required capability.
    let mut m2 = manifest();
    set(field_mut(&mut m2, "token"), "required", Json::Bool(false));
    assert_eq!(s.project(&m2).unwrap_err(), Blocked::Capability("token".into()));
}

#[test]
fn removed_option_requires_a_new_choice() {
    let r = boundary("settings-all").get("removedOption").unwrap().clone();
    let old = manifest();
    let s = SettingsStore::open(&tmp("removed")).unwrap();
    s.save(&old, &Json::obj(vec![("tone", r.get("previous").unwrap().clone())])).unwrap();
    s.bind(&old, "token", KC).unwrap();
    assert_eq!(s.project(&old).unwrap().get("tone").and_then(Json::as_str), Some("正式"));
    let mut new = manifest();
    set(field_mut(&mut new, "tone"), "options", r.get("options").unwrap().clone());
    set(field_mut(&mut new, "tone"), "default", r.get("default").unwrap().clone());
    assert_eq!(r.get("expect").and_then(Json::as_str), Some("reselect"));
    // The default "自然" exists but must not be applied silently: zero starts until re-picked.
    assert_eq!(s.project(&new).unwrap_err(), Blocked::Reselect("tone".into()));
    assert_eq!(s.project(&new).unwrap_err(), Blocked::Reselect("tone".into()), "still blocked on a second look");
    s.save(&new, &Json::obj(vec![("tone", Json::str("简洁"))])).unwrap();
    assert_eq!(s.project(&new).unwrap().get("tone").and_then(Json::as_str), Some("简洁"));
    assert_eq!(s.status(&new, "token"), CredStatus::Configured, "an unrelated settings change keeps the binding");
}

#[test]
fn type_change_and_removed_field() {
    let m = manifest();
    let s = SettingsStore::open(&tmp("types")).unwrap();
    s.save(&m, &Json::obj(vec![("keepLines", Json::Bool(false)), ("prefix", Json::str("[A]"))])).unwrap();
    s.bind(&m, "token", KC).unwrap();
    let mut m2 = manifest();
    set(field_mut(&mut m2, "keepLines"), "type", Json::str("text"));
    set(field_mut(&mut m2, "keepLines"), "default", Json::str("yes"));
    assert_eq!(s.project(&m2).unwrap_err(), Blocked::Reselect("keepLines".into()), "no silent default after a type change");
    // Drop the prefix field entirely: its value goes, export no longer has it.
    let mut m3 = m2.clone();
    if let Json::Obj(o) = &mut m3 { if let Some((_, Json::Arr(fs))) = o.iter_mut().find(|(k, _)| k == "settings") { fs.retain(|f| f.get("key").and_then(Json::as_str) != Some("prefix")); } }
    s.save(&m3, &Json::obj(vec![("keepLines", Json::str("no"))])).unwrap();
    let got = s.project(&m3).unwrap();
    assert_eq!(encode_jcs(&got), r#"{"keepLines":"no","tone":"自然"}"#);
    assert!(s.export(&m3).get("settings").unwrap().get("prefix").is_none());
}

#[test]
fn save_refuses_secrets_and_undeclared_keys() {
    let m = manifest();
    let s = SettingsStore::open(&tmp("refuse")).unwrap();
    assert_eq!(s.save(&m, &Json::obj(vec![("token", Json::str("sk-synthetic"))])), Err(SaveError::Secret("token".into())));
    assert_eq!(s.save(&m, &Json::obj(vec![("other", Json::str("x"))])), Err(SaveError::Undeclared("other".into())));
    assert_eq!(s.save(&m, &Json::obj(vec![("keepLines", Json::str("false"))])), Err(SaveError::Invalid("keepLines".into())));
    let n: i64 = s.conn.query_row("SELECT COUNT(*) FROM script_settings", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "a refused save writes nothing");
    // Required text that is all whitespace blocks the start.
    let mut m2 = manifest();
    set(field_mut(&mut m2, "prefix"), "required", Json::Bool(true));
    s.save(&m2, &Json::obj(vec![("prefix", Json::str("   "))])).unwrap();
    s.bind(&m2, "token", KC).unwrap();
    assert_eq!(s.project(&m2).unwrap_err(), Blocked::Missing("prefix".into()));
}

#[test]
fn bindings_follow_type_use_service_and_account() {
    let s = SettingsStore::open(&tmp("rebind")).unwrap();
    let m = manifest();
    assert_eq!(s.status(&m, "token"), CredStatus::NotConfigured);
    s.save(&m, &Json::obj(vec![])).unwrap();
    s.bind(&m, "token", KC).unwrap();
    assert_eq!(s.status(&m, "token"), CredStatus::Configured);
    // Service changed on update.
    let mut svc = manifest();
    set(perm_mut(&mut svc, 0), "service", Json::str("translate.other"));
    assert_eq!(s.status(&svc, "token"), CredStatus::NeedsRebind);
    assert_eq!(s.project(&svc).unwrap_err(), Blocked::Capability("token".into()));
    s.bind(&svc, "token", KC).unwrap();
    assert_eq!(s.status(&svc, "token"), CredStatus::Configured, "rebinding is the user's act");
    // Use changed (types widened).
    let mut used = svc.clone();
    set(perm_mut(&mut used, 0), "types", Json::Arr(vec![Json::str("text"), Json::str("files")]));
    assert_eq!(s.status(&used, "token"), CredStatus::NeedsRebind);
    s.bind(&used, "token", KC).unwrap();
    // Account changed in the keychain: never switched automatically.
    s.account_changed("fixture.settings", "token");
    assert_eq!(s.status(&used, "token"), CredStatus::NeedsRebind);
    s.bind(&used, "token", "kc:synthetic-account-0002").unwrap();
    // Type changed away from secret.
    let mut typed = used.clone();
    set(field_mut(&mut typed, "token"), "type", Json::str("text"));
    assert_eq!(s.bind(&typed, "token", KC), Err(BindError::NotSecret("token".into())));
    assert_eq!(s.status(&typed, "token"), CredStatus::NeedsRebind);
}

#[test]
fn one_secret_cannot_serve_two_services() {
    let s = SettingsStore::open(&tmp("shared")).unwrap();
    let mut m = manifest();
    let mut p2 = perm_mut(&mut m, 0).clone();
    set(&mut p2, "service", Json::str("translate.other"));
    if let Json::Obj(o) = &mut m { if let Some((_, Json::Arr(ps))) = o.iter_mut().find(|(k, _)| k == "permissions") { ps.push(p2); } }
    assert_eq!(s.bind(&m, "token", KC), Err(BindError::SharedAcrossServices("token".into())));
    assert_eq!(s.status(&m, "token"), CredStatus::NotConfigured);
}

#[test]
fn export_has_no_credentials_and_survives_reopen() {
    let path = tmp("export");
    let m = manifest();
    {
        let s = SettingsStore::open(&path).unwrap();
        s.save(&m, &Json::obj(vec![("keepLines", Json::Bool(false)), ("prefix", Json::str(""))])).unwrap();
        s.bind(&m, "token", KC).unwrap();
    }
    let s = SettingsStore::open(&path).unwrap();
    let e = s.export(&m);
    let text = encode_jcs(&e);
    assert!(!text.contains(KC) && !text.contains("kc:") && !text.contains("token"), "{text}");
    assert_eq!(encode_jcs(e.get("settings").unwrap()), r#"{"keepLines":false,"prefix":""}"#);
    assert_eq!(e.get("settingsRevision").and_then(Json::as_str).unwrap(), revision(&m));
    assert_eq!(encode_jcs(&s.project(&m).unwrap()), r#"{"keepLines":false,"prefix":"","tone":"自然"}"#);
    // The database file itself holds only the reference, never a secret value.
    let n: i64 = s.conn.query_row("SELECT COUNT(*) FROM credential_refs", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}
