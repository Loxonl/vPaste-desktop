//! P47 (decision 2026-12-19): glossaries are managed by the host only. With the real QuickJS-NG
//! child: the script cannot read or enumerate a glossary through ctx, settings, the start frame
//! or any log; the run uses the revisions frozen at its start whatever is edited, deleted or
//! unbound meanwhile; a reinstalled tool (new install identity) inherits nothing; a limit
//! refuses the whole replacement; a continued step gets only the chosen text.
mod common;
use common::*;
use cs_harness::samples::*;
use cs_personal::derived::{Finished, Limits, Session};
use cs_personal::glossary::*;
use cs_personal::{Experiments, InstallRef, Personal};

fn pkg(name: &str) -> String { std::fs::read_to_string(format!("{}/../examples/text/packages/{name}.vps", env!("CARGO_MANIFEST_DIR"))).unwrap() }
fn lib(d: &std::path::Path) -> Personal { Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap() }
fn case<'a>(package: &'a str, input: &'a str) -> SampleCase<'a> { SampleCase { package, input, settings: None, run_ms: 5000 } }
fn walk(d: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(d) { for e in rd.flatten() { let p = e.path(); if p.is_dir() { v.extend(walk(&p)); } else { v.push(p); } } }
    v
}
/// Every file of a run directory, as text, before it is removed.
fn files_text(dir: &std::path::Path, out: &mut String) { for f in walk(dir) { if let Ok(b) = std::fs::read(&f) { out.push_str(&String::from_utf8_lossy(&b)); } } }

// Synthetic markers: a key the input contains, its replacement, and a pair that never occurs.
const KEY: &str = "术语甲乙";
const VALUE: &str = "替换标记戊己";
const HIDDEN_KEY: &str = "未出现键庚辛";
const HIDDEN_VALUE: &str = "未出现值壬癸";

