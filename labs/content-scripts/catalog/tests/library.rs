//! Work order 51: preview, install, private identity, update, rollback, revoke, schedule.
mod common;
use common::*;
use cs_catalog::index::{Notices, Release};
use cs_catalog::library::{preview_file, preview_text, Fault, Freshness, Library, Origin, Remove, Why};
use cs_catalog::schedule::{Event, Fetch, Schedule, DAY, INDEX_URL, RETRY};
use cs_contract::json::Json;
use std::path::PathBuf;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-catalog-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d); // P14-01: no dirs left behind
    d
}

fn lib(name: &str, k: &Keys) -> Library { Library::new(&dir(name), "windows", host(&registry()), root(k)) }

struct World { k: Keys, v1: Release, v2: Release, t1: String, t2: String }

/// local.compare 1.0.0 and 1.1.0 (1.1.0 adds a ui permission and a choice setting change).
fn world() -> World {
    let k = keys();
    let reg = registry();
    let t1 = sample("example.translate").replace("\"type\":\"secret\",\"required\":true}]", "\"type\":\"secret\",\"required\":true},{\"key\":\"lang\",\"label\":\"目标语言\",\"type\":\"choice\",\"required\":true,\"options\":[\"en\",\"ja\"],\"default\":\"en\"},{\"key\":\"note\",\"label\":\"备注\",\"type\":\"text\",\"required\":false}]");
    assert!(t1.contains("\"lang\""));
    let v1 = release(&k, &submission(&t1), &reg, &[]);
    let t2 = bump(&t1, "1.0.0", "1.1.0").replace("[\"en\",\"ja\"]", "[\"en\",\"fr\"]").replace("\"permissions\":[", "\"permissions\":[{\"op\":\"ui\"},")
        .replace("async function run(ctx) {", "async function run(ctx) {\n  await ctx.ui.ask({ title: \"确认\", fields: [{ key: \"ok\", label: \"继续\", type: \"boolean\", required: false }] });");
    let pubd = vec![("1.0.0".to_string(), cs_contract::sha256_hex(t1.as_bytes()))];
    let v2 = release(&k, &submission(&t2), &reg, &pubd);
    World { k, v1, v2, t1, t2 }
}

fn entry(lib: &Library, id: &str, v: &str) -> Json { lib.catalog.as_ref().unwrap().entry(SOURCE, id, v).unwrap().clone() }

#[test]
fn preview_runs_nothing_and_private_imports_get_new_identities() {
    // The library crate has no engine to run anything with.
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    assert!(!toml.contains("cs-engine") && !toml.contains("cs-harness") && !toml.contains("rquickjs") && !toml.contains("v8"));
    let k = keys();
    let mut l = lib("identity", &k);
    let t = sample("local.trim");
    let p = preview_text(&t, Origin::Private).unwrap();
    assert_eq!(p.origin.label(), "来源未验证");
    assert!(p.warnings.iter().any(|w| w.contains("不显示精选标记")));
    assert!(p.source.starts_with("// @vpaste-script 1\n"));
    let a = l.install(&p).unwrap();
    let b = l.install(&preview_file(t.as_bytes(), Origin::Private).unwrap()).unwrap();
    assert_ne!(a, b);
    assert_eq!(l.get(&a).unwrap().active.digest, l.get(&b).unwrap().active.digest);
    let high = preview_text(&toolcheck(), Origin::Private).unwrap();
    assert!(high.warnings.iter().any(|w| w.starts_with("高权限")));
    let e = preview_text(&t.replace("copyText", "clipboardAll"), Origin::Private).unwrap_err();
    assert_eq!(e.field.as_deref(), Some("/output"));
    // Text cannot claim to be curated.
    assert_eq!(l.install(&preview_text(&t, Origin::Curated(SOURCE.into())).unwrap()), Err(Why::CuratedOnlyFromCatalog));
}

