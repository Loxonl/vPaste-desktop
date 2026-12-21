//! P44 (研究 A12): the personal library's offline backup and migration pack.
//!
//! A versioned private file, separate from script packages and from sharing a script's code.
//! It carries, by default, references to the chosen scripts (id, source, version and code
//! digest), their aliases and order, and their presets (only boolean and choice values).
//! Samples and glossaries go in only when ticked (plain text). A script's source goes in only
//! when chosen separately, and on import it is only offered to the existing review.
//! Never in a pack: credentials, accounts, paths, device bindings, trust, grants, history,
//! task logs, temporary content, caches. Every part is listed with its SHA-256; a digest only
//! shows the part is unchanged, it proves nothing about who made it.
//!
//! Import checks the structure, the format version, sizes, counts, digests and references
//! first; then everything is written in one transaction (all or nothing). Missing scripts
//! leave their data unbound (nothing is downloaded, installed, run or switched on); presets
//! that no longer fit are marked for a check; conflicts are skipped unless the user says
//! otherwise.
use crate::{jcs, InstallRef, Personal};
use cs_contract::json::{parse, Json, ParseOptions};
use cs_contract::sha256_hex;
use rusqlite::params;
use std::collections::BTreeMap;

pub const FORMAT: &str = "vpaste-personal-pack";
pub const VERSION: i64 = 1;
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ITEMS: usize = 5_000;

