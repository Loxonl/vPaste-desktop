//! P35 (研究 04): "我的样例": hand-written invented inputs with the result the user expects.
//!
//! A sample belongs to the user and to one install identity (plus an optional preset of that
//! install); a package update never rewrites it, and the author's own built-in samples are
//! kept apart (they come from the package, never from this table). Samples are never taken
//! from a selection, history or a temporary task: the only way in is the user typing them.
//! Comparison is exact (empty text, trailing newline, spaces and Unicode code points all
//! count). Replacing an expectation needs the receipt of a result the user has looked at.
use crate::{opt, Error, InstallRef, Personal};
use cs_contract::json::Json;
use rusqlite::params;

pub const NAME_MAX: usize = 40;
/// A sample's input or expectation, in bytes (hand-written text only).
pub const TEXT_MAX: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample { pub id: i64, pub install: String, pub script_id: String, pub preset: Option<i64>, pub name: String, pub input: String, pub expected: String, pub revision: i64 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SampleError { Off, NotFound, Stale, EmptyName, NameTooLong, TooLong, DuplicateName, NotViewed, Store(String) }
impl From<rusqlite::Error> for SampleError { fn from(e: rusqlite::Error) -> Self { SampleError::Store(e.to_string()) } }
impl From<Error> for SampleError { fn from(e: Error) -> Self { match e { Error::Off => SampleError::Off, Error::Store(s) => SampleError::Store(s), Error::Unavailable => SampleError::Off } } }
impl SampleError {
    pub fn text(&self) -> String {
        match self {
            SampleError::Off => "“我的样例”未开启".into(),
            SampleError::NotFound => "这个样例已不存在".into(),
            SampleError::Stale => "样例已在别处修改，已重新读取".into(),
            SampleError::EmptyName => "请给样例起个名字".into(),
            SampleError::NameTooLong => format!("名字最多 {NAME_MAX} 个字"),
            SampleError::TooLong => format!("输入或预期最多 {} KB", TEXT_MAX / 1024),
            SampleError::DuplicateName => "这个脚本已有同名样例".into(),
            SampleError::NotViewed => "先查看这次的结果，再决定是否用它替换预期".into(),
            SampleError::Store(_) => "本机记录没能写入，样例未保存".into(),
        }
    }
}

/// Why a script cannot be tested with samples (P35-02). Only local, deterministic text to
/// text scripts with nothing outside the sandbox qualify.
pub fn testable(m: &Json) -> Result<(), String> {
    let strs = |k: &str| m.get(k).and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str).map(str::to_string).collect::<Vec<_>>();
    if !strs("input").iter().any(|s| s == "text") { return Err("只能测试处理文字的脚本".into()); }
    let perms: Vec<String> = m.get("permissions").and_then(Json::as_arr).unwrap_or(&[]).iter()
        .map(|p| p.as_str().or_else(|| p.get("op").and_then(Json::as_str)).or_else(|| p.get("service").and_then(Json::as_str)).unwrap_or("?").to_string())
        // "ui" (asking the user during the run) is allowed: a sample run answers nothing, so a
        // script that asks ends as an error instead of waiting.
        .filter(|p| p != "ui").collect();
    if !perms.is_empty() { return Err(format!("脚本需要{}，样例里不能使用", perms.iter().map(|p| perm_label(p)).collect::<Vec<_>>().join("、"))); }
    match m.get("output").and_then(Json::as_str) {
        Some("copyText") | Some("replaceText") | Some("panel") => {}
        _ => return Err("只能测试产出文字的脚本".into()),
    }

    if !m.get("dependencies").and_then(Json::as_arr).unwrap_or(&[]).is_empty() { return Err("脚本依赖本机工具，样例里不能使用".into()); }
    if m.get("tier").and_then(Json::as_str) != Some("normal") { return Err("高权限脚本不能用样例测试".into()); }
    for f in m.get("settings").and_then(Json::as_arr).unwrap_or(&[]) {
        if f.get("type").and_then(Json::as_str) == Some("secret") { return Err("脚本要求填写凭据，样例里不能使用".into()); }
    }
    Ok(())
}
fn perm_label(p: &str) -> String {
    match p.split('.').next().unwrap_or("") {
        "mail" => "发送邮件".into(), "process" | "net" => "外部服务".into(), "file" | "files" => "读写文件".into(), "tool" => "本机工具".into(),
        "credential" | "secret" => "凭据".into(), _ => format!("未知能力 {p}"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// Output differs: where (1-based line and column, in characters) and what kind.
    Differs { line: usize, column: usize, kind: DiffKind, expected_len: usize, got_len: usize },
    Failed(String),
    Timeout,
    /// The preset no longer fits this version (P32 compatibility reasons).
    Incompatible(Vec<String>),
    Untestable(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind { TrailingNewline, Whitespace, Unicode, Missing, Extra, Text }
impl DiffKind {
    pub fn text(self) -> &'static str {
        match self {
            DiffKind::TrailingNewline => "只差结尾换行",
            DiffKind::Whitespace => "只差空格或空行",
            DiffKind::Unicode => "看起来相同，但字符编码不同（例如组合字符或全角半角）",
            DiffKind::Missing => "结果比预期短",
            DiffKind::Extra => "结果比预期多出内容",
            DiffKind::Text => "文字不同",
        }
    }
}
impl Verdict {
    pub fn label(&self) -> &'static str {
        match self {
            Verdict::Pass => "通过", Verdict::Differs { .. } => "输出不同", Verdict::Failed(_) => "执行出错", Verdict::Timeout => "超时",
            Verdict::Incompatible(_) => "配置不兼容", Verdict::Untestable(_) => "不可测试",
        }
    }
}

/// Exact comparison, with the first difference located.
pub fn compare(expected: &str, got: &str) -> Verdict {
    if expected == got { return Verdict::Pass; }
    let (e, g): (Vec<char>, Vec<char>) = (expected.chars().collect(), got.chars().collect());
    let at = e.iter().zip(&g).take_while(|(a, b)| a == b).count();
    let (mut line, mut column) = (1, 1);
    for c in &e[..at] { if *c == '\n' { line += 1; column = 1 } else { column += 1 } }
    let kind = if expected.trim_end_matches('\n') == got.trim_end_matches('\n') { DiffKind::TrailingNewline }
        else if squash(expected) == squash(got) { DiffKind::Whitespace }
        else if fold(expected) == fold(got) { DiffKind::Unicode }
        else if at == g.len() { DiffKind::Missing }
        else if at == e.len() { DiffKind::Extra }
        else { DiffKind::Text };
    Verdict::Differs { line, column, kind, expected_len: e.len(), got_len: g.len() }
}
fn squash(s: &str) -> String { s.chars().filter(|c| !c.is_whitespace()).collect() }
/// Drops combining marks and maps fullwidth ASCII forms, so "same looking" texts compare equal.
fn fold(s: &str) -> String {
    s.chars().filter(|c| !matches!(*c as u32, 0x300..=0x36F | 0x200B..=0x200D | 0xFEFF)).map(|c| match c as u32 {
        0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c), 0x3000 => ' ', _ => c,
    }).collect::<String>().chars().map(|c| match c { 'é' => 'e', 'è' => 'e', 'á' => 'a', 'à' => 'a', 'ü' => 'u', 'ö' => 'o', _ => c }).collect()
}

/// The repair hint (P35-05). By default only the structure of the failures; the invented
/// sample texts are added only when the user has previewed the hint and chose to include them.
/// Never sent anywhere by the host.
pub fn fix_hint(script: &str, results: &[(&Sample, &Verdict)], include_samples: bool) -> String {
    let mut out = format!("脚本“{script}”的样例检查：{} 个未通过\n", results.iter().filter(|(_, v)| **v != Verdict::Pass).count());
    for (s, v) in results {
        if **v == Verdict::Pass { continue; }
        out += &match v {
            Verdict::Differs { line, column, kind, expected_len, got_len } => format!("- {}：{}，第 {line} 行第 {column} 列起；预期 {expected_len} 字，结果 {got_len} 字\n", s.name, kind.text()),
            other => format!("- {}：{}\n", s.name, other.label()),
        };
        if include_samples { out += &format!("  输入（虚构）：{:?}\n  预期：{:?}\n", s.input, s.expected); }
    }
    out
}

/// What the user saw: the result of one run of one sample revision. Only this lets them
/// replace the expectation, and only with exactly this text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Viewed { pub sample: i64, pub revision: i64, pub output: String }

const COLS: &str = "id, install, script_id, preset, name, input, expected, revision";
fn row(r: &rusqlite::Row) -> rusqlite::Result<Sample> {
    Ok(Sample { id: r.get(0)?, install: r.get(1)?, script_id: r.get(2)?, preset: r.get(3)?, name: r.get(4)?, input: r.get(5)?, expected: r.get(6)?, revision: r.get(7)? })
}
fn name_ok(n: &str) -> Result<String, SampleError> {
    let n = n.trim();
    if n.is_empty() { return Err(SampleError::EmptyName); }
    if n.chars().count() > NAME_MAX { return Err(SampleError::NameTooLong); }
    Ok(n.to_string())
}
fn size_ok(a: &str, b: &str) -> Result<(), SampleError> { if a.len() > TEXT_MAX || b.len() > TEXT_MAX { Err(SampleError::TooLong) } else { Ok(()) } }

impl Personal {
    fn samples_on(&self) -> Result<(), SampleError> { if self.on.samples { Ok(()) } else { Err(SampleError::Off) } }
    /// The user typed a new sample (invented input and the expected result).
    pub fn sample_create(&mut self, who: &InstallRef, preset: Option<i64>, name: &str, input: &str, expected: &str) -> Result<i64, SampleError> {
        self.samples_on()?;
        let name = name_ok(name)?;
        size_ok(input, expected)?;
        if self.samples(&who.install)?.iter().any(|s| s.name == name) { return Err(SampleError::DuplicateName); }
        let now = self.tick();
        self.conn.execute("INSERT INTO pl_samples(install, script_id, origin, preset, name, input, expected, revision, created, updated) VALUES (?1,?2,?3,?4,?5,?6,?7,1,?8,?8)",
            params![who.install, who.script_id, who.origin, preset, name, input, expected, now])?;
        Ok(self.conn.last_insert_rowid())
    }
    pub fn sample(&self, id: i64) -> Result<Sample, SampleError> {
        opt(self.conn.query_row(&format!("SELECT {COLS} FROM pl_samples WHERE id=?1"), [id], row)).map_err(SampleError::from)?.ok_or(SampleError::NotFound)
    }
    pub fn samples(&self, install: &str) -> Result<Vec<Sample>, SampleError> {
        let mut st = self.conn.prepare(&format!("SELECT {COLS} FROM pl_samples WHERE install=?1 ORDER BY id"))?;
        let v = st.query_map([install], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }
    /// Edit name, input and expectation together (compare-and-set on the revision read).
    pub fn sample_edit(&mut self, id: i64, expect: i64, name: &str, input: &str, expected: &str, preset: Option<i64>) -> Result<(), SampleError> {
        self.samples_on()?;
        let name = name_ok(name)?;
        size_ok(input, expected)?;
        let s = self.sample(id)?;
        if self.samples(&s.install)?.iter().any(|x| x.id != id && x.name == name) { return Err(SampleError::DuplicateName); }
        let now = self.tick();
        let n = self.conn.execute("UPDATE pl_samples SET name=?1, input=?2, expected=?3, preset=?4, revision=revision+1, updated=?5 WHERE id=?6 AND revision=?7",
            params![name, input, expected, preset, now, id, expect])?;
        if n == 0 { return Err(SampleError::Stale); }
        Ok(())
    }
    pub fn sample_copy(&mut self, id: i64, name: &str, who: &InstallRef) -> Result<i64, SampleError> {
        let s = self.sample(id)?;
        if s.install != who.install { return Err(SampleError::NotFound); }
        self.sample_create(who, s.preset, name, &s.input, &s.expected)
    }
    pub fn sample_delete(&mut self, id: i64) -> Result<(), SampleError> {
        self.samples_on()?;
        if self.conn.execute("DELETE FROM pl_samples WHERE id=?1", [id])? == 0 { return Err(SampleError::NotFound); }
        Ok(())
    }
    /// P35-05: replace the expectation with a result the user has looked at, and only that one.
    pub fn sample_accept(&mut self, v: &Viewed) -> Result<(), SampleError> {
        self.samples_on()?;
        let s = self.sample(v.sample)?;
        if s.revision != v.revision { return Err(SampleError::Stale); }
        size_ok(&s.input, &v.output)?;
        let now = self.tick();
        let n = self.conn.execute("UPDATE pl_samples SET expected=?1, revision=revision+1, updated=?2 WHERE id=?3 AND revision=?4", params![v.output, now, v.sample, v.revision])?;
        if n == 0 { return Err(SampleError::Stale); }
        Ok(())
    }
}

/// A sample as the UI shows it (no identity beyond the install key).
pub fn to_json(s: &Sample) -> Json {
    Json::obj(vec![("id", Json::Int(s.id)), ("name", Json::str(&s.name)), ("input", Json::str(&s.input)), ("expected", Json::str(&s.expected)),
        ("preset", s.preset.map(Json::Int).unwrap_or(Json::Null)), ("revision", Json::Int(s.revision))])
}
pub fn verdict_json(v: &Verdict) -> Json {
    let mut kv = vec![("state", Json::str(v.label()))];
    match v {
        Verdict::Differs { line, column, kind, expected_len, got_len } => kv.extend([("line", Json::Int(*line as i64)), ("column", Json::Int(*column as i64)),
            ("kind", Json::str(kind.text())), ("expectedLen", Json::Int(*expected_len as i64)), ("gotLen", Json::Int(*got_len as i64))]),
        Verdict::Failed(c) => kv.push(("code", Json::str(c))),
        Verdict::Incompatible(r) => kv.push(("reasons", Json::Arr(r.iter().map(Json::str).collect()))),
        Verdict::Untestable(r) => kv.push(("reason", Json::str(r))),
        _ => {}
    }
    Json::obj(kv)
}
