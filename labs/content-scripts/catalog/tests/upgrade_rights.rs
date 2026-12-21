//! P10-02: what a version change does to rights. A grant, a bound account and a user's own
//! "disable" belong to one install and one version: an update or a rollback never carries a
//! grant across, never silently undoes the user's disable, and a change of source is shown in
//! the confirmation. A failed switch keeps the old version with its own rights. (Trust of a
//! high-permission tool record is bound to the package digest in the host: harness/tests/tool.rs
//! `a_version_change_voids_trust_and_shows_what_changed`.)
mod common;

use common::*;
use cs_catalog::index::Notices;
use cs_catalog::library::{preview_text, Fault, Library, Origin, Why};
use cs_contract::json::Json;

struct W { k: Keys, t1: String, t2: String, v1: cs_catalog::index::Release, v2: cs_catalog::index::Release }

fn w() -> W {
    let k = keys();
    let reg = registry();
    let t1 = sample("example.translate");
    let v1 = release(&k, &submission(&t1), &reg, &[]);
    // 1.1.0 asks for one more capability (ui).
    let t2 = bump(&t1, "1.0.0", "1.1.0").replace("\"permissions\":[", "\"permissions\":[{\"op\":\"ui\"},")
        .replace("async function run(ctx) {", "async function run(ctx) {\n  await ctx.ui.ask({ title: \"确认\", fields: [{ key: \"ok\", label: \"继续\", type: \"boolean\", required: false }] });");
    let v2 = release(&k, &submission(&t2), &reg, &[("1.0.0".to_string(), cs_contract::sha256_hex(t1.as_bytes()))]);
    W { k, t1, t2, v1, v2 }
}

fn lib(name: &str, k: &Keys) -> Library {
    let d = std::env::temp_dir().join(format!("cs-rights-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d); // P14-01: no dirs left behind
    Library::new(&d, "windows", host(&registry()), root(k))
}

/// v1 installed, granted and bound; v2 offered.
fn curated(name: &str, w: &W) -> (Library, String, cs_catalog::library::Offer) {
    let mut l = lib(name, &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let e = l.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let a = l.install_curated(&e, w.t1.as_bytes(), NOW).unwrap();
    l.grant(&a, "process.translate").unwrap();
    l.bind_secret(&a, "token").unwrap();
    let o = l.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone(), w.v2.clone()], &Notices::default()), NOW + 10).unwrap().offers[0].clone();
    (l, a, o)
}

#[test]
fn a_wider_update_shows_the_new_capability_and_starts_with_no_grant() {
    let w = w();
    let (mut l, a, o) = curated("wider", &w);

    assert!(o.diff.added[0].contains("ui"), "{:?}", o.diff.added);
    l.update(&o, w.t2.as_bytes(), NOW + 20, Fault::None).unwrap();
    let i = l.get(&a).unwrap();
    assert!(i.grants.is_empty(), "process.translate was granted to 1.0.0 only");
    assert!(i.secrets.is_empty(), "the account is bound again for the new version");
}

#[test]
fn a_failed_switch_keeps_the_old_version_with_its_own_rights() {
    let w = w();
    for fault in [Fault::AfterPackageWrite, Fault::AfterStateTemp] {
        let (mut l, a, o) = curated(&format!("fail-{fault:?}"), &w);
        assert_eq!(l.update(&o, w.t2.as_bytes(), NOW + 20, fault), Err(Why::Interrupted));
        for (who, lib) in [("live", &l), ("restart", &Library::recover(&l.dir, "windows", host(&registry()), root(&w.k)))] {
            let i = lib.get(&a).unwrap();
            assert_eq!((i.active.version.as_str(), i.grants.clone(), i.secrets.clone()), ("1.0.0", vec!["process.translate".to_string()], vec!["token".to_string()]), "{fault:?} {who}");
            assert!(lib.can_start(&a, NOW + 21).is_ok(), "{fault:?} {who}: the old version still runs");
        }
        // The retry starts from the same confirmation and gives the new version no old grant.
        l.update(&o, w.t2.as_bytes(), NOW + 30, Fault::None).unwrap();
        assert!(l.get(&a).unwrap().grants.is_empty());
    }
}

