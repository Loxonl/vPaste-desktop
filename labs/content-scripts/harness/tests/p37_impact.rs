//! P37 (研究 A06): what an update would change in the user's presets and samples.
mod common;
use common::*;
use cs_contract::json::{encode_jcs, Json};
use cs_harness::samples::*;
use cs_personal::impact::{ApplyError, Candidate, PresetImpact, SampleImpact};
use cs_personal::{Experiments, InstallRef, Personal};

fn tidy() -> String { std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/text/packages/example.tidy.vps")).unwrap() }
/// 1.1.0: "dash" bullets become "star", and blank lines at the very end are dropped.
fn tidy_next() -> String {
    tidy().replace(r#""version":"1.0.0""#, r#""version":"1.1.0""#).replace(r#""options":["none","dash"]"#, r#""options":["none","star"]"#)
        .replace(r#"set.bullet === "dash""#, r#"set.bullet === "star""#).replace(r#"lead + "- " + body"#, r#"lead + "* " + body"#)
        .replace("  const head = typeof", "  while (out.length && out[out.length - 1].trim() === \"\") out.pop();\n  const head = typeof")
}
/// 1.1.0b: same code, one more permission (asking the user during the run).
fn tidy_wider() -> String { tidy().replace(r#""version":"1.0.0""#, r#""version":"1.1.0""#).replace(r#""permissions":[]"#, r#""permissions":[{"op":"ui"}]"#) }
fn manifest(pkg: &str) -> Json { cs_contract::package::import_text(pkg, &cs_checks::Es2022Strict).unwrap().manifest }
fn digest(pkg: &str) -> String { cs_contract::sha256_hex(pkg.as_bytes()) }
fn who() -> InstallRef { InstallRef { install: "inst-tidy".into(), script_id: "example.tidy".into(), origin: "local".into(), version: "1.0.0".into(), digest: "d".into() } }
fn cand(old: &str, new: &str, perms_added: Vec<String>) -> Candidate {
    Candidate { old: manifest(old), new: manifest(new), old_digest: digest(old), new_digest: digest(new), old_blocked: None, trial_allowed: true,
        perms_added, missing_deps: vec![], revoked: (false, false) }
}
fn setup(tag: &str) -> (std::path::PathBuf, Personal, [i64; 3], [i64; 2]) {
    let d = fresh(tag);
    std::fs::create_dir_all(d.join("scratch")).unwrap();
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let m = manifest(&tidy());
    let w = who();
    let j = common::j;
    let a = p.preset_create(&w, &m, "会议纪要", &j(r#"{"bullet":"dash","collapseBlank":true,"keepIndent":false,"trimLines":true}"#)).unwrap();
    let b = p.preset_create(&w, &m, "代码", &j(r#"{"bullet":"none","collapseBlank":false,"keepIndent":true}"#)).unwrap();
    let c = p.preset_create(&w, &m, "只去空白", &j(r#"{"trimLines":true}"#)).unwrap();
    let s1 = p.sample_create(&w, None, "多行", "  周会  \n行动项\n", "周会\n行动项\n").unwrap();
    let s2 = p.sample_create(&w, None, "结尾空行", "周会\n\n\n", "周会\n\n").unwrap();
    (d, p, [a, b, c], [s1, s2])
}

#[test]
fn p37_report_lists_each_preset_and_runs_samples_only_on_request() {
    let (d, p, [a, b, c], [s1, s2]) = setup("p37-report");
    let k = cand(&tidy(), &tidy_next(), vec![]);
    let r = p.impact("inst-tidy", &k).unwrap();
    let by = |id: i64| r.presets.iter().find(|x| x.0 == id).unwrap().2.clone();
    assert!(matches!(by(a), PresetImpact::NeedsCheck(ref why) if why.iter().any(|w| w.contains("不再提供选项 dash"))), "{:?}", by(a));
    assert_eq!((by(b), by(c)), (PresetImpact::Unaffected, PresetImpact::Unaffected));
    assert!(r.samples.iter().all(|x| x.2 == SampleImpact::NotRun), "the preview runs no code");
    assert!(r.needs_confirm);
    // The user asks: isolated runs of both versions.
    let w = who();
    let run = |id: i64| compare_versions(&exe(), &d.join("scratch"), &p, &w, &k, &tidy(), &tidy_next(), &p.sample(id).unwrap());
    let one = run(s1);
    let two = run(s2);
    assert!(matches!(&one, SampleImpact::Ran { old: Some(o), new } if o.output == new.output), "{one:?}");
    assert!(matches!(&two, SampleImpact::Ran { old: Some(o), new } if o.output.as_deref() == Some("周会\n\n") && new.output.as_deref() == Some("周会\n")), "{two:?}");
    assert!(two.label().contains("结果与旧版本不同"));
    // No trial permission: the candidate is not loaded.
    let no = Candidate { trial_allowed: false, ..k.clone() };
    assert!(matches!(compare_versions(&exe(), &d.join("scratch"), &p, &w, &no, &tidy(), &tidy_next(), &p.sample(s1).unwrap()), SampleImpact::Pending(_)));
    // The old version revoked: never run; only the candidate's result.
    let rv = Candidate { old_blocked: Some("旧版本已撤回".into()), revoked: (true, false), ..k.clone() };
    assert!(matches!(compare_versions(&exe(), &d.join("scratch"), &p, &w, &rv, &tidy(), &tidy_next(), &p.sample(s1).unwrap()), SampleImpact::Ran { old: None, .. }));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p37_reports_go_stale_and_apply_is_all_or_nothing() {
    let (d, mut p, [a, _, _], [s1, _]) = setup("p37-stale");
    let k = cand(&tidy(), &tidy_next(), vec![]);
    let r = p.impact("inst-tidy", &k).unwrap();
    assert!(p.impact_valid("inst-tidy", &k, &r));
    // Any change voids it: a preset edit, a sample edit, a revocation, a permission change.
    let rev = p.preset(a).unwrap().revision;
    p.preset_rename(a, rev, "纪要").unwrap();
    assert!(!p.impact_valid("inst-tidy", &k, &r));
    let r = p.impact("inst-tidy", &k).unwrap();
    let sr = p.sample(s1).unwrap().revision;
    p.sample_edit(s1, sr, "多行", "  周会  \n行动项\n", "周会\n行动项\n", None).unwrap();
    assert!(!p.impact_valid("inst-tidy", &k, &r));
    let r = p.impact("inst-tidy", &k).unwrap();
    assert!(!p.impact_valid("inst-tidy", &Candidate { revoked: (false, true), ..k.clone() }, &r));
    assert!(!p.impact_valid("inst-tidy", &Candidate { perms_added: vec!["ui".into()], ..k.clone() }, &r));
    assert_eq!(p.impact_apply("inst-tidy", &Candidate { revoked: (false, true), ..k.clone() }, &r, None), Err(ApplyError::Stale));
    // A failure half way leaves every preset as it was.
    let before: Vec<_> = p.presets("inst-tidy").unwrap();
    assert!(matches!(p.impact_apply("inst-tidy", &k, &r, Some(1)), Err(ApplyError::Store(_))));
    assert_eq!(p.presets("inst-tidy").unwrap(), before, "no half migration");
    // Confirmed: the one preset that no longer fits is marked; samples are never rewritten.
    let samples_before = p.samples("inst-tidy").unwrap();
    let marked = p.impact_apply("inst-tidy", &k, &r, None).unwrap();
    assert_eq!(marked.iter().map(|x| x.0).collect::<Vec<_>>(), [a]);
    assert_eq!(p.preset(a).unwrap().state, "check");
    assert_eq!(p.samples("inst-tidy").unwrap(), samples_before);
    // Repair the preset (the user picks "star"), then the report is fresh again.
    let m2 = manifest(&tidy_next());
    let rev = p.preset(a).unwrap().revision;
    p.preset_edit(a, rev, &m2, &common::j(r#"{"bullet":"star","collapseBlank":true,"keepIndent":false,"trimLines":true}"#)).unwrap();
    assert_eq!(p.preset(a).unwrap().state, "ok");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p37_wider_permission_same_output_still_needs_confirmation() {
    let (d, p, _, [s1, s2]) = setup("p37-wider");
    let k = cand(&tidy(), &tidy_wider(), vec![r#"{"op":"ui"}"#.into()]);
    let r = p.impact("inst-tidy", &k).unwrap();
    let w = who();
    for id in [s1, s2] {
        let i = compare_versions(&exe(), &d.join("scratch"), &p, &w, &k, &tidy(), &tidy_wider(), &p.sample(id).unwrap());
        assert!(matches!(&i, SampleImpact::Ran { old: Some(o), new } if o.output == new.output), "{i:?}");
    }
    assert!(r.needs_confirm);
    assert_eq!(r.perms_added, [r#"{"op":"ui"}"#]);
    assert!(r.presets.iter().all(|x| x.2 == PresetImpact::Unaffected));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

/// The offline version page (ui/test/fixtures/impact.json): the report before and after the
/// user runs the samples, the changed sample's diff, and the wider-permission case.
#[test]
fn p37_impact_fixture_is_current() {
    use cs_personal::impact::to_json;
    let (d, p, _, ids) = setup("p37-fx");
    let k = cand(&tidy(), &tidy_next(), vec![]);
    let mut r = p.impact("inst-tidy", &k).unwrap();
    let before = to_json(&r, &k);
    let w = who();
    for (i, id) in ids.iter().enumerate() { r.samples[i].2 = compare_versions(&exe(), &d.join("scratch"), &p, &w, &k, &tidy(), &tidy_next(), &p.sample(*id).unwrap()); }
    let after = to_json(&r, &k);
    let (o, n) = ("周会\n\n", "周会\n");
    let diff = cs_personal::diff::to_json(o, n, &cs_personal::diff::diff(o, n, Default::default(), &Default::default()), 3);
    let kw = cand(&tidy(), &tidy_wider(), vec!["运行中询问（ui）".into()]);
    let mut rw = p.impact("inst-tidy", &kw).unwrap();
    for (i, id) in ids.iter().enumerate() { rw.samples[i].2 = compare_versions(&exe(), &d.join("scratch"), &p, &w, &kw, &tidy(), &tidy_wider(), &p.sample(*id).unwrap()); }
    let fx = Json::obj(vec![("before", before), ("after", after), ("sampleDiff", diff), ("wider", to_json(&rw, &kw))]);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/impact.json");
    let text = encode_jcs(&fx) + "\n";
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "impact.json drifted: rerun with CS_FIXTURES_WRITE=1 after checking");
}
