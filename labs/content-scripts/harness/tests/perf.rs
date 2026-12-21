//! P12-01 performance entry (ignored in a normal pass). local.trim across the process
//! boundary, split into the phases of the work order, for several input sizes. Each sample
//! is a new `cs-executor` child and a new SQLite file in a fresh temporary folder; sample 0
//! of the first size is the cold start of this test process. Writes one raw row per sample
//! and one summary row per (size, phase) to CS_PERF_OUT (default: the temp folder).
//!   cargo test [--release] -p cs-harness --test perf -- --ignored --nocapture
//! CS_PERF_N samples per size (default 30, capped at 300); CS_PERF_SIZES bytes, comma
//! separated (default 16,4096,262144,1000000; each capped at the 1 MiB input limit).
mod common;
use common::*;
use cs_harness::phases::Timed;
use cs_harness::*;
use std::fmt::Write as _;
use std::time::Instant;

const PHASES: [&str; 13] = ["setup", "spawn", "storeOpen", "prepare", "handshake", "commit", "recheck", "js", "validateDeliver", "finish", "tail", "cleanup", "total"];

fn text(n: usize) -> String {
    let mut s = String::with_capacity(n);
    s.push_str("  ");
    while s.len() + 5 < n { s.push_str("ab c "); }
    while s.len() < n { s.push(' '); }
    s
}

/// The ascending ceil(p*n)-th value, the same rule as cs_harness::timing::quantile.
fn q(v: &[u128], p: u64) -> u128 { let mut s = v.to_vec(); s.sort_unstable(); s[((p as usize * s.len()).div_ceil(100)).max(1) - 1] }
fn mean(v: &[u128]) -> f64 { v.iter().sum::<u128>() as f64 / v.len() as f64 }
fn sd(v: &[u128]) -> f64 { let m = mean(v); (v.iter().map(|x| (*x as f64 - m).powi(2)).sum::<f64>() / (v.len().max(2) - 1) as f64).sqrt() }

/// One sample: the phases in PHASES order, microseconds.
fn sample(i: usize, size: usize) -> [u128; 13] {
    let mut k = combo("trim-ok");
    k.case.input = text(size);
    let t0 = Instant::now();
    let dir = fresh(&format!("perf{size}-{i}"));
    let setup = t0.elapsed().as_micros();
    let child = Child::spawn(&exe(), RUN_ID, BUILD, None);
    let spawn = t0.elapsed().as_micros();
    let mut l = Live::with_exec(child, &dir, &k.case);
    let store_open = t0.elapsed().as_micros();
    let (o, ph) = {
        let mut t = Timed::new(&mut l, t0);
        let b = t0.elapsed().as_micros();
        let o = run_case(&mut t, &k.pkg, &k.case);
        let e = t0.elapsed().as_micros();
        (o, t.phases(b, e).expect("every phase reached"))
    };
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "copied"), "size {size}");
    let before_drop = t0.elapsed().as_micros();
    drop(l);
    let _ = std::fs::remove_dir_all(&dir);
    let total = t0.elapsed().as_micros();
    [setup, spawn - setup, store_open - spawn, ph.prepare, ph.handshake, ph.commit, ph.recheck, ph.js, ph.validate_deliver, ph.finish, ph.tail, total - before_drop, total]
}

