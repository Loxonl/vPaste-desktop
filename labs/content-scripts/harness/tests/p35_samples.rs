//! P35 (研究 04): "我的样例" with the real QuickJS-NG child, isolated runs and checkpoint A.
mod common;
use common::*;
use cs_contract::json::Json;
use cs_harness::samples::*;
use cs_personal::samples::{testable, DiffKind, SampleError, Verdict};
use cs_personal::{Experiments, InstallRef, Personal};

fn dedupe() -> String { std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/text/packages/example.dedupe.vps")).unwrap() }
/// The bug of checkpoint A: lines are compared without case, so "Apple" and "apple" collapse.
fn dedupe_buggy() -> String { dedupe().replace("if (seen[\"k\" + key]) continue;\n    seen[\"k\" + key] = true;", "if (seen[\"k\" + key.toLowerCase()]) continue;\n    seen[\"k\" + key.toLowerCase()] = true;") }
fn manifest(pkg: &str) -> Json { cs_contract::package::import_text(pkg, &cs_checks::Es2022Strict).unwrap().manifest }
fn who() -> InstallRef { InstallRef { install: "inst-dedupe".into(), script_id: "example.dedupe".into(), origin: "local".into(), version: "1.0.0".into(), digest: "d1".into() } }

/// Every table of the user's library except the personal ones, as text: history, deliveries
/// and grants all live there.
fn fingerprint(path: &std::path::Path) -> String {
    let c = rusqlite::Connection::open(path).unwrap();
    let mut names: Vec<String> = c.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'pl_%' AND name NOT LIKE 'sqlite_%' ORDER BY name").unwrap()
        .query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    names.sort();
    let mut out = String::new();
    for n in names {
        let mut st = c.prepare(&format!("SELECT * FROM \"{n}\"")).unwrap();
        let cols = st.column_count();
        let rows: Vec<String> = st.query_map([], |r| Ok((0..cols).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|"))).unwrap().map(Result::unwrap).collect();
        out += &format!("{n}:{}\n", rows.join(";"));
    }
    out
}

const CASES: [(&str, &str, &str); 3] = [
    ("保序", "b\na\nb\nc\na\n", "b\na\nc\n"),
    ("大小写", "Apple\napple\nAPPLE\napple\n", "Apple\napple\nAPPLE\n"),
    ("空行", "a\n\nb\n\na\n", "a\n\nb\n\n"),
];

#[test]
fn p35_crud_stays_with_the_install_and_survives_restart() {
    let d = fresh("p35-crud");
    let lib = d.join("history.sqlite");
    let mut p = Personal::open(&lib, Experiments::all()).unwrap();
    let w = who();
    let a = p.sample_create(&w, None, "保序", CASES[0].1, CASES[0].2).unwrap();
    assert_eq!(p.sample_create(&w, None, "保序", "x", "x"), Err(SampleError::DuplicateName));
    assert_eq!(p.sample_create(&w, None, "  ", "x", "x"), Err(SampleError::EmptyName));
    let b = p.sample_copy(a, "保序（副本）", &w).unwrap();
    let r = p.sample(b).unwrap().revision;
    p.sample_edit(b, r, "保序 2", "x\nx\n", "x\n", None).unwrap();
    assert_eq!(p.sample_edit(b, r, "另一个", "x", "x", None), Err(SampleError::Stale), "second window read the old revision");
    p.sample_delete(b).unwrap();
    // Another install with the same script id sees none of them (no takeover by id or name).
    assert!(p.samples("inst-other").unwrap().is_empty());
    drop(p);
    let p = Personal::open(&lib, Experiments::all()).unwrap();
    assert_eq!(p.samples("inst-dedupe").unwrap().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["保序"]);
    let off = Personal::open(&lib, Experiments::none()).unwrap();
    let mut off = off;
    assert_eq!(off.sample_create(&w, None, "x", "x", "x"), Err(SampleError::Off));
    drop((p, off));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p35_only_isolated_local_text_scripts_are_testable() {
    assert_eq!(testable(&manifest(&dedupe())), Ok(()));
    assert!(testable(&manifest(&mail())).unwrap_err().contains("发送邮件"));
    let m = |perms: &str, input: &str, settings: &str, output: &str| cs_contract::json::parse(&format!(
        r#"{{"id":"x","input":[{input}],"output":"{output}","tier":"normal","permissions":[{perms}],"dependencies":[],"settings":[{settings}]}}"#), &cs_contract::json::ParseOptions::WIRE).unwrap();
    assert!(testable(&m(r#"{"service":"strange.power"}"#, r#""text""#, "", "copyText")).is_err());
    assert!(testable(&m(r#""strange.power""#, r#""text""#, "", "copyText")).unwrap_err().contains("未知能力"));
    assert!(testable(&m("", r#""files""#, "", "saveFile")).unwrap_err().contains("文字"));
    assert!(testable(&m("", r#""text""#, r#"{"key":"k","label":"令牌","type":"secret","required":true}"#, "copyText")).unwrap_err().contains("凭据"));
    assert!(testable(&m("", r#""text""#, "", "mailReceipt")).is_err());
}

#[test]
fn p35_checkpoint_a_buggy_runs_but_fails_then_the_revision_passes() {
    let d = fresh("p35-a");
    let scratch = d.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let lib = d.join("history.sqlite");
    let mut p = Personal::open(&lib, Experiments::all()).unwrap();
    let w = who();
    let ids: Vec<i64> = CASES.iter().map(|(n, i, e)| p.sample_create(&w, None, n, i, e).unwrap()).collect();
    let before = fingerprint(&lib);
    let check = |p: &Personal, pkg: &str| ids.iter().map(|id| check_sample(&exe(), &scratch, p, pkg, &w, &p.sample(*id).unwrap(), 5_000)).collect::<Vec<_>>();

    let bad = check(&p, &dedupe_buggy());
    let labels: Vec<&str> = bad.iter().map(|(v, _)| v.label()).collect();
    assert_eq!(labels, ["通过", "输出不同", "通过"], "the buggy script runs, and only the case sample fails");
    assert!(matches!(bad[1].0, Verdict::Differs { line: 2, column: 1, kind: DiffKind::Missing, .. }), "{:?}", bad[1].0);
    assert_eq!(bad[1].1.as_ref().unwrap().output, "Apple\n");

    // The user fixes the script (same install, new code); the same samples now all pass.
    let good = check(&p, &dedupe());
    assert!(good.iter().all(|(v, _)| *v == Verdict::Pass), "{good:?}");

    // Restart: the samples are still there and still pass.
    drop(p);
    let p = Personal::open(&lib, Experiments::all()).unwrap();
    assert_eq!(p.samples(&w.install).unwrap().len(), 3);
    assert!(check(&p, &dedupe()).iter().all(|(v, _)| *v == Verdict::Pass));
    // History, deliveries and grants: unchanged; no scratch run directory left behind.
    assert_eq!(fingerprint(&lib), before);
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p35_failure_kinds_and_accepting_a_viewed_result() {
    let d = fresh("p35-kinds");
    let scratch = d.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let w = who();
    let id = p.sample_create(&w, None, "大小写", CASES[1].1, "Apple\n").unwrap();
    // Execution error.
    let thrower = dedupe().replace("const text = ctx.input.text;", "const text = ctx.input.text; throw new Error(\"boom\");");
    assert_eq!(check_sample(&exe(), &scratch, &p, &thrower, &w, &p.sample(id).unwrap(), 5_000).0, Verdict::Failed("SCRIPT_ERROR".into()));
    // Timeout.
    assert_eq!(check_sample(&exe(), &scratch, &p, &looping(), &w, &p.sample(id).unwrap(), 300).0, Verdict::Timeout);
    // Configuration no longer fits: a preset saved against the old settings.
    let m = manifest(&dedupe());
    let pre = p.preset_create(&w, &m, "忽略空白", &common::j(r#"{"ignoreEdgeSpace":true}"#)).unwrap();
    let with = p.sample_create(&w, Some(pre), "带常用动作", "a\n a\n", "a\n").unwrap();
    assert_eq!(check_sample(&exe(), &scratch, &p, &dedupe(), &w, &p.sample(with).unwrap(), 5_000).0, Verdict::Pass, "preset applied");
    let changed = dedupe().replace("比较时忽略行首行尾空白", "比较时忽略首尾空白");
    assert!(matches!(check_sample(&exe(), &scratch, &p, &changed, &w, &p.sample(with).unwrap(), 5_000).0, Verdict::Incompatible(_)));
    // Not testable.
    assert!(matches!(check_sample(&exe(), &scratch, &p, &mail(), &w, &p.sample(id).unwrap(), 5_000).0, Verdict::Untestable(_)));
    // Accept only what was viewed, for the revision viewed.
    let (v, seen) = check_sample(&exe(), &scratch, &p, &dedupe(), &w, &p.sample(id).unwrap(), 5_000);
    assert_eq!(v.label(), "输出不同");
    let seen = seen.unwrap();
    let r = p.sample(id).unwrap().revision;
    p.sample_edit(id, r, "大小写", CASES[1].1, "Apple\n", None).unwrap();
    assert_eq!(p.sample_accept(&seen), Err(SampleError::Stale), "the sample changed after the result was viewed");
    let (_, seen) = check_sample(&exe(), &scratch, &p, &dedupe(), &w, &p.sample(id).unwrap(), 5_000);
    p.sample_accept(&seen.unwrap()).unwrap();
    assert_eq!(p.sample(id).unwrap().expected, "Apple\napple\nAPPLE\n");
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

/// The offline demo of "我的样例" (ui/test/fixtures/samples.json): the three samples and the
/// host's real verdicts for the buggy and the revised script. Written with CS_FIXTURES_WRITE=1,
/// otherwise checked.
#[test]
fn p35_samples_fixture_is_current() {
    use cs_contract::json::encode_jcs;
    use cs_personal::samples::{fix_hint, to_json, verdict_json};
    let d = fresh("p35-fx");
    let scratch = d.join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let w = who();
    let ids: Vec<i64> = CASES.iter().map(|(n, i, e)| p.sample_create(&w, None, n, i, e).unwrap()).collect();
    let samples: Vec<_> = ids.iter().map(|id| p.sample(*id).unwrap()).collect();
    let runs = |pkg: &str| {
        let r: Vec<_> = samples.iter().map(|s| check_sample(&exe(), &scratch, &p, pkg, &w, s, 5_000)).collect();
        let hint = |inc| fix_hint("按行去重", &samples.iter().zip(&r).map(|(s, (v, _))| (s, v)).collect::<Vec<_>>(), inc);
        Json::obj(vec![
            ("results", Json::Obj(samples.iter().zip(&r).map(|(s, (v, seen))| (s.id.to_string(), Json::obj(vec![
                ("verdict", verdict_json(v)), ("output", seen.as_ref().map(|x| Json::str(&x.output)).unwrap_or(Json::Null)), ("revision", Json::Int(s.revision))]))).collect())),
            ("hint", Json::str(hint(false))), ("hintWithSamples", Json::str(hint(true))),
        ])
    };
    let fx = Json::obj(vec![
        ("script", Json::obj(vec![("install", Json::str(&w.install)), ("name", Json::str("按行去重")), ("source", Json::str("本机创建"))])),
        ("samples", Json::Arr(samples.iter().map(to_json).collect())),
        ("buggy", runs(&dedupe_buggy())), ("fixed", runs(&dedupe())),
        ("untestable", Json::str(testable(&manifest(&mail())).unwrap_err())),
    ]);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/samples.json");
    let text = encode_jcs(&fx) + "\n";
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "samples.json drifted: rerun with CS_FIXTURES_WRITE=1 after checking");
}
