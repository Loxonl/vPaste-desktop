//! P12-02 bounded mixed sequence, in a test binary of its own so that no other test's threads
//! or descriptors move the counts. Each batch runs success, cancel, timeout, refusal and
//! executor crash, each a new `cs-executor` child and a new library; after every batch it
//! records host memory (VmRSS), open descriptors, threads, leftover children, leftover temp
//! folders and the libraries' size. A second series commits many distinct tasks into one
//! library to show how the library grows per task.
//!   cargo test --release -p cs-harness --test soak -- --ignored --nocapture
//! CS_SOAK_BATCHES (default 8, at most 20), CS_SOAK_REPEAT per kind per batch (default 2, at
//! most 5), CS_SOAK_TASKS for the library series (default 2000, at most 5000), CS_SOAK_OUT.
//! A normal pass runs one small batch (`one_batch_leaves_nothing_behind`).
mod common;
use common::*;
use cs_harness::*;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const KINDS: [(&str, &str); 5] = [("trim-ok", "OK"), ("cancel-in-flight", "CANCELLED"), ("budget-expiry", "TIMEOUT"), ("revoked-before-commit", "REVOKED"), ("executor-crash", "DISCONNECTED")];

fn count(dir: &str) -> usize { std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0) }
fn kb(key: &str) -> u64 { std::fs::read_to_string("/proc/self/status").unwrap().lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse().ok()).unwrap_or(0) }
fn children() -> usize {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc").unwrap().filter_map(Result::ok).filter(|e| {
        std::fs::read_to_string(e.path().join("stat")).ok().and_then(|s| s.rsplit(')').next().map(|r| r.split_whitespace().nth(1) == Some(me.as_str()))).unwrap_or(false)
    }).count()
}
/// Temp folders this process made (fresh() names them cs-p303-<pid>-...).
fn leftovers() -> usize {
    let me = format!("cs-p303-{}-", std::process::id());
    std::fs::read_dir(std::env::temp_dir()).unwrap().filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().starts_with(&me)).count()
}
fn dir_bytes(d: &std::path::Path) -> u64 { std::fs::read_dir(d).map(|r| r.filter_map(Result::ok).filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()).unwrap_or(0) }

