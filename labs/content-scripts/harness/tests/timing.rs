//! V4 "timing" recomputed with the 14-experiments rule (ceil(p*n)-th ascending value,
//! readable total = returned + timeout + invalid + missing).
use cs_contract::json::Json;
use cs_fixtures::*;
use cs_harness::timing::*;

fn ints(v: &Json, k: &str) -> Vec<u64> { v.get(k).unwrap().as_arr().unwrap().iter().map(|j| j.as_int().unwrap() as u64).collect() }
fn n(v: &Json, k: &str) -> usize { v.get(k).and_then(Json::as_int).unwrap() as usize }

#[test]
fn v4_timing_is_recomputable() {
    let v = find(&load_vectors(&design_dir()).boundaries, "timing").clone();
    let mut readable = Vec::new();
    for (k, w) in [("returned", Readable::Returned), ("timeout", Readable::Timeout), ("invalid", Readable::Invalid), ("missing", Readable::Missing)] {
        readable.extend(std::iter::repeat(w).take(n(&v, k)));
    }
    let r = report(&ints(&v, "controlMs"), &ints(&v, "candidateMs"), &readable).unwrap();
    assert_eq!(vec![r.control_p95, r.candidate_p95], ints(&v, "p95"));
    assert_eq!(r.delta_ms, v.get("deltaMs").and_then(Json::as_int).unwrap());
    assert_eq!((r.eligible, r.returned, r.timeout, r.invalid, r.missing), (n(&v, "eligible"), n(&v, "returned"), n(&v, "timeout"), n(&v, "invalid"), n(&v, "missing")));
    assert!(r.may_pass());
    // All readable cases missing (or all timed out) never pass on a fast Enter.
    let all_missing = report(&ints(&v, "controlMs"), &ints(&v, "candidateMs"), &[Readable::Missing; 5]).unwrap();
    assert_eq!(all_missing.may_pass(), v.get("passWithAllMissing").and_then(Json::as_bool).unwrap());
    assert!(!report(&[1], &[1], &[Readable::Timeout; 5]).unwrap().may_pass());
    assert!(!report(&[1], &[1], &[Readable::Returned, Readable::Missing]).unwrap().may_pass(), "a missing sample is re-evidenced first");
}

#[test]
fn quantile_is_the_ceil_rank() {
    assert_eq!(quantile(&[5, 1, 3, 2, 4], 95), Some(5));
    assert_eq!(quantile(&(1..=20).collect::<Vec<_>>(), 95), Some(19));
    assert_eq!(quantile(&(1..=100).collect::<Vec<_>>(), 50), Some(50));
    assert_eq!(quantile(&[], 95), None);
}
