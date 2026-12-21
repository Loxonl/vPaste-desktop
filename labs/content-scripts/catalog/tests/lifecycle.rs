//! P10-01: one library, synthetic packages and test keys, through first install, a repeated
//! import, replace (private update), rollback, disable and enable, delete, a draft and a
//! one-platform package, delete and reinstall; then a curated script through install, update,
//! rollback, revocation, delete and reinstall, and catalog expiry. After every step the host's
//! own list (`Library::rows`) is recorded with what `can_start` says, and the library page
//! model must show the same rows as usable (ui/test/lifecycle.test.js reads the fixture this
//! writes with CS_UI_FIXTURES=write). A restart (`Library::recover`) after every step must
//! give the same list.
mod common;

use common::*;
use cs_catalog::index::Notices;
use cs_catalog::library::{preview_text, Fault, Library, Origin, Remove};
use cs_contract::json::{encode_jcs, Json};

struct Run { lib: Library, k: Keys, steps: Vec<Json> }

impl Run {
    fn snap(&mut self, step: &str, now: i64) {
        let rows = self.lib.rows(now);
        let again = Library::recover(&self.lib.dir, self.lib.platform, host(&registry()), root(&self.k));
        // `running` is in memory only (a restart has no tasks), everything else must survive.
        let strip = |j: &Json| encode_jcs(j).replace("\"running\":1", "\"running\":0");
        assert_eq!(strip(&again.rows(now)), strip(&rows), "{step}: a restart shows a different list");
        self.steps.push(Json::obj([
            ("step", Json::str(step)), ("now", Json::Int(now)), ("platform", Json::str(self.lib.platform)),
            ("lastCheck", self.lib.last_success.map(Json::Int).unwrap_or(Json::Null)),
            ("catalog", self.lib.catalog.as_ref().map(|c| c.body.clone()).unwrap_or(Json::Null)),
            ("rows", rows),
        ]));
    }
    fn row(&self, install: &str, now: i64) -> Json {
        self.lib.rows(now).as_arr().unwrap().iter().find(|r| r.get("install").and_then(Json::as_str) == Some(install)).cloned().unwrap()
    }
}

fn get<'a>(r: &'a Json, k: &str) -> &'a Json { r.get(k).unwrap() }

