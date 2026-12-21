//! P20-06: the same library on a cold start, after a day of history, and on the first open by
//! a new build ("upgrade"). Each is checked for integrity, leftover transaction and temporary
//! files, duplicated schema objects and recovery that changes nothing a second time.
mod common;
use common::*;
use cs_harness::*;
use std::path::Path;

#[derive(Debug, PartialEq, Eq)]
struct Shape { integrity: String, objects: Vec<(String, String)>, leftovers: Vec<String>, tasks: usize, records: i64, markers: i64 }

fn leftovers(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("history.sqlite-") || n.ends_with("-journal") || n.starts_with("etilqs_")).collect();
    v.sort();
    v
}

fn shape(dir: &Path) -> Shape {
    // Leftovers first, before this check opens anything itself.
    let leftovers = leftovers(dir);
    let p = dir.join("history.sqlite");
    let c = rusqlite::Connection::open_with_flags(&p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let integrity: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
    let mut st = c.prepare("SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name").unwrap();
    let objects: Vec<(String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
    drop(st);
    drop(c);
    let db = read_db(dir, false);
    Shape { integrity, objects, leftovers, tasks: db.tasks.len(), records: db.records, markers: db.markers }
}

fn day(dir: &Path, n: usize) {
    for i in 0..n {
        let name = ["trim-ok", "mail-accepted", "save-as-cancel", "not-taken"][i % 4];
        let k = combo(name);
        let (mut l, _) = live_fresh(dir, &k);
        let _ = run_case(&mut l, &k.pkg, &k.case);
    }
}

#[test]
fn cold_existing_and_upgrade_open_agree() {
    // Cold: the first task on a library that did not exist.
    let cold = fresh("p20-int-cold");
    day(&cold, 1);
    let a = shape(&cold);
    assert_eq!(a.integrity, "ok");
    assert_eq!(a.leftovers, Vec::<String>::new(), "a closed library leaves no -wal/-shm/-journal/temp files");

    // Existing: a day of history, then the library is opened again and again (each open runs
    // the schema statements): nothing is duplicated, nothing grows by opening.
    let ex = fresh("p20-int-existing");
    day(&ex, 12);
    let before = shape(&ex);
    for _ in 0..5 {
        drop(cs_store::Store::open(&ex.join("history.sqlite")).unwrap());
        drop(cs_store::journal::Journal::open(&ex.join("history.sqlite")).unwrap());
    }
    let after = shape(&ex);
    assert_eq!(after, before);
    assert_eq!(after.objects, a.objects, "cold and existing libraries have the same schema objects");

    // Upgrade stand-in: the library a killed host left (a live row, a -wal with an uncommitted
    // transaction from another writer), first opened by this build. P14 → P20 changed no
    // schema statement (diff of both SCHEMA constants is empty), so this is the same open.
    let up = fresh("p20-int-upgrade");
    day(&up, 4);
    {
        // Another process (Python's own SQLite, standing in for the previous build) is killed
        // in the middle of a run: a committed live row with a pending send, then an uncommitted
        // transaction left in the WAL when the parent kills the writer.
        let script = r#"
import sqlite3, sys
c = sqlite3.connect(sys.argv[1], isolation_level=None)
c.execute("INSERT INTO task_journal(run_id, script_id, status, stage) VALUES ('run-old', 'example.mail', 'running', 'js')")
c.execute("INSERT INTO action_journal VALUES ('run-old', 'req-old', 'mail.send', 'pending', 'chk')")
c.execute("BEGIN IMMEDIATE")
c.execute("UPDATE policy SET revision=99")
c.execute("INSERT INTO action_journal VALUES ('run-old', 'req-ghost', 'mail.send', 'pending', 'chk')")
print("transaction open", flush=True)
sys.stdin.readline()
"#;
        use std::io::BufRead;
        use std::process::{Command, Stdio};
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut writer = Command::new(python).arg("-I").arg("-c").arg(script).arg(up.join("history.sqlite"))
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut ready = String::new();
        std::io::BufReader::new(writer.stdout.take().unwrap()).read_line(&mut ready).unwrap();
        writer.kill().unwrap();
        let st = writer.wait().unwrap();
        assert_eq!(ready.trim(), "transaction open");
        #[cfg(unix)]
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&st), Some(9));
        assert!(!st.success(), "the writer was killed");
    }
    let rec1 = task_str_all(&read_db(&up, true));
    let rec2 = task_str_all(&read_db(&up, true));
    assert_eq!(rec1, rec2, "a second recovery changes nothing");
    let s = shape(&up);
    assert_eq!(s.integrity, "ok");
    assert_eq!(s.objects, a.objects);
    assert_eq!(cs_store::Store::open(&up.join("history.sqlite")).unwrap().policy_revision(), 7, "the dead writer's uncommitted change is not visible");
    let old: Vec<_> = rec1.iter().filter(|t| t.contains("Stopped/DISCONNECTED/js")).collect();
    assert_eq!(old, vec!["Stopped/DISCONNECTED/js mail.send:Unknown"], "{rec1:?}");
    assert!(!rec1.iter().any(|t| t.matches("mail.send").count() > 1), "the ghost row of the uncommitted transaction never appears: {rec1:?}");
    for d in [&cold, &ex, &up] { let _ = std::fs::remove_dir_all(d); }
    println!("cold={a:?}\nexisting={after:?}\nupgrade={s:?}");
}

fn task_str_all(db: &Db) -> Vec<String> {
    db.tasks.iter().map(|t| format!("{:?}/{}/{}{}", t.status, t.end_code.as_deref().unwrap_or("-"), t.stage.as_str(),
        t.actions.iter().map(|a| format!(" {}:{:?}", a.kind, a.state)).collect::<String>())).collect()
}
