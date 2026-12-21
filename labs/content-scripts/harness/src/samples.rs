//! P35 (研究 04): run one personal sample in isolation, with the real QuickJS-NG child.
//!
//! The run is a simulation in a throwaway directory: the result is only shown (never copied,
//! written back or saved), the fake mail and translate services are absent, the input is a
//! hand-written text used once, and the directory (with its scratch history file) is removed
//! afterwards. The user's history, deliveries and grants are never touched. Only scripts the
//! caller has already accepted as testable come here (cs-personal::samples::testable).
use crate::*;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SampleRun {
    Output(String),
    /// The script failed (code as on the wire, e.g. SCRIPT_ERROR, RESULT_INVALID).
    Failed(String),
    Timeout,
    /// The run could not start (ids, refused package): the reason code.
    NotStarted(String),
}

pub struct SampleCase<'a> { pub package: &'a str, pub input: &'a str, pub settings: Option<Json>, pub run_ms: i64 }

/// One isolated run. `scratch` is a directory the caller owns; a fresh subdirectory is made
/// and removed inside it.
pub fn run_sample(exe: &Path, scratch: &Path, tag: &str, c: &SampleCase) -> SampleRun { run_sample_with(exe, scratch, tag, c, &mut |_| {}) }

/// As `run_sample`; `inspect` sees the run directory right before it is removed (tests: what
/// a temporary run left on disk).
pub fn run_sample_with(exe: &Path, scratch: &Path, tag: &str, c: &SampleCase, inspect: &mut dyn FnMut(&Path)) -> SampleRun {
    run_sample_traced(exe, scratch, tag, c, inspect).0
}

/// P47/P48: as `run_sample_with`, and also returns everything the run produced as text that a
/// marker scan can read: every frame body both ways, the host's tape and start log, and the
/// child's own diagnostics. Nothing here is kept after the call.
pub fn run_sample_traced(exe: &Path, scratch: &Path, tag: &str, c: &SampleCase, inspect: &mut dyn FnMut(&Path)) -> (SampleRun, String) {
    traced(exe, scratch, tag, c, None, inspect)
}

