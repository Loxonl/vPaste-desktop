//! P32 (研究 01): named presets of one script — "另存为常用动作".
//!
//! - A preset belongs to one install identity and keeps only overrides the user chose
//!   explicitly, of non-sensitive `boolean` and `choice` fields. `false` is a value; a key that
//!   is absent is "not set" (P32-02). Free text, secrets, form answers, accounts, addresses,
//!   paths, bodies and grants are refused: the manifest's field type decides, never the key.
//! - The script's own settings and the presets are stored apart. A start merges the current
//!   settings with one preset's overrides, validates with the same rules as any start
//!   (`cs_contract::settings::resolve`) and freezes the result once, with each value's source
//!   (P32-03). A preset never changes the script or its output contract.
//! - A version change keeps a preset only when every override still provably means the same
//!   (same key, type, label, and the chosen option still offered); otherwise only that preset
//!   is set to "需要检查" with its reasons. Nothing falls back silently; another source or a
//!   reinstall never inherits (new install identity, P32-05).
use crate::{j, jcs, opt, Error, InstallRef, Personal};
use cs_contract::json::Json;
use cs_contract::settings::resolve;
use rusqlite::params;

pub const NAME_MAX: usize = 40;

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub id: i64,
    pub install: String,
    pub name: String,
    pub overrides: Json,
    /// Settings revision (P10-04 digest) the overrides were saved against.
    pub basis: String,
    pub revision: i64,
    /// "ok" or "check".
    pub state: String,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetError {
    Off,
    Unavailable,
    /// The script has no boolean or choice field: the entry is hidden (P32-01).
    NothingToSave,
    EmptyName,
    NameTooLong,
    DuplicateName,
    /// A key the manifest does not declare.
    UnknownKey(String),
    /// A field whose type a preset may not keep (text, number, secret…).
    NotAllowed(String),
    /// A value that does not fit the field (wrong type, option not offered).
    BadValue(String),
    NotFound,
    /// Saved by another writer meanwhile: read again.
    Stale,
    /// The preset needs checking after a version change; it cannot run until reselected.
    NeedsCheck(Vec<String>),
    /// The merged values fail the start validation.
    Invalid(String),
    Store(String),
}
impl From<Error> for PresetError {
    fn from(e: Error) -> Self { match e { Error::Off => PresetError::Off, Error::Unavailable => PresetError::Unavailable, Error::Store(s) => PresetError::Store(s) } }
}
impl From<rusqlite::Error> for PresetError { fn from(e: rusqlite::Error) -> Self { PresetError::Store(e.to_string()) } }
impl PresetError {
    pub fn text(&self) -> String {
        match self {
            PresetError::Off => "常用动作未开启".into(),
            PresetError::Unavailable => "个人资料暂不可用".into(),
            PresetError::NothingToSave => "这个脚本没有可保存的开关或选项".into(),
            PresetError::EmptyName => "请填写名称".into(),
            PresetError::NameTooLong => format!("名称最多 {NAME_MAX} 个字"),
            PresetError::DuplicateName => "已有同名常用动作".into(),
            PresetError::UnknownKey(k) => format!("脚本没有设置项 {k}"),
            PresetError::NotAllowed(k) => format!("{k} 不能保存到常用动作（只保存开关和选项）"),
            PresetError::BadValue(k) => format!("{k} 的值不符合脚本声明"),
            PresetError::NotFound => "找不到这个常用动作".into(),
            PresetError::Stale => "常用动作已在别处修改，请重新打开".into(),
            PresetError::NeedsCheck(r) => format!("需要检查：{}", r.join("；")),
            PresetError::Invalid(k) => format!("合并后的设置不合规：{k}"),
            PresetError::Store(_) => "保存失败，原有常用动作未改变".into(),
        }
    }
}

fn fields(m: &Json) -> &[Json] { m.get("settings").and_then(Json::as_arr).unwrap_or(&[]) }
fn s<'a>(v: &'a Json, k: &str) -> &'a str { v.get(k).and_then(Json::as_str).unwrap_or("") }
fn field<'a>(m: &'a Json, key: &str) -> Option<&'a Json> { fields(m).iter().find(|f| s(f, "key") == key) }

/// The kinds a preset may keep: explicit, non-sensitive switches and choices.
fn keepable(f: &Json) -> bool { matches!(s(f, "type"), "boolean" | "choice") }

/// Whether "另存为常用动作" is offered for this manifest.
pub fn available(m: &Json) -> bool { fields(m).iter().any(keepable) }

/// The settings revision a preset is saved against (same digest as the settings store).
pub fn basis(m: &Json) -> String { cs_store::settings::revision(m) }

/// P32-02: check one override object against the manifest.
pub fn check_overrides(m: &Json, o: &Json) -> Result<(), PresetError> {
    let Some(kv) = o.as_obj() else { return Err(PresetError::BadValue("(整体)".into())) };
    for (k, v) in kv {
        let f = field(m, k).ok_or_else(|| PresetError::UnknownKey(k.clone()))?;
        if !keepable(f) { return Err(PresetError::NotAllowed(k.clone())); }
        let fits = match s(f, "type") {
            "boolean" => v.as_bool().is_some(),
            "choice" => v.as_str().map(|x| f.get("options").and_then(Json::as_arr).unwrap_or(&[]).iter().any(|o| o.as_str() == Some(x))).unwrap_or(false),
            _ => false,
        };
        if !fits { return Err(PresetError::BadValue(k.clone())); }
    }
    Ok(())
}

