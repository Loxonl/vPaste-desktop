//! P40–P41 with the real QuickJS-NG child: partial processing and continued processing in a
//! result window session, interleaved chains, cancel, close, and zero files left behind.
mod common;
use common::*;
use cs_harness::samples::derived_run;
use cs_personal::derived::*;
use cs_personal::samples::testable;

fn pkg(name: &str) -> String { std::fs::read_to_string(format!("{}/../examples/text/packages/{name}.vps", env!("CARGO_MANIFEST_DIR"))).unwrap() }
fn ok(p: &str) -> Result<(), String> { testable(&cs_contract::package::import_text(p, &cs_checks::Es2022Strict).unwrap().manifest) }
const MARK: &str = "临时标记甲乙";

/// One step as the window does it: begin on the current revision, run, finish.
fn step(w: &mut Session, scratch: &std::path::Path, name: &str, range: Option<(usize, usize)>, id: &str, leftovers: &mut Vec<String>) -> Result<Finished, DeriveError> {
    let p = pkg(name);
    let (rev, _) = w.current().ok_or(DeriveError::Closed)?;
    let run = w.begin(rev, range, name, ok(&p), id.into())?;
    let out = derived_run(&exe(), scratch, &p, &run, None, &mut |dir| {
        // Whatever the run left on disk before cleanup: no file may hold the window's text.
        for e in walk(dir) { if std::fs::read(&e).map(|b| String::from_utf8_lossy(&b).contains(MARK)).unwrap_or(false) { leftovers.push(e.display().to_string()); } }
    });
    w.finish(id, out)
}
fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(d) { for e in rd.flatten() { let p = e.path(); if p.is_dir() { v.extend(walk(&p)); } else { v.push(p); } } }
    v
}

