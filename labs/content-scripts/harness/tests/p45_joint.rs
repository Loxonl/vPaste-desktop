//! P45: the three joint walkthroughs, end to end with the real QuickJS-NG child, plus the
//! interruptions of P45-04 (delete, revoke, settings switch, update, restart). Each step is
//! labelled: 正式兼容 (the existing formal path), 实验 (default-off personal library entry) or
//! 平台替身 (stand-in for a platform capability). Writes the step log with CS_P45_LOG.
mod common;
use common::*;
use cs_catalog::library::{preview_text, Library, Origin};
use cs_catalog::sign::{Key, Role, Root};
use cs_contract::json::{encode_jcs, Json};
use cs_harness::samples::*;
use cs_personal::derived::{Finished, Limits, Session};
use cs_personal::detect::{self, Budget, Gate, Ident, Probe};
use cs_personal::glossary::{e, Target};
use cs_personal::impact::{Candidate, PresetImpact, SampleImpact};
use cs_personal::inventory::Action;
use cs_personal::order::OrderData;
use cs_personal::pack::{Choice, Conflict};
use cs_personal::samples::Verdict;
use cs_personal::{Experiments, InstallRef, Personal};

fn pkg(name: &str) -> String { std::fs::read_to_string(format!("{}/../examples/text/packages/{name}.vps", env!("CARGO_MANIFEST_DIR"))).unwrap() }
fn manifest(p: &str) -> Json { cs_contract::package::import_text(p, &cs_checks::Es2022Strict).unwrap().manifest }
fn catalog(dir: &std::path::Path) -> Library {
    let k = |l: &str| Key::synthetic(l).public();
    Library::new(dir, "windows", vec![], Root { version: 1, expires: i64::MAX / 2, root: Role { keys: vec![k("r0"), k("r1")], threshold: 2 }, catalog: Role { keys: vec![k("c0")], threshold: 1 }, review: Role { keys: vec![k("v0")], threshold: 1 } })
}
fn install(lib: &mut Library, text: &str) -> InstallRef {
    let id = lib.install(&preview_text(text, Origin::Local).unwrap()).unwrap();
    let i = lib.get(&id).unwrap();
    InstallRef { install: id.clone(), script_id: i.id.clone(), origin: "local".into(), version: i.active.version.clone(), digest: i.active.digest.clone() }
}
fn out(r: SampleRun) -> String { match r { SampleRun::Output(o) => o, x => panic!("{x:?}") } }
fn run(d: &std::path::Path, tag: &str, p: &str, input: &str, settings: Option<Json>) -> String { out(run_sample(&exe(), d, tag, &SampleCase { package: p, input, settings, run_ms: 5000 })) }
fn j(s: &str) -> Json { common::j(s) }

struct Log(Vec<Json>);
impl Log {
    fn step(&mut self, flow: &str, step: &str, kind: &str, seen: &str) { self.0.push(Json::obj(vec![("flow", Json::str(flow)), ("step", Json::str(step)), ("kind", Json::str(kind)), ("observed", Json::str(seen))])); }
    fn save(&self, name: &str) { if let Some(d) = std::env::var_os("CS_P45_LOG") { std::fs::write(std::path::Path::new(&d).join(name), encode_jcs(&Json::Arr(self.0.clone())) + "\n").unwrap(); } }
}
const INPUT: &str = "  周会  \n周会\n\n\n    fn main() {}\n  行动项：发周报  \n";

