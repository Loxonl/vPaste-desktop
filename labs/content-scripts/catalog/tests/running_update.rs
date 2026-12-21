//! P10-03: an update while the old version is still running. The order is fixed:
//! a running task holds a reference to the exact version it started on; an update switches
//! only new starts; the task's result is attributed to the version that produced it; a
//! revocation of that old version stops the task even though it is no longer active (and a
//! stopped task cannot deliver late); and the old package bytes are removed only after the
//! last reference (active, kept previous, or a running task) is gone.
mod common;

use common::*;
use cs_catalog::index::{Notices, Release};
use cs_catalog::library::{preview_text, Fault, Library, Origin, Why};
use std::path::Path;

struct W { k: Keys, t: [String; 3], r: [Release; 3] }

fn w() -> W {
    let k = keys();
    let reg = registry();
    let t1 = sample("example.translate");
    let t2 = bump(&t1, "1.0.0", "1.1.0");
    let t3 = bump(&t1, "1.0.0", "1.2.0");
    let d = |t: &str| cs_contract::sha256_hex(t.as_bytes());
    let r1 = release(&k, &submission(&t1), &reg, &[]);
    let r2 = release(&k, &submission(&t2), &reg, &[("1.0.0".into(), d(&t1))]);
    let r3 = release(&k, &submission(&t3), &reg, &[("1.0.0".into(), d(&t1)), ("1.1.0".into(), d(&t2))]);
    W { k, t: [t1, t2, t3], r: [r1, r2, r3] }
}

