//! Work order 60: the comparison itself must notice every kind of change.
use cs_regress::*;
use std::fs;
use std::path::PathBuf;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-regress-test-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}
const RUN: &str = r#"{"case":"x","engine":"quickjs","frames":[{"body":"{\"kind\":\"ready\"}"}],"summary":{"end":"OK","delivery":"receipt","effects":["accepted"],"counts":[1,1,1,1,1,0,0],"files":null},"tape":[]}"#;

fn sample(tag: &str) -> PathBuf {
    let d = dir(tag);
    fs::write(d.join("33-mail-quickjs.json"), RUN).unwrap();
    fs::write(d.join("60-errata-save-disk-failed-after.tsv"), "a\tSTORE_FAILED\tnone\t[\"failed\"]\t[1,0,false]\n").unwrap();
    fs::write(d.join("13-e06-timing.json"), "{\"ms\":1}").unwrap();
    fs::write(d.join("26-large-v8.json"), "{}").unwrap();
    fs::write(d.join("99-other.json"), "{}").unwrap();
    d
}

#[test]
fn states_are_short_and_volatile_or_foreign_files_are_left_out() {
    let d = sample("states");
    let s = snapshot(&d).unwrap();
    assert_eq!(s.keys().cloned().collect::<Vec<_>>(), vec!["33-mail-quickjs.json", "60-errata-save-disk-failed-after.tsv"]);
    assert_eq!(s["33-mail-quickjs.json"].state, r#"end="OK" delivery="receipt" effects=["accepted"] counts=[1,1,1,1,1,0,0] files=null"#);
    assert_eq!(from_tsv(&to_tsv(&s)), s, "the baseline file round-trips");
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn every_change_is_reported_with_what_changed() {
    let d = sample("changes");
    let base = snapshot(&d).unwrap();
    assert!(compare(&base, &base).is_empty());
    // A changed effect is a state change.
    fs::write(d.join("33-mail-quickjs.json"), RUN.replace("accepted", "unknown")).unwrap();
    let diff = compare(&base, &snapshot(&d).unwrap());
    assert!(matches!(&diff[..], [Diff::State { file, now, .. }] if file == "33-mail-quickjs.json" && now.contains("unknown")));
    // A changed frame under the same state is still caught by the digest.
    fs::write(d.join("33-mail-quickjs.json"), RUN.replace("ready", "reaby")).unwrap();
    assert_eq!(compare(&base, &snapshot(&d).unwrap()), vec![Diff::Bytes("33-mail-quickjs.json".into())]);
    fs::write(d.join("33-mail-quickjs.json"), RUN).unwrap();
    // Missing and extra files.
    fs::remove_file(d.join("60-errata-save-disk-failed-after.tsv")).unwrap();
    fs::write(d.join("34-new-v8.json"), RUN).unwrap();
    assert_eq!(compare(&base, &snapshot(&d).unwrap()), vec![Diff::Missing("60-errata-save-disk-failed-after.tsv".into()), Diff::Extra("34-new-v8.json".into())]);
    // Volatile files never count.
    fs::write(d.join("13-e06-timing.json"), "{\"ms\":2}").unwrap();
    assert_eq!(compare(&base, &snapshot(&d).unwrap()).len(), 2);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn every_built_in_mutation_is_caught_when_its_file_exists() {
    let d = sample("mut");
    let base = snapshot(&d).unwrap();
    let mut applied = 0;
    for (name, f) in mutations() {
        let c = dir(&format!("mut-{applied}-{}", name.len()));
        for e in fs::read_dir(&d).unwrap().flatten() { fs::copy(e.path(), c.join(e.file_name())).unwrap(); }
        if f(&c).is_some() { applied += 1; assert!(!compare(&base, &snapshot(&c).unwrap()).is_empty(), "{name}"); }
        fs::remove_dir_all(c).unwrap();
    }
    assert!(applied >= 3, "the sample covers at least the effect, extra-file and errata changes");
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn totals_read_cargo_and_node_output() {
    let log = "test result: ok. 11 passed; 0 failed; 0 ignored\ntest result: FAILED. 3 passed; 2 failed; 0 ignored\n# pass 64\n# fail 1\n";
    assert_eq!(test_totals(log), (78, 3));
}

#[test]
fn totals_read_node_24_spec_summary() {
    // Node 24.11.1 (the version the repository pins) prints this summary even when piped.
    let log = "\u{2714} a test (0.3ms)\n\u{2139} tests 65\n\u{2139} suites 0\n\u{2139} pass 64\n\u{2139} fail 1\n\u{2139} cancelled 0\n";
    assert_eq!(test_totals(log), (64, 1));
}
