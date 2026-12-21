//! R04/R05: library layout versions and the one upgrade path (P31-04 adds its own steps here,
//! so there is a single migrator).
//!
//! Version 2 (this round): `records.id` is AUTOINCREMENT and every reference a selector holds,
//! `(record, revision)`, is bound to the library's layout epoch. Libraries made by the earlier
//! lab layout (plain rowid, user_version 0) reuse the id of a deleted newest card, and the ids
//! deleted before the upgrade cannot be recovered (SQLite never recorded them). So the upgrade:
//!
//! - copies every live row with its id, content, search copy, start marker and journal rows
//!   untouched, into an AUTOINCREMENT table whose sequence starts above every id still
//!   referenced anywhere in the file;
//! - draws a fresh epoch and moves every revision into it (`epoch << 32 | revision`), and new
//!   rows start at `epoch << 32 | 1`. Every `(record, revision)` issued before the upgrade is
//!   therefore stale and refused (INPUT_CHANGED, the user selects again), including one that
//!   names an id deleted before the upgrade;
//! - runs in one IMMEDIATE transaction with a version check and a content check before commit.
//!   Busy, a failed check or a crash leaves the earlier library as it was (rollback), and the
//!   store stays in `Legacy` mode, which refuses every start that depends on card identity.
//!
//! Older builds can still open a version 2 library (same table names and columns).
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

/// Version 2: records ids and epoch-bound references (R05). Version 3: the personal library
/// tables (P31-04), added by the same migrator as its next step.
pub const LAYOUT_VERSION: i64 = 3;
/// The version whose card identity rules the store relies on.
pub const IDENTITY_VERSION: i64 = 2;

/// P31-04: personal library tables (design: round2/design/PERSONAL-DATA.md). Every row is owned
/// by an install identity or by the user; none holds a run's input, output, path or secret.
pub const PERSONAL_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pl_presets(id INTEGER PRIMARY KEY AUTOINCREMENT, install TEXT NOT NULL, script_id TEXT NOT NULL, origin TEXT NOT NULL,
  name TEXT NOT NULL, overrides TEXT NOT NULL, basis TEXT NOT NULL, revision INTEGER NOT NULL, state TEXT NOT NULL, reason TEXT,
  created INTEGER NOT NULL, updated INTEGER NOT NULL, UNIQUE(install, name));
CREATE TABLE IF NOT EXISTS pl_items(kind TEXT NOT NULL, ref TEXT NOT NULL, pinned INTEGER NOT NULL DEFAULT 0, alias TEXT, position INTEGER,
  PRIMARY KEY(kind, ref));