fn lib(name: &str, k: &Keys) -> Library {
    let d = std::env::temp_dir().join(format!("cs-runupd-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d); // P14-01: no dirs left behind
    Library::new(&d, "windows", host(&registry()), root(k))
}

fn packages(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir.join("packages")).unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}
fn has(dir: &Path, digest: &str) -> bool { dir.join("packages").join(format!("{digest}.vpscript")).exists() }

/// 1.0.0 installed and one task started on it; the catalog now offers `upto` releases.
fn running(name: &str, w: &W) -> (Library, String, String) {
    let mut l = lib(name, &w.k);
    l.refresh(&sign_catalog(&w.k, 1, &w.r[..1], &Notices::default()), NOW).unwrap();
    let e = l.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let a = l.install_curated(&e, w.t[0].as_bytes(), NOW).unwrap();
    let d1 = l.start(&a, NOW + 1).unwrap();
    (l, a, d1)
}

fn update_to(l: &mut Library, w: &W, rev: u64, n: usize, now: i64) -> String {
    let ap = l.refresh(&sign_catalog(&w.k, rev, &w.r[..n], &Notices::default()), now).unwrap();
    let o = ap.offers.iter().find(|o| o.to == ["1.0.0", "1.1.0", "1.2.0"][n - 1]).unwrap().clone();
    l.update(&o, w.t[n - 1].as_bytes(), now + 1, Fault::None).unwrap();
    l.get(&o.install).unwrap().active.digest.clone()
}

#[test]
fn the_result_is_attributed_to_the_version_that_produced_it() {
    let w = w();
    let (mut l, a, d1) = running("attrib", &w);
    let d2 = update_to(&mut l, &w, 2, 2, NOW + 10);
    let n = l.start(&a, NOW + 20).unwrap();
    assert_eq!(n, d2, "a new start runs the new version");
    let old = l.finish(&a, &d1).unwrap();
    assert_eq!((old.version.as_str(), old.digest.as_str()), ("1.0.0", d1.as_str()), "the old task's result says 1.0.0");
    let new = l.finish(&a, &d2).unwrap();
    assert_eq!(new.version, "1.1.0");
    assert!(l.running.is_empty());
    assert!(matches!(l.finish(&a, &d1), Err(Why::NotFound)), "a task finishes once");
}

#[test]
fn finishing_one_task_releases_only_its_own_reference() {
    let w = w();
    let (mut l, a, d1) = running("two", &w);
    let again = l.start(&a, NOW + 2).unwrap();
    assert_eq!(again, d1);
    update_to(&mut l, &w, 2, 2, NOW + 10);
    update_to(&mut l, &w, 3, 3, NOW + 20);
    l.finish(&a, &d1).unwrap();
    assert_eq!(l.running, vec![(a.clone(), d1.clone())], "the other task on 1.0.0 still runs");
    assert!(has(&l.dir, &d1), "its bytes stay while that task runs");
    l.finish(&a, &d1).unwrap();
    assert!(!has(&l.dir, &d1), "1.0.0 is neither active, kept previous nor running: its bytes go");
}

#[test]
fn an_old_package_is_kept_while_a_task_runs_on_it_and_removed_after() {
    let w = w();
    let (mut l, a, d1) = running("cleanup", &w);
    let d2 = update_to(&mut l, &w, 2, 2, NOW + 10);
    let d3 = update_to(&mut l, &w, 3, 3, NOW + 20);
    let i = l.get(&a).unwrap();
    assert_eq!((i.active.digest.as_str(), i.previous.as_ref().unwrap().digest.as_str()), (d3.as_str(), d2.as_str()));
    assert!(has(&l.dir, &d1), "1.0.0 dropped out of the kept previous slot but a task still runs on it");
    let before = packages(&l.dir);
    assert_eq!(before.len(), 3, "{before:?}");
    let f = l.finish(&a, &d1).unwrap();
    assert_eq!(f.version, "1.0.0", "read before cleanup");
    assert_eq!(packages(&l.dir).len(), 2, "1.0.0 is removed once its last task ends");
    assert!(has(&l.dir, &d2) && has(&l.dir, &d3), "the kept previous version stays for rollback");
    l.rollback(&a, NOW + 30).unwrap();
    assert_eq!(l.get(&a).unwrap().active.digest, d2);
}

#[test]
fn a_revoked_old_version_stops_its_task_even_after_the_update() {
    let w = w();
    let (mut l, a, d1) = running("revoke-old", &w);
    let d2 = update_to(&mut l, &w, 2, 2, NOW + 10);
    let d2run = l.start(&a, NOW + 15).unwrap();
    assert_eq!(d2run, d2);
    let notices = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.0.0".into())], ..Notices::default() };
    let ap = l.refresh(&sign_catalog(&w.k, 3, &w.r[..2], &notices), NOW + 20).unwrap();
    assert_eq!(ap.stop, vec![a.clone()], "the task on revoked 1.0.0 stops by the cancel path");
    assert_eq!(l.running, vec![(a.clone(), d2.clone())], "the task on 1.1.0 is not touched");
    assert!(ap.disabled.is_empty(), "the active 1.1.0 is not revoked, the install stays usable");
    assert!(l.can_start(&a, NOW + 21).is_ok());
    assert!(matches!(l.finish(&a, &d1), Err(Why::NotFound)), "a stopped task cannot deliver a late result");
    assert!(matches!(l.rollback(&a, NOW + 22), Err(Why::Revoked)));
}

#[test]
fn a_revoked_active_version_stops_only_tasks_on_that_version() {
    let w = w();
    let (mut l, a, d1) = running("revoke-active", &w);
    let d2 = update_to(&mut l, &w, 2, 2, NOW + 10);
    l.start(&a, NOW + 15).unwrap();
    let notices = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.1.0".into())], ..Notices::default() };
    let ap = l.refresh(&sign_catalog(&w.k, 3, &w.r[..2], &notices), NOW + 20).unwrap();
    assert_eq!(ap.stop, vec![a.clone()]);
    assert_eq!(l.running, vec![(a.clone(), d1.clone())], "the old 1.0.0 task is not revoked and keeps running");
    assert!(matches!(l.can_start(&a, NOW + 21), Err(Why::Revoked)));
    assert!(matches!(l.finish(&a, &d2), Err(Why::NotFound)));
    assert_eq!(l.finish(&a, &d1).unwrap().version, "1.0.0");
}

#[test]
fn a_shared_package_stays_until_its_last_install_is_removed() {
    let w = w();
    let mut l = lib("shared", &w.k);
    let p = preview_text(&sample("local.trim"), Origin::Local).unwrap();
    let a = l.install(&p).unwrap();
    let b = l.install(&p).unwrap();
    let d = l.get(&a).unwrap().active.digest.clone();
    l.remove(&a, cs_catalog::library::Remove::Script).unwrap();
    assert!(has(&l.dir, &d), "install b still uses the same bytes");
    l.start(&b, NOW).unwrap();
    assert!(l.remove(&b, cs_catalog::library::Remove::Script).is_err());
    l.finish(&b, &d).unwrap();
    l.remove(&b, cs_catalog::library::Remove::Script).unwrap();
    assert!(!has(&l.dir, &d), "no install and no task uses it any more");
}

#[test]
fn a_package_left_by_a_failed_switch_is_removed_on_restart() {
    let w = w();
    let (mut l, a, d1) = running("orphan", &w);
    let ap = l.refresh(&sign_catalog(&w.k, 2, &w.r[..2], &Notices::default()), NOW + 10).unwrap();
    let o = ap.offers[0].clone();
    assert!(matches!(l.update(&o, w.t[1].as_bytes(), NOW + 11, Fault::AfterPackageWrite), Err(Why::Interrupted)));
    assert_eq!(packages(&l.dir).len(), 2, "the new bytes were written before the switch failed");
    let r = Library::recover(&l.dir, "windows", host(&registry()), root(&w.k));
    assert_eq!(packages(&r.dir), vec![format!("{d1}.vpscript")], "restart keeps only what the state refers to");
    assert_eq!(r.get(&a).unwrap().active.digest, d1);
    assert!(r.can_start(&a, NOW + 12).is_ok());
}