#[test]
fn rollback_does_not_bring_back_the_old_versions_grant() {
    let w = w();
    let (mut l, a, o) = curated("rollback", &w);
    l.update(&o, w.t2.as_bytes(), NOW + 20, Fault::None).unwrap();
    l.grant(&a, "ui").unwrap();
    l.rollback(&a, NOW + 30).unwrap();
    let i = l.get(&a).unwrap();
    assert_eq!(i.active.version, "1.0.0");
    assert!(i.grants.is_empty() && i.secrets.is_empty(), "neither the 1.0.0 grant from before nor the 1.1.0 one");
}

#[test]
fn a_revoked_new_version_stops_and_rollback_starts_without_rights() {
    let w = w();
    let (mut l, a, o) = curated("revoked", &w);
    l.update(&o, w.t2.as_bytes(), NOW + 20, Fault::None).unwrap();
    l.grant(&a, "ui").unwrap();
    l.start(&a, NOW + 21).unwrap();
    let n = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.1.0".into())], ..Default::default() };
    let ap = l.refresh(&sign_catalog(&w.k, 3, &[w.v1.clone(), w.v2.clone()], &n), NOW + 22).unwrap();
    assert_eq!(ap.stop, vec![a.clone()], "the task on the revoked version is stopped");
    assert_eq!(l.can_start(&a, NOW + 23), Err(Why::Revoked));
    l.rollback(&a, NOW + 24).unwrap();
    assert!(l.can_start(&a, NOW + 25).is_ok());
    assert!(l.get(&a).unwrap().grants.is_empty());
}

#[test]
fn the_users_disable_survives_an_update_and_a_rollback() {
    let w = w();
    let (mut l, a, o) = curated("disable", &w);
    l.disable(&a, true).unwrap();
    l.update(&o, w.t2.as_bytes(), NOW + 20, Fault::None).unwrap();
    assert_eq!(l.can_start(&a, NOW + 21), Err(Why::Disabled("用户已禁用".into())), "an update does not enable what the user disabled");
    l.rollback(&a, NOW + 30).unwrap();
    assert_eq!(l.can_start(&a, NOW + 31), Err(Why::Disabled("用户已禁用".into())), "nor does a rollback");
    l.disable(&a, false).unwrap();
    assert!(l.can_start(&a, NOW + 32).is_ok());
}

#[test]
fn a_change_of_source_is_part_of_the_confirmation() {
    let w = w();
    let mut l = lib("source", &w.k);
    let t = sample("local.trim");
    let a = l.install(&preview_text(&t, Origin::Local).unwrap()).unwrap();
    l.grant(&a, "ui").unwrap();
    let p = preview_text(&bump(&t, "1.0.0", "1.0.1"), Origin::Private).unwrap();
    let d = l.replace_diff(&a, &p).unwrap();
    assert_eq!(d.origin, Some(("本机创建".to_string(), "来源未验证".to_string())), "本机创建 → 来源未验证 is shown before replacing");
    l.replace(&a, &p, &d).unwrap();
    let i = l.get(&a).unwrap();
    assert_eq!((i.origin.clone(), i.grants.len()), (Origin::Private, 0));
    // Same source: nothing to show.
    let p2 = preview_text(&bump(&t, "1.0.0", "1.0.2"), Origin::Private).unwrap();
    assert_eq!(l.replace_diff(&a, &p2).unwrap().origin, None);
    // A private copy of a curated script is a separate install with its own (empty) rights.
    let mut c = lib("source-curated", &w.k);
    c.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let p = c.install(&preview_text(&w.t1, Origin::Private).unwrap()).unwrap();
    c.grant(&p, "process.translate").unwrap();
    let e = c.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let q = c.install_curated(&e, w.t1.as_bytes(), NOW).unwrap();
    assert_ne!(p, q);
    assert!(c.get(&q).unwrap().grants.is_empty());
    let _ = Json::Null;
}