#[derive(Clone, Debug, Default)]
pub struct Choice { pub installs: Vec<InstallRef>, pub samples: bool, pub glossaries: bool, pub sources: Vec<(String, String)> }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Conflict { #[default] Skip, KeepBoth, Overwrite }

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Receipt { pub presets: usize, pub samples: usize, pub glossaries: usize, pub bindings: usize, pub aliases: usize, pub unbound: usize, pub skipped: usize, pub needs_check: usize, pub sources_for_review: usize }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackError { Format(String), Version(i64), TooLarge, TooMany, Digest(String), Reference(String), Store(String), Off }
impl PackError {
    pub fn text(&self) -> String {
        match self {
            PackError::Format(w) => format!("这不是可用的个人资料包：{w}"),
            PackError::Version(v) => format!("资料包格式版本 {v} 不受支持"),
            PackError::TooLarge => format!("资料包超过 {} MB", MAX_BYTES / 1024 / 1024),
            PackError::TooMany => "资料包条目过多".into(),
            PackError::Digest(p) => format!("“{p}”的校验值不一致：文件可能损坏或被改动"),
            PackError::Reference(w) => format!("资料包内的引用不一致：{w}"),
            PackError::Store(_) => "导入没有完成，本机资料未改动".into(),
            PackError::Off => "资料包功能未开启".into(),
        }
    }
}
impl From<rusqlite::Error> for PackError { fn from(e: rusqlite::Error) -> Self { PackError::Store(e.to_string()) } }

fn sref(w: &InstallRef) -> Json { Json::obj(vec![("id", Json::str(&w.script_id)), ("origin", Json::str(&w.origin)), ("version", Json::str(&w.version)), ("digest", Json::str(&w.digest))]) }
fn s(j: &Json, k: &str) -> String { j.get(k).and_then(Json::as_str).unwrap_or("").to_string() }

impl Personal {
    /// Build the pack text. The caller writes it through a temporary file in the destination's
    /// folder and renames it into place.
    pub fn export_pack(&self, c: &Choice) -> Result<String, PackError> {
        if !self.on.pack { return Err(PackError::Off); }
        let mut files: Vec<(String, Json)> = vec![];
        let refs: Vec<Json> = c.installs.iter().enumerate().map(|(i, w)| { let mut r = sref(w); if let Json::Obj(o) = &mut r { o.push(("ref".into(), Json::Int(i as i64))); } r }).collect();
        files.push(("scripts".into(), Json::Arr(refs)));
        let idx = |install: &str| c.installs.iter().position(|w| w.install == install);
        // Presets (safe types only: the preset module accepts nothing else).
        let mut presets = vec![];
        let mut preset_ref: BTreeMap<i64, (usize, usize)> = BTreeMap::new();
        for (i, w) in c.installs.iter().enumerate() {
            for (k, p) in self.presets(&w.install).map_err(|e| PackError::Store(e.text()))?.iter().enumerate() {
                preset_ref.insert(p.id, (i, k));
                presets.push(Json::obj(vec![("script", Json::Int(i as i64)), ("key", Json::Int(k as i64)), ("name", Json::str(&p.name)), ("overrides", p.overrides.clone()), ("basis", Json::str(&p.basis))]));
            }
        }
        files.push(("presets".into(), Json::Arr(presets)));
        // Aliases, pins and order, by script reference (no install ids leave the machine).
        let od = self.order_read().map_err(|e| PackError::Store(format!("{e:?}")))?;
        let key_ref = |k: &str| -> Option<Json> {
            match k.strip_prefix("preset:") {
                Some(id) => id.parse::<i64>().ok().and_then(|id| preset_ref.get(&id)).map(|(i, k)| Json::Arr(vec![Json::Int(*i as i64), Json::Int(*k as i64)])),
                None => idx(k).map(|i| Json::Int(i as i64)),
            }
        };
        let order: Vec<Json> = od.order.iter().filter_map(|k| key_ref(k)).collect();
        let pins: Vec<Json> = od.pins.iter().filter_map(|k| key_ref(k)).collect();
        let aliases: Vec<Json> = od.aliases.iter().filter_map(|(k, a)| key_ref(k).map(|r| Json::Arr(vec![r, Json::str(a)]))).collect();
        files.push(("order".into(), Json::obj(vec![("order", Json::Arr(order)), ("pins", Json::Arr(pins)), ("aliases", Json::Arr(aliases))])));
        if c.samples {
            let mut v = vec![];
            for (i, w) in c.installs.iter().enumerate() {
                for smp in self.samples(&w.install).map_err(|e| PackError::Store(e.text()))? {
                    let pre = smp.preset.and_then(|p| preset_ref.get(&p)).map(|(_, k)| Json::Int(*k as i64)).unwrap_or(Json::Null);
                    v.push(Json::obj(vec![("script", Json::Int(i as i64)), ("name", Json::str(&smp.name)), ("input", Json::str(&smp.input)), ("expected", Json::str(&smp.expected)), ("preset", pre)]));
                }
            }
            files.push(("samples".into(), Json::Arr(v)));
        }
        if c.glossaries {
            let mut v = vec![];
            for g in self.glossaries().map_err(|e| PackError::Store(e.text()))? {
                let binds: Vec<Json> = self.glossary_bindings(g.id).map_err(|e| PackError::Store(e.text()))?.into_iter().filter_map(|t| match t {
                    crate::glossary::Target::Tool(i) => idx(&i).map(|i| Json::Int(i as i64)),
                    crate::glossary::Target::Preset(p) => preset_ref.get(&p).map(|(i, k)| Json::Arr(vec![Json::Int(*i as i64), Json::Int(*k as i64)])),
                }).collect();
                v.push(Json::obj(vec![("name", Json::str(&g.name)), ("entries", Json::Arr(g.entries.iter().map(|e| Json::Arr(vec![Json::str(&e.from), Json::str(&e.to)])).collect())), ("bindings", Json::Arr(binds))]));
            }
            files.push(("glossaries".into(), Json::Arr(v)));
        }
        if !c.sources.is_empty() {
            files.push(("sources".into(), Json::Arr(c.sources.iter().map(|(id, text)| Json::obj(vec![("id", Json::str(id)), ("sha256", Json::str(sha256_hex(text.as_bytes()))), ("text", Json::str(text))])).collect())));
        }
        let manifest: Vec<Json> = files.iter().map(|(n, v)| { let t = jcs(v); Json::obj(vec![("name", Json::str(n)), ("sha256", Json::str(sha256_hex(t.as_bytes()))), ("bytes", Json::Int(t.len() as i64))]) }).collect();
        let pack = Json::obj(vec![
            ("format", Json::str(FORMAT)), ("version", Json::Int(VERSION)),
            ("note", Json::str("个人资料包：明文。校验值只用于核对内容未改动，不能证明来源。不含凭据、账号、路径、信任、授权、历史、日志、临时内容和缓存。")),
            ("manifest", Json::Arr(manifest)), ("files", Json::Obj(files)),
        ]);
        let text = jcs(&pack);
        if text.len() > MAX_BYTES { return Err(PackError::TooLarge); }
        Ok(text)
    }

