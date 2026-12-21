//! P10-06: install and upgrade, before and after, as one runnable table. Every scenario starts
//! from the same state (curated 1.0.0 installed, its capability granted and its account
//! bound, the catalog offering 1.1.0 with one more capability), does one thing, and checks
//! that afterwards — success or failure, and again after a restart — the page can still say
//! which version is active, whether it can run, which permissions wait for the user, and what
//! the way back is. Writes upgrade-table.md/.tsv to CS_REPORT_DIR and the UI fixture
//! ui/test/fixtures/upgrade-table.json (CS_UI_FIXTURES=write).
mod common;

use common::*;
use cs_catalog::index::{Notices, Release};
use cs_catalog::library::{Fault, Library, Offer, Why};
use cs_catalog::sign::{envelope, Key, Role, Root, ROOT_KIND};
use cs_contract::json::{encode_jcs, Json};

struct W { k: Keys, t1: String, t2: String, v1: Release, v2: Release }

fn w() -> W {
    let k = keys();
    let reg = registry();
    let t1 = sample("example.translate");
    let t2 = bump(&t1, "1.0.0", "1.1.0").replace("\"permissions\":[", "\"permissions\":[{\"op\":\"ui\"},")
        .replace("async function run(ctx) {", "async function run(ctx) {\n  await ctx.ui.ask({ title: \"确认\", fields: [{ key: \"ok\", label: \"继续\", type: \"boolean\", required: false }] });");
    let v1 = release(&k, &submission(&t1), &reg, &[]);
    let v2 = release(&k, &submission(&t2), &reg, &[("1.0.0".to_string(), cs_contract::sha256_hex(t1.as_bytes()))]);
    W { k, t1, t2, v1, v2 }
}

struct S { l: Library, a: String, o: Offer, now: i64 }

fn base(name: &str, w: &W) -> S {
    let d = std::env::temp_dir().join(format!("cs-uptable-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let mut l = Library::new(&d, "windows", host(&registry()), root(&w.k));
    l.refresh(&sign_catalog(&w.k, 1, &[w.v1.clone()], &Notices::default()), NOW).unwrap();
    let e = l.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let a = l.install_curated(&e, w.t1.as_bytes(), NOW).unwrap();
    l.grant(&a, "process.translate").unwrap();
    l.bind_secret(&a, "token").unwrap();
    let o = l.refresh(&sign_catalog(&w.k, 2, &[w.v1.clone(), w.v2.clone()], &Notices::default()), NOW + 10).unwrap().offers[0].clone();
    S { l, a, o, now: NOW + 20 }
}

fn revoke(w: &W, rev: u64, versions: &[&str]) -> Json {
    let n = Notices { revoked: versions.iter().map(|v| (SOURCE.to_string(), "example.translate".to_string(), v.to_string())).collect(), ..Notices::default() };
    sign_catalog(&w.k, rev, &[w.v1.clone(), w.v2.clone()], &n)
}

fn row(l: &Library, a: &str, now: i64) -> Json {
    l.rows(now).as_arr().unwrap().iter().find(|r| r.get("install").and_then(Json::as_str) == Some(a)).cloned().expect("the install is still listed")
}
fn st<'a>(r: &'a Json, k: &str) -> &'a str { r.get(k).and_then(Json::as_str).unwrap_or("") }
fn list(r: &Json, k: &str) -> String {
    let v: Vec<&str> = r.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).collect();
    if v.is_empty() { "—".into() } else { v.join("、") }
}
fn usable(r: &Json) -> String { if r.get("hostStart") == Some(&Json::Null) { "可用".into() } else { format!("不可用：{}", st(r, "hostStart")) } }
fn summary(r: &Json) -> [String; 5] {
    [st(r, "version").to_string(), usable(r), list(r, "pending"), list(r, "unbound"), r.get("recovery").and_then(Json::as_str).unwrap_or("—").to_string()]
}
fn outcome(r: Result<(), Why>) -> String { match r { Ok(()) => "完成".into(), Err(w) => format!("拒绝：{}", w.text()) } }

struct Case { name: &'static str, action: String, before: Json, after: Json, version: &'static str, page: Json }

