//! Phase 2 D3: the task journal behind exit, upgrade and crash recovery (05-core C5 and the
//! closing paragraph of C3, 09-panels W3 "应用退出或安装更新"). Experimental table, throwaway file.
//!
//! - Only non-sensitive fields are kept: the run id, the script id, the run's status and end
//!   code, whether a result was left unsaved, and per action the host's random request id,
//!   the action kind, its state and an anti-duplicate check value. Never a body, an address,
//!   a file name or a secret (the API has no field for one).
//! - Temporary runs (D32) write nothing.
//! - A pending action is never read back as "not sent": after a normal exit or a crash every
//!   prepared row becomes notSubmitted and every pending row unknown ("待核实"). Nothing is
//!   resumed, retried, refocused or delivered again; running tasks come back as stopped.
//! - Phase 3 (P3-03): the real run path writes this journal into the history file itself.
//!   The task row is inserted in the same transaction as the original and the start marker
//!   (Store::commit_start_with), so "saved" and "approved to start" are one fact. `stage`
//!   then records how far the start went: approved → delegated (start written to J) → js
//!   (J answered the start). Saving is not running: a task that never reached `js` is shown
//!   as never having produced anything.
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::path::Path;

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS task_journal(
  run_id TEXT PRIMARY KEY, script_id TEXT NOT NULL, status TEXT NOT NULL, end_code TEXT,
  unsaved_result INTEGER NOT NULL DEFAULT 0, restarted INTEGER NOT NULL DEFAULT 0,
  stage TEXT NOT NULL DEFAULT 'approved');
CREATE TABLE IF NOT EXISTS action_journal(
  run_id TEXT NOT NULL, request TEXT NOT NULL, kind TEXT NOT NULL, state TEXT NOT NULL, check_value TEXT NOT NULL,
  PRIMARY KEY(run_id, request));
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status { Running, Waiting, Done, Stopped }
impl Status {
    fn as_str(self) -> &'static str { match self { Status::Running => "running", Status::Waiting => "waiting", Status::Done => "done", Status::Stopped => "stopped" } }
    fn parse(s: &str) -> Status { match s { "running" => Status::Running, "waiting" => Status::Waiting, "done" => Status::Done, _ => Status::Stopped } }
}

/// Action states as in the run ledger (C5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActState { Prepared, NotSubmitted, Pending, Accepted, Failed, Unknown }
impl ActState {
    fn as_str(self) -> &'static str {
        match self { ActState::Prepared => "prepared", ActState::NotSubmitted => "notSubmitted", ActState::Pending => "pending",
            ActState::Accepted => "accepted", ActState::Failed => "failed", ActState::Unknown => "unknown" }
    }
    fn parse(s: &str) -> ActState {
        match s { "prepared" => ActState::Prepared, "notSubmitted" => ActState::NotSubmitted, "pending" => ActState::Pending,
            "accepted" => ActState::Accepted, "failed" => ActState::Failed, _ => ActState::Unknown }
    }
}