    /// Check a pack and describe what importing it would do (nothing written).
    pub fn check_pack(&self, text: &str, installs: &[InstallRef]) -> Result<(Json, Vec<String>), PackError> {
        if text.len() > MAX_BYTES { return Err(PackError::TooLarge); }
        let j = parse(text, &ParseOptions::WIRE).map_err(|_| PackError::Format("无法解析".into()))?;
        if j.get("format").and_then(Json::as_str) != Some(FORMAT) { return Err(PackError::Format("格式标识不对".into())); }
        let v = j.get("version").and_then(Json::as_int).ok_or(PackError::Format("缺少版本".into()))?;
        if v != VERSION { return Err(PackError::Version(v)); }
        let files = j.get("files").and_then(Json::as_obj).ok_or(PackError::Format("缺少内容".into()))?;
        let manifest = j.get("manifest").and_then(Json::as_arr).ok_or(PackError::Format("缺少清单".into()))?;
        if manifest.len() != files.len() { return Err(PackError::Format("清单与内容条数不同".into())); }
        let allowed = ["scripts", "presets", "order", "samples", "glossaries", "sources"];
        let mut count = 0;
        for m in manifest {
            let name = s(m, "name");
            if !allowed.contains(&name.as_str()) { return Err(PackError::Format(format!("未知部分 {name}"))); }
            let body = files.iter().find(|(k, _)| *k == name).map(|(_, v)| v).ok_or(PackError::Format(format!("缺少 {name}")))?;
            if sha256_hex(jcs(body).as_bytes()) != s(m, "sha256") { return Err(PackError::Digest(name)); }
            count += body.as_arr().map(|a| a.len()).unwrap_or(1);
        }
        if count > MAX_ITEMS { return Err(PackError::TooMany); }
        let get = |n: &str| files.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
        let scripts = get("scripts").and_then(|v| v.as_arr().map(|a| a.to_vec())).ok_or(PackError::Format("缺少脚本引用".into()))?;
        let nscripts = scripts.len() as i64;
        let check_ref = |r: &Json| match r { Json::Int(i) => *i >= 0 && *i < nscripts, Json::Arr(a) => a.first().and_then(Json::as_int).map(|i| i >= 0 && i < nscripts).unwrap_or(false), _ => false };
        for p in get("presets").and_then(|v| v.as_arr().map(|a| a.to_vec())).unwrap_or_default() { if !check_ref(p.get("script").unwrap_or(&Json::Null)) { return Err(PackError::Reference("常用动作指向不存在的脚本".into())); } }
        if let Some(g) = get("glossaries") { for x in g.as_arr().unwrap_or(&[]) { for b in x.get("bindings").and_then(Json::as_arr).unwrap_or(&[]) { if !check_ref(b) { return Err(PackError::Reference("词表绑定指向不存在的脚本".into())); } } } }
        let mut notes = vec![];
        for (i, r) in scripts.iter().enumerate() {
            match match_install(r, installs) {
                Some(w) => notes.push(format!("脚本 {}：关联到本机安装 {}", i + 1, w.script_id)),
                None => notes.push(format!("脚本 {}（{}）：本机没有同来源的安装，资料将以未绑定方式保留，不会下载或安装", i + 1, s(r, "id"))),
            }
        }
        if get("samples").is_some() { notes.push("含我的样例（明文）".into()); }
        if get("glossaries").is_some() { notes.push("含词表（明文）".into()); }
        if get("sources").is_some() { notes.push("含脚本源码：只会交给现有审查，不会直接安装".into()); }
        Ok((Json::Obj(files.to_vec()), notes))
    }