#[test]
fn replacing_a_private_version_needs_same_id_higher_version_and_a_fresh_confirmation() {
    let k = keys();
    let mut l = lib("replace", &k);
    let t = sample("example.translate");
    let a = l.install(&preview_text(&t, Origin::Local).unwrap()).unwrap();
    l.grant(&a, "process.translate").unwrap();
    l.bind_secret(&a, "token").unwrap();
    let same = preview_text(&t, Origin::Private).unwrap();
    assert_eq!(l.replace_diff(&a, &same), Err(Why::NotNewer));
    let other = preview_text(&sample("local.trim").replace("\"version\":\"1.0.0\"", "\"version\":\"2.0.0\""), Origin::Private).unwrap();
    assert_eq!(l.replace_diff(&a, &other), Err(Why::NotSameId));
    let up = preview_text(&bump(&t, "1.0.0", "1.0.1"), Origin::Private).unwrap();
    let d = l.replace_diff(&a, &up).unwrap();
    let mut stale = d.clone();
    stale.binding = "x".into();
    assert_eq!(l.replace(&a, &up, &stale), Err(Why::ConfirmStale));
    l.replace(&a, &up, &d).unwrap();
    let i = l.get(&a).unwrap();
    assert_eq!((i.active.version.as_str(), i.previous.as_ref().unwrap().version.as_str()), ("1.0.1", "1.0.0"));
    assert!(i.grants.is_empty() && i.secrets.is_empty(), "nothing is inherited");
    assert_eq!(i.origin, Origin::Private, "the chain now carries the new text's origin");
}

#[test]
fn curated_install_checks_the_whole_unit_on_this_host() {
    let w = world();
    let mut l = lib("curated", &w.k);
    let env = sign_catalog(&w.k, 1, &[w.v1.clone(), w.v2.clone()], &Notices::default());
    l.refresh(&env, NOW).unwrap();
    let e1 = entry(&l, "example.translate", "1.0.0");
    assert_eq!(l.install_curated(&e1, b"other bytes", NOW), Err(Why::BytesMismatch));
    let mut lm = lib("curated-macos", &w.k);
    lm.platform = "macos";
    lm.host[1].version = "9.9.9".into();
    lm.refresh(&env, NOW).unwrap();
    let a = l.install_curated(&e1, w.t1.as_bytes(), NOW).unwrap();
    assert_eq!(l.get(&a).unwrap().origin, Origin::Curated(SOURCE.into()));
    // A private text with the same digest is still private and separate.
    let b = l.install(&preview_text(&w.t1, Origin::Private).unwrap()).unwrap();
    assert_eq!(l.get(&b).unwrap().origin, Origin::Private);
    assert_eq!(l.replace_diff(&a, &preview_text(&bump(&w.t1, "1.0.0", "1.0.5"), Origin::Private).unwrap()), Err(Why::CuratedOnlyFromCatalog));
    // A host whose controlled component changed since review: the pdf sample needs it.
    let pdf = release(&w.k, &submission(&sample("example.pdf")), &registry(), &[]);
    let mut lc = lib("component", &w.k);
    lc.host[1].version = "1.1.0".into();
    lc.refresh(&sign_catalog(&w.k, 1, &[pdf], &Notices::default()), NOW).unwrap();
    let ep = entry(&lc, "example.pdf", "1.0.0");
    assert_eq!(lc.install_curated(&ep, sample("example.pdf").as_bytes(), NOW), Err(Why::ComponentChanged));
}

