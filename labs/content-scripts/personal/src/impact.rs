//! P37 (研究 A06): what an update would change in the user's own ways of using a script.
//!
//! Extends the existing version-difference page (catalog::library::Diff) with the user's
//! presets and samples. Nothing here runs code: the install preview never does, and samples
//! run only when the user asks (harness::samples::compare_versions). A report is bound to the
//! approved version, the candidate, every preset and sample revision, the permissions and the
//! revocation state; any change voids it and the switch must re-verify.
use crate::presets::{basis, compatibility, Preset};
use crate::samples::Verdict;
use crate::{jcs, Personal};
use cs_contract::json::Json;
use rusqlite::params;

/// The two versions, as the host knows them now.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub old: Json,
    pub new: Json,
    pub old_digest: String,
    pub new_digest: String,
    /// The old version may not run (revoked, disabled, no longer trusted): the reason.
    pub old_blocked: Option<String>,
    /// The existing trial permission lets the candidate be loaded for a simulation.
    pub trial_allowed: bool,
    /// Permissions the new version adds (catalog diff), as shown on the version page.
    pub perms_added: Vec<String>,
    /// Dependencies the new version needs that this host lacks.
    pub missing_deps: Vec<String>,
    /// Revocation state of both versions (part of the binding).
    pub revoked: (bool, bool),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetImpact { Unaffected, NeedsCheck(Vec<String>), LostDependency(Vec<String>), Rebind(Vec<String>) }
impl PresetImpact {
    pub fn label(&self) -> &'static str {
        match self { PresetImpact::Unaffected => "不受影响", PresetImpact::NeedsCheck(_) => "需检查", PresetImpact::LostDependency(_) => "失去依赖", PresetImpact::Rebind(_) => "绑定需重建" }
    }
    pub fn reasons(&self) -> &[String] { match self { PresetImpact::Unaffected => &[], PresetImpact::NeedsCheck(r) | PresetImpact::LostDependency(r) | PresetImpact::Rebind(r) => r } }
}

