//! Work order 25: per-script settings and credential references (K2, F3).
//!
//! - Ordinary values are stored per script identity together with the settings revision
//!   (a digest of the settings and permission declarations) they were saved against.
//! - Credentials are never stored here. A secret field only has a *reference*: the one
//!   service it is bound to, the use it was bound for, and an opaque account handle that a
//!   platform keychain would resolve. The value itself never reaches the script either.
//! - On update, a removed option or a changed type demands a new choice; a default is never
//!   applied silently in its place. A binding whose type, use, service or account changed
//!   becomes "needs rebind".
//! - Every declared service is a required capability: a missing binding blocks the start
//!   with CAPABILITY_MISSING even if its secret field is optional.
//! - Export carries ordinary values only.
//! - P10-04: values and bindings are kept per script key: the manifest id, or the local
//!   install identity plus id when the host scopes the manifest with `for_install` (two
//!   installs of one id never share; a reinstall starts empty, A18). Each switch to a new
//!   settings revision keeps the previous revision's values as a snapshot, so a rollback gets
//!   that version's own values back (11-library "独立配置快照"); bindings are never revived.
//!   A migration is one transaction; a storage error or a damaged row blocks the start with
//!   STORE_FAILED instead of crashing, and a failed write leaves the last complete state.

use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_contract::settings::{resolve, Resolve};
use cs_contract::sha256_hex;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