#[test]
fn update_shows_the_difference_switches_atomically_and_keeps_the_previous_version() {
    let w = world();
    let mut l = lib("update", &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let a = l.install_curated(&entry(&l, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW).unwrap();
    l.grant(&a, "process.translate").unwrap();
    l.bind_secret(&a, "token").unwrap();
    l.set(&a, "lang", Json::str("ja")).unwrap();
    l.set(&a, "note", Json::str("keep")).unwrap();
    assert!(l.set(&a, "token", Json::str("x")).is_err(), "secrets are never stored as settings");
    assert!(l.set(&a, "lang", Json::str("de")).is_err());
    let ap = l.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone(), w.v2.clone()], &Notices::default()), NOW + 10).unwrap();
    assert_eq!(ap.offers.len(), 1, "a badge, never a silent install");
    assert_eq!(l.get(&a).unwrap().active.version, "1.0.0");
    let o = ap.offers[0].clone();
    assert_eq!(o.diff.added, vec!["ui".to_string()]);
    assert_eq!(o.diff.reselect, vec!["lang".to_string()], "a removed option must be chosen again");

    // Interrupted after the package is written: still v1, and a restart agrees.
    assert_eq!(l.update(&o, w.t2.as_bytes(), NOW + 20, Fault::AfterPackageWrite), Err(Why::Interrupted));
    assert_eq!(l.get(&a).unwrap().active.version, "1.0.0");
    // Interrupted with the new state half written: restart picks the last complete state.
    assert_eq!(l.update(&o, w.t2.as_bytes(), NOW + 20, Fault::AfterStateTemp), Err(Why::Interrupted));
    let r = Library::recover(&l.dir, "windows", host(&registry()), root(&w.k));
    let ri = r.get(&a).unwrap();
    assert_eq!((ri.active.version.as_str(), ri.grants.len()), ("1.0.0", 1));
    assert!(r.read_package(&ri.active.digest).unwrap().contains("\"version\":\"1.0.0\""));

    l.update(&o, w.t2.as_bytes(), NOW + 30, Fault::None).unwrap();
    let i = l.get(&a).unwrap();
    assert_eq!((i.active.version.as_str(), i.previous.as_ref().unwrap().version.as_str()), ("1.1.0", "1.0.0"));
    assert!(i.grants.is_empty() && i.secrets.is_empty());
    assert_eq!(i.settings.get("note").and_then(Json::as_str), Some("keep"), "compatible settings carry over");
    assert!(i.settings.get("lang").is_none(), "no silent default for a removed option");
    let r = Library::recover(&l.dir, "windows", host(&registry()), root(&w.k));
    assert_eq!(r.get(&a).unwrap().active.version, "1.1.0");
}

#[test]
fn a_newer_v3_does_not_replace_the_v2_being_confirmed_but_a_revocation_voids_it() {
    let w = world();
    let reg = registry();
    let t3 = bump(&w.t2, "1.1.0", "1.2.0");
    let pubd = vec![("1.0.0".to_string(), cs_contract::sha256_hex(w.t1.as_bytes())), ("1.1.0".to_string(), cs_contract::sha256_hex(w.t2.as_bytes()))];
    let v3 = release(&w.k, &submission(&t3), &reg, &pubd);
    let mut l = lib("v3", &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let a = l.install_curated(&entry(&l, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW).unwrap();
    let o = l.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone(), w.v2.clone()], &Notices::default()), NOW).unwrap().offers[0].clone();
    // v3 arrives while the user reads the v2 difference.
    let later = l.refresh(&sign_catalog(&w.k, 3, &[w.v1.clone(), w.v2.clone(), v3.clone()], &Notices::default()), NOW + 5).unwrap();
    assert_eq!(later.offers[0].to, "1.2.0");
    l.update(&o, w.t2.as_bytes(), NOW + 6, Fault::None).unwrap();
    assert_eq!(l.get(&a).unwrap().active.version, "1.1.0");
    assert_eq!(l.offers(NOW + 7)[0].to, "1.2.0", "the next check still offers v3");

    let mut m = lib("v3-revoked", &w.k);
    m.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    m.install_curated(&entry(&m, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW).unwrap();
    let o = m.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone(), w.v2.clone()], &Notices::default()), NOW).unwrap().offers[0].clone();
    let n = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.1.0".into())], ..Default::default() };
    m.refresh(&sign_catalog(&w.k, 3, &[w.v1.clone(), w.v2.clone()], &n), NOW + 5).unwrap();
    assert_eq!(m.update(&o, w.t2.as_bytes(), NOW + 6, Fault::None), Err(Why::Revoked));
}

