//! P23-01 / P23-02: the everyday text samples (P8) along the path a user takes, over a real
//! executor child and the shared host: content chosen (selection or a history card) →
//! parameters (manifest defaults, or the ask form) → run → delivery, in one library. Each row
//! records which step is real here and which is a stand-in. Then the result that was copied is
//! taken into history the way the host takes any copy, and nothing starts again.
mod common;
use common::*;
use cs_harness::*;
use std::path::Path;

fn lab(id: &str) -> String { std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../examples/text/packages/{id}.vps"))).unwrap() }
fn prefix() -> String { lab("example.prefix") }
fn set(pkg: &str, from: &str, to: &str) -> String { assert!(pkg.contains(from), "{from}"); pkg.replacen(from, to, 1) }

struct Step { id: &'static str, source: &'static str, params: &'static str, end: String, delivery: &'static str, out: String }
fn go(dir: &Path, pkg: &str, mut c: Case) -> Outcome {
    let k = Combo { pkg: pkg.to_string(), case: c.clone(), fault: None, store: StoreFirst::Nothing };
    c.name = format!("{}-{}", c.name, std::process::id());
    let (mut l, _) = live_fresh(dir, &k);
    run_case(&mut l, pkg, &c)
}
fn out(o: &Outcome) -> String {
    match o.delivery { "copied" => o.clipboard.text.clone(), "panel" => o.panel.clone().or_else(|| o.items.first().map(|i| i.text.clone())).unwrap_or_default(), _ => String::new() }
}

#[test]
fn p23_everyday_text_paths_in_one_library() {
    let dir = fresh("p23-flow");
    let mut steps: Vec<Step> = Vec::new();
    let mut push = |id, source, params, o: &Outcome| steps.push(Step { id, source, params, end: o.end.clone(), delivery: o.delivery, out: out(o) });
    // 1. Trim (K5) from the selection, defaults.
    let o = go(&dir, &trim(), Case::new("trim", "  周报  "));
    assert_eq!((o.delivery, out(&o).as_str()), ("copied", "周报"));
    push("local.trim", "selection", "none", &o);
    // 2. Blank lines from a history card.
    let mut c = Case::new("blank", "第一段\r\n\r\n\u{3000}\r\n第二段\r\n");
    c.source = Source::Card;
    let o = go(&dir, &lab("example.blanklines"), c);
    assert_eq!((o.delivery, out(&o).as_str()), ("copied", "第一段\r\n\r\n第二段\r\n"), "{:?} {:?}", o.error, o.stages.iter().map(|s| format!("{} {} {}", s.stage, s.status, cs_contract::json::encode_jcs(&s.detail))).collect::<Vec<_>>());
    push("example.blanklines", "history card", "manifest default 合并为一个空行", &o);
    // 3. Dedupe, mixed line breaks, stable order, first occurrence kept as written.
    let o = go(&dir, &lab("example.dedupe"), Case::new("dedupe", "甲\r\n乙\n甲\r\n丙\r乙\n"));
    assert_eq!((o.delivery, out(&o).as_str()), ("copied", "甲\r\n乙\n丙\r"));
    push("example.dedupe", "selection", "defaults", &o);
    // 4. Join with 顿号, CRLF, full-width blank items skipped, repeated items kept in order.
    let join = set(&lab("example.join"), r#""default":"逗号""#, r#""default":"顿号""#);
    let o = go(&dir, &join, Case::new("join", "张三\r\n\u{3000}\r\n李四\r\n张三\r\n\r\n王五\r\n"));
    assert_eq!((o.delivery, out(&o).as_str()), ("copied", "张三、李四、张三、王五"));
    push("example.join", "selection", "separator=顿号 (variant default)", &o);
    // 5. JSON layout: a panel, never the clipboard.
    let o = go(&dir, &lab("example.jsonfmt"), Case::new("json", r#"{"a":1.50}"#));
    assert_eq!((o.delivery, o.clipboard.text.as_str()), ("panel", "old"));
    push("example.jsonfmt", "selection", "defaults", &o);
    // 6. Ask for a prefix (the form is answered by the synthetic user).
    let mut c = Case::new("prefix", "正文");
    c.answers = vec![Answer::Submit(j(r#"{"prefix":"【草稿】"}"#))];
    let o = go(&dir, &prefix(), c);
    assert_eq!((o.delivery, out(&o).as_str()), ("copied", "【草稿】正文"));
    push("example.prefix", "selection", "ui.ask answered", &o);
    // 7. Same ask, cancelled: nothing written.
    let mut c = Case::new("prefix-cancel", "正文");
    c.answers = vec![Answer::Cancel];
    let o = go(&dir, &prefix(), c);
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("CANCELLED", "none", "old"));
    push("example.prefix", "selection", "ui.ask cancelled", &o);

    // P23-02: what was copied comes back into history as an ordinary copy and starts nothing.
    let store = cs_store::Store::open(&dir.join("history.sqlite")).unwrap();
    let (markers, records) = (store.count("start_markers"), store.count("records"));
    let tasks = cs_store::journal::Journal::open(&dir.join("history.sqlite")).unwrap().summaries().unwrap().len();
    let id = store.ordinary_copy(&cs_store::Original::text("张三、李四、张三、王五"), "vpaste").unwrap();
    assert!(id > 0);
    assert_eq!(store.count("start_markers"), markers, "no start from a copy");
    assert_eq!(store.count("records"), records + 1, "one ordinary record");
    assert_eq!(cs_store::journal::Journal::open(&dir.join("history.sqlite")).unwrap().summaries().unwrap().len(), tasks, "no task from a copy");
    assert_eq!(tasks, 7, "seven user-started tasks, each once");
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);

    let mut log = String::from("sample\tcontent\tparams\tend\tdelivery\toutput\n");
    for s in &steps { log.push_str(&format!("{}\t{}\t{}\t{}\t{}\t{:?}\n", s.id, s.source, s.params, s.end, s.delivery, s.out)); }
    print!("{log}");
    if let Ok(d) = std::env::var("CS_P23_OUT") { std::fs::create_dir_all(&d).unwrap(); std::fs::write(Path::new(&d).join("p23-paths.tsv"), &log).unwrap(); }
}

/// P23-02: running a sample again on its own result changes nothing (stable order, no drift).
#[test]
fn p23_running_again_on_the_result_is_stable() {
    let dir = fresh("p23-again");
    for (id, input) in [("example.dedupe", "甲\r\n乙\n甲\r\n丙\r乙\n"), ("example.blanklines", "a\n\n\n\u{3000}\nb\n"), ("example.join", "一\n二\n一\n")] {
        let pkg = lab(id);
        let o1 = go(&dir, &pkg, Case::new("once", input));
        let o2 = go(&dir, &pkg, Case::new("twice", &out(&o1)));
        assert_eq!(out(&o2), out(&o1), "{id}: idempotent on its own result");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
