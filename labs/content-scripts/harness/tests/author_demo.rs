//! P9-06: one complete author journey, end to end, with every step marked as measured here
//! or simulated by a hand-written sample. No online model is called anywhere; the two "AI
//! replies" are the hand-written samples in checks/tests/ai-guide (SAMPLES.tsv says so), so
//! nothing here says how a real model behaves.
//!
//! Journey A (r02): request → short guide → reply 1 (uses Set, rejected) → offline check and
//! the author screen's host fact name the line and the fix → repair prompt → reply 2 → offline
//! check passes → directory import and start check → first run on both engines.
//! Journey B (r07): reply 1 imports but returns text for a panel (a hint, not a rejection) →
//! repair prompt → reply 2 → first run.
//!
//! With CS_REPORT_DIR set the trace is written as author-demo.json and author-demo.md.
#[path = "../../catalog/tests/common/mod.rs"]
mod common;

use common::*;
use cs_catalog::library::{preview_file, Library, Origin};
use cs_checks::author;
use cs_contract::json::{encode_jcs, Json};
use cs_harness::*;

fn sample(name: &str) -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../checks/tests/ai-guide").join(name)).unwrap()
}
fn request(case: &str) -> String {
    let t = sample("SAMPLES.tsv");
    t.lines().find(|l| l.starts_with(&format!("{case}\t"))).unwrap().split('\t').nth(1).unwrap().to_string()
}

