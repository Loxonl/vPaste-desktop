//! P26-07: one new author's path across P23–P26, recorded step by step: a first draft that
//! the static check refuses (with a place and a repair prompt), a fix, a draft that imports
//! but fails at run time (explained in the same terms), a second fix, install into the
//! host's shelf, settings, a run, an upgrade that asks for one re-pick, a run, a rollback
//! and a run again. Everything is synthetic; the record is CS_P26_OUT/author-journey-p26.md.
#[path = "../../catalog/tests/common/mod.rs"]
#[allow(dead_code)]
mod common;
mod shelf;

use common::*;
use cs_checks::author::{check_text, explain_run};
use cs_contract::json::{parse, Json, ParseOptions};
use cs_engine::{quickjs::QuickJs, Limits};
use cs_harness::*;
use cs_store::settings::Blocked;
use shelf::{Refused, Shelf};
use std::path::{Path, PathBuf};

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }

fn tag(version: &str, result: &str, choices: &str) -> String {
    let m = format!(r#"{{"id":"me.p26tag","name":"加标签","description":"在文字前加上所选标签","version":"{version}","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[{{"key":"label","label":"标签","type":"choice","required":true,"options":{choices}}}],"dependencies":[],"assets":[]}}"#);
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  return {{ type: \"{result}\", text: \"[\" + ctx.settings.label + \"] \" + ctx.input.text }};\n}}\n")
}

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p26-journey-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    d
}

/// A trial run of a draft text with the given settings, as the author's "试运行" does.
fn trial(text: &str, settings: &Json, at: &Path) -> Outcome {
    let m = check_text(text).manifest.expect("imports");
    std::fs::create_dir_all(at).unwrap();
    let case = Case::new("p26-journey", "周五交付");
    let mut live = Live::new(QuickJs::new(Limits::default()), at, &case);
    live.settings_store.save(&m, settings).unwrap();
    run_case(&mut live, text, &case)
}

fn run(s: &Shelf, inst: &str, at: &Path) -> Result<Outcome, Refused> {
    let settings = s.can_start(inst, NOW)?;
    let pkg = s.lib.read_package(&s.lib.get(inst).unwrap().active.digest).unwrap();
    Ok(trial(&pkg, &settings, at))
}

#[test]
fn p26_a_new_author_from_a_refused_draft_to_rollback() {
    let d = dir();
    let mut md = String::from("# P26-07 新作者端到端操作记录（合成）\n\n| 步 | 作者做了什么 | 看到什么 |\n| --- | --- | --- |\n");
    let mut step = 0;
    let mut row = |did: &str, saw: String| { step += 1; md.push_str(&format!("| {step} | {did} | {} |\n", saw.replace('\n', "<br>").replace('|', "\\|"))); };

    // 1. The first draft: a short version string and the wrong result type.
    let draft1 = tag("1.0", "copyText", r#"["待办","已完成"]"#);
    let r1 = check_text(&draft1);
    assert!(!r1.accepted);
    let f = &r1.findings[0];
    assert_eq!((f.line, f.field.as_deref()), (Some(2), Some("/version")));
    let prompt = r1.repair_prompt().expect("a repair prompt");
    assert!(prompt.contains("/version") && !prompt.contains("me.p26tag") && !prompt.contains("加标签"), "facts only, no script text");
    row("粘贴第一版草稿，静态检查", format!("{}；修复提示 {} 行，不含脚本正文与名称", r1.to_text("草稿").lines().take(2).collect::<Vec<_>>().join(" "), prompt.lines().count()));

    // 2. Fix the version; the draft imports, but a trial run refuses the result.
    let draft2 = tag("1.0.0", "copyText", r#"["待办","已完成"]"#);
    let r2 = check_text(&draft2);
    assert!(r2.accepted && r2.runnable, "{}", r2.to_text("草稿"));
    let o = trial(&draft2, &j(r#"{"label":"待办"}"#), &d.join("trial-2"));
    assert_eq!(o.end, "RESULT_INVALID");
    assert_eq!(o.clipboard.text, "old", "nothing was delivered");
    let why = explain_run(&o.end, Some("copyText"), None, None);
    row("把 version 改为 1.0.0，试运行", format!("可以导入；试运行 {}，剪贴板未变；说明：{}；改法：{}", o.end, why.message, why.fix));

    // 3. Fix the result shape; the trial run delivers.
    let v1 = tag("1.0.0", "text", r#"["待办","已完成"]"#);
    let o = trial(&v1, &j(r#"{"label":"待办"}"#), &d.join("trial-3"));
    assert_eq!((o.end.as_str(), o.clipboard.text.as_str()), ("OK", "[待办] 周五交付"));
    row("按改法把 type 改为 text，再试运行", format!("{}，剪贴板为“{}”", o.end, o.clipboard.text));

    // 4. Install into the host and run with saved settings.
    let mut s = Shelf::open(&d.join("host"), |p| cs_catalog::library::Library::recover(p, "windows", host(&registry()), root(&keys())));
    let a = s.install_text(&v1).unwrap();
    assert_eq!(s.can_start(&a, NOW), Err(Refused::Blocked(Blocked::Missing("label".into()))));
    s.save(&s.window(&a), &j(r#"{"label":"待办"}"#)).unwrap();
    let o = run(&s, &a, &d.join("run-4")).unwrap();
    assert_eq!(o.clipboard.text, "[待办] 周五交付");
    row("安装，打开设置选“待办”，运行", format!("安装为 {a}；未设置时提示先设置；运行得到“{}”", o.clipboard.text));

    // 5. Upgrade: the option "待办" is renamed, so the host asks for one re-pick.
    let v2 = tag("1.1.0", "text", r#"["进行中","已完成"]"#);
    assert_eq!(s.replace(&a, &v2).unwrap(), vec!["label".to_string()]);
    let old = s.window(&a);
    assert_eq!(s.can_start(&a, NOW), Err(Refused::Blocked(Blocked::Reselect("label".into()))));
    s.save(&s.window(&a), &j(r#"{"label":"进行中"}"#)).unwrap();
    let o = run(&s, &a, &d.join("run-5")).unwrap();
    assert_eq!(o.clipboard.text, "[进行中] 周五交付");
    row("升级到 1.1.0（选项改名）", format!("要求重选“标签”，其余不变；重选后运行得到“{}”", o.clipboard.text));

    // 6. Roll back: 1.0.0's own choice comes back; a window opened on 1.1.0 is stale.
    s.rollback(&a, NOW).unwrap();
    assert_eq!(s.save(&old, &j(r#"{"label":"已完成"}"#)), Err(Refused::Stale));
    let o = run(&s, &a, &d.join("run-6")).unwrap();
    assert_eq!(o.clipboard.text, "[待办] 周五交付");
    row("回退到 1.0.0", format!("恢复 1.0.0 时的选择，运行得到“{}”；升级时打开的设置窗口写入被拒", o.clipboard.text));

    // 7. Restart.
    drop(s);
    let s = Shelf::open(&d.join("host"), |p| cs_catalog::library::Library::recover(p, "windows", host(&registry()), root(&keys())));
    assert_eq!(s.lib.get(&a).unwrap().active.version, "1.0.0");
    let o = run(&s, &a, &d.join("run-7")).unwrap();
    assert_eq!(o.clipboard.text, "[待办] 周五交付");
    row("重启宿主再运行", format!("仍是 1.0.0，得到“{}”", o.clipboard.text));

    md.push_str("\n替身说明：试运行与运行都用实验宿主的 QuickJS-NG 进程内执行器和合成剪贴板（初值 old）；安装、升级和回退经实验宿主的脚本架（库与设置存储两处），不是正式客户端界面。\n");
    if let Ok(o) = std::env::var("CS_P26_OUT") { std::fs::write(Path::new(&o).join("author-journey-p26.md"), md).unwrap(); }
}