pub fn lifecycle() -> Vec<Json> {
    let k = keys();
    let d = std::env::temp_dir().join(format!("cs-lifecycle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let lib = Library::new(&d, "windows", host(&registry()), root(&k));
    let mut r = Run { lib, k, steps: vec![] };
    let t = sample("local.trim");
    r.snap("01 空库", NOW);

    let a = r.lib.install(&preview_text(&t, Origin::Private).unwrap()).unwrap();
    r.snap("02 首次导入", NOW);
    let b = r.lib.install(&preview_text(&t, Origin::Private).unwrap()).unwrap();
    assert_ne!(a, b, "a repeated import is a new install, never a silent merge");
    r.snap("03 重复导入同一文本", NOW);

    let p = preview_text(&bump(&t, "1.0.0", "1.0.1"), Origin::Private).unwrap();
    let diff = r.lib.replace_diff(&a, &p).unwrap();
    r.lib.replace(&a, &p, &diff).unwrap();
    assert_eq!(get(&r.row(&a, NOW), "version").as_str(), Some("1.0.1"));
    r.snap("04 替换为 1.0.1", NOW);
    r.lib.rollback(&a, NOW).unwrap();
    assert_eq!(get(&r.row(&a, NOW), "version").as_str(), Some("1.0.0"));
    r.snap("05 回退到 1.0.0", NOW);
    r.lib.disable(&a, true).unwrap();
    r.snap("06 禁用", NOW);
    r.lib.disable(&a, false).unwrap();
    r.snap("07 启用", NOW);
    r.lib.remove(&b, Remove::Script).unwrap();
    r.snap("08 删除重复的一份", NOW);

    let c = r.lib.install(&preview_text(&t.replace("\"sdk\":\"1.0\"", "\"sdk\":\"1.9\""), Origin::Private).unwrap()).unwrap();
    assert_eq!(get(&r.row(&c, NOW), "draft"), &Json::Bool(true));
    r.snap("09 导入草稿（SDK 1.9）", NOW);
    let dm = r.lib.install(&preview_text(&t.replace("\"platforms\":[\"windows\",\"macos\"]", "\"platforms\":[\"macos\"]"), Origin::Private).unwrap()).unwrap();
    assert!(get(&r.row(&dm, NOW), "hostStart").as_str().is_some());
    r.snap("10 导入只支持 macOS 的脚本", NOW);

    r.lib.start(&a, NOW).unwrap();
    assert_eq!(r.lib.remove(&a, Remove::Script).map_err(|w| w.text()), Err("已禁用：仍有进行中的任务".into()));
    r.snap("11 运行中不能删除", NOW);
    r.lib.running.clear();
    r.lib.remove(&a, Remove::Script).unwrap();
    let e = r.lib.install(&preview_text(&t, Origin::Private).unwrap()).unwrap();
    assert_ne!(e, a);
    r.snap("12 删除后重装", NOW);

    // Curated: example.translate 1.0.0 and 1.1.0 (1.1.0 adds a ui permission).
    let reg = registry();
    let t1 = sample("example.translate");
    let v1 = release(&r.k, &submission(&t1), &reg, &[]);
    let t2 = bump(&t1, "1.0.0", "1.1.0").replace("\"permissions\":[", "\"permissions\":[{\"op\":\"ui\"},")
        .replace("async function run(ctx) {", "async function run(ctx) {\n  await ctx.ui.ask({ title: \"确认\", fields: [{ key: \"ok\", label: \"继续\", type: \"boolean\", required: false }] });");
    let v2 = release(&r.k, &submission(&t2), &reg, &[("1.0.0".to_string(), cs_contract::sha256_hex(t1.as_bytes()))]);
    r.lib.refresh(&sign_catalog(&r.k, 1, &[v1.clone()], &Notices::default()), NOW).unwrap();
    let e1 = r.lib.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.0.0").unwrap().clone();
    let tr = r.lib.install_curated(&e1, t1.as_bytes(), NOW).unwrap();
    r.lib.grant(&tr, "process.translate").unwrap();
    r.lib.bind_secret(&tr, "token").unwrap();
    r.snap("13 安装精选 1.0.0 并授权", NOW);
    let o = r.lib.refresh(&sign_catalog(&r.k, 2, &[v1.clone(), v2.clone()], &Notices::default()), NOW + 10).unwrap().offers[0].clone();
    r.snap("14 目录出现 1.1.0（只提示，不自动装）", NOW + 10);
    r.lib.update(&o, t2.as_bytes(), NOW + 20, Fault::None).unwrap();
    let row = r.row(&tr, NOW + 20);
    assert_eq!(get(&row, "grants"), &Json::Arr(vec![]), "a grant does not cross versions");
    r.snap("15 更新到 1.1.0", NOW + 20);
    r.lib.rollback(&tr, NOW + 30).unwrap();
    r.snap("16 回退到 1.0.0", NOW + 30);
    let n = Notices { revoked: vec![(SOURCE.into(), "example.translate".into(), "1.0.0".into())], ..Default::default() };
    r.lib.refresh(&sign_catalog(&r.k, 3, &[v1.clone(), v2.clone()], &n), NOW + 40).unwrap();
    r.snap("17 1.0.0 被撤回", NOW + 40);
    r.lib.remove(&tr, Remove::Script).unwrap();
    let e2 = r.lib.catalog.as_ref().unwrap().entry(SOURCE, "example.translate", "1.1.0").unwrap().clone();
    let tr2 = r.lib.install_curated(&e2, t2.as_bytes(), NOW + 50).unwrap();
    assert_ne!(tr, tr2);
    r.snap("18 删除后重装精选 1.1.0", NOW + 50);
    r.snap("19 目录证明过期（离线 8 天）", NOW + 8 * 86400);
    let _ = std::fs::remove_dir_all(&d);
    r.steps
}

fn fixture_path() -> std::path::PathBuf { std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/lifecycle.json") }

#[test]
fn the_host_list_survives_a_restart_and_the_ui_fixture_is_current() {
    let want = encode_jcs(&Json::Arr(lifecycle())) + "\n";
    if std::env::var("CS_UI_FIXTURES").as_deref() == Ok("write") { std::fs::write(fixture_path(), &want).unwrap(); }
    assert_eq!(std::fs::read_to_string(fixture_path()).unwrap_or_default(), want, "ui/test/fixtures/lifecycle.json is stale: run with CS_UI_FIXTURES=write");
}
