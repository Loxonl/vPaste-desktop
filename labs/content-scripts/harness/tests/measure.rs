//! P3-05 remeasure (ignored in a normal pass): local.trim across the process boundary,
//! N runs, each a new `cs-executor` child and a new SQLite file. Prints one JSON line per
//! metric. Run in release:
//!   cargo test --release -p cs-harness --test measure -- --ignored --nocapture
//! N from CS_P3_MEASURE_N (default 200).
mod common;
use common::*;
use cs_harness::*;
use std::time::Instant;

fn pct(v: &mut Vec<u128>, p: f64) -> u128 { v.sort(); v[((p * v.len() as f64).ceil() as usize).max(1) - 1] }
fn count(dir: &str) -> usize { std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0) }
fn children() -> usize {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc").unwrap().filter_map(|e| e.ok()).filter(|e| {
        std::fs::read_to_string(e.path().join("stat")).ok().and_then(|s| s.rsplit(')').next().map(|r| r.split_whitespace().nth(1) == Some(me.as_str()))).unwrap_or(false)
    }).count()
}
fn rss_kb(key: &str) -> u64 { std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()).unwrap_or(0) }

#[test]
#[ignore]
fn measure_local_trim_across_processes() {
    let n: usize = std::env::var("CS_P3_MEASURE_N").ok().and_then(|s| s.parse().ok()).unwrap_or(200);
    let k = combo("trim-ok");
    let (fd0, th0, ch0, rss0) = (count("/proc/self/fd"), count("/proc/self/task"), children(), rss_kb("VmRSS:"));
    let (mut total, mut ready, mut reap, mut hs, mut run) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for i in 0..n {
        let dir = fresh(&format!("m{i}"));
        let t = Instant::now();
        let (mut l, _) = live(&dir, &k);
        let o = run_case(&mut l, &k.pkg, &k.case);
        let evs: Vec<(u128, String)> = l.exec.trace.iter().map(|e| (e.at_ms, e.what.clone())).collect();
        drop(l);
        total.push(t.elapsed().as_micros());
        assert_eq!(o.end, "OK");
        let ms = |needle: &str| evs.iter().find(|e| e.1.contains(needle)).map(|e| e.0).unwrap_or_else(|| panic!("{needle}: {evs:?}"));
        ready.push(ms("kind=ready"));
        hs.push(ms("kind=ready") - ms("kind=hello"));
        run.push(ms("kind=result") - ms("kind=start"));
        reap.push(ms("reaped") - ms("kind=finish"));
        let _ = std::fs::remove_dir_all(&dir);
    }
    let (fd1, th1, ch1, rss1) = (count("/proc/self/fd"), count("/proc/self/task"), children(), rss_kb("VmRSS:"));
    println!("{{\"metric\":\"runEndToEndUs\",\"n\":{n},\"p50\":{},\"p95\":{},\"max\":{}}}", pct(&mut total.clone(), 0.5), pct(&mut total.clone(), 0.95), pct(&mut total, 1.0));
    println!("{{\"metric\":\"spawnToReadyMs\",\"n\":{n},\"p50\":{},\"p95\":{},\"max\":{}}}", pct(&mut ready.clone(), 0.5), pct(&mut ready.clone(), 0.95), pct(&mut ready, 1.0));
    println!("{{\"metric\":\"helloToReadyMs\",\"n\":{n},\"p50\":{},\"p95\":{},\"max\":{}}}", pct(&mut hs.clone(), 0.5), pct(&mut hs.clone(), 0.95), pct(&mut hs, 1.0));
    println!("{{\"metric\":\"startToResultMs\",\"n\":{n},\"p50\":{},\"p95\":{},\"max\":{}}}", pct(&mut run.clone(), 0.5), pct(&mut run.clone(), 0.95), pct(&mut run, 1.0));
    println!("{{\"metric\":\"finishToReapedMs\",\"n\":{n},\"p50\":{},\"p95\":{},\"max\":{}}}", pct(&mut reap.clone(), 0.5), pct(&mut reap.clone(), 0.95), pct(&mut reap, 1.0));
    println!("{{\"metric\":\"hostResources\",\"n\":{n},\"fd\":[{fd0},{fd1}],\"threads\":[{th0},{th1}],\"children\":[{ch0},{ch1}],\"vmRssKb\":[{rss0},{rss1}],\"vmHwmKb\":{}}}", rss_kb("VmHWM:"));
    assert_eq!((fd0, th0, ch0), (fd1, th1, ch1), "nothing left behind");
}