#[test]
#[ignore]
fn perf_phases() {
    let mode = if cfg!(debug_assertions) { "debug" } else { "release" };
    let n: usize = std::env::var("CS_PERF_N").ok().and_then(|s| s.parse().ok()).unwrap_or(30).clamp(2, 300);
    let sizes: Vec<usize> = std::env::var("CS_PERF_SIZES").unwrap_or_else(|_| "16,4096,262144,1000000".into())
        .split(',').filter_map(|s| s.trim().parse().ok()).map(|s: usize| s.clamp(8, 1 << 20)).collect();
    // X-P30-1: files only where CS_PERF_OUT asks for them; without it the summary is printed and
    // nothing is left in the shared temporary directory.
    let out = std::env::var("CS_PERF_OUT").ok().map(std::path::PathBuf::from);
    if let Some(o) = &out { std::fs::create_dir_all(o).unwrap(); }
    let mut raw = format!("build\tsize\tsample\tcold\t{}\n", PHASES.join("\t"));
    let mut sum = "build\tsize\tphase\tn\tp50\tp90\tp95\tmax\tmean\tsd\tcv\tcold\n".to_string();
    let mut first = true;
    for &size in &sizes {
        let rows: Vec<[u128; 13]> = (0..n).map(|i| sample(i, size)).collect();
        for (i, r) in rows.iter().enumerate() {
            let cold = first && i == 0;
            writeln!(raw, "{mode}\t{size}\t{i}\t{}\t{}", cold as u8, r.iter().map(|x| x.to_string()).collect::<Vec<_>>().join("\t")).unwrap();
        }
        // The summary leaves the process's very first sample out and reports it on its own.
        let warm: Vec<&[u128; 13]> = rows.iter().enumerate().filter(|(i, _)| !(first && *i == 0)).map(|(_, r)| r).collect();
        for (p, name) in PHASES.iter().enumerate() {
            let v: Vec<u128> = warm.iter().map(|r| r[p]).collect();
            let (m, d) = (mean(&v), sd(&v));
            let cold = if first { rows[0][p].to_string() } else { "-".into() };
            writeln!(sum, "{mode}\t{size}\t{name}\t{}\t{}\t{}\t{}\t{}\t{m:.0}\t{d:.0}\t{:.2}\t{cold}", v.len(), q(&v, 50), q(&v, 90), q(&v, 95), q(&v, 100), if m > 0.0 { d / m } else { 0.0 }).unwrap();
        }
        first = false;
    }
    // Process start on its own: spawn, open the store, handshake at once, with no host work
    // to overlap the child's start (in a run, `prepare` runs while the child starts).
    let v: Vec<u128> = (0..n).map(|i| {
        let k = combo("trim-ok");
        let dir = fresh(&format!("spawn-{i}"));
        let t0 = Instant::now();
        let mut l = Live::with_exec(Child::spawn(&exe(), RUN_ID, BUILD, None), &dir, &k.case);
        l.handshake().expect("ready");
        let us = t0.elapsed().as_micros();
        drop(l);
        let _ = std::fs::remove_dir_all(&dir);
        writeln!(raw, "{mode}\t-\t{i}\t0\t{}", ["-"; 12].join("\t") + "\t" + &us.to_string()).unwrap();
        us
    }).collect();
    let (m, d) = (mean(&v), sd(&v));
    writeln!(sum, "{mode}\t-\tspawnToReady\t{}\t{}\t{}\t{}\t{}\t{m:.0}\t{d:.0}\t{:.2}\t-", v.len(), q(&v, 50), q(&v, 90), q(&v, 95), q(&v, 100), d / m).unwrap();
    if let Some(out) = &out {
        std::fs::write(out.join(format!("perf-raw-{mode}.tsv")), &raw).unwrap();
        std::fs::write(out.join(format!("perf-summary-{mode}.tsv")), &sum).unwrap();
    }
    print!("{sum}");
}

/// The phases account for the run: none is missing and together they cover nearly all of the
/// measured time (the rest is host code between calls). Runs in a normal pass, one sample.
#[test]
fn phases_cover_the_run() {
    let r = sample(0, 16);
    let parts: u128 = r[..12].iter().sum();
    assert!(r[12] > 0 && parts <= r[12], "{r:?}");
    assert!(parts as f64 >= 0.9 * r[12] as f64, "phases cover {:.3} of the run: {r:?}", parts as f64 / r[12] as f64);
    assert!(r[4] > 0 && r[5] > 0 && r[7] > 0 && r[9] > 0, "handshake, commit, js and finish each took time: {r:?}");
}
