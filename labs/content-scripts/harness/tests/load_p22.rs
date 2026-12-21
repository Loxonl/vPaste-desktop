//! P22-05 (ignored in a normal pass): a strictly bounded mixed load in one host process.
//! Cold start (the first run of the process), then CS_P22_LOAD_N runs (default 60, capped at
//! 120) cycling five kinds, then an idle wait, then a check that every child, handle and
//! thread came back. One row per run and one summary block go to CS_P22_OUT (or the temp
//! folder). Each run is a new executor child and a new SQLite file, as in P14's measure.
//!   cargo test --release -p cs-harness --test load_p22 -- --ignored --nocapture
mod common;
use common::*;
use cs_harness::*;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

fn count(dir: &str) -> usize { std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0) }
fn children() -> usize {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc").unwrap().filter_map(|e| e.ok()).filter(|e| {
        std::fs::read_to_string(e.path().join("stat")).ok().and_then(|s| s.rsplit(')').next().map(|r| r.split_whitespace().nth(1) == Some(me.as_str()))).unwrap_or(false)
    }).count()
}
fn kb(key: &str) -> u64 { std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()).unwrap_or(0) }
fn q(v: &[u128], p: usize) -> u128 { let mut s = v.to_vec(); s.sort_unstable(); s[(p * s.len()).div_ceil(100).max(1) - 1] }

const KINDS: [(&str, &str); 5] = [
    ("trim-ok", "OK/copied"),
    ("save-as-cancel", "CANCELLED/panel"),
    ("mail-accepted", "OK/receipt"),
    ("taken-no-receipt", "EFFECT_UNKNOWN/none"),
    ("budget-expiry", "TIMEOUT/none"),
];

fn one(i: usize, name: &str) -> (u128, String) {
    let dir = fresh(&format!("p22-load-{i}"));
    let k = combo(name);
    let t = Instant::now();
    let (mut l, _) = live_fresh(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l);
    let us = t.elapsed().as_micros();
    let _ = std::fs::remove_dir_all(&dir);
    (us, format!("{}/{}", o.end, o.delivery))
}

#[test]
#[ignore]
fn p22_bounded_mixed_load() {
    let n: usize = std::env::var("CS_P22_LOAD_N").ok().and_then(|s| s.parse().ok()).unwrap_or(60).min(120);
    let (fd0, th0, ch0, rss0) = (count("/proc/self/fd"), count("/proc/self/task"), children(), kb("VmRSS:"));
    let (cold, end) = one(0, "trim-ok");
    assert_eq!(end, "OK/copied");
    let mut rows = String::from("i\tkind\tend\tus\n");
    let mut by: Vec<Vec<u128>> = vec![Vec::new(); KINDS.len()];
    let t = Instant::now();
    for i in 0..n {
        let (name, want) = KINDS[i % KINDS.len()];
        let (us, got) = one(1 + i, name);
        assert_eq!(got, want, "{name}");
        by[i % KINDS.len()].push(us);
        writeln!(rows, "{i}\t{name}\t{got}\t{us}").unwrap();
    }
    let batch_ms = t.elapsed().as_millis();
    let busy = (children(), count("/proc/self/fd"), count("/proc/self/task"), kb("VmRSS:"));
    std::thread::sleep(Duration::from_millis(500));
    let (fd1, th1, ch1, rss1) = (count("/proc/self/fd"), count("/proc/self/task"), children(), kb("VmRSS:"));
    let mut sum = String::new();
    writeln!(sum, "n={n} coldUs={cold} batchMs={batch_ms} children={ch0}->{}->{ch1} fd={fd0}->{}->{fd1} threads={th0}->{}->{th1} vmRssKb={rss0}->{}->{rss1} vmHwmKb={}", busy.0, busy.1, busy.2, busy.3, kb("VmHWM:")).unwrap();
    for (j, (name, _)) in KINDS.iter().enumerate() {
        let v = &by[j];
        writeln!(sum, "{name}\tn={}\tp50Us={}\tp95Us={}\tmaxUs={}", v.len(), q(v, 50), q(v, 95), q(v, 100)).unwrap();
    }
    print!("{sum}");
    let out = std::env::var("CS_P22_OUT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    let tag = std::env::var("CS_P22_TAG").unwrap_or_else(|_| "x".into());
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join(format!("p22-load-{tag}.tsv")), rows).unwrap();
    std::fs::write(out.join(format!("p22-load-{tag}.txt")), sum).unwrap();
    assert_eq!((ch1, fd1, th1), (ch0, fd0, th0), "idle reclaim: everything back");
}
