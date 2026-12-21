//! P21-01..04: what the history library costs, measured on synthetic samples in throwaway
//! files. Measurement only (#[ignore]); the quick test keeps the accounting honest. Rows go
//! to $CS_P21_OUT/p21-*.tsv. Nothing here changes the formal schema: the variants of P21-04
//! are built with raw SQL in their own files.
use cs_store::journal::{ActState, Journal};
use cs_store::{Mode, Original, Store};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cs-p21-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    cs_fixtures::remove_at_end(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn out(file: &str, header: &str, row: String) {
    if let Some(d) = std::env::var_os("CS_P21_OUT") {
        use std::io::Write;
        let p = Path::new(&d).join(file);
        let new = !p.exists();
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).unwrap();
        if new { writeln!(f, "{header}").unwrap(); }
        writeln!(f, "{row}").unwrap();
    }
    println!("{row}");
}

/// Synthetic samples (no real content): short Chinese, short English, long text, a 50-line
/// list, and the same text again and again.
fn sample(kind: &str, i: usize, len: usize) -> String {
    match kind {
        "zh-short" => format!("第{i}条：周报已整理，请在周五前查收并回复意见"),
        "en-short" => format!("item {i}: weekly notes are ready, please review by Friday"),
        "long" => { let head = format!("doc {i} "); let mut s = head.clone(); while s.len() < len { s.push_str("lorem ipsum 合成正文 "); } s.truncate(s.char_indices().take_while(|(b, _)| *b < len).last().map(|(b, c)| b + c.len_utf8()).unwrap_or(0)); s }
        "multi" => (0..50).map(|k| format!("{i}-{k} 待办事项 item")).collect::<Vec<_>>().join("\n"),
        "dup" => "同一段合成正文 same synthetic text".to_string(),
        _ => unreachable!(),
    }
}

fn file_bytes(p: &Path) -> u64 {
    let c = Connection::open(p).unwrap();
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    drop(c);
    std::fs::metadata(p).unwrap().len()
}
/// Bytes per table and index (dbstat when the bundled SQLite has it; else the file total).
fn per_table(p: &Path) -> String {
    let c = Connection::open(p).unwrap();
    let r: Result<Vec<(String, i64)>, _> = c.prepare("SELECT name, SUM(pgsize) FROM dbstat GROUP BY name ORDER BY name")
        .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect());
    match r { Ok(v) => v.iter().map(|(n, b)| format!("{n}={b}")).collect::<Vec<_>>().join(","), Err(_) => "dbstat-unavailable".into() }
}
fn median(mut v: Vec<u128>) -> u128 { v.sort(); v[v.len() / 2] }

/// Fills a fresh library through the formal store API. `script`: the run path (start commit
/// with marker + task journal row + one action row) instead of the listener path.
fn fill(p: &Path, kind: &str, n: usize, len: usize, script: bool) -> (u64, Vec<u128>, u64) {
    let mut s = Store::open(p).unwrap();
    let j = Journal::open(p).unwrap();
    let mut logical = 0u64;
    let mut each = Vec::with_capacity(n);
    let wal = p.with_extension("sqlite-wal");
    let mut wal_peak = 0u64;
    for i in 0..n {
        let o = Original::text(&sample(kind, i, len));
        logical += o.bytes.len() as u64;
        let t0 = Instant::now();
        if script {
            let run = format!("run-{i:06}");
            s.commit_start_with(&run, &o, &Mode::Save, 7, "editor-A", Some("local.trim")).unwrap();
            j.action(&run, "r1", "mail.send", ActState::Prepared, "chk").unwrap();
        } else {
            s.ordinary_copy(&o, "listener").unwrap();
        }
        each.push(t0.elapsed().as_micros());
        wal_peak = wal_peak.max(std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0));
    }
    (logical, each, wal_peak)
}

