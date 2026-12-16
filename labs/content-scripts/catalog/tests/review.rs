//! Work order 50: the review gate, signed reviews and the signed index.
mod common;
use common::*;
use cs_catalog::index::{accept, publish, Notices, PublishRefusal, Refusal};
use cs_catalog::review::{human_review, unit_digest, Check, Verdict};
use cs_catalog::sign::{envelope, rotate, Key, Role, Root, RootRefusal, ROOT_KIND};
use cs_contract::json::Json;

fn rejected(v: &Verdict) -> Vec<(Check, Option<String>, &'static str)> {
    match v { Verdict::Rejected(f) => f.iter().map(|x| (x.check, x.field.clone(), x.reason)).collect(), _ => panic!("expected rejection, got {v:?}") }
}
fn quarantined(v: &Verdict) -> Vec<&'static str> {
    match v { Verdict::Quarantined(f) => f.iter().map(|x| x.reason).collect(), _ => panic!("expected quarantine, got {v:?}") }
}
fn reasons(v: &Verdict) -> Vec<&'static str> { rejected(v).into_iter().map(|x| x.2).collect() }

#[test]
fn the_six_samples_pass_every_automatic_gate() {
    let reg = registry();
    for t in samples() {
        match run_gate(&submission(&t), &reg, &[]) {
            Verdict::Passed { unit, record, .. } => {
                assert_eq!(record.get("unit").and_then(Json::as_str), Some(unit_digest(&unit).as_str()));
                assert_eq!(unit.get("rawSha256").and_then(Json::as_str).unwrap().len(), 64);
            }
            v => panic!("{}: {v:?}", &t[..80]),
        }
    }
}

#[test]
fn high_tier_and_any_command_are_never_listed() {
    let r = reasons(&run_gate(&submission(&toolcheck()), &registry(), &[]));
    assert!(r.contains(&"高权限脚本不收录") && r.contains(&"任意命令不收录") && r.contains(&"外部工具不收录"), "{r:?}");
    // Renaming the tool as a converter does not help.
    let renamed = sample("local.trim").replace("\"dependencies\":[]", "\"dependencies\":[{\"key\":\"myconvert\",\"kind\":\"converter\",\"platform\":\"both\",\"version\":\"1.0.0\"}]");
    let r = reasons(&run_gate(&submission(&renamed), &registry(), &[]));
    assert!(r.contains(&"不是宿主登记的转换器，改名无效"), "{r:?}");
    // An approved adapter key declared as a converter is not a converter either.
    let adapter = renamed.replace("myconvert", "adapter.document");
    let r = reasons(&run_gate(&submission(&adapter), &registry(), &[]));
    assert!(r.contains(&"不是宿主登记的转换器，改名无效") || r.contains(&"格式不合规"), "{r:?}");
}

#[test]
fn format_failures_name_the_field() {
    let bad = sample("local.trim").replace("\"output\":\"copyText\"", "\"output\":\"clipboardAll\"");
    let v = rejected(&run_gate(&submission(&bad), &registry(), &[]));
    assert_eq!(v[0].0, Check::Format);
    assert_eq!(v[0].1.as_deref(), Some("/output"));
    let sdk = sample("local.trim").replace("\"sdk\":\"1.0\"", "\"sdk\":\"1.9\"");
    assert!(reasons(&run_gate(&submission(&sdk), &registry(), &[])).contains(&"宿主不支持该 SDK"));
    let mut s = submission(&sample("local.trim"));
    s.notes.retain(|(k, _)| *k != "withdrawContact");
    let v = rejected(&run_gate(&s, &registry(), &[]));
    assert_eq!(v[0].1.as_deref(), Some("notes/withdrawContact"));
}

