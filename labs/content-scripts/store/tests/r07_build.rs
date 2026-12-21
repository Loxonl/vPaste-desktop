//! R07 (S11): the lab fault points exist only in test builds. This sentinel fails if a test
//! build ever loses the feature (the fault suites would then not compile, or would test the
//! ordinary path by mistake). The ordinary build is checked by round2/tools/r07-check.sh.
#[test]
fn lab_faults_are_on_in_test_builds() {
    assert!(cfg!(feature = "lab-faults"), "test build without lab-faults: fault suites would not be real");
    let p = std::env::temp_dir().join(format!("cs-r07-{}.sqlite", std::process::id()));
    let s = cs_store::Store::open(&p).unwrap();
    s.inject_pragma("query_only=1").unwrap();
    assert!(s.conn.execute("UPDATE policy SET revision = revision", []).is_err(), "the injected fault really applies");
    drop(s);
    for ext in ["", "-wal", "-shm"] { let _ = std::fs::remove_file(format!("{}{ext}", p.display())); }
}
