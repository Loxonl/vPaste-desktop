//! P43 (研究 A11): "数据与存储" for one installed script: what is kept, how big it is
//! logically, what is shared, and the clean-ups. Sizes are the bytes of the stored values
//! (no physical disk figures are claimed). A shared glossary is listed under every tool that
//! uses it but counted once, in the shared total. Credentials are binding states only (the
//! secrets are in the system keychain, not measured here). There is no script cache API, so
//! there is no script cache to clear.
//!
//! Every clean-up is planned first (objects, recoverable or not) and carried out only with the
//! plan the user saw; a change in between makes it stale. Runs in flight keep the values they
//! froze at their start. Uninstalling can keep personal data as "unbound"; it comes back only
//! to the same identity, by the user's choice, never to a stranger with the same name or id.
use crate::{jcs, InstallRef, Personal};
use cs_contract::json::Json;
use rusqlite::params;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item { pub category: &'static str, pub count: usize, pub bytes: Option<usize>, pub note: String }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory { pub items: Vec<Item>, pub own_bytes: usize, pub shared: Vec<(i64, String, usize, usize)> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { ResetSettings, UnbindCredentials, DeletePresets, DeleteSamples, UnbindGlossaries, ClearCache }
impl Action {
    pub fn label(self) -> &'static str {
        match self { Action::ResetSettings => "重置普通设置", Action::UnbindCredentials => "解绑凭据", Action::DeletePresets => "删除常用动作",
            Action::DeleteSamples => "删除我的样例", Action::UnbindGlossaries => "解除词表绑定", Action::ClearCache => "清除缓存" }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan { pub action: Action, pub objects: Vec<String>, pub recoverable: bool, pub in_flight: usize, pub token: String }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CleanError { Stale(Plan), Failed(String), Off }

fn has_table(c: &rusqlite::Connection, t: &str) -> bool {
    c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1", [t], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
}

impl Personal {
    fn settings_key(&self, who: &InstallRef) -> String { format!("{}/{}", who.install, who.script_id) }

    pub fn inventory(&self, who: &InstallRef) -> Result<Inventory, crate::Error> {
        let c = &self.conn;
        let key = self.settings_key(who);
        let mut items = vec![];
        let (n, b): (usize, usize) = if has_table(c, "script_settings") {
            c.query_row("SELECT count(*), coalesce(sum(length(CAST(ordinary AS BLOB))),0) FROM script_settings WHERE script_id=?1", [&key], |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize)))?
        } else { (0, 0) };
        items.push(Item { category: "普通设置", count: n, bytes: Some(b), note: if n == 0 { "未保存，使用脚本默认值".into() } else { "只含普通值，不含凭据".into() } });
        let (pn, pb): (i64, i64) = c.query_row("SELECT count(*), coalesce(sum(length(CAST(name AS BLOB)) + length(CAST(overrides AS BLOB))),0) FROM pl_presets WHERE install=?1", [&who.install], |r| Ok((r.get(0)?, r.get(1)?)))?;
        items.push(Item { category: "常用动作", count: pn as usize, bytes: Some(pb as usize), note: String::new() });
        let (sn, sb): (i64, i64) = c.query_row("SELECT count(*), coalesce(sum(length(CAST(name AS BLOB)) + length(CAST(input AS BLOB)) + length(CAST(expected AS BLOB))),0) FROM pl_samples WHERE install=?1", [&who.install], |r| Ok((r.get(0)?, r.get(1)?)))?;
        items.push(Item { category: "我的样例", count: sn as usize, bytes: Some(sb as usize), note: String::new() });
        let shared = self.shared_glossaries(who)?;
        items.push(Item { category: "词表引用", count: shared.len(), bytes: None, note: if shared.is_empty() { "无".into() } else { "词表可被多个工具共用，大小只在“共享”里计一次".into() } });
        items.push(Item { category: "缓存", count: 0, bytes: Some(0), note: "无：本轮没有脚本缓存，也不新增缓存接口".into() });
        let creds: Vec<(String, i64)> = if has_table(c, "credential_refs") {
            let mut st = c.prepare("SELECT key, needs_rebind FROM credential_refs WHERE script_id=?1 ORDER BY key")?;
            let v = st.query_map([&key], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?; v
        } else { vec![] };
        items.push(Item { category: "凭据绑定", count: creds.len(), bytes: None,
            note: if creds.is_empty() { "未绑定".into() } else { format!("{}；凭据本身在系统钥匙串，不计量", creds.iter().map(|(k, r)| format!("{k}：{}", if *r != 0 { "需重新绑定" } else { "已绑定" })).collect::<Vec<_>>().join("、")) } });
        let own = items.iter().filter_map(|i| i.bytes).sum();
        Ok(Inventory { items, own_bytes: own, shared })
    }

    /// Glossaries bound to this tool or its presets: (id, name, bytes, other bindings).
    fn shared_glossaries(&self, who: &InstallRef) -> Result<Vec<(i64, String, usize, usize)>, crate::Error> {
        let mut st = self.conn.prepare("SELECT DISTINCT g.id, g.name, length(CAST(g.name AS BLOB)) + length(CAST(g.entries AS BLOB)) FROM pl_glossaries g JOIN pl_bindings b ON b.glossary=g.id
            WHERE (b.target_kind='tool' AND b.target=?1) OR (b.target_kind='preset' AND b.target IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?1)) ORDER BY g.id")?;
        let gs = st.query_map([&who.install], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? as usize)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = vec![];
        for (id, name, bytes) in gs {
            let total: i64 = self.conn.query_row("SELECT count(*) FROM pl_bindings WHERE glossary=?1", [id], |r| r.get(0))?;
            let mine: i64 = self.conn.query_row("SELECT count(*) FROM pl_bindings WHERE glossary=?1 AND ((target_kind='tool' AND target=?2) OR (target_kind='preset' AND target IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?2)))", params![id, who.install], |r| r.get(0))?;
            out.push((id, name, bytes, (total - mine) as usize));
        }
        Ok(out)
    }

    fn objects(&self, who: &InstallRef, a: Action) -> Result<(Vec<String>, bool), crate::Error> {
        let names = |sql: &str| -> Result<Vec<String>, crate::Error> {
            let mut st = self.conn.prepare(sql)?; let v = st.query_map([&who.install], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?; Ok(v)
        };
        Ok(match a {
            Action::ResetSettings => (if has_table(&self.conn, "script_settings") { let k = self.settings_key(who); let n: i64 = self.conn.query_row("SELECT count(*) FROM script_settings WHERE script_id=?1", [&k], |r| r.get(0))?; if n > 0 { vec!["普通设置".into()] } else { vec![] } } else { vec![] }, false),
            Action::UnbindCredentials => (if has_table(&self.conn, "credential_refs") { let k = self.settings_key(who); let mut st = self.conn.prepare("SELECT key FROM credential_refs WHERE script_id=?1 ORDER BY key")?; let v = st.query_map([&k], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?; v.into_iter().map(|k| format!("凭据 {k}")).collect() } else { vec![] }, false),
            Action::DeletePresets => (names("SELECT '常用动作“' || name || '”' FROM pl_presets WHERE install=?1 ORDER BY id")?, false),
            Action::DeleteSamples => (names("SELECT '样例“' || name || '”' FROM pl_samples WHERE install=?1 ORDER BY id")?, false),
            Action::UnbindGlossaries => (self.shared_glossaries(who)?.into_iter().map(|(_, n, _, _)| format!("词表“{n}”的绑定（词表本身保留）")).collect(), true),
            Action::ClearCache => (vec![], true),
        })
    }

    /// The plan the user is shown. `in_flight`: runs of this tool still running (they keep
    /// what they froze at their start).
    pub fn clean_plan(&self, who: &InstallRef, a: Action, in_flight: usize) -> Result<Plan, crate::Error> {
        let (objects, recoverable) = self.objects(who, a)?;
        let token = cs_contract::sha256_hex(jcs(&Json::Arr(objects.iter().map(Json::str).collect())).as_bytes());
        Ok(Plan { action: a, objects, recoverable, in_flight, token })
    }

    /// Carry out exactly the plan the user confirmed. `fail` (tests) makes the transaction fail
    /// after its first statement: nothing changes and the error says so.
    pub fn clean(&mut self, who: &InstallRef, p: &Plan, fail: bool) -> Result<usize, CleanError> {
        if !self.on.data_view { return Err(CleanError::Off); }
        let now = self.clean_plan(who, p.action, p.in_flight).map_err(|e| CleanError::Failed(format!("{e:?}")))?;
        if now.token != p.token { return Err(CleanError::Stale(now)); }
        let key = self.settings_key(who);
        let f = |e: rusqlite::Error| CleanError::Failed(e.to_string());
        let tx = self.conn.unchecked_transaction().map_err(f)?;
        let n = match p.action {
            Action::ResetSettings => { let mut n = 0; for t in ["script_settings", "script_settings_previous"] { if has_table(&tx, t) { n += tx.execute(&format!("DELETE FROM {t} WHERE script_id=?1"), [&key]).map_err(f)?; } } n }
            Action::UnbindCredentials => if has_table(&tx, "credential_refs") { tx.execute("DELETE FROM credential_refs WHERE script_id=?1", [&key]).map_err(f)? } else { 0 },
            Action::DeletePresets => {
                tx.execute("DELETE FROM pl_bindings WHERE target_kind='preset' AND target IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?1)", [&who.install]).map_err(f)?;
                tx.execute("DELETE FROM pl_items WHERE kind='preset' AND ref IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?1)", [&who.install]).map_err(f)?;
                // Samples that used a deleted preset fall back to the defaults (kept, not deleted).
                tx.execute("UPDATE pl_samples SET preset=NULL, revision=revision+1 WHERE install=?1 AND preset IS NOT NULL", [&who.install]).map_err(f)?;
                tx.execute("DELETE FROM pl_presets WHERE install=?1", [&who.install]).map_err(f)?
            }
            Action::DeleteSamples => tx.execute("DELETE FROM pl_samples WHERE install=?1", [&who.install]).map_err(f)?,
            Action::UnbindGlossaries => tx.execute("DELETE FROM pl_bindings WHERE (target_kind='tool' AND target=?1) OR (target_kind='preset' AND target IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?1))", [&who.install]).map_err(f)?,
            Action::ClearCache => 0,
        };
        if fail { return Err(CleanError::Failed("injected".into())); } // tx dropped: rolled back
        tx.commit().map_err(f)?;
        Ok(n)
    }

    /// P43-04: uninstall. With `keep`, presets, samples, order rows and glossary bindings
    /// become one unbound bundle remembering the former identity; without, they are deleted.
    pub fn uninstall(&mut self, who: &InstallRef, keep: bool) -> Result<Option<i64>, crate::Error> {
        let tx = self.conn.unchecked_transaction()?;
        let mut bundle = None;
        if keep {
            let presets: Vec<Json> = { let mut st = tx.prepare("SELECT id, name, overrides, basis FROM pl_presets WHERE install=?1 ORDER BY id")?;
                let v = st.query_map([&who.install], |r| Ok(Json::Arr(vec![Json::Int(r.get(0)?), Json::str(r.get::<_, String>(1)?), Json::str(r.get::<_, String>(2)?), Json::str(r.get::<_, String>(3)?)])))?.collect::<rusqlite::Result<Vec<_>>>()?; v };
            let samples: Vec<Json> = { let mut st = tx.prepare("SELECT name, input, expected, preset FROM pl_samples WHERE install=?1 ORDER BY id")?;
                let v = st.query_map([&who.install], |r| Ok(Json::Arr(vec![Json::str(r.get::<_, String>(0)?), Json::str(r.get::<_, String>(1)?), Json::str(r.get::<_, String>(2)?), r.get::<_, Option<i64>>(3)?.map(Json::Int).unwrap_or(Json::Null)])))?.collect::<rusqlite::Result<Vec<_>>>()?; v };
            let globs: Vec<Json> = { let mut st = tx.prepare("SELECT glossary, target_kind, target FROM pl_bindings WHERE (target_kind='tool' AND target=?1) OR (target_kind='preset' AND target IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?1))")?;
                let v = st.query_map([&who.install], |r| Ok(Json::Arr(vec![Json::Int(r.get(0)?), Json::str(r.get::<_, String>(1)?), Json::str(r.get::<_, String>(2)?)])))?.collect::<rusqlite::Result<Vec<_>>>()?; v };
            let body = Json::obj(vec![("presets", Json::Arr(presets)), ("samples", Json::Arr(samples)), ("glossaries", Json::Arr(globs))]);
            let now = self.now + 1;
            tx.execute("INSERT INTO pl_unbound(former_install, script_id, origin, digest, kind, body, since) VALUES (?1,?2,?3,?4,'bundle',?5,?6)",
                params![who.install, who.script_id, who.origin, who.digest, jcs(&body), now])?;
            bundle = Some(tx.last_insert_rowid());
        }
        tx.execute("DELETE FROM pl_bindings WHERE (target_kind='tool' AND target=?1) OR (target_kind='preset' AND target IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?1))", [&who.install])?;
        tx.execute("DELETE FROM pl_items WHERE (kind='script' AND ref=?1) OR (kind='preset' AND ref IN (SELECT CAST(id AS TEXT) FROM pl_presets WHERE install=?1))", [&who.install])?;
        tx.execute("DELETE FROM pl_samples WHERE install=?1", [&who.install])?;
        tx.execute("DELETE FROM pl_presets WHERE install=?1", [&who.install])?;
        if has_table(&tx, "script_settings") { for t in ["script_settings", "script_settings_previous", "credential_refs"] { tx.execute(&format!("DELETE FROM {t} WHERE script_id=?1"), [format!("{}/{}", who.install, who.script_id)])?; } }
        tx.commit()?;
        self.now += 1;
        Ok(bundle)
    }

    /// Unbound bundles a new install may be offered (same script id; the user still chooses).
    pub fn unbound_for(&self, script_id: &str) -> Result<Vec<(i64, String, String, String)>, crate::Error> {
        let mut st = self.conn.prepare("SELECT id, former_install, origin, digest FROM pl_unbound WHERE script_id=?1 AND kind='bundle' ORDER BY id")?;
        let v = st.query_map([script_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    }

    /// The user chose to relink `bundle` to the new install `to`. Only the same source: a
    /// curated source by id, a local script by its code (or with the user's word that changed
    /// code is still theirs), an unverified one only by identical code.
    pub fn relink(&mut self, bundle: i64, to: &InstallRef, user_confirms_changed_code: bool) -> Result<(usize, usize), RelinkError> {
        let (sid, origin, digest, body): (String, String, String, String) = self.conn.query_row("SELECT script_id, origin, digest, body FROM pl_unbound WHERE id=?1", [bundle], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|_| RelinkError::NotFound)?;
        if sid != to.script_id || origin != to.origin { return Err(RelinkError::OtherSource); }
        let same_code = digest == to.digest;
        match origin.as_str() {
            o if o.starts_with("curated:") => {}
            "local" => if !same_code && !user_confirms_changed_code { return Err(RelinkError::NeedsConfirmation); },
            _ => if !same_code { return Err(RelinkError::OtherSource); },
        }
        let b = cs_contract::json::parse(&body, &cs_contract::json::ParseOptions::WIRE).map_err(|_| RelinkError::Damaged)?;
        let arr = |k: &str| b.get(k).and_then(Json::as_arr).map(|a| a.to_vec()).unwrap_or_default();
        let tx = self.conn.unchecked_transaction().map_err(|e| RelinkError::Store(e.to_string()))?;
        let st = |e: rusqlite::Error| RelinkError::Store(e.to_string());
        let mut map = std::collections::BTreeMap::new();
        for p in arr("presets") {
            let a = p.as_arr().ok_or(RelinkError::Damaged)?;
            let s = |i: usize| a.get(i).and_then(Json::as_str).unwrap_or("").to_string();
            // Relinked presets are marked for a check: the new install may be another version.
            tx.execute("INSERT INTO pl_presets(install, script_id, origin, name, overrides, basis, revision, state, reason, created, updated) VALUES (?1,?2,?3,?4,?5,?6,1,'check','重新关联后请检查',0,0)",
                params![to.install, to.script_id, to.origin, s(1), s(2), s(3)]).map_err(st)?;
            map.insert(a[0].as_int().unwrap_or(0), tx.last_insert_rowid());
        }
        for s in arr("samples") {
            let a = s.as_arr().ok_or(RelinkError::Damaged)?;
            let t = |i: usize| a.get(i).and_then(Json::as_str).unwrap_or("").to_string();
            let pre = a.get(3).and_then(Json::as_int).and_then(|p| map.get(&p).copied());
            tx.execute("INSERT INTO pl_samples(install, script_id, origin, preset, name, input, expected, revision, created, updated) VALUES (?1,?2,?3,?4,?5,?6,?7,1,0,0)",
                params![to.install, to.script_id, to.origin, pre, t(0), t(1), t(2)]).map_err(st)?;
        }
        for g in arr("glossaries") {
            let a = g.as_arr().ok_or(RelinkError::Damaged)?;
            let gid = a[0].as_int().unwrap_or(0);
            let exists: i64 = tx.query_row("SELECT count(*) FROM pl_glossaries WHERE id=?1", [gid], |r| r.get(0)).map_err(st)?;
            if exists == 0 { continue; } // deleted since: nothing to bind
            let (kind, target) = (a[1].as_str().unwrap_or(""), a[2].as_str().unwrap_or(""));
            let target = if kind == "preset" { match target.parse::<i64>().ok().and_then(|p| map.get(&p)) { Some(n) => n.to_string(), None => continue } } else { to.install.clone() };
            tx.execute("INSERT OR IGNORE INTO pl_bindings(glossary, target_kind, target) VALUES (?1,?2,?3)", params![gid, kind, target]).map_err(st)?;
        }
        tx.execute("DELETE FROM pl_unbound WHERE id=?1", [bundle]).map_err(st)?;
        tx.commit().map_err(st)?;
        Ok((map.len(), arr("samples").len()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RelinkError { NotFound, OtherSource, NeedsConfirmation, Damaged, Store(String) }

pub fn to_json(inv: &Inventory, plans: &[Plan]) -> Json {
    Json::obj(vec![
        ("items", Json::Arr(inv.items.iter().map(|i| Json::obj(vec![("category", Json::str(i.category)), ("count", Json::Int(i.count as i64)),
            ("bytes", i.bytes.map(|b| Json::Int(b as i64)).unwrap_or(Json::Null)), ("note", Json::str(&i.note))])).collect())),
        ("ownBytes", Json::Int(inv.own_bytes as i64)),
        ("shared", Json::Arr(inv.shared.iter().map(|(id, n, b, o)| Json::obj(vec![("id", Json::Int(*id)), ("name", Json::str(n)), ("bytes", Json::Int(*b as i64)), ("elsewhere", Json::Int(*o as i64))])).collect())),
        ("plans", Json::Arr(plans.iter().map(|p| Json::obj(vec![("action", Json::str(p.action.label())), ("objects", Json::Arr(p.objects.iter().map(Json::str).collect())),
            ("recoverable", Json::Bool(p.recoverable)), ("inFlight", Json::Int(p.in_flight as i64)), ("token", Json::str(&p.token))])).collect())),
    ])
}