#[test]
fn versions_only_go_up_and_never_swap_bytes() {
    let t = sample("local.trim");
    let raw = cs_contract::sha256_hex(t.as_bytes());
    let pubd = vec![("1.0.0".to_string(), raw)];
    let changed = t.replace("async function run(ctx) {", "async function run(ctx) {\n  // note");
    assert!(reasons(&run_gate(&submission(&changed), &registry(), &pubd)).contains(&"同一版本不能换包，请递增版本"));
    let lower = bump(&sample("local.trim"), "1.0.0", "0.9.0");
    assert!(reasons(&run_gate(&submission(&lower), &registry(), &pubd)).contains(&"版本必须高于已发布版本"));
    assert!(reasons(&run_gate(&submission(&t), &registry(), &pubd)).contains(&"该版本已发布"));
    assert!(matches!(run_gate(&submission(&bump(&t, "1.0.0", "1.0.1")), &registry(), &pubd), Verdict::Passed { .. }));
}

#[test]
fn permissions_must_match_the_calls() {
    let undeclared = sample("local.trim").replace("async function run(ctx) {", "async function run(ctx) {\n  await ctx.ui.ask({ title: \"x\", fields: [] });");
    assert!(reasons(&run_gate(&submission(&undeclared), &registry(), &[])).contains(&"有未声明调用"));
    let unused = sample("local.trim").replace("\"permissions\":[]", "\"permissions\":[{\"op\":\"ui\"}]");
    assert!(reasons(&run_gate(&submission(&unused), &registry(), &[])).contains(&"声明的权限没有实际调用"));
    let alias = sample("local.trim").replace("async function run(ctx) {", "async function run(ctx) {\n  const c = ctx;");
    assert!(reasons(&run_gate(&submission(&alias), &registry(), &[])).contains(&"能力引用无法静态核对"));
}

#[test]
fn services_must_be_registered_for_their_purpose() {
    let unknown = sample("example.translate").replace("translate.demo", "translate.other");
    assert!(reasons(&run_gate(&submission(&unknown), &registry(), &[])).contains(&"未知服务用途"));
    let mut reg = registry();
    reg.services[0].op = "mail.send";
    assert!(reasons(&run_gate(&submission(&sample("example.translate")), &reg, &[])).contains(&"收件与处理服务混用"));
}

#[test]
fn secrets_private_paths_and_obfuscation_are_refused() {
    let secret = sample("local.trim").replace("async function run(ctx) {", "async function run(ctx) {\n  const token = \"Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MA\";");
    assert!(reasons(&run_gate(&submission(&secret), &registry(), &[])).contains(&"疑似硬编码秘密"));
    let path = sample("local.trim").replace("async function run(ctx) {", "async function run(ctx) {\n  const p = \"/Users/someone/notes.txt\";");
    assert!(reasons(&run_gate(&submission(&path), &registry(), &[])).contains(&"含本机私有路径"));
    let long = format!("async function run(ctx) {{\n  const z = \"{}\";", "a b".repeat(400));
    let obf = sample("local.trim").replace("async function run(ctx) {", &long);
    assert!(reasons(&run_gate(&submission(&obf), &registry(), &[])).contains(&"代码不可审计"));
}

#[test]
fn source_doubts_quarantine_instead_of_listing() {
    let mut s = submission(&sample("local.trim"));
    s.license = "Proprietary".into();
    assert_eq!(quarantined(&run_gate(&s, &registry(), &[])), vec!["许可证不在可分发清单"]);
    let mut s = submission(&sample("local.trim"));
    s.public_source = b"something else".to_vec();
    assert_eq!(quarantined(&run_gate(&s, &registry(), &[])), vec!["公开源码不能重现分发字节"]);
    let mut reg = registry();
    reg.components[1].reviewed = false;
    assert_eq!(quarantined(&run_gate(&submission(&sample("example.pdf")), &reg, &[])), vec!["受控转换组件未登记或未审"]);
    let mut reg = registry();
    reg.components.clear();
    assert_eq!(quarantined(&run_gate(&submission(&sample("example.crop")), &reg, &[])), vec!["受控转换组件未登记或未审"]);
}

