//! P39–P41 (研究 A08、A09): a result window's own working copy, for "处理选中部分" and
//! "继续处理". Memory only, per window session; nothing here is written anywhere.
//!
//! Design and its differences from the existing input rules: round2/design/DERIVED-INPUT.md.
//! - A derived run takes one immutable revision of this window's result (all of it, or the
//!   part the user selected), never a new clipboard read and never a second history card.
//! - It gets its own run id, budget and an empty grant set; the parent's grants, service
//!   bindings and write-back eligibility never carry over; "temporary" can only be inherited.
//! - First round: only local deterministic text scripts (the sample rule, P35-02).
//! - A partial result is a candidate until the user applies it to the revision it was made on;
//!   an edit, a new selection or a late answer never lands on old offsets.
//! - Steps and held bytes are bounded; reaching a bound refuses the next step and says so,
//!   it never drops a revision still shown. Closing drops every text.
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct Limits { pub max_steps: usize, pub max_bytes: usize, pub run_ms: i64 }
impl Default for Limits { fn default() -> Self { Limits { max_steps: 8, max_bytes: 4 * 1024 * 1024, run_ms: 5_000 } } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeriveError {
    Closed,
    /// The revision the request was made on is no longer the current one.
    Stale { current: usize },
    EmptySelection,
    BadRange,
    NotTestable(String),
    StepLimit(usize),
    MemoryLimit,
    ParentRevoked,
    UnknownRun,
    Cancelled,
}
impl DeriveError {
    pub fn text(&self) -> String {
        match self {
            DeriveError::Closed => "结果窗已关闭，内容已释放".into(),
            DeriveError::Stale { .. } => "结果已变化，旧的选区不再适用，请重新选择".into(),
            DeriveError::EmptySelection => "请先选中要处理的文字".into(),
            DeriveError::BadRange => "选区不在当前结果里".into(),
            DeriveError::NotTestable(w) => format!("这个工具不能在结果窗里继续处理：{w}"),
            DeriveError::StepLimit(n) => format!("这个结果窗最多连续处理 {n} 步，请复制结果后在新任务里继续"),
            DeriveError::MemoryLimit => "这个结果窗保存的内容已达上限，请复制结果后在新任务里继续".into(),
            DeriveError::ParentRevoked => "生成这个结果的脚本版本已撤回，不能继续处理".into(),
            DeriveError::UnknownRun => "这个回执不属于当前结果窗，已忽略".into(),
            DeriveError::Cancelled => "已取消".into(),
        }
    }
}

/// What a derived run is given: the text, a fresh identity, and nothing of its parent's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedRun {
    pub run_id: String,
    pub parent_run: String,
    pub parent_rev: usize,
    pub input: String,
    pub temporary: bool,
    pub may_write_back: bool,
    pub grants: Vec<String>,
    pub run_ms: i64,
}

#[derive(Clone, Debug)]
struct Pending { rev: usize, range: Option<(usize, usize)>, cancelled: bool }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate { pub id: usize, pub run_id: String, pub base_rev: usize, pub range: (usize, usize), pub output: String, pub text: Arc<str> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step { pub run_id: String, pub install: String, pub from_rev: usize, pub to_rev: Option<usize>, pub state: &'static str }

pub struct Session {
    pub id: String,
    pub parent_run: String,
    pub temporary: bool,
    revs: Vec<Arc<str>>,
    current: usize,
    pending: BTreeMap<String, Pending>,
    candidates: Vec<Candidate>,
    pub steps: Vec<Step>,
    closed: bool,
    parent_revoked: bool,
    limits: Limits,
}

impl Session {
    pub fn open(id: String, parent_run: &str, result: &str, temporary: bool, limits: Limits) -> Session {
        Session { id, parent_run: parent_run.into(), temporary, revs: vec![Arc::from(result)], current: 0, pending: BTreeMap::new(), candidates: vec![], steps: vec![], closed: false, parent_revoked: false, limits }
    }
    pub fn current(&self) -> Option<(usize, &str)> { if self.closed { None } else { Some((self.current, &self.revs[self.current])) } }
    pub fn held_bytes(&self) -> usize { self.revs.iter().map(|r| r.len()).sum::<usize>() + self.candidates.iter().map(|c| c.text.len() + c.output.len()).sum::<usize>() }
    pub fn candidates(&self) -> &[Candidate] { &self.candidates }
    pub fn revoke_parent(&mut self) { self.parent_revoked = true; }

    /// The user edited the window's text: a new revision; old offsets no longer apply.
    pub fn edited(&mut self, text: &str) -> Result<usize, DeriveError> {
        if self.closed { return Err(DeriveError::Closed); }
        self.push(Arc::from(text))
    }

    fn push(&mut self, t: Arc<str>) -> Result<usize, DeriveError> {
        if self.held_bytes() + t.len() > self.limits.max_bytes { return Err(DeriveError::MemoryLimit); }
        self.revs.truncate(self.current + 1);
        self.revs.push(t);
        self.current = self.revs.len() - 1;
        Ok(self.current)
    }