CREATE TABLE IF NOT EXISTS pl_order(id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
INSERT OR IGNORE INTO pl_order(id, revision) VALUES (1, 0);
CREATE TABLE IF NOT EXISTS pl_samples(id INTEGER PRIMARY KEY AUTOINCREMENT, install TEXT NOT NULL, script_id TEXT NOT NULL, origin TEXT NOT NULL,
  preset INTEGER, name TEXT NOT NULL, input TEXT NOT NULL, expected TEXT NOT NULL, revision INTEGER NOT NULL, created INTEGER NOT NULL, updated INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS pl_glossaries(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE, entries TEXT NOT NULL, revision INTEGER NOT NULL,
  updated INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS pl_bindings(glossary INTEGER NOT NULL, target_kind TEXT NOT NULL, target TEXT NOT NULL, PRIMARY KEY(glossary, target_kind, target));
CREATE TABLE IF NOT EXISTS pl_unbound(id INTEGER PRIMARY KEY AUTOINCREMENT, former_install TEXT NOT NULL, script_id TEXT NOT NULL, origin TEXT NOT NULL,
  digest TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL, since INTEGER NOT NULL);
";

pub const LAYOUT_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS layout(id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL, epoch INTEGER NOT NULL,
  library_id TEXT NOT NULL, upgraded_from INTEGER, upgraded_rows INTEGER);
";

/// What the store knows about its own layout after open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Version 2: ids never reused; references bound to `epoch`.
    Ready { epoch: i64, library_id: String },
    /// The earlier layout could not be upgraded now (`why`: "busy", "check", "store"), or the
    /// file was written by a newer layout ("newer"); the
    /// library is unchanged and no start may rely on a card's identity.
    Legacy { why: &'static str },
}
impl Layout {
    pub fn ready(&self) -> bool { matches!(self, Layout::Ready { .. }) }
    /// The revision a new row starts at.
    pub fn first_revision(&self) -> i64 { match self { Layout::Ready { epoch, .. } => (epoch << 32) | 1, Layout::Legacy { .. } => 1 } }
}

/// Lab fault points for the upgrade (test builds only, R07).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UpgradeFault { #[default] None, FailCheck, FailBeforeCommit, PauseBeforeCommitMs(u64), FailPersonalStep }

fn records_autoincrement(c: &Connection) -> rusqlite::Result<bool> {
    let sql: Option<String> = c.query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='records'", [], |r| r.get(0)).optional()?;
    Ok(sql.map(|s| s.to_uppercase().contains("AUTOINCREMENT")).unwrap_or(true))
}

fn read_layout(c: &Connection) -> rusqlite::Result<Option<(i64, i64, String)>> {
    c.query_row("SELECT version, epoch, library_id FROM layout WHERE id=1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()
}

/// A fresh, non-zero 31-bit epoch and a library id, from the clock, the process and the path
/// (lab: no new dependency; uniqueness is per file and per upgrade, not a secret).
fn fresh_ids(path_hint: &str) -> (i64, String) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let h = cs_contract::sha256_hex(format!("{now}:{}:{path_hint}", std::process::id()).as_bytes());
    let epoch = (i64::from_str_radix(&h[..8], 16).unwrap_or(1) & 0x7fff_ffff).max(1);
    (epoch, h[8..40].to_string())
}

/// Bring the library to LAYOUT_VERSION. Called by Store::open after the CREATE statements.
pub fn open(c: &mut Connection, path_hint: &str, fault: UpgradeFault) -> Layout {
    let _ = c.execute_batch(LAYOUT_SCHEMA);
    if let Ok(Some((v, epoch, id))) = read_layout(c) {
        // A layout written by a newer build: read what can be read, rely on no identity.
        if v > LAYOUT_VERSION { return Layout::Legacy { why: "newer" }; }
        if v >= IDENTITY_VERSION { return Layout::Ready { epoch, library_id: id }; }
    }
    match records_autoincrement(c) {
        // Created by this build or a P21+ build: no row was ever reused; record version 2 with
        // epoch 0 (revisions as they are). Busy is harmless here: nothing depends on it.
        Ok(true) => {
            let (_, lib) = fresh_ids(path_hint);
            let r = c.execute("INSERT OR IGNORE INTO layout(id, version, epoch, library_id) VALUES (1, ?1, 0, ?2)", params![IDENTITY_VERSION, lib])
                .and_then(|_| c.execute_batch(&format!("PRAGMA user_version={IDENTITY_VERSION};")));
            match (r, read_layout(c)) { (_, Ok(Some((_, e, id)))) => Layout::Ready { epoch: e, library_id: id }, _ => Layout::Ready { epoch: 0, library_id: lib } }
        }
        Ok(false) => upgrade_from_rowid(c, path_hint, fault),
        Err(_) => Layout::Legacy { why: "store" },
    }
}

fn upgrade_from_rowid(c: &mut Connection, path_hint: &str, fault: UpgradeFault) -> Layout {
    let tx = match c.transaction_with_behavior(TransactionBehavior::Immediate) {
        Ok(t) => t,
        Err(e) if crate::is_busy(&e) => return Layout::Legacy { why: "busy" },
        Err(_) => return Layout::Legacy { why: "store" },
    };
    // Version check inside the transaction: someone else may have upgraded meanwhile.
    if let Ok(Some((v, epoch, id))) = read_layout(&tx) { if v >= IDENTITY_VERSION { return Layout::Ready { epoch, library_id: id }; } }
    if !matches!(records_autoincrement(&tx), Ok(false)) { drop(tx); return open(c, path_hint, fault); }
    let (epoch, lib) = fresh_ids(path_hint);
    let step = || -> Result<i64, &'static str> {
        let q = |sql: &str| -> Result<i64, &'static str> { tx.query_row(sql, [], |r| r.get::<_, Option<i64>>(0)).map(|v| v.unwrap_or(0)).map_err(|_| "store") };
        let n = q("SELECT COUNT(*) FROM records")?;
        let ids_before = q("SELECT COALESCE(SUM(id),0) FROM records")?;
        let max_rev = q("SELECT COALESCE(MAX(revision),0) FROM records")?;
        if max_rev >= 1 << 32 { return Err("check"); }
        let index_before = q("SELECT COUNT(*) FROM search_index")?;
        // The content check: every stored sha matches its payload before anything moves.
        let bad: i64 = {
            let mut st = tx.prepare("SELECT sha, payload FROM records").map_err(|_| "store")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))).map_err(|_| "store")?;
            rows.filter_map(Result::ok).filter(|(s, p)| *s != cs_contract::sha256_hex(p)).count() as i64
        };
        if bad > 0 || fault == UpgradeFault::FailCheck { return Err("check"); }
        tx.execute_batch("
CREATE TABLE records_v2(
  id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, format TEXT NOT NULL, payload BLOB NOT NULL, sha TEXT NOT NULL,
  origin TEXT NOT NULL, source TEXT NOT NULL, seq INTEGER NOT NULL, revision INTEGER NOT NULL, no_auto_egress INTEGER NOT NULL);").map_err(|_| "store")?;
        tx.execute("INSERT INTO records_v2(id,kind,format,payload,sha,origin,source,seq,revision,no_auto_egress)
            SELECT id,kind,format,payload,sha,origin,source,seq,(?1 << 32) | revision,no_auto_egress FROM records", params![epoch]).map_err(|_| "store")?;
        tx.execute_batch("DROP TABLE records; ALTER TABLE records_v2 RENAME TO records;").map_err(|_| "store")?;
        // Start the sequence above every id still named anywhere in the file.
        let high = q("SELECT MAX(x) FROM (SELECT MAX(id) AS x FROM records UNION ALL SELECT MAX(record_id) FROM start_markers
            UNION ALL SELECT MAX(record_id) FROM search_index UNION ALL SELECT MAX(record_id) FROM preview_queue)")?;
        tx.execute("DELETE FROM sqlite_sequence WHERE name='records'", []).map_err(|_| "store")?;
        tx.execute("INSERT INTO sqlite_sequence(name, seq) VALUES ('records', ?1)", params![high]).map_err(|_| "store")?;
        // The same rows, the same ids, the same search copies.
        if q("SELECT COUNT(*) FROM records")? != n || q("SELECT COALESCE(SUM(id),0) FROM records")? != ids_before
            || q("SELECT COUNT(*) FROM search_index")? != index_before || !records_autoincrement(&tx).unwrap_or(false) { return Err("check"); }
        tx.execute("INSERT OR REPLACE INTO layout(id, version, epoch, library_id, upgraded_from, upgraded_rows) VALUES (1, ?1, ?2, ?3, 0, ?4)",
            params![IDENTITY_VERSION, epoch, lib, n]).map_err(|_| "store")?;
        tx.execute_batch(&format!("PRAGMA user_version={IDENTITY_VERSION};")).map_err(|_| "store")?;
        Ok(n)
    };
    let r = step();

    match r {
        Err(why) => { drop(tx); Layout::Legacy { why } }
        Ok(_) => {
            match fault {
                UpgradeFault::FailBeforeCommit => { drop(tx); return Layout::Legacy { why: "store" }; }
                UpgradeFault::PauseBeforeCommitMs(ms) => std::thread::sleep(std::time::Duration::from_millis(ms)),
                _ => {}
            }
            match tx.commit() {
                Ok(()) => Layout::Ready { epoch, library_id: lib },
                Err(e) if crate::is_busy(&e) => Layout::Legacy { why: "busy" },
                Err(_) => Layout::Legacy { why: "store" },
            }
        }
    }
}

/// P31-04: step 2 -> 3, the personal library tables. One IMMEDIATE transaction with a version
/// check; on failure the library stays a complete version 2 and the personal features report
/// "unavailable". Returns whether the personal tables are there.
pub fn personal_step(c: &mut Connection, fault: UpgradeFault) -> bool {
    let has = |c: &Connection| matches!(read_layout(c), Ok(Some((v, _, _))) if v >= LAYOUT_VERSION);
    if has(c) { return true; }
    if !matches!(read_layout(c), Ok(Some((v, _, _))) if v == IDENTITY_VERSION) { return false; }
    let Ok(tx) = c.transaction_with_behavior(TransactionBehavior::Immediate) else { return false };
    if let Ok(Some((v, _, _))) = read_layout(&tx) { if v >= LAYOUT_VERSION { return true; } if v != IDENTITY_VERSION { return false; } }
    let ok = tx.execute_batch(PERSONAL_SCHEMA).is_ok()
        && tx.execute("UPDATE layout SET version=?1 WHERE id=1", params![LAYOUT_VERSION]).is_ok()
        && tx.execute_batch(&format!("PRAGMA user_version={LAYOUT_VERSION};")).is_ok()
        && fault != UpgradeFault::FailPersonalStep;
    if !ok { drop(tx); return false; }
    tx.commit().is_ok()
}
