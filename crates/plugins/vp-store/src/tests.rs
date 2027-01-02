use super::*;
use std::fs;
use vp_policy::{Policy, Protection, SourceFacts};

fn fixture(name: &str) -> (std::path::PathBuf, Policy, Intent) {
    let dir = std::env::temp_dir().join(format!("vp-store-{name}-{}", std::process::id()));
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
    (dir, policy, plan)
}

#[test]
fn read_only_full_and_deferred_commit_failure_never_issue_permits() {
    let (dir, policy, plan) = fixture("injection");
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
    cleanup(&dir);
}

fn cleanup(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}

#[test]
fn siblings_share_only_the_confirmed_parent_and_never_authorize_each_other() {
    let (dir, policy, plan) = fixture("children");
    let mut ledger = Ledger::open(&dir, policy.durable().unwrap()).unwrap();
    let epoch = ledger.epoch;
    ledger
        .write(|tx| Ok(reserve_content(tx, epoch, &plan)?.then_some(())))
        .unwrap();
    let insert = |db: &mut Ledger, child, p: &Intent, step| {
        db.write(|tx| pending(tx, epoch, p, child, step))
    };
    let a = insert(&mut ledger, 7, &plan, Step::SystemDns).unwrap();
    assert!(ledger
        .db
        .execute("UPDATE action SET child_no=-1 WHERE action_id=?", [a])
        .is_err());
    assert!(insert(&mut ledger, 7, &plan, Step::SystemDns).is_err());
    assert!(insert(&mut ledger, 7, &plan, Step::ServiceResolve).is_err());
    assert!(insert(
        &mut ledger,
        8,
        &Intent {
            scope_rev: 2,
            ..plan
        },
        Step::SystemDns
    )
    .is_err());
    let b = insert(&mut ledger, 8, &plan, Step::SystemDns).unwrap();
    assert_ne!(a, b);
    assert!(ledger
        .lookup(plan.run_id, Step::SystemDns)
        .unwrap()
        .is_none());
    assert!(ledger.prepare(&plan, Step::SystemDns).is_err());
    assert_eq!(
        ledger.settle(7, a, 0, "pending", Evidence::Resolved),
        Ok(State::Committed)
    );
    assert!(insert(&mut ledger, 8, &plan, Step::Https).is_err());
    assert!(ledger.prepare(&plan, Step::Https).is_err());
    let https = insert(&mut ledger, 7, &plan, Step::Https).unwrap();
    assert!(insert(&mut ledger, 7, &plan, Step::Https).is_err());
    drop(ledger);

    let mut ledger = Ledger::open(&dir, policy.durable().unwrap()).unwrap();
    let row = ledger
        .lookup_child(plan.run_id, 8, Step::SystemDns)
        .unwrap()
        .unwrap();
    assert_eq!((row.id, row.rev, row.state), (b, 1, State::Unknown));
    assert!(ledger
        .settle(7, b, 1, "unknown", Evidence::Resolved)
        .is_err());
    assert!(ledger.reconcile(b, 1, Evidence::Resolved).is_err());
    assert_eq!(
        ledger.settle(8, b, 1, "unknown", Evidence::Rejected),
        Ok(State::Failed)
    );
    assert_eq!(
        ledger
            .lookup_child(plan.run_id, 7, Step::SystemDns)
            .unwrap()
            .unwrap()
            .state,
        State::Committed
    );
    assert_eq!(
        ledger.settle(7, https, 1, "unknown", Evidence::Accepted),
        Ok(State::Committed)
    );
    drop(ledger);
    cleanup(&dir);
}

#[test]
fn legacy_receipts_survive_upgrade_and_unknown_versions_fail_closed() {
    let (dir, policy, plan) = fixture("legacy");
    let open = || Ledger::open(&dir, policy.durable().unwrap());
    let path = dir.join("plugin-actions.sqlite3");
    fs::File::create(dir.join("plugin-actions.lock")).unwrap();
    let db = Connection::open(&path).unwrap();
    let legacy = include_str!("schema.sql")
        .split("CREATE UNIQUE INDEX single_route")
        .next()
        .unwrap()
        .replace("CHECK(child_no >= 0)", "DEFAULT 0 CHECK(child_no=0)");
    db.execute_batch(&legacy).unwrap();
    db.execute_batch("INSERT INTO run VALUES(zeroblob(16),zeroblob(16),zeroblob(32),1,1);
        INSERT INTO intent VALUES(zeroblob(16),zeroblob(16),'content',zeroblob(16),1,1);
        INSERT INTO action(intent_id,step,service_ref,grant_rev,payload_tag,state,row_rev,evidence_code)
        VALUES(zeroblob(16),'system_dns',1,1,zeroblob(32),'committed',1,'resolved'),
              (zeroblob(16),'https',1,1,zeroblob(32),'pending',0,NULL);").unwrap();
    let id: Id = db
        .query_row("SELECT action_id FROM action WHERE step='https'", [], |r| {
            r.get(0)
        })
        .unwrap();
    drop(db);
    // A mislabeled legacy table must not pass as the new schema.
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version=1")
        .unwrap();
    assert!(open().is_err());
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA user_version=0")
        .unwrap();
    for _ in 0..2 {
        let ledger = open().unwrap();
        let preserved = ledger.lookup([0; 16], Step::SystemDns).unwrap().unwrap();
        assert_eq!(preserved.evidence, Some(Evidence::Resolved));
        let row = ledger.lookup([0; 16], Step::Https).unwrap().unwrap();
        assert_eq!((row.id, row.rev, row.state), (id, 1, State::Unknown));
    }
    let mut ledger = open().unwrap();
    ledger
        .prepare(&plan, Step::SystemDns)
        .unwrap()
        .cancel()
        .unwrap();
    let epoch = ledger.epoch;
    ledger
        .write(|tx| pending(tx, epoch, &plan, 9, Step::SystemDns))
        .unwrap();
    ledger.db.execute_batch("PRAGMA user_version=99").unwrap();
    drop(ledger);
    assert!(open().is_err());
    Connection::open(&path)
        .unwrap()
        .query_row("SELECT 1 FROM action WHERE action_id=?", [id], |_| Ok(()))
        .unwrap();
    cleanup(&dir);
}
