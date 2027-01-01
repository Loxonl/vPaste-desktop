#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use vp_contract::{Effect, Fault, FaultCode, Phase};
use vp_policy::DurableAccess;

pub type Id = [u8; 16];
type Result<T> = std::result::Result<T, Fault>;

const fn refusal(code: FaultCode) -> Fault {
    Fault {
        code,
        subcode: None,
        phase: Phase::Start,
        effect: Effect::None,
    }
}
const STORE: Fault = refusal(FaultCode::StoreFailed);
const UNKNOWN: Fault = Fault {
    code: FaultCode::CommitUnknown,
    phase: Phase::Call,
    effect: Effect::Possible,
    subcode: None,
};

/// Frozen host confirmation. IDs are unique host tokens. service_ref identifies
/// a versioned local account/target. payload_tag must be a keyed commitment
/// to the confirmed projection and parameters, never plaintext or a bare hash.
#[derive(Clone, Copy)]
pub struct Intent {
    pub run_id: Id,
    pub install_id: Id,
    pub package_digest: [u8; 32],
    pub policy_epoch: i64,
    pub intent_id: Id,
    pub ui_nonce: Id,
    pub scope_rev: i64,
    pub expires_at: i64,
    pub service_ref: i64,
    pub grant_rev: i64,
    pub payload_tag: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    SystemDns,
    DohA,
    DohAaaa,
    ServiceResolve,
    Https,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Self::SystemDns => "system_dns",
            Self::DohA => "doh_a",
            Self::DohAaaa => "doh_aaaa",
            Self::ServiceResolve => "service_resolve",
            Self::Https => "https",
        }
    }
}

/// Evidence from the trusted adapter for one action. A transport status alone,
/// timeout, lost reply or cancellation after handoff is Uncertain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evidence {
    Resolved,
    Accepted,
    AcceptedInvalidResult,
    NotSubmitted,
    Rejected,
    Uncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Pending,
    Committed,
    Failed,
    Unknown,
}

pub struct Status {
    pub id: Id,
    pub rev: i64,
    pub state: State,
    /// None for pending or recovery without an adapter reply.
    pub evidence: Option<Evidence>,
}

pub struct Ledger {
    db: Connection,
    _owner: File,
    epoch: i64,
    access: DurableAccess,
    frozen: bool,
}

/// Bound to this live writer and consumed even if the adapter loses its reply.
/// ```compile_fail,E0382
/// use vp_store::{DurablePermit, Evidence};
/// fn replay(p: DurablePermit<'_>) {
///     let _ = p.dispatch(|_,_| Evidence::Uncertain);
///     let _ = p.dispatch(|_,_| Evidence::Uncertain);
/// }
/// ```
pub struct DurablePermit<'a> {
    ledger: &'a mut Ledger,
    id: Id,
    intent: Intent,
    step: Step,
}

fn private_file(path: &Path, create: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.read(true).write(true).create_new(create).open(path)
}

impl Ledger {
    /// The host must supply a private, local profile on a filesystem with
    /// reliable locking and flushes. Never fall back to a temporary database.
    /// ```compile_fail,E0308
    /// use vp_contract::AccessMode;
    /// let _ = vp_store::Ledger::open(std::path::Path::new("."), AccessMode::EphemeralLocal);
    /// ```
    pub fn open(profile: &Path, access: DurableAccess) -> Result<Self> {
        access.check()?;
        if !profile.is_absolute() || profile.is_symlink() {
            return Err(STORE);
        }
        #[cfg(windows)]
        if !matches!(profile.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
        {
            return Err(STORE);
        }
        let lock_path = profile.join("plugin-actions.lock");
        let path = profile.join("plugin-actions.sqlite3");
        if lock_path.is_symlink() || path.is_symlink() {
            return Err(STORE);
        }
        // Only the creator may bootstrap. A missing or truncated ledger beside
        // an existing ownership file must not silently reset deduplication.
        let fresh = !lock_path.try_exists().map_err(|_| STORE)?;
        let owner = private_file(&lock_path, fresh).map_err(|_| STORE)?;
        owner.try_lock().map_err(|_| STORE)?;
        if fresh {
            private_file(&path, true).map_err(|_| STORE)?;
        }
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| STORE)?;
        let epoch = initialize(&mut db, fresh).map_err(|_| STORE)?;
        Ok(Self {
            db,
            _owner: owner,
            epoch,
            access,
            frozen: false,
        })
    }

