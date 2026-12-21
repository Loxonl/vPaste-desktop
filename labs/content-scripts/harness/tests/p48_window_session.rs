//! P48 (decision 2026-12-19): derived input lives only in the result window's session. The root
//! run takes its external input by the original rules (D09/D11: one card, one original, one
//! start marker); continued and partial steps add no card, store the root original no second
//! time and persist no intermediate text or derived source row. With the real QuickJS-NG child.
mod common;
use common::*;
use cs_harness::samples::*;
use cs_harness::*;
use cs_personal::derived::*;
use cs_personal::samples::testable;
use std::path::{Path, PathBuf};

fn pkg(name: &str) -> String { std::fs::read_to_string(format!("{}/../examples/text/packages/{name}.vps", env!("CARGO_MANIFEST_DIR"))).unwrap() }
fn ok(p: &str) -> Result<(), String> { testable(&cs_contract::package::import_text(p, &cs_checks::Es2022Strict).unwrap().manifest) }
fn walk(d: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(d) { for e in rd.flatten() { let p = e.path(); if p.is_dir() { v.extend(walk(&p)); } else { v.push(p); } } }
    v
}
fn holds(d: &Path, m: &str) -> Vec<String> { walk(d).into_iter().filter(|f| std::fs::read(f).map(|b| String::from_utf8_lossy(&b).contains(m)).unwrap_or(false)).map(|f| f.display().to_string()).collect() }
fn run_ids(trace: &str) -> Vec<String> {
    let mut v: Vec<String> = trace.match_indices("\"runId\":\"").map(|(i, _)| trace[i + 9..i + 41].to_string()).collect();
    v.sort(); v.dedup(); v
}

const ROOT_INPUT: &str = "  周会纪要  \n\n\n  行动项：发周报  \n周会纪要\n";
/// Text only the window's own edit brings in: it must never reach the library.
const MARK: &str = "派生标记子丑寅";

/// The user's library after one ordinary root run (external selection, real child).
struct Root { lib: PathBuf, result: String, run_id: String }
fn root(d: &Path, temporary: bool) -> Root {
    let lib = d.join("lib");
    std::fs::create_dir_all(&lib).unwrap();
    let mut c = Case::new("p48-root", ROOT_INPUT);
    if temporary { c.source = Source::UseOnce; c.paused = true; }
    let mut l = Live::spawn_fresh(&exe(), &lib, &c, None, &mut cs_harness::ids::OsIds::default()).unwrap();
    let run_id = l.run_ids.run_id.clone();
    let o = run_case(&mut l, &pkg("example.tidy"), &c);
    drop(l);
    assert_eq!(o.end, "OK", "{o:?}");
    // Normal: copied to the clipboard; temporary: kept in the window (D32 table).
    let result = o.panel.clone().unwrap_or(o.clipboard.text.clone());
    Root { lib, result, run_id }
}
struct Lib { records: i64, markers: i64, tasks: usize, original: Option<Vec<u8>>, view: String }
fn library(lib: &Path) -> Lib {
    let db = read_db(lib, false);
    let c = rusqlite::Connection::open(lib.join("history.sqlite")).unwrap();
    let original = c.query_row("SELECT payload FROM records ORDER BY id LIMIT 1", [], |r| r.get::<_, Vec<u8>>(0)).ok();
    let view = recovery_view(&read_db(lib, true));
    Lib { records: db.records, markers: db.markers, tasks: db.tasks.len(), original, view }
}
fn step(w: &mut Session, scratch: &Path, name: &str, range: Option<(usize, usize)>, id: &str, fault: Option<&str>) -> (Result<Finished, DeriveError>, String) {
    let p = pkg(name);
    let (rev, _) = w.current().unwrap();
    let run = match w.begin(rev, range, name, ok(&p), id.into()) { Ok(r) => r, Err(e) => return (Err(e), String::new()) };
    assert!(run.grants.is_empty() && !run.may_write_back && run.input.len() <= w.current().unwrap().1.len());
    let (out, trace) = derived_run_traced(&exe(), scratch, &p, &run, None, fault, &mut |_| {});
    (w.finish(id, out), trace)
}