fn run(name: &'static str, version: &'static str, w: &W, f: &dyn Fn(&mut S, &W) -> Result<(), Why>) -> Case {
    let mut s = base(name, w);
    let before = row(&s.l, &s.a, s.now);
    let action = outcome(f(&mut s, w));
    let after = row(&s.l, &s.a, s.now);
    // Whatever happened, the page can still tell the user where they stand.
    assert_eq!(st(&after, "version"), version, "{name}: active version");
    assert!(!st(&after, "digest").is_empty(), "{name}");
    assert_eq!(after.get("hostStart") == Some(&Json::Null), s.l.can_start(&s.a, s.now).is_ok(), "{name}: usable matches the host");
    if after.get("hostStart") != Some(&Json::Null) { assert!(after.get("recovery").and_then(Json::as_str).is_some(), "{name}: a blocked row names a way back"); }
    // And the same after a restart.
    let r = Library::recover(&s.l.dir, "windows", host(&registry()), s.l.root.clone());
    let mut again = row(&r, &s.a, s.now);
    let mut live = after.clone();
    for x in [&mut again, &mut live] { if let Json::Obj(o) = x { o.retain(|(k, _)| k != "running"); } }
    assert_eq!(encode_jcs(&again), encode_jcs(&live), "{name}: restart shows the same row");
    let page = Json::obj([("now", Json::Int(s.now)), ("platform", Json::str(s.l.platform)),
        ("lastCheck", s.l.last_success.map(Json::Int).unwrap_or(Json::Null)),
        ("catalog", s.l.catalog.as_ref().map(|c| c.body.clone()).unwrap_or(Json::Null))]);
    let _ = std::fs::remove_dir_all(&s.l.dir);
    Case { name, action, before, after, version, page }
}

fn cases() -> Vec<Case> {
    let w = w();
    let mut v = vec![];
    v.push(run("01 更新到 1.1.0", "1.1.0", &w, &|s, w| s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None)));
    v.push(run("02 更新中断（新包已写入）", "1.0.0", &w, &|s, w| s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::AfterPackageWrite)));
    v.push(run("03 更新中断（状态未提交）", "1.0.0", &w, &|s, w| s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::AfterStateTemp)));
    v.push(run("04 下载内容与目录不符", "1.0.0", &w, &|s, w| s.l.update(&s.o, w.t1.as_bytes(), s.now, Fault::None)));
    v.push(run("05 确认期间新版被撤回", "1.0.0", &w, &|s, w| {
        s.l.refresh(&revoke(w, 3, &["1.1.0"]), s.now).map_err(|_| Why::NoCatalog)?;
        s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None)
    }));
    v.push(run("06 更新后新版被撤回", "1.1.0", &w, &|s, w| {
        s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None)?;
        s.l.refresh(&revoke(w, 3, &["1.1.0"]), s.now).map(|_| ()).map_err(|_| Why::NoCatalog)
    }));
    v.push(run("07 回退到 1.0.0", "1.0.0", &w, &|s, w| {
        s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None)?;
        s.l.rollback(&s.a, s.now)
    }));
    v.push(run("08 新旧版本都被撤回", "1.1.0", &w, &|s, w| {
        s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None)?;
        s.l.refresh(&revoke(w, 3, &["1.0.0", "1.1.0"]), s.now).map_err(|_| Why::NoCatalog)?;
        s.l.rollback(&s.a, s.now)
    }));
    v.push(run("09 离线 8 天后（目录证明过期）", "1.0.0", &w, &|s, _| { s.now = NOW + 8 * 86400; Ok(()) }));
    v.push(run("10 用户禁用后更新", "1.1.0", &w, &|s, w| { s.l.disable(&s.a, true)?; s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None) }));
    v.push(run("11 本地包损坏（重启发现）", "1.1.0", &w, &|s, w| {
        s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None)?;
        let d = s.l.get(&s.a).unwrap().active.digest.clone();
        std::fs::write(s.l.dir.join("packages").join(format!("{d}.vpscript")), "damaged").unwrap();
        s.l = Library::recover(&s.l.dir, "windows", host(&registry()), root(&w.k));
        Ok(())
    }));
    v.push(run("12 目录密钥轮换后旧目录", "1.0.0", &w, &|s, w| {
        let fresh = Key::synthetic("catalog-rotated");
        let r2 = Root { version: 2, catalog: Role { keys: vec![fresh.public()], threshold: 1 }, ..root(&w.k) };
        s.l.rotate_root(&envelope(ROOT_KIND, r2.to_json(), &[&w.k.root[0], &w.k.root[1]])).map_err(|_| Why::NoCatalog)?;
        s.l.update(&s.o, w.t2.as_bytes(), s.now, Fault::None)
    }));
    v
}