    /// P39-02/P40-01/P41-01: the user explicitly asks to process revision `rev` (all of it, or
    /// the byte range they selected) with one tool. `testable` is the sample rule's verdict
    /// for the tool's manifest.
    pub fn begin(&mut self, rev: usize, range: Option<(usize, usize)>, install: &str, testable: Result<(), String>, run_id: String) -> Result<DerivedRun, DeriveError> {
        if self.closed { return Err(DeriveError::Closed); }
        if self.parent_revoked { return Err(DeriveError::ParentRevoked); }
        if rev != self.current { return Err(DeriveError::Stale { current: self.current }); }
        testable.map_err(DeriveError::NotTestable)?;
        let done = self.steps.iter().filter(|s| s.state == "done").count() + self.pending.len();
        if done >= self.limits.max_steps { return Err(DeriveError::StepLimit(self.limits.max_steps)); }
        let text = &self.revs[rev];
        let input = match range {
            None => text.to_string(),
            Some((a, b)) => {
                if a == b { return Err(DeriveError::EmptySelection); }
                if a > b || b > text.len() || !text.is_char_boundary(a) || !text.is_char_boundary(b) || !cluster_edge(text, a) || !cluster_edge(text, b) { return Err(DeriveError::BadRange); }
                text[a..b].to_string()
            }
        };
        if self.held_bytes() + input.len() * 2 > self.limits.max_bytes { return Err(DeriveError::MemoryLimit); }
        self.pending.insert(run_id.clone(), Pending { rev, range, cancelled: false });
        self.steps.push(Step { run_id: run_id.clone(), install: install.into(), from_rev: rev, to_rev: None, state: "running" });
        Ok(DerivedRun { run_id, parent_run: self.parent_run.clone(), parent_rev: rev, input, temporary: self.temporary, may_write_back: false, grants: vec![], run_ms: self.limits.run_ms })
    }

    pub fn cancel(&mut self, run_id: &str) {
        if let Some(p) = self.pending.get_mut(run_id) { p.cancelled = true; }
        self.mark(run_id, "cancelled", None);
    }
    fn mark(&mut self, run_id: &str, state: &'static str, to: Option<usize>) {
        if let Some(s) = self.steps.iter_mut().rev().find(|s| s.run_id == run_id) { if s.state == "running" { s.state = state; s.to_rev = to; } }
    }

    /// The run's answer. A whole-result step becomes the next revision at once (if the result
    /// it was made on is still current); a partial one becomes a candidate to look at.
    pub fn finish(&mut self, run_id: &str, out: Result<String, String>) -> Result<Finished, DeriveError> {
        if self.closed { return Err(DeriveError::Closed); }
        let Some(p) = self.pending.remove(run_id) else { return Err(DeriveError::UnknownRun) };
        if p.cancelled { return Err(DeriveError::Cancelled); }
        let output = match out { Ok(o) => o, Err(code) => { self.mark(run_id, "failed", None); return Ok(Finished::Failed(code)); } };
        match p.range {
            None => {
                if p.rev != self.current { self.mark(run_id, "stale", None); return Err(DeriveError::Stale { current: self.current }); }
                let r = self.push(Arc::from(output.as_str()))?;
                self.mark(run_id, "done", Some(r));
                Ok(Finished::Revision(r))
            }
            Some((a, b)) => {
                let base = &self.revs[p.rev];
                let text: Arc<str> = Arc::from(format!("{}{}{}", &base[..a], output, &base[b..]).as_str());
                if self.held_bytes() + text.len() + output.len() > self.limits.max_bytes { self.mark(run_id, "failed", None); return Err(DeriveError::MemoryLimit); }
                let id = self.candidates.len();
                self.candidates.push(Candidate { id, run_id: run_id.into(), base_rev: p.rev, range: (a, b), output, text });
                self.mark(run_id, "candidate", None);
                Ok(Finished::Candidate { id, stale: p.rev != self.current })
            }
        }
    }

    /// P40-03/05: the user applies a candidate. Only onto the revision it was made on.
    pub fn apply(&mut self, id: usize) -> Result<usize, DeriveError> {
        if self.closed { return Err(DeriveError::Closed); }
        let c = self.candidates.get(id).cloned().ok_or(DeriveError::UnknownRun)?;
        if c.base_rev != self.current { return Err(DeriveError::Stale { current: self.current }); }
        let r = self.push(c.text.clone())?;
        if let Some(s) = self.steps.iter_mut().rev().find(|s| s.run_id == c.run_id) { s.state = "done"; s.to_rev = Some(r); }
        self.candidates.retain(|x| x.id != id);
        Ok(r)
    }

    /// P40-04/P41-03: back to the revision before the last applied change (this window only).
    pub fn undo(&mut self) -> Result<usize, DeriveError> {
        if self.closed { return Err(DeriveError::Closed); }
        if self.current == 0 { return Err(DeriveError::BadRange); }
        self.current -= 1;
        Ok(self.current)
    }

    /// Releases every text; later answers are dropped.
    pub fn close(&mut self) { self.closed = true; self.revs.clear(); self.revs.push(Arc::from("")); self.candidates.clear(); self.pending.clear(); }
}

/// A selection edge may not split what is shown as one character: not inside CRLF, not next
/// to a zero-width joiner, and not before a combining mark, a variation selector or a skin
/// tone modifier.
pub fn cluster_edge(t: &str, at: usize) -> bool {
    if at == 0 || at == t.len() { return true; }
    let before = t[..at].chars().next_back().unwrap();
    let after = t[at..].chars().next().unwrap();
    if before == '\r' && after == '\n' { return false; }
    if before == '\u{200D}' || after == '\u{200D}' { return false; }
    let joins = |c: char| matches!(c as u32, 0x300..=0x36F | 0x1AB0..=0x1AFF | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F);
    !joins(after)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finished { Revision(usize), Candidate { id: usize, stale: bool }, Failed(String) }