fn name_ok(name: &str) -> Result<String, PresetError> {
    let n = name.trim();
    if n.is_empty() { return Err(PresetError::EmptyName); }
    if n.chars().count() > NAME_MAX { return Err(PresetError::NameTooLong); }
    Ok(n.to_string())
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Preset> {
    let reason: Option<String> = r.get(8)?;
    Ok(Preset { id: r.get(0)?, install: r.get(1)?, name: r.get(2)?, overrides: j(&r.get::<_, String>(3)?), basis: r.get(4)?, revision: r.get(5)?,
        state: r.get(6)?, reasons: reason.map(|x| x.split('\n').filter(|l| !l.is_empty()).map(String::from).collect()).unwrap_or_default() })
}
const COLS: &str = "id, install, name, overrides, basis, revision, state, created, reason";

/// The effective values of one start, frozen: (values for ctx.settings, [(key, source)]).
#[derive(Clone, Debug, PartialEq)]
pub struct Frozen { pub values: Json, pub sources: Vec<(String, &'static str)>, pub preset: Option<(i64, i64)> }

impl Personal {
    fn presets_on(&self) -> Result<(), PresetError> { if self.on.presets { Ok(()) } else { Err(PresetError::Off) } }

    pub fn preset_create(&mut self, who: &InstallRef, m: &Json, name: &str, overrides: &Json) -> Result<i64, PresetError> {
        self.presets_on()?;
        if !available(m) { return Err(PresetError::NothingToSave); }
        let name = name_ok(name)?;
        check_overrides(m, overrides)?;
        let now = self.tick();
        let r = self.conn.execute("INSERT INTO pl_presets(install, script_id, origin, name, overrides, basis, revision, state, created, updated) VALUES (?1,?2,?3,?4,?5,?6,1,'ok',?7,?7)",
            params![who.install, who.script_id, who.origin, name, jcs(overrides), basis(m), now]);
        match r {
            Ok(_) => Ok(self.conn.last_insert_rowid()),
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => Err(PresetError::DuplicateName),
            Err(e) => Err(e.into()),
        }
    }
    pub fn preset(&self, id: i64) -> Result<Preset, PresetError> {
        opt(self.conn.query_row(&format!("SELECT {COLS} FROM pl_presets WHERE id=?1"), [id], row))?.ok_or(PresetError::NotFound)
    }
    pub fn presets(&self, install: &str) -> Result<Vec<Preset>, PresetError> {
        let mut st = self.conn.prepare(&format!("SELECT {COLS} FROM pl_presets WHERE install=?1 ORDER BY id"))?;
        let v = st.query_map([install], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }
    /// Copy under a new name (the copy is a new preset with its own id and revision 1).
    pub fn preset_copy(&mut self, id: i64, name: &str, who: &InstallRef, m: &Json) -> Result<i64, PresetError> {
        let p = self.preset(id)?;
        if p.install != who.install { return Err(PresetError::NotFound); }
        self.preset_create(who, m, name, &p.overrides)
    }
    /// Compare-and-set on the revision the editor read (a second window's save wins, this one
    /// is told to read again).
    fn update(&mut self, id: i64, expect: i64, set: &str, args: &[&dyn rusqlite::ToSql]) -> Result<(), PresetError> {
        self.presets_on()?;
        let now = self.tick();
        let mut all: Vec<&dyn rusqlite::ToSql> = args.to_vec();
        all.push(&now); all.push(&id); all.push(&expect);
        let n = self.conn.execute(&format!("UPDATE pl_presets SET {set}, revision=revision+1, updated=?{} WHERE id=?{} AND revision=?{}", args.len() + 1, args.len() + 2, args.len() + 3), all.as_slice());
        match n {
            Ok(1) => Ok(()),
            Ok(_) => if self.preset(id).is_ok() { Err(PresetError::Stale) } else { Err(PresetError::NotFound) },
            Err(rusqlite::Error::SqliteFailure(e, _)) if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => Err(PresetError::DuplicateName),
            Err(e) => Err(e.into()),
        }
    }
    pub fn preset_rename(&mut self, id: i64, expect: i64, name: &str) -> Result<(), PresetError> {
        let n = name_ok(name)?;
        self.update(id, expect, "name=?1", &[&n])
    }
    /// Editing re-checks against the manifest and makes the preset "ok" against it again.
    pub fn preset_edit(&mut self, id: i64, expect: i64, m: &Json, overrides: &Json) -> Result<(), PresetError> {
        check_overrides(m, overrides)?;
        let (o, b) = (jcs(overrides), basis(m));
        self.update(id, expect, "overrides=?1, basis=?2, state='ok', reason=NULL", &[&o, &b])
    }
    /// "恢复默认": drop the overrides (one key, or all), keeping the preset itself.
    pub fn preset_restore(&mut self, id: i64, expect: i64, key: Option<&str>) -> Result<(), PresetError> {
        let p = self.preset(id)?;
        let kept: Vec<(String, Json)> = match key { None => vec![], Some(k) => p.overrides.as_obj().unwrap_or(&[]).iter().filter(|(x, _)| x != k).cloned().collect() };
        let o = jcs(&Json::Obj(kept));
        self.update(id, expect, "overrides=?1", &[&o])
    }
    /// Delete one preset only: the script, its settings, history and other presets stay.
    /// Returns the run ids that were holding it (they keep their frozen copy).
    pub fn preset_delete(&mut self, id: i64) -> Result<(), PresetError> {
        self.presets_on()?;
        let n = self.conn.execute("DELETE FROM pl_presets WHERE id=?1", [id])?;
        self.conn.execute("DELETE FROM pl_items WHERE kind='preset' AND ref=?1", [id.to_string()])?;
        self.conn.execute("DELETE FROM pl_bindings WHERE target_kind='preset' AND target=?1", [id.to_string()])?;
        if n == 0 { return Err(PresetError::NotFound); }
        Ok(())
    }

    /// P32-03: merge and freeze once. `saved` are the script's own ordinary settings (what the
    /// settings store would export), `m` the active manifest.
    pub fn freeze(&self, m: &Json, saved: &Json, preset: Option<i64>, who: &InstallRef) -> Result<Frozen, PresetError> {
        let p = match preset { Some(id) => Some(self.preset(id)?), None => None };
        if let Some(p) = &p {
            if p.install != who.install { return Err(PresetError::NotFound); }
            if p.state != "ok" || p.basis != basis(m) { return Err(PresetError::NeedsCheck(if p.reasons.is_empty() { vec!["脚本设置已变化".into()] } else { p.reasons.clone() })); }
            check_overrides(m, &p.overrides)?;
        }
        let mut merged: Vec<(String, Json)> = saved.as_obj().unwrap_or(&[]).to_vec();
        let mut sources: Vec<(String, &'static str)> = merged.iter().map(|(k, _)| (k.clone(), "saved")).collect();
        if let Some(p) = &p {
            for (k, v) in p.overrides.as_obj().unwrap_or(&[]) {
                match merged.iter_mut().find(|(x, _)| x == k) { Some(e) => e.1 = v.clone(), None => merged.push((k.clone(), v.clone())) }
                match sources.iter_mut().find(|(x, _)| x == k) { Some(e) => e.1 = "preset", None => sources.push((k.clone(), "preset")) }
            }
        }
        let values = resolve(fields(m), &Json::Obj(merged)).map_err(|e| PresetError::Invalid(format!("{e:?}")))?;
        for (k, _) in values.as_obj().unwrap_or(&[]) { if !sources.iter().any(|(x, _)| x == k) { sources.push((k.clone(), "default")); } }
        sources.sort();
        Ok(Frozen { values, sources, preset: p.map(|p| (p.id, p.revision)) })
    }

    /// P32-05: after a version change of this install, mark only the presets whose overrides
    /// cannot be shown to mean the same; return (id, reasons) of those.
    pub fn presets_on_version(&mut self, install: &str, old: &Json, new: &Json) -> Result<Vec<(i64, Vec<String>)>, PresetError> {
        let mut out = Vec::new();
        for p in self.presets(install)? {
            let r = compatibility(old, new, &p.overrides);
            if r.is_empty() {
                self.conn.execute("UPDATE pl_presets SET basis=?1 WHERE id=?2", params![basis(new), p.id])?;
            } else {
                self.conn.execute("UPDATE pl_presets SET state='check', reason=?1 WHERE id=?2", params![r.join("\n"), p.id])?;
                out.push((p.id, r));
            }
        }
        Ok(out)
    }
}

/// Why each override may no longer mean the same in `new` (empty: provably the same).
pub fn compatibility(old: &Json, new: &Json, overrides: &Json) -> Vec<String> {
    let mut r = Vec::new();
    for (k, v) in overrides.as_obj().unwrap_or(&[]) {
        let (Some(a), b) = (field(old, k), field(new, k)) else { r.push(format!("{k}：旧版本没有这一项")); continue };
        let Some(b) = b else { r.push(format!("{k}：新版本移除了这一项")); continue };
        if s(a, "type") != s(b, "type") { r.push(format!("{k}：类型从 {} 变为 {}", s(a, "type"), s(b, "type"))); continue; }
        if s(a, "label") != s(b, "label") { r.push(format!("{k}：用途说明从“{}”变为“{}”", s(a, "label"), s(b, "label"))); continue; }
        if s(b, "type") == "choice" {
            let offered = b.get("options").and_then(Json::as_arr).unwrap_or(&[]).iter().any(|o| o.as_str() == v.as_str());
            if !offered { r.push(format!("{k}：新版本不再提供选项 {}", v.as_str().unwrap_or(""))); }
        }
    }
    r
}
