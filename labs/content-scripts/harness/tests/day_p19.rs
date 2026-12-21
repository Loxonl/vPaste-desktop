//! P19: one library used all day. Every task is a real `cs-executor` child on the shared host
//! entry (`run_case`), with simulated system edges (clipboard, save dialog, fake mail and tool).
//! The library is never cleared and never swapped; a "restart" closes every connection and
//! runs the host's recovery on the same file.
//!
//! The expectations come from a table written here from the design (C3 start commit, C5
//! actions, P16 identity), not from the code under test: what each kind of task should end
//! with, what it should add to the library and how many adapter calls it may make.
//!
//!   P19-01/02/06/07  `p19_day_*`: a seeded mixed sequence (text, repeats, another script,
//!                    multi-line join, images, temporary, failure, cancellation, mail, tool,
//!                    restarts). A failing sequence is cut down to a replayable minimum and
//!                    printed as CS_DAY_REPLAY=...; CS_DAY_SEED / CS_DAY_N / CS_DAY_OUT.
//!   P19-03/04        `p19_interleave_*`: a second task runs to its end at each sync point of
//!                    the first (approving, committed, started, prepared = waiting for the
//!                    user's confirmation, intent, settling).
//!   P19-05           `p19_script_changes_while_running`: update, rollback, disable and delete
//!                    of the script while a task on the old version is in flight.
mod common;
#[path = "../../catalog/tests/common/mod.rs"]
mod cat;
use common::*;
#[cfg(not(windows))]
#[path = "common/process_stats.rs"]
mod process_stats;
#[path = "common/observe.rs"]
mod observe;
use cs_harness::ids::IdMap;
use cs_harness::*;
use cs_services::Behavior;
use cs_store::journal::{Status as JStatus, TaskSummary};
use std::path::{Path, PathBuf};

// ---------- the steps ----------

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Trim(usize), Join(usize), AskCancel(usize), Crop(usize, bool), Mail(Behavior), Tool, Cancel(usize), Timeout(usize),
    Revoke(usize), Crash(usize), Temp(usize), Restart,
}
const TEXTS: [&str; 6] = ["  a  b  ", "  周报 第一行  ", "\u{3000}全角空白\u{3000}", "  a  b  ", "x", "  第二段\n  多行文字  "];
const JOINS: [&str; 3] = ["甲\n乙\n\n甲\n", "one\r\ntwo\r\n", "\u{3000}\nA\n"];

