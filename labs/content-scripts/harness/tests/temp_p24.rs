//! P24-06: ordinary and temporary (use once, pause on) tasks interleaved in one library and one
//! session. The temporary content must not reach history records, the search index, start
//! markers, the task journal, the recovery card, the session note, diagnostics or any file of
//! the library (WAL included); the ordinary records around it stay whole and readable.
//! The lab has no "recently used" list of its own; the closest durable surfaces are the
//! records table (history), search_index (search) and the journal (recovery), all scanned here.
mod common;
use common::*;
use cs_harness::*;
use cs_store::journal::{reading, Journal, Recovery, RecoveryView};
use std::path::Path;

const TEMP: [&str; 2] = ["P24TEMPMARK一号临时", "P24TEMPMARK二号临时"];
const ORD: [&str; 3] = ["P24ORDMARK甲", "P24ORDMARK乙", "P24ORDMARK丙"];

fn has(b: &[u8], m: &str) -> bool { b.windows(m.len()).any(|w| w == m.as_bytes()) }

fn table_rows(c: &rusqlite::Connection, t: &str) -> Vec<String> {
    let mut st = c.prepare(&format!("SELECT * FROM {t}")).unwrap();
    let n = st.column_count();
    st.query_map([], |r| Ok((0..n).map(|k| match r.get_ref(k).unwrap() {
        rusqlite::types::ValueRef::Blob(b) => String::from_utf8_lossy(b).into_owned(),
        v => format!("{v:?}"),
    }).collect::<Vec<_>>().join("|"))).unwrap().map(Result::unwrap).collect()
}

#[test]
fn p24_temporary_tasks_leave_nothing_between_ordinary_ones() {
    let dir = fresh("p24-temp");
    // Order: ordinary, temporary, ordinary, temporary, ordinary.
    let plan: Vec<(bool, &str)> = vec![(false, ORD[0]), (true, TEMP[0]), (false, ORD[1]), (true, TEMP[1]), (false, ORD[2])];
    let mut found: Vec<String> = vec![];
    let mut rows = vec!["step\tkind\tend\tdelivery\tclipboard".to_string()];
    let scan = |place: &str, text: &str, out: &mut Vec<String>| for m in TEMP { if text.contains(m) { out.push(format!("{m} in {place}")); } };
    for (i, (temp, body)) in plan.iter().enumerate() {
        let mut k = combo("trim-ok");
        k.pkg = trim();
        k.case = Case::new(&format!("p24-temp-{i}"), &format!("  {body}  "));
        if *temp { k.case.source = Source::UseOnce; k.case.paused = true; }
        let (mut l, _) = live_fresh(&dir, &k);
        let o = run_case(&mut l, &k.pkg, &k.case);
        assert_eq!(o.end, "OK", "step {i}: {:?}", o.error);
        if *temp {
            // A temporary result is held in the panel (core::output: Hold::Temporary); the
            // clipboard keeps what it had.
            let shown = o.panel.clone().or_else(|| o.items.first().map(|x| x.text.clone())).unwrap_or_default();
            assert_eq!((o.delivery, shown.as_str(), o.clipboard.text.as_str()), ("panel", *body, "old"), "step {i}");
        } else {
            assert_eq!((o.delivery, o.clipboard.text.as_str()), ("copied", *body), "step {i}");
        }
        rows.push(format!("{i}\t{}\t{}\t{}\t{}", if *temp { "temporary" } else { "ordinary" }, o.end, o.delivery, if *temp { "old (kept)" } else { body }));
        // The session's own surfaces, after every step (the run's own result stages are its
        // content on purpose; everything else is scanned).
        for s in o.stages.iter().filter(|s| s.stage != "deliver") { scan(&format!("step {i} stage {}", s.stage), &encode(&s.to_json()), &mut found); }
        for e in &o.effects { scan(&format!("step {i} effects"), e, &mut found); }
        if let Some(n) = l.session_note() { scan(&format!("step {i} session note"), &n, &mut found); }
        for x in &l.start_log { scan(&format!("step {i} start log"), x, &mut found); }
        for x in &l.journal_errors { scan(&format!("step {i} journal errors"), x, &mut found); }
        for x in l.exec.diagnostics() { scan(&format!("step {i} diagnostics"), &x, &mut found); }
        for t in &l.exec.trace { scan(&format!("step {i} trace"), &t.what, &mut found); }
        // A later ordinary run sees nothing of an earlier temporary one while the library is open.
        let p = dir.join("history.sqlite");
        for f in std::fs::read_dir(&dir).unwrap().flatten() {
            if f.path().is_file() { let b = std::fs::read(f.path()).unwrap(); for m in TEMP { if has(&b, m) { found.push(format!("{m} in file {} (open, step {i})", f.file_name().to_string_lossy())); } } }
        }
        drop(l);
        let _ = p;
    }
    // Durable surfaces after the session.
    let p = dir.join("history.sqlite");
    let c = rusqlite::Connection::open(&p).unwrap();
    for t in ["records", "search_index", "start_markers", "preview_queue", "task_journal", "action_journal"] {
        for r in table_rows(&c, t) { scan(t, &r, &mut found); }
    }
    let j = Journal::open(&p).unwrap();
    for t in j.recover().unwrap() {
        scan("journal", &format!("{t:?}"), &mut found);
        for v in reading(&t) { scan("recovery card", &format!("{} {}", v.kind, v.prompt), &mut found); }
    }
    let mut r = Recovery::new(&p);
    if let RecoveryView::Ready(ts) = r.poll() { for t in ts { scan("start-up recovery", &format!("{t:?}"), &mut found); } }
    for f in std::fs::read_dir(&dir).unwrap().flatten() {
        if f.path().is_file() { let b = std::fs::read(f.path()).unwrap(); for m in TEMP { if has(&b, m) { found.push(format!("{m} in file {}", f.file_name().to_string_lossy())); } } }
    }
    // Control: the same byte scan does see the ordinary content in the library files.
    let all: Vec<u8> = std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.path().is_file()).flat_map(|f| std::fs::read(f.path()).unwrap()).collect();
    for m in ORD { assert!(has(&all, m), "control: byte scan finds ordinary {m}"); }
    // Ordinary records: each original kept as it was copied, and searchable.
    let s = cs_store::Store::open(&p).unwrap();
    let recs = table_rows(&c, "records").join("\n");
    let index = table_rows(&c, "search_index").join("\n");
    for m in ORD {
        assert!(recs.contains(m), "ordinary {m} kept in history");
        assert!(index.contains(m), "ordinary {m} searchable");
    }
    let ids: Vec<i64> = c.prepare("SELECT id FROM records").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    let originals: Vec<String> = ids.iter().filter_map(|id| s.payload(*id)).map(|(_, b, _)| String::from_utf8_lossy(&b).into_owned()).collect();
    for m in ORD { assert!(originals.iter().any(|o| o == &format!("  {m}  ")), "original of {m} intact: {originals:?}"); }
    rows.push(format!("records\t{}\tmarkers\t{}\ttemporary hits {}", s.count("records"), s.count("start_markers"), found.len()));
    let txt = rows.join("\n") + "\n";
    if let Ok(d) = std::env::var("CS_P24_OUT") { std::fs::write(Path::new(&d).join("p24-temporary.tsv"), &txt).unwrap(); }
    assert!(found.is_empty(), "{found:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