/// How far a journaled start went (P3-03). Forward only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    /// Original and start marker committed; the host approved the start.
    Approved,
    /// The start frame (the run's permit) is being written to the executor.
    Delegated,
    /// The executor answered the start: the script ran.
    Js,
}
impl Stage {
    pub fn as_str(self) -> &'static str { match self { Stage::Approved => "approved", Stage::Delegated => "delegated", Stage::Js => "js" } }
    pub fn parse(s: &str) -> Stage { match s { "delegated" => Stage::Delegated, "js" => Stage::Js, _ => Stage::Approved } }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSummary { pub run_id: String, pub script_id: String, pub status: Status, pub end_code: Option<String>, pub unsaved_result: bool, pub restarted: bool, pub stage: Stage, pub actions: Vec<ActionRow> }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionRow { pub request: String, pub kind: String, pub state: ActState, pub check_value: String }
impl ActionRow { pub fn to_verify(&self) -> bool { self.state == ActState::Unknown } }

/// What the exit or install-update prompt shows (W3): counts only, then three choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitPrompt { pub running: u32, pub waiting: u32, pub unsaved_results: u32, pub choices: [&'static str; 3] }

pub struct Journal { conn: Connection }

/// Inserts the task row inside the caller's transaction (the start commit). Never called
/// for a temporary run.
pub fn begin_in(tx: &rusqlite::Transaction<'_>, run_id: &str, script_id: &str) -> rusqlite::Result<()> {
    tx.execute("INSERT INTO task_journal(run_id, script_id, status, stage) VALUES (?1, ?2, 'running', 'approved')", params![run_id, script_id])?;
    Ok(())
}

impl Journal {
    /// P20-03 fault injection (lab tests only): a per-connection pragma such as
    /// `query_only=1` (a read-only connection) or `max_page_count=N` (a file that cannot grow).
    /// R07 (S11): test builds only (feature `lab-faults`).
    #[cfg(feature = "lab-faults")]
    pub fn inject_pragma(&self, pragma: &str) -> rusqlite::Result<()> { self.conn.execute_batch(&format!("PRAGMA {pragma};")) }
    /// P20-03 fault injection: limit this connection to the file's current size and fill every
    /// free byte with a scratch table, so the next write that needs a new page fails with
    /// SQLITE_FULL (a disk or budget that is used up). Lab tests only.
    #[cfg(feature = "lab-faults")]
    pub fn fill_to_limit(&self) -> rusqlite::Result<()> {
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS p20_fill(b BLOB);")?;
        let pages: i64 = self.conn.query_row("PRAGMA page_count", [], |r| r.get(0))?;
        self.conn.execute_batch(&format!("PRAGMA max_page_count={pages};"))?;
        for size in [4096, 1024, 256, 64, 16, 1] {
            while self.conn.execute("INSERT INTO p20_fill(b) VALUES (zeroblob(?1))", [size]).is_ok() {}
        }
        Ok(())
    }
    #[cfg(feature = "lab-faults")]
    pub fn page_count(&self) -> rusqlite::Result<i64> { self.conn.query_row("PRAGMA page_count", [], |r| r.get(0)) }
    /// P20-02 (X-P20-2): a journal write never waits for the write lock. Busy comes back at
    /// once with nothing written, and the caller decides whether to wait outside the arbiter
    /// (bounded by the lab cap and any earlier deadline) or give up. rusqlite's default
    /// five-second busy handler used to wait here, hidden inside the arbitration step.
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        conn.busy_timeout(std::time::Duration::ZERO)?;
        Ok(Journal { conn })
    }
    /// As `open`, with SQLite's own busy handler waiting up to `wait` (tools and tests that
    /// are not on a run's path).
    pub fn open_waiting(path: &Path, wait: std::time::Duration) -> rusqlite::Result<Self> {
        let j = Journal::open(path)?;
        j.conn.busy_timeout(wait)?;
        Ok(j)
    }
    /// P20-01 (X-P20-1): every read-then-write step takes the write lock first. A deferred
    /// transaction that has read cannot be upgraded while another connection writes: SQLite
    /// then fails at once without consulting any busy handler, so even a 300 ms busy turned
    /// a durable intent into STORE_FAILED.
    fn write_tx(&self) -> rusqlite::Result<Transaction<'_>> { Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate) }
    /// A reader that never writes or takes the write lock (P3-03 tests read the file this way
    /// at sync points while the host holds it; a status view could do the same).
    pub fn open_read_only(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        Ok(Journal { conn })
    }
    /// Starts a task record. A temporary run keeps nothing (returns false).
    pub fn begin(&self, run_id: &str, script_id: &str, temporary: bool) -> rusqlite::Result<bool> {
        if temporary { return Ok(false); }
        self.conn.execute("INSERT INTO task_journal(run_id, script_id, status) VALUES (?1, ?2, 'running')", params![run_id, script_id])?;
        Ok(true)
    }
    /// Updates status; ignored for runs never journaled (temporary). A finished task never reopens.
    pub fn status(&self, run_id: &str, s: Status, end_code: Option<&str>, unsaved_result: bool) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE task_journal SET status=?2, end_code=COALESCE(end_code, ?3), unsaved_result=?4
            WHERE run_id=?1 AND status NOT IN ('done','stopped')", params![run_id, s.as_str(), end_code, unsaved_result as i64])?;
        Ok(())
    }
    /// Moves a live task's stage forward; a finished or stopped task, or an earlier stage, is
    /// refused (returns false).
    pub fn stage(&self, run_id: &str, to: Stage) -> rusqlite::Result<bool> {
        let tx = self.write_tx()?;
        let now: Option<(String, String)> = tx.query_row("SELECT status, stage FROM task_journal WHERE run_id=?1", params![run_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let Some((status, stage)) = now else { return Ok(false) };
        if matches!(Status::parse(&status), Status::Done | Status::Stopped) || Stage::parse(&stage) >= to { return Ok(false); }
        tx.execute("UPDATE task_journal SET stage=?2 WHERE run_id=?1", params![run_id, to.as_str()])?;
        tx.commit()?;
        Ok(true)
    }
    /// A handover whose intent was recorded as pending got a definite "not taken" (the object
    /// could not be launched or did not accept it): pending → notSubmitted, only while the
    /// task is live. Anything else is refused, and recovery keeps reading pending as unknown.
    pub fn not_taken(&self, run_id: &str, request: &str) -> rusqlite::Result<bool> {
        let n = self.conn.execute("UPDATE action_journal SET state='notSubmitted' WHERE run_id=?1 AND request=?2 AND state='pending'
            AND EXISTS (SELECT 1 FROM task_journal WHERE run_id=?1 AND status IN ('running','waiting'))", params![run_id, request])?;
        Ok(n == 1)
    }
    /// The user saved or released the result.
    pub fn result_taken(&self, run_id: &str) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE task_journal SET unsaved_result=0 WHERE run_id=?1", params![run_id])?;
        Ok(())
    }
    /// Records an action state; ignored for runs never journaled. Returns whether it was
    /// taken. States only move forward (review F-04), as in the run ledger: a row starts as
    /// prepared or pending; prepared → pending | notSubmitted; pending → accepted | failed |
    /// unknown; unknown → accepted | failed (a late receipt); notSubmitted, accepted and failed
    /// are final. Once the task has ended only unknown → accepted | failed is taken, so a late
    /// or replayed write can never turn "待核实" back into "未发送".
    pub fn action(&self, run_id: &str, request: &str, kind: &str, state: ActState, check_value: &str) -> rusqlite::Result<bool> {
        use ActState::*;
        let tx = self.write_tx()?;
        let status: Option<String> = tx.query_row("SELECT status FROM task_journal WHERE run_id=?1", params![run_id], |r| r.get(0)).optional()?;
        let Some(status) = status else { return Ok(false) };
        let ended = matches!(Status::parse(&status), Status::Done | Status::Stopped);
        let now: Option<(String, String)> = tx.query_row("SELECT state, check_value FROM action_journal WHERE run_id=?1 AND request=?2", params![run_id, request], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        // P18-04: an existing row only moves for the same payload (a receipt for another
        // payload, an old request's answer, never settles it).
        if matches!(&now, Some((_, c)) if c != check_value) { return Ok(false); }
        let ok = match now.as_ref().map(|(st, _)| ActState::parse(st)) {
            None => !ended && matches!(state, Prepared | Pending),
            Some(Unknown) => matches!(state, Accepted | Failed),
            Some(_) if ended => false,
            Some(Prepared) => matches!(state, Pending | NotSubmitted),
            Some(Pending) => matches!(state, Accepted | Failed | Unknown),
            Some(NotSubmitted | Accepted | Failed) => false,
        };
        if !ok { return Ok(false); }
        tx.execute("INSERT INTO action_journal(run_id, request, kind, state, check_value) VALUES (?1,?2,?3,?4,?5)
            ON CONFLICT(run_id, request) DO UPDATE SET state=excluded.state", params![run_id, request, kind, state.as_str(), check_value])?;
        tx.commit()?;
        Ok(true)
    }
    /// P17-02: an action row's state as committed (read back after a write whose outcome
    /// is in doubt). None: no row.
    pub fn action_state(&self, run_id: &str, request: &str) -> rusqlite::Result<Option<ActState>> {
        self.conn.query_row("SELECT state FROM action_journal WHERE run_id=?1 AND request=?2", params![run_id, request], |r| r.get::<_, String>(0))
            .optional().map(|o| o.map(|s| ActState::parse(&s)))
    }
    pub fn exit_prompt(&self) -> rusqlite::Result<ExitPrompt> {
        let count = |q: &str| -> rusqlite::Result<u32> { self.conn.query_row(q, [], |r| r.get::<_, i64>(0)).map(|n| n as u32) };
        Ok(ExitPrompt {
            running: count("SELECT COUNT(*) FROM task_journal WHERE status='running'")?,
            waiting: count("SELECT COUNT(*) FROM task_journal WHERE status='waiting'")?,
            unsaved_results: count("SELECT COUNT(*) FROM task_journal WHERE unsaved_result=1")?,
            choices: ["等待", "取消后退出", "返回"],
        })
    }
    /// "取消后退出" and any exit or install with live tasks: the same closing step as recovery.
    pub fn close_for_exit(&self) -> rusqlite::Result<()> { self.settle_live("CANCELLED") }
    /// On the next start after an exit, upgrade or crash. Live tasks were not continued: they
    /// are stopped (DISCONNECTED when nothing earlier was recorded); prepared rows become
    /// notSubmitted and pending rows unknown. Returns the rebuilt summaries.
    pub fn recover(&self) -> rusqlite::Result<Vec<TaskSummary>> {
        self.settle_live("DISCONNECTED")?;
        self.summaries()
    }
    fn settle_live(&self, code: &str) -> rusqlite::Result<()> {
        let tx = self.write_tx()?;
        tx.execute("UPDATE action_journal SET state='notSubmitted' WHERE state='prepared'", [])?;
        tx.execute("UPDATE action_journal SET state='unknown' WHERE state='pending'", [])?;
        tx.execute("UPDATE task_journal SET status='stopped', end_code=COALESCE(end_code, ?1), restarted=1 WHERE status IN ('running','waiting')", params![code])?;
        tx.commit()
    }
    pub fn summaries(&self) -> rusqlite::Result<Vec<TaskSummary>> {
        let mut st = self.conn.prepare("SELECT run_id, script_id, status, end_code, unsaved_result, restarted, stage FROM task_journal ORDER BY rowid")?;
        let tasks: Vec<(String, String, String, Option<String>, i64, i64, String)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for (run_id, script_id, status, end_code, unsaved, restarted, stage) in tasks {
            let mut a = self.conn.prepare("SELECT request, kind, state, check_value FROM action_journal WHERE run_id=?1 ORDER BY rowid")?;
            let actions = a.query_map(params![run_id], |r| Ok(ActionRow { request: r.get(0)?, kind: r.get(1)?, state: ActState::parse(&r.get::<_, String>(2)?), check_value: r.get(3)? }))?
                .collect::<Result<_, _>>()?;
            out.push(TaskSummary { run_id, script_id, status: Status::parse(&status), end_code, unsaved_result: unsaved != 0, restarted: restarted != 0, stage: Stage::parse(&stage), actions });
        }
        Ok(out)
    }
    /// Every column of both tables, for the test that nothing sensitive is kept.
    pub fn columns(&self) -> rusqlite::Result<Vec<String>> {
        let mut v = Vec::new();
        for t in ["task_journal", "action_journal"] {
            let mut st = self.conn.prepare(&format!("PRAGMA table_info({t})"))?;
            v.extend(st.query_map([], |r| r.get::<_, String>(1))?.collect::<Result<Vec<_>, _>>()?);
        }
        Ok(v)
    }
}

// ---- P18-01 / P18-03: what recovery tells the user, from durable evidence only.

/// The six readings P18-03 separates. `OriginalOnly` and `Prepared` are positive evidence that
/// nothing was handed over; `ToConfirm` and `Uncertain` are not evidence of "nothing happened".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading { OriginalOnly, Prepared, ToConfirm, Succeeded, Failed, Uncertain }
impl Reading {
    pub fn as_str(self) -> &'static str { text("reading", &format!("{self:?}")) }
}

/// R06 (S13): the one source of this wording, shared with the UI (generated module) and the
/// preview. Columns: group, key, text.
pub const READINGS_TSV: &str = include_str!("readings.tsv");
/// One text of `readings.tsv`; a missing key is a build-time mistake, so it panics in tests.
pub fn text(group: &str, key: &str) -> &'static str {
    READINGS_TSV.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        let mut c = l.splitn(3, '\t');
        (c.next() == Some(group) && c.next() == Some(key)).then(|| c.next()).flatten()
    }).unwrap_or_else(|| panic!("readings.tsv has no {group}/{key}"))
}
fn prompt_text(key: &str) -> String { text("prompt", key).to_string() }
fn prompt_code(key: &str, code: &str) -> String { text("prompt", key).replace("{code}", code) }