#[test]
fn trial_records_must_be_complete_isolated_and_bound() {
    let s = submission(&sample("local.trim"));
    let reg = registry();
    let h = cs_catalog::review::History { published: &[] };
    let pkg = cs_contract::package::import_bytes(&s.raw, &cs_checks::Es2022Strict).unwrap();
    let d = unit_digest(&cs_catalog::review::unit(&s, &pkg, &reg));
    let mut t = trial(&d);
    // Drop "cancel".
    if let Json::Obj(o) = &mut t { if let Some((_, Json::Arr(c))) = o.iter_mut().find(|(k, _)| k == "cases") { c.retain(|x| x.get("category").and_then(Json::as_str) != Some("cancel")); } }
    assert!(reasons(&cs_catalog::review::gate(&s, &reg, &h, &t, "g")).contains(&"合成试验缺少必测类别"));
    let net = Json::obj([("unit", Json::str(d.clone())), ("environment", Json::obj([("network", Json::Bool(true)), ("realClipboard", Json::Bool(false)), ("secrets", Json::Bool(false))])), ("cases", Json::Arr(vec![]))]);
    assert!(reasons(&cs_catalog::review::gate(&s, &reg, &h, &net, "g")).contains(&"合成试验环境不隔离"));
    assert!(reasons(&cs_catalog::review::gate(&s, &reg, &h, &trial("0".repeat(64).as_str()), "g")).contains(&"合成试验不是针对本受审单元"));
}

#[test]
fn every_release_needs_both_reviews_of_the_same_unit() {
    let k = keys();
    let reg = registry();
    let v1 = release(&k, &submission(&sample("local.trim")), &reg, &[]);
    let r = root(&k);
    assert!(publish(&r, &[&k.catalog[0]], 1, 0, NOW, NOW + 86400, &[v1.clone()], &Notices::default()).is_ok());

    // An update that only changes the description still needs its own review.
    let t2 = bump(&sample("local.trim"), "1.0.0", "1.0.1").replace("\"description\":\"", "\"description\":\"新版：");
    let pubd = vec![("1.0.0".to_string(), v1.unit.get("rawSha256").and_then(Json::as_str).unwrap().to_string())];
    let Verdict::Passed { unit, record, package } = run_gate(&submission(&t2), &reg, &pubd) else { panic!() };
    let reuse_old = cs_catalog::index::Release { unit: unit.clone(), auto: record.clone(), human: v1.human.clone(), author: "author-a".into(), manifest: package.manifest.clone(), reviewed_at: "x".into() };
    assert_eq!(publish(&r, &[&k.catalog[0]], 2, 1, NOW, NOW + 86400, &[v1.clone(), reuse_old], &Notices::default()),
               Err(PublishRefusal::Review("local.trim".into(), "人工审核不是针对本受审单元")));

    let rel = |human: Json, author: &str| cs_catalog::index::Release { unit: unit.clone(), auto: record.clone(), human, author: author.into(), manifest: package.manifest.clone(), reviewed_at: "x".into() };
    let pubr = |x| publish(&r, &[&k.catalog[0]], 2, 1, NOW, NOW + 86400, &[x], &Notices::default()).err();
    assert_eq!(pubr(rel(human_review(&unit, "author-a", "d", true, &k.review[0]), "author-a")), Some(PublishRefusal::Review("local.trim".into(), "审核人不能是作者")));
    assert_eq!(pubr(rel(human_review(&unit, "r", "d", false, &k.review[0]), "a")), Some(PublishRefusal::Review("local.trim".into(), "人工审核未通过")));
    assert_eq!(pubr(rel(human_review(&unit, "r", "d", true, &k.catalog[0]), "a")), Some(PublishRefusal::Review("local.trim".into(), "人工审核签名无效")));
    let mut wrong_auto = rel(human_review(&unit, "r", "d", true, &k.review[0]), "a");
    wrong_auto.auto = v1.auto.clone();
    assert_eq!(pubr(wrong_auto), Some(PublishRefusal::Review("local.trim".into(), "自动记录不是针对本受审单元")));
    assert_eq!(pubr(rel(human_review(&unit, "r", "d", true, &k.review[1]), "a")), None);
}