#[test]
fn rollback_is_its_own_choice_and_never_reuses_grants_or_ignores_revocations() {
    let w = world();
    let mut l = lib("rollback", &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let a = l.install_curated(&entry(&l, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW).unwrap();
    l.grant(&a, "process.translate").unwrap();
    let o = l.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone(), w.v2.clone()], &Notices::default()), NOW).unwrap().offers[0].clone();
    l.update(&o, w.t2.as_bytes(), NOW + 1, Fault::None).unwrap();
    l.grant(&a, "ui").unwrap();
    l.rollback(&a, NOW + 2).unwrap();
    let i = l.get(&a).unwrap();
    assert_eq!(i.active.version, "1.0.0");
    assert!(i.grants.is_empty(), "the old version's grant is not reused");
    assert_eq!(i.deferred.as_deref(), Some("1.1.0"));
    assert_eq!(l.highest, 2, "rollback does not lower the trusted revision");
    assert_eq!(l.offers(NOW + 3)[0].to, "1.1.0", "the next check can still offer it");
    assert!(l.can_start(&a, NOW + 3).is_ok());

    // Rolling back to a revoked release is refused.
    l.update(&l.offers(NOW + 3)[0].clone(), w.t2.as_bytes(), NOW + 4, Fault::None).unwrap();
    let n = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.0.0".into())], ..Default::default() };
    l.refresh(&sign_catalog(&w.k, 3, &[w.v1.clone(), w.v2.clone()], &n), NOW + 5).unwrap();
    assert_eq!(l.rollback(&a, NOW + 6), Err(Why::Revoked));
    assert_eq!(l.get(&a).unwrap().active.version, "1.1.0");
    // Offline after expiry: no curated rollback or start, the state stays checkable.
    assert_eq!(l.rollback(&a, NOW + 30 * 86400), Err(Why::CatalogExpired));
    assert_eq!(l.can_start(&a, NOW + 30 * 86400), Err(Why::CatalogExpired));
    assert!(matches!(l.freshness(NOW + 30 * 86400), Freshness::Expired { .. }));
    let mut p = lib("rollback-none", &w.k);
    let b = p.install(&preview_text(&w.t1, Origin::Private).unwrap()).unwrap();
    assert_eq!(p.rollback(&b, NOW), Err(Why::NoPrevious));
}

#[test]
fn notices_apply_on_receipt_by_strength_and_stop_running_tasks() {
    let w = world();
    let mut l = lib("notices", &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let cur = l.install_curated(&entry(&l, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW).unwrap();
    // A private copy with reordered manifest keys and CRLF: same canonical digest.
    let variant = with(&w.t1, &|m| m.replacen("{\"id\":", "{\"assets\":[],\"id\":", 1).replacen(",\"assets\":[]", "", 1), &|b| b.to_string()).replace('\n', "\r\n");
    let priv_ = l.install(&preview_text(&variant, Origin::Private).unwrap()).unwrap();
    let other = l.install(&preview_text(&sample("local.trim"), Origin::Private).unwrap()).unwrap();
    assert_eq!(l.get(&priv_).unwrap().active.digest, l.get(&cur).unwrap().active.digest);

    // Delisting only: no new installs, the installed copy keeps running.
    let n = Notices { delisted: vec![("example.translate".into(), "1.0.0".into())], ..Default::default() };
    let ap = l.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone()], &n), NOW + 1).unwrap();
    assert!(ap.disabled.is_empty());
    assert!(l.can_start(&cur, NOW + 1).is_ok());
    assert_eq!(l.install_curated(&entry(&l, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW + 1), Err(Why::Delisted));

    // Release revocation: the curated install stops; the private copy is not touched.
    l.start(&cur, NOW + 2).unwrap();
    l.start(&priv_, NOW + 2).unwrap();
    let n = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.0.0".into())], ..Default::default() };
    let ap = l.refresh(&sign_catalog(&w.k, 3, &[w.v1.clone()], &n), NOW + 3).unwrap();
    assert_eq!(ap.stop, vec![cur.clone()]);
    assert_eq!(l.can_start(&cur, NOW + 3), Err(Why::Revoked));
    assert!(l.can_start(&priv_, NOW + 3).is_ok());

    // Content risk disable by canonical digest: every copy, any source, any key order.
    let n = Notices { risk_disabled: vec![w.v1.unit.get("canonicalSha256").and_then(Json::as_str).unwrap().into()], ..Default::default() };
    let ap = l.refresh(&sign_catalog(&w.k, 4, &[w.v1.clone()], &n), NOW + 4).unwrap();
    assert!(ap.stop.contains(&priv_));
    assert_eq!(l.can_start(&priv_, NOW + 4), Err(Why::RiskDisabled));
    assert!(l.can_start(&other, NOW + 4).is_ok(), "other scripts are untouched");
    // An older cached catalog without the notice is refused, so it cannot lift anything.
    assert!(l.refresh(&sign_catalog(&w.k, 3, &[w.v1.clone()], &Notices::default()), NOW + 5).is_err());
    // A newer catalog that merely omits the digest does not lift it either.
    l.refresh(&sign_catalog(&w.k, 5, &[w.v1.clone()], &Notices::default()), NOW + 6).unwrap();
    assert_eq!(l.can_start(&priv_, NOW + 6), Err(Why::RiskDisabled));
    // Only an explicit lift does.
    let n = Notices { lifted: n.risk_disabled.clone(), ..Default::default() };
    l.refresh(&sign_catalog(&w.k, 6, &[w.v1.clone()], &n), NOW + 7).unwrap();
    assert!(l.can_start(&priv_, NOW + 7).is_ok());
}

