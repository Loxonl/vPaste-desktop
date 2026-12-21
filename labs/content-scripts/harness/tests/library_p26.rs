//! P26-01/02/05/06: installing, trying, updating, a failed version, rolling back, disabling,
//! removing and reinstalling, all in one library with its settings store, over the lab host's
//! shelf (tests/shelf). Runs use the default engine (QuickJS-NG) in process, fed the settings
//! the shelf projects for the start.
#[path = "../../catalog/tests/common/mod.rs"]
mod common;
mod shelf;

use common::{host, keys, registry, root, NOW};
use cs_catalog::library::{Library, Why};
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_engine::{quickjs::QuickJs, Limits};
use cs_harness::*;
use cs_store::settings::{for_install, Blocked, CredStatus, SettingsStore};
use shelf::{Refused, Shelf};
use std::path::{Path, PathBuf};

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p26-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    d
}
fn lib_at(p: &Path) -> Library { Library::recover(p, "windows", host(&registry()), root(&keys())) }
fn shelf(d: &Path) -> Shelf { Shelf::open(d, lib_at) }

/// A private script with ordinary settings: v1.0.0 (prefix text, style a/b), v1.1.0 (style
/// b/c, adds upper), v1.2.0 (throws at run time), v1.3.0 (fixed).
fn note(version: &str) -> String {
    let (styles, extra, body) = match version {
        "1.0.0" => (r#"["a","b"]"#, "", "  return { type: \"text\", text: ctx.settings.prefix + \"|\" + ctx.settings.style + \"|\" + ctx.input.text };"),
        "1.1.0" | "1.3.0" => (r#"["b","c"]"#, r#",{"key":"upper","label":"大写","type":"boolean","required":false,"default":false}"#,
                    "  const t = ctx.settings.upper ? ctx.input.text.toUpperCase() : ctx.input.text;\n  return { type: \"text\", text: ctx.settings.prefix + \"|\" + ctx.settings.style + \"|\" + t };"),
        "1.2.0" => (r#"["b","c"]"#, r#",{"key":"upper","label":"大写","type":"boolean","required":false,"default":false}"#, "  throw new Error(\"P26 synthetic failure\");"),
        v => panic!("{v}"),
    };
    let m = format!(r#"{{"id":"me.p26note","name":"前缀笔记","description":"给文字加前缀","version":"{version}","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[{{"key":"prefix","label":"前缀","type":"text","required":true}},{{"key":"style","label":"样式","type":"choice","required":true,"options":{styles}}}{extra}],"dependencies":[],"assets":[]}}"#);
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n")
}

/// One start of the active version, as the host would do it: the shelf's start check and
/// projection, then the stored package bytes run with exactly those settings.
fn run(s: &Shelf, inst: &str, input: &str, tag: &str) -> Result<Outcome, Refused> {
    let settings = s.can_start(inst, NOW)?;
    let pkg = s.lib.read_package(&s.lib.get(inst).unwrap().active.digest).unwrap();
    let m = cs_checks::author::check_text(&pkg).manifest.unwrap();
    let d = s.dir.join(format!("run-{tag}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let case = Case::new(&format!("p26-{tag}"), input);
    let mut live = Live::new(QuickJs::new(Limits::default()), &d, &case);
    live.settings_store.save(&m, &settings).unwrap();
    let o = run_case(&mut live, &pkg, &case);
    Ok(o)
}

struct Log(Vec<String>);
impl Log { fn row(&mut self, step: &str, what: String) { self.0.push(format!("{step}\t{what}")); } }
fn out(name: &str, log: &Log) {
    if let Ok(d) = std::env::var("CS_P26_OUT") { std::fs::write(Path::new(&d).join(name), format!("步骤\t结果\n{}\n", log.0.join("\n"))).unwrap(); }
}

#[test]
fn p26_one_library_from_install_to_reinstall() {
    let d = dir("chain");
    let mut s = shelf(&d);
    let mut log = Log(vec![]);
    // Install and try.
    let a = s.install_text(&note("1.0.0")).unwrap();
    assert_eq!(s.can_start(&a, NOW), Err(Refused::Blocked(Blocked::Missing("prefix".into()))), "no silent defaults");
    let w1 = s.window(&a);
    s.save(&w1, &j(r#"{"prefix":"P","style":"a"}"#)).unwrap();
    let o = run(&s, &a, "x", "try").unwrap();
    assert_eq!((o.end.as_str(), o.clipboard.text.as_str()), ("OK", "P|a|x"));
    log.row("安装并试用 1.0.0", format!("{a} {} {}", o.end, o.clipboard.text));

    // Update: style "a" is gone (re-pick), prefix carries, upper has a default.
    let re = s.replace(&a, &note("1.1.0")).unwrap();
    assert_eq!(re, vec!["style".to_string()]);
    assert_eq!(s.can_start(&a, NOW), Err(Refused::Blocked(Blocked::Reselect("style".into()))));
    assert_eq!(s.save(&w1, &j(r#"{"style":"b"}"#)), Err(Refused::Stale), "the 1.0.0 window cannot write into 1.1.0");
    let w2 = s.window(&a);
    s.save(&w2, &j(r#"{"style":"c","upper":true}"#)).unwrap();
    let o = run(&s, &a, "x", "v11").unwrap();
    assert_eq!(o.clipboard.text, "P|c|X");
    let (lv, sv) = s.both_values(&a);
    assert_eq!(encode_jcs(&lv), encode_jcs(&sv), "library and store agree");
    log.row("更新到 1.1.0", format!("需重选 style；旧窗口写入被拒；{}", o.clipboard.text));

    // A version that fails when run; the user goes back to the kept 1.1.0.
    s.replace(&a, &note("1.2.0")).unwrap();
    let o = run(&s, &a, "x", "v12").unwrap();
    assert_ne!(o.end, "OK");
    assert_eq!(o.clipboard.text, "old", "a failed run delivers nothing");
    s.rollback(&a, NOW).unwrap();
    assert_eq!(s.lib.get(&a).unwrap().active.version, "1.1.0");
    let o = run(&s, &a, "x", "back").unwrap();
    assert_eq!(o.clipboard.text, "P|c|X", "1.1.0's own values came back");
    log.row("1.2.0 运行失败后回退", format!("{} → 回退 1.1.0 {}", "失败", o.clipboard.text));

    // An update that cannot apply (not newer) changes nothing.
    assert_eq!(s.replace(&a, &note("1.0.0")), Err(Refused::Lib(Why::NotNewer)));
    assert_eq!(s.lib.get(&a).unwrap().active.version, "1.1.0");

    // Disable, start refused, enable.
    s.disable(&a, true).unwrap();
    assert!(matches!(s.can_start(&a, NOW), Err(Refused::Lib(Why::Disabled(_)))));
    s.disable(&a, false).unwrap();
    assert!(s.can_start(&a, NOW).is_ok());
    log.row("禁用与启用", "禁用时启动被拒，启用后可启动".into());

    // A second install of the same id keeps its own values throughout.
    let b = s.install_text(&note("1.0.0")).unwrap();
    let wb = s.window(&b);
    s.save(&wb, &j(r#"{"prefix":"B","style":"b"}"#)).unwrap();

    // Remove and reinstall: a new identity, empty settings, the other install untouched.
    let m_a = for_install(&s.lib.get(&a).unwrap().active.manifest, &a);
    s.remove(&a).unwrap();
    assert!(s.lib.get(&a).is_none());
    assert_eq!(s.st.export(&m_a).get("settings").map(encode_jcs).as_deref(), Some("{}"), "the removed install's values are gone");
    let c = s.install_text(&note("1.1.0")).unwrap();
    assert_ne!(c, a);
    assert_eq!(s.can_start(&c, NOW), Err(Refused::Blocked(Blocked::Missing("prefix".into()))), "a reinstall starts empty");
    assert_eq!(run(&s, &b, "y", "other").unwrap().clipboard.text, "B|b|y", "the same-id install kept its values");
    log.row("删除并重装", format!("{a} 删除；重装为 {c}（空设置）；同 ID 的 {b} 不受影响"));

    // After a restart every answer is the same.
    drop(s);
    let s = shelf(&d);
    assert!(s.lib.get(&a).is_none());
    assert_eq!(s.lib.get(&b).unwrap().active.version, "1.0.0");
    assert_eq!(s.can_start(&c, NOW), Err(Refused::Blocked(Blocked::Missing("prefix".into()))));
    assert_eq!(run(&s, &b, "y", "restart").unwrap().clipboard.text, "B|b|y");
    log.row("重启", "安装列表、设置与启动结论不变".into());
    out("p26-chain.tsv", &log);
}

/// P26-02: the store keys references by install/id, so it cannot tell an old window from a
/// new one. Raw, an unbind or a save made on the old version's manifest reaches the new
/// version's state; the shelf refuses both as stale, and closing any window changes nothing.
#[test]
fn p26_an_old_settings_window_cannot_reach_the_new_version() {
    let t1 = cs_fixtures::k5_samples(&cs_fixtures::design_dir()).into_iter().find(|x| x.contains("\"id\":\"example.translate\"")).unwrap();
    let t2 = t1.replace("\"version\":\"1.0.0\"", "\"version\":\"1.1.0\"");
    // The raw store first (the hazard the shelf exists for).
    let rd = dir("raw");
    std::fs::create_dir_all(&rd).unwrap();
    let raw = SettingsStore::open(&rd.join("s.sqlite")).unwrap();
    let m1 = for_install(&cs_checks::author::check_text(&t1).manifest.unwrap(), "inst-0001");
    let m2 = for_install(&cs_checks::author::check_text(&t2).manifest.unwrap(), "inst-0001");
    raw.bind(&m2, "token", "kc:new").unwrap();
    raw.unbind(&m1).unwrap();
    let raw_after = raw.status(&m2, "token");

    let d = dir("window");
    let mut s = shelf(&d);
    let a = s.install_text(&t1).unwrap();
    let old = s.window(&a);
    s.bind(&old, "token", "kc:old").unwrap();
    assert!(s.can_start(&a, NOW).is_ok());
    s.replace(&a, &t2).unwrap();
    assert_eq!(s.can_start(&a, NOW), Err(Refused::NeedsRebind("token".into())), "a new version is bound again");
    let new = s.window(&a);
    s.bind(&new, "token", "kc:new").unwrap();
    assert!(s.can_start(&a, NOW).is_ok());
    // The old window is still open: its buttons are refused, then it closes.
    assert_eq!(s.unbind(&old), Err(Refused::Stale));
    assert_eq!(s.bind(&old, "token", "kc:old"), Err(Refused::Stale));
    assert_eq!(s.save(&old, &j("{}")), Err(Refused::Stale));
    s.close(old.clone());
    assert!(s.can_start(&a, NOW).is_ok(), "closing the old window left the new binding");
    assert_eq!(s.st.status(&s.scoped(&a), "token"), CredStatus::Configured);
    // After a restart too.
    drop(s);
    let mut s = shelf(&d);
    assert!(s.can_start(&a, NOW).is_ok());
    // The new window's own unbind still works.
    s.unbind(&new).unwrap();
    assert_eq!(s.st.status(&s.scoped(&a), "token"), CredStatus::NotConfigured);
    assert_eq!(s.can_start(&a, NOW), Err(Refused::Blocked(Blocked::Capability("token".into()))));
    s.close(new);

    let mut log = Log(vec![]);
    log.row("原始存储：旧版本清单解绑", format!("新版本绑定变为 {raw_after:?}（无版本区分）"));
    log.row("宿主：旧窗口解绑/绑定/保存", "均拒绝（过期窗口）".into());
    log.row("宿主：关闭旧窗口", "新版本绑定仍为 Configured，重启后可启动".into());
    log.row("宿主：新窗口解绑", "生效，启动报 CAPABILITY_MISSING".into());
    out("p26-window.tsv", &log);
    assert_eq!(raw_after, CredStatus::NotConfigured, "the raw store has no idea which window asked");
}

/// P26-05: a switch interrupted at each boundary between the two stores, then a restart.
#[test]
fn p26_a_switch_interrupted_between_the_library_and_the_store_recovers_whole() {
    let mut log = Log(vec![]);
    // Boundary 1: the library refuses before it commits; nothing changes anywhere.
    // Boundary 2: the library committed 1.1.0, the process ends before the store migrates.
    let d = dir("cut-after-library");
    let mut s = shelf(&d);
    let a = s.install_text(&note("1.0.0")).unwrap();
    let twin = s.install_text(&note("1.0.0")).unwrap();
    s.save(&s.window(&a), &j(r#"{"prefix":"P","style":"a"}"#)).unwrap();
    s.save(&s.window(&twin), &j(r#"{"prefix":"T","style":"b"}"#)).unwrap();
    let twin_before = encode_jcs(&s.both_values(&twin).1);
    assert!(matches!(s.replace(&a, &note("1.0.0")), Err(Refused::Lib(_))), "the same version is refused before anything commits");
    assert_eq!(s.lib.get(&a).unwrap().active.version, "1.0.0");
    log.row("边界 1：库拒绝（未提交）", "两边都不变".into());
    s.replace_library_only(&a, &note("1.1.0")).unwrap();
    drop(s);
    let mut s = shelf(&d);
    assert_eq!(s.lib.get(&a).unwrap().active.version, "1.1.0", "the library's last complete state");
    // The store is still on 1.0.0's revision; the first read migrates it as a whole.
    assert_eq!(s.can_start(&a, NOW), Err(Refused::Blocked(Blocked::Reselect("style".into()))));
    s.save(&s.window(&a), &j(r#"{"style":"c"}"#)).unwrap();
    assert_eq!(run(&s, &a, "x", "cut2").unwrap().clipboard.text, "P|c|x", "prefix carried over");
    s.rollback(&a, NOW).unwrap();
    assert_eq!(run(&s, &a, "x", "cut2-back").unwrap().clipboard.text, "P|a|x", "rolling back after the repair loses nothing");
    assert_eq!(encode_jcs(&s.both_values(&twin).1), twin_before, "the same-id install was never touched");
    log.row("边界 2：库已切换、设置未迁移时结束", "重启后首次读取整体迁移；前缀保留，回退取回 1.0.0 的值；同 ID 另一安装不变".into());

    // Boundary 3: the store's migration fails inside its transaction (synthetic disk error).
    let d = dir("cut-in-store");
    let mut s = shelf(&d);
    let a = s.install_text(&note("1.0.0")).unwrap();
    s.save(&s.window(&a), &j(r#"{"prefix":"P","style":"b"}"#)).unwrap();
    s.st.conn.execute_batch("CREATE TRIGGER p26_fail BEFORE INSERT ON script_settings_previous BEGIN SELECT RAISE(ABORT, 'synthetic disk error'); END;").unwrap();
    let r = s.replace(&a, &note("1.1.0"));
    assert!(matches!(r, Err(Refused::Store(_))), "{r:?}");
    assert_eq!(s.lib.get(&a).unwrap().active.version, "1.1.0", "the library had committed");
    assert!(matches!(s.can_start(&a, NOW), Err(Refused::Blocked(Blocked::Store(_)))), "no start on half a migration");
    let prev: i64 = s.st.conn.query_row("SELECT count(*) FROM script_settings_previous", [], |r| r.get(0)).unwrap();
    assert_eq!(prev, 0, "nothing of the failed migration was kept");
    drop(s);
    let mut s = shelf(&d);
    s.st.conn.execute_batch("DROP TRIGGER p26_fail;").unwrap();
    assert_eq!(run(&s, &a, "x", "cut3").unwrap().clipboard.text, "P|b|x", "after the fault the migration applies whole");
    s.rollback(&a, NOW).unwrap();
    assert_eq!(run(&s, &a, "x", "cut3-back").unwrap().clipboard.text, "P|b|x");
    log.row("边界 3：设置迁移事务内失败", "启动报 STORE_FAILED、无半迁移；故障解除后整体迁移，回退值不丢".into());

    // Boundary 4: the library's own state file is cut (temp written, not renamed): covered by
    // catalog/tests/library.rs (Fault::AfterStateTemp → restart picks the last complete state);
    // the store has not been touched at that point, so there is nothing to undo.
    log.row("边界 4：库状态临时文件未换名", "由 catalog library.rs 覆盖；此时设置尚未触碰".into());
    out("p26-migration.tsv", &log);
}

/// P26-06: a task still running on 1.0.0 when 1.1.0 becomes active and the user removes the
/// script. The removal waits for the task; the result is attributed to 1.0.0; the old
/// package goes only after the task ends; history and the other script's settings stay.
#[test]
fn p26_removing_waits_for_the_old_versions_task_and_keeps_history() {
    let d = dir("remove-order");
    let mut s = shelf(&d);
    let a = s.install_text(&note("1.0.0")).unwrap();
    let other = s.install_text(&note("1.0.0").replace("me.p26note", "me.p26other")).unwrap();
    s.save(&s.window(&a), &j(r#"{"prefix":"P","style":"a"}"#)).unwrap();
    s.save(&s.window(&other), &j(r#"{"prefix":"O","style":"b"}"#)).unwrap();
    // A finished run leaves a history record in the host's own store.
    let o = run(&s, &a, "hello", "history").unwrap();
    assert_eq!((o.end.as_str(), o.clipboard.text.as_str()), ("OK", "P|a|hello"));
    let hist = d.join("run-history");
    let records = || -> i64 { rusqlite::Connection::open(hist.join("history.sqlite")).ok().and_then(|c| c.query_row("SELECT count(*) FROM records", [], |r| r.get(0)).ok()).unwrap_or(-1) };
    let before = records();

    let old = s.lib.start(&a, NOW).unwrap();
    s.replace(&a, &note("1.1.0")).unwrap();
    assert_eq!(s.remove(&a), Err(Refused::Lib(Why::Disabled("仍有进行中的任务".into()))), "removal waits for the running task");
    assert!(s.lib.read_package(&old).is_some(), "the running version's bytes stay");
    let f = s.lib.finish(&a, &old).unwrap();
    assert_eq!(f.version, "1.0.0", "the result belongs to the version that produced it");
    s.remove(&a).unwrap();
    assert!(s.lib.read_package(&old).is_none(), "nothing refers to the old bytes any more");
    assert_eq!(records(), before, "history is not the script's to remove");
    assert!(before >= 0);
    assert_eq!(run(&s, &other, "y", "other").unwrap().clipboard.text, "O|b|y", "another script's settings stay");
    let mut log = Log(vec![]);
    log.row("旧版本任务运行中更新并删除", "删除被拒（仍有进行中的任务），旧包保留".into());
    log.row("旧任务结束", format!("结果归属 {}，随后删除成功，旧包清理", f.version));
    log.row("历史与其他脚本", format!("历史记录 {before} 条不变；另一脚本设置可用"));
    out("p26-remove.tsv", &log);
}