/// One line of the task center after a restart: the task's own line first, then one per
/// external action in the order they were registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewLine { pub request: Option<String>, pub kind: String, pub reading: Reading, pub prompt: String, pub retry_offered: bool }

/// P18-01 four columns (run end, action fact, durable state, user prompt), as one function of
/// the durable row. Nothing here is inferred from absence: a task whose permit was durably
/// delegated but which has no end row is `Uncertain`, never "未产生结果".
pub fn reading(t: &TaskSummary) -> Vec<ViewLine> {
    let code = t.end_code.as_deref().unwrap_or("-");
    let finished = t.status == Status::Done;
    // Only `approved` with no action row proves the permit never left (P18-02 gate); any row
    // means something was at least prepared inside a run.
    let never_ran = t.stage == Stage::Approved && t.actions.is_empty();
    let (reading, prompt, retry) = match (finished, never_ran, code) {
        (true, _, "OK") if t.unsaved_result => (Reading::Succeeded, prompt_text("taskOkUnsaved"), false),
        (true, _, "OK") => (Reading::Succeeded, prompt_text("taskOk"), false),
        (true, true, c) => (Reading::OriginalOnly, prompt_code("taskOriginalOnlyCode", c), true),
        // R02 (E-P17-1 choice A): the host itself ended the run with STORE_FAILED. No handover
        // happens without a durable pending row (P17 gate), so when every action row is
        // prepared / not submitted (or there is none) nothing left this machine.
        (true, false, "STORE_FAILED") if t.actions.iter().all(|a| matches!(a.state, ActState::Prepared | ActState::NotSubmitted)) =>
            (Reading::Failed, prompt_text("taskStoreFailed"), false),
        (true, _, c) => (Reading::Failed, prompt_code("taskEnded", c), false),
        // Never finished: only `approved` proves the permit never left (P18-02 gate).
        (false, true, _) => (Reading::OriginalOnly, prompt_text("taskOriginalOnly"), true),
        (false, _, _) => (Reading::Uncertain, prompt_text("taskUncertain"), false),
    };
    let mut v = vec![ViewLine { request: None, kind: "task".into(), reading, prompt, retry_offered: retry }];
    for a in &t.actions {
        let (r, p) = match a.state {
            ActState::Prepared | ActState::NotSubmitted => (Reading::Prepared, "actPrepared"),
            ActState::Pending => (Reading::ToConfirm, "actPending"),
            ActState::Unknown => (Reading::ToConfirm, "actUnknown"),
            ActState::Accepted => (Reading::Succeeded, "actAccepted"),
            ActState::Failed => (Reading::Failed, "actFailed"),
        };
        v.push(ViewLine { request: Some(a.request.clone()), kind: a.kind.clone(), reading: r, prompt: prompt_text(p), retry_offered: false });
    }
    v
}

