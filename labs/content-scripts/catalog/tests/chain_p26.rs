//! P26-03/04: one curated script through a root rotation, a revocation, an old cached
//! catalog, a rollback and restarts, in one library; and what a restart does when the stored
//! rotation record is damaged. Every key and signature is synthetic.
mod common;

use common::*;
use cs_catalog::index::{publish, Notices, Refusal, Release};
use cs_catalog::library::{Fault, Library, Why};
use cs_catalog::sign::{envelope, Key, Role, Root, RootRefusal, ROOT_KIND};
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use std::fmt::Write as _;

fn lib(name: &str, root: Root) -> Library {
    let d = std::env::temp_dir().join(format!("cs-p26-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    Library::new(&d, "windows", host(&registry()), root)
}

fn rotated(k: &Keys, new_catalog: &Key) -> (Root, Json) {
    let r1 = root(k);
    let r2 = Root { version: 2, catalog: Role { keys: vec![new_catalog.public()], threshold: 1 }, ..r1.clone() };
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

fn out(name: &str, rows: &str) {
    if let Ok(d) = std::env::var("CS_P26_OUT") { std::fs::write(std::path::Path::new(&d).join(name), rows).unwrap(); }
}

fn active(l: &Library, a: &str) -> String { l.get(a).unwrap().active.version.clone() }

#[test]
fn p26_rotation_revocation_old_cache_rollback_and_restart_in_one_library() {
    let k = keys();
    let fresh = Key::synthetic("catalog-p26");
    let (t1, r1, t2, r2) = translate(&k);
    let mut log = String::from("步骤\t根版本\t活动版本\t结果\n");
    let mut row = |l: &Library, step: &str, a: &str, res: String| { writeln!(log, "{step}\tv{}\t{}\t{res}", l.root.version, active(l, a)).unwrap(); };

    let mut l = lib("chain", root(&k));
    l.refresh(&signed(&root(&k), &k.catalog[0], 1, &[r1.clone()], &Notices::default()), NOW).unwrap();
    let e = l.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let a = l.install_curated(&e, t1.as_bytes(), NOW).unwrap();
    row(&l, "安装精选 1.0.0", &a, "可启动".into());
    let o = l.refresh(&signed(&root(&k), &k.catalog[0], 2, &[r1.clone(), r2.clone()], &Notices::default()), NOW + 10).unwrap().offers[0].clone();
    l.update(&o, t2.as_bytes(), NOW + 11, Fault::None).unwrap();
    assert_eq!(active(&l, &a), "1.1.0");
    assert!(l.get(&a).unwrap().grants.is_empty() && l.get(&a).unwrap().secrets.is_empty(), "a new version is granted and bound again");
    row(&l, "更新到 1.1.0", &a, "授权与凭据清空，须重绑".into());

    // Rotation: the catalog key that signed revisions 1 and 2 is out.
    let (r2root, env) = rotated(&k, &fresh);
    l.rotate_root(&env).unwrap();
    let by_old = signed(&root(&k), &k.catalog[0], 3, &[r1.clone(), r2.clone()], &Notices::default());
    assert_eq!(l.refresh(&by_old, NOW + 20).err(), Some(Refusal::BadSignature));
    // The old cache stays readable but grants nothing new: no install from it.
    let e1 = l.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let from_cache = l.install_curated(&e1, t1.as_bytes(), NOW + 21);
    assert!(matches!(from_cache, Err(Why::NoCatalog)), "{from_cache:?}");
    assert!(l.can_start(&a, NOW + 21).is_ok(), "what is installed keeps running until a verified catalog says otherwise");
    row(&l, "轮换根；旧目录键签的修订 3", &a, "验签失败；旧缓存不能新装；已装版本照常".into());

    // A catalog under the new root revokes 1.1.0.
    let revoke = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.1.0".into())], ..Notices::default() };
    l.refresh(&signed(&r2root, &fresh, 3, &[r1.clone(), r2.clone()], &revoke), NOW + 30).unwrap();
    assert!(matches!(l.can_start(&a, NOW + 31), Err(Why::Revoked)), "the revoked active version stops");
    l.rollback(&a, NOW + 32).unwrap();
    assert_eq!(active(&l, &a), "1.0.0");
    assert!(l.can_start(&a, NOW + 33).is_ok());
    row(&l, "新根目录撤回 1.1.0，回退", &a, "1.1.0 停止；回退到 1.0.0 可启动".into());
    assert!(matches!(l.rollback(&a, NOW + 34), Err(Why::Revoked)), "forward again to the revoked version is refused");
    assert_eq!(l.refresh(&signed(&r2root, &fresh, 2, &[r1.clone()], &Notices::default()), NOW + 35).err(), Some(Refusal::Rollback));
    row(&l, "再切回 1.1.0；修订 2 重放", &a, "撤回拒绝；修订倒退拒绝".into());

    // Restart with the root that shipped in the app (v1).
    let mut r = Library::recover(&l.dir, "windows", host(&registry()), root(&k));
    assert_eq!(r.root.version, 2);
    assert_eq!(active(&r, &a), "1.0.0");
    assert!(r.can_start(&a, NOW + 40).is_ok());
    assert!(matches!(r.rollback(&a, NOW + 41), Err(Why::Revoked)));
    assert_eq!(r.refresh(&by_old, NOW + 42).err(), Some(Refusal::BadSignature));
    row(&r, "重启（内置根 v1）", &a, "根仍为 v2；1.0.0 可启动；撤回与旧键拒绝都保留".into());
    // An app update that ships root v2 itself: the stored v2 record is simply older, not broken.
    let r3 = Library::recover(&l.dir, "windows", host(&registry()), r2root.clone());
    assert_eq!(r3.root, r2root);
    assert!(r3.can_start(&a, NOW + 43).is_ok());
    row(&r3, "重启（应用自带根 v2）", &a, "存储的 v2 记录不重复应用，照常".into());
    out("p26-trust-chain.tsv", &log);
}

/// P26-04: the stored rotation record is damaged (a flipped signature byte, or the record
/// gone while the library still remembers a newer root). A restart must not fall back to the
/// shipped root and trust the rotated-out catalog key again.
#[test]
fn p26_a_damaged_rotation_record_does_not_bring_back_a_rotated_out_key() {
    let k = keys();
    let (t1, r1, _, _) = translate(&k);
    for (case, damage) in [("signature", 0u8), ("missing", 1u8)] {
        let fresh = Key::synthetic("catalog-p26-damage");
        let mut l = lib(&format!("damage-{case}"), root(&k));
        l.refresh(&signed(&root(&k), &k.catalog[0], 1, &[r1.clone()], &Notices::default()), NOW).unwrap();
        let (r2root, env) = rotated(&k, &fresh);
        l.rotate_root(&env).unwrap();
        l.refresh(&signed(&r2root, &fresh, 2, &[r1.clone()], &Notices::default()), NOW + 10).unwrap();
        let p = l.dir.join("library.json");
        let mut st = parse(&std::fs::read_to_string(&p).unwrap(), &ParseOptions::WIRE).unwrap();
        let Json::Obj(kv) = &mut st else { panic!() };
        for (key, v) in kv.iter_mut() {
            if key != "rootChain" { continue; }
            if damage == 0 {
                let t = encode_jcs(v);
                let at = t.find("\"sig\":\"").expect("a signature") + 7;
                let flip = if &t[at..at + 1] == "0" { "1" } else { "0" };
                *v = parse(&format!("{}{}{}", &t[..at], flip, &t[at + 1..]), &ParseOptions::WIRE).unwrap();
            } else {
                *v = Json::Arr(vec![]);
            }
        }
        std::fs::write(&p, encode_jcs(&st)).unwrap();
        let mut r = Library::recover(&l.dir, "windows", host(&registry()), root(&k));
        // The rotated-out key signs a newer revision: it must not be accepted.
        let by_old = signed(&root(&k), &k.catalog[0], 3, &[r1.clone()], &Notices::default());
        let got = r.refresh(&by_old, NOW + 20);
        assert!(got.is_err(), "{case}: the rotated-out key was trusted again after a restart (root v{})", r.root.version);
        assert_eq!(got.err(), Some(Refusal::TrustChain), "{case}");
        // Nothing curated can be installed or replayed while the chain cannot be verified.
        let e = r.catalog.as_ref().map(|c| c.entry(SOURCE, "example.translate", "1.0.0").unwrap().clone());
        if let Some(e) = e { assert!(matches!(r.install_curated(&e, t1.as_bytes(), NOW + 21), Err(Why::TrustChain)), "{case}"); }
        assert_eq!(r.rotate_root(&env), Err(RootRefusal::TrustChain), "{case}: no rotation on top of an unverified chain");
        assert!(r.trust_broken.is_some(), "{case}: the state says why");
        // Still broken after another restart: the diagnosis is durable.
        let again = Library::recover(&l.dir, "windows", host(&registry()), root(&k));
        assert!(again.trust_broken.is_some(), "{case}: still flagged after another restart");
        // An app update that ships the recorded root (v2) covers the damaged record: intake resumes,
        // under the new key only.
        let mut shipped = Library::recover(&l.dir, "windows", host(&registry()), r2root.clone());
        assert_eq!(shipped.trust_broken, None, "{case}");
        assert_eq!(shipped.refresh(&by_old, NOW + 30).err(), Some(Refusal::BadSignature), "{case}");
        shipped.refresh(&signed(&r2root, &fresh, 3, &[r1.clone()], &Notices::default()), NOW + 31).unwrap();
    }
}
