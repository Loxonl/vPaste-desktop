//! P10-05: synthetic signatures over the whole trust chain on a device. Both reviews bind
//! the same unit (catalog/tests/review.rs); here: a catalog key rotated out by a root
//! rotation is refused at once and after a restart, the cached catalog it signed can no
//! longer install or update anything, a review key rotated out cannot publish, and a
//! revocation is remembered even if a later catalog leaves it out. Every credential is a
//! fake handle, and no export carries a secret handle, a setting's user text or input text.
mod common;

use common::*;
use cs_catalog::index::{publish, Notices, PublishRefusal, Refusal, Release};
use cs_catalog::library::{preview_text, Fault, Library, Origin, Why};
use cs_catalog::review::{human_review, secret_like};
use cs_catalog::sign::{envelope, Key, Role, Root, RootRefusal, ROOT_KIND};
use cs_contract::json::{encode_jcs, Json};

fn lib(name: &str, root: Root) -> Library {
    let d = std::env::temp_dir().join(format!("cs-trust-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d); // P14-01: no dirs left behind
    Library::new(&d, "windows", host(&registry()), root)
}

/// Root v2: the catalog role moves to a fresh key (the old one is treated as compromised).
fn rotated(k: &Keys, new_catalog: &Key, new_review: Option<&Key>) -> (Root, Json) {
    let r1 = root(k);
    let r2 = Root { version: 2, catalog: Role { keys: vec![new_catalog.public()], threshold: 1 },
                    review: new_review.map(|r| Role { keys: vec![r.public()], threshold: 1 }).unwrap_or(r1.review.clone()), ..r1.clone() };
    let env = envelope(ROOT_KIND, r2.to_json(), &[&k.root[0], &k.root[1]]);
    (r2, env)
}

fn translate(k: &Keys) -> (String, Release, String, Release) {
    let reg = registry();
    let t1 = sample("example.translate");
    let t2 = bump(&t1, "1.0.0", "1.1.0");
    let r1 = release(k, &submission(&t1), &reg, &[]);
    let r2 = release(k, &submission(&t2), &reg, &[("1.0.0".into(), cs_contract::sha256_hex(t1.as_bytes()))]);
    (t1, r1, t2, r2)
}

fn signed(r: &Root, by: &Key, rev: u64, rel: &[Release], n: &Notices) -> Json {
    publish(r, &[by], rev, rev - 1, NOW - 60, NOW + 7 * 86400, rel, n).unwrap()
}

#[test]
fn a_catalog_key_rotated_out_is_refused_now_and_after_a_restart() {
    let k = keys();
    let fresh = Key::synthetic("catalog-new-0");
    let (t1, r1, _, _) = translate(&k);
    let mut l = lib("rotate", root(&k));
    l.refresh(&signed(&root(&k), &k.catalog[0], 1, &[r1.clone()], &Notices::default()), NOW).unwrap();
    let (r2, env) = rotated(&k, &fresh, None);
    l.rotate_root(&env).unwrap();
    assert_eq!(l.root.version, 2);
    let by_old = signed(&root(&k), &k.catalog[0], 2, &[r1.clone()], &Notices::default());
    assert_eq!(l.refresh(&by_old, NOW + 10).err(), Some(Refusal::BadSignature), "the old catalog key no longer counts");
    // Restart with the root that shipped in the app (v1): the stored rotation still applies.
    let mut r = Library::recover(&l.dir, "windows", host(&registry()), root(&k));
    assert_eq!(r.root.version, 2);
    assert_eq!(r.refresh(&by_old, NOW + 20).err(), Some(Refusal::BadSignature));
    // The catalog cached from the old key may still stop things, but it cannot install.
    let e = r.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    assert!(matches!(r.install_curated(&e, t1.as_bytes(), NOW + 21), Err(Why::NoCatalog)), "refresh under the new root first");
    let by_new = signed(&r2, &fresh, 2, &[r1.clone()], &Notices::default());
    r.refresh(&by_new, NOW + 30).unwrap();
    let e = r.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    assert!(r.install_curated(&e, t1.as_bytes(), NOW + 31).is_ok());
}

#[test]
fn a_root_rotation_needs_both_thresholds_and_the_next_version_only() {
    let k = keys();
    let fresh = Key::synthetic("catalog-new-1");
    let mut l = lib("rotate-rules", root(&k));
    let (_, env) = rotated(&k, &fresh, None);
    let (r2, _) = rotated(&k, &fresh, None);
    let one_old = envelope(ROOT_KIND, r2.to_json(), &[&k.root[0]]);
    assert_eq!(l.rotate_root(&one_old), Err(RootRefusal::OldRootThreshold));
    assert_eq!(l.root.version, 1, "a refused rotation changes nothing");
    l.rotate_root(&env).unwrap();
    assert_eq!(l.rotate_root(&env), Err(RootRefusal::NotNextVersion), "a replay is refused");
    let r = Library::recover(&l.dir, "windows", host(&registry()), root(&k));
    assert_eq!(r.root, r2);
}

#[test]
fn a_review_key_rotated_out_cannot_publish() {
    let k = keys();
    let fresh_cat = Key::synthetic("catalog-new-2");
    let fresh_rev = Key::synthetic("review-new-2");
    let (_, r1, _, _) = translate(&k);
    let (r2, _) = rotated(&k, &fresh_cat, Some(&fresh_rev));
    assert!(matches!(publish(&r2, &[&fresh_cat], 2, 1, NOW, NOW + 86400, &[r1.clone()], &Notices::default()),
                     Err(PublishRefusal::Review(_, "人工审核签名无效"))), "reviewed by the old review key");
    let again = Release { human: human_review(&r1.unit, "reviewer-b", "2026-12-17", true, &fresh_rev), ..r1.clone() };
    assert!(publish(&r2, &[&fresh_cat], 2, 1, NOW, NOW + 86400, &[again.clone()], &Notices::default()).is_ok());
    assert!(publish(&r2, &[&k.review[0]], 2, 1, NOW, NOW + 86400, &[again], &Notices::default()).is_ok_and(|e| {
        let mut l = lib("review-signs", r2.clone());
        l.refresh(&e, NOW + 1).err() == Some(Refusal::BadSignature)
    }), "a review key never signs the catalog");
}

#[test]
fn a_revocation_is_remembered_when_a_later_catalog_leaves_it_out() {
    let k = keys();
    let (t1, r1, t2, r2) = translate(&k);
    let mut l = lib("revoke-memory", root(&k));
    l.refresh(&sign_catalog(&k, 1, &[r1.clone()], &Notices::default()), NOW).unwrap();
    let e = l.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let a = l.install_curated(&e, t1.as_bytes(), NOW).unwrap();
    let o = l.refresh(&sign_catalog(&k, 2, &[r1.clone(), r2.clone()], &Notices::default()), NOW + 10).unwrap().offers[0].clone();
    l.update(&o, t2.as_bytes(), NOW + 11, Fault::None).unwrap();
    let revoked = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.0.0".into())], ..Notices::default() };
    l.refresh(&sign_catalog(&k, 3, &[r1.clone(), r2.clone()], &revoked), NOW + 20).unwrap();
    assert!(matches!(l.rollback(&a, NOW + 21), Err(Why::Revoked)));
    // A later catalog no longer carries the notice (for example a trimmed index).
    l.refresh(&sign_catalog(&k, 4, &[r1.clone(), r2.clone()], &Notices::default()), NOW + 30).unwrap();
    assert!(matches!(l.rollback(&a, NOW + 31), Err(Why::Revoked)), "a revoked version never comes back");
    let mut r = Library::recover(&l.dir, "windows", host(&registry()), root(&k));
    assert!(matches!(r.rollback(&a, NOW + 32), Err(Why::Revoked)), "and not after a restart either");
    let mut fresh = lib("revoke-memory-2", root(&k));
    fresh.refresh(&sign_catalog(&k, 1, &[r1.clone()], &Notices::default()), NOW).unwrap();
    fresh.refresh(&sign_catalog(&k, 2, &[r1.clone()], &revoked), NOW + 1).unwrap();
    fresh.refresh(&sign_catalog(&k, 3, &[r1.clone()], &Notices::default()), NOW + 2).unwrap();
    let e = fresh.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    assert!(matches!(fresh.install_curated(&e, t1.as_bytes(), NOW + 3), Err(Why::Revoked)));
}

const HANDLE: &str = "kc:synthetic-canary-handle-7f3a";
const SETTING: &str = "CANARY-SETTING-正文-91c2";
const INPUT: &str = "CANARY-CLIPBOARD-正文-5d8e";

#[test]
fn exports_carry_no_secret_handle_setting_text_or_input() {
    let k = keys();
    let (t1, r1, _, _) = translate(&k);
    let mut l = lib("exports", root(&k));
    let env = sign_catalog(&k, 1, &[r1.clone()], &Notices::default());
    l.refresh(&env, NOW).unwrap();
    let e = l.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let a = l.install_curated(&e, t1.as_bytes(), NOW).unwrap();
    l.grant(&a, "process.translate").unwrap();
    l.bind_secret(&a, "token").unwrap();
    let fields = l.get(&a).unwrap().active.manifest.get("settings").and_then(Json::as_arr).unwrap().to_vec();
    let text_key = fields.iter().find(|f| f.get("type").and_then(Json::as_str) == Some("text")).and_then(|f| f.get("key")).and_then(Json::as_str).map(str::to_string);
    if let Some(key) = &text_key { l.set(&a, key, Json::str(SETTING)).unwrap(); }
    // The setting store keeps only a fake handle, and its own export has no handle.
    let dir = l.dir.clone();
    let store = cs_store_free::Probe { dir: dir.clone() };
    let shared = l.share(&a).unwrap();
    let catalog = encode_jcs(&env);
    let rows = encode_jcs(&l.rows(NOW));
    for (name, text) in [("share", &shared), ("catalog", &catalog)] {
        for canary in [HANDLE, SETTING, INPUT, "token\":\"kc:"] { assert!(!text.contains(canary), "{name} carries {canary}"); }
        assert!(!secret_like(text), "{name} looks like it holds a secret");
        assert!(!text.contains("process.translate\",\"granted"), "{name} carries a grant");
    }
    assert!(!rows.contains(HANDLE) && !rows.contains(INPUT), "the page model holds names of bound keys, never handles");
    // A shared text re-imports as a fresh private install with nothing bound or granted.
    let back = l.install(&preview_text(&shared, Origin::Private).unwrap()).unwrap();
    let b = l.get(&back).unwrap();
    assert!(b.grants.is_empty() && b.secrets.is_empty() && b.settings.as_obj().map(|o| o.is_empty()).unwrap_or(true));
    store.check(&[HANDLE, INPUT]);
}

/// The library writes no handle or input anywhere in its own directory either.
mod cs_store_free {
    pub struct Probe { pub dir: std::path::PathBuf }
    impl Probe {
        pub fn check(&self, canaries: &[&str]) {
            let mut stack = vec![self.dir.clone()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() { stack.push(p); continue; }
                    let t = String::from_utf8_lossy(&std::fs::read(&p).unwrap()).into_owned();
                    for c in canaries { assert!(!t.contains(c), "{} holds {c}", p.display()); }
                }
            }
        }
    }
}

/// Shapes of real credentials (not the coarse share-time detector, which also flags
/// synthetic names on purpose): a GitHub token, an AWS key id, a Slack token, a PEM private
/// key with a body, or an `sk-` key of 32+ mixed-case alphanumerics.
fn real_shaped(t: &str) -> Option<String> {
    let b = t.as_bytes();
    let run = |from: usize, ok: &dyn Fn(u8) -> bool| b[from..].iter().take_while(|c| ok(**c)).count();
    for (i, _) in t.char_indices() {
        let rest = &t[i..];
        let hit = if rest.starts_with("ghp_") || rest.starts_with("gho_") { run(i + 4, &|c| c.is_ascii_alphanumeric()) >= 36 }
            else if rest.starts_with("AKIA") { run(i + 4, &|c| c.is_ascii_uppercase() || c.is_ascii_digit()) == 16 }
            else if rest.starts_with("xoxb-") || rest.starts_with("xoxp-") { let n = run(i + 5, &|c| c.is_ascii_digit()); n >= 10 && b.get(i + 5 + n) == Some(&b'-') }
            else if rest.starts_with("-----BEGIN") && rest.lines().next().is_some_and(|l| l.contains("PRIVATE KEY-----")) {
                rest.lines().nth(1).is_some_and(|l| l.len() >= 60 && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/' || c == b'='))
            }
            else if rest.starts_with("sk-") {
                let n = run(i + 3, &|c| c.is_ascii_alphanumeric());
                let w = &b[i + 3..i + 3 + n];
                n >= 32 && w.iter().any(u8::is_ascii_uppercase) && w.iter().any(u8::is_ascii_lowercase) && w.iter().any(u8::is_ascii_digit)
            } else { false };
        if hit { return Some(rest.chars().take(12).collect()); }
    }
    None
}

/// Every credential in this lab is a fake handle: no test, fixture or sample under the lab
/// holds anything shaped like a real key or token.
#[test]
fn the_lab_holds_no_real_looking_secret() {
    let real = "ghp_".to_string() + &"aB3".repeat(12);
    assert!(real_shaped(&real).is_some() && real_shaped("sk-should-not-store").is_none() && real_shaped("kc:synthetic-account-0001").is_none());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
    let mut stack = vec![root.clone()];
    let mut seen = 0;
    let mut hits = vec![];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() { if !["target", "node_modules", ".git"].contains(&name.as_str()) { stack.push(p); } continue; }
            if !["rs", "js", "json", "md", "vpscript", "tsv", "sh", "toml", "txt", "html"].iter().any(|x| name.ends_with(&format!(".{x}"))) { continue; }
            let Ok(t) = std::fs::read_to_string(&p) else { continue };
            seen += 1;
            if let Some(h) = real_shaped(&t) { hits.push(format!("{}: {h}", p.strip_prefix(&root).unwrap().display())); }
        }
    }
    assert!(seen > 100, "{seen}");
    assert!(hits.is_empty(), "real-looking secrets: {hits:?}");
}
