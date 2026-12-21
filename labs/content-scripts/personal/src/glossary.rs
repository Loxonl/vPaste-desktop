//! P42 (研究 A10): the user's glossaries (word lists and mapping tables), managed by the host.
//!
//! Rules of the first prototype: literal keys, case-sensitive, left to right, at each position
//! the longest key wins, one pass, a replacement is never matched again. Empty and duplicate
//! keys are errors; an explicitly empty value means "delete this text" and is flagged. No
//! regular expressions, no templates. Limits on entries, lengths, total size and output growth
//! refuse the whole operation (never a partial replacement).
//!
//! Glossaries are bound by stable id to a tool (install identity) or a preset; a run freezes
//! the bound revisions when it starts. The host's own "按词表替换" action uses them; scripts
//! get nothing (no enumeration, no write, no path).
//!
//! P47 (decision 2026-12-19): the first version keeps it that way. There is no glossary.read,
//! and no glossary travels in settings, the start frame or any log. A continued step
//! ("继续处理") gets only the text the user chose, with no glossary, binding or capability, and
//! no glossary is applied to its output. Script-readable glossaries are excluded from the first
//! version (P42-05 stays recorded as partial).
use crate::{jcs, opt, Personal};
use cs_contract::json::{parse, Json, ParseOptions};
use rusqlite::params;

