//! P22-04: an unresponsive executor (timed out), a result kept in the result window (and then
//! closed), a send handed over with no receipt, and a lost executor leave no process, file
//! handle, thread or temp directory behind once the host drops the run. Measured in a test
//! binary of its own so other tests' threads and descriptors do not move the counts.
mod common;
use common::*;
use cs_harness::*;
use std::time::{Duration, Instant};

fn count(dir: &str) -> usize { std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0) }
fn fds_into(path: &std::path::Path) -> Vec<String> {
    std::fs::read_dir("/proc/self/fd").unwrap().filter_map(Result::ok)
        .filter_map(|e| std::fs::read_link(e.path()).ok()).filter(|t| t.starts_with(path)).map(|t| t.display().to_string()).collect()
}
fn my_children() -> Vec<u32> {
    let me = std::process::id();
    std::fs::read_dir("/proc").unwrap().filter_map(Result::ok).filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter(|p| std::fs::read_to_string(format!("/proc/{p}/stat")).ok().and_then(|s| s.rsplit(')').next()?.split_whitespace().nth(1)?.parse::<u32>().ok()) == Some(me))
        .collect()
}

/// (combination, what the run must end with, the case tweak)
fn kinds() -> Vec<(&'static str, &'static str, fn(&mut Combo))> {
    vec![
        ("budget-expiry", "TIMEOUT/none", |_| {}),
        ("save-as-cancel", "CANCELLED/panel", |_| {}),
        ("save-as-cancel", "CANCELLED/panel", |k| k.case.close_result = true),
        ("taken-no-receipt", "EFFECT_UNKNOWN/none", |_| {}),
        ("executor-crash", "DISCONNECTED/none", |_| {}),
        ("trim-ok", "OK/copied", |_| {}),
    ]
}

#[test]
fn p22_runs_that_end_badly_release_everything() {
    let run = |i: usize, name: &str, want: &str, tweak: fn(&mut Combo)| -> Option<i64> {
        let dir = fresh(&format!("p22-res-{i}"));
        let mut k = combo(name);
        tweak(&mut k);
        let (mut l, _) = live_fresh(&dir, &k);
        let o = run_case(&mut l, &k.pkg, &k.case);
        assert_eq!(format!("{}/{}", o.end, o.delivery), want, "{name}");
        let pid = l.exec.evidence().get("childPid").and_then(cs_contract::json::Json::as_int);
        drop(l);
        let open = fds_into(&dir);
        assert!(open.is_empty(), "{name}: handles still open into the run directory: {open:?}");
        std::fs::remove_dir_all(&dir).unwrap();
        pid
    };
    // Warm up once (lazy statics, design samples), then measure.
    for (n, w, t) in kinds() { run(0, n, w, t); }
    let (fd0, th0) = (count("/proc/self/fd"), count("/proc/self/task"));
    let t0 = Instant::now();
    let mut pids = std::collections::BTreeSet::new();
    let mut n = 0;
    for round in 0..3 {
        for (i, (name, want, tweak)) in kinds().into_iter().enumerate() {
            if let Some(p) = run(1 + round * 10 + i, name, want, tweak) { pids.insert(p); }
            n += 1;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while (count("/proc/self/fd") != fd0 || count("/proc/self/task") != th0 || !my_children().is_empty()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let (fd1, th1, kids) = (count("/proc/self/fd"), count("/proc/self/task"), my_children());
    let line = format!("runs={n} distinctChildPids={} fdBefore={fd0} fdAfter={fd1} threadsBefore={th0} threadsAfter={th1} leftoverChildren={} ms={}\n",
        pids.len(), kids.len(), t0.elapsed().as_millis());
    if let Ok(d) = std::env::var("CS_P22_OUT") { std::fs::write(std::path::Path::new(&d).join("p22-resources.txt"), &line).unwrap(); }
    assert_eq!(pids.len(), n, "one child per run: {line}");
    assert_eq!((fd1, th1), (fd0, th0), "{line}");
    assert!(kids.is_empty(), "{line}");
}