#[test]
#[ignore]
fn p21_capacity_by_sample() {
    let h = "path\tsample\tn\tlogicalBytes\tfileBytes\tbytesPerItem\tratio\tinsertMedianUs\tinsertP95Us\twalPeakBytes\ttables";
    for script in [false, true] {
        for (kind, n, len) in [("zh-short", 2000, 0), ("en-short", 2000, 0), ("long", 300, 4096), ("long", 100, 16384), ("multi", 500, 0), ("dup", 500, 0)] {
            let d = dir(&format!("cap-{kind}-{len}-{script}"));
            let p = d.join("history.sqlite");
            let base = { drop(Store::open(&p).unwrap()); drop(Journal::open(&p).unwrap()); file_bytes(&p) };
            let (logical, each, wal_peak) = fill(&p, kind, n, len, script);
            let fb = file_bytes(&p);
            let mut sorted = each.clone(); sorted.sort();
            let p95 = sorted[(sorted.len() * 95) / 100];
            out("p21-capacity.tsv", h, format!("{}\t{kind}{}\t{n}\t{logical}\t{fb}\t{:.0}\t{:.2}\t{}\t{p95}\t{wal_peak}\t{}",
                if script { "script" } else { "listener" }, if len > 0 { format!("-{len}") } else { String::new() }, (fb - base) as f64 / n as f64,
                fb as f64 / logical.max(1) as f64, median(each), per_table(&p)));
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// P21-02: the 4 KiB increment of P12-02 (≈9.4 KB) against length and batch size.
#[test]
#[ignore]
fn p21_increment_by_length_and_batch() {
    let h = "len\tbatch\tn\tbytesPerItem\tlogicalTwoCopies\tpageOverhead";
    for len in [1024usize, 4096, 16384] {
        for batch in [1usize, 50] {
            let d = dir(&format!("inc-{len}-{batch}"));
            let p = d.join("history.sqlite");
            let s = Store::open(&p).unwrap();
            drop(Journal::open(&p).unwrap());
            let base = file_bytes(&p);
            let n = 200;
            let c = Connection::open(&p).unwrap();
            for b in 0..(n / batch) {
                if batch > 1 { c.execute_batch("BEGIN").unwrap(); }
                for k in 0..batch {
                    let o = Original::text(&sample("long", b * batch + k, len));
                    // The listener path's two inserts, on one connection so that a batch is one transaction.
                    c.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES ('text','text/plain',?1,'x','listener','l',?2,1,0)", rusqlite::params![o.bytes, (b * batch + k) as i64]).unwrap();
                    let id = c.last_insert_rowid();
                    c.execute("INSERT INTO search_index(record_id, body) VALUES (?1, ?2)", rusqlite::params![id, o.bytes]).unwrap();
                }
                if batch > 1 { c.execute_batch("COMMIT").unwrap(); }
            }
            drop(c); drop(s);
            let per = (file_bytes(&p) - base) as f64 / n as f64;
            let two = 2.0 * len as f64;
            out("p21-increment.tsv", h, format!("{len}\t{batch}\t{n}\t{per:.0}\t{two:.0}\t{:.0}", per - two));
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// P21-03: insert, prefix and substring lookups, paging, delete and reopen at growing sizes
/// (lab stand-in queries: the formal host's search behaviour is not known here).
#[test]
#[ignore]
fn p21_query_times() {
    let h = "records\tinsertUs\tprefixUs\tsubstringUs\tpageUs\tdedupeLookupUs\tdeleteUs\treopenUs\tfileBytes";
    for n in [1000usize, 5000, 20000] {
        let d = dir(&format!("q-{n}"));
        let p = d.join("history.sqlite");
        let (_, each, _) = fill(&p, "zh-short", n, 0, false);
        let c = Connection::open(&p).unwrap();
        let time = |f: &mut dyn FnMut()| -> u128 { let mut v = Vec::new(); for _ in 0..15 { let t = Instant::now(); f(); v.push(t.elapsed().as_micros()); } median(v) };
        let prefix = time(&mut || { let _: i64 = c.query_row("SELECT COUNT(*) FROM search_index WHERE CAST(body AS TEXT) LIKE '第123%'", [], |r| r.get(0)).unwrap(); });
        let sub = time(&mut || { let _: i64 = c.query_row("SELECT COUNT(*) FROM search_index WHERE instr(CAST(body AS TEXT), '4567条') > 0", [], |r| r.get(0)).unwrap(); });
        let page = time(&mut || { let mut st = c.prepare_cached("SELECT id FROM records ORDER BY seq DESC LIMIT 50 OFFSET 500").unwrap(); let _: Vec<i64> = st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect(); });
        let probe = cs_contract::sha256_hex(sample("zh-short", n / 2, 0).as_bytes());
        let dedupe = time(&mut || { let _: i64 = c.query_row("SELECT COUNT(*) FROM records WHERE kind='text' AND sha=?1", [&probe], |r| r.get(0)).unwrap(); });
        let mut next = 1i64;
        let del = time(&mut || { c.execute("DELETE FROM search_index WHERE record_id=?1", [next]).unwrap(); c.execute("DELETE FROM records WHERE id=?1", [next]).unwrap(); next += 1; });
        drop(c);
        let reopen = time(&mut || { drop(Store::open(&p).unwrap()); });
        out("p21-queries.tsv", h, format!("{n}\t{}\t{prefix}\t{sub}\t{page}\t{dedupe}\t{del}\t{reopen}\t{}", median(each), file_bytes(&p)));
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// P21-04: one reduction tried in throwaway files only. Variant B keeps the search rows but
/// not a second copy of the body (search reads the record's payload by join); variant C adds
/// an index on records(kind, sha) for the duplicate lookup of the start commit. Results and
/// their order must equal the current layout's.
#[test]
#[ignore]
fn p21_reduction_experiment() {
    let h = "variant\trecords\tfileBytes\tprefixUs\tsubstringUs\tdedupeLookupUs\tsameResultsAndOrder";
    let n = 5000usize;
    let mut baseline: Option<(Vec<i64>, Vec<i64>)> = None;
    for v in ["A-current", "B-no-second-body", "C-B+sha-index"] {
        let d = dir(&format!("red-{v}"));
        let p = d.join("lib.sqlite");
        let c = Connection::open(&p).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
        c.execute_batch("CREATE TABLE records(id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, format TEXT NOT NULL, payload BLOB NOT NULL, sha TEXT NOT NULL,
            origin TEXT NOT NULL, source TEXT NOT NULL, seq INTEGER NOT NULL, revision INTEGER NOT NULL, no_auto_egress INTEGER NOT NULL);").unwrap();
        if v == "A-current" { c.execute_batch("CREATE TABLE search_index(record_id INTEGER NOT NULL, body BLOB NOT NULL);").unwrap(); }
        else { c.execute_batch("CREATE TABLE search_index(record_id INTEGER NOT NULL);").unwrap(); }
        if v == "C-B+sha-index" { c.execute_batch("CREATE INDEX records_kind_sha ON records(kind, sha);").unwrap(); }
        c.execute_batch("BEGIN").unwrap();
        for i in 0..n {
            let b = sample(if i % 3 == 0 { "en-short" } else { "zh-short" }, i, 0).into_bytes();
            c.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES ('text','text/plain',?1,?2,'listener','l',?3,1,0)",
                rusqlite::params![b, cs_contract::sha256_hex(&b), i as i64]).unwrap();
            let id = c.last_insert_rowid();
            if v == "A-current" { c.execute("INSERT INTO search_index(record_id, body) VALUES (?1, ?2)", rusqlite::params![id, b]).unwrap(); }
            else { c.execute("INSERT INTO search_index(record_id) VALUES (?1)", [id]).unwrap(); }
        }
        c.execute_batch("COMMIT").unwrap();
        let (q_prefix, q_sub) = if v == "A-current" {
            ("SELECT record_id FROM search_index WHERE CAST(body AS TEXT) LIKE '第12%' ORDER BY record_id DESC", "SELECT record_id FROM search_index WHERE instr(CAST(body AS TEXT), 'item 4') > 0 ORDER BY record_id DESC")
        } else {
            ("SELECT s.record_id FROM search_index s JOIN records r ON r.id=s.record_id WHERE CAST(r.payload AS TEXT) LIKE '第12%' ORDER BY s.record_id DESC",
             "SELECT s.record_id FROM search_index s JOIN records r ON r.id=s.record_id WHERE instr(CAST(r.payload AS TEXT), 'item 4') > 0 ORDER BY s.record_id DESC")
        };
        let ids = |q: &str| -> Vec<i64> { let mut st = c.prepare(q).unwrap(); st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect() };
        let got = (ids(q_prefix), ids(q_sub));
        let same = match &baseline { None => { baseline = Some(got.clone()); true } Some(b) => *b == got };
        let time = |q: &str, arg: Option<&str>| -> u128 { let mut t = Vec::new(); for _ in 0..15 { let s = Instant::now(); let mut st = c.prepare_cached(q).unwrap(); let _: Vec<i64> = match arg { Some(a) => st.query_map([a], |r| r.get(0)).unwrap().map(Result::unwrap).collect(), None => st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect() }; t.push(s.elapsed().as_micros()); } median(t) };
        let probe = cs_contract::sha256_hex(sample("zh-short", n / 2 + 1, 0).as_bytes());
        let dedupe = time("SELECT id FROM records WHERE kind='text' AND sha=?1", Some(&probe));
        let (pt, st) = (time(q_prefix, None), time(q_sub, None));
        drop(c);
        out("p21-reduction.tsv", h, format!("{v}\t{n}\t{}\t{pt}\t{st}\t{dedupe}\t{same}", file_bytes(&p)));
        assert!(same, "{v}: search results or order differ from the current layout");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// Quick check in the default pass: the listener path keeps two copies of the body.
#[test]
fn p21_two_copies_accounting() {
    let d = dir("two");
    let p = d.join("history.sqlite");
    let s = Store::open(&p).unwrap();
    let o = Original::text(&sample("long", 1, 4096));
    let id = s.ordinary_copy(&o, "listener").unwrap();
    let c = Connection::open(&p).unwrap();
    let (a, b): (i64, i64) = c.query_row("SELECT (SELECT length(payload) FROM records WHERE id=?1), (SELECT length(body) FROM search_index WHERE record_id=?1)", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((a, b), (o.bytes.len() as i64, o.bytes.len() as i64));
}