#[test]
fn p47_the_script_cannot_read_or_enumerate_a_glossary_anywhere() {
    let d = fresh("p47-read");
    let mut p = lib(&d);
    let g = p.glossary_create("合成词表", &[e(KEY, VALUE), e(HIDDEN_KEY, HIDDEN_VALUE)]).unwrap();
    p.glossary_bind(g, &Target::Tool("i-tidy".into())).unwrap();
    // A probe that looks everywhere a script may look: ctx (deeply) and settings. Globals such
    // as globalThis are refused before any run by the package check.
    let probe = pkg("example.tidy").replace("const text = ctx.input.text;", r#"const seen = [];
  const walk = (o, path, depth) => { if (depth > 4 || o === null || typeof o !== 'object') return; for (const k of Object.getOwnPropertyNames(o)) { seen.push(path + '.' + k); try { walk(o[k], path + '.' + k, depth + 1); } catch (e) {} } };
  walk(ctx, 'ctx', 0);
  seen.push('settings=' + JSON.stringify(ctx.settings));
  const text = ctx.input.text + '\n' + seen.join('\n') + '\n';
  return { type: 'text', text };"#);
    let mut files = String::new();
    let o = run_with_glossary(&exe(), &d, "probe", &case(&probe, &format!("{KEY}\n")), &mut p, "i-tidy", None, &mut |_| {}, &mut |dir| files_text(dir, &mut files));
    let SampleRun::Output(raw) = &o.run else { panic!("{:?}", o.run) };
    assert!(raw.contains("ctx.input") && raw.contains("ctx.settings") && raw.contains("settings="), "the probe really looked: {raw}");
    let low = raw.to_lowercase();
    assert!(!low.contains("glossar") && !low.contains("词表"), "the script saw a glossary: {raw}");
    for m in [VALUE, HIDDEN_KEY, HIDDEN_VALUE] {
        assert!(!raw.contains(m), "script output holds {m}");
        assert!(!o.trace.contains(m), "frames, tape, start log or diagnostics hold {m}");
        assert!(!files.contains(m), "the run directory held {m}");
    }
    // The host replaced after the run, and told the user about private words.
    assert_eq!(o.replaced, Ok(1));
    assert!(o.shown.as_deref().unwrap().starts_with(VALUE), "{:?}", o.shown);
    assert!(o.notice.as_deref().unwrap().contains("私人信息"), "{:?}", o.notice);
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p47_edits_deletes_and_unbinds_during_a_run_wait_for_the_next_run() {
    let d = fresh("p47-during");
    let mut p = lib(&d);
    let edited = p.glossary_create("会改的表", &[e("周会", "周例会")]).unwrap();
    let deleted = p.glossary_create("会删的表", &[e("发周报", "提交周报")]).unwrap();
    let unbound = p.glossary_create("会解绑的表", &[e("vpaste", "vPaste")]).unwrap();
    for g in [edited, deleted, unbound] { p.glossary_bind(g, &Target::Tool("i-tidy".into())).unwrap(); }
    let tidy = pkg("example.tidy");
    let input = "  周会  \n发周报\nvpaste\n";
    let o = run_with_glossary(&exe(), &d, "r1", &case(&tidy, input), &mut p, "i-tidy", None, &mut |p| {
        let rev = p.glossary(edited).unwrap().revision;
        p.glossary_edit(edited, rev, "会改的表", &[e("周会", "全员会")]).unwrap();
        let shown = p.glossary_bindings(deleted).unwrap();
        p.glossary_delete(deleted, &shown).unwrap();
        p.glossary_unbind(unbound, &Target::Tool("i-tidy".into())).unwrap();
    }, &mut |_| {});
    assert_eq!(o.frozen.len(), 3, "three glossaries frozen at the start");
    assert_eq!(o.shown.as_deref(), Some("周例会\n提交周报\nvPaste\n"), "this run keeps the revisions it started with");
    let o2 = run_with_glossary(&exe(), &d, "r2", &case(&tidy, input), &mut p, "i-tidy", None, &mut |_| {}, &mut |_| {});
    assert_eq!(o2.frozen, vec![(edited, 2)], "the next run: only the edited table, at its new revision");
    assert_eq!(o2.shown.as_deref(), Some("全员会\n发周报\nvpaste\n"));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p47_a_reinstalled_tool_inherits_no_binding_and_the_old_one_stays_visible() {
    let d = fresh("p47-reinstall");
    let mut p = lib(&d);
    let old = InstallRef { install: "i-tidy-1".into(), script_id: "example.tidy".into(), origin: "local".into(), version: "1.0.0".into(), digest: "d1".into() };
    let g = p.glossary_create("固定替换", &[e("周会", "周例会")]).unwrap();
    p.glossary_bind(g, &Target::Tool(old.install.clone())).unwrap();
    p.uninstall(&old, true).unwrap();
    // Installed again: a new install identity; same script id and name prove nothing.
    let tidy = pkg("example.tidy");
    let o = run_with_glossary(&exe(), &d, "new", &case(&tidy, "周会\n"), &mut p, "i-tidy-2", None, &mut |_| {}, &mut |_| {});
    assert!(o.frozen.is_empty(), "{:?}", o.frozen);
    assert_eq!((o.shown.as_deref(), o.notice.as_deref()), (Some("周会\n"), None));
    assert_eq!(p.glossary_bindings(g).unwrap(), vec![], "the old binding left with the old install");
    assert_eq!(p.unbound_for("example.tidy").unwrap().len(), 1, "kept as unbound data the user can relink");
    assert!(p.glossary(g).is_ok(), "the glossary itself stays");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p47_a_limit_refuses_the_whole_replacement() {
    let d = fresh("p47-limit");
    let mut p = lib(&d);
    let long = "长".repeat(VALUE_MAX);
    let g = p.glossary_create("会变长", &[e("周会", "周例会"), e("a", &long)]).unwrap();
    p.glossary_bind(g, &Target::Tool("i-tidy".into())).unwrap();
    let input = format!("周会\n{}\n", "a".repeat(200));
    let o = run_with_glossary(&exe(), &d, "grow", &case(&pkg("example.tidy"), &input), &mut p, "i-tidy", None, &mut |_| {}, &mut |_| {});
    let SampleRun::Output(raw) = &o.run else { panic!() };
    assert!(matches!(o.replaced, Err(GlossaryError::Growth { .. })), "{:?}", o.replaced);
    assert_eq!(o.shown.as_ref(), Some(raw), "nothing replaced, not even the short entry before the limit");
    assert!(o.shown.as_deref().unwrap().starts_with("周会"));
    assert!(o.notice.as_deref().unwrap().contains("一处也没有替换"), "{:?}", o.notice);
    // Over the size and count limits a glossary cannot even be saved.
    assert_eq!(p.glossary_create("太多", &(0..=MAX_ENTRIES).map(|i| e(&format!("k{i}"), "v")).collect::<Vec<_>>()), Err(GlossaryError::TooManyEntries));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p47_a_continued_step_gets_only_the_chosen_text() {
    let d = fresh("p47-continue");
    let mut p = lib(&d);
    let g = p.glossary_create("合成词表", &[e(KEY, VALUE), e(HIDDEN_KEY, HIDDEN_VALUE)]).unwrap();
    // Bound to both tools: the first run's output is replaced by the host; the continued step
    // still gets only the text and has no glossary applied to its own output.
    for t in ["i-tidy", "i-dedupe"] { p.glossary_bind(g, &Target::Tool(t.into())).unwrap(); }
    let first = run_with_glossary(&exe(), &d, "first", &case(&pkg("example.tidy"), &format!("{KEY}\n{KEY}\n")), &mut p, "i-tidy", None, &mut |_| {}, &mut |_| {});
    let shown = first.shown.unwrap();
    assert_eq!(shown, format!("{VALUE}\n{VALUE}\n"));
    let mut w = Session::open("win".into(), "run-first", &format!("{shown}{KEY}\n"), false, Limits::default());
    let dedupe = pkg("example.dedupe");
    let t = cs_personal::samples::testable(&cs_contract::package::import_text(&dedupe, &cs_checks::Es2022Strict).unwrap().manifest);
    let run = w.begin(0, None, "i-dedupe", t, "s1".into()).unwrap();
    assert_eq!(run.input, format!("{VALUE}\n{VALUE}\n{KEY}\n"), "exactly the window's text");
    assert!(run.grants.is_empty() && !run.may_write_back);
    let (r, trace) = run_sample_traced(&exe(), &d, &run.run_id, &SampleCase { package: &dedupe, input: &run.input, settings: None, run_ms: run.run_ms }, &mut |_| {});
    let out = match r { SampleRun::Output(o) => Ok(o), x => Err(format!("{x:?}")) };
    assert!(!trace.contains(HIDDEN_KEY) && !trace.contains(HIDDEN_VALUE), "no glossary content travels with the step");
    assert!(!trace.to_lowercase().contains("glossar"));
    // No glossary applied to the step's own output: the key it still holds stays as it is.
    assert!(matches!(w.finish("s1", out), Ok(Finished::Revision(1))));
    assert_eq!(w.current().unwrap().1, format!("{VALUE}\n{KEY}\n"));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}
