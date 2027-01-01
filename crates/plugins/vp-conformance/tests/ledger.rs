use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use vp_contract::{AccessMode, Effect, Fault, FaultCode};
use vp_policy::{Policy, Protection, SourceFacts};
use vp_store::{Evidence, Intent, Ledger, State, Step};

const CLEAR: SourceFacts = SourceFacts {
    protection: Protection::Clear,
    paused: false,
    excluded: false,
    temporary: false,
};
const PLAN: Intent = Intent {
    run_id: [1; 16],
    intent_id: [2; 16],
    ui_nonce: [3; 16],
    install_id: [4; 16],
    package_digest: [5; 32],
    payload_tag: [6; 32],
    policy_epoch: 7,
    scope_rev: 8,
    grant_rev: 9,
    service_ref: 10,
    expires_at: 4_000_000_000,
};

struct Profile(PathBuf);
impl Profile {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "vp-ledger-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn db(&self) -> Connection {
        Connection::open(self.0.join("plugin-actions.sqlite3")).unwrap()
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        for entry in fs::read_dir(&self.0).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

fn open(dir: &Path) -> Result<Ledger, Fault> {
    Ledger::open(dir, Policy::new(CLEAR, 7).durable()?)
}

#[test]
fn privacy_denies_before_open_or_dispatch() {
    let profile = Profile::new();
    let mut calls = 0;
    let mut send = |facts| {
        let policy = Policy::new(facts, 7);
        let mut ledger = Ledger::open(&profile.0, policy.durable()?)?;
        ledger.prepare(&PLAN, Step::SystemDns)?.dispatch(|_, _| {
            calls += 1;
            Evidence::Resolved
        })
    };
    for protection in [
        Protection::Password,
        Protection::Protected,
        Protection::Unknown,
    ] {
        let facts = SourceFacts {
            protection,
            paused: true,
            ..CLEAR
        };
        assert_eq!(facts.mode(), AccessMode::Denied);
        assert_eq!(send(facts).unwrap_err().code, FaultCode::Denied);
    }
    for facts in [
        SourceFacts {
            paused: true,
            ..CLEAR
        },
        SourceFacts {
            excluded: true,
            ..CLEAR
        },
        SourceFacts {
            temporary: true,
            ..CLEAR
        },
    ] {
        assert_eq!(facts.mode(), AccessMode::EphemeralLocal);
        assert_eq!(send(facts), Err(Fault::TEMPORARY));
    }
    assert_eq!(calls, 0);
    assert_eq!(fs::read_dir(&profile.0).unwrap().count(), 0);
}

#[test]
fn each_delegation_observes_a_committed_pending_row_without_a_database_lock() {
    use Step::*;
    for route in [
        &[SystemDns, Https][..],
        &[DohA, DohAaaa, Https],
        &[ServiceResolve, Https],
    ] {
        let profile = Profile::new();
        let mut ledger = open(&profile.0).unwrap();
        assert!(ledger.prepare(&PLAN, Https).is_err());
        assert!(ledger.prepare(&PLAN, DohAaaa).is_err());
        let reader = profile.db();
        let mut calls = vec![];
        for &step in route {
            let permit = ledger.prepare(&PLAN, step).unwrap();
            let id = permit.id();
            let status = permit
                .dispatch(|intent, actual| {
                    assert_eq!(intent.service_ref, PLAN.service_ref);
                    reader.execute_batch("BEGIN IMMEDIATE").unwrap();
                    let state: String = reader
                        .query_row(
                            "SELECT state FROM action WHERE action_id=? AND child_no=0",
                            [id],
                            |r| r.get(0),
                        )
                        .unwrap();
                    assert_eq!(state, "pending");
                    reader.execute_batch("COMMIT").unwrap();
                    calls.push(actual);
                    if actual == Https {
                        Evidence::Accepted
                    } else {
                        Evidence::Resolved
                    }
                })
                .unwrap();
            assert_eq!(status, State::Committed);
            assert!(ledger.prepare(&PLAN, step).is_err());
        }
        assert_eq!(calls, route);
    }
}

#[test]
fn no_second_intent_nonce_replay_or_source_substitution() {
    let profile = Profile::new();
    let mut ledger = open(&profile.0).unwrap();
    ledger
        .prepare(&PLAN, Step::SystemDns)
        .unwrap()
        .dispatch(|_, _| Evidence::Resolved)
        .unwrap();
    for changed in [
        Intent {
            intent_id: [7; 16],
            ui_nonce: [8; 16],
            ..PLAN
        },
        Intent {
            run_id: [8; 16],
            intent_id: [9; 16],
            ..PLAN
        },
        Intent {
            service_ref: 99,
            ..PLAN
        },
        Intent {
            payload_tag: [8; 32],
            ..PLAN
        },
        Intent {
            grant_rev: 42,
            ..PLAN
        },
        Intent {
            scope_rev: 99,
            ..PLAN
        },
        Intent {
            expires_at: 1,
            ..PLAN
        },
    ] {
        for step in [Step::SystemDns, Step::ServiceResolve, Step::Https] {
            assert!(ledger.prepare(&changed, step).is_err());
        }
    }
    ledger
        .prepare(&PLAN, Step::Https)
        .unwrap()
        .dispatch(|_, _| Evidence::AcceptedInvalidResult)
        .unwrap();
    drop(ledger);
    let mut reopened = open(&profile.0).unwrap();
    let row = reopened.lookup(PLAN.run_id, Step::Https).unwrap().unwrap();
    assert_eq!(row.state, State::Committed);
    assert_eq!(row.evidence, Some(Evidence::AcceptedInvalidResult));
    assert!(reopened.prepare(&PLAN, Step::Https).is_err());
}

#[test]
fn revoked_or_expired_authority_cannot_release_remaining_steps() {
    let dir = Profile::new();
    let policy = Policy::new(CLEAR, 7);
    let mut ledger = Ledger::open(&dir.0, policy.durable().unwrap()).unwrap();
    assert!(ledger
        .prepare(
            &Intent {
                expires_at: 1,
                ..PLAN
            },
            Step::DohA
        )
        .is_err());
    ledger
        .prepare(&PLAN, Step::DohA)
        .unwrap()
        .dispatch(|_, _| Evidence::Resolved)
        .unwrap();
    let permit = ledger.prepare(&PLAN, Step::DohAaaa).unwrap();
    policy.update(SourceFacts {
        paused: true,
        ..CLEAR
    });
    assert_eq!(
        permit.dispatch(|_, _| panic!("revoked")),
        Err(Fault::TEMPORARY)
    );
    assert_eq!(
        ledger
            .prepare(
                &Intent {
                    expires_at: 1,
                    ..PLAN
                },
                Step::Https
            )
            .err(),
        Some(Fault::TEMPORARY)
    );
    policy.update(CLEAR);
    assert_eq!(
        ledger.prepare(&PLAN, Step::Https).err().unwrap().code,
        FaultCode::Revoked
    );
    assert_eq!(
        ledger
            .lookup(PLAN.run_id, Step::DohAaaa)
            .unwrap()
            .unwrap()
            .state,
        State::Failed
    );
}

#[test]
fn cancellation_or_late_resolution_never_schedules_content() {
    for cancel in [true, false] {
        let dir = Profile::new();
        let mut ledger = open(&dir.0).unwrap();
        let permit = ledger.prepare(&PLAN, Step::SystemDns).unwrap();
        if cancel {
            assert_eq!(permit.cancel(), Ok(State::Failed));
        } else {
            assert_eq!(
                permit.dispatch(|_, _| Evidence::Uncertain),
                Ok(State::Unknown)
            );
            let row = ledger
                .lookup(PLAN.run_id, Step::SystemDns)
                .unwrap()
                .unwrap();
            assert_eq!(
                ledger.reconcile(row.id, row.rev, Evidence::Resolved),
                Ok(State::Committed)
            );
        }
        assert!(ledger.prepare(&PLAN, Step::Https).is_err());
        drop(ledger);
        assert!(open(&dir.0).unwrap().prepare(&PLAN, Step::Https).is_err());
    }
}

#[test]
fn disconnect_is_unknown_and_only_late_matching_evidence_can_refine_it() {
    for (proof, expected) in [
        (Evidence::Rejected, State::Failed),
        (Evidence::NotSubmitted, State::Failed),
        (Evidence::Uncertain, State::Unknown),
        (Evidence::Resolved, State::Unknown),
    ] {
        let dir = Profile::new();
        let mut ledger = open(&dir.0).unwrap();
        ledger
            .prepare(&PLAN, Step::ServiceResolve)
            .unwrap()
            .dispatch(|_, _| Evidence::Resolved)
            .unwrap();
        let result = ledger
            .prepare(&PLAN, Step::Https)
            .unwrap()
            .dispatch(|_, _| proof)
            .unwrap();
        assert_eq!(result, expected);
        assert!(ledger.prepare(&PLAN, Step::Https).is_err());
        let row = ledger.lookup(PLAN.run_id, Step::Https).unwrap().unwrap();
        assert!(ledger
            .reconcile(row.id, row.rev + 1, Evidence::Accepted)
            .is_err());
        assert!(ledger
            .reconcile(row.id, row.rev, Evidence::Resolved)
            .is_err());
        let late = ledger.reconcile(row.id, row.rev, Evidence::Accepted);
        assert_eq!(late.is_ok(), expected == State::Unknown);
        assert!(ledger
            .reconcile(row.id, row.rev, Evidence::Rejected)
            .is_err());
        assert!(ledger.prepare(&PLAN, Step::Https).is_err());
    }
}

#[test]
fn writer_conflict_stale_epoch_and_corruption_never_dispatch() {
    let dir = Profile::new();
    let mut ledger = open(&dir.0).unwrap();
    assert!(open(&dir.0).is_err());
    let db = dir.db();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let failure = ledger
        .prepare(&PLAN, Step::SystemDns)
        .and_then(|p| p.dispatch(|_, _| panic!("locked")))
        .unwrap_err();
    assert_eq!(
        (failure.code, failure.effect),
        (FaultCode::StoreFailed, Effect::None)
    );
    db.execute_batch("ROLLBACK").unwrap();
    drop(ledger);
    let mut ledger = open(&dir.0).unwrap();
    let p = ledger.prepare(&PLAN, Step::SystemDns).unwrap();
    db.execute_batch("UPDATE owner SET owner_epoch=owner_epoch+1")
        .unwrap();
    assert_eq!(
        p.dispatch(|_, _| panic!("stale")).unwrap_err().effect,
        Effect::None
    );
    drop(ledger);
    let mut ledger = open(&dir.0).unwrap();
    db.execute_batch("DROP TABLE action").unwrap();
    let next = Intent {
        run_id: [11; 16],
        intent_id: [12; 16],
        ui_nonce: [13; 16],
        ..PLAN
    };
    let failure = ledger
        .prepare(&next, Step::SystemDns)
        .and_then(|p| p.dispatch(|_, _| panic!("missing table")))
        .unwrap_err();
    assert_eq!(
        (failure.code, failure.effect),
        (FaultCode::StoreFailed, Effect::None)
    );
    drop(ledger);
    drop(db);
    fs::write(dir.0.join("plugin-actions.sqlite3"), b"damaged").unwrap();
    assert_eq!(open(&dir.0).err().unwrap().effect, Effect::None);
}

#[test]
fn settlement_failure_does_not_reissue() {
    let dir = Profile::new();
    let mut ledger = open(&dir.0).unwrap();
    let db = dir.db();
    let mut count = 0;
    ledger
        .prepare(&PLAN, Step::SystemDns)
        .unwrap()
        .dispatch(|_, _| Evidence::Resolved)
        .unwrap();
    let failure = ledger
        .prepare(&PLAN, Step::Https)
        .unwrap()
        .dispatch(|_, _| {
            count += 1;
            db.execute_batch("BEGIN IMMEDIATE").unwrap();
            Evidence::Accepted
        })
        .unwrap_err();
    assert_eq!(
        (failure.code, failure.effect),
        (FaultCode::CommitUnknown, Effect::Possible)
    );
    db.execute_batch("ROLLBACK").unwrap();
    assert!(ledger.prepare(&PLAN, Step::Https).is_err());
    drop(ledger);
    let mut reopened = open(&dir.0).unwrap();
    assert_eq!(
        reopened
            .lookup(PLAN.run_id, Step::Https)
            .unwrap()
            .unwrap()
            .state,
        State::Unknown
    );
    assert!(reopened.prepare(&PLAN, Step::SystemDns).is_err());
    assert!(reopened.prepare(&PLAN, Step::Https).is_err());
    assert_eq!(count, 1);
}

#[test]
fn kill_between_commit_and_receipt() {
    use std::io::Write;
    use std::thread::sleep;
    if let Some(dir) = std::env::var_os("VP_LEDGER_TEST_CHILD") {
        let dir = PathBuf::from(dir);
        let mut ledger = open(&dir).unwrap();
        ledger
            .prepare(&PLAN, Step::SystemDns)
            .unwrap()
            .dispatch(|_, _| Evidence::Resolved)
            .unwrap();
        let p = ledger.prepare(&PLAN, Step::Https).unwrap();
        let wait = || {
            fs::write(dir.join("ready"), b"").unwrap();
            sleep(Duration::from_secs(30));
            panic!("parent did not kill child");
        };
        let stage = std::env::var("VP_LEDGER_STOP").unwrap();
        if stage == "before" {
            // Inject a sibling at the SQL boundary only. Production cannot issue it.
            Connection::open(dir.join("plugin-actions.sqlite3")).unwrap().execute_batch(
                "INSERT INTO action(intent_id,child_no,step,service_ref,grant_rev,payload_tag,state)
                 SELECT intent_id,7,step,service_ref,grant_rev,payload_tag,state
                 FROM action WHERE step='https'"
            ).unwrap();
            wait();
        }
        p.dispatch(|_, _| {
            fs::OpenOptions::new()
                .append(true)
                .open(dir.join("received"))
                .unwrap()
                .write_all(b"1")
                .unwrap();
            if stage == "after" {
                wait();
            }
            Evidence::Accepted
        })
        .unwrap();
        wait();
        return;
    }
    for stage in ["before", "after", "settled"] {
        let dir = Profile::new();
        fs::write(dir.0.join("received"), b"").unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "kill_between_commit_and_receipt"])
            .env("VP_LEDGER_TEST_CHILD", &dir.0)
            .env("VP_LEDGER_STOP", stage)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while !dir.0.join("ready").exists() && Instant::now() < deadline {
            assert!(child.try_wait().unwrap().is_none());
            sleep(Duration::from_millis(10));
        }
        let blocked = open(&dir.0).is_err();
        let before: String = dir
            .db()
            .query_row(
                "SELECT state FROM action WHERE step='https' AND child_no=0",
                [],
                |row| row.get(0),
            )
            .unwrap();
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        assert!(blocked && dir.0.join("ready").exists());
        assert_eq!(
            before,
            if stage == "settled" {
                "committed"
            } else {
                "pending"
            }
        );
        let expected = if stage == "settled" {
            State::Committed
        } else {
            State::Unknown
        };
        for _ in 0..2 {
            let mut ledger = open(&dir.0).unwrap();
            let row = ledger.lookup(PLAN.run_id, Step::Https).unwrap().unwrap();
            assert_eq!(row.state, expected);
            if stage == "before" {
                let sibling: [u8; 16] = dir.db().query_row(
                    "SELECT action_id FROM action WHERE child_no=7 AND state='unknown' AND row_rev=1",
                    [], |r| r.get(0),
                ).unwrap();
                assert_ne!(row.id, sibling);
                assert!(ledger.reconcile(sibling, 1, Evidence::Accepted).is_err());
            }
            assert!(ledger.prepare(&PLAN, Step::Https).is_err());
            assert!(ledger
                .prepare(
                    &Intent {
                        service_ref: 11,
                        ..PLAN
                    },
                    Step::ServiceResolve
                )
                .is_err());
            assert_eq!(
                fs::read(dir.0.join("received")).unwrap().len(),
                usize::from(stage != "before")
            );
        }
    }
}