#[test]
fn sharing_exports_only_the_package_and_reimports_as_private() {
    let k = keys();
    let mut l = lib("share", &k);
    let t = world().t1;
    let a = l.install(&preview_text(&t, Origin::Local).unwrap()).unwrap();
    l.set(&a, "note", Json::str("我的私人备注")).unwrap();
    l.bind_secret(&a, "token").unwrap();
    l.grant(&a, "process.translate").unwrap();
    let text = l.share(&a).unwrap();
    assert_eq!(text, l.read_package(&l.get(&a).unwrap().active.digest).unwrap());
    assert!(!text.contains("我的私人备注") && !text.contains("synthetic") && !text.contains(&l.dir.display().to_string()));
    let b = l.install(&preview_text(&text, Origin::Private).unwrap()).unwrap();
    let bi = l.get(&b).unwrap();
    assert_eq!((bi.origin.clone(), bi.grants.len(), bi.secrets.len()), (Origin::Private, 0, 0));
    let leaky = t.replace("async function run(ctx) {", "async function run(ctx) {\n  const k = \"sk-abcdefghijklmnopqrstuvwx\";");
    let c = l.install(&preview_text(&leaky, Origin::Local).unwrap()).unwrap();
    assert_eq!(l.share(&c), Err(Why::SecretInSource));
}

#[test]
fn removal_is_three_separate_choices_and_waits_for_running_tasks() {
    let k = keys();
    let mut l = lib("remove", &k);
    let a = l.install(&preview_text(&world().t1, Origin::Local).unwrap()).unwrap();
    let b = l.install(&preview_text(&sample("local.trim"), Origin::Local).unwrap()).unwrap();
    l.set(&a, "lang", Json::str("ja")).unwrap();
    l.bind_secret(&a, "token").unwrap();
    l.remove(&a, Remove::Secrets).unwrap();
    assert!(l.get(&a).unwrap().secrets.is_empty() && l.get(&a).unwrap().settings.get("lang").is_some());
    l.remove(&a, Remove::Settings).unwrap();
    assert!(l.get(&a).unwrap().settings.get("lang").is_none());
    l.start(&a, NOW).unwrap();
    assert!(matches!(l.remove(&a, Remove::Script), Err(Why::Disabled(_))));
    l.running.clear();
    l.remove(&a, Remove::Script).unwrap();
    assert!(l.get(&a).is_none() && l.get(&b).is_some());
    l.disable(&b, true).unwrap();
    assert!(matches!(l.can_start(&b, NOW), Err(Why::Disabled(_))));
    l.disable(&b, false).unwrap();
    assert!(l.can_start(&b, NOW).is_ok());
}

#[test]
fn a_corrupted_stored_package_disables_its_install_on_restart() {
    let k = keys();
    let mut l = lib("corrupt", &k);
    let a = l.install(&preview_text(&sample("local.trim"), Origin::Local).unwrap()).unwrap();
    let d = l.get(&a).unwrap().active.digest.clone();
    std::fs::write(l.dir.join("packages").join(format!("{d}.vpscript")), "tampered").unwrap();
    let r = Library::recover(&l.dir, "windows", host(&registry()), root(&k));
    assert!(matches!(r.can_start(&a, NOW), Err(Why::Disabled(_))));
}

struct Recorder(Vec<String>);
impl Fetch for Recorder { fn get(&mut self, url: &str) -> Option<Vec<u8>> { self.0.push(url.into()); None } }