/// One run of a kind; returns the library bytes left in its folder just before removal.
fn one(name: &str, want: &str, tag: &str) -> u64 {
    let k = combo(name);
    let dir = fresh(tag);
    let (mut l, lock) = live(&dir, &k);
    let o = run_case(&mut l, &k.pkg, &k.case);
    drop(l); drop(lock);
    assert_eq!(o.end, want, "{name}");
    let names: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(Result::ok).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(!names.iter().any(|n| n.ends_with("-wal") || n.ends_with("-shm") || n.ends_with("-journal")), "{name}: sidecar files left: {names:?}");
    let bytes = dir_bytes(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    bytes
}

#[derive(Debug, Clone, Copy)]
struct Snap { rss: u64, fd: usize, threads: usize, children: usize, temp: usize }
fn settle(fd0: usize, th0: usize) -> Snap {
    // Reader threads end when a child's pipes close; give them the reaping window.
    let deadline = Instant::now() + Duration::from_secs(5);
    while (count("/proc/self/fd") != fd0 || count("/proc/self/task") != th0) && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
    Snap { rss: kb("VmRSS:"), fd: count("/proc/self/fd"), threads: count("/proc/self/task"), children: children(), temp: leftovers() }
}

fn batches(n: usize, repeat: usize, out: &mut String) -> Vec<Snap> {
    // Warm up once (lazy statics, design samples, the allocator), then take the baseline.
    for (k, w) in KINDS { one(k, w, &format!("warm-{k}")); }
    let (fd0, th0) = (count("/proc/self/fd"), count("/proc/self/task"));
    let base = settle(fd0, th0);
    writeln!(out, "batch\truns\tseconds\tvmRssKb\tfd\tthreads\tchildren\ttempDirs\tlibraryBytesMin\tlibraryBytesMax").unwrap();
    writeln!(out, "0\t0\t0\t{}\t{}\t{}\t{}\t{}\t-\t-", base.rss, base.fd, base.threads, base.children, base.temp).unwrap();
    let mut snaps = vec![base];
    for b in 1..=n {
        let t = Instant::now();
        let mut sizes = Vec::new();
        for r in 0..repeat { for (k, w) in KINDS { sizes.push(one(k, w, &format!("b{b}-{r}-{k}"))); } }
        let s = settle(fd0, th0);
        writeln!(out, "{b}\t{}\t{:.1}\t{}\t{}\t{}\t{}\t{}\t{}\t{}", repeat * KINDS.len(), t.elapsed().as_secs_f64(), s.rss, s.fd, s.threads, s.children, s.temp, sizes.iter().min().unwrap(), sizes.iter().max().unwrap()).unwrap();
        assert_eq!((s.fd, s.threads, s.children, s.temp), (base.fd, base.threads, 0, 0), "batch {b} left something behind: {s:?} (base {base:?})");
        snaps.push(s);
    }
    snaps
}

#[test]
fn one_batch_leaves_nothing_behind() {
    let mut out = String::new();
    let s = batches(1, 1, &mut out);
    assert_eq!(s.len(), 2, "{out}");
}

/// Many distinct tasks committed into one library: how many bytes each task adds, and that
/// the growth is per task (the history keeps each original), not per open or per batch.
fn library_series(tasks: usize, out: &mut String) {
    let dir = fresh("library");
    let path = dir.join("history.sqlite");
    let mut store = cs_store::Store::open(&path).unwrap();
    let text = "x".repeat(4096);
    writeln!(out, "tasks\tlibraryBytes\tbytesPerTaskSinceLast\trecords\tmarkers").unwrap();
    let mut last = (0usize, 0u64);
    for i in 1..=tasks {
        // Distinct text per task so nothing is reused; the same 4 KiB size each time.
        let o = cs_store::Original::text(&format!("{i:08}{}", &text[8..]));
        store.commit_start_with(&format!("{i:032x}"), &o, &cs_store::Mode::Save, store.policy_revision(), "editor-A", Some("local.trim")).unwrap();
        if i % (tasks / 10).max(1) == 0 {
            drop(store);
            let bytes = dir_bytes(&dir);
            store = cs_store::Store::open(&path).unwrap();
            writeln!(out, "{i}\t{bytes}\t{}\t{}\t{}", (bytes.saturating_sub(last.1)) / (i - last.0) as u64, store.count("records"), store.count("start_markers")).unwrap();
            last = (i, bytes);
        }
    }
    drop(store);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
#[ignore]
fn soak() {
    let n: usize = std::env::var("CS_SOAK_BATCHES").ok().and_then(|s| s.parse().ok()).unwrap_or(8).clamp(1, 20);
    let repeat: usize = std::env::var("CS_SOAK_REPEAT").ok().and_then(|s| s.parse().ok()).unwrap_or(2).clamp(1, 5);
    let tasks: usize = std::env::var("CS_SOAK_TASKS").ok().and_then(|s| s.parse().ok()).unwrap_or(2000).clamp(10, 5000);
    let out = std::env::var("CS_SOAK_OUT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    std::fs::create_dir_all(&out).unwrap();
    let mut a = String::new();
    let s = batches(n, repeat, &mut a);
    let mut b = String::new();
    library_series(tasks, &mut b);
    std::fs::write(out.join("soak-batches.tsv"), &a).unwrap();
    std::fs::write(out.join("soak-library.tsv"), &b).unwrap();
    print!("{a}\n{b}");
    // Growth check on memory: from the first batch to the last, after the warm-up.
    let (first, last) = (s[1].rss, s[s.len() - 1].rss);
    println!("vmRssKb first batch {first}, last batch {last}, change {}", last as i64 - first as i64);
}