fn traced(exe: &Path, scratch: &Path, tag: &str, c: &SampleCase, fault: Option<&str>, inspect: &mut dyn FnMut(&Path)) -> (SampleRun, String) {
    let dir = scratch.join(format!("sample-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    if std::fs::create_dir_all(&dir).is_err() { return (SampleRun::NotStarted("STORE_FAILED".into()), String::new()); }
    let mut case = Case::new(tag, c.input);
    case.mode = RunMode::Simulation;
    case.source = Source::UseOnce;
    case.translate = None;
    case.mail = None;
    case.run_ms = c.run_ms;
    let mut trace = String::new();
    let r = match Live::spawn_fresh(exe, &dir, &case, fault, &mut ids::OsIds::default()) {
        Err(_) => SampleRun::NotStarted("IDS".into()),
        Ok(mut l) => {
            l.frozen_settings = c.settings.clone();
            let o = run_case(&mut l, c.package, &case);
            for f in &o.frames { trace.push_str(&f.body); trace.push('\n'); }
            for t in &o.tape { trace.push_str(&cs_contract::json::encode_jcs(t)); trace.push('\n'); }
            for s in &l.start_log { trace.push_str(s); trace.push('\n'); }
            for s in l.exec.diagnostics() { trace.push_str(&s); trace.push('\n'); }
            drop(l);
            // A sample run delivers nothing: the result is only shown.
            let delivered = o.clipboard.epoch != case.clipboard_epoch || !o.clipboard.recorded.is_empty() || !o.saved.is_empty() || o.files.unwrap_or(0) > 0;
            match (o.end.as_str(), o.panel, o.error) {
                _ if delivered => SampleRun::NotStarted("DELIVERY_REFUSED".into()),
                ("OK", Some(text), _) => SampleRun::Output(text),
                (_, _, Some(e)) if e.code == Code::Timeout => SampleRun::Timeout,
                (_, _, Some(e)) => SampleRun::Failed(e.code.as_str().to_string()),
                (end, _, None) => SampleRun::Failed(end.to_string()),
            }
        }
    };
    inspect(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    (r, trace)
}

/// P35: one sample checked end to end: testable script, the sample's preset (if any) frozen
/// over the defaults (never the user's saved settings, which may hold an account), one
/// isolated run, exact comparison. Returns the verdict and, for a finished run, the output the
/// user may look at (the only text `sample_accept` takes).
pub fn check_sample(exe: &Path, scratch: &Path, p: &cs_personal::Personal, package: &str, who: &cs_personal::InstallRef,
                    s: &cs_personal::samples::Sample, run_ms: i64) -> (cs_personal::samples::Verdict, Option<cs_personal::samples::Viewed>) {
    use cs_personal::samples::{compare, testable, Verdict, Viewed};
    let m = match cs_contract::package::import_text(package, &cs_checks::Es2022Strict) { Ok(pk) => pk.manifest, Err(e) => return (Verdict::Untestable(format!("脚本包无法读取（{}）", e.code.as_str())), None) };
    if let Err(why) = testable(&m) { return (Verdict::Untestable(why), None); }
    let settings = match p.freeze(&m, &Json::Obj(vec![]), s.preset, who) {
        Ok(f) => f.values,
        Err(cs_personal::presets::PresetError::NeedsCheck(r)) => return (Verdict::Incompatible(r), None),
        Err(e) => return (Verdict::Incompatible(vec![e.text()]), None),
    };
    match run_sample(exe, scratch, &format!("{}-{}", s.id, s.revision), &SampleCase { package, input: &s.input, settings: Some(settings), run_ms }) {
        SampleRun::Output(out) => (compare(&s.expected, &out), Some(Viewed { sample: s.id, revision: s.revision, output: out })),
        SampleRun::Failed(code) => (Verdict::Failed(code), None),
        SampleRun::Timeout => (Verdict::Timeout, None),
        SampleRun::NotStarted(code) => (Verdict::Failed(code), None),
    }
}

/// P37-02/03: one sample on the old and the candidate version, only because the user asked.
/// The candidate loads only under the existing trial permission; the old version runs only if
/// it may still run (not revoked, disabled or untrusted). A passing sample is never a
/// permission review: the report still needs the user's confirmation.
pub fn compare_versions(exe: &Path, scratch: &Path, p: &cs_personal::Personal, who: &cs_personal::InstallRef, c: &cs_personal::impact::Candidate,
                        old_pkg: &str, new_pkg: &str, s: &cs_personal::samples::Sample) -> cs_personal::impact::SampleImpact {
    use cs_personal::impact::{RunResult, SampleImpact};
    use cs_personal::samples::Verdict;
    if !c.trial_allowed { return SampleImpact::Pending("没有试运行许可，候选版本不加载".into()); }
    let run = |pkg: &str| {
        let (verdict, seen) = check_sample(exe, scratch, p, pkg, who, s, 5_000);
        RunResult { verdict, output: seen.map(|v| v.output) }
    };
    let new = run(new_pkg);
    if let Verdict::Untestable(why) = &new.verdict { return SampleImpact::Skipped(why.clone()); }
    if let Verdict::Failed(code) = &new.verdict { if code == "IDS" || code == "STORE_FAILED" { return SampleImpact::Unknown(format!("没能启动隔离运行（{code}）")); } }
    let old = if c.old_blocked.is_some() { None } else { Some(run(old_pkg)) };
    SampleImpact::Ran { old, new }
}

/// P39–P41: run one derived step (the window's text, or the selected part) with the real
/// child: same isolation as a sample (use once, simulation, nothing delivered), the step's own
/// budget, and no grants. Returns the output or the end code.
pub fn derived_run(exe: &Path, scratch: &Path, package: &str, run: &cs_personal::derived::DerivedRun, settings: Option<Json>, inspect: &mut dyn FnMut(&Path)) -> Result<String, String> {
    assert!(run.grants.is_empty() && !run.may_write_back, "a derived run carries nothing of its parent");
    match run_sample_with(exe, scratch, &run.run_id, &SampleCase { package, input: &run.input, settings, run_ms: run.run_ms }, inspect) {
        SampleRun::Output(o) => Ok(o),
        SampleRun::Failed(c) | SampleRun::NotStarted(c) => Err(c),
        SampleRun::Timeout => Err("TIMEOUT".into()),
    }
}

/// P47: what one run of a tool with host-managed glossaries showed the user.
#[derive(Debug)]
pub struct GlossaryOutcome {
    pub run: SampleRun,
    /// What the window shows: the replaced text, or the script's own output when nothing was
    /// replaced (no glossary, or the replacement was refused as a whole).
    pub shown: Option<String>,
    /// Number of replacements made, or the reason the replacement was refused as a whole.
    pub replaced: Result<usize, cs_personal::glossary::GlossaryError>,
    /// One line for the window: the privacy reminder after a replacement, or why none was made.
    pub notice: Option<String>,
    /// (glossary id, revision) frozen when the run started.
    pub frozen: Vec<(i64, i64)>,
    /// Frames, tape, start log and child diagnostics (for marker scans).
    pub trace: String,
}

/// P47 (decision 2026-12-19): glossaries stay with the host. The bound revisions are frozen when
/// the run starts; the script runs with its input and settings only (no glossary in ctx,
/// settings, the start frame or any log); after it returns text, the host replaces in one
/// literal pass, all or nothing. `during` runs after the freeze and before the replacement, as
/// edits, deletes or unbinds made while the run goes.
pub fn run_with_glossary(exe: &Path, scratch: &Path, tag: &str, c: &SampleCase, p: &mut cs_personal::Personal, install: &str, preset: Option<i64>,
                         during: &mut dyn FnMut(&mut cs_personal::Personal), inspect: &mut dyn FnMut(&Path)) -> GlossaryOutcome {
    use cs_personal::glossary::{applied_notice, GlossaryError};
    let frozen = match p.glossary_freeze(install, preset) { Ok(f) => f, Err(e) => return GlossaryOutcome { run: SampleRun::NotStarted("STORE_FAILED".into()), shown: None, replaced: Err(e), notice: None, frozen: vec![], trace: String::new() } };
    let revs = frozen.glossaries.iter().map(|(id, rev, _)| (*id, *rev)).collect();
    during(p);
    let (run, trace) = run_sample_traced(exe, scratch, tag, c, inspect);
    let SampleRun::Output(raw) = &run else { return GlossaryOutcome { run, shown: None, replaced: Ok(0), notice: None, frozen: revs, trace } };
    if frozen.glossaries.is_empty() { return GlossaryOutcome { shown: Some(raw.clone()), run, replaced: Ok(0), notice: None, frozen: revs, trace }; }
    match frozen.apply(raw) {
        Ok((t, n)) => GlossaryOutcome { shown: Some(t), notice: (n > 0).then(|| applied_notice(n)), run, replaced: Ok(n), frozen: revs, trace },
        Err(e) => {
            let why: GlossaryError = e;
            GlossaryOutcome { shown: Some(raw.clone()), notice: Some(format!("{}；显示的是工具原样输出，词表一处也没有替换", why.text())), run, replaced: Err(why), frozen: revs, trace }
        }
    }
}

/// P48: the explicit "复制" in a result window (normal or temporary). It reuses the existing
/// explicit-copy rule (cs_core::output explicit_confirm / explicit_commit: a new intent at the
/// current clipboard epoch, written with the host's ownership mark, so the listener does not
/// record it again and nothing flows back into vPaste history). A temporary window first needs
/// the user's consent that the system history and other apps may take the text (D32 table).
#[derive(Debug, PartialEq, Eq)]
pub enum WindowCopy { Written, NeedsConsent, Reconfirm, Manual }
pub fn copy_from_window(clip: &mut cs_core::output::Clipboard, text: &str, temporary: bool, consent: bool, op: u64) -> WindowCopy {
    use cs_core::output::{explicit_commit, explicit_confirm, Explicit};
    if temporary && !consent { return WindowCopy::NeedsConsent; }
    let intent = explicit_confirm(text, op, clip);
    let r = match explicit_commit(&intent, clip) { Explicit::Written { .. } => WindowCopy::Written, Explicit::Reconfirm { .. } => WindowCopy::Reconfirm, Explicit::Manual => WindowCopy::Manual };
    clip.poll();
    r
}

/// P48: as `derived_run`, also returning the run's trace (frames, logs, diagnostics) and taking
/// an executor fault hook (crash tests).
pub fn derived_run_traced(exe: &Path, scratch: &Path, package: &str, run: &cs_personal::derived::DerivedRun, settings: Option<Json>, fault: Option<&str>, inspect: &mut dyn FnMut(&Path)) -> (Result<String, String>, String) {
    assert!(run.grants.is_empty() && !run.may_write_back, "a derived run carries nothing of its parent");
    let (r, trace) = traced(exe, scratch, &run.run_id, &SampleCase { package, input: &run.input, settings, run_ms: run.run_ms }, fault, inspect);
    (match r { SampleRun::Output(o) => Ok(o), SampleRun::Failed(c) | SampleRun::NotStarted(c) => Err(c), SampleRun::Timeout => Err("TIMEOUT".into()) }, trace)
}
