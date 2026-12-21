//! P26: the lab host's script shelf. The library (catalog crate: versions, trust, grants,
//! secret bindings it knows by key) and the settings store (store crate: ordinary values per
//! settings revision, credential references) are two durable stores; nothing in the lab joined
//! them until now. The shelf is the one place the host touches both, in a fixed order:
//!
//! - a version switch commits the library first, then brings the store in line; the store's
//!   own migration is lazy and idempotent, so a crash between the two is repaired by the next
//!   read (P26-05);
//! - a settings window is bound to the version it was opened on. Saving, binding or unbinding
//!   from a window whose version is no longer active is refused as stale, and closing any
//!   window changes nothing stored (P26-02): the store keys values and references by
//!   install/id, so an old window could otherwise reach the new version's state;
//! - "移除脚本" removes the install from the library first (refused while a task runs on it),
//!   then forgets exactly that install's settings; history and other scripts are not touched;
//! - a start needs both stores to agree: the library's start check, the store's projection
//!   (values, re-picks, references) and a binding the library recorded for the active version
//!   (a switch never inherits one, 11-library 第 66 行 "新版本及回退须重绑").
#![allow(dead_code)]
use cs_catalog::library::{preview_text, Library, Origin, Remove, Why};
use cs_contract::json::Json;
use cs_store::settings::{for_install, BindError, Blocked, SaveError, SettingsStore};
use std::path::{Path, PathBuf};

#[derive(Debug, PartialEq)]
pub enum Refused { Stale, Lib(Why), Save(SaveError), Bind(BindError), Blocked(Blocked), NeedsRebind(String), Store(String) }

/// A settings window, opened on one install's then-active version.
#[derive(Clone, Debug, PartialEq)]
pub struct Window { pub install: String, pub digest: String, pub version: String }

pub struct Shelf { pub lib: Library, pub st: SettingsStore, pub dir: PathBuf }

fn credential_keys(m: &Json) -> Vec<String> {
    m.get("permissions").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|p| p.get("credential").and_then(Json::as_str).map(str::to_string)).collect()
}

impl Shelf {
    /// Open (or reopen after a crash) both stores in `dir`.
    pub fn open(dir: &Path, lib: impl FnOnce(&Path) -> Library) -> Shelf {
        std::fs::create_dir_all(dir).unwrap();
        Shelf { lib: lib(&dir.join("library")), st: SettingsStore::open(&dir.join("settings.sqlite")).unwrap(), dir: dir.into() }
    }

    /// The active manifest, scoped to this install for the store.
    pub fn scoped(&self, inst: &str) -> Json {
        let i = self.lib.get(inst).expect("install");
        for_install(&i.active.manifest, inst)
    }

    pub fn install_text(&mut self, text: &str) -> Result<String, Refused> {
        let p = preview_text(text, Origin::Private).map_err(|e| Refused::Lib(Why::Format(e)))?;
        self.lib.install(&p).map_err(Refused::Lib)
    }

    pub fn window(&self, inst: &str) -> Window {
        let i = self.lib.get(inst).expect("install");
        Window { install: inst.into(), digest: i.active.digest.clone(), version: i.active.version.clone() }
    }

    /// The window's version must still be the active one.
    fn fresh(&self, w: &Window) -> Result<Json, Refused> {
        let i = self.lib.get(&w.install).ok_or(Refused::Lib(Why::NotFound))?;
        if i.active.digest != w.digest { return Err(Refused::Stale); }
        Ok(self.scoped(&w.install))
    }

    pub fn save(&mut self, w: &Window, values: &Json) -> Result<(), Refused> {
        let m = self.fresh(w)?;
        self.st.save(&m, values).map_err(Refused::Save)?;
        for (k, v) in values.as_obj().unwrap_or(&[]) { self.lib.set(&w.install, k, v.clone()).map_err(Refused::Lib)?; }
        Ok(())
    }

    pub fn bind(&mut self, w: &Window, key: &str, account: &str) -> Result<(), Refused> {
        let m = self.fresh(w)?;
        self.st.bind(&m, key, account).map_err(Refused::Bind)?;
        self.lib.bind_secret(&w.install, key).map_err(Refused::Lib)
    }

    /// "解绑凭据" pressed in this window.
    pub fn unbind(&mut self, w: &Window) -> Result<(), Refused> {
        let m = self.fresh(w)?;
        self.st.unbind(&m).map_err(|e| Refused::Store(e.to_string()))?;
        self.lib.remove(&w.install, Remove::Secrets).map_err(Refused::Lib)
    }

    /// Closing a window (saved or not, old version or new) changes nothing stored.
    pub fn close(&mut self, _w: Window) {}

    /// After the library committed a switch: bring the store in line (also done lazily on read).
    fn after_switch(&mut self, inst: &str) -> Result<Vec<String>, Refused> {
        let m = self.scoped(inst);
        self.st.migrate(&m).map_err(Refused::Store)
    }

    /// "替换此版本" on a private install, with the difference the user confirmed shown now.
    pub fn replace(&mut self, inst: &str, text: &str) -> Result<Vec<String>, Refused> {
        let p = preview_text(text, Origin::Private).map_err(|e| Refused::Lib(Why::Format(e)))?;
        let d = self.lib.replace_diff(inst, &p).map_err(Refused::Lib)?;
        self.lib.replace(inst, &p, &d).map_err(Refused::Lib)?;
        self.after_switch(inst)
    }

    /// The library part of a replace only (a crash before the store is touched).
    pub fn replace_library_only(&mut self, inst: &str, text: &str) -> Result<(), Refused> {
        let p = preview_text(text, Origin::Private).map_err(|e| Refused::Lib(Why::Format(e)))?;
        let d = self.lib.replace_diff(inst, &p).map_err(Refused::Lib)?;
        self.lib.replace(inst, &p, &d).map_err(Refused::Lib)
    }

    pub fn rollback(&mut self, inst: &str, now: i64) -> Result<Vec<String>, Refused> {
        self.lib.rollback(inst, now).map_err(Refused::Lib)?;
        self.after_switch(inst)
    }

    pub fn disable(&mut self, inst: &str, on: bool) -> Result<(), Refused> { self.lib.disable(inst, on).map_err(Refused::Lib) }

    /// "移除脚本": the library first (it refuses while a task runs), then this install's
    /// settings and references only.
    pub fn remove(&mut self, inst: &str) -> Result<(), Refused> {
        let m = self.scoped(inst);
        self.lib.remove(inst, Remove::Script).map_err(Refused::Lib)?;
        self.st.forget(&m).map_err(|e| Refused::Store(e.to_string()))
    }

    /// What a start would get: the ordinary settings, or why it cannot start.
    pub fn can_start(&self, inst: &str, now: i64) -> Result<Json, Refused> {
        self.lib.can_start(inst, now).map_err(Refused::Lib)?;
        let m = self.scoped(inst);
        let v = self.st.project(&m).map_err(Refused::Blocked)?;
        let bound = &self.lib.get(inst).unwrap().secrets;
        if let Some(k) = credential_keys(&m).into_iter().find(|k| !bound.contains(k)) { return Err(Refused::NeedsRebind(k)); }
        Ok(v)
    }

    /// The ordinary values the library and the store hold for the active version (they must agree).
    pub fn both_values(&self, inst: &str) -> (Json, Json) {
        let lib = self.lib.get(inst).unwrap().settings.clone();
        let st = self.st.export(&self.scoped(inst)).get("settings").cloned().unwrap();
        (lib, st)
    }
}