#[test]
fn every_outcome_still_shows_version_state_permissions_and_the_way_back() {
    let cs = cases();
    // Spot checks on what the table must say.
    let by = |n: &str| cs.iter().find(|c| c.name.starts_with(n)).unwrap();
    assert_eq!(list(&by("01").after, "pending"), "ui、process.translate", "the new version asks for both again");
    assert_eq!(list(&by("01").after, "unbound"), "token");
    assert_eq!(list(&by("02").after, "pending"), "—", "a failed switch keeps the old grants");
    assert!(by("04").action.contains("下载内容与目录摘要不一致"));
    assert!(by("05").action.contains("撤回"));
    assert_eq!(by("06").after.get("recovery").and_then(Json::as_str), Some("回退到 1.0.0"));
    assert_eq!(list(&by("07").after, "pending"), "process.translate", "rollback does not bring old grants back");
    assert_eq!(by("08").after.get("recovery").and_then(Json::as_str), Some("删除，或等待目录提供新版本"));
    assert_eq!(by("09").after.get("recovery").and_then(Json::as_str), Some("联网刷新目录"));
    assert_eq!(by("10").after.get("recovery").and_then(Json::as_str), Some("重新启用"));
    assert_eq!(by("11").after.get("recovery").and_then(Json::as_str), Some("回退到 1.0.0，或删除后重新安装"));
    assert!(by("12").action.contains("没有可信目录") && by("12").after.get("hostStart") == Some(&Json::Null), "rotation stops updates, not runs");
    for c in &cs { assert_eq!(st(&c.before, "version"), "1.0.0"); assert_eq!(st(&c.after, "version"), c.version); }

    let mut md = String::from("# 安装与升级前后对照（P10-06，宿主实测）\n\n每行都从同一初态开始：精选 1.0.0 已安装、已授权 process.translate、已绑定 token，目录提供多一项能力（ui）的 1.1.0。“之后”一栏在重启后逐字段复核一致。\n\n| 场景 | 操作结果 | 之前 | 之后版本 | 之后状态 | 待确认权限 | 待绑定凭据 | 恢复路径 |\n|---|---|---|---|---|---|---|---|\n");
    let mut tsv = String::from("场景\t操作结果\t之前版本\t之前状态\t之后版本\t之后状态\t待确认权限\t待绑定凭据\t恢复路径\n");
    for c in &cs {
        let [bv, bu, ..] = summary(&c.before);
        let [av, au, ap, ab, ar] = summary(&c.after);
        md.push_str(&format!("| {} | {} | {bv} {bu} | {av} | {au} | {ap} | {ab} | {ar} |\n", c.name, c.action));
        tsv.push_str(&format!("{}\t{}\t{bv}\t{bu}\t{av}\t{au}\t{ap}\t{ab}\t{ar}\n", c.name, c.action));
    }
    if let Ok(dir) = std::env::var("CS_REPORT_DIR") {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("upgrade-table.md"), &md).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("upgrade-table.tsv"), &tsv).unwrap();
    }
    let fixture = Json::Arr(cs.iter().map(|c| Json::obj([("name", Json::str(c.name)), ("action", Json::str(c.action.clone())), ("after", c.after.clone()), ("page", c.page.clone())])).collect());
    let want = encode_jcs(&fixture) + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/upgrade-table.json");
    if std::env::var("CS_UI_FIXTURES").as_deref() == Ok("write") { std::fs::write(&path, &want).unwrap(); }
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), want, "ui/test/fixtures/upgrade-table.json is stale: run with CS_UI_FIXTURES=write");
}
