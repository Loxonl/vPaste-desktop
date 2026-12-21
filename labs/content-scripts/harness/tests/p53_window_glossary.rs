//! P53 (decision 2026-12-20): derived steps never apply a glossary, also when the tool has a
//! binding of its own; the root task's replacements stay as shown. One glossary with A→B and
//! B→C (literal, single pass): the root run on A shows B, and an identity step in the result
//! window keeps B. Whole, partial, undo, three steps, a preset binding, edits and deletion
//! during the run, two windows with the same name, a late answer for an old revision, normal and
//! temporary sources, close / cancel / executor crash; then the library, logs, recovery
//! data and the export pack are scanned for synthetic markers. With the real QuickJS-NG child.
mod common;
use common::*;
use cs_contract::json::{parse, Json, ParseOptions};
use cs_harness::samples::*;
use cs_harness::*;
use cs_personal::derived::*;
use cs_personal::glossary::{e, Target};
use cs_personal::samples::testable;
use cs_personal::{Experiments, InstallRef, Personal};
use std::path::{Path, PathBuf};

fn pkg(name: &str) -> String { std::fs::read_to_string(format!("{}/../examples/text/packages/{name}.vps", env!("CARGO_MANIFEST_DIR"))).unwrap() }
fn ok(p: &str) -> Result<(), String> { testable(&cs_contract::package::import_text(p, &cs_checks::Es2022Strict).unwrap().manifest) }
fn manifest(p: &str) -> Json { cs_contract::package::import_text(p, &cs_checks::Es2022Strict).unwrap().manifest }
fn walk(d: &Path) -> Vec<PathBuf> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(d) { for e in rd.flatten() { let p = e.path(); if p.is_dir() { v.extend(walk(&p)); } else { v.push(p); } } }
    v
}
fn holds(d: &Path, m: &str) -> Vec<String> { walk(d).into_iter().filter(|f| std::fs::read(f).map(|b| String::from_utf8_lossy(&b).contains(m)).unwrap_or(false)).map(|f| f.display().to_string()).collect() }

// Synthetic words. A→B and B→C live in one glossary: a single literal pass turns A into B only.
const A: &str = "甲术语";
const B: &str = "乙术语";
const C: &str = "丙术语";
/// In the root input: the root original may keep it (normal source only).
const ROOT_MARK: &str = "根原文标记子丑";
/// Only the window's own edit brings it in: it must never be stored anywhere.
const DERIVED_MARK: &str = "派生正文标记寅卯";

fn who(install: &str, script: &str) -> InstallRef { InstallRef { install: install.into(), script_id: script.into(), origin: "local".into(), version: "1.0.0".into(), digest: "d".into() } }

/// The library with one glossary {A→B, B→C} bound to the root tool and to both step tools.
struct Lib { dir: PathBuf, p: Personal, g: i64 }
fn library(d: &Path) -> Lib {
    let dir = d.join("lib");
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = Personal::open(&dir.join("history.sqlite"), Experiments::all()).unwrap();
    let g = p.glossary_create("合成词表", &[e(A, B), e(B, C)]).unwrap();
    for t in ["i-tidy", "i-dedupe", "i-blank"] { p.glossary_bind(g, &Target::Tool(t.into())).unwrap(); }
    Lib { dir, p, g }
}

/// The root task: an ordinary run (external selection, one card, one start marker), then the
/// host's glossary step on its text output with the revisions frozen at the start.
struct Root { run_id: String, shown: String, frozen: Vec<(i64, i64)> }
fn root(l: &mut Lib, temporary: bool, preset: Option<i64>, during: &mut dyn FnMut(&mut Personal)) -> Root {
    let frozen = l.p.glossary_freeze("i-tidy", preset).unwrap();
    during(&mut l.p);
    let mut c = Case::new("p53-root", &format!("  {A}  \n{ROOT_MARK}\n"));
    if temporary { c.source = Source::UseOnce; c.paused = true; }
    let mut live = Live::spawn_fresh(&exe(), &l.dir, &c, None, &mut cs_harness::ids::OsIds::default()).unwrap();
    let run_id = live.run_ids.run_id.clone();
    let o = run_case(&mut live, &pkg("example.tidy"), &c);
    drop(live);
    assert_eq!(o.end, "OK", "{o:?}");
    let raw = o.panel.clone().unwrap_or(o.clipboard.text.clone());
    let (shown, _) = frozen.apply(&raw).unwrap();
    Root { run_id, shown, frozen: frozen.glossaries.iter().map(|(id, rev, _)| (*id, *rev)).collect() }
}

