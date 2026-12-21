//! Shared by the P3-03 / P3-04 journal tests: packages, cases, a real executor process and
//! reopening the history file with fresh connections.
#![allow(dead_code)]
use cs_contract::json::{parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;
use cs_services::Behavior;
use cs_store::journal::{Journal, TaskSummary};
use cs_store::Store;
use cs_tool::{Binding, ToolScript};
use std::path::{Path, PathBuf};

pub fn exe() -> PathBuf { PathBuf::from(env!("CARGO_BIN_EXE_cs-executor")) }
pub fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn sample(id: &str) -> String { k5_samples(&design_dir()).into_iter().find(|s| s.contains(&format!("\"id\":\"{id}\""))).unwrap_or_else(|| panic!("{id}")) }
pub fn trim() -> String { sample("local.trim") }
pub fn mail() -> String { sample("example.mail") }
pub fn crop() -> String { sample("example.crop") }
pub fn askecho() -> String { std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/text/packages/example.askecho.vps")).unwrap() }
pub fn looping() -> String {
    let m = r#"{"id":"example.loop","name":"不返回","description":"一直循环，用于时限","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  for (;;) {{}}\n}}\n")
}
pub fn tool() -> String {
    let m = r#"{"id":"me.toolcheck","name":"工具检查","description":"用本机已绑定的检查工具处理文字","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"high","input":["text"],"output":"panel","permissions":[{"op":"local.exec","key":"toolA"}],"settings":[],"dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}],"assets":[]}"#;
    let body = r#"  const r = await ctx.local.exec({ key: "toolA", args: ["--check", "a b"], stdin: ctx.input.text });
  return { type: "panel", items: [{ label: "工具输出", text: r.stdout }] };"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n")
}
fn png() -> Vec<u8> {
    let c = [255u8, 0, 0, 255];
    cs_image::encode_png(&cs_image::Raster::new(4, 3, vec![c; 12]), None)
}

/// A named combination: package, case, executor fault and what to do to the store first.
pub struct Combo { pub pkg: String, pub case: Case, pub fault: Option<&'static str>, pub store: StoreFirst }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StoreFirst { Nothing, HoldWriteLock, ChangePolicy, Ambiguous(cs_store::Fault) }

pub fn combo(name: &str) -> Combo {
    let mut c = Case::new(name, "  a  b  ");
    let mut pkg = trim();
    let mut fault = None;
    let mut store = StoreFirst::Nothing;
    let mail_case = |c: &mut Case, b: Behavior| { c.input = "周报".into(); c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))]; c.previews = vec![PreviewAct::Confirm]; c.bind = vec!["account".into()]; c.mail = Some(b); };
    match name {
        "trim-ok" | "kill-before-commit" | "kill-after-commit" => {}
        "budget-expiry" => { pkg = looping(); c.run_ms = 300; }
        "sqlite-busy" => store = StoreFirst::HoldWriteLock,
        "revoked-before-commit" => store = StoreFirst::ChangePolicy,
        "paused-while-running" => c.during = During::Revoke,
        "cancel-in-flight" => c.during = During::Cancel,
        "kill-while-js-runs" => { pkg = looping(); c.run_ms = 600_000; }
        "kill-while-waiting-reply" | "exit-while-waiting-reply" | "upgrade-while-waiting-reply" => { pkg = askecho(); c.input = "x".into(); c.answers = vec![Answer::Cancel]; }
        "kill-before-delegation" | "kill-after-intent" => { pkg = mail(); mail_case(&mut c, Behavior::Answer); }
        "taken-no-receipt" => { pkg = mail(); mail_case(&mut c, Behavior::Silent); }
        "mail-accepted" => { pkg = mail(); mail_case(&mut c, Behavior::Answer); }
        // P4 F-11c: the mail adapter proves it did not take the request.
        "mail-not-taken" | "kill-before-not-taken-answer" => { pkg = mail(); mail_case(&mut c, Behavior::NotTaken); }
        "not-taken" => {
            pkg = tool(); c.input = "第一行".into(); c.tool = Some(ToolScript::NotStarted); c.trust = TrustAct::Trust;
            c.bindings = vec![Binding { key: "toolA".into(), platform: "windows".into(), publisher: "Synthetic Ltd".into(), version: "1.0.0".into(), fingerprint: "f1".repeat(32), object: "synthetic-tool-A".into() }];
        }
        "save-as-cancel" => { pkg = crop(); c = Case::image(name, png()); c.answers = vec![Answer::Submit(j(r#"{"x":1,"y":0,"width":2,"height":2}"#))]; c.save = SaveChoice::Cancel; }
        "temporary-kill" => { pkg = looping(); c.run_ms = 600_000; c.source = Source::UseOnce; c.paused = true; }
        "executor-crash" => fault = Some("exit-after-start"),
        "commit-unknown-applied" => store = StoreFirst::Ambiguous(cs_store::Fault::AmbiguousCommitApplied),
        "commit-unknown-rolled-back" => store = StoreFirst::Ambiguous(cs_store::Fault::AmbiguousCommitRolledBack),
        other => panic!("no combination {other}"),
    }
    Combo { pkg, case: c, fault, store }
}

/// A Live over a real executor child, with the store prepared as the combination asks.
/// Returns the live and, for a held write lock, the connection that holds it.
pub fn live(dir: &Path, k: &Combo) -> (Live<Child>, Option<rusqlite::Connection>) {
    prepare(Live::with_exec(Child::spawn(&exe(), RUN_ID, BUILD, k.fault), dir, &k.case), dir, k)
}
/// P16: as `live`, with a host-minted run identity (the normal path).
pub fn live_fresh(dir: &Path, k: &Combo) -> (Live<Child>, Option<rusqlite::Connection>) {
    prepare(Live::spawn_fresh(&exe(), dir, &k.case, k.fault, &mut cs_harness::ids::OsIds::default()).expect("run ids"), dir, k)
}
/// P16-03: as `live`, with ids from an explicit source (deterministic tests).
pub fn live_from(dir: &Path, k: &Combo, src: &mut dyn cs_harness::ids::IdSource) -> Result<(Live<Child>, Option<rusqlite::Connection>), cs_harness::ids::IdError> {
    Ok(prepare(Live::spawn_fresh(&exe(), dir, &k.case, k.fault, src)?, dir, k))
}
fn prepare(mut l: Live<Child>, dir: &Path, k: &Combo) -> (Live<Child>, Option<rusqlite::Connection>) {
    let mut lock = None;
    match k.store {
        StoreFirst::Nothing => {}
        StoreFirst::HoldWriteLock => {
            let c = rusqlite::Connection::open(dir.join("history.sqlite")).unwrap();
            c.execute_batch("BEGIN IMMEDIATE").unwrap();
            lock = Some(c);
        }
        StoreFirst::ChangePolicy => { rusqlite::Connection::open(dir.join("history.sqlite")).unwrap().execute("UPDATE policy SET revision = revision + 1", []).unwrap(); }
        StoreFirst::Ambiguous(f) => l.store.fault = f,
    }
    (l, lock)
}

pub fn fresh(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p303-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// What the history file holds, read through fresh connections.
#[derive(Debug)]
pub struct Db { pub tasks: Vec<TaskSummary>, pub records: i64, pub markers: i64 }
pub fn read_db(dir: &Path, recover: bool) -> Db {
    let p = dir.join("history.sqlite");
    let j = Journal::open(&p).unwrap();
    let tasks = if recover { j.recover().unwrap() } else { j.summaries().unwrap() };
    let s = Store::open(&p).unwrap();
    Db { tasks, records: s.count("records"), markers: s.count("start_markers") }
}
/// The same, through read-only connections that take no lock (for use at a sync point).
pub fn peek(dir: &Path) -> Db {
    let p = dir.join("history.sqlite");
    let j = Journal::open_read_only(&p).unwrap();
    let tasks = j.summaries().unwrap_or_default();
    let c = rusqlite::Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let n = |t: &str| c.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    Db { tasks, records: n("records"), markers: n("start_markers") }
}
pub fn task_str(db: &Db) -> String {
    match db.tasks.as_slice() {
        [] => "无任务行".into(),
        [t] => format!("{:?}/{}/{}{}{}{}", t.status, t.end_code.as_deref().unwrap_or("-"), t.stage.as_str(), if t.restarted { "/restarted" } else { "" }, if t.unsaved_result { "/unsaved" } else { "" },
            t.actions.iter().map(|a| format!(" {}:{:?}", a.kind, a.state)).collect::<String>()),
        many => format!("{} 行", many.len()),
    }
}

/// One row of the P3-04 table, written to $CS_P3_TRACE_DIR/p304-<case>.tsv.
pub fn table_row(cols: &[(&str, String)]) {
    if let Some(dir) = std::env::var_os("CS_P3_TRACE_DIR") {
        let name = cols.iter().find(|(k, _)| *k == "case").map(|(_, v)| v.clone()).unwrap();
        let line = cols.iter().map(|(k, v)| format!("{k}={}", v.replace(['\t', '\n'], " "))).collect::<Vec<_>>().join("\t");
        std::fs::write(Path::new(&dir).join(format!("p304-{name}.tsv")), line + "\n").unwrap();
    }
}

// ---- P15 risk entry (harness/tests/risks.rs). P14 used the fixed run id ("fixed"); P16
// mints one per run ("random").
pub fn ids_mode() -> &'static str { "random" }
/// The next task's Live in a library that may already hold earlier tasks.
pub fn next_live(dir: &Path, k: &Combo) -> (Live<Child>, Option<rusqlite::Connection>) { live_fresh(dir, k) }
/// What the current session tells the user about records it could not save (P18-02:
/// Live::session_note; P14 had nothing).
pub fn session_note(l: &Live<Child>) -> String { l.session_note().unwrap_or_default() }
/// What recovery shows (P18-03: cs_store::journal::reading, from durable rows only; P14 said
/// "未产生结果" for every task short of `js`).
pub fn recovery_view(db: &Db) -> String {
    db.tasks.iter().map(|t| cs_store::journal::reading(t).iter()
        .map(|l| format!("{}{}:{}", l.request.as_deref().map(|r| format!("{}/", r)).unwrap_or_default(), l.reading.as_str(), l.prompt))
        .collect::<Vec<_>>().join(" | ")).collect::<Vec<_>>().join("; ")
}

// ---- P17: translate in real mode (one consent answer, bound credential).
pub fn translate_pkg() -> String { sample("example.translate") }
pub fn translate_case(name: &str, b: Behavior) -> Case {
    let mut c = Case::new(name, "周五交付");
    c.mode = RunMode::Real;
    c.translate = Some(b);
    c.answers = vec![Answer::Submit(Json::str("once"))];
    c.bind = vec!["token".into()];
    c
}
/// Whether the host sent a finish frame (P17: withheld for a terminal wire 1 cannot carry).
pub fn host_finished(o: &Outcome) -> bool {
    o.frames.iter().any(|f| f.from == 'H' && parse(&f.body, &ParseOptions::WIRE).ok().and_then(|v| v.get("kind").and_then(Json::as_str).map(|k| k == "finish")).unwrap_or(false))
}

#[cfg(windows)]
pub fn wire_stub(dir: &Path, name: &str, versions: Option<&str>, keep_wire: bool, fault: Option<&str>) -> PathBuf {
    let binary = dir.join(format!("{name}.exe"));
    let status = std::process::Command::new("rustc")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/common/wire_stub.rs"))
        .arg("-o").arg(&binary)
        .env("CS_STUB_EXECUTOR", exe()).env("CS_STUB_VERSIONS", versions.unwrap_or("-"))
        .env("CS_STUB_KEEP", keep_wire.to_string()).env("CS_STUB_FAULT", fault.unwrap_or(""))
        .status().expect("rustc for the Windows wire stand-in");
    assert!(status.success(), "build wire stand-in {name}");
    binary
}