#[test]
fn any_changed_byte_or_component_voids_the_old_review() {
    let k = keys();
    let reg = registry();
    let v1 = release(&k, &submission(&sample("example.pdf")), &reg, &[]);
    // Same script, manifest keys reordered: canonical digest equal, raw digest different.
    let t = sample("example.pdf");
    let reordered = with(&t, &|m| m.replacen("{\"id\":", "{\"assets\":[],\"id\":", 1).replacen(",\"assets\":[]", "", 1), &|b| b.to_string());
    let Verdict::Passed { unit, package, .. } = run_gate(&submission(&reordered), &reg, &[]) else { panic!() };
    assert_eq!(unit.get("canonicalSha256"), v1.unit.get("canonicalSha256"));
    assert_ne!(unit_digest(&unit), unit_digest(&v1.unit));
    assert!(package.digest == v1.unit.get("canonicalSha256").and_then(Json::as_str).unwrap());
    // The converter component changes; the script does not.
    let mut reg2 = registry();
    reg2.components[1].version = "1.1.0".into();
    let Verdict::Passed { unit: u2, .. } = run_gate(&submission(&t), &reg2, &[]) else { panic!() };
    assert_ne!(unit_digest(&u2), unit_digest(&v1.unit));
    let r = root(&k);
    let stale = cs_catalog::index::Release { unit: u2, ..v1.clone() };
    assert!(publish(&r, &[&k.catalog[0]], 1, 0, NOW, NOW + 86400, &[stale], &Notices::default()).is_err());
}

#[test]
fn roles_are_separate_and_root_rotates_by_threshold() {
    let k = keys();
    let r1 = root(&k);
    // A key in two roles is refused.
    let mut j = r1.to_json();
    if let Json::Obj(o) = &mut j { if let Some((_, roles)) = o.iter_mut().find(|(x, _)| x == "roles") {
        *roles = Json::obj([("catalog", Role { keys: vec![k.root[0].public()], threshold: 1 }.to_json()), ("review", r1.review.to_json()), ("root", r1.root.to_json())]);
    } }
    assert!(Root::from_json(&j).is_none());

    let new_keys: Vec<Key> = (0..3).map(|i| Key::synthetic(&format!("root-new-{i}"))).collect();
    let r2 = Root { version: 2, root: Role { keys: new_keys.iter().map(Key::public).collect(), threshold: 2 }, ..r1.clone() };
    let only_old = envelope(ROOT_KIND, r2.to_json(), &[&k.root[0], &k.root[1]]);
    assert_eq!(rotate(&r1, &only_old), Err(RootRefusal::NewRootThreshold));
    let one_old = envelope(ROOT_KIND, r2.to_json(), &[&k.root[0], &new_keys[0], &new_keys[1]]);
    assert_eq!(rotate(&r1, &one_old), Err(RootRefusal::OldRootThreshold));
    let both = envelope(ROOT_KIND, r2.to_json(), &[&k.root[0], &k.root[2], &new_keys[0], &new_keys[2]]);
    assert_eq!(rotate(&r1, &both), Ok(r2.clone()));
    let skip = Root { version: 3, ..r2.clone() };
    assert_eq!(rotate(&r1, &envelope(ROOT_KIND, skip.to_json(), &[&k.root[0], &k.root[2], &new_keys[0], &new_keys[2]])), Err(RootRefusal::NotNextVersion));
}

