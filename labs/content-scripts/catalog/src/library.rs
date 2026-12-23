//! Work order 51: the local library (L1, L3, L4). Text and single-file packages are
//! previewed, then installed only on an explicit choice; every private import gets a fresh
//! install identity; curated entries update only from the trusted catalog, after a full
//! difference and a confirmation bound to both review units; switches are atomic, the
//! previous version is kept, and no switch (update, replace or rollback) reuses an old grant,
//! a secret binding or trust. Nothing here executes a script.

use crate::index::{accept, s, Catalog, Refusal};
use crate::review::{secret_like, version, Component};
use crate::sign::Root;
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_contract::package::{check_sdk, import_bytes, import_text, Diagnostic, Package};
use cs_contract::sha256_hex;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// From the trusted catalog of this source.
    Curated(String),
    /// Created on this machine.
    Local,
    /// Pasted text or an opened file: source not verified.
    Private,
}

impl Origin {
    pub fn label(&self) -> String {
        match self {
            Origin::Curated(src) => format!("精选 · {src}"),
            Origin::Local => "本机创建".into(),
            Origin::Private => "来源未验证".into(),
        }
    }
    fn to_json(&self) -> Json {
        match self { Origin::Curated(s) => Json::str(format!("curated:{s}")), Origin::Local => Json::str("local"), Origin::Private => Json::str("private") }
    }
    fn from_json(j: &Json) -> Origin {
        match j.as_str().unwrap_or("private") { "local" => Origin::Local, x if x.starts_with("curated:") => Origin::Curated(x[8..].into()), _ => Origin::Private }
    }
}

/// Everything shown before "安装此版本". Building it runs nothing.
#[derive(Clone, Debug)]
pub struct Preview {
    pub origin: Origin,
    pub id: String,
    pub name: String,
    pub version: String,
    pub digest: String,
    pub raw: String,
    pub tier: String,
    pub capabilities: Vec<String>,
    pub dependencies: Vec<String>,
    pub output: String,
    pub source: String,
    pub warnings: Vec<&'static str>,
    pub runnable: bool,
    manifest: Json,
}

fn preview_of(pkg: &Package, raw: &[u8], origin: Origin) -> Preview {
    let m = &pkg.manifest;
    let tier = s(m, "tier").to_string();
    let mut warnings = Vec::new();
    if origin == Origin::Private { warnings.push("来源未验证，不显示精选标记，作者名和图标不代表身份"); }
    if tier == "high" { warnings.push("高权限：可调用宿主无法核实的本机能力"); }
    let caps = pkg.permissions().iter().map(|p| {
        let op = s(p, "op");
        match (p.get("service"), p.get("key")) { (Some(sv), _) => format!("{op}:{}", sv.as_str().unwrap()), (_, Some(k)) => format!("{op}:{}", k.as_str().unwrap()), _ => op.to_string() }
    }).collect();
    let deps = m.get("dependencies").and_then(Json::as_arr).unwrap_or(&[]).iter()
        .map(|d| format!("{} {} ≥{}", s(d, "kind"), s(d, "key"), s(d, "version"))).collect();
    Preview {
        origin, id: pkg.id().into(), name: s(m, "name").into(), version: s(m, "version").into(),
        digest: pkg.digest.clone(), raw: sha256_hex(raw), tier, capabilities: caps, dependencies: deps,
        output: pkg.output().into(), source: pkg.canonical.clone(), warnings, runnable: check_sdk(pkg).is_ok(), manifest: m.clone(),
    }
}

/// Read-only check of pasted text (same parser as sharing and AI replies).
pub fn preview_text(text: &str, origin: Origin) -> Result<Preview, Diagnostic> {
    import_text(text, &cs_checks::Es2022Strict).map(|p| preview_of(&p, text.as_bytes(), origin))
}

/// Read-only check of one `.vpscript` file's bytes.
pub fn preview_file(bytes: &[u8], origin: Origin) -> Result<Preview, Diagnostic> {
    import_bytes(bytes, &cs_checks::Es2022Strict).map(|p| preview_of(&p, bytes, origin))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    pub from: String,
    pub to: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub output: Option<(String, String)>,
    pub platforms: Option<(String, String)>,
    pub dependencies: Option<(String, String)>,
    pub tier: Option<(String, String)>,
    /// Settings whose saved value cannot carry over (removed, type changed, option gone).
    pub reselect: Vec<String>,
    pub binding: String,
    /// P10-02: a replace that changes where the install comes from (本机创建 → 来源未验证),
    /// as (from, to) labels; shown before the switch and bound by `binding`.
    pub origin: Option<(String, String)>,
}

fn perms(m: &Json) -> Vec<String> {
    m.get("permissions").and_then(Json::as_arr).unwrap_or(&[]).iter().map(encode_jcs).collect()
}

/// The difference a confirmation is bound to.
pub fn diff(old: &Json, new: &Json, saved: &Json, binding: String) -> Diff {
    let (po, pn) = (perms(old), perms(new));
    let ch = |k: &str| { let (a, b) = (old.get(k).map(encode_jcs).unwrap_or_default(), new.get(k).map(encode_jcs).unwrap_or_default()); (a != b).then_some((a, b)) };
    Diff {
        from: s(old, "version").into(), to: s(new, "version").into(),
        added: pn.iter().filter(|p| !po.contains(p)).cloned().collect(),
        removed: po.iter().filter(|p| !pn.contains(p)).cloned().collect(),
        output: ch("output"), platforms: ch("platforms"), dependencies: ch("dependencies"), tier: ch("tier"),
        reselect: migrate(saved, new).1, binding, origin: None,
    }
}