#[test]
fn checks_run_on_allow_daily_once_after_sleep_hourly_after_failure_and_on_reconnect() {
    let mut s = Schedule::new(true);
    assert!(!s.step(0, Event::Tick), "nothing before the user allows the catalog online");
    assert!(s.step(100, Event::Allow));
    assert!(!s.step(101, Event::Manual), "one check at a time");
    s.step(110, Event::Result(true));
    assert!(!s.step(110 + DAY - 1, Event::Tick));
    // Asleep across two due times: one check on resume.
    assert!(s.step(110 + 3 * DAY, Event::Resume));
    assert!(!s.step(110 + 3 * DAY + 1, Event::Tick));
    s.step(110 + 3 * DAY + 2, Event::Result(false));
    assert!(!s.step(110 + 3 * DAY + RETRY, Event::Tick));
    assert!(s.step(110 + 3 * DAY + 2 + RETRY, Event::Tick));
    s.step(110 + 3 * DAY + 2 + RETRY, Event::Offline);
    s.step(110 + 3 * DAY + 3 + RETRY, Event::Result(false));
    assert!(!s.step(110 + 3 * DAY + 10 * RETRY, Event::Tick), "offline waits for the network");
    assert!(s.step(110 + 3 * DAY + 10 * RETRY + 5, Event::Online));
    s.step(110 + 3 * DAY + 10 * RETRY + 6, Event::Result(true));
    assert!(s.step(110 + 3 * DAY + 10 * RETRY + 7, Event::Manual), "manual refresh any time");
    let mut f = Recorder(vec![]);
    f.get(INDEX_URL);
    assert_eq!(f.0, vec![INDEX_URL.to_string()]);
    assert!(!INDEX_URL.contains('?') && !INDEX_URL.contains('#'), "no query: no ids, selections, machine or search words");
}

/// V4 "rollback-revoked" and "no-update": once a verified revocation of the active v1 has
/// arrived, a failed v2 download, going offline or rolling back never restarts v1, and
/// with no new version at all v1 stays disabled too. newStarts counts allowed starts.
#[test]
fn v4_rollback_revoked_and_no_update_stay_disabled() {
    let vs = cs_fixtures::load_vectors(&cs_fixtures::design_dir());
    for id in ["rollback-revoked", "no-update"] {
        let v = cs_fixtures::find(&vs.boundaries, id).clone();
        assert_eq!((v.get("active").and_then(Json::as_str), v.get("expected").and_then(Json::as_str)), (Some("v1"), Some("disabled")), "{id}");
        let w = world();
        let mut l = lib(&format!("v4-{id}"), &w.k);
        l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
        let a = l.install_curated(&entry(&l, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW).unwrap();
        assert!(l.can_start(&a, NOW).is_ok());
        let mut starts = 0;
        for (n, e) in v.get("events").unwrap().as_arr().unwrap().iter().map(|e| e.as_str().unwrap()).enumerate() {
            let now = NOW + 1 + n as i64;
            match e {
                "verifiedRevoke:v1" => {
                    let notice = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.0.0".into())], ..Default::default() };
                    let releases = if id == "rollback-revoked" { vec![w.v1.clone(), w.v2.clone()] } else { vec![w.v1.clone()] };
                    l.refresh(&sign_catalog(&w.k, 2, &releases, &notice), now).unwrap();
                }
                "v2DownloadFails" => {
                    let o = l.offers(now).into_iter().find(|o| o.to == "1.1.0").expect("v2 is offered");
                    assert!(l.update(&o, b"truncated download", now, Fault::None).is_err());
                    assert_eq!(l.get(&a).unwrap().active.version, "1.0.0");
                }
                "noNewVersion" => assert!(l.offers(now).iter().all(|o| o.to != "1.1.0")),
                "offline" => {}
                "rollback:v1" => assert!(l.rollback(&a, now).is_err(), "no rollback path restarts a revoked release"),
                "tryStart:v1" => {}
                other => panic!("{id}: unhandled event {other}"),
            }
            if l.can_start(&a, now).is_ok() { starts += 1; }
        }
        assert_eq!(l.can_start(&a, NOW + 10), Err(Why::Revoked), "{id}");
        assert_eq!(starts, v.get("newStarts").and_then(Json::as_int).unwrap(), "{id}");
    }
}

/// Phase 2 D3: an update confirmed while a task of the old version runs. The running task
/// keeps the exact bytes it started with (C5: a version retires only after its runs end);
/// the next start uses the new version; a restart keeps both packages readable.
#[test]
fn an_update_during_a_running_task_leaves_that_task_on_its_version() {
    let w = world();
    let mut l = lib("update-running", &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let a = l.install_curated(&entry(&l, "example.translate", "1.0.0"), w.t1.as_bytes(), NOW).unwrap();
    let d1 = l.start(&a, NOW + 1).unwrap();
    let ap = l.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone(), w.v2.clone()], &Notices::default()), NOW + 10).unwrap();
    l.update(&ap.offers[0], w.t2.as_bytes(), NOW + 20, Fault::None).unwrap();
    assert_eq!(l.running, vec![(a.clone(), d1.clone())], "the running task is not moved to the new version");
    assert!(l.read_package(&d1).unwrap().contains("\"version\":\"1.0.0\""), "its bytes are still there");
    let d2 = l.start(&a, NOW + 21).unwrap();
    assert_ne!(d1, d2);
    assert!(l.read_package(&d2).unwrap().contains("\"version\":\"1.1.0\""));
    let r = Library::recover(&l.dir, "windows", host(&registry()), root(&w.k));
    assert!(r.running.is_empty(), "a restart continues no task");
    assert!(r.read_package(&d1).is_some() && r.read_package(&d2).is_some());
}