#[test]
fn p48_three_steps_and_a_partial_step_leave_the_library_as_the_root_run_left_it() {
    let d = fresh("p48-chain");
    let r = root(&d, false);
    let before = library(&r.lib);
    assert_eq!((before.records, before.markers, before.tasks), (1, 1, 1), "D09/D11: one card, one start marker, one task");
    assert!(String::from_utf8_lossy(before.original.as_ref().unwrap()).contains("周会纪要"));
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut w = Session::open("win-a".into(), &r.run_id, &r.result, false, Limits::default());
    // The user's own edit in the window brings in text the library never saw.
    w.edited(&format!("{}\n\n\n{MARK}\n{MARK}\n", w.current().unwrap().1)).unwrap();
    let mut ids = vec![];
    for (i, name) in ["example.blanklines", "example.dedupe", "example.tidy"].iter().enumerate() {
        let (f, trace) = step(&mut w, &scratch, name, None, &format!("s{i}"), None);
        assert!(matches!(f, Ok(Finished::Revision(_))), "{name}: {f:?}");
        // Each step: its own run id (never the root's) and its own budget.
        let id = run_ids(&trace);
        assert_eq!(id.len(), 1, "{trace}");
        assert!(trace.contains("\"runMs\":5000"), "the step's own budget");
        ids.push(id[0].clone());
    }
    ids.push(r.run_id.clone());
    let mut uniq = ids.clone(); uniq.sort(); uniq.dedup();
    assert_eq!(uniq.len(), 4, "three step run ids and the root's, all different: {ids:?}");
    // A partial step on the current revision: only the selected part goes, then it is applied.
    let (rev, text) = w.current().map(|(r, t)| (r, t.to_string())).unwrap();
    let a = text.find(MARK).unwrap();
    let (f, _) = step(&mut w, &scratch, "example.tidy", Some((a, a + MARK.len())), "p1", None);
    let Ok(Finished::Candidate { id, stale: false }) = f else { panic!("{f:?}") };
    assert_eq!(w.apply(id), Ok(rev + 1));
    // Undo only touches this window.
    assert_eq!(w.undo(), Ok(rev));
    // Nothing reached the library: same cards, markers, tasks and bytes; no marker anywhere.
    let after = library(&r.lib);
    assert_eq!((after.records, after.markers, after.tasks, after.original.clone()), (before.records, before.markers, before.tasks, before.original.clone()));
    assert_eq!(after.view, before.view, "recovery reads the same");
    assert!(holds(&r.lib, MARK).is_empty(), "{:?}", holds(&r.lib, MARK));
    // Positive control: the scan does find the marker when a file holds it.
    std::fs::write(r.lib.join("control.txt"), MARK).unwrap();
    assert_eq!(holds(&r.lib, MARK).len(), 1);
    std::fs::remove_file(r.lib.join("control.txt")).unwrap();
    assert!(walk(&scratch).is_empty(), "every step directory removed");
    // The personal export pack has no derived text either (the session is not personal data).
    let mut p = cs_personal::Personal::open(&r.lib.join("history.sqlite"), cs_personal::Experiments::all()).unwrap();
    let who = cs_personal::InstallRef { install: "i-tidy".into(), script_id: "example.tidy".into(), origin: "local".into(), version: "1.0.0".into(), digest: "d".into() };
    p.sample_create(&who, None, "样例", "a\n", "a\n").unwrap();
    let pack = p.export_pack(&cs_personal::pack::Choice { installs: vec![who], samples: true, glossaries: true, sources: vec![] }).unwrap();
    assert!(!pack.contains(MARK) && !pack.contains(&r.run_id));
    drop(p);
    // Closing releases every text; nothing to recover.
    w.close();
    assert!(w.current().is_none() && w.held_bytes() == 0);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p48_only_the_named_revision_only_local_text_tools_two_windows_and_cancel() {
    let d = fresh("p48-rules");
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut a = Session::open("win-a".into(), "run-root", "b\na\nb\n", false, Limits::default());
    let mut b = Session::open("win-b".into(), "run-root", "b\na\nb\n", false, Limits::default());
    // A request made on an older revision is refused; the current one runs.
    a.edited("b\na\nb\nc\n").unwrap();
    let p = pkg("example.dedupe");
    assert_eq!(a.begin(0, None, "dedupe", ok(&p), "old".into()).unwrap_err(), DeriveError::Stale { current: 1 });
    // Tools with permissions, dependencies or credentials are refused before any run.
    for (name, text) in [("mail", mail()), ("tool", tool()), ("translate", translate_pkg())] {
        let e = a.begin(1, None, name, ok(&text), format!("x-{name}")).unwrap_err();
        assert!(matches!(e, DeriveError::NotTestable(_)), "{name}: {e:?}");
    }
    // Two windows of the same root: an answer for one never lands in the other.
    let run = a.begin(1, None, "dedupe", ok(&p), "a1".into()).unwrap();
    let (out, _) = derived_run_traced(&exe(), &scratch, &p, &run, None, None, &mut |_| {});
    assert!(b.finish("a1", out.clone()).is_err(), "window B refuses window A's answer");
    assert!(matches!(a.finish("a1", out), Ok(Finished::Revision(2))));
    assert_eq!(b.current().unwrap(), (0, "b\na\nb\n"));
    // Cancel: the late answer is dropped and the window stays as it was.
    let run = a.begin(2, None, "dedupe", ok(&p), "a2".into()).unwrap();
    a.cancel("a2");
    let (late, _) = derived_run_traced(&exe(), &scratch, &p, &run, None, None, &mut |_| {});
    assert!(a.finish("a2", late).is_err());
    assert_eq!(a.current().unwrap().0, 2);
    assert!(walk(&scratch).is_empty());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p48_a_crash_or_a_restart_never_costs_the_root_original() {
    let d = fresh("p48-crash");
    let r = root(&d, false);
    let before = library(&r.lib);
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut w = Session::open("win".into(), &r.run_id, &r.result, false, Limits::default());
    w.edited(&format!("{MARK}\n{}", w.current().unwrap().1)).unwrap();
    // The executor of a step dies after start: the step fails, the window keeps its text.
    let (f, _) = step(&mut w, &scratch, "example.dedupe", None, "crash", Some("exit-after-start"));
    assert!(matches!(f, Ok(Finished::Failed(_))), "{f:?}");
    assert_eq!(w.current().unwrap().0, 1, "still the user's revision");
    // A script error in a step: same.
    let bad = pkg("example.dedupe").replace("async function run(ctx) {", "async function run(ctx) {\n  throw new Error(\"x\");");
    let (rev, _) = w.current().unwrap();
    let run = w.begin(rev, None, "bad", ok(&bad), "bad".into()).unwrap();
    let (out, _) = derived_run_traced(&exe(), &scratch, &bad, &run, None, None, &mut |_| {});
    assert!(matches!(w.finish("bad", out), Ok(Finished::Failed(_))));
    // The host restarts: the window session is gone (memory only), the library still has the
    // root original and its one task; recovery shows nothing of the derived steps.
    drop(w);
    let after = library(&r.lib);
    assert_eq!((after.records, after.markers, after.tasks, after.original.clone()), (before.records, before.markers, before.tasks, before.original.clone()));
    assert_eq!(after.view, before.view);
    assert!(!after.view.contains("crash") && !after.view.contains(MARK));
    assert!(holds(&r.lib, MARK).is_empty());
    assert!(walk(&scratch).is_empty());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p48_a_temporary_chain_stays_temporary_and_copies_follow_the_existing_rules() {
    let d = fresh("p48-temp");
    let r = root(&d, true);
    let lib0 = library(&r.lib);
    assert_eq!(lib0.records, 0, "D32: a temporary root run stores no original");
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut w = Session::open("win-t".into(), &r.run_id, &r.result, true, Limits::default());
    let (rev, _) = w.current().unwrap();
    let p = pkg("example.dedupe");
    let run = w.begin(rev, None, "dedupe", ok(&p), "t1".into()).unwrap();
    assert!(run.temporary, "temporary is inherited by every step");
    let (out, _) = derived_run_traced(&exe(), &scratch, &p, &run, None, None, &mut |_| {});
    assert!(matches!(w.finish("t1", out), Ok(Finished::Revision(1))));
    let text = w.current().unwrap().1.to_string();
    // Copying from a temporary window first needs the user's consent (D32 table); then the
    // host's own marked write, which the listener does not record (nothing flows back).
    let mut clip = cs_core::output::Clipboard::new(40, "别处的内容");
    assert_eq!(copy_from_window(&mut clip, &text, true, false, 7), WindowCopy::NeedsConsent);
    assert_eq!(clip.epoch, 40);
    assert_eq!(copy_from_window(&mut clip, &text, true, true, 8), WindowCopy::Written);
    assert_eq!((clip.text.as_str(), clip.recorded.len()), (text.as_str(), 0));
    // A normal window: the existing explicit-copy rule, no consent step, same marked write.
    let mut clip2 = cs_core::output::Clipboard::new(5, "x");
    assert_eq!(copy_from_window(&mut clip2, "普通结果", false, false, 9), WindowCopy::Written);
    assert!(clip2.recorded.is_empty());
    // Changed underneath: asked again, never written blind.
    let mut clip3 = cs_core::output::Clipboard::new(5, "x");
    clip3.competing_write = true;
    assert_eq!(copy_from_window(&mut clip3, "普通结果", false, false, 10), WindowCopy::Reconfirm);
    // Still no card, original or derived row in the library.
    let lib1 = library(&r.lib);
    assert_eq!((lib1.records, lib1.markers), (0, 0));
    std::fs::remove_dir_all(&d).unwrap();
}