    fn check(&self, intent: &Intent) -> Result<()> {
        if self.access.check()? != intent.policy_epoch {
            return Err(refusal(FaultCode::Revoked));
        }
        if self.frozen {
            return Err(STORE);
        }
        if intent.expires_at
            <= SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| STORE)?
                .as_secs() as i64
        {
            return Err(refusal(FaultCode::Timeout));
        }
        Ok(())
    }

    // Freeze on storage/commit errors until ownership and recovery run again.
    fn write<T>(
        &mut self,
        change: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<Option<T>>,
    ) -> Result<T> {
        if self.frozen {
            return Err(STORE);
        }
        self.frozen = true;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| STORE)?;
        if owner_epoch(&tx).map_err(|_| STORE)? != self.epoch {
            return Err(STORE);
        }
        let outcome = change(&tx).map_err(|_| STORE)?;
        if outcome.is_some() {
            tx.commit()
        } else {
            tx.rollback()
        }
        .map_err(|_| STORE)?;
        self.frozen = false;
        outcome.ok_or(refusal(FaultCode::Conflict))
    }

    pub fn prepare(&mut self, intent: &Intent, step: Step) -> Result<DurablePermit<'_>> {
        self.check(intent)?;
        let epoch = self.epoch;
        let id = self.write(|tx| pending(tx, epoch, intent, step))?;
        Ok(DurablePermit {
            ledger: self,
            id,
            intent: *intent,
            step,
        })
    }

    pub fn lookup(&self, run: Id, step: Step) -> Result<Option<Status>> {
        self.db
            .query_row(
                "SELECT action_id,row_rev,state,evidence_code FROM action JOIN intent USING(intent_id)
            WHERE run_id=? AND step=? AND child_no=0",
                params![run, step.name()],
                |row| {
                    let state = match row.get::<_, String>(2)?.as_str() {
                        "pending" => State::Pending,
                        "committed" => State::Committed,
                        "failed" => State::Failed,
                        "unknown" => State::Unknown,
                        _ => return Err(rusqlite::Error::InvalidQuery),
                    };
                    let evidence = match row.get::<_, Option<String>>(3)?.as_deref() {
                        None | Some("recovered") => None,
                        Some("resolved") => Some(Evidence::Resolved),
                        Some("accepted") => Some(Evidence::Accepted),
                        Some("acceptedInvalidResult") => Some(Evidence::AcceptedInvalidResult),
                        Some("notSubmitted") => Some(Evidence::NotSubmitted),
                        Some("rejected") => Some(Evidence::Rejected),
                        Some("uncertain") => Some(Evidence::Uncertain),
                        _ => return Err(rusqlite::Error::InvalidQuery),
                    };
                    Ok(Status {
                        id: row.get(0)?,
                        rev: row.get(1)?,
                        state,
                        evidence,
                    })
                },
            )
            .optional()
            .map_err(|_| STORE)
    }

    /// Trusted late evidence updates only the matching unknown revision. Never
    /// schedules a continuation, including when resolution eventually succeeded.
    pub fn reconcile(&mut self, id: Id, rev: i64, evidence: Evidence) -> Result<State> {
        self.settle(id, rev, "unknown", evidence)
    }

    fn settle(&mut self, id: Id, rev: i64, from: &str, evidence: Evidence) -> Result<State> {
        self.write(|tx| {
            let https: Option<bool> = tx
                .query_row(
                    "SELECT step='https' FROM action
                WHERE action_id=? AND state=? AND row_rev=?",
                    params![id, from, rev],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(https) = https else { return Ok(None) };
            let (state, code) = match evidence {
                Evidence::Resolved if !https => (State::Committed, "resolved"),
                Evidence::Accepted if https => (State::Committed, "accepted"),
                Evidence::AcceptedInvalidResult if https => {
                    (State::Committed, "acceptedInvalidResult")
                }
                Evidence::NotSubmitted => (State::Failed, "notSubmitted"),
                Evidence::Rejected => (State::Failed, "rejected"),
                _ if from == "pending" => (State::Unknown, "uncertain"),
                _ => return Ok(None),
            };
            let name = match state {
                State::Committed => "committed",
                State::Failed => "failed",
                State::Unknown => "unknown",
                State::Pending => unreachable!(),
            };
            let changed = tx.execute(
                "UPDATE action SET state=?, evidence_code=?, row_rev=row_rev+1,
                updated_at=unixepoch() WHERE action_id=? AND state=? AND row_rev=?",
                params![name, code, id, from, rev],
            )?;
            Ok((changed == 1).then_some(state))
        })
    }
}