/// P3-05 (mutation M04): the catalog's expiry instant itself is already expired. One second
/// earlier a curated install still verifies; at `expires` it is refused (11-library: an
/// expired catalog installs, updates and starts nothing).
#[test]
fn the_expiry_instant_itself_is_expired() {
    let w = world();
    let mut l = lib("expiry-edge", &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let exp = l.catalog.as_ref().unwrap().expires();
    let e1 = entry(&l, "example.translate", "1.0.0");
    assert_eq!(l.install_curated(&e1, w.t1.as_bytes(), exp), Err(Why::CatalogExpired));
    assert!(l.install_curated(&e1, w.t1.as_bytes(), exp - 1).is_ok());
}

#[test]
fn signed_lifecycle_rechecks_settings_and_isolates_reinstalls() {
    let w = world();
    let mut l = lib("signed-cycle", &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let v1 = entry(&l, "example.translate", "1.0.0");
    let a = l.install_curated(&v1, w.t1.as_bytes(), NOW).unwrap();
    l.grant(&a, "process.translate").unwrap();
    l.bind_secret(&a, "token").unwrap();
    l.set(&a, "note", Json::str("keep")).unwrap();
    let catalog = |rev| sign_catalog(&w.k, rev, &[w.v1.clone(), w.v2.clone()], &Notices::default());
    let stale = l.refresh(&catalog(2), NOW + 1).unwrap().offers.remove(0);
    l.set(&a, "lang", Json::str("ja")).unwrap();
    // The earlier confirmation never showed that this newly saved choice would be lost.
    assert_eq!(l.update(&stale, w.t2.as_bytes(), NOW + 2, Fault::None), Err(Why::ConfirmStale));
    let current = l.refresh(&catalog(3), NOW + 3).unwrap().offers.remove(0);
    assert_eq!(current.diff.reselect, ["lang"]);
    assert_eq!(l.update(&current, w.t2.as_bytes(), NOW + 4, Fault::AfterStateTemp), Err(Why::Interrupted));
    let mut l = Library::recover(&l.dir, "windows", host(&registry()), root(&w.k));
    assert_eq!(l.get(&a).unwrap().grants, ["process.translate"]);
    l.update(&current, w.t2.as_bytes(), NOW + 5, Fault::None).unwrap();
    let i = l.get(&a).unwrap();
    assert!(i.grants.is_empty() && i.secrets.is_empty());
    assert_eq!(i.settings.get("note"), Some(&Json::str("keep")));
    assert!(i.settings.get("lang").is_none());
    l.rollback(&a, NOW + 6).unwrap();
    let i = l.get(&a).unwrap();
    assert_eq!(i.settings.get("lang"), Some(&Json::str("ja")));
    assert!(i.grants.is_empty() && i.secrets.is_empty());
    l.remove(&a, Remove::Script).unwrap();
    let mut l = Library::recover(&l.dir, "windows", host(&registry()), root(&w.k));
    assert!(l.get(&a).is_none());
    let current_v1 = entry(&l, "example.translate", "1.0.0");
    let b = l.install_curated(&current_v1, w.t1.as_bytes(), NOW + 7).unwrap();
    assert_ne!(a, b);
    let i = l.get(&b).unwrap();
    assert!(i.grants.is_empty() && i.secrets.is_empty() && i.settings == Json::Obj(vec![]));
    assert_eq!(l.update(&current, w.t2.as_bytes(), NOW + 8, Fault::None), Err(Why::NotFound));
}