/// Carry saved non-secret values to a manifest's settings; report what must be chosen again.
pub fn migrate(saved: &Json, manifest: &Json) -> (Json, Vec<String>) {
    let mut keep = Vec::new();
    let mut lost = Vec::new();
    let fields = manifest.get("settings").and_then(Json::as_arr).unwrap_or(&[]);
    for (k, v) in saved.as_obj().unwrap_or(&[]) {
        match fields.iter().find(|f| s(f, "key") == k) {
            None => lost.push(k.clone()),
            Some(f) => {
                let ok = match (s(f, "type"), v) {
                    ("text", Json::Str(_)) | ("boolean", Json::Bool(_)) => true,
                    ("choice", Json::Str(x)) => f.get("options").and_then(Json::as_arr).map(|o| o.iter().any(|o| o.as_str() == Some(x))).unwrap_or(false),
                    _ => false,
                };
                if ok { keep.push((k.clone(), v.clone())); } else { lost.push(k.clone()); }
            }
        }
    }
    (Json::Obj(keep), lost)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    pub version: String,
    pub digest: String,
    pub raw: String,
    /// Review unit digest for curated versions.
    pub unit: Option<String>,
    pub manifest: Json,
    /// Non-secret settings snapshot taken when this version was last active.
    pub settings: Json,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Install {
    pub install: String,
    pub origin: Origin,
    pub id: String,
    pub active: Version,
    pub previous: Option<Version>,
    pub disabled: Option<String>,
    /// Grants (op names) the user gave to the active version only.
    pub grants: Vec<String>,
    /// Secret keys bound to accounts (values never kept here).
    pub secrets: Vec<String>,
    pub settings: Json,
    /// A version the user chose to put off.
    pub deferred: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    Format(Diagnostic),
    NotFound,
    /// L1: curated entries change only through the trusted catalog.
    CuratedOnlyFromCatalog,
    NotSameId,
    NotNewer,
    ConfirmStale,
    Disabled(String),
    Revoked,
    RiskDisabled,
    Delisted,
    NotInCatalog,
    BytesMismatch,
    ComponentChanged,
    HighTierNotCurated,
    Platform,
    Sdk,
    CatalogExpired,
    NoCatalog,
    NoPrevious,
    SecretInSource,
    Interrupted,
    /// X-P26-1: the stored root rotations cannot be verified; nothing curated is installed
    /// or updated until an app update ships a root at least as new as the one recorded.
    TrustChain,
}

impl Why {
    pub fn text(&self) -> String {
        match self {
            Why::Format(d) => format!("格式不合规：{}", d.field.clone().unwrap_or_default()),
            Why::NotFound => "找不到这个安装".into(),
            Why::CuratedOnlyFromCatalog => "精选只能通过受信目录更新，修改版请另行安装".into(),
            Why::NotSameId => "脚本 ID 不同，不能替换".into(),
            Why::NotNewer => "版本必须高于当前版本".into(),
            Why::ConfirmStale => "确认的版本或差异已变化，请重新查看".into(),
            Why::Disabled(r) => format!("已禁用：{r}"),
            Why::Revoked => "该发布已撤回".into(),
            Why::RiskDisabled => "该内容已因风险禁用".into(),
            Why::Delisted => "目录已撤下该条目，不能新装".into(),
            Why::NotInCatalog => "目录中没有该版本".into(),
            Why::BytesMismatch => "下载内容与目录摘要不一致".into(),
            Why::ComponentChanged => "宿主组件与审核时不一致，暂停使用".into(),
            Why::HighTierNotCurated => "目录不应含高权限条目".into(),
            Why::Platform => "当前平台不支持".into(),
            Why::Sdk => "宿主不支持该 SDK".into(),
            Why::CatalogExpired => "精选证明已过期或本机时间不可信".into(),
            Why::NoCatalog => "没有可信目录".into(),
            Why::NoPrevious => "没有可回退的已验证版本".into(),
            Why::SecretInSource => "疑似含有硬编码秘密，请人工审阅后再分享".into(),
            Why::Interrupted => "切换中断，已保留原版本".into(),
            Why::TrustChain => "本机可信根记录无法验证，暂停精选安装和更新".into(),
        }
    }
}

/// Where a switch is interrupted (for crash tests).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault { None, AfterPackageWrite, AfterStateTemp }

/// An update the catalog offers for one curated install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer { pub install: String, pub entry_unit: String, pub to: String, pub diff: Diff }

/// What applying a trusted catalog did right away.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied { pub disabled: Vec<(String, &'static str)>, pub stop: Vec<String>, pub offers: Vec<Offer> }

/// The `disabled` label of a user's own disable (kept across version switches).
pub const USER_DISABLED: &str = "用户已禁用";

/// P10-03: what one finished task ran on. The result is attributed to this version, which may
/// no longer be the active one.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished { pub install: String, pub digest: String, pub version: String }

pub struct Library {
    pub dir: PathBuf,
    pub platform: &'static str,
    /// Components this host actually has, by key and version.
    pub host: Vec<Component>,
    pub root: Root,
    pub highest: u64,
    pub last_success: Option<i64>,
    pub catalog: Option<Catalog>,
    /// Risk-disabled digests learned from trusted catalogs (kept until an explicit lift).
    pub risk: Vec<String>,
    pub installs: Vec<Install>,
    /// Running tasks: (install, digest of the version they run on).
    pub running: Vec<(String, String)>,
    /// P10-05: every (source, id, version) a trusted catalog ever revoked. A later catalog
    /// that leaves the notice out does not bring the version back.
    pub revoked: Vec<(String, String, String)>,
    /// P10-05: root rotations applied on this device, oldest first (signed envelopes, each
    /// re-verified from the preinstalled root on restart).
    pub root_chain: Vec<Json>,
    /// P10-05: the cached catalog was accepted under catalog keys a rotation has since
    /// replaced: it may still restrict (revocations, risk), but installs and updates wait
    /// for a refresh under the current root.
    pub catalog_stale: bool,
    /// X-P26-1: why the stored trust chain cannot be verified, if it cannot. Recomputed on
    /// every restart from the stored records, so it clears only when the app ships a root
    /// that covers the recorded one; while set, refresh, rotation and curated install and
    /// update are refused. Installed scripts keep their own start rules (nothing loosens).
    pub trust_broken: Option<String>,
    /// The highest root version this device ever recorded (kept even if its record is lost).
    recorded_root: u64,
    next: u64,
}

fn obj_strs(v: &[String]) -> Json { Json::Arr(v.iter().map(|x| Json::str(x.clone())).collect()) }
fn strs(j: Option<&Json>) -> Vec<String> { j.and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|x| x.as_str().map(str::to_string)).collect() }

impl Version {
    fn to_json(&self) -> Json {
        Json::obj([
            ("version", Json::str(self.version.clone())), ("digest", Json::str(self.digest.clone())), ("raw", Json::str(self.raw.clone())),
            ("unit", self.unit.clone().map(Json::str).unwrap_or(Json::Null)), ("manifest", self.manifest.clone()), ("settings", self.settings.clone()),
        ])
    }
    fn from_json(j: &Json) -> Version {
        Version { version: s(j, "version").into(), digest: s(j, "digest").into(), raw: s(j, "raw").into(),
                  unit: j.get("unit").and_then(Json::as_str).map(str::to_string), manifest: j.get("manifest").cloned().unwrap(), settings: j.get("settings").cloned().unwrap() }
    }
}