fn owner_epoch(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("SELECT owner_epoch FROM owner WHERE singleton=1", [], |r| {
        r.get(0)
    })
}

fn initialize(db: &mut Connection, fresh: bool) -> rusqlite::Result<i64> {
    db.busy_timeout(Duration::from_millis(150))?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF")?;
    if db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))? != "wal"
        || db.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))? != 2
        || !db.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))?
        || db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok"
        || db.prepare("PRAGMA foreign_key_check")?.exists([])?
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if fresh {
        tx.execute_batch(include_str!("schema.sql"))?;
    }
    tx.execute("UPDATE owner SET owner_epoch=owner_epoch+1", [])?;
    let epoch = owner_epoch(&tx)?;
    tx.execute(
        "UPDATE action SET state='unknown', evidence_code='recovered',
        row_rev=row_rev+1,updated_at=unixepoch() WHERE state='pending'",
        [],
    )?;
    tx.commit()?;
    Ok(epoch)
}

fn pending(
    tx: &Transaction<'_>,
    epoch: i64,
    p: &Intent,
    step: Step,
) -> rusqlite::Result<Option<Id>> {
    match step {
        Step::SystemDns | Step::DohA | Step::ServiceResolve => {
            if tx.execute(
                "INSERT OR IGNORE INTO run VALUES(?,?,?,?,?)",
                params![
                    p.run_id,
                    p.install_id,
                    p.package_digest,
                    p.policy_epoch,
                    epoch
                ],
            )? != 1
                || tx.execute(
                    "INSERT OR IGNORE INTO intent VALUES(?,?,'content',?,?,?)",
                    params![p.intent_id, p.run_id, p.ui_nonce, p.scope_rev, p.expires_at],
                )? != 1
            {
                return Ok(None);
            }
        }
        Step::DohAaaa | Step::Https => {
            // Only direct, first-revision success in this owner can advance.
            let valid = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM run JOIN intent USING(run_id)
                JOIN action USING(intent_id) WHERE run_id=? AND install_id=? AND package_digest=?
                AND policy_epoch=? AND owner_epoch=? AND intent_id=? AND ui_nonce=? AND scope_rev=?
                AND expires_at=? AND service_ref=? AND grant_rev=? AND payload_tag=?
                AND child_no=0 AND state='committed' AND row_rev=1
                AND CASE WHEN ?='doh_aaaa' THEN step='doh_a'
                    ELSE step IN ('system_dns','doh_aaaa','service_resolve') END)",
                params![
                    p.run_id,
                    p.install_id,
                    p.package_digest,
                    p.policy_epoch,
                    epoch,
                    p.intent_id,
                    p.ui_nonce,
                    p.scope_rev,
                    p.expires_at,
                    p.service_ref,
                    p.grant_rev,
                    p.payload_tag,
                    step.name()
                ],
                |r| r.get::<_, bool>(0),
            )?;
            if !valid {
                return Ok(None);
            }
        }
    }
    tx.query_row(
        "INSERT OR IGNORE INTO action(intent_id,step,service_ref,grant_rev,payload_tag,state)
        VALUES(?,?,?,?,?,'pending') RETURNING action_id",
        params![
            p.intent_id,
            step.name(),
            p.service_ref,
            p.grant_rev,
            p.payload_tag
        ],
        |r| r.get(0),
    )
    .optional()
}

impl DurablePermit<'_> {
    pub fn id(&self) -> Id {
        self.id
    }

    /// Explicit cancellation before handoff proves the action was not submitted.
    pub fn cancel(self) -> Result<State> {
        self.ledger
            .settle(self.id, 0, "pending", Evidence::NotSubmitted)
    }

    /// One application-level handoff. No database lock spans the adapter.
    pub fn dispatch(self, adapter: impl FnOnce(&Intent, Step) -> Evidence) -> Result<State> {
        let ledger = self.ledger;
        let ready = ledger
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM action,owner
            WHERE action_id=? AND state='pending' AND row_rev=0 AND owner_epoch=?)",
                params![self.id, ledger.epoch],
                |r| r.get::<_, bool>(0),
            )
            .map_err(|_| STORE);
        if ready != Ok(true) {
            ledger.frozen = true;
            return Err(STORE);
        }
        if let Err(fault) = ledger.check(&self.intent) {
            ledger.settle(self.id, 0, "pending", Evidence::NotSubmitted)?;
            return Err(fault);
        }
        let evidence = adapter(&self.intent, self.step);
        ledger
            .settle(self.id, 0, "pending", evidence)
            .map_err(|_| UNKNOWN)
    }
}