const SCHEMA: &str = r#"
PRAGMA journal_mode=WAL;
CREATE TABLE IF NOT EXISTS script_settings(
  script_id TEXT PRIMARY KEY,
  revision TEXT NOT NULL,
  declaration TEXT NOT NULL,
  ordinary TEXT NOT NULL,
  reselect TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS script_settings_previous(
  script_id TEXT PRIMARY KEY,
  revision TEXT NOT NULL,
  declaration TEXT NOT NULL,
  ordinary TEXT NOT NULL,
  reselect TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS credential_refs(
  script_id TEXT NOT NULL,
  key TEXT NOT NULL,
  service TEXT NOT NULL,
  purpose TEXT NOT NULL,
  account_ref TEXT NOT NULL,
  needs_rebind INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(script_id, key)
);
"#;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CredStatus { Configured, NotConfigured, NeedsRebind }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// Required ordinary value missing: "go to settings".
    Missing(String),
    /// A stored choice was removed or the field type changed: the user must pick again.
    Reselect(String),
    Invalid(String),
    /// A declared service has no usable binding.
    Capability(String),
    /// P10-04: the settings could not be read or written (damaged row, storage error).
    Store(String),
}
impl Blocked {
    pub fn code(&self) -> Option<Code> {
        match self { Blocked::Capability(_) => Some(Code::CapabilityMissing), Blocked::Store(_) => Some(Code::StoreFailed), _ => None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveError { Undeclared(String), Secret(String), Invalid(String), Reselect(String), Store(String) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindError { NotSecret(String), NoService(String), SharedAcrossServices(String) }

fn fields(m: &Json) -> &[Json] { m.get("settings").and_then(Json::as_arr).unwrap_or(&[]) }
fn field<'a>(m: &'a Json, key: &str) -> Option<&'a Json> { fields(m).iter().find(|f| f.get("key").and_then(Json::as_str) == Some(key)) }
fn ty(f: &Json) -> &str { f.get("type").and_then(Json::as_str).unwrap_or("") }

/// (credential key, service, purpose) for every permission that names a credential.
fn uses(m: &Json) -> Vec<(String, String, String)> {
    m.get("permissions").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|p| {
        let key = p.get("credential")?.as_str()?.to_string();
        let service = p.get("service")?.as_str()?.to_string();
        let purpose = format!("{}|{}", p.get("op")?.as_str()?, encode_jcs(p.get("types").unwrap_or(&Json::Null)));
        Some((key, service, purpose))
    }).collect()
}

/// Settings revision: digest of the declarations that decide what a stored value means.
pub fn revision(m: &Json) -> String {
    let d = Json::Obj(vec![
        ("permissions".into(), m.get("permissions").cloned().unwrap_or(Json::Arr(vec![]))),
        ("settings".into(), m.get("settings").cloned().unwrap_or(Json::Arr(vec![]))),
    ]);
    sha256_hex(encode_jcs(&d).as_bytes())
}

fn value_fits(f: &Json, v: &Json) -> bool {
    match ty(f) {
        "text" => v.as_str().is_some(),
        "boolean" => v.as_bool().is_some(),
        "choice" => v.as_str().map(|s| f.get("options").and_then(Json::as_arr).unwrap_or(&[]).iter().any(|o| o.as_str() == Some(s))).unwrap_or(false),
        _ => false,
    }
}

fn obj_entries(v: &Json) -> Vec<(String, Json)> { v.as_obj().map(|o| o.to_vec()).unwrap_or_default() }
fn arr_strings(v: &Json) -> Vec<String> { v.as_arr().unwrap_or(&[]).iter().filter_map(|s| s.as_str().map(String::from)).collect() }
fn to_arr(v: &[String]) -> Json { Json::Arr(v.iter().map(|s| Json::str(s.clone())).collect()) }

/// Host-side scope: the same manifest, keyed to one local install identity. The marker is not
/// a manifest field a package can carry (the package parser refuses unknown keys).
pub const INSTALL_SCOPE: &str = "$install";
pub fn for_install(m: &Json, install: &str) -> Json {
    let mut kv: Vec<(String, Json)> = m.as_obj().unwrap_or(&[]).iter().filter(|(k, _)| k != INSTALL_SCOPE).cloned().collect();
    kv.push((INSTALL_SCOPE.into(), Json::str(install)));
    Json::Obj(kv)
}
fn script_id(m: &Json) -> &str { m.get("id").and_then(Json::as_str).unwrap() }
/// The storage key: `install/id` when scoped, else the id.
pub fn key_of(m: &Json) -> String {
    match m.get(INSTALL_SCOPE).and_then(Json::as_str) { Some(i) => format!("{i}/{}", script_id(m)), None => script_id(m).to_string() }
}

pub struct SettingsStore { pub conn: Connection }

#[derive(Clone)]
struct Row { revision: String, declaration: Json, ordinary: Vec<(String, Json)>, reselect: Vec<String> }

enum Fault { Damaged(String), Sql(String) }
impl Fault { fn text(self) -> String { match self { Fault::Damaged(s) | Fault::Sql(s) => s } } }
fn sql(e: rusqlite::Error) -> Fault { Fault::Sql(format!("settings storage: {e}")) }

impl SettingsStore {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        Ok(SettingsStore { conn })
    }

    fn row_in(&self, table: &str, key: &str) -> Result<Option<Row>, Fault> {
        let raw = self.conn.query_row(&format!("SELECT revision, declaration, ordinary, reselect FROM {table} WHERE script_id=?1"), [key], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        }).optional().map_err(sql)?;
        let Some((rev, d, o, sel)) = raw else { return Ok(None) };
        let damaged = || Fault::Damaged(format!("damaged settings row for {key}"));
        let declaration = parse(&d, &ParseOptions::MANIFEST).map_err(|_| damaged())?;
        let ordinary = parse(&o, &ParseOptions::MANIFEST).map_err(|_| damaged())?;
        let reselect = parse(&sel, &ParseOptions::MANIFEST).map_err(|_| damaged())?;
        if ordinary.as_obj().is_none() || reselect.as_arr().is_none() { return Err(damaged()); }
        Ok(Some(Row { revision: rev, declaration, ordinary: obj_entries(&ordinary), reselect: arr_strings(&reselect) }))
    }
    fn row(&self, key: &str) -> Result<Option<Row>, Fault> { self.row_in("script_settings", key) }

    fn put_in(&self, table: &str, key: &str, r: &Row) -> Result<(), Fault> {
        self.conn.execute(
            &format!("INSERT INTO {table}(script_id, revision, declaration, ordinary, reselect) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(script_id) DO UPDATE SET revision=?2, declaration=?3, ordinary=?4, reselect=?5"),
            params![key, r.revision, encode_jcs(&r.declaration), encode_jcs(&Json::Obj(r.ordinary.clone())), encode_jcs(&to_arr(&r.reselect))],
        ).map_err(sql)?;
        Ok(())
    }
    fn row_for(m: &Json, ordinary: Vec<(String, Json)>, reselect: Vec<String>) -> Row {
        let declaration = Json::Obj(vec![
            ("permissions".into(), m.get("permissions").cloned().unwrap_or(Json::Arr(vec![]))),
            ("settings".into(), m.get("settings").cloned().unwrap_or(Json::Arr(vec![]))),
        ]);
        Row { revision: revision(m), declaration, ordinary, reselect }
    }

    /// Store what the user entered in the generated controls. Secrets are refused here:
    /// they go to the platform keychain and only `bind` records a reference. One save is
    /// all or nothing; a damaged stored row is replaced (that is the repair).
    pub fn save(&self, m: &Json, values: &Json) -> Result<(), SaveError> {
        let key = key_of(m);
        let row = match self.try_migrate(m) {
            Ok(_) => self.row(&key).map_err(|f| SaveError::Store(f.text()))?,
            Err(Fault::Damaged(_)) => None,
            Err(f) => return Err(SaveError::Store(f.text())),
        };
        let mut ordinary = row.as_ref().map(|r| r.ordinary.clone()).unwrap_or_default();
        let mut reselect = row.map(|r| r.reselect).unwrap_or_default();
        for (k, v) in obj_entries(values) {
            let f = field(m, &k).ok_or_else(|| SaveError::Undeclared(k.clone()))?;
            if ty(f) == "secret" { return Err(SaveError::Secret(k)); }
            if !value_fits(f, &v) { return Err(if ty(f) == "choice" { SaveError::Reselect(k) } else { SaveError::Invalid(k) }); }
            ordinary.retain(|(x, _)| x != &k);
            ordinary.push((k.clone(), v));
            reselect.retain(|x| x != &k);
        }
        ordinary.sort_by(|a, b| a.0.cmp(&b.0));
        self.put_in("script_settings", &key, &Self::row_for(m, ordinary, reselect)).map_err(|f| SaveError::Store(f.text()))
    }

    /// Bring stored values and bindings in line with a new declaration (script update or
    /// rollback). Returns the keys that now need a new choice.
    pub fn migrate(&self, m: &Json) -> Result<Vec<String>, String> { self.try_migrate(m).map_err(Fault::text) }

    fn try_migrate(&self, m: &Json) -> Result<Vec<String>, Fault> {
        let key = key_of(m);
        let Some(cur) = self.row(&key)? else { return Ok(Vec::new()) };
        let rev = revision(m);
        if cur.revision == rev { return Ok(cur.reselect); }
        // Rollback (or forward again): the snapshot saved under this very revision is that
        // version's own state. Otherwise carry what still fits from the current values.
        let prev = match self.row_in("script_settings_previous", &key) { Ok(p) => p, Err(Fault::Damaged(_)) => None, Err(f) => return Err(f) };
        let (ordinary, reselect) = match prev {
            Some(p) if p.revision == rev => (p.ordinary, p.reselect),
            _ => {
                let mut ordinary = Vec::new();
                let mut reselect: Vec<String> = cur.reselect.iter().filter(|k| field(m, k).map(|f| ty(f) != "secret").unwrap_or(false)).cloned().collect();
                for (k, v) in &cur.ordinary {
                    let Some(new) = field(m, k) else { continue }; // field removed: value dropped
                    let old_ty = field(&cur.declaration, k).map(ty).unwrap_or("");
                    if ty(new) == "secret" { continue; }
                    if ty(new) != old_ty || !value_fits(new, v) {
                        if !reselect.contains(k) { reselect.push(k.clone()); }
                        continue;
                    }
                    ordinary.push((k.clone(), v.clone()));
                }
                (ordinary, reselect)
            }
        };
        let tx = self.conn.unchecked_transaction().map_err(sql)?;
        // Bindings: the reference survives only if the field is still a secret used for
        // the same service and purpose. A rollback never re-arms one.
        let now = uses(m);
        let refs: Vec<(String, String, String)> = {
            let mut stmt = self.conn.prepare("SELECT key, service, purpose FROM credential_refs WHERE script_id=?1").map_err(sql)?;
            let rows = stmt.query_map([&key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql)?;
            rows.collect::<rusqlite::Result<Vec<_>>>().map_err(sql)?
        };
        for (k, service, purpose) in refs {
            let still = field(m, &k).map(|f| ty(f) == "secret").unwrap_or(false) && now.iter().any(|(nk, ns, np)| nk == &k && ns == &service && np == &purpose);
            if !still { self.conn.execute("UPDATE credential_refs SET needs_rebind=1 WHERE script_id=?1 AND key=?2", params![key, k]).map_err(sql)?; }
        }
        self.put_in("script_settings_previous", &key, &cur)?;
        self.put_in("script_settings", &key, &Self::row_for(m, ordinary, reselect.clone()))?;
        tx.commit().map_err(sql)?;
        Ok(reselect)
    }

    /// Bind a secret field to one account of the one service that uses it.
    pub fn bind(&self, m: &Json, key: &str, account_ref: &str) -> Result<(), BindError> {
        let id = key_of(m);
        match field(m, key) { Some(f) if ty(f) == "secret" => {}, _ => return Err(BindError::NotSecret(key.into())) }
        let us: Vec<_> = uses(m).into_iter().filter(|(k, _, _)| k == key).collect();
        let Some((_, service, purpose)) = us.first().cloned() else { return Err(BindError::NoService(key.into())) };
        if us.iter().any(|(_, s, _)| s != &service) { return Err(BindError::SharedAcrossServices(key.into())); }
        self.conn.execute(
            "INSERT INTO credential_refs(script_id, key, service, purpose, account_ref, needs_rebind) VALUES(?1,?2,?3,?4,?5,0)
             ON CONFLICT(script_id, key) DO UPDATE SET service=?3, purpose=?4, account_ref=?5, needs_rebind=0",
            params![id, key, service, purpose, account_ref],
        ).unwrap();
        Ok(())
    }

    /// The account behind a binding changed (re-authorised, removed, switched in the
    /// keychain). The host never switches accounts by itself. `script_id` is `key_of(m)`.
    pub fn account_changed(&self, script_id: &str, key: &str) {
        self.conn.execute("UPDATE credential_refs SET needs_rebind=1 WHERE script_id=?1 AND key=?2", params![script_id, key]).unwrap();
    }

    pub fn status(&self, m: &Json, key: &str) -> CredStatus {
        let id = key_of(m);
        let _ = self.try_migrate(m);
        match self.conn.query_row("SELECT needs_rebind FROM credential_refs WHERE script_id=?1 AND key=?2", params![id, key], |r| r.get::<_, i64>(0)).optional().ok().flatten() {
            None => CredStatus::NotConfigured,
            Some(0) => CredStatus::Configured,
            Some(_) => CredStatus::NeedsRebind,
        }
    }

    /// `ctx.settings` for a start: ordinary values only, after migration and capability
    /// checks. Any error means zero starts.
    pub fn project(&self, m: &Json) -> Result<Json, Blocked> {
        let key = key_of(m);
        let reselect = self.try_migrate(m).map_err(|f| Blocked::Store(f.text()))?;
        if let Some(k) = fields(m).iter().filter_map(|f| f.get("key").and_then(Json::as_str)).find(|k| reselect.iter().any(|r| r == k)) {
            return Err(Blocked::Reselect(k.into()));
        }
        for (key, _, _) in uses(m) {
            if self.status(m, &key) != CredStatus::Configured { return Err(Blocked::Capability(key)); }
        }
        let stored = self.row(&key).map_err(|f| Blocked::Store(f.text()))?.map(|r| Json::Obj(r.ordinary)).unwrap_or(Json::Obj(vec![]));
        resolve(fields(m), &stored).map_err(|e| match e { Resolve::Missing(k) => Blocked::Missing(k), Resolve::Reselect(k) => Blocked::Reselect(k), Resolve::Invalid(k) => Blocked::Invalid(k) })
    }

    /// Copying a script or sharing its configuration: ordinary values only, under the
    /// script id (never the local install identity).
    pub fn export(&self, m: &Json) -> Json {
        let _ = self.try_migrate(m);
        let ordinary = self.row(&key_of(m)).ok().flatten().map(|r| r.ordinary).unwrap_or_default();
        Json::Obj(vec![
            ("id".into(), Json::str(script_id(m))),
            ("settings".into(), Json::Obj(ordinary)),
            ("settingsRevision".into(), Json::str(revision(m))),
        ])
    }

    /// "清除设置": this script's values and snapshot only.
    pub fn clear(&self, m: &Json) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for t in ["script_settings", "script_settings_previous"] { tx.execute(&format!("DELETE FROM {t} WHERE script_id=?1"), [key_of(m)])?; }
        tx.commit()
    }
    /// "解绑凭据": every reference of this script; the keychain entry is the platform's.
    pub fn unbind(&self, m: &Json) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM credential_refs WHERE script_id=?1", [key_of(m)]).map(|_| ())
    }
    /// "移除脚本": values, snapshot and references, together.
    pub fn forget(&self, m: &Json) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for t in ["script_settings", "script_settings_previous", "credential_refs"] { tx.execute(&format!("DELETE FROM {t} WHERE script_id=?1"), [key_of(m)])?; }
        tx.commit()
    }
}