struct Trace { steps: Vec<(String, &'static str, String)> }
impl Trace {
    fn sim(&mut self, step: &str, what: String) { self.steps.push((step.into(), "人工样本模拟", what)); }
    fn real(&mut self, step: &str, what: String) { self.steps.push((step.into(), "本地实测", what)); }
    fn json(&self) -> Json {
        Json::Arr(self.steps.iter().map(|(s, k, w)| Json::obj(vec![("how", Json::str(*k)), ("step", Json::str(s)), ("what", Json::str(w))])).collect())
    }
}

fn first_run(t: &mut Trace, text: &str, input: &str, case: &str) -> Outcome {
    // Directory import and start check, in a throwaway library.
    let dir = std::env::temp_dir().join(format!("cs-demo-{}-{case}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let k = keys();
    let mut lib = Library::new(&dir, "windows", host(&registry()), root(&k));
    let pv = preview_file(text.as_bytes(), Origin::Private).expect("the revised reply imports");
    assert!(pv.runnable);
    let inst = lib.install(&pv).unwrap();
    lib.can_start(&inst, NOW).expect("the library lets it start");
    t.real("目录导入", format!("预览可运行，安装为 {inst}，启动检查通过（来源未验证）"));
    let _ = std::fs::remove_dir_all(&dir);
    let o = on_both_engines(text, &Case::new(case, input), "87");
    assert_eq!(o.end, "OK", "{case}: first run");
    let items: Vec<String> = o.items.iter().map(|i| format!("{}={}", i.label, i.text)).collect();
    t.real("首次运行", format!("QuickJS-NG 实时运行并回放一致，结束 {}，面板 {}，剪贴板仍为 {:?}", o.end, items.join("；"), o.clipboard.text));
    o
}

fn write(name: &str, t: &Trace) {
    let Ok(d) = std::env::var("CS_REPORT_DIR") else { return };
    let d = std::path::Path::new(&d);
    std::fs::write(d.join(format!("{name}.json")), encode_jcs(&t.json()) + "\n").unwrap();
    let mut md = String::from("| 步骤 | 方式 | 内容 |\n|---|---|---|\n");
    for (s, k, w) in &t.steps { md.push_str(&format!("| {s} | {k} | {} |\n", w.replace('|', "／").replace('\n', "<br>"))); }
    std::fs::write(d.join(format!("{name}.md")), md).unwrap();
}

#[test]
fn journey_a_rejected_reply_is_repaired_and_runs() {
    let mut t = Trace { steps: vec![] };
    t.sim("自然语言需求", request("r02"));
    let g = cs_fixtures::read(&cs_fixtures::design_dir(), "vPaste脚本生成说明-简版.md");
    assert!(g.contains("## 复制给 AI 的说明"));
    t.real("生成说明", "复制简版说明的“复制给 AI 的说明”一节（私有设计副本）".into());
    let r1 = sample("r02-reply-1.txt");
    t.sim("外部 AI 第 1 次回复", "手写样本 r02-reply-1.txt（用了 Set）".into());

    let rep = author::check_text(&r1);
    assert!(!rep.accepted);
    let e = &rep.findings[0];
    assert_eq!(e.kind.as_str(), "body");
    assert!(e.fix.contains("Object.create(null)"));
    t.real("离线检查", format!("{}：第 {} 行第 {} 列，{}；改法：{}", rep.verdict(), e.line.unwrap_or(0), e.column.unwrap_or(0), e.message, e.fix));

    let fact = author::host_import_fact(&r1);
    assert_eq!(fact.get("ok"), Some(&Json::Bool(false)));
    assert_eq!(fact.get("line").and_then(Json::as_int), e.line.map(|l| l as i64), "the screen and the check name the same line");
    t.real("作者界面", "宿主导入事实与离线检查同一行同一改法（界面判定由 ui/test/paths.test.js 的 ai-r02-reply-1 覆盖）".into());

    let prompt = rep.repair_prompt().expect("a rejected reply has a repair prompt");
    assert!(!prompt.contains("new Set") && !prompt.contains("ctx.input.text"), "the prompt carries no script text");
    t.real("修订提示", prompt.clone());

    let r2 = sample("r02-reply-2.txt");
    t.sim("外部 AI 第 2 次回复", "手写样本 r02-reply-2.txt（按修订提示改用 Object.create(null)）".into());
    let rep2 = author::check_text(&r2);
    assert!(rep2.accepted && rep2.runnable, "{}", rep2.to_text("r02-2"));
    assert!(rep2.findings.iter().all(|f| f.level == author::Level::Hint));
    t.real("离线检查（修订后）", rep2.verdict().to_string());

    let o = first_run(&mut t, &r2, "张三, 李四，张三,王五", "demo-a");
    let items: Vec<(&str, &str)> = o.items.iter().map(|i| (i.label.as_str(), i.text.as_str())).collect();
    assert_eq!(items, [("1", "张三"), ("2", "李四"), ("3", "王五")]);
    assert_eq!(o.clipboard.text, "old");
    write("author-demo-a", &t);
}

#[test]
fn journey_b_hinted_reply_is_repaired_and_runs() {
    let mut t = Trace { steps: vec![] };
    t.sim("自然语言需求", request("r07"));
    let r1 = sample("r07-reply-1.txt");
    t.sim("外部 AI 第 1 次回复", "手写样本 r07-reply-1.txt（面板输出却返回 text）".into());
    let rep = author::check_text(&r1);
    assert!(rep.accepted, "a wrong return type is not an import error");
    let h = rep.findings.iter().find(|f| f.kind.as_str() == "result").expect("the result hint");
    t.real("离线检查", format!("{}；提示：第 {} 行，{}；改法：{}", rep.verdict(), h.line.unwrap_or(0), h.message, h.fix));
    // Without the fix the host refuses the result at run time; the check said so before.
    let bad = on_both_engines(&r1, &Case::new("demo-b-before", "一二\n三"), "87");
    assert_ne!(bad.end, "OK");
    t.real("未修订直接运行", format!("宿主拒绝结果，结束 {}，剪贴板仍为 {:?}", bad.end, bad.clipboard.text));
    let prompt = rep.repair_prompt().unwrap();
    t.real("修订提示", prompt);
    let r2 = sample("r07-reply-2.txt");
    t.sim("外部 AI 第 2 次回复", "手写样本 r07-reply-2.txt".into());
    assert!(author::check_text(&r2).runnable);
    let o = first_run(&mut t, &r2, "一二\n三", "demo-b");
    let items: Vec<(&str, &str)> = o.items.iter().map(|i| (i.label.as_str(), i.text.as_str())).collect();
    assert_eq!(items, [("字符", "4"), ("行", "2")]);
    write("author-demo-b", &t);
}