#[test]
fn p45_flow1_install_presets_pin_recommend_run_compare_partial_continue() {
    let d = fresh("p45-1");
    let mut log = Log(vec![]);
    let mut cat = catalog(&d.join("catalog"));
    let tidy = install(&mut cat, &pkg("example.tidy"));
    let dedupe = install(&mut cat, &pkg("example.dedupe"));
    let blank = install(&mut cat, &pkg("example.blanklines"));
    log.step("1", "安装文本整理（本机创建）", "正式兼容", &format!("安装身份 {}，摘要 {}…", &tidy.install[..8.min(tidy.install.len())], &tidy.digest[..12]));
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let m = manifest(&pkg("example.tidy"));
    let notes = p.preset_create(&tidy, &m, "会议纪要", &j(r#"{"bullet":"dash","collapseBlank":true,"keepIndent":false,"trimLines":true}"#)).unwrap();
    let code = p.preset_create(&tidy, &m, "保留代码缩进", &j(r#"{"bullet":"none","collapseBlank":false,"keepIndent":true}"#)).unwrap();
    p.preset_rename(code, 1, "代码").unwrap();
    log.step("1", "保存两种用法：会议纪要、保留代码缩进（改名为“代码”）", "实验", "两个常用动作，只含开关与选项");
    p.order_write(0, &OrderData { rev: 0, order: vec![], pins: vec![format!("preset:{notes}")], aliases: vec![(format!("preset:{code}"), "代码".into())].into_iter().collect() }).unwrap();
    log.step("1", "固定“会议纪要”，给“代码”起别名", "实验", "顺序修订 1");
    // Recognise the input (the host holds the selection it already read) and recommend.
    let f = detect::detect(&Probe::Text { text: Some(INPUT), complete: true }, Gate { may_read_body: true, ..Default::default() }, Budget { time: std::time::Duration::from_secs(1), ..Budget::default() });
    let ids = [&tidy, &dedupe, &blank].map(|w| Ident { install: &w.install, origin: &w.origin, id: &w.script_id, version: &w.version, digest: &w.digest });
    let rec = detect::recommend(&detect::capabilities(), &f, &ids);
    assert!(rec.iter().any(|(k, r)| k == &tidy.install && *r == "包含多行文本"), "{rec:?}");
    log.step("1", "选中多行文字，识别并给出推荐理由", "实验（选区为平台替身）", &format!("推荐 {} 项，理由“包含多行文本”", rec.len()));
    // Run with the pinned preset, frozen at the start; then the user edits and deletes it.
    let frozen = p.freeze(&m, &Json::Obj(vec![]), Some(notes), &tidy).unwrap().values;
    p.preset_edit(notes, 1, &m, &j(r#"{"bullet":"none"}"#)).unwrap();
    let r1 = run(&d, "f1", &pkg("example.tidy"), INPUT, Some(frozen));
    assert_eq!(r1, "- 周会\n- 周会\n\n- fn main() {}\n- 行动项：发周报\n", "the run kept the values frozen at its start");
    log.step("1", "运行“会议纪要”（运行中改动常用动作）", "正式兼容（子进程）+ 实验（冻结）", "在途运行沿用开始时的值");
    let d1 = cs_personal::diff::diff(INPUT, &r1, Default::default(), &Default::default());
    let cs_personal::diff::Diff::Changes { stats, .. } = &d1 else { panic!("{d1:?}") };
    log.step("1", "查看变化", "实验", &format!("修改 {} 行，删除 {} 行，相同 {} 行", stats.changed, stats.removed, stats.same));
    // Partial: the two "周会" lines through dedupe; then continue with blank-line tidy.
    let mut w = Session::open("win".into(), "run-1", &r1, false, Limits::default());
    let (a, b) = (0, r1.find("\n\n").unwrap() + 1);
    let dr = w.begin(0, Some((a, b)), &dedupe.install, cs_personal::samples::testable(&manifest(&pkg("example.dedupe"))), "s1".into()).unwrap();
    let o = derived_run(&exe(), &d, &pkg("example.dedupe"), &dr, None, &mut |_| {});
    let Ok(Finished::Candidate { id, .. }) = w.finish("s1", o) else { panic!() };
    w.apply(id).unwrap();
    assert_eq!(w.current().unwrap().1, "- 周会\n\n- fn main() {}\n- 行动项：发周报\n");
    log.step("1", "只选两行“周会”去重", "实验", "未选部分逐字节不变");
    let (rev, _) = w.current().unwrap();
    let dr = w.begin(rev, None, &blank.install, cs_personal::samples::testable(&manifest(&pkg("example.blanklines"))), "s2".into()).unwrap();
    let o = derived_run(&exe(), &d, &pkg("example.blanklines"), &dr, None, &mut |_| {});
    assert!(matches!(w.finish("s2", o), Ok(Finished::Revision(_))));
    log.step("1", "把结果继续交给“整理空行”", "实验", &format!("第 {} 版；未写系统剪贴板", w.current().unwrap().0));
    // Interruptions: the parent version is revoked; a restart keeps presets and order.
    w.revoke_parent();
    let (rev, _) = w.current().unwrap();
    assert!(w.begin(rev, None, &blank.install, Ok(()), "s3".into()).is_err());
    log.step("1", "插入：父版本撤回", "实验", "不能继续处理");
    p.preset_delete(code).unwrap();
    drop(p);
    let p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    assert_eq!(p.presets(&tidy.install).unwrap().len(), 1);
    assert_eq!(p.order_read().unwrap().pins, [format!("preset:{notes}")]);
    log.step("1", "插入：删除“代码”并重启", "实验", "剩 1 个常用动作，固定保留");
    // No grant and no history from any of it.
    assert!(cat.get(&tidy.install).unwrap().grants.is_empty());
    let c = rusqlite::Connection::open(d.join("history.sqlite")).unwrap();
    for t in ["records", "task_journal", "action_journal", "start_markers"] { assert_eq!(c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap(), 0, "{t}"); }
    log.step("1", "核对：授权与历史", "正式兼容", "授权 0；历史、启动标记、任务与动作账本 0");
    log.save("flow1.json");
    drop((p, c));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p45_flow2_samples_catch_a_bad_package_then_the_update_check() {
    let d = fresh("p45-2");
    let mut log = Log(vec![]);
    let mut cat = catalog(&d.join("catalog"));
    // An "AI-style" package: tidy-looking, but it compares lines without case.
    let bad = pkg("example.dedupe").replace("if (seen[\"k\" + key]) continue;\n    seen[\"k\" + key] = true;", "if (seen[\"k\" + key.toLowerCase()]) continue;\n    seen[\"k\" + key.toLowerCase()] = true;");
    let w = install(&mut cat, &bad);
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let cases = [("保序", "b\na\nb\n", "b\na\n"), ("大小写", "Apple\napple\n", "Apple\napple\n"), ("空行", "a\n\na\n", "a\n\n")];
    let ids: Vec<i64> = cases.iter().map(|(n, i, x)| p.sample_create(&w, None, n, i, x).unwrap()).collect();
    log.step("2", "写三个虚构样例", "实验", "保序、大小写、空行");
    let check = |p: &Personal, pkg: &str| ids.iter().map(|id| check_sample(&exe(), &d, p, pkg, &w, &p.sample(*id).unwrap(), 5000)).collect::<Vec<_>>();
    let r = check(&p, &bad);
    assert_eq!(r.iter().map(|(v, _)| v.label()).collect::<Vec<_>>(), ["通过", "输出不同", "通过"]);
    let old_out = r[1].1.clone().unwrap().output;
    log.step("2", "检查 AI 风格的错误包", "实验（真实子进程、隔离）", &format!("1 个失败，旧输出 {old_out:?}；未调用任何外部 AI"));
    let fixed = pkg("example.dedupe");
    let r = check(&p, &fixed);
    assert!(r.iter().all(|(v, _)| *v == Verdict::Pass));
    log.step("2", "修正后重跑", "实验", "3 个通过");
    // Update check on tidy: 1.1.0 drops the "dash" option.
    let tidy = install(&mut cat, &pkg("example.tidy"));
    let m = manifest(&pkg("example.tidy"));
    let notes = p.preset_create(&tidy, &m, "会议纪要", &j(r#"{"bullet":"dash"}"#)).unwrap();
    let next = pkg("example.tidy").replace(r#""version":"1.0.0""#, r#""version":"1.1.0""#).replace(r#""options":["none","dash"]"#, r#""options":["none","star"]"#).replace(r#"set.bullet === "dash""#, r#"set.bullet === "star""#);
    let k = Candidate { old: m.clone(), new: manifest(&next), old_digest: tidy.digest.clone(), new_digest: cs_contract::sha256_hex(next.as_bytes()), old_blocked: None, trial_allowed: true, perms_added: vec![], missing_deps: vec![], revoked: (false, false) };
    let rep = p.impact(&tidy.install, &k).unwrap();
    assert!(matches!(rep.presets[0].2, PresetImpact::NeedsCheck(_)));
    log.step("2", "更新检查：新版不再提供 dash", "正式兼容（版本页）+ 实验（影响）", "会议纪要：需检查");
    let s = p.sample_create(&tidy, None, "多行", "  a\nb\n", "a\nb\n").unwrap();
    let si = compare_versions(&exe(), &d, &p, &tidy, &k, &pkg("example.tidy"), &next, &p.sample(s).unwrap());
    assert!(matches!(si, SampleImpact::Ran { old: Some(_), .. }));
    log.step("2", "用样例试新旧版本", "实验", &si.label());
    // The user cancels: nothing changed. Then repairs the preset instead and the report is fresh.
    assert_eq!(p.preset(notes).unwrap().state, "ok");
    let r = p.preset(notes).unwrap().revision;
    p.preset_edit(notes, r, &manifest(&next), &j(r#"{"bullet":"star"}"#)).unwrap();
    assert!(!p.impact_valid(&tidy.install, &k, &rep), "a repair voids the old report");
    log.step("2", "取消更新；改为修复常用动作后重新核实", "实验", "旧报告作废，需重新核实");
    log.save("flow2.json");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p45_flow3_glossary_data_migration_and_dependencies() {
    let d = fresh("p45-3");
    let mut log = Log(vec![]);
    let mut cat = catalog(&d.join("catalog"));
    let tidy = install(&mut cat, &pkg("example.tidy"));
    let blank = install(&mut cat, &pkg("example.blanklines"));
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let g = p.glossary_create("固定替换", &[e("周会", "周例会")]).unwrap();
    p.glossary_bind(g, &Target::Tool(tidy.install.clone())).unwrap();
    p.glossary_bind(g, &Target::Tool(blank.install.clone())).unwrap();
    p.sample_create(&blank, None, "空行", "a\n\n\nb\n", "a\n\nb\n").unwrap();
    let raw = run(&d, "g1", &pkg("example.tidy"), "周会\n", None);
    assert_eq!(p.glossary_freeze(&tidy.install, None).unwrap().apply(&raw).unwrap().0, "周例会\n");
    log.step("3", "绑定词表并运行", "实验（宿主替换）+ 正式兼容（子进程）", "周会 → 周例会");
    let r = p.glossary(g).unwrap().revision;
    p.glossary_edit(g, r, "固定替换", &[e("周会", "全员会")]).unwrap();
    assert_eq!(p.glossary_freeze(&tidy.install, None).unwrap().apply(&raw).unwrap().0, "全员会\n");
    log.step("3", "更新词表", "实验", "下一次运行用新版");
    let inv = p.inventory(&tidy).unwrap();
    assert_eq!(inv.shared.len(), 1);
    log.step("3", "查看占用", "实验", &format!("独占 {} 字节；共享词表 1 个（另 {} 处在用）", inv.own_bytes, inv.shared[0].3));
    let plan = p.clean_plan(&tidy, Action::UnbindGlossaries, 0).unwrap();
    p.clean(&tidy, &plan, false).unwrap();
    assert_eq!(p.glossary_bindings(g).unwrap(), vec![Target::Tool(blank.install.clone())]);
    log.step("3", "解绑", "实验", "另一工具的绑定保留");
    // Migrate to library B that has only tidy; samples not ticked.
    let text = p.export_pack(&Choice { installs: vec![tidy.clone(), blank.clone()], samples: false, glossaries: true, sources: vec![] }).unwrap();
    let mut cat_b = catalog(&d.join("catalog-b"));
    let tidy_b = install(&mut cat_b, &pkg("example.tidy"));
    let db = d.join("b");
    std::fs::create_dir_all(&db).unwrap();
    let mut pb = Personal::open(&db.join("history.sqlite"), Experiments::all()).unwrap();
    let rc = pb.import_pack(&text, &[tidy_b.clone()], Conflict::Skip, None).unwrap();
    assert_eq!(rc.samples, 0, "unticked samples not copied");
    log.step("3", "迁移到另一库（不勾选样例）", "实验", &format!("词表 {}，绑定 {}，样例 0", rc.glossaries, rc.bindings));
    // Dependencies: B lacks blanklines; install it, then its glossary binding comes back by
    // the user's choice of the unbound bundle (here the pack had nothing else for it).
    let blank_b = install(&mut cat_b, &pkg("example.blanklines"));
    let rc2 = pb.import_pack(&text, &[tidy_b.clone(), blank_b.clone()], Conflict::Skip, None).unwrap();
    assert!(rc2.bindings >= 1);
    let gb = pb.glossaries().unwrap()[0].id;
    assert!(pb.glossary_bindings(gb).unwrap().contains(&Target::Tool(blank_b.install.clone())));
    log.step("3", "补齐依赖后再次导入", "实验", "新装的整理空行重新绑定词表");
    let raw_b = run(&d, "g2", &pkg("example.blanklines"), "周会\n\n\n周会\n", None);
    assert_eq!(pb.glossary_freeze(&blank_b.install, None).unwrap().apply(&raw_b).unwrap().0, "全员会\n\n全员会\n");
    log.step("3", "在新库再次运行", "正式兼容（子进程）+ 实验", "结果与原库一致");
    // No grants, settings or credentials moved.
    assert!(cat_b.get(&tidy_b.install).unwrap().grants.is_empty() && cat_b.get(&blank_b.install).unwrap().grants.is_empty());
    let c = rusqlite::Connection::open(db.join("history.sqlite")).unwrap();
    for t in ["credential_refs", "script_settings"] { assert_eq!(c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap_or(0), 0, "{t}"); }
    log.step("3", "核对：授权、设置、凭据", "正式兼容", "均为 0");
    log.save("flow3.json");
    drop((p, pb, c));
    std::fs::remove_dir_all(&d).unwrap();
}