#[test]
fn p41_three_steps_without_the_clipboard_and_nothing_on_disk() {
    let d = fresh("p41-chain");
    let input = format!("\n\n{MARK}\n\n\n  周会  \n周会\n\n{MARK}\n\n");
    let mut w = Session::open("win-a".into(), "run-parent", &input, true, Limits::default());
    let mut left = vec![];
    // 清理换行 → 稳定去重 → 整理格式, each pressed by the user.
    assert!(matches!(step(&mut w, &d, "example.blanklines", None, "s1", &mut left), Ok(Finished::Revision(1))));
    assert_eq!(w.current().unwrap().1, format!("{MARK}\n\n  周会  \n周会\n\n{MARK}\n"));
    assert!(matches!(step(&mut w, &d, "example.dedupe", None, "s2", &mut left), Ok(Finished::Revision(2))));
    assert_eq!(w.current().unwrap().1, format!("{MARK}\n\n  周会  \n周会\n\n"));
    assert!(matches!(step(&mut w, &d, "example.tidy", None, "s3", &mut left), Ok(Finished::Revision(3))));
    assert_eq!(w.current().unwrap().1, format!("{MARK}\n\n周会\n周会\n\n"));
    assert_eq!(w.steps.iter().map(|s| (s.from_rev, s.to_rev, s.state)).collect::<Vec<_>>(), [(0, Some(1), "done"), (1, Some(2), "done"), (2, Some(3), "done")]);
    // Back one step; nothing re-runs.
    assert_eq!(w.undo(), Ok(2));
    assert_eq!(w.steps.len(), 3);
    assert!(left.is_empty(), "a temporary chain left text on disk: {left:?}");
    assert_eq!(walk(&d).len(), 0, "every run directory removed");
    // Tools that are not local text transforms are refused with the reason, never run.
    let (rev, _) = w.current().unwrap();
    let e = w.begin(rev, None, "example.mail", ok(&mail()), "x".into()).unwrap_err();
    assert!(e.text().contains("发送邮件"), "{}", e.text());
    w.close();
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p40_middle_lines_only_and_failure_keeps_the_text() {
    let d = fresh("p40-part");
    let t = "标题\nb\na\nb\nc\n结尾 👍🏽\n";
    let mut w = Session::open("win-b".into(), "run-parent", t, false, Limits::default());
    let (a, b) = (t.find("b\n").unwrap(), t.find("c\n").unwrap());
    let mut left = vec![];
    let Ok(Finished::Candidate { id, stale: false }) = step(&mut w, &d, "example.dedupe", Some((a, b)), "p1", &mut left) else { panic!() };
    assert_eq!(w.candidates()[0].output, "b\na\n", "the script saw only the two middle lines");
    assert_eq!(w.current().unwrap().1, t, "a candidate is only a preview");
    w.apply(id).unwrap();
    assert_eq!(w.current().unwrap().1, "标题\nb\na\nc\n结尾 👍🏽\n");
    // A script error: the text stays as it was.
    let bad = pkg("example.dedupe").replace("const text = ctx.input.text;", "const text = ctx.input.text; throw new Error(\"x\");");
    let (rev, now) = w.current().map(|(r, s)| (r, s.to_string())).unwrap();
    let run = w.begin(rev, Some((0, 6)), "bad", Ok(()), "p2".into()).unwrap();
    let out = derived_run(&exe(), &d, &bad, &run, None, &mut |_| {});
    assert_eq!(w.finish("p2", out), Ok(Finished::Failed("SCRIPT_ERROR".into())));
    assert_eq!(w.current().unwrap().1, now);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p41_two_chains_interleave_one_cancels_one_window_closes() {
    let d = fresh("p41-two");
    let mut x = Session::open("win-x".into(), "run-x", "a\na\n\n\nb\n", false, Limits::default());
    let mut y = Session::open("win-y".into(), "run-x", "a\na\n\n\nb\n", false, Limits::default()); // same parent, same text, other window
    let (px, py) = (pkg("example.dedupe"), pkg("example.blanklines"));
    let rx = x.begin(0, None, "dedupe", ok(&px), "x1".into()).unwrap();
    let ry = y.begin(0, None, "blank", ok(&py), "y1".into()).unwrap();
    // y's answer delivered to x is not x's.
    let oy = derived_run(&exe(), &d, &py, &ry, None, &mut |_| {});
    assert_eq!(x.finish("y1", oy.clone()), Err(DeriveError::UnknownRun));
    x.cancel("x1");
    let ox = derived_run(&exe(), &d, &px, &rx, None, &mut |_| {});
    assert_eq!(x.finish("x1", ox), Err(DeriveError::Cancelled));
    assert_eq!(x.current().unwrap().1, "a\na\n\n\nb\n", "cancelled: unchanged");
    assert_eq!(y.finish("y1", oy), Ok(Finished::Revision(1)));
    // The previous step changes under a pending one: the late answer does not land.
    let ry2 = y.begin(1, None, "dedupe", ok(&px), "y2".into()).unwrap();
    y.edited("改过\n").unwrap();
    let o = derived_run(&exe(), &d, &px, &ry2, None, &mut |_| {});
    assert!(matches!(y.finish("y2", o), Err(DeriveError::Stale { .. })));
    assert_eq!(y.current().unwrap().1, "改过\n");
    // Close: answers after it are refused, nothing is readable.
    let ry3 = y.begin(2, None, "dedupe", ok(&px), "y3".into()).unwrap();
    y.close();
    let o = derived_run(&exe(), &d, &px, &ry3, None, &mut |_| {});
    assert_eq!(y.finish("y3", o), Err(DeriveError::Closed));
    assert_eq!(y.current(), None);
    std::fs::remove_dir_all(&d).unwrap();
}

/// The offline result window (ui/test/fixtures/chain.json): the host's real answers for the
/// demo steps, keyed by tool and input, so the stand-in host can replay them.
#[test]
fn p41_chain_fixture_is_current() {
    use cs_contract::json::{encode_jcs, Json};
    let d = fresh("p41-fx");
    let start = "\n\n周会纪要\n\n\n  周会  \n周会\n\n行动项：发周报\n\n";
    let mut runs: Vec<Json> = vec![];
    let mut w = Session::open("win".into(), "run-parent", start, true, Limits::default());
    let mut left = vec![];
    for (i, t) in ["example.blanklines", "example.dedupe", "example.tidy"].iter().enumerate() {
        let before = w.current().unwrap().1.to_string();
        step(&mut w, &d, t, None, &format!("f{i}"), &mut left).unwrap();
        runs.push(Json::obj(vec![("tool", Json::str(*t)), ("input", Json::str(&before)), ("output", Json::str(w.current().unwrap().1))]));
    }
    // A partial step: the two "周会" lines through dedupe.
    let cur = w.current().unwrap().1.to_string();
    let a = cur.find("周会\n").unwrap();
    let b = cur.find("行动项").unwrap();
    let p = pkg("example.dedupe");
    let (rev, _) = w.current().unwrap();
    let run = w.begin(rev, Some((a, b)), "example.dedupe", ok(&p), "fp".into()).unwrap();
    let out = derived_run(&exe(), &d, &p, &run, None, &mut |_| {}).unwrap();
    runs.push(Json::obj(vec![("tool", Json::str("example.dedupe")), ("input", Json::str(&cur[a..b])), ("output", Json::str(&out))]));
    let fx = Json::obj(vec![("start", Json::str(start)), ("runs", Json::Arr(runs)), ("refused", Json::obj(vec![("example.mail", Json::str(testable(&cs_contract::package::import_text(&mail(), &cs_checks::Es2022Strict).unwrap().manifest).unwrap_err()))]))]);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/chain.json");
    let text = encode_jcs(&fx) + "\n";
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    std::fs::remove_dir_all(&d).unwrap();
    assert!(left.is_empty());
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "chain.json drifted: rerun with CS_FIXTURES_WRITE=1 after checking");
}