impl Library {
    pub fn new(dir: &Path, platform: &'static str, host: Vec<Component>, root: Root) -> Library {
        fs::create_dir_all(dir.join("packages")).unwrap();
        Library { dir: dir.into(), platform, host, root, highest: 0, last_success: None, catalog: None, risk: vec![], installs: vec![], running: vec![], revoked: vec![], root_chain: vec![], catalog_stale: false, trust_broken: None, recorded_root: 0, next: 1 }
    }

    pub fn get(&self, install: &str) -> Option<&Install> { self.installs.iter().find(|i| i.install == install) }
    fn get_mut(&mut self, install: &str) -> Result<&mut Install, Why> { self.installs.iter_mut().find(|i| i.install == install).ok_or(Why::NotFound) }

    // ---- persistence: package files by digest, then one state file switched by rename ----

    fn write_package(&self, digest: &str, canonical: &str) {
        let p = self.dir.join("packages").join(format!("{digest}.vpscript"));
        if !p.exists() {
            let t = p.with_extension("tmp");
            fs::write(&t, canonical).unwrap();
            fs::rename(&t, &p).unwrap();
        }
    }

    fn state(&self) -> Json {
        let installs = self.installs.iter().map(|i| Json::obj([
            ("install", Json::str(i.install.clone())), ("origin", i.origin.to_json()), ("id", Json::str(i.id.clone())),
            ("active", i.active.to_json()), ("previous", i.previous.as_ref().map(Version::to_json).unwrap_or(Json::Null)),
            ("disabled", i.disabled.clone().map(Json::str).unwrap_or(Json::Null)), ("grants", obj_strs(&i.grants)),
            ("secrets", obj_strs(&i.secrets)), ("settings", i.settings.clone()), ("deferred", i.deferred.clone().map(Json::str).unwrap_or(Json::Null)),
        ])).collect();
        Json::obj([
            ("next", Json::Int(self.next as i64)), ("highest", Json::Int(self.highest as i64)),
            ("lastSuccess", self.last_success.map(Json::Int).unwrap_or(Json::Null)),
            ("catalog", self.catalog.as_ref().map(|c| c.body.clone()).unwrap_or(Json::Null)),
            ("risk", obj_strs(&self.risk)), ("installs", Json::Arr(installs)),
            ("revoked", Json::Arr(self.revoked.iter().map(|(a, b, c)| obj_strs(&[a.clone(), b.clone(), c.clone()])).collect())),
            ("rootChain", Json::Arr(self.root_chain.clone())), ("catalogStale", Json::Bool(self.catalog_stale)),
            ("rootVersion", Json::Int(self.root.version.max(self.recorded_root) as i64)),
        ])
    }

    fn commit(&self, fault: Fault) -> Result<(), Why> {
        let p = self.dir.join("library.json");
        let t = self.dir.join("library.json.tmp");
        fs::write(&t, encode_jcs(&self.state())).unwrap();
        if fault == Fault::AfterStateTemp { return Err(Why::Interrupted); }
        fs::rename(&t, &p).unwrap();
        Ok(())
    }