pub const MAX_ENTRIES: usize = 500;
pub const KEY_MAX: usize = 200;
pub const VALUE_MAX: usize = 1_000;
pub const TOTAL_MAX: usize = 64 * 1024;
pub const NAME_MAX: usize = 40;
/// The output may grow to at most input × 4 + 64 KiB.
pub fn growth_limit(input: usize) -> usize { input.saturating_mul(4) + 64 * 1024 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry { pub from: String, pub to: String }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glossary { pub id: i64, pub name: String, pub entries: Vec<Entry>, pub revision: i64 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GlossaryError {
    Off, NotFound, Stale, EmptyName, NameTooLong, DuplicateName,
    EmptyKey(usize), DuplicateKey(String), KeyTooLong(usize), ValueTooLong(usize), TooManyEntries, TooLarge,
    /// Replacing would grow the text past the limit: nothing replaced.
    Growth { limit: usize },
    Store(String),
}
impl From<rusqlite::Error> for GlossaryError { fn from(e: rusqlite::Error) -> Self { GlossaryError::Store(e.to_string()) } }
impl From<crate::Error> for GlossaryError { fn from(e: crate::Error) -> Self { match e { crate::Error::Store(s) => GlossaryError::Store(s), _ => GlossaryError::Off } } }
impl GlossaryError {
    pub fn text(&self) -> String {
        match self {
            GlossaryError::Off => "词表未开启".into(),
            GlossaryError::NotFound => "这个词表已不存在".into(),
            GlossaryError::Stale => "词表已在别处修改，已重新读取".into(),
            GlossaryError::EmptyName => "请给词表起个名字".into(),
            GlossaryError::NameTooLong => format!("名字最多 {NAME_MAX} 个字"),
            GlossaryError::DuplicateName => "已有同名词表".into(),
            GlossaryError::EmptyKey(i) => format!("第 {} 条的原文为空", i + 1),
            GlossaryError::DuplicateKey(k) => format!("原文“{k}”重复出现"),
            GlossaryError::KeyTooLong(i) => format!("第 {} 条的原文超过 {KEY_MAX} 个字", i + 1),
            GlossaryError::ValueTooLong(i) => format!("第 {} 条的替换为超过 {VALUE_MAX} 个字", i + 1),
            GlossaryError::TooManyEntries => format!("一个词表最多 {MAX_ENTRIES} 条"),
            GlossaryError::TooLarge => format!("词表总大小超过 {} KB", TOTAL_MAX / 1024),
            GlossaryError::Growth { .. } => "替换后文字增长过多，已停止，原文未改动".into(),
            GlossaryError::Store(_) => "本机记录没能写入，词表未保存".into(),
        }
    }
}

/// Checks a whole table; returns the keys whose value is explicitly empty (deletions).
pub fn validate(entries: &[Entry]) -> Result<Vec<String>, GlossaryError> {
    if entries.len() > MAX_ENTRIES { return Err(GlossaryError::TooManyEntries); }
    let mut total = 0;
    let mut seen = std::collections::BTreeSet::new();
    let mut deletes = vec![];
    for (i, e) in entries.iter().enumerate() {
        if e.from.is_empty() { return Err(GlossaryError::EmptyKey(i)); }
        if e.from.chars().count() > KEY_MAX { return Err(GlossaryError::KeyTooLong(i)); }
        if e.to.chars().count() > VALUE_MAX { return Err(GlossaryError::ValueTooLong(i)); }
        if !seen.insert(e.from.as_str()) { return Err(GlossaryError::DuplicateKey(e.from.clone())); }
        if e.to.is_empty() { deletes.push(e.from.clone()); }
        total += e.from.len() + e.to.len();
    }
    if total > TOTAL_MAX { return Err(GlossaryError::TooLarge); }
    Ok(deletes)
}

/// One pass, longest key at each position, never re-matching a replacement. All or nothing.
pub fn replace(entries: &[Entry], text: &str) -> Result<(String, usize), GlossaryError> {
    validate(entries)?;
    let mut keys: Vec<&Entry> = entries.iter().collect();
    keys.sort_by(|a, b| b.from.len().cmp(&a.from.len()));
    let limit = growth_limit(text.len());
    let (mut out, mut n, mut i) = (String::with_capacity(text.len()), 0, 0);
    while i < text.len() {
        let rest = &text[i..];
        if let Some(e) = keys.iter().find(|e| rest.starts_with(e.from.as_str())) {
            out.push_str(&e.to);
            i += e.from.len();
            n += 1;
        } else {
            let c = rest.chars().next().unwrap();
            out.push(c);
            i += c.len_utf8();
        }
        if out.len() > limit { return Err(GlossaryError::Growth { limit }); }
    }
    Ok((out, n))
}

fn entries_json(es: &[Entry]) -> String { jcs(&Json::Arr(es.iter().map(|e| Json::Arr(vec![Json::str(&e.from), Json::str(&e.to)])).collect())) }
fn entries_from(t: &str) -> Vec<Entry> {
    parse(t, &ParseOptions::WIRE).ok().and_then(|j| j.as_arr().map(|a| a.to_vec())).unwrap_or_default().iter()
        .filter_map(|p| p.as_arr().and_then(|x| Some(Entry { from: x.first()?.as_str()?.into(), to: x.get(1)?.as_str()?.into() }))).collect()
}
fn name_ok(n: &str) -> Result<String, GlossaryError> {
    let n = n.trim();
    if n.is_empty() { return Err(GlossaryError::EmptyName); }
    if n.chars().count() > NAME_MAX { return Err(GlossaryError::NameTooLong); }
    Ok(n.into())
}

/// A binding target: a tool (its install identity) or one preset.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target { Tool(String), Preset(i64) }
impl Target {
    fn kind(&self) -> &'static str { match self { Target::Tool(_) => "tool", Target::Preset(_) => "preset" } }
    fn key(&self) -> String { match self { Target::Tool(i) => i.clone(), Target::Preset(p) => p.to_string() } }
    fn from(kind: &str, key: &str) -> Option<Target> { match kind { "tool" => Some(Target::Tool(key.into())), "preset" => key.parse().ok().map(Target::Preset), _ => None } }
}

/// What a run gets at its start: the bound glossaries, each at the revision it had then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frozen { pub glossaries: Vec<(i64, i64, Vec<Entry>)> }
impl Frozen {
    /// The host action on a run's text output: every frozen glossary in turn (all or nothing).
    pub fn apply(&self, text: &str) -> Result<(String, usize), GlossaryError> {
        let (mut t, mut n) = (text.to_string(), 0);
        for (_, _, es) in &self.glossaries { let (x, k) = replace(es, &t)?; t = x; n += k; }
        Ok((t, n))
    }
}

impl Personal {
    fn glossary_on(&self) -> Result<(), GlossaryError> { if self.on.glossary { Ok(()) } else { Err(GlossaryError::Off) } }
    pub fn glossary_create(&mut self, name: &str, entries: &[Entry]) -> Result<i64, GlossaryError> {
        self.glossary_on()?;
        let name = name_ok(name)?;
        validate(entries)?;
        let now = self.tick();
        match self.conn.execute("INSERT INTO pl_glossaries(name, entries, revision, updated) VALUES (?1,?2,1,?3)", params![name, entries_json(entries), now]) {
            Ok(_) => Ok(self.conn.last_insert_rowid()),
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => Err(GlossaryError::DuplicateName),
            Err(e) => Err(e.into()),
        }
    }
    pub fn glossary(&self, id: i64) -> Result<Glossary, GlossaryError> {
        opt(self.conn.query_row("SELECT id, name, entries, revision FROM pl_glossaries WHERE id=?1", [id],
            |r| Ok(Glossary { id: r.get(0)?, name: r.get(1)?, entries: entries_from(&r.get::<_, String>(2)?), revision: r.get(3)? })))?.ok_or(GlossaryError::NotFound)
    }
    pub fn glossaries(&self) -> Result<Vec<Glossary>, GlossaryError> {
        let mut st = self.conn.prepare("SELECT id, name, entries, revision FROM pl_glossaries ORDER BY id")?;
        let v = st.query_map([], |r| Ok(Glossary { id: r.get(0)?, name: r.get(1)?, entries: entries_from(&r.get::<_, String>(2)?), revision: r.get(3)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }
    /// Search by name, key or value (literal, case-insensitive for finding only).
    pub fn glossary_search(&self, q: &str) -> Result<Vec<Glossary>, GlossaryError> {
        let q = q.to_lowercase();
        Ok(self.glossaries()?.into_iter().filter(|g| g.name.to_lowercase().contains(&q) || g.entries.iter().any(|e| e.from.to_lowercase().contains(&q) || e.to.to_lowercase().contains(&q))).collect())
    }
    pub fn glossary_edit(&mut self, id: i64, expect: i64, name: &str, entries: &[Entry]) -> Result<(), GlossaryError> {
        self.glossary_on()?;
        let name = name_ok(name)?;
        validate(entries)?;
        let now = self.tick();
        let n = match self.conn.execute("UPDATE pl_glossaries SET name=?1, entries=?2, revision=revision+1, updated=?3 WHERE id=?4 AND revision=?5", params![name, entries_json(entries), now, id, expect]) {
            Ok(n) => n,
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => return Err(GlossaryError::DuplicateName),
            Err(e) => return Err(e.into()),
        };
        if n == 0 { self.glossary(id)?; return Err(GlossaryError::Stale); }
        Ok(())
    }
    pub fn glossary_copy(&mut self, id: i64, name: &str) -> Result<i64, GlossaryError> { let g = self.glossary(id)?; self.glossary_create(name, &g.entries) }
    /// What deleting would affect (shown before the delete).
    pub fn glossary_bindings(&self, id: i64) -> Result<Vec<Target>, GlossaryError> {
        let mut st = self.conn.prepare("SELECT target_kind, target FROM pl_bindings WHERE glossary=?1 ORDER BY target_kind, target")?;
        let v = st.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v.iter().filter_map(|(k, t)| Target::from(k, t)).collect())
    }
    /// Deletes the glossary and its bindings in one transaction; `expect_bindings` must be what
    /// the user was shown (a binding added since makes it stale).
    pub fn glossary_delete(&mut self, id: i64, expect_bindings: &[Target]) -> Result<(), GlossaryError> {
        self.glossary_on()?;
        if self.glossary_bindings(id)? != expect_bindings { return Err(GlossaryError::Stale); }
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM pl_bindings WHERE glossary=?1", [id])?;
        if tx.execute("DELETE FROM pl_glossaries WHERE id=?1", [id])? == 0 { return Err(GlossaryError::NotFound); }
        tx.commit()?;
        Ok(())
    }
    pub fn glossary_bind(&mut self, id: i64, t: &Target) -> Result<(), GlossaryError> {
        self.glossary_on()?;
        self.glossary(id)?;
        self.conn.execute("INSERT OR IGNORE INTO pl_bindings(glossary, target_kind, target) VALUES (?1,?2,?3)", params![id, t.kind(), t.key()])?;
        Ok(())
    }
    pub fn glossary_unbind(&mut self, id: i64, t: &Target) -> Result<(), GlossaryError> {
        self.glossary_on()?;
        self.conn.execute("DELETE FROM pl_bindings WHERE glossary=?1 AND target_kind=?2 AND target=?3", params![id, t.kind(), t.key()])?;
        Ok(())
    }
    /// The glossaries bound to a tool and, if given, to the preset used: frozen for one run.
    pub fn glossary_freeze(&self, install: &str, preset: Option<i64>) -> Result<Frozen, GlossaryError> {
        let mut ids: Vec<i64> = vec![];
        let mut st = self.conn.prepare("SELECT glossary FROM pl_bindings WHERE (target_kind='tool' AND target=?1) OR (target_kind='preset' AND target=?2) ORDER BY glossary")?;
        for r in st.query_map(params![install, preset.map(|p| p.to_string()).unwrap_or_default()], |r| r.get::<_, i64>(0))? { let g = r?; if !ids.contains(&g) { ids.push(g); } }
        let mut out = vec![];
        for id in ids { let g = self.glossary(id)?; out.push((g.id, g.revision, g.entries)); }
        Ok(Frozen { glossaries: out })
    }
}

/// P47: the one line a window shows after the host replaced text with the user's glossaries.
pub fn applied_notice(n: usize) -> String {
    format!("已按词表替换 {n} 处。替换后的文字可能含有你写进词表的私人信息，复制或分享前请留意")
}

pub fn e(from: &str, to: &str) -> Entry { Entry { from: from.into(), to: to.into() } }