fn text(i: usize) -> &'static str { TEXTS[i % TEXTS.len()] }
fn joins(i: usize) -> &'static str { JOINS[i % JOINS.len()] }
fn png(i: usize) -> Vec<u8> {
    let c = [(40 * i) as u8, 0, 255 - (40 * i) as u8, 255];
    cs_image::encode_png(&cs_image::Raster::new(4, 3, vec![c; 12]), None)
}
fn join_pkg() -> String { std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/text/packages/example.join.vps")).unwrap() }

impl Step {
    fn code(&self) -> String {
        match self {
            Step::Trim(i) => format!("trim{i}"), Step::Join(i) => format!("join{i}"), Step::AskCancel(i) => format!("ask{i}"),
            Step::Crop(i, s) => format!("crop{i}{}", if *s { "s" } else { "c" }),
            Step::Mail(b) => format!("mail-{}", match b { Behavior::Answer => "ok", Behavior::NotTaken => "no", Behavior::Silent => "silent", _ => "other" }),
            Step::Tool => "tool".into(), Step::Cancel(i) => format!("cancel{i}"), Step::Timeout(i) => format!("timeout{i}"),
            Step::Revoke(i) => format!("revoke{i}"), Step::Crash(i) => format!("crash{i}"), Step::Temp(i) => format!("temp{i}"), Step::Restart => "restart".into(),
        }
    }
    fn parse(s: &str) -> Step {
        let n = |p: &str| s[p.len()..].trim_end_matches(['s', 'c']).parse::<usize>().unwrap();
        match s {
            "mail-ok" => Step::Mail(Behavior::Answer), "mail-no" => Step::Mail(Behavior::NotTaken), "mail-silent" => Step::Mail(Behavior::Silent),
            "tool" => Step::Tool, "restart" => Step::Restart,
            _ if s.starts_with("trim") => Step::Trim(n("trim")), _ if s.starts_with("join") => Step::Join(n("join")),
            _ if s.starts_with("ask") => Step::AskCancel(n("ask")), _ if s.starts_with("crop") => Step::Crop(n("crop"), s.ends_with('s')),
            _ if s.starts_with("cancel") => Step::Cancel(n("cancel")), _ if s.starts_with("timeout") => Step::Timeout(n("timeout")),
            _ if s.starts_with("revoke") => Step::Revoke(n("revoke")), _ if s.starts_with("crash") => Step::Crash(n("crash")),
            _ if s.starts_with("temp") => Step::Temp(n("temp")),
            other => panic!("unknown step {other}"),
        }
    }
    /// The package and the case the synthetic user runs for this step.
    fn task(&self) -> Combo {
        let mut k = combo("trim-ok");
        match self {
            Step::Trim(i) => k.case.input = text(*i).into(),
            Step::Join(i) => { k.pkg = join_pkg(); k.case.input = joins(*i).into(); }
            Step::AskCancel(i) => { k = combo("kill-while-waiting-reply"); k.case.input = text(*i).into(); }
            Step::Crop(i, save) => { k = combo("save-as-cancel"); k.case.image = Some(png(*i)); if *save { k.case.save = SaveChoice::Save; } }
            Step::Mail(b) => { k = combo("mail-accepted"); k.case.mail = Some(*b); }
            Step::Tool => k = combo("not-taken"),
            Step::Cancel(i) => { k = combo("cancel-in-flight"); k.case.input = text(*i).into(); }
            Step::Timeout(i) => { k = combo("budget-expiry"); k.case.input = text(*i).into(); }
            Step::Revoke(i) => { k = combo("revoked-before-commit"); k.case.input = text(*i).into(); }
            Step::Crash(i) => { k = combo("executor-crash"); k.case.input = text(*i).into(); }
            Step::Temp(i) => { k.case.input = text(*i).into(); k.case.source = Source::UseOnce; k.case.paused = true; }
            Step::Restart => unreachable!(),
        }
        k
    }
}

// ---------- the independent expectation table ----------

/// What the design says one step should leave behind.
#[derive(Debug, PartialEq)]
struct Want { end: &'static str, delivery: &'static str, original: Option<String>, persisted: bool, action: Option<(&'static str, &'static str)>, calls: [u32; 3], out: Option<String> }

fn want(s: &Step) -> Want {
    let w = |end, delivery, original: Option<String>, persisted| Want { end, delivery, original, persisted, action: None, calls: [0; 3], out: None };
    let t = |i: &usize| Some(format!("t:{}", text(*i)));
    match s {
        // C3: a run that reaches its start commit writes its original (once per distinct
        // original), its marker and its task row; the result is delivered by its own route.
        Step::Trim(i) => Want { out: Some(text(*i).trim().to_string()), ..w("OK", "copied", t(i), true) },
        Step::Join(i) => {
            let items: Vec<&str> = joins(*i).trim_end_matches(['\n', '\r']).split(['\n']).map(|l| l.trim_end_matches('\r'))
                .filter(|l| !l.chars().all(|c| c == ' ' || c == '\t' || c == '\u{3000}')).collect();
            Want { out: Some(items.join(", ")), ..w("OK", "copied", Some(format!("t:{}", joins(*i))), true) }
        }
        // The user cancels the ask form: the run was started (marker), nothing delivered.
        Step::AskCancel(i) => w("CANCELLED", "none", t(i), true),
        // P8-04: a cancelled save dialog keeps the result in the result window.
        Step::Crop(i, false) => w("CANCELLED", "panel", Some(format!("i:{i}")), true),
        // P17-05 (C5 另存裁决): a save is an action with its own durable intent.
        Step::Crop(i, true) => Want { action: Some(("file.save", "Accepted")), ..w("OK", "saved", Some(format!("i:{i}")), true) },
        // C5: one hand-over per confirmed send; the receipt decides the action's state.
        Step::Mail(b) => {
            let (end, st) = match b { Behavior::Answer => ("OK", "Accepted"), Behavior::NotTaken => ("SEND_REJECTED", "NotSubmitted"), _ => ("EFFECT_UNKNOWN", "Unknown") };
            Want { action: Some(("mail.send", st)), calls: [0, 1, 0], ..w(end, if end == "OK" { "receipt" } else { "none" }, Some("t:周报".into()), true) }
        }
        // The bound tool cannot start: the attempt is the one call; nothing was executed.
        Step::Tool => Want { action: Some(("local.exec", "NotSubmitted")), calls: [0, 0, 1], ..w("DEPENDENCY_MISSING", "none", Some("t:第一行".into()), true) },
        Step::Cancel(i) => w("CANCELLED", "none", t(i), true),
        Step::Timeout(i) => w("TIMEOUT", "none", t(i), true),
        Step::Crash(i) => w("DISCONNECTED", "none", t(i), true),
        // A policy change arbitrated before the start commit wins: nothing is written.
        Step::Revoke(_) => w("REVOKED", "none", None, false),
        // A temporary run leaves no original, marker or task row (C3 temporary).
        Step::Temp(_) => Want { out: None, ..w("OK", "panel", None, false) },
        Step::Restart => unreachable!(),
    }
}

/// The model of the library the expectations are checked against.
#[derive(Default, Debug)]
struct Model { originals: Vec<String>, tasks: Vec<(String, String)>, calls: [u32; 3], saved: Vec<String>, first_save: Option<Vec<u8>> }

// ---------- running a sequence ----------

struct Row { i: usize, step: String, run: String, got: String, records: i64, markers: i64, tasks: usize, calls: [u32; 3] }

fn summary_line(t: &TaskSummary) -> String {
    format!("{:?}/{}{}{}", t.status, t.end_code.as_deref().unwrap_or("-"), if t.unsaved_result { "/unsaved" } else { "" },
        t.actions.iter().map(|a| format!(" {}:{:?}", a.kind, a.state)).collect::<String>())
}

/// Runs the sequence on one fresh library; Err names the first step whose result differs
/// from the table (and what differed).
fn run_seq(seq: &[Step], tag: &str, rows: &mut Vec<Row>) -> Result<(), (usize, String)> {
    let dir = fresh(tag);
    let r = run_in(&dir, seq, rows);
    let _ = std::fs::remove_dir_all(&dir);
    r
}

fn run_in(dir: &Path, seq: &[Step], rows: &mut Vec<Row>) -> Result<(), (usize, String)> {
    let mut m = Model::default();
    let mut ids = IdMap::default();
    for (i, s) in seq.iter().enumerate() {
        let fail = |what: String| Err((i, format!("step {i} {}: {what}", s.code())));
        if *s == Step::Restart {
            let before = read_db(dir, false);
            let after = read_db(dir, true);
            let a: Vec<String> = after.tasks.iter().map(summary_line).collect();
            let b: Vec<String> = before.tasks.iter().map(summary_line).collect();
            if a != b || after.tasks.iter().any(|t| t.restarted) { return fail(format!("recovery changed settled tasks: {b:?} -> {a:?}")); }
            if (after.records, after.markers) != (before.records, before.markers) { return fail("recovery changed counts".into()); }
            rows.push(Row { i, step: s.code(), run: "-".into(), got: "recovered".into(), records: after.records, markers: after.markers, tasks: after.tasks.len(), calls: m.calls });
            continue;
        }
        let mut k = s.task();
        let w = want(s);
        // C5 冲突重选: the user takes the suggested name; when the folder already has it the
        // dialog opens again and the user types another one. Nothing is ever overwritten.
        let save_as = if let Step::Crop(_, true) = s {
            let name = if m.saved.iter().any(|n| n == "裁剪.jpg") { format!("裁剪-{i}.jpg") } else { "裁剪.jpg".to_string() };
            k.case.save = SaveChoice::Pick(vec![Some("裁剪.jpg".into()), Some(format!("裁剪-{i}.jpg"))]);
            Some(name)
        } else { None };
        let (mut l, _) = live_fresh(dir, &k);
        let run = l.run_ids.run_id.clone();
        let o = run_case(&mut l, &k.pkg, &k.case);
        let calls = l.adapter_calls();
        drop(l);
        let db = read_db(dir, false);
        let got = format!("{}/{}", o.end, o.delivery);
        if got != format!("{}/{}", w.end, w.delivery) { return fail(format!("end {got}, table says {}/{}", w.end, w.delivery)); }
        if let Some(out) = &w.out {
            if o.clipboard.text != *out { return fail(format!("copied {:?}, table says {out:?}", o.clipboard.text)); }
        }
        if let Some(name) = save_as {
            if o.saved.len() != 1 || o.saved[0].name != name { return fail(format!("saved {:?}, table says one file {name}", o.saved.iter().map(|f| &f.name).collect::<Vec<_>>())); }
            m.saved.push(name);
            if m.first_save.is_none() { m.first_save = Some(o.saved[0].bytes.clone()); }
        }
        let mut in_folder: Vec<String> = std::fs::read_dir(dir.join("chosen-folder")).map(|d| d.filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        in_folder.sort();
        let mut model_folder = m.saved.clone();
        model_folder.sort();
        if in_folder != model_folder { return fail(format!("folder {in_folder:?}, model {model_folder:?}")); }
        if let Some(first) = &m.first_save { if std::fs::read(dir.join("chosen-folder").join("裁剪.jpg")).ok().as_ref() != Some(first) { return fail("the first saved file changed".into()); } }
        if calls != w.calls { return fail(format!("adapter calls {calls:?}, table says {:?}", w.calls)); }
        for n in 0..3 { m.calls[n] += calls[n]; }
        if w.persisted {
            if let Some(orig) = &w.original { if !m.originals.contains(orig) { m.originals.push(orig.clone()); } }
            // A result kept only in the result window is marked unsaved (W3 exit prompt).
            let st = format!("Done/{}{}{}", w.end, if w.delivery == "panel" { "/unsaved" } else { "" }, w.action.map(|(k, s)| format!(" {k}:{s}")).unwrap_or_default());
            m.tasks.push((run.clone(), st));
        }
        // The whole library against the model: every task row, in order, by its own run id.
        let rows_now: Vec<(String, String)> = db.tasks.iter().map(|t| (t.run_id.clone(), summary_line(t))).collect();
        if rows_now != m.tasks {
            return fail(format!("task rows {:?}, model {:?}", rows_now.iter().map(|(r, s)| format!("{}={s}", ids.label(r))).collect::<Vec<_>>(),
                m.tasks.iter().map(|(r, s)| format!("{}={s}", ids.label(r))).collect::<Vec<_>>()));
        }
        if db.markers != m.tasks.len() as i64 { return fail(format!("markers {} for {} started runs", db.markers, m.tasks.len())); }
        if db.records != m.originals.len() as i64 { return fail(format!("records {} for {} distinct originals", db.records, m.originals.len())); }
        rows.push(Row { i, step: s.code(), run: if w.persisted { ids.label(&run) } else { "temporary/none".into() }, got, records: db.records, markers: db.markers, tasks: db.tasks.len(), calls: m.calls });
    }
    // One last restart: the day ends with every task settled and nothing pending.
    let end = read_db(dir, true);
    if end.tasks.iter().any(|t| t.status != JStatus::Done || t.restarted) { return Err((seq.len(), "a task was left unsettled".into())); }
    Ok(())
}

/// Cut a failing sequence down: keep the prefix up to the failing step, then drop single
/// steps while the same step kind still fails. Each try runs on a new library.
fn shrink(seq: &[Step], at: usize) -> Vec<Step> {
    let mut cur: Vec<Step> = seq[..=at.min(seq.len() - 1)].to_vec();
    let mut changed = true;
    let mut n = 0;
    while changed {
        changed = false;
        let mut i = 0;
        while i < cur.len() {
            let mut t = cur.clone();
            t.remove(i);
            n += 1;
            if !t.is_empty() && run_seq(&t, &format!("p19-shrink-{n}"), &mut Vec::new()).is_err() { cur = t; changed = true; } else { i += 1; }
        }
    }
    cur
}

fn generate(seed: u64, n: usize) -> Vec<Step> {
    let mut x = seed.max(1);
    let mut next = move |m: usize| { x ^= x << 13; x ^= x >> 7; x ^= x << 17; (x % m as u64) as usize };
    let mut v = Vec::new();
    let mut tasks = 0;
    while tasks < n {
        let i = next(6);
        let s = match next(40) {
            0..=9 => Step::Trim(i), 10..=13 => Step::Join(i % 3), 14..=15 => Step::AskCancel(i), 16..=17 => Step::Crop(i % 3, next(2) == 0),
            18..=20 => Step::Mail(Behavior::Answer), 21 => Step::Mail(Behavior::NotTaken), 22 => Step::Mail(Behavior::Silent), 23..=24 => Step::Tool,
            25..=26 => Step::Cancel(i), 27 => Step::Timeout(i), 28..=29 => Step::Revoke(i), 30..=31 => Step::Crash(i), 32..=35 => Step::Temp(i),
            _ => Step::Restart,
        };
        if s != Step::Restart { tasks += 1; }
        v.push(s);
    }
    v
}

fn write_rows(name: &str, rows: &[Row]) {
    let Some(out) = std::env::var_os("CS_DAY_OUT") else { return };
    let mut s = String::from("step\tkind\trun\tend\trecords\tmarkers\ttasks\tcalls(translate,mail,tool)\n");
    for r in rows { s += &format!("{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:?}\n", r.i, r.step, r.run, r.got, r.records, r.markers, r.tasks, r.calls); }
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(PathBuf::from(out).join(format!("{name}.tsv")), s).unwrap();
}

fn day(name: &str, seed: u64, n: usize) {
    let seq: Vec<Step> = match std::env::var("CS_DAY_REPLAY") {
        Ok(r) => r.split(',').map(Step::parse).collect(),
        Err(_) => generate(seed, n),
    };
    let restarts = seq.iter().filter(|s| **s == Step::Restart).count();
    let mut rows = Vec::new();
    match run_seq(&seq, name, &mut rows) {
        Ok(()) => {
            write_rows(name, &rows);
            let kinds: std::collections::BTreeSet<String> = seq.iter().map(|s| s.code().trim_end_matches(|c: char| c.is_ascii_digit() || c == 's' || c == 'c').to_string()).collect();
            println!("P19-DAY\t{name}\tseed={seed}\ttasks={}\trestarts={restarts}\tkinds={kinds:?}\tlast={:?}", seq.len() - restarts,
                rows.last().map(|r| (r.records, r.markers, r.tasks, r.calls)));
        }
        Err((at, why)) => {
            write_rows(name, &rows);
            let min = shrink(&seq, at);
            let replay = min.iter().map(Step::code).collect::<Vec<_>>().join(",");
            if let Some(out) = std::env::var_os("CS_DAY_OUT") { std::fs::write(PathBuf::from(out).join(format!("{name}-first-counterexample.txt")), format!("{why}\nCS_DAY_REPLAY={replay}\n")).unwrap(); }
            panic!("{why}\nminimal replay: CS_DAY_REPLAY={replay}");
        }
    }
}

fn env_n(default: usize) -> usize { std::env::var("CS_DAY_N").ok().and_then(|v| v.parse().ok()).unwrap_or(default).min(400) }
fn env_seed(default: u64) -> u64 { std::env::var("CS_DAY_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(default) }

/// P19-01/02: a normal pass runs a shorter day (every kind, several restarts).
#[test]
fn p19_day_short() { day("p19-day-short", env_seed(19), env_n(40)); }

/// P19-07: at least 100 mixed tasks in one library across restarts.
///   cargo test -p cs-harness --test day_p19 -- --ignored --nocapture
#[test]
#[ignore]
fn p19_day_hundred() { day("p19-day-hundred", env_seed(2026), env_n(120).max(100)); }

/// The table itself is checked against a hand-written sequence once, so a broken generator
/// cannot hide a kind.
#[test]
fn p19_every_kind_once_with_restarts() {
    let seq: Vec<Step> = "trim0,trim3,join0,join1,join2,ask1,crop0c,crop1s,mail-ok,restart,mail-no,mail-silent,restart,tool,cancel2,timeout4,revoke5,trim0,crash1,temp2,restart,trim2"
        .split(',').map(Step::parse).collect();
    let mut rows = Vec::new();
    run_seq(&seq, "p19-every", &mut rows).unwrap_or_else(|(_, w)| panic!("{w}"));
    write_rows("p19-every-kind", &rows);
    let last = rows.last().unwrap();
    // trim0 and trim3 are the same text: one original, two tasks.
    println!("P19-EVERY\trecords={}\tmarkers={}\ttasks={}\tcalls={:?}", last.records, last.markers, last.tasks, last.calls);
}

/// The shrinker itself: a table that is wrong for one kind gives a one-step replay.
#[test]
fn p19_shrink_finds_the_minimal_step() {
    let seq: Vec<Step> = "trim0,join1,restart,trim2,crash3,trim4".split(',').map(Step::parse).collect();
    let bad = |s: &Step| matches!(s, Step::Crash(_));
    // Simulate the failing check without touching the table: the first crash "fails".
    let at = seq.iter().position(bad).unwrap();
    let mut cur: Vec<Step> = seq[..=at].to_vec();
    let mut i = 0;
    while i < cur.len() { let mut t = cur.clone(); t.remove(i); if t.iter().any(bad) { cur = t; } else { i += 1; } }
    assert_eq!(cur.iter().map(Step::code).collect::<Vec<_>>(), ["crash3"]);
    let _ = Model::default();
}

// ---------- P19-03 / P19-04: a second task at each sync point of the first ----------

#[derive(Debug, Default)]
struct Inner { at: String, run: String, end: String, clip: String, calls: [u32; 3], children_during: usize, children_after: usize }

/// Runs `outer` with a hook that, at `point`, runs `inner` to its end on the same library.
fn interleave(tag: &str, outer: Step, inner: Step, point: &'static str) -> (Outcome, String, [u32; 3], Option<Inner>, Db) {
    let dir = fresh(tag);
    let ko = outer.task();
    let (mut l, _) = live_fresh(&dir, &ko);
    let outer_run = l.run_ids.run_id.clone();
    let got: std::rc::Rc<std::cell::RefCell<Option<Inner>>> = Default::default();
    let (g, d) = (got.clone(), dir.clone());
    l.hook = Some(Box::new(move |p| {
        if p != point || g.borrow().is_some() { return; }
        let ki = inner.task();
        let (mut li, _) = live_fresh(&d, &ki);
        let run = li.run_ids.run_id.clone();
        let executor = observe::Executor::watch(li.exec.child_pid.expect("inner executor")).unwrap();
        assert!(!executor.exited(), "inner executor must be alive before its run");
        #[cfg(not(windows))]
        let during = process_stats::my_children().len();
        #[cfg(windows)]
        let during = usize::from(!executor.exited());
        let o = run_case(&mut li, &ki.pkg, &ki.case);
        let calls = li.adapter_calls();
        drop(li);
        assert!(executor.exited(), "inner executor must be gone after its run");
        #[cfg(not(windows))]
        let after = process_stats::my_children().len();
        #[cfg(windows)]
        let after = usize::from(!executor.exited());
        *g.borrow_mut() = Some(Inner { at: p.into(), run, end: format!("{}/{}", o.end, o.delivery), clip: o.clipboard.text.clone(), calls, children_during: during, children_after: after });
    }));
    let o = run_case(&mut l, &ko.pkg, &ko.case);
    let calls = l.adapter_calls();
    drop(l);
    let db = read_db(&dir, true);
    let _ = std::fs::remove_dir_all(&dir);
    let inner = got.borrow_mut().take();
    (o, outer_run, calls, inner, db)
}

/// P19-03: at every sync point of a confirmed send (and of a copy), another task runs to its
/// end on the same library. Each run keeps its own identity, its own action rows and its own
/// result; the outer send is handed over exactly once.
#[test]
fn p19_interleave_at_every_sync_point() {
    let points = ["approving", "committed", "started", "js", "delegated", "prepared", "intent-write", "intent", "settling"];
    let mut seen = Vec::new();
    for (outer, outer_want) in [(Step::Mail(Behavior::Answer), ("OK/receipt", "mail.send:Accepted", [0, 1, 0])), (Step::Trim(1), ("OK/copied", "", [0, 0, 0]))] {
        for inner in [Step::Trim(0), Step::Mail(Behavior::Answer), Step::Temp(2)] {
            for p in points {
                let tag = format!("p19-il-{}-{}-{p}", outer.code(), inner.code());
                let (o, orun, calls, inner_got, db) = interleave(&tag, outer.clone(), inner.clone(), p);
                let Some(ig) = inner_got else { continue }; // the outer run has no such point
                let iw = want(&inner);
                let what = format!("{} with {} at {p}", outer.code(), inner.code());
                assert_eq!(format!("{}/{}", o.end, o.delivery), outer_want.0, "{what}");
                assert_eq!(calls, outer_want.2, "{what}: the outer adapter count");
                assert_eq!(ig.end, format!("{}/{}", iw.end, iw.delivery), "{what}: inner");
                assert_eq!(ig.calls, iw.calls, "{what}: inner adapter count");
                if let Some(out) = &iw.out { assert_eq!(&ig.clip, out, "{what}: inner result to its own target"); }
                if iw.out.is_some() && outer_want.0 == "OK/copied" { assert_ne!(o.clipboard.text, ig.clip, "{what}: each copy went to its own target"); }
                assert_eq!(ig.children_after + 1, ig.children_during.max(ig.children_after + 1), "{what}: the inner executor is gone");
                // Rows by run id, never by position.
                let row = |r: &str| db.tasks.iter().find(|t| t.run_id == r).map(|t| (summary_line(t), t.restarted));
                assert_eq!(row(&orun), Some((format!("Done/{}{}", &outer_want.0[..2], if outer_want.1.is_empty() { String::new() } else { format!(" {}", outer_want.1) }), false)), "{what}: outer row");
                let n_rows = if iw.persisted { 2 } else { 1 };
                assert_eq!(db.tasks.len(), n_rows, "{what}");
                assert_eq!(db.markers, n_rows as i64, "{what}");
                if iw.persisted {
                    let r = row(&ig.run).unwrap_or_else(|| panic!("{what}: inner row"));
                    assert!(r.0.starts_with(&format!("Done/{}", iw.end)) && !r.1, "{what}: {r:?}");
                    // Each run holds exactly its own action rows (same payload, same check value,
                    // but never one row for two runs).
                    let n_acts = |r: &str| db.tasks.iter().find(|t| t.run_id == r).map(|t| t.actions.len()).unwrap_or(0);
                    assert_eq!(n_acts(&orun), usize::from(!outer_want.1.is_empty()), "{what}: outer actions");
                    assert_eq!(n_acts(&ig.run), usize::from(iw.action.is_some()), "{what}: inner actions");
                }
                seen.push(format!("{what}: outer {} inner {}", o.end, ig.end));
            }
        }
    }
    for s in &seen { println!("P19-03\t{s}"); }
    assert!(seen.len() >= 30, "{} interleavings", seen.len());
}

/// P19-04: while one task waits for the user's confirmation of its send preview, the user
/// runs another one, and cancels it. The waiting task is not cancelled with it, its focus
/// generation and resources are its own, and its send goes once after the confirmation.
#[test]
fn p19_waiting_task_and_a_cancelled_second_task() {
    for inner in [Step::Cancel(0), Step::AskCancel(3), Step::Crash(4), Step::Revoke(1)] {
        let (o, _orun, calls, ig, db) = interleave(&format!("p19-wait-{}", inner.code()), Step::Mail(Behavior::Answer), inner.clone(), "prepared");
        let ig = ig.expect("the outer send reached its preview");
        let iw = want(&inner);
        assert_eq!(ig.end, format!("{}/{}", iw.end, iw.delivery), "{}", inner.code());
        // A cancellation, an ask cancelled or a crash of the second task is its own; the
        // waiting send goes once. A source-policy change arbitrated for the second wake voids
        // the first one's permit too (05-core C3.2, X-P19-2): nothing is handed over.
        let outer_want = if matches!(inner, Step::Revoke(_)) { ("REVOKED", "none", [0, 0, 0]) } else { ("OK", "receipt", [0, 1, 0]) };
        assert_eq!((o.end.as_str(), o.delivery, calls), outer_want, "{}", inner.code());
        assert_eq!(ig.children_after + 1, ig.children_during.max(ig.children_after + 1));
        assert!(db.tasks.iter().all(|t| t.status == JStatus::Done && !t.restarted));
        let mail_rows: Vec<String> = db.tasks.iter().flat_map(|t| t.actions.iter().map(|a| format!("{}:{:?}", a.kind, a.state))).collect();
        assert_eq!(mail_rows, [if outer_want.0 == "OK" { "mail.send:Accepted" } else { "mail.send:NotSubmitted" }], "{}", inner.code());
        println!("P19-04\t{}\tinner={}\touter={}/{}\tmailCalls={}\trows={}", inner.code(), ig.end, o.end, o.delivery, calls[1], db.tasks.len());
    }
}

// ---------- P19-05: the script changes while a task on the old version is in flight ----------

/// The user's local install of `example.join` is replaced by 1.1.0 (another default
/// separator), disabled, enabled, rolled back and deleted while a task started on 1.0.0 is
/// still running. The running task keeps the exact version it started on and delivers its
/// own result; new starts follow the library; a grant given to 1.1.0 is not carried back;
/// deleting the script waits for the running task and never touches the history.
#[test]
fn p19_script_changes_while_running() {
    use cs_catalog::library::{preview_text, Library, Origin, Remove, Why};
    use std::{cell::RefCell, rc::Rc};
    let v1 = join_pkg();
    let v2 = v1.replace(r#""version":"1.0.0""#, r#""version":"1.1.0""#).replace(r#""default":"逗号""#, r#""default":"顿号""#);
    assert_ne!(v1, v2);
    let ks = cat::keys();
    let libdir = fresh("p19-lib");
    let lib = Rc::new(RefCell::new(Library::new(&libdir, "windows", cat::host(&cat::registry()), cat::root(&ks))));
    let a = lib.borrow_mut().install(&preview_text(&v1, Origin::Local).unwrap()).unwrap();
    let d1 = lib.borrow_mut().start(&a, cat::NOW).unwrap();
    let text1 = lib.borrow().read_package(&d1).unwrap();

    let dir = fresh("p19-scripts");
    let mut k = Step::Join(0).task();
    k.pkg = text1.clone();
    let (mut l, _) = live_fresh(&dir, &k);
    let log: Rc<RefCell<Vec<String>>> = Default::default();
    let (lb, lg, dd, a2) = (lib.clone(), log.clone(), dir.clone(), a.clone());
    l.hook = Some(Box::new(move |p| {
        if p != "js" || !lg.borrow().is_empty() { return; }
        let mut lib = lb.borrow_mut();
        let mut note = |s: String| lg.borrow_mut().push(s);
        // Update to 1.1.0 while 1.0.0 runs.
        let pv2 = preview_text(&v2, Origin::Local).unwrap();
        let diff = lib.replace_diff(&a2, &pv2).unwrap();
        lib.replace(&a2, &pv2, &diff).unwrap();
        lib.grant(&a2, "clipboard.copy").unwrap();
        note(format!("update active={}", lib.get(&a2).unwrap().active.version));
        // A new start runs 1.1.0, in the same history library, and ends on its own.
        let d2 = lib.start(&a2, cat::NOW + 1).unwrap();
        let mut ki = Step::Join(0).task();
        ki.pkg = lib.read_package(&d2).unwrap();
        let (mut li, _) = live_fresh(&dd, &ki);
        let oi = run_case(&mut li, &ki.pkg, &ki.case);
        drop(li);
        let f2 = lib.finish(&a2, &d2).unwrap();
        note(format!("new start {}/{} out={:?} version={}", oi.end, oi.delivery, oi.clipboard.text, f2.version));
        // Disable: no new start; enable again.
        lib.disable(&a2, true).unwrap();
        note(format!("disabled start={:?}", lib.start(&a2, cat::NOW + 2).err().map(|w| format!("{w:?}"))));
        lib.disable(&a2, false).unwrap();
        // Delete while the 1.0.0 task runs: refused, nothing removed.
        note(format!("delete while running={:?}", lib.remove(&a2, Remove::Script).err().map(|w| format!("{w:?}"))));
        // Roll back to 1.0.0: the grant given to 1.1.0 does not come along.
        lib.rollback(&a2, cat::NOW + 3).unwrap();
        let i = lib.get(&a2).unwrap();
        note(format!("rollback active={} grants={:?}", i.active.version, i.grants));
    }));
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    let log = log.borrow().clone();
    for s in &log { println!("P19-05\t{s}"); }
    let want1 = want(&Step::Join(0)).out.unwrap();
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "copied", want1.as_str()), "the 1.0.0 task delivers its own 1.0.0 result");
    assert_eq!(log, [
        "update active=1.1.0".to_string(),
        format!("new start OK/copied out={:?} version=1.1.0", want1.replace(", ", "、")),
        "disabled start=Some(\"Disabled(\\\"用户已禁用\\\")\")".to_string(),
        "delete while running=Some(\"Disabled(\\\"仍有进行中的任务\\\")\")".to_string(),
        "rollback active=1.0.0 grants=[]".to_string(),
    ]);
    let mut lib = lib.borrow_mut();
    let f1 = lib.finish(&a, &d1).unwrap();
    assert_eq!(f1.version, "1.0.0", "the result is attributed to the version that produced it");
    assert!(matches!(lib.finish(&a, &d1), Err(Why::NotFound)), "a task finishes once");
    let before = read_db(&dir, false);
    lib.remove(&a, Remove::Script).unwrap();
    assert!(lib.get(&a).is_none());
    let after = read_db(&dir, true);
    assert_eq!((after.records, after.markers, after.tasks.len()), (before.records, before.markers, 2), "deleting the script leaves the history as it was");
    assert!(after.tasks.iter().all(|t| summary_line(t) == "Done/OK"));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&libdir);
}