/// One derived step in a window: the run gets the window's text (or the selected part) and
/// nothing else. Step ids are minted by the host (OsIds), never chosen by the window.
fn step(w: &mut Session, scratch: &Path, name: &str, range: Option<(usize, usize)>, trace_out: &mut String) -> (String, Result<Finished, DeriveError>) {
    let p = pkg(name);
    let (rev, text) = w.current().map(|(r, t)| (r, t.to_string())).unwrap();
    let id = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap().run_id;
    let run = w.begin(rev, range, name, ok(&p), id.clone()).unwrap();
    // What the step is given: the chosen text exactly, an empty grant set, no write-back target.
    let want = match range { None => text.clone(), Some((a, b)) => text[a..b].to_string() };
    assert_eq!(run.input, want);
    assert!(run.grants.is_empty() && !run.may_write_back, "{run:?}");
    let (out, trace) = derived_run_traced(&exe(), scratch, &p, &run, None, None, &mut |_| {});
    trace_out.push_str(&trace);
    let f = w.finish(&id, out);
    (id, f)
}

#[test]
fn p53_the_root_shows_b_and_every_derived_step_keeps_b() {
    let d = fresh("p53-keep");
    let mut l = library(&d);
    let r = root(&mut l, false, None, &mut |_| {});
    assert_eq!(r.shown, format!("{B}\n{ROOT_MARK}\n"), "root: A→B once, never B→C in the same pass");
    // Positive control: the same identity tool as a root run on B would turn it into C; the
    // glossary really is bound and would apply outside a window.
    let frozen = l.p.glossary_freeze("i-tidy", None).unwrap();
    assert_eq!(frozen.apply(&format!("{B}\n")).unwrap().0, format!("{C}\n"));
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut trace = String::new();
    let mut w = Session::open("结果窗".into(), &r.run_id, &r.shown, false, Limits::default());
    // Whole: identity step (tidy on tidy text) keeps B although i-tidy has the binding.
    let (_, f) = step(&mut w, &scratch, "example.tidy", None, &mut trace);
    assert!(matches!(f, Ok(Finished::Revision(1))), "{f:?}");
    assert_eq!(w.current().unwrap().1, r.shown);
    // Partial: only B goes, the candidate is B, applied it is still B.
    let (rev, text) = w.current().map(|(a, t)| (a, t.to_string())).unwrap();
    let a = text.find(B).unwrap();
    let (_, f) = step(&mut w, &scratch, "example.tidy", Some((a, a + B.len())), &mut trace);
    let Ok(Finished::Candidate { id, stale: false }) = f else { panic!("{f:?}") };
    assert_eq!(w.candidates()[0].output, B);
    assert_eq!(w.apply(id), Ok(rev + 1));
    assert_eq!(w.current().unwrap().1, r.shown);
    // Undo, then three steps in a row with three bound tools: B every time.
    assert_eq!(w.undo(), Ok(rev));
    for name in ["example.dedupe", "example.blanklines", "example.tidy"] {
        let (_, f) = step(&mut w, &scratch, name, None, &mut trace);
        assert!(matches!(f, Ok(Finished::Revision(_))), "{name}: {f:?}");
        assert!(w.current().unwrap().1.contains(B) && !w.current().unwrap().1.contains(C), "{name}: {:?}", w.current());
    }
    // Nothing of the glossary went to any step: no C, no entry, no glossary name in frames,
    // tape, start logs or diagnostics.
    for m in [C, "合成词表"] { assert!(!trace.contains(m), "a step saw {m}"); }
    assert!(walk(&scratch).is_empty());
    let _ = l.g;
    drop(l);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p53_preset_binding_and_edits_during_the_root_run_do_not_reach_the_window() {
    let d = fresh("p53-preset");
    let mut l = library(&d);
    // A second glossary bound only to a preset of the step tool.
    let m = manifest(&pkg("example.tidy"));
    let preset = l.p.preset_create(&who("i-tidy", "example.tidy"), &m, "会议纪要", &parse(r#"{"trimLines":true}"#, &ParseOptions::WIRE).unwrap()).unwrap();
    let pg = l.p.glossary_create("预设词表", &[e(B, "预设替换值")]).unwrap();
    l.p.glossary_bind(pg, &Target::Preset(preset)).unwrap();
    assert!(!l.p.glossary_freeze("i-tidy", Some(preset)).unwrap().glossaries.is_empty(), "the preset binding is real");
    // During the root run the bound glossary is edited (A→C) and the preset's is deleted.
    let g = l.g;
    let r = root(&mut l, false, None, &mut |p| {
        let rev = p.glossary(g).unwrap().revision;
        p.glossary_edit(g, rev, "合成词表", &[e(A, C)]).unwrap();
        let b = p.glossary_bindings(pg).unwrap();
        p.glossary_delete(pg, &b).unwrap();
    });
    assert_eq!(r.frozen, vec![(g, 1)], "the root used the revision frozen at its start");
    assert_eq!(r.shown, format!("{B}\n{ROOT_MARK}\n"));
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut trace = String::new();
    let mut w = Session::open("结果窗".into(), &r.run_id, &r.shown, false, Limits::default());
    let (_, f) = step(&mut w, &scratch, "example.tidy", None, &mut trace);
    assert!(matches!(f, Ok(Finished::Revision(1))));
    assert_eq!(w.current().unwrap().1, r.shown, "neither the edited glossary nor a preset applies in the window");
    assert!(!trace.contains("预设替换值") && !trace.contains(C));
    drop(l);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p53_two_windows_with_the_same_name_and_a_late_answer() {
    let d = fresh("p53-two");
    let mut l = library(&d);
    let r = root(&mut l, false, None, &mut |_| {});
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    // Two windows of the same root with the same name.
    let mut a = Session::open("结果窗".into(), &r.run_id, &r.shown, false, Limits::default());
    let mut b = Session::open("结果窗".into(), &r.run_id, &r.shown, false, Limits::default());
    a.edited(&format!("{}{DERIVED_MARK}\n", r.shown)).unwrap();
    let p = pkg("example.tidy");
    let ida = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap().run_id;
    let idb = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap().run_id;
    assert_ne!(ida, idb, "step ids are the host's, never derived from the window name");
    let ra = a.begin(1, None, "tidy", ok(&p), ida.clone()).unwrap();
    let rb = b.begin(0, None, "tidy", ok(&p), idb.clone()).unwrap();
    let (oa, _) = derived_run_traced(&exe(), &scratch, &p, &ra, None, None, &mut |_| {});
    let (ob, _) = derived_run_traced(&exe(), &scratch, &p, &rb, None, None, &mut |_| {});
    assert_eq!(b.finish(&ida, oa.clone()), Err(DeriveError::UnknownRun), "B refuses A's answer");
    assert_eq!(a.finish(&idb, ob.clone()), Err(DeriveError::UnknownRun), "A refuses B's answer");
    assert!(matches!(a.finish(&ida, oa), Ok(Finished::Revision(2))));
    assert!(matches!(b.finish(&idb, ob), Ok(Finished::Revision(1))));
    assert!(a.current().unwrap().1.contains(DERIVED_MARK) && !b.current().unwrap().1.contains(DERIVED_MARK));
    // A late answer for an old revision: the window moved on (an edit), so it is refused as
    // stale and nothing lands on the new text.
    let (rev, _) = a.current().unwrap();
    let late = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap().run_id;
    let rl = a.begin(rev, None, "tidy", ok(&p), late.clone()).unwrap();
    a.edited("用户又改了一版\n").unwrap();
    let (ol, _) = derived_run_traced(&exe(), &scratch, &p, &rl, None, None, &mut |_| {});
    assert_eq!(a.finish(&late, ol), Err(DeriveError::Stale { current: rev + 1 }));
    assert_eq!(a.current().unwrap().1, "用户又改了一版\n");
    assert!(walk(&scratch).is_empty());
    drop(l);
    std::fs::remove_dir_all(&d).unwrap();
}

/// After close, cancel or a crashed step: the derived body is nowhere; the root original is
/// where the source allows it (normal: one record; temporary: none).
fn scan_after(temporary: bool, how: &str) {
    let d = fresh(&format!("p53-scan-{temporary}-{how}"));
    let mut l = library(&d);
    let r = root(&mut l, temporary, None, &mut |_| {});
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut w = Session::open("结果窗".into(), &r.run_id, &r.shown, temporary, Limits::default());
    w.edited(&format!("{DERIVED_MARK}\n{}", r.shown)).unwrap();
    let p = pkg("example.dedupe");
    let (rev, _) = w.current().unwrap();
    let id = cs_harness::ids::RunIds::mint(&mut cs_harness::ids::OsIds::default()).unwrap().run_id;
    let run = w.begin(rev, None, "dedupe", ok(&p), id.clone()).unwrap();
    assert_eq!(run.temporary, temporary, "D32: temporary is inherited, never lifted");
    match how {
        "cancel" => { w.cancel(&id); let (late, _) = derived_run_traced(&exe(), &scratch, &p, &run, None, None, &mut |_| {}); assert_eq!(w.finish(&id, late), Err(DeriveError::Cancelled)); }
        "crash" => { let (out, _) = derived_run_traced(&exe(), &scratch, &p, &run, None, Some("exit-after-start"), &mut |_| {}); assert!(matches!(w.finish(&id, out), Ok(Finished::Failed(_)))); }
        _ => { let (out, _) = derived_run_traced(&exe(), &scratch, &p, &run, None, None, &mut |_| {}); assert!(matches!(w.finish(&id, out), Ok(Finished::Revision(_)))); }
    }
    w.close();
    assert!(w.current().is_none() && w.held_bytes() == 0);
    drop(w);
    // The library and every file beside it (database, WAL, logs), the recovery reading and the
    // personal export pack.
    let db = read_db(&l.dir, true);
    let view = recovery_view(&db);
    let pack = l.p.export_pack(&cs_personal::pack::Choice { installs: vec![who("i-tidy", "example.tidy")], samples: true, glossaries: true, sources: vec![] }).unwrap();
    assert!(holds(&l.dir, DERIVED_MARK).is_empty(), "{:?}", holds(&l.dir, DERIVED_MARK));
    assert!(!view.contains(DERIVED_MARK) && !pack.contains(DERIVED_MARK) && !pack.contains(&r.run_id));
    // The root original: allowed in the normal library, absent for a temporary root.
    let root_files = holds(&l.dir, ROOT_MARK);
    if temporary { assert!(root_files.is_empty() && db.records == 0, "{root_files:?}"); } else { assert!(!root_files.is_empty() && db.records == 1); }
    assert!(!pack.contains(ROOT_MARK), "the export pack holds personal data only");
    // Positive control for the scan.
    std::fs::write(l.dir.join("control.txt"), DERIVED_MARK).unwrap();
    assert_eq!(holds(&l.dir, DERIVED_MARK).len(), 1);
    std::fs::remove_file(l.dir.join("control.txt")).unwrap();
    assert!(walk(&scratch).is_empty());
    drop(l);
    std::fs::remove_dir_all(&d).unwrap();
}
#[test] fn p53_normal_source_close_cancel_crash() { for how in ["close", "cancel", "crash"] { scan_after(false, how); } }
#[test] fn p53_temporary_source_close_cancel_crash() { for how in ["close", "cancel", "crash"] { scan_after(true, how); } }

#[test]
fn p53_a_temporary_chain_keeps_the_copy_question() {
    let d = fresh("p53-temp-copy");
    let mut l = library(&d);
    let r = root(&mut l, true, None, &mut |_| {});
    let scratch = d.join("derived");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut w = Session::open("结果窗".into(), &r.run_id, &r.shown, true, Limits::default());
    let mut trace = String::new();
    for name in ["example.tidy", "example.dedupe", "example.blanklines"] {
        let (_, f) = step(&mut w, &scratch, name, None, &mut trace);
        assert!(matches!(f, Ok(Finished::Revision(_))), "{f:?}");
    }
    let text = w.current().unwrap().1.to_string();
    assert!(text.contains(B) && !text.contains(C));
    let mut clip = cs_core::output::Clipboard::new(3, "别处");
    assert_eq!(copy_from_window(&mut clip, &text, w.temporary, false, 1), WindowCopy::NeedsConsent);
    assert_eq!(clip.text, "别处");
    assert_eq!(copy_from_window(&mut clip, &text, w.temporary, true, 2), WindowCopy::Written);
    assert!(clip.recorded.is_empty());
    drop(l);
    std::fs::remove_dir_all(&d).unwrap();
}
