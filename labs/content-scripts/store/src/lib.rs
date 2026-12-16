//! Work order 22: the single start commit (C3.4) and original storage/dedup (I3) on a
//! throwaway SQLite file. The schema is experimental and unrelated to vPaste's history.
//!
//! - The original and the run's start marker are committed in one transaction.
//! - Busy is never waited on inside the commit section: it is reported, the caller leaves
//!   the section and revalidates before retrying.
//! - Script records carry a durable no-auto-egress flag and never enter the preview queue.
//! - Temporary runs write nothing.

use cs_contract::errors::Code;

pub mod settings;
pub mod journal;
use cs_contract::sha256_hex;
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, TransactionBehavior};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Original { pub kind: String, pub format: String, pub bytes: Vec<u8> }
impl Original {
    pub fn text(s: &str) -> Self { Original { kind: "text".into(), format: "text/plain".into(), bytes: s.as_bytes().to_vec() } }
    pub fn link(s: &str) -> Self { Original { kind: "link".into(), format: "text/uri-list".into(), bytes: s.as_bytes().to_vec() } }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// New external input: store or reuse, with the start marker.
    Save,
    /// History card: must be unchanged; marker only.
    Existing { record: i64, revision: i64 },
    /// Memory only.
    Temporary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Started {
    NewRecord(i64),
    Reused(i64),
    Existing(i64),
    InMemory,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitError {
    /// Write lock not immediately available; left the commit section, nothing written.
    Busy,
    /// A policy change was arbitrated first; nothing written.
    Revoked,
    /// Card changed or deleted; nothing written.
    InputChanged,
    /// Cannot be stored losslessly (e.g. same value, different format); nothing written.
    NotStorable,
    /// Commit failed before the commit point; nothing written.
    StoreFailed,
    /// The commit threw and its outcome is not known yet: stop, never resend.
    Unknown,
}
impl CommitError {
    pub fn code(&self) -> Option<Code> {
        Some(match self {
            CommitError::Busy => return None,
            CommitError::Revoked => Code::Revoked,
            CommitError::InputChanged => Code::InputChanged,
            CommitError::NotStorable | CommitError::StoreFailed => Code::StoreFailed,
            CommitError::Unknown => Code::CommitUnknown,
        })
    }
}

/// What a later lookup of the start marker says (C3.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkerCheck { Committed, NotCommitted, Unreadable }

/// Fault injection for tests (disk full mid-transaction, ambiguous commit).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Fault { #[default] None, FailMarkerInsert, AmbiguousCommitApplied, AmbiguousCommitRolledBack }

pub struct Store { pub conn: Connection, pub fault: Fault }

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS records(
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL, format TEXT NOT NULL, payload BLOB NOT NULL, sha TEXT NOT NULL,
  origin TEXT NOT NULL, source TEXT NOT NULL, seq INTEGER NOT NULL, revision INTEGER NOT NULL, no_auto_egress INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS start_markers(run_id TEXT PRIMARY KEY, record_id INTEGER);
CREATE TABLE IF NOT EXISTS preview_queue(id INTEGER PRIMARY KEY, record_id INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS search_index(record_id INTEGER NOT NULL, body BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS policy(id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
INSERT OR IGNORE INTO policy(id, revision) VALUES (1, 7);
";

fn is_busy(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == ErrorCode::DatabaseBusy || f.code == ErrorCode::DatabaseLocked)
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Store> {
        let conn = Connection::open(path)?;
        // Never wait for the lock inside the commit section.
        conn.busy_timeout(Duration::from_millis(0))?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        conn.execute_batch(SCHEMA)?;
        // The task journal lives in the same file so the start commit can include its row (P3-03).
        conn.execute_batch(journal::SCHEMA)?;
        Ok(Store { conn, fault: Fault::None })
    }

    pub fn policy_revision(&self) -> i64 { self.conn.query_row("SELECT revision FROM policy", [], |r| r.get(0)).unwrap() }

    /// Arbitrated policy change (pause, exclusion, revocation): bumps the revision.
    pub fn change_policy(&self) -> rusqlite::Result<i64> {
        self.conn.execute("UPDATE policy SET revision = revision + 1", [])?;
        Ok(self.policy_revision())
    }

    fn next_seq(c: &Connection) -> rusqlite::Result<i64> { c.query_row("SELECT COALESCE(MAX(seq),0)+1 FROM records", [], |r| r.get(0)) }

    /// Positive control: the ordinary clipboard listener path.
    pub fn ordinary_copy(&self, o: &Original, source: &str) -> rusqlite::Result<i64> {
        let seq = Self::next_seq(&self.conn)?;
        self.conn.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES (?1,?2,?3,?4,'listener',?5,?6,1,0)",
            params![o.kind, o.format, o.bytes, sha256_hex(&o.bytes), source, seq])?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute("INSERT INTO search_index(record_id, body) VALUES (?1, ?2)", params![id, o.bytes])?;
        if o.kind == "link" { self.conn.execute("INSERT INTO preview_queue(record_id) VALUES (?1)", params![id])?; }
        Ok(id)
    }

    /// The single start commit. `policy_revision` is the revision the run was prepared under.
    pub fn commit_start(&mut self, run_id: &str, o: &Original, mode: &Mode, policy_revision: i64, source: &str) -> Result<Started, CommitError> {
        self.commit_start_with(run_id, o, mode, policy_revision, source, None)
    }

    /// The start commit with the task's journal row (P3-03): original, start marker and the
    /// "approved" task row are one transaction. A temporary run writes none of them.
    pub fn commit_start_with(&mut self, run_id: &str, o: &Original, mode: &Mode, policy_revision: i64, source: &str, script_id: Option<&str>) -> Result<Started, CommitError> {
        if *mode == Mode::Temporary { return Ok(Started::InMemory); }
        let fault = self.fault;
        let tx = match self.conn.transaction_with_behavior(TransactionBehavior::Immediate) {
            Ok(t) => t,
            Err(e) if is_busy(&e) => return Err(CommitError::Busy),
            Err(_) => return Err(CommitError::StoreFailed),
        };
        // Re-check inside the commit section: a policy change arbitrated first wins.
        let rev: i64 = tx.query_row("SELECT revision FROM policy", [], |r| r.get(0)).map_err(|_| CommitError::StoreFailed)?;
        if rev != policy_revision { return Err(CommitError::Revoked); }
        let started = match mode {
            Mode::Existing { record, revision } => {
                let row: Option<(i64, String, String, Vec<u8>)> = tx.query_row("SELECT revision, kind, format, payload FROM records WHERE id=?1", params![record],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional().map_err(|_| CommitError::StoreFailed)?;
                match row {
                    Some((rv, k, f, p)) if rv == *revision && k == o.kind && f == o.format && p == o.bytes => Started::Existing(*record),
                    _ => return Err(CommitError::InputChanged),
                }
            }
            Mode::Save => {
                // Full-byte comparison; the hash only narrows the search.
                let same: Vec<(i64, String, Vec<u8>)> = {
                    let mut st = tx.prepare("SELECT id, format, payload FROM records WHERE kind=?1 AND sha=?2 ORDER BY id").map_err(|_| CommitError::StoreFailed)?;
                    let rows = st.query_map(params![o.kind, sha256_hex(&o.bytes)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(|_| CommitError::StoreFailed)?;
                    rows.filter_map(Result::ok).filter(|(_, _, p)| *p == o.bytes).collect()
                };
                if let Some((id, _, _)) = same.iter().find(|(_, f, _)| *f == o.format) { Started::Reused(*id) }
                else if !same.is_empty() { return Err(CommitError::NotStorable); }
                else {
                    let seq = Self::next_seq(&tx).map_err(|_| CommitError::StoreFailed)?;
                    tx.execute("INSERT INTO records(kind,format,payload,sha,origin,source,seq,revision,no_auto_egress) VALUES (?1,?2,?3,?4,'script',?5,?6,1,1)",
                        params![o.kind, o.format, o.bytes, sha256_hex(&o.bytes), source, seq]).map_err(|_| CommitError::StoreFailed)?;
                    // Searchable like any record, but never queued for previews or other egress.
                    let id = tx.last_insert_rowid();
                    tx.execute("INSERT INTO search_index(record_id, body) VALUES (?1, ?2)", params![id, o.bytes]).map_err(|_| CommitError::StoreFailed)?;
                    Started::NewRecord(id)
                }
            }
            Mode::Temporary => unreachable!(),
        };
        let rec = match started { Started::NewRecord(i) | Started::Reused(i) | Started::Existing(i) => i, Started::InMemory => unreachable!() };
        if fault == Fault::FailMarkerInsert { return Err(CommitError::StoreFailed); } // tx dropped → rollback
        if tx.execute("INSERT INTO start_markers(run_id, record_id) VALUES (?1, ?2)", params![run_id, rec]).is_err() { return Err(CommitError::StoreFailed); }
        if let Some(s) = script_id { if journal::begin_in(&tx, run_id, s).is_err() { return Err(CommitError::StoreFailed); } }
        match fault {
            Fault::AmbiguousCommitApplied => { let _ = tx.commit(); Err(CommitError::Unknown) }
            Fault::AmbiguousCommitRolledBack => { drop(tx); Err(CommitError::Unknown) }
            // A failed COMMIT leaves the outcome unknown: resolve it by the marker, never by resending.
            _ => tx.commit().map(|_| started).map_err(|_| CommitError::Unknown),
        }
    }

    pub fn check_marker(&self, run_id: &str) -> MarkerCheck {
        match self.conn.query_row("SELECT 1 FROM start_markers WHERE run_id=?1", params![run_id], |_| Ok(())).optional() {
            Ok(Some(())) => MarkerCheck::Committed,
            Ok(None) => MarkerCheck::NotCommitted,
            Err(_) => MarkerCheck::Unreadable,
        }
    }

    pub fn count(&self, table: &str) -> i64 { self.conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap() }
    pub fn payload(&self, id: i64) -> Option<(String, Vec<u8>, i64)> {
        self.conn.query_row("SELECT format, payload, no_auto_egress FROM records WHERE id=?1", params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().unwrap()
    }
    /// Preview queue check: script records are refused even if someone tries to enqueue them.
    pub fn enqueue_preview(&self, record: i64) -> Result<(), Code> {
        let egress: i64 = self.conn.query_row("SELECT no_auto_egress FROM records WHERE id=?1", params![record], |r| r.get(0)).map_err(|_| Code::StoreFailed)?;
        if egress == 1 { return Err(Code::PermissionDenied); }
        self.conn.execute("INSERT INTO preview_queue(record_id) VALUES (?1)", params![record]).map_err(|_| Code::StoreFailed)?;
        Ok(())
    }
}
