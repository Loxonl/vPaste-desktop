//! R07 (S12): the live path's journal-write fault switch exists only in test builds; in them it
//! still refuses for real (the intent gate test case below sends nothing).
mod common;
use common::*;
use cs_harness::*;

#[test]
fn lab_faults_are_on_and_real_in_test_builds() {
    assert!(cfg!(feature = "lab-faults"));
    let dir = fresh("r07-sentinel");
    let k = combo("mail-accepted");
    let (mut l, _) = live_fresh(&dir, &k);
    l.refuse_writes = vec!["pending"];
    let o = run_case(&mut l, &k.pkg, &k.case);
    assert_eq!((o.end.as_str(), l.adapter_calls()[1]), ("STORE_FAILED", 0));
    drop(l);
    std::fs::remove_dir_all(&dir).unwrap();
}