    /// Restart: read the last complete state; a leftover temp file is ignored, and a
    /// package whose bytes no longer match its digest disables that install.
    pub fn recover(dir: &Path, platform: &'static str, host: Vec<Component>, root: Root) -> Library {
        let mut lib = Library::new(dir, platform, host, root);
        let _ = fs::remove_file(dir.join("library.json.tmp"));
        let Ok(text) = fs::read_to_string(dir.join("library.json")) else { return lib };
        let st = parse(&text, &ParseOptions::WIRE).expect("library state");
        lib.next = st.get("next").and_then(Json::as_int).unwrap() as u64;
        lib.highest = st.get("highest").and_then(Json::as_int).unwrap() as u64;
        lib.last_success = st.get("lastSuccess").and_then(Json::as_int);
        lib.catalog = st.get("catalog").filter(|c| **c != Json::Null).map(|b| Catalog { body: b.clone() });
        lib.risk = strs(st.get("risk"));
        lib.revoked = st.get("revoked").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|t| match strs(Some(t)).as_slice() {
            [a, b, c] => Some((a.clone(), b.clone(), c.clone())), _ => None }).collect();
        // Re-verify each stored rotation from the preinstalled root. A record no newer than
        // the root the app ships is simply covered by it (an app update); a newer record that
        // does not verify, or a recorded root version the records no longer reach, is a
        // broken chain (X-P26-1): the device must not fall back to an older root and trust a
        // rotated-out key again, so the raw records are kept and catalog intake stops.
        let chain = st.get("rootChain").and_then(Json::as_arr).unwrap_or(&[]);
        for (n, env) in chain.iter().enumerate() {
            let v = env.get("signed").and_then(|s| s.get("version")).and_then(Json::as_int).unwrap_or(i64::MAX);
            if v >= 0 && (v as u64) <= lib.root.version { continue; }
            match crate::sign::rotate(&lib.root, env) {
                Ok(r) => { lib.root = r; lib.root_chain.push(env.clone()); }
                Err(e) => { lib.trust_broken = Some(format!("第 {} 条根轮换记录无法验证（{e:?}）", n + 1)); break }
            }
        }
        lib.recorded_root = st.get("rootVersion").and_then(Json::as_int).map(|v| v.max(0) as u64).unwrap_or(0);
        if lib.trust_broken.is_none() && lib.recorded_root > lib.root.version {
            lib.trust_broken = Some(format!("记录的可信根 v{} 高于可验证的 v{}", lib.recorded_root, lib.root.version));
        }
        if lib.trust_broken.is_some() { lib.root_chain = chain.to_vec(); }
        lib.catalog_stale = st.get("catalogStale").and_then(Json::as_bool).unwrap_or(false);
        for i in st.get("installs").and_then(Json::as_arr).unwrap() {
            let mut inst = Install {
                install: s(i, "install").into(), origin: Origin::from_json(i.get("origin").unwrap()), id: s(i, "id").into(),
                active: Version::from_json(i.get("active").unwrap()),
                previous: i.get("previous").filter(|p| **p != Json::Null).map(Version::from_json),
                disabled: i.get("disabled").and_then(Json::as_str).map(str::to_string), grants: strs(i.get("grants")),
                secrets: strs(i.get("secrets")), settings: i.get("settings").cloned().unwrap(), deferred: i.get("deferred").and_then(Json::as_str).map(str::to_string),
            };
            if lib.read_package(&inst.active.digest).is_none() { inst.disabled = Some("本地包损坏，等待修复".into()); }
            lib.installs.push(inst);
        }
        // P10-03: a restart continues no task, so bytes left by an interrupted switch or by
        // tasks that ended with the process are no longer referenced.
        if let Ok(rd) = fs::read_dir(dir.join("packages")) {
            for e in rd.flatten() { if e.path().extension().is_some_and(|x| x == "tmp") { let _ = fs::remove_file(e.path()); } }
        }
        lib.sweep();
        lib
    }

    /// The canonical text of a stored version, verified against its digest.
    pub fn read_package(&self, digest: &str) -> Option<String> {
        let t = fs::read_to_string(self.dir.join("packages").join(format!("{digest}.vpscript"))).ok()?;
        (sha256_hex(t.as_bytes()) == digest).then_some(t)
    }

    fn fresh_id(&mut self) -> String { let i = format!("inst-{:04}", self.next); self.next += 1; i }

    // ---- private and local installs -------------------------------------------------

    /// "安装此版本": a new local install identity, even for the same id, name, digest or a
    /// higher version than something already installed.
    pub fn install(&mut self, p: &Preview) -> Result<String, Why> {
        if let Origin::Curated(_) = p.origin { return Err(Why::CuratedOnlyFromCatalog); }
        let pkg = import_text(&p.source, &cs_checks::Es2022Strict).map_err(Why::Format)?;
        let inst = self.fresh_id();
        self.write_package(&pkg.digest, &pkg.canonical);
        let v = Version { version: p.version.clone(), digest: pkg.digest, raw: p.raw.clone(), unit: None, manifest: p.manifest.clone(), settings: Json::Obj(vec![]) };
        self.installs.push(Install { install: inst.clone(), origin: p.origin.clone(), id: p.id.clone(), active: v, previous: None, disabled: None, grants: vec![], secrets: vec![], settings: Json::Obj(vec![]), deferred: None });
        self.commit(Fault::None)?;
        Ok(inst)
    }

    /// The difference shown before "替换此版本" on a private or local install.
    pub fn replace_diff(&self, install: &str, p: &Preview) -> Result<Diff, Why> {
        let i = self.get(install).ok_or(Why::NotFound)?;
        if let Origin::Curated(_) = i.origin { return Err(Why::CuratedOnlyFromCatalog); }
        if let Origin::Curated(_) = p.origin { return Err(Why::CuratedOnlyFromCatalog); }
        if i.id != p.id { return Err(Why::NotSameId); }
        if version(&p.version) <= version(&i.active.version) { return Err(Why::NotNewer); }
        let binding = sha256_hex(format!("{install}\0{}\0{}\0{}", i.active.digest, p.digest, p.origin.label()).as_bytes());
        let mut d = diff(&i.active.manifest, &p.manifest, &i.settings, binding);
        if i.origin != p.origin { d.origin = Some((i.origin.label(), p.origin.label())); }
        Ok(d)
    }

    /// Continue that install's local chain. Trust, credentials and grants are not inherited;
    /// the install's origin becomes the new text's origin.
    pub fn replace(&mut self, install: &str, p: &Preview, confirmed: &Diff) -> Result<(), Why> {
        let d = self.replace_diff(install, p)?;
        if d != *confirmed { return Err(Why::ConfirmStale); }
        let pkg = import_text(&p.source, &cs_checks::Es2022Strict).map_err(Why::Format)?;
        self.write_package(&pkg.digest, &pkg.canonical);
        let i = self.get_mut(install)?;
        let (settings, _) = migrate(&i.settings, &p.manifest);
        let mut old = i.active.clone();
        old.settings = i.settings.clone();
        i.previous = Some(old);
        i.active = Version { version: p.version.clone(), digest: pkg.digest, raw: p.raw.clone(), unit: None, manifest: p.manifest.clone(), settings: settings.clone() };
        i.origin = p.origin.clone();
        i.settings = settings;
        i.grants.clear();
        i.secrets.clear();
        self.commit(Fault::None)?;
        self.sweep();
        Ok(())
    }

    // ---- the trusted catalog ----------------------------------------------------------

    /// Apply a downloaded catalog. On refusal nothing changes. On acceptance, risk disables
    /// and revocations apply first (even with nothing to install), then offers are computed.
    pub fn refresh(&mut self, env: &Json, now: i64) -> Result<Applied, Refusal> {
        if self.trust_broken.is_some() { return Err(Refusal::TrustChain); }
        let c = accept(&self.root, env, self.highest, self.last_success, now, self.catalog.as_ref())?;
        self.highest = c.revision();
        self.last_success = Some(now);
        for d in c.body.get("riskDisabled").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(Json::as_str) {
            if !self.risk.iter().any(|r| r == d) { self.risk.push(d.into()); }
        }
        // Only a newer trusted, explicit lift clears a risk disable.
        self.risk.retain(|d| !(c.lifted(d) && !c.risk_disabled(d)));
        for r in c.body.get("revoked").and_then(Json::as_arr).unwrap_or(&[]) {
            let t = (s(r, "source").to_string(), s(r, "id").to_string(), s(r, "version").to_string());
            if !self.revoked.contains(&t) { self.revoked.push(t); }
        }
        self.catalog = Some(c);
        self.catalog_stale = false;
        let mut applied = Applied::default();
        for idx in 0..self.installs.len() {
            let reason = self.status_block(&self.installs[idx], now);
            let inst = &mut self.installs[idx];
            match reason {
                Some(r @ (Why::RiskDisabled | Why::Revoked)) => {
                    let label = if r == Why::RiskDisabled { "内容风险禁用" } else { "发布撤回" };
                    inst.disabled = Some(label.into());
                    applied.disabled.push((inst.install.clone(), label));
                }
                _ => {
                    // A lift (or a cleared revocation) re-enables only what the catalog itself disabled.
                    if matches!(inst.disabled.as_deref(), Some("内容风险禁用") | Some("发布撤回")) { inst.disabled = None; }
                }
            }
        }
        // In-flight tasks on a revoked or risk-disabled snapshot stop by the cancel path.
        // P10-03: judged per task by the exact version it runs on, which may be the kept
        // previous one (or one already out of both slots) after an update; a task on another
        // version of the same install is not touched.
        let stopped: Vec<(String, String)> = self.running.iter().filter(|(i, d)| self.task_blocked(i, d)).cloned().collect();
        for (i, _) in &stopped { if !applied.stop.contains(i) { applied.stop.push(i.clone()); } }
        self.running.retain(|t| !stopped.contains(t));
        applied.offers = self.offers(now);
        let _ = self.commit(Fault::None);
        self.sweep();
        Ok(applied)
    }

    /// P10-06: what the user can do about a refused start, in words. `None` when nothing on
    /// this page helps (the refusal says enough).
    fn recovery(&self, i: &Install, why: &Why) -> Option<String> {
        let prev = i.previous.as_ref().filter(|p| !self.risk.contains(&p.digest) && match (&i.origin, &self.catalog) {
            (Origin::Curated(src), Some(c)) => !self.is_revoked(c, src, &i.id, &p.version),
            _ => true,
        }).map(|p| p.version.clone());
        Some(match why {
            Why::Disabled(r) if r == USER_DISABLED => "重新启用".into(),
            Why::Disabled(_) => match &prev { Some(v) => format!("回退到 {v}，或删除后重新安装"), None => "删除后重新安装".into() },
            Why::Revoked | Why::RiskDisabled => match &prev { Some(v) => format!("回退到 {v}"), None => "删除，或等待目录提供新版本".into() },
            Why::CatalogExpired | Why::NoCatalog => "联网刷新目录".into(),
            Why::NotInCatalog => "联网刷新目录；仍没有该版本时回退或删除".into(),
            Why::ComponentChanged => "等待宿主组件恢复到审核时的版本，或删除".into(),
            Why::Platform => "本机不能运行：可以查看源码或删除".into(),
            Why::Sdk => "升级宿主后再运行，或删除草稿".into(),
            _ => return None,
        })
    }

    /// P10-05: revoked by the cached catalog or by any trusted catalog seen before.
    fn is_revoked(&self, c: &Catalog, src: &str, id: &str, ver: &str) -> bool {
        c.revoked(src, id, ver) || self.revoked.iter().any(|(a, b, v)| a == src && b == id && v == ver)
    }

    /// P10-05: apply a root rotation (version N+1, signed by the old and the new root role's
    /// thresholds). Kept across restarts. If the catalog role changed, the cached catalog can
    /// no longer install or update until a refresh under the new root.
    pub fn rotate_root(&mut self, env: &Json) -> Result<(), crate::sign::RootRefusal> {
        if self.trust_broken.is_some() { return Err(crate::sign::RootRefusal::TrustChain); }
        let next = crate::sign::rotate(&self.root, env)?;
        if next.catalog != self.root.catalog && self.catalog.is_some() { self.catalog_stale = true; }
        self.root = next;
        self.root_chain.push(env.clone());
        let _ = self.commit(Fault::None);
        Ok(())
    }

    /// P10-03: whether the newest trusted state stops a task running `digest` for `install`.
    fn task_blocked(&self, install: &str, digest: &str) -> bool {
        if self.risk.iter().any(|r| r == digest) { return true; }
        let (Some(i), Some(c)) = (self.get(install), self.catalog.as_ref()) else { return false };
        let Origin::Curated(src) = &i.origin else { return false };
        let ver = [Some(&i.active), i.previous.as_ref()].into_iter().flatten().find(|v| v.digest == digest).map(|v| v.version.clone())
            .or_else(|| self.read_package(digest).and_then(|t| import_text(&t, &cs_checks::Es2022Strict).ok()).map(|p| s(&p.manifest, "version").to_string()));
        ver.map(|v| self.is_revoked(c, src, &i.id, &v)).unwrap_or(false)
    }

    /// P10-03: package bytes still referenced by an install's active or kept previous version,
    /// or by a running task.
    fn referenced(&self) -> Vec<String> {
        let mut r: Vec<String> = self.installs.iter().flat_map(|i| [Some(i.active.digest.clone()), i.previous.as_ref().map(|p| p.digest.clone())]).flatten().collect();
        r.extend(self.running.iter().map(|(_, d)| d.clone()));
        r
    }

    /// P10-03: remove package files nothing refers to any more. Runs only after the state that
    /// dropped the reference is committed (or on restart), so a failed switch never loses the
    /// version still in use. Returns the removed digests.
    pub fn sweep(&self) -> Vec<String> {
        let keep = self.referenced();
        let mut gone = vec![];
        let Ok(rd) = fs::read_dir(self.dir.join("packages")) else { return gone };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(d) = name.strip_suffix(".vpscript") else { continue };
            if !keep.iter().any(|k| k == d) && fs::remove_file(e.path()).is_ok() { gone.push(d.to_string()); }
        }
        gone.sort();
        gone
    }

    /// Why this install's active version may not run now, by the newest trusted state.
    fn status_block(&self, i: &Install, now: i64) -> Option<Why> {
        if self.risk.contains(&i.active.digest) { return Some(Why::RiskDisabled); }
        if let (Origin::Curated(src), Some(c)) = (&i.origin, &self.catalog) {
            if self.is_revoked(c, src, &i.id, &i.active.version) { return Some(Why::Revoked); }
            if now >= c.expires() { return Some(Why::CatalogExpired); }
        }
        None
    }

    pub fn offers(&self, _now: i64) -> Vec<Offer> {
        let Some(c) = &self.catalog else { return vec![] };
        let mut out = Vec::new();
        for i in &self.installs {
            let Origin::Curated(src) = &i.origin else { continue };
            let Some(e) = c.latest(src, &i.id) else { continue };
            if self.is_revoked(c, src, &i.id, s(e, "version")) { continue; }
            if version(s(e, "version")) <= version(&i.active.version) || c.risk_disabled(s(e, "canonicalSha256")) || self.risk.iter().any(|r| r == s(e, "canonicalSha256")) { continue; }
            out.push(self.offer_for(i, e, c));
        }
        out
    }

    fn offer_for(&self, i: &Install, e: &Json, c: &Catalog) -> Offer {
        let unit = s(e, "unit").to_string();
        let binding = sha256_hex(format!("{}\0{}\0{}\0{}", i.install, i.active.unit.clone().unwrap_or_default(), unit, c.revision()).as_bytes());
        // The entry carries capabilities, not the manifest: build a comparable shape.
        let new = Json::obj([
            ("version", e.get("version").cloned().unwrap()), ("output", e.get("output").cloned().unwrap()), ("platforms", e.get("platforms").cloned().unwrap()),
            ("tier", e.get("tier").cloned().unwrap()), ("permissions", Json::Arr(vec![])), ("dependencies", e.get("components").cloned().unwrap()),
            ("settings", e.get("settings").cloned().unwrap_or(Json::Arr(vec![]))),
        ]);
        let mut d = diff(&self.comparable(&i.active.manifest, i), &new, &i.settings, binding);
        let old_caps: Vec<String> = caps_of(&i.active.manifest);
        let new_caps: Vec<String> = e.get("capabilities").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
        d.added = new_caps.iter().filter(|x| !old_caps.contains(x)).cloned().collect();
        d.removed = old_caps.iter().filter(|x| !new_caps.contains(x)).cloned().collect();
        Offer { install: i.install.clone(), entry_unit: unit, to: s(e, "version").into(), diff: d }
    }

    fn comparable(&self, m: &Json, i: &Install) -> Json {
        let comps = match (&self.catalog, &i.origin) {
            (Some(c), Origin::Curated(src)) => c.entry(src, &i.id, &i.active.version).and_then(|e| e.get("components").cloned()).unwrap_or(Json::Arr(vec![])),
            _ => Json::Arr(vec![]),
        };
        Json::obj([("version", m.get("version").cloned().unwrap()), ("output", m.get("output").cloned().unwrap()), ("platforms", m.get("platforms").cloned().unwrap()),
                   ("tier", m.get("tier").cloned().unwrap()), ("permissions", Json::Arr(vec![])), ("dependencies", comps)])
    }

    /// Re-verify a catalog entry and its downloaded bytes against this host, now.
    fn verify_entry(&self, e: &Json, bytes: &[u8], now: i64) -> Result<Package, Why> {
        let c = self.catalog.as_ref().ok_or(Why::NoCatalog)?;
        if self.catalog_stale { return Err(Why::NoCatalog); }
        if now >= c.expires() || self.last_success.map(|t| now < t).unwrap_or(false) { return Err(Why::CatalogExpired); }
        let (src, id, ver) = (s(e, "source"), s(e, "id"), s(e, "version"));
        if c.entry(src, id, ver).map(|x| x != e).unwrap_or(true) { return Err(Why::NotInCatalog); }
        if self.risk.iter().any(|r| r == s(e, "canonicalSha256")) || c.risk_disabled(s(e, "canonicalSha256")) { return Err(Why::RiskDisabled); }
        if self.is_revoked(c, src, id, ver) { return Err(Why::Revoked); }
        if s(e, "tier") != "normal" { return Err(Why::HighTierNotCurated); }
        if sha256_hex(bytes) != s(e, "rawSha256") { return Err(Why::BytesMismatch); }
        let pkg = import_bytes(bytes, &cs_checks::Es2022Strict).map_err(Why::Format)?;
        if pkg.digest != s(e, "canonicalSha256") { return Err(Why::BytesMismatch); }
        if check_sdk(&pkg).is_err() { return Err(Why::Sdk); }
        if !pkg.manifest.get("platforms").and_then(Json::as_arr).unwrap().iter().any(|p| p.as_str() == Some(self.platform)) { return Err(Why::Platform); }
        self.components_match(e)?;
        Ok(pkg)
    }

    /// The host's components must be the exact versions the review covered.
    fn components_match(&self, e: &Json) -> Result<(), Why> {
        for comp in e.get("components").and_then(Json::as_arr).unwrap_or(&[]) {
            let ok = self.host.iter().any(|h| h.key == s(comp, "key") && h.version == s(comp, "version"));
            if !ok { return Err(Why::ComponentChanged); }
        }
        Ok(())
    }

    /// First install of a curated entry: same preview path, then a new install identity.
    pub fn install_curated(&mut self, e: &Json, bytes: &[u8], now: i64) -> Result<String, Why> {
        if self.trust_broken.is_some() { return Err(Why::TrustChain); }
        let c = self.catalog.as_ref().ok_or(Why::NoCatalog)?;
        if c.delisted(s(e, "id"), s(e, "version")) { return Err(Why::Delisted); }
        let pkg = self.verify_entry(e, bytes, now)?;
        let inst = self.fresh_id();
        self.write_package(&pkg.digest, &pkg.canonical);
        let v = Version { version: s(e, "version").into(), digest: pkg.digest, raw: s(e, "rawSha256").into(), unit: Some(s(e, "unit").into()), manifest: pkg.manifest, settings: Json::Obj(vec![]) };
        self.installs.push(Install { install: inst.clone(), origin: Origin::Curated(s(e, "source").into()), id: s(e, "id").into(), active: v, previous: None, disabled: None, grants: vec![], secrets: vec![], settings: Json::Obj(vec![]), deferred: None });
        self.commit(Fault::None)?;
        Ok(inst)
    }

    /// Confirmed update: stage, re-verify the whole unit by the newest trusted state, then
    /// switch atomically. A newer v3 seen meanwhile does not replace the v2 being confirmed,
    /// but any change to v2 itself (or a revocation) voids the confirmation.
    pub fn update(&mut self, offer: &Offer, bytes: &[u8], now: i64, fault: Fault) -> Result<(), Why> {
        if self.trust_broken.is_some() { return Err(Why::TrustChain); }
        let i = self.get(&offer.install).ok_or(Why::NotFound)?.clone();
        let Origin::Curated(src) = &i.origin else { return Err(Why::CuratedOnlyFromCatalog) };
        let c = self.catalog.clone().ok_or(Why::NoCatalog)?;
        let e = c.entry(src, &i.id, &offer.to).cloned().ok_or(Why::NotInCatalog)?;
        if s(&e, "unit") != offer.entry_unit { return Err(Why::ConfirmStale); }
        let pkg = self.verify_entry(&e, bytes, now)?;
        // The binding names the old unit, the new unit and the catalog revision the user saw;
        // a later revision is fine only if the entry and its statuses are unchanged.
        let fresh = self.offer_for(&i, &e, &c);
        // A later catalog revision alone is harmless. Recheck every displayed change,
        // including settings saved after the confirmation screen was opened.
        let confirmed = Diff { binding: fresh.diff.binding.clone(), ..offer.diff.clone() };
        if fresh.diff != confirmed { return Err(Why::ConfirmStale); }
        self.write_package(&pkg.digest, &pkg.canonical);
        if fault == Fault::AfterPackageWrite { return Err(Why::Interrupted); }
        let before = self.installs.clone();
        let inst = self.get_mut(&offer.install)?;
        let (settings, _) = migrate(&inst.settings, &pkg.manifest);
        let mut old = inst.active.clone();
        old.settings = inst.settings.clone();
        inst.previous = Some(old);
        inst.active = Version { version: offer.to.clone(), digest: pkg.digest, raw: s(&e, "rawSha256").into(), unit: Some(s(&e, "unit").into()), manifest: pkg.manifest, settings: settings.clone() };
        inst.settings = settings;
        inst.grants.clear();
        inst.secrets.clear();
        inst.deferred = None;
        // P10-02: a switch clears what the old version's state caused (catalog labels, a broken
        // package), never the user's own disable.
        if inst.disabled.as_deref() != Some(USER_DISABLED) { inst.disabled = None; }
        if let Err(w) = self.commit(fault) { self.installs = before; return Err(w); }
        self.sweep();
        Ok(())
    }

    pub fn defer(&mut self, install: &str, to: &str) -> Result<(), Why> {
        self.get_mut(install)?.deferred = Some(to.into());
        self.commit(Fault::None)
    }

    /// A separate version choice back to the kept previous version. It never lowers the
    /// highest trusted revision or ignores a revocation, and old grants are not reused.
    pub fn rollback(&mut self, install: &str, now: i64) -> Result<(), Why> {
        let i = self.get(install).ok_or(Why::NotFound)?.clone();
        let prev = i.previous.clone().ok_or(Why::NoPrevious)?;
        if self.risk.contains(&prev.digest) { return Err(Why::RiskDisabled); }
        let text = self.read_package(&prev.digest).ok_or(Why::NoPrevious)?;
        let pkg = import_text(&text, &cs_checks::Es2022Strict).map_err(Why::Format)?;
        if pkg.digest != prev.digest { return Err(Why::NoPrevious); }
        if check_sdk(&pkg).is_err() { return Err(Why::Sdk); }
        if !pkg.manifest.get("platforms").and_then(Json::as_arr).unwrap().iter().any(|p| p.as_str() == Some(self.platform)) { return Err(Why::Platform); }
        if let Origin::Curated(src) = &i.origin {
            let c = self.catalog.as_ref().ok_or(Why::NoCatalog)?;
            if now >= c.expires() || self.last_success.map(|t| now < t).unwrap_or(false) { return Err(Why::CatalogExpired); }
            if self.is_revoked(c, src, &i.id, &prev.version) { return Err(Why::Revoked); }
            let e = c.entry(src, &i.id, &prev.version).ok_or(Why::NotInCatalog)?;
            if Some(s(e, "unit")) != prev.unit.as_deref() { return Err(Why::NotInCatalog); }
            self.components_match(e)?;
        }
        let inst = self.get_mut(install)?;
        let mut cur = inst.active.clone();
        cur.settings = inst.settings.clone();
        let (settings, _) = migrate(&prev.settings, &prev.manifest);
        inst.active = prev;
        inst.previous = Some(cur.clone());
        inst.settings = settings;
        inst.grants.clear();
        inst.secrets.clear();
        inst.deferred = Some(cur.version);
        // P10-02: a switch clears what the old version's state caused (catalog labels, a broken
        // package), never the user's own disable.
        if inst.disabled.as_deref() != Some(USER_DISABLED) { inst.disabled = None; }
        self.commit(Fault::None)
    }

    /// Before a new task: the active version must still be allowed by the newest trusted
    /// state and the host's components must be unchanged.
    pub fn can_start(&self, install: &str, now: i64) -> Result<(), Why> {
        let i = self.get(install).ok_or(Why::NotFound)?;
        if let Some(b) = self.status_block(i, now) { return Err(b); }
        if let Some(d) = &i.disabled { return Err(Why::Disabled(d.clone())); }
        // P9-05: a private install may hold a draft whose SDK this host cannot run (the
        // preview says so and install keeps it); it never starts. Checked on the stored
        // bytes, before the platform, the same order as the offline check and host prepare.
        let text = self.read_package(&i.active.digest).ok_or(Why::Disabled("本地包损坏".into()))?;
        let pkg = import_text(&text, &cs_checks::Es2022Strict).map_err(|_| Why::Disabled("本地包损坏".into()))?;
        if check_sdk(&pkg).is_err() { return Err(Why::Sdk); }
        if !i.active.manifest.get("platforms").and_then(Json::as_arr).unwrap().iter().any(|p| p.as_str() == Some(self.platform)) { return Err(Why::Platform); }
        if let Origin::Curated(src) = &i.origin {
            let c = self.catalog.as_ref().ok_or(Why::NoCatalog)?;
            if self.last_success.map(|t| now < t).unwrap_or(false) { return Err(Why::CatalogExpired); }
            let e = c.entry(src, &i.id, &i.active.version).ok_or(Why::NotInCatalog)?;
            self.components_match(e)?;
        }
        Ok(())
    }

    pub fn start(&mut self, install: &str, now: i64) -> Result<String, Why> {
        self.can_start(install, now)?;
        let d = self.get(install).unwrap().active.digest.clone();
        self.running.push((install.into(), d.clone()));
        Ok(d)
    }

    /// P10-03: a task ended (result taken, failed or cancelled). It releases its own
    /// reference only; a task already stopped by a revocation is gone and cannot deliver.
    pub fn finish(&mut self, install: &str, digest: &str) -> Result<Finished, Why> {
        let at = self.running.iter().position(|(i, d)| i == install && d == digest).ok_or(Why::NotFound)?;
        let text = self.read_package(digest).ok_or(Why::NotFound)?;
        let pkg = import_text(&text, &cs_checks::Es2022Strict).map_err(Why::Format)?;
        let version = s(&pkg.manifest, "version").to_string();
        self.running.remove(at);
        self.sweep();
        Ok(Finished { install: install.into(), digest: digest.into(), version })
    }

    pub fn grant(&mut self, install: &str, op: &str) -> Result<(), Why> {
        let i = self.get_mut(install)?;
        if !i.grants.iter().any(|g| g == op) { i.grants.push(op.into()); }
        self.commit(Fault::None)
    }

    pub fn bind_secret(&mut self, install: &str, key: &str) -> Result<(), Why> {
        let i = self.get_mut(install)?;
        if !i.secrets.iter().any(|g| g == key) { i.secrets.push(key.into()); }
        self.commit(Fault::None)
    }

    /// Save one non-secret setting value; it must fit the active manifest's field.
    pub fn set(&mut self, install: &str, key: &str, value: Json) -> Result<(), Why> {
        let i = self.get_mut(install)?;
        let probe = Json::Obj(vec![(key.to_string(), value.clone())]);
        if !migrate(&probe, &i.active.manifest).1.is_empty() { return Err(Why::NotFound); }
        let mut kv: Vec<(String, Json)> = i.settings.as_obj().unwrap_or(&[]).iter().filter(|(k, _)| k != key).cloned().collect();
        kv.push((key.into(), value));
        i.settings = Json::Obj(kv);
        self.commit(Fault::None)
    }

    pub fn disable(&mut self, install: &str, on: bool) -> Result<(), Why> {
        let i = self.get_mut(install)?;
        if on { i.disabled = Some(USER_DISABLED.into()); }
        else if i.disabled.as_deref() == Some(USER_DISABLED) { i.disabled = None; }
        self.commit(Fault::None)
    }

    /// Three separate removals; none touches another script.
    pub fn remove(&mut self, install: &str, what: Remove) -> Result<(), Why> {
        match what {
            Remove::Script => {
                if self.running.iter().any(|(i, _)| i == install) { return Err(Why::Disabled("仍有进行中的任务".into())); }
                let n = self.installs.len();
                self.installs.retain(|i| i.install != install);
                if self.installs.len() == n { return Err(Why::NotFound); }
            }
            Remove::Settings => { self.get_mut(install)?.settings = Json::Obj(vec![]); }
            Remove::Secrets => { self.get_mut(install)?.secrets.clear(); }
        }
        self.commit(Fault::None)?;
        self.sweep();
        Ok(())
    }

    /// Share as text: manifest, code and declared assets only (the canonical package).
    /// Settings, bindings, grants, history and results are never part of it.
    pub fn share(&self, install: &str) -> Result<String, Why> {
        let i = self.get(install).ok_or(Why::NotFound)?;
        let text = self.read_package(&i.active.digest).ok_or(Why::NotFound)?;
        if secret_like(&text) { return Err(Why::SecretInSource); }
        Ok(text)
    }

    /// P10-01: the library page's list as the host knows it, one row per install in the shape
    /// the page model takes (ui/src/library.js `Install`), plus the platforms, whether the
    /// stored version is a draft this host cannot run, and what the host's own start check says
    /// right now. The page must never show a row as usable that `can_start` refuses.
    pub fn rows(&self, now: i64) -> Json {
        Json::Arr(self.installs.iter().map(|i| {
            let (origin, source) = match &i.origin {
                Origin::Curated(src) => ("curated", Json::str(src.clone())),
                Origin::Local => ("local", Json::Null),
                Origin::Private => ("private", Json::Null),
            };
            let disabled = match i.disabled.as_deref() {
                None => Json::Null,
                Some(USER_DISABLED) => Json::str("user"),
                Some("发布撤回") => Json::str("revoked"),
                Some("内容风险禁用") => Json::str("risk"),
                Some(_) => Json::str("broken"),
            };
            let text = self.read_package(&i.active.digest);
            let draft = text.as_deref().and_then(|t| import_text(t, &cs_checks::Es2022Strict).ok()).map(|p| check_sdk(&p).is_err()).unwrap_or(false);
            let start = self.can_start(&i.install, now);
            Json::obj([
                ("install", Json::str(i.install.clone())), ("origin", Json::str(origin)), ("source", source), ("id", Json::str(i.id.clone())),
                ("name", Json::str(s(&i.active.manifest, "name"))), ("version", Json::str(i.active.version.clone())), ("digest", Json::str(i.active.digest.clone())),
                ("previous", i.previous.as_ref().map(|p| Json::obj([("version", Json::str(p.version.clone())), ("digest", Json::str(p.digest.clone()))])).unwrap_or(Json::Null)),
                ("disabled", disabled), ("grants", obj_strs(&i.grants)), ("secrets", obj_strs(&i.secrets)), ("settings", i.settings.clone()),
                ("text", Json::str(text.unwrap_or_default())), ("running", Json::Int(self.running.iter().filter(|(x, _)| *x == i.install).count() as i64)),
                ("deferred", i.deferred.clone().map(Json::str).unwrap_or(Json::Null)),
                ("platforms", obj_strs(&strs(i.active.manifest.get("platforms")))), ("draft", Json::Bool(draft)),
                ("recovery", start.as_ref().err().and_then(|w| self.recovery(i, w)).map(Json::str).unwrap_or(Json::Null)),
                ("hostStart", match start { Ok(()) => Json::Null, Err(w) => Json::str(w.text()) }),
                ("pending", obj_strs(&caps_of(&i.active.manifest).into_iter().filter(|c| !i.grants.contains(c)).collect::<Vec<_>>())),
                ("unbound", obj_strs(&secret_keys(&i.active.manifest).into_iter().filter(|k| !i.secrets.contains(k)).collect::<Vec<_>>())),
            ])
        }).collect())
    }

    /// What the library page can say offline.
    pub fn freshness(&self, now: i64) -> Freshness {
        match (&self.catalog, self.last_success) {
            (None, _) | (_, None) => Freshness::Never,
            (Some(c), Some(t)) if now >= c.expires() => Freshness::Expired { last: t },
            (Some(_), Some(t)) => Freshness::Known { last: t },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remove { Script, Settings, Secrets }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness { Never, Known { last: i64 }, Expired { last: i64 } }

fn secret_keys(m: &Json) -> Vec<String> {
    m.get("settings").and_then(Json::as_arr).unwrap_or(&[]).iter()
        .filter(|f| f.get("type").and_then(Json::as_str) == Some("secret")).filter_map(|f| f.get("key").and_then(Json::as_str).map(str::to_string)).collect()
}

fn caps_of(m: &Json) -> Vec<String> {
    m.get("permissions").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|p| p.get("op").and_then(Json::as_str).map(str::to_string)).collect()
}