/// A sample on the report. `Old` is a result kept from before (not run now).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SampleImpact {
    NotRun,
    /// Waiting for the user to run it, or for a trial permission (P37-02).
    Pending(String),
    Skipped(String),
    Ran { old: Option<RunResult>, new: RunResult },
    Unknown(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunResult { pub verdict: Verdict, pub output: Option<String> }
impl SampleImpact {
    pub fn label(&self) -> String {
        match self {
            SampleImpact::NotRun => "未运行".into(),
            SampleImpact::Pending(w) => format!("待验证：{w}"),
            SampleImpact::Skipped(w) => format!("跳过：{w}"),
            SampleImpact::Unknown(w) => format!("未知：{w}"),
            SampleImpact::Ran { old, new } => {
                let changed = old.as_ref().map(|o| o.output != new.output).unwrap_or(false);
                format!("当前实跑：新版本{}{}", new.verdict.label(), if old.is_none() { "（旧版本未运行）" } else if changed { "，结果与旧版本不同" } else { "，结果与旧版本相同" })
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub binding: String,
    pub presets: Vec<(i64, String, PresetImpact)>,
    pub samples: Vec<(i64, String, SampleImpact)>,
    pub perms_added: Vec<String>,
    /// Always true: a passing sample never clears the confirmation.
    pub needs_confirm: bool,
}

fn secret_keys(m: &Json) -> Vec<String> {
    m.get("settings").and_then(Json::as_arr).unwrap_or(&[]).iter().filter(|f| f.get("type").and_then(Json::as_str) == Some("secret"))
        .map(|f| jcs(f)).collect()
}
fn credentials(m: &Json) -> Vec<String> {
    m.get("permissions").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|p| p.get("credential").map(|_| jcs(p))).collect()
}

/// One preset against the candidate.
pub fn preset_impact(c: &Candidate, p: &Preset) -> PresetImpact {
    if !c.missing_deps.is_empty() { return PresetImpact::LostDependency(c.missing_deps.iter().map(|d| format!("新版本需要本机没有的 {d}")).collect()); }
    let r = compatibility(&c.old, &c.new, &p.overrides);
    if r.iter().any(|x| x.contains("移除了")) { return PresetImpact::LostDependency(r); }
    if !r.is_empty() { return PresetImpact::NeedsCheck(r); }
    if secret_keys(&c.old) != secret_keys(&c.new) || credentials(&c.old) != credentials(&c.new) {
        return PresetImpact::Rebind(vec!["新版本改变了账号或凭据的绑定方式，运行前需要重新绑定".into()]);
    }
    PresetImpact::Unaffected
}

impl Personal {
    /// The binding of a report: everything whose change voids it.
    pub fn impact_binding(&self, install: &str, c: &Candidate) -> Result<String, crate::Error> {
        let presets: Vec<Json> = self.presets(install).map_err(|e| crate::Error::Store(e.text()))?.iter()
            .map(|p| Json::Arr(vec![Json::Int(p.id), Json::Int(p.revision), Json::str(&p.state)])).collect();
        let samples: Vec<Json> = self.samples(install).map_err(|e| crate::Error::Store(e.text()))?.iter()
            .map(|s| Json::Arr(vec![Json::Int(s.id), Json::Int(s.revision)])).collect();
        let b = Json::obj(vec![("old", Json::str(&c.old_digest)), ("new", Json::str(&c.new_digest)), ("presets", Json::Arr(presets)), ("samples", Json::Arr(samples)),
            ("perms", Json::Arr(c.perms_added.iter().map(Json::str).collect())), ("revoked", Json::Arr(vec![Json::Bool(c.revoked.0), Json::Bool(c.revoked.1)])),
            ("oldBlocked", c.old_blocked.as_deref().map(Json::str).unwrap_or(Json::Null))]);
        Ok(cs_contract::sha256_hex(jcs(&b).as_bytes()))
    }

    /// The report with no code run: presets judged, samples not yet run (or waiting).
    pub fn impact(&self, install: &str, c: &Candidate) -> Result<Report, crate::Error> {
        let presets: Vec<(i64, String, PresetImpact)> = self.presets(install).map_err(|e| crate::Error::Store(e.text()))?.iter()
            .map(|p| (p.id, p.name.clone(), preset_impact(c, p))).collect();
        let samples: Vec<(i64, String, SampleImpact)> = self.samples(install).map_err(|e| crate::Error::Store(e.text()))?.iter()
            .map(|s| (s.id, s.name.clone(), if c.trial_allowed { SampleImpact::NotRun } else { SampleImpact::Pending("没有试运行许可，候选版本不加载".into()) })).collect();
        // An update is always the user's to confirm (the existing version page); no sample
        // result, however good, takes that away.
        Ok(Report { binding: self.impact_binding(install, c)?, presets, samples, perms_added: c.perms_added.clone(), needs_confirm: true })
    }

    /// P37-04: a report is good only while nothing it was bound to has changed.
    pub fn impact_valid(&self, install: &str, c: &Candidate, r: &Report) -> bool {
        self.impact_binding(install, c).map(|b| b == r.binding).unwrap_or(false)
    }

    /// P37-05: switch the user's presets to the confirmed version, all or nothing. Samples are
    /// never rewritten. `fail_after` (tests) stops after that many preset updates.
    pub fn impact_apply(&mut self, install: &str, c: &Candidate, r: &Report, fail_after: Option<usize>) -> Result<Vec<(i64, Vec<String>)>, ApplyError> {
        if !self.impact_valid(install, c, r) { return Err(ApplyError::Stale); }
        let tx = self.conn.unchecked_transaction().map_err(|e| ApplyError::Store(e.to_string()))?;
        let mut marked = Vec::new();
        let presets = self.presets(install).map_err(|e| ApplyError::Store(e.text()))?;
        for (n, p) in presets.iter().enumerate() {
            if fail_after == Some(n) { return Err(ApplyError::Store("injected".into())); } // tx dropped: rolled back
            let why = compatibility(&c.old, &c.new, &p.overrides);
            if why.is_empty() { tx.execute("UPDATE pl_presets SET basis=?1 WHERE id=?2", params![basis(&c.new), p.id]) }
            else { marked.push((p.id, why.clone())); tx.execute("UPDATE pl_presets SET state='check', reason=?1 WHERE id=?2", params![why.join("\n"), p.id]) }
                .map_err(|e| ApplyError::Store(e.to_string()))?;
        }
        tx.commit().map_err(|e| ApplyError::Store(e.to_string()))?;
        Ok(marked)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApplyError { Stale, Store(String) }

/// What the version page shows (JSON for the view).
pub fn to_json(r: &Report, c: &Candidate) -> Json {
    let preset = |(id, name, i): &(i64, String, PresetImpact)| Json::obj(vec![("id", Json::Int(*id)), ("name", Json::str(name)), ("state", Json::str(i.label())),
        ("reasons", Json::Arr(i.reasons().iter().map(Json::str).collect()))]);
    let sample = |(id, name, i): &(i64, String, SampleImpact)| {
        let mut kv = vec![("id", Json::Int(*id)), ("name", Json::str(name)), ("state", Json::str(i.label()))];
        if let SampleImpact::Ran { old, new } = i {
            kv.push(("newOutput", new.output.as_deref().map(Json::str).unwrap_or(Json::Null)));
            kv.push(("oldOutput", old.as_ref().and_then(|o| o.output.as_deref()).map(Json::str).unwrap_or(Json::Null)));
            kv.push(("changed", Json::Bool(old.as_ref().map(|o| o.output != new.output).unwrap_or(false))));
        }
        Json::obj(kv)
    };
    Json::obj(vec![
        ("from", c.old.get("version").cloned().unwrap_or(Json::Null)), ("to", c.new.get("version").cloned().unwrap_or(Json::Null)),
        ("binding", Json::str(&r.binding)), ("permsAdded", Json::Arr(r.perms_added.iter().map(Json::str).collect())),
        ("oldBlocked", c.old_blocked.as_deref().map(Json::str).unwrap_or(Json::Null)),
        ("presets", Json::Arr(r.presets.iter().map(preset).collect())), ("samples", Json::Arr(r.samples.iter().map(sample).collect())),
        ("needsConfirm", Json::Bool(r.needs_confirm)),
    ])
}