    /// Import a checked pack. `fail_after` (tests) interrupts after that many writes.
    pub fn import_pack(&mut self, text: &str, installs: &[InstallRef], conflict: Conflict, fail_after: Option<usize>) -> Result<Receipt, PackError> {
        if !self.on.pack { return Err(PackError::Off); }
        let (files, _) = self.check_pack(text, installs)?;
        let get = |n: &str| files.get(n).and_then(|v| v.as_arr().map(|a| a.to_vec())).unwrap_or_default();
        let scripts = get("scripts");
        let mut rc = Receipt::default();
        let mut writes = 0usize;
        let tx = self.conn.unchecked_transaction()?;
        let mut tick = |rc: &mut Receipt| -> Result<(), PackError> { let _ = rc; writes += 1; if fail_after == Some(writes) { Err(PackError::Store("interrupted".into())) } else { Ok(()) } };
        // Presets.
        let mut preset_ids: BTreeMap<(i64, i64), i64> = BTreeMap::new();
        let mut unbound: BTreeMap<i64, (Vec<Json>, Vec<Json>, Vec<Json>)> = BTreeMap::new();
        for p in get("presets") {
            let si = p.get("script").and_then(Json::as_int).unwrap_or(-1);
            let key = p.get("key").and_then(Json::as_int).unwrap_or(0);
            let r = &scripts[si as usize];
            let Some(w) = match_install(r, installs) else { unbound.entry(si).or_default().0.push(p.clone()); continue };
            let name = s(&p, "name");
            let existing: Option<i64> = tx.query_row("SELECT id FROM pl_presets WHERE install=?1 AND name=?2", params![w.install, name], |r| r.get(0)).ok();
            let (name, replace) = match (existing, conflict) {
                (Some(id), Conflict::Skip) => { rc.skipped += 1; preset_ids.insert((si, key), id); continue }
                (Some(id), Conflict::Overwrite) => (name, Some(id)),
                (Some(_), Conflict::KeepBoth) => (format!("{name}（导入）"), None),
                (None, _) => (name, None),
            };
            // Versions differ: keep the values but ask for a check before use.
            let fits = s(r, "version") == w.version && s(r, "digest") == w.digest;
            let state = if fits { "ok" } else { "check" };
            if !fits { rc.needs_check += 1; }
            let ov = jcs(p.get("overrides").unwrap_or(&Json::Obj(vec![])));
            let id = if let Some(id) = replace {
                tx.execute("UPDATE pl_presets SET overrides=?1, basis=?2, state=?3, reason=?4, revision=revision+1 WHERE id=?5", params![ov, s(&p, "basis"), state, if fits { None } else { Some("从资料包导入：版本不同，请检查") }, id])?; id
            } else {
                tx.execute("INSERT INTO pl_presets(install, script_id, origin, name, overrides, basis, revision, state, reason, created, updated) VALUES (?1,?2,?3,?4,?5,?6,1,?7,?8,0,0)",
                    params![w.install, w.script_id, w.origin, name, ov, s(&p, "basis"), state, if fits { None } else { Some("从资料包导入：版本不同，请检查") }])?;
                tx.last_insert_rowid()
            };
            preset_ids.insert((si, key), id);
            rc.presets += 1;
            tick(&mut rc)?;
        }
        // Samples.
        for smp in get("samples") {
            let si = smp.get("script").and_then(Json::as_int).unwrap_or(-1);
            let Some(w) = match_install(&scripts[si as usize], installs) else { unbound.entry(si).or_default().1.push(smp.clone()); continue };
            let name = s(&smp, "name");
            let exists: bool = tx.query_row("SELECT count(*) FROM pl_samples WHERE install=?1 AND name=?2", params![w.install, name], |r| r.get::<_, i64>(0)).map(|n| n > 0)?;
            let name = match (exists, conflict) { (true, Conflict::Skip) => { rc.skipped += 1; continue } (true, Conflict::Overwrite) => { tx.execute("DELETE FROM pl_samples WHERE install=?1 AND name=?2", params![w.install, name])?; name } (true, Conflict::KeepBoth) => format!("{name}（导入）"), (false, _) => name };
            let pre = smp.get("preset").and_then(Json::as_int).and_then(|k| preset_ids.get(&(si, k)).copied());
            tx.execute("INSERT INTO pl_samples(install, script_id, origin, preset, name, input, expected, revision, created, updated) VALUES (?1,?2,?3,?4,?5,?6,?7,1,0,0)",
                params![w.install, w.script_id, w.origin, pre, name, s(&smp, "input"), s(&smp, "expected")])?;
            rc.samples += 1;
            tick(&mut rc)?;
        }
        // Glossaries and their bindings.
        for g in get("glossaries") {
            let name = s(&g, "name");
            let entries: Vec<crate::glossary::Entry> = g.get("entries").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|p| p.as_arr().and_then(|a| Some(crate::glossary::Entry { from: a.first()?.as_str()?.into(), to: a.get(1)?.as_str()?.into() }))).collect();
            crate::glossary::validate(&entries).map_err(|e| PackError::Reference(format!("词表“{name}”：{}", e.text())))?;
            let ej = jcs(&Json::Arr(entries.iter().map(|e| Json::Arr(vec![Json::str(&e.from), Json::str(&e.to)])).collect()));
            let existing: Option<i64> = tx.query_row("SELECT id FROM pl_glossaries WHERE name=?1", [&name], |r| r.get(0)).ok();
            let gid = match (existing, conflict) {
                (Some(id), Conflict::Skip) => { rc.skipped += 1; id }
                (Some(id), Conflict::Overwrite) => { tx.execute("UPDATE pl_glossaries SET entries=?1, revision=revision+1 WHERE id=?2", params![ej, id])?; rc.glossaries += 1; id }
                (Some(_), Conflict::KeepBoth) => { tx.execute("INSERT INTO pl_glossaries(name, entries, revision, updated) VALUES (?1,?2,1,0)", params![format!("{name}（导入）"), ej])?; rc.glossaries += 1; tx.last_insert_rowid() }
                (None, _) => { tx.execute("INSERT INTO pl_glossaries(name, entries, revision, updated) VALUES (?1,?2,1,0)", params![name, ej])?; rc.glossaries += 1; tx.last_insert_rowid() }
            };
            for b in g.get("bindings").and_then(Json::as_arr).unwrap_or(&[]) {
                let (si, target) = match b {
                    Json::Int(i) => (*i, match_install(&scripts[*i as usize], installs).map(|w| ("tool", w.install.clone()))),
                    Json::Arr(a) => { let i = a[0].as_int().unwrap_or(-1); let k = a.get(1).and_then(Json::as_int).unwrap_or(-1); (i, preset_ids.get(&(i, k)).map(|p| ("preset", p.to_string()))) }
                    _ => continue,
                };
                match target {
                    Some((kind, t)) => { rc.bindings += tx.execute("INSERT OR IGNORE INTO pl_bindings(glossary, target_kind, target) VALUES (?1,?2,?3)", params![gid, kind, t])?; }
                    None => unbound.entry(si).or_default().2.push(Json::Arr(vec![Json::Int(gid), b.clone()])),
                }
            }
            tick(&mut rc)?;
        }
        // Aliases and pins for matched scripts (order positions too); never overwriting the
        // user's existing alias unless asked.
        if let Some(o) = files.get("order") {
            let key = |r: &Json| -> Option<String> { match r { Json::Int(i) => match_install(&scripts[*i as usize], installs).map(|w| w.install.clone()), Json::Arr(a) => preset_ids.get(&(a[0].as_int()?, a.get(1)?.as_int()?)).map(|p| format!("preset:{p}")), _ => None } };
            for a in o.get("aliases").and_then(Json::as_arr).unwrap_or(&[]) {
                let Some(pair) = a.as_arr() else { continue };
                let Some(k) = key(&pair[0]) else { continue };
                let (kind, r) = match k.strip_prefix("preset:") { Some(id) => ("preset", id.to_string()), None => ("script", k.clone()) };
                let has: Option<Option<String>> = tx.query_row("SELECT alias FROM pl_items WHERE kind=?1 AND ref=?2", params![kind, r], |x| x.get(0)).ok();
                if matches!(has, Some(Some(_))) && conflict != Conflict::Overwrite { rc.skipped += 1; continue; }
                if has.is_some() { tx.execute("UPDATE pl_items SET alias=?1 WHERE kind=?2 AND ref=?3", params![pair[1].as_str(), kind, r])?; }
                else { tx.execute("INSERT INTO pl_items(kind, ref, pinned, alias, position) VALUES (?1,?2,0,?3,NULL)", params![kind, r, pair[1].as_str()])?; }
                rc.aliases += 1;
            }
            for p in o.get("pins").and_then(Json::as_arr).unwrap_or(&[]) {
                let Some(k) = key(p) else { continue };
                let (kind, r) = match k.strip_prefix("preset:") { Some(id) => ("preset", id.to_string()), None => ("script", k.clone()) };
                if tx.execute("UPDATE pl_items SET pinned=1 WHERE kind=?1 AND ref=?2", params![kind, r])? == 0 { tx.execute("INSERT INTO pl_items(kind, ref, pinned, alias, position) VALUES (?1,?2,1,NULL,NULL)", params![kind, r])?; }
            }
            tx.execute("UPDATE pl_order SET revision=revision+1 WHERE id=1", [])?;
        }
        // Data of scripts this library does not have: one unbound bundle each.
        for (si, (ps, ss, gs)) in unbound {
            let r = &scripts[si as usize];
            let presets: Vec<Json> = ps.iter().map(|p| Json::Arr(vec![p.get("key").cloned().unwrap_or(Json::Int(0)), Json::str(s(p, "name")), Json::str(jcs(p.get("overrides").unwrap_or(&Json::Null))), Json::str(s(p, "basis"))])).collect();
            let samples: Vec<Json> = ss.iter().map(|x| Json::Arr(vec![Json::str(s(x, "name")), Json::str(s(x, "input")), Json::str(s(x, "expected")), x.get("preset").cloned().unwrap_or(Json::Null)])).collect();
            let globs: Vec<Json> = gs.iter().map(|x| { let a = x.as_arr().unwrap(); match &a[1] { Json::Arr(b) => Json::Arr(vec![a[0].clone(), Json::str("preset"), Json::str(b.get(1).and_then(Json::as_int).unwrap_or(0).to_string())]), _ => Json::Arr(vec![a[0].clone(), Json::str("tool"), Json::str("")]) } }).collect();
            let body = Json::obj(vec![("presets", Json::Arr(presets)), ("samples", Json::Arr(samples)), ("glossaries", Json::Arr(globs))]);
            tx.execute("INSERT INTO pl_unbound(former_install, script_id, origin, digest, kind, body, since) VALUES ('',?1,?2,?3,'bundle',?4,0)", params![s(r, "id"), s(r, "origin"), s(r, "digest"), jcs(&body)])?;
            rc.unbound += 1;
            tick(&mut rc)?;
        }
        rc.sources_for_review = get("sources").len();
        tx.commit()?;
        Ok(rc)
    }
}

/// The install a script reference may bind to: same id and source; a local script only with
/// the same code; an unverified one never (its data stays unbound).
pub fn match_install<'a>(r: &Json, installs: &'a [InstallRef]) -> Option<&'a InstallRef> {
    let (id, origin, digest) = (s(r, "id"), s(r, "origin"), s(r, "digest"));
    installs.iter().find(|w| w.script_id == id && w.origin == origin && (origin.starts_with("curated:") || (origin == "local" && w.digest == digest)))
}

/// Write the pack through a temporary file in the destination folder, then rename it into
/// place (no half-written pack under the final name).
pub fn write_pack(dir: &std::path::Path, name: &str, text: &str) -> std::io::Result<std::path::PathBuf> {
    let tmp = dir.join(format!(".{name}.part"));
    std::fs::write(&tmp, text)?;
    let fin = dir.join(name);
    std::fs::rename(&tmp, &fin)?;
    Ok(fin)
}