// ---- P20-05: recovery while the library is busy or cannot be read.

/// What the task centre shows on start-up. While the library cannot be read or settled, every
/// earlier task stays "待核实": nothing is started, retried or re-sent, and no new run id is
/// minted. Once the library can be read, recovery runs once and the view only re-reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryView {
    /// `reason` is "busy" (another writer holds the lock) or "unreadable" (cannot be opened or
    /// read now). `prompt` is the one line the centre shows.
    Pending { reason: &'static str, prompt: &'static str },
    Ready(Vec<TaskSummary>),
}

pub const RECOVERY_PENDING_PROMPT: &str = "记录暂时无法读取：上次未完成的任务结果待核实。存储恢复后会自动重新读取，不会重新发送或补跑";

/// P20-05: the start-up recovery step, polled by the host (on a timer or when storage reports
/// back). It owns no id source and no adapter: it can only read and settle rows.
pub struct Recovery { path: std::path::PathBuf, settled: bool, pub attempts: u32, view: RecoveryView }
impl Recovery {
    pub fn new(path: &Path) -> Self {
        Recovery { path: path.to_path_buf(), settled: false, attempts: 0, view: RecoveryView::Pending { reason: "busy", prompt: RECOVERY_PENDING_PROMPT } }
    }
    pub fn view(&self) -> &RecoveryView { &self.view }
    /// One attempt. The settle step (live rows → stopped, pending → unknown) runs at most once;
    /// after it, polls only re-read. A failed attempt leaves the file as it was.
    pub fn poll(&mut self) -> &RecoveryView {
        self.attempts += 1;
        let reason = |e: &rusqlite::Error| if crate::is_busy(e) { "busy" } else { "unreadable" };
        // Cold start: nothing was ever recorded here, and recovery never creates the file.
        if !self.path.exists() { self.view = RecoveryView::Ready(Vec::new()); return &self.view; }
        let open = || -> rusqlite::Result<Journal> {
            let conn = Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
            conn.busy_timeout(std::time::Duration::ZERO)?;
            conn.execute_batch(SCHEMA)?;
            Ok(Journal { conn })
        };
        let r = open().and_then(|j| {
            if !self.settled { j.settle_live("DISCONNECTED")?; self.settled = true; }
            j.summaries()
        });
        self.view = match r {
            Ok(v) => RecoveryView::Ready(v),
            Err(e) => RecoveryView::Pending { reason: reason(&e), prompt: RECOVERY_PENDING_PROMPT },
        };
        &self.view
    }
}