#[test]
fn devices_refuse_bad_catalogs_and_keep_the_last_trusted_one() {
    let k = keys();
    let r = root(&k);
    let rel = vec![release(&k, &submission(&sample("local.trim")), &registry(), &[])];
    let c5 = publish(&r, &[&k.catalog[0]], 5, 4, NOW - 60, NOW + 86400, &rel, &Notices::default()).unwrap();
    let cur = accept(&r, &c5, 0, None, NOW, None).unwrap();
    assert_eq!(cur.revision(), 5);
    let c4 = publish(&r, &[&k.catalog[0]], 4, 3, NOW - 60, NOW + 86400, &rel, &Notices::default()).unwrap();
    assert_eq!(accept(&r, &c4, 5, Some(NOW), NOW + 10, Some(&cur)).err(), Some(Refusal::Rollback));
    let same_rev_other = publish(&r, &[&k.catalog[0]], 5, 4, NOW - 30, NOW + 86400, &rel, &Notices::default()).unwrap();
    assert_eq!(accept(&r, &same_rev_other, 5, Some(NOW), NOW + 10, Some(&cur)).err(), Some(Refusal::Rollback));
    assert!(accept(&r, &c5, 5, Some(NOW), NOW + 10, Some(&cur)).is_ok());
    let by_review_key = publish(&r, &[&k.review[0]], 6, 5, NOW - 60, NOW + 86400, &rel, &Notices::default()).unwrap();
    assert_eq!(accept(&r, &by_review_key, 5, Some(NOW), NOW + 10, Some(&cur)).err(), Some(Refusal::BadSignature));
    let mut tampered = publish(&r, &[&k.catalog[0]], 6, 5, NOW - 60, NOW + 86400, &rel, &Notices::default()).unwrap();
    if let Json::Obj(o) = &mut tampered { if let Some((_, Json::Obj(b))) = o.iter_mut().find(|(x, _)| x == "signed") { b.retain(|(x, _)| x != "revoked"); b.push(("revoked".into(), Json::Arr(vec![]))); if let Some((_, v)) = b.iter_mut().find(|(x, _)| x == "expires") { *v = Json::Int(NOW + 999_999); } } }
    assert_eq!(accept(&r, &tampered, 5, Some(NOW), NOW + 10, Some(&cur)).err(), Some(Refusal::BadSignature));
    let old = publish(&r, &[&k.catalog[0]], 7, 6, NOW - 7200, NOW - 3600, &rel, &Notices::default()).unwrap();
    assert_eq!(accept(&r, &old, 5, Some(NOW - 7200), NOW, Some(&cur)).err(), Some(Refusal::Expired));
    let c8 = publish(&r, &[&k.catalog[0]], 8, 7, NOW - 60, NOW + 86400, &rel, &Notices::default()).unwrap();
    assert_eq!(accept(&r, &c8, 5, Some(NOW + 3600), NOW, Some(&cur)).err(), Some(Refusal::Clock));
    let future = publish(&r, &[&k.catalog[0]], 9, 8, NOW + 7200, NOW + 86400, &rel, &Notices::default()).unwrap();
    assert_eq!(accept(&r, &future, 5, Some(NOW - 60), NOW, Some(&cur)).err(), Some(Refusal::Clock));
}

#[test]
fn signing_is_offline_and_registration_free() {
    // The catalog is a plain signed document: verifying it needs only the preinstalled
    // root, no account or network. The index carries no user data.
    let k = keys();
    let rel = vec![release(&k, &submission(&sample("local.compare")), &registry(), &[])];
    let c = sign_catalog(&k, 1, &rel, &Notices::default());
    let text = cs_contract::json::encode_jcs(&c);
    for word in ["user", "account", "machine", "email", "token"] { assert!(!text.contains(&format!("\"{word}")), "{word}"); }
    let e = &c.get("signed").unwrap().get("entries").unwrap().as_arr().unwrap()[0];
    for k in ["author", "reviewer", "reviewedAt", "license", "sourceRevision", "platforms", "capabilities", "components", "services", "rawSha256", "canonicalSha256"] {
        assert!(e.get(k).is_some(), "{k}");
    }
    let _ = Key::synthetic("unused");
}

