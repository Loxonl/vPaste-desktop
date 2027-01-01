use super::*;
use std::fs;
use vp_policy::{Policy, Protection, SourceFacts};

#[test]
fn read_only_full_and_deferred_commit_failure_never_issue_permits() {
    let dir = std::env::temp_dir().join(format!("vp-store-injection-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let policy = Policy::new(
        SourceFacts {
            protection: Protection::Clear,
            paused: false,
            excluded: false,
            temporary: false,
        },
        1,
    );
    let plan = Intent {
        run_id: [1; 16],
        intent_id: [2; 16],
        ui_nonce: [3; 16],
        install_id: [4; 16],
        package_digest: [5; 32],
        payload_tag: [6; 32],
        policy_epoch: 1,
        scope_rev: 1,
        grant_rev: 1,
        service_ref: 1,
        expires_at: 4_000_000_000,
    };
    let mut calls = 0;
    for fault in ["readonly", "full", "commit"] {
        let mut ledger = Ledger::open(&dir, policy.durable().unwrap()).unwrap();
        let db = &mut ledger.db;
        assert_eq!(
            db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "wal"
        );
        assert_eq!(
            db.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        match fault {
            "readonly" => {
                *db = Connection::open_with_flags(
                    dir.join("plugin-actions.sqlite3"),
                    OpenFlags::SQLITE_OPEN_READ_ONLY,
                )
                .unwrap();
                assert!(db.is_readonly(rusqlite::DatabaseName::Main).unwrap());
            }
            "full" => {
                // Real SQLITE_FULL without filling the machine's disk.
                db.execute_batch(
                    "CREATE TABLE pressure(data BLOB);
                    CREATE TEMP TRIGGER fill AFTER INSERT ON action BEGIN
                      INSERT INTO pressure VALUES(zeroblob(1000000)); END;
                    PRAGMA max_page_count=1;",
                )
                .unwrap();
                let err = db
                    .execute("INSERT INTO pressure VALUES(zeroblob(1000000))", [])
                    .unwrap_err();
                assert_eq!(err.sqlite_error_code(), Some(rusqlite::ErrorCode::DiskFull));
            }
            _ => {
                // The pending INSERT succeeds. Only COMMIT sees the deferred violation.
                db.execute_batch(
                    "CREATE TABLE deferred(id INTEGER REFERENCES owner(singleton)
                    DEFERRABLE INITIALLY DEFERRED);
                    CREATE TEMP TRIGGER fail_commit AFTER INSERT ON action BEGIN
                      INSERT INTO deferred VALUES(2); END;",
                )
                .unwrap();
            }
        }
        let failure = ledger
            .prepare(&plan, Step::SystemDns)
            .and_then(|p| {
                p.dispatch(|_, _| {
                    calls += 1;
                    Evidence::Resolved
                })
            })
            .unwrap_err();
        assert_eq!(failure, STORE, "{fault}");
        assert_eq!(calls, 0);
        assert!(ledger
            .lookup(plan.run_id, Step::SystemDns)
            .unwrap()
            .is_none());
        assert!(ledger.prepare(&plan, Step::SystemDns).is_err());
    }
    for entry in fs::read_dir(&dir).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}