/// The catalog the library page (52) is built against, written by the real gate and
/// publisher. `CS_UI_FIXTURES=write` refreshes it; otherwise it must match. With
/// `CS_EVIDENCE_DIR`, the gate outcomes are also written as evidence (prefix 50).
#[test]
fn library_ui_fixture_and_gate_evidence() {
    let k = keys();
    let reg = registry();
    let mut rels: Vec<cs_catalog::index::Release> = samples().iter().map(|t| release(&k, &submission(t), &reg, &[])).collect();
    let t = sample("local.trim");
    let t11 = bump(&t, "1.0.0", "1.1.0").replace("\"description\":\"", "\"description\":\"（1.1）");
    rels.push(release(&k, &submission(&t11), &reg, &[("1.0.0".into(), cs_contract::sha256_hex(t.as_bytes()))]));
    let n = Notices { revoked: vec![(SOURCE.into(), "example.mail".into(), "1.0.0".into())], delisted: vec![("local.compare".into(), "1.0.0".into())], ..Default::default() };
    let env = sign_catalog(&k, 3, &rels, &n);
    let json = cs_contract::json::encode_jcs(&env) + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("ui/test/fixtures/catalog.json");
    let path = std::env::var("CARGO_MANIFEST_DIR").map(|d| std::path::Path::new(&d).join("../ui/test/fixtures/catalog.json")).unwrap_or(path);
    if std::env::var("CS_UI_FIXTURES").as_deref() == Ok("write") { std::fs::write(&path, &json).unwrap(); }
    assert_eq!(std::fs::read_to_string(&path).expect("ui/test/fixtures/catalog.json (CS_UI_FIXTURES=write)"), json, "the library UI fixture is out of date");

    if let Ok(dir) = std::env::var("CS_EVIDENCE_DIR") {
        let mut rows = vec!["case\tverdict\tdetail".to_string()];
        let mut add = |name: &str, v: Verdict| {
            let (verdict, detail) = match v {
                Verdict::Passed { unit, .. } => ("passed", unit_digest(&unit)),
                Verdict::Rejected(f) => ("rejected", f.iter().map(|x| format!("{}{}", x.field.clone().map(|f| format!("{f} ")).unwrap_or_default(), x.reason)).collect::<Vec<_>>().join("; ")),
                Verdict::Quarantined(f) => ("quarantined", f.iter().map(|x| x.reason).collect::<Vec<_>>().join("; ")),
            };
            rows.push(format!("{name}\t{verdict}\t{detail}"));
        };
        for t in samples() { let id = t.split("\"id\":\"").nth(1).unwrap().split('"').next().unwrap().to_string(); add(&id, run_gate(&submission(&t), &reg, &[])); }
        add("me.toolcheck(high)", run_gate(&submission(&toolcheck()), &reg, &[]));
        add("undeclared-ui", run_gate(&submission(&t.replace("async function run(ctx) {", "async function run(ctx) {\n  await ctx.ui.ask({ title: \"x\", fields: [] });")), &reg, &[]));
        add("same-version-new-bytes", run_gate(&submission(&t.replace("async function run(ctx) {", "async function run(ctx) {\n  // x")), &reg, &[("1.0.0".into(), cs_contract::sha256_hex(t.as_bytes()))]));
        let mut s = submission(&t); s.license = "Proprietary".into();
        add("license", run_gate(&s, &reg, &[]));
        let mut r2 = registry(); r2.components[1].reviewed = false;
        add("pdf-unreviewed-converter", run_gate(&submission(&sample("example.pdf")), &r2, &[]));
        std::fs::write(std::path::Path::new(&dir).join("50-gate.tsv"), rows.join("\n") + "\n").unwrap();
        std::fs::write(std::path::Path::new(&dir).join("50-catalog.json"), &json).unwrap();
    }
}

/// P3-05 (mutation M01): a role threshold counts distinct keys. Two signatures by the same
/// key over the same body never reach a threshold of two.
#[test]
fn one_key_signing_twice_never_meets_a_threshold_of_two() {
    let (a, b) = (Key::synthetic("p305-role-a"), Key::synthetic("p305-role-b"));
    let role = Role { keys: vec![a.public(), b.public()], threshold: 2 };
    let body = Json::obj([("v", Json::Int(1))]);
    assert!(role.satisfied("p305", &envelope("p305", body.clone(), &[&a, &b])));
    assert!(!role.satisfied("p305", &envelope("p305", body.clone(), &[&a, &a])), "the same key counted twice");
    assert!(!role.satisfied("p305", &envelope("p305", body, &[&a])));
}
