//! P49 (decision 2026-12-19): explicit pairing for the wire 1.1 experimental code table.
//!
//! wire 1 stays the default and the handshake is unchanged (hello and ready still say wire 1).
//! A host uses the 1.1 table (one extra pair: STORE_FAILED in the call phase, host to executor
//! in finish) only with an executor binary that passed this pairing test, identified by the
//! SHA-256 of the binary. The test asks the binary for the tables it serves (a separate
//! invocation, never part of a run); only if it lists 1.1 does it run one synthetic probe run
//! (simulation, a ui.ask call, no service, no credential) in which the host answers the call
//! with finish STORE_FAILED/call. Confirmed only if that executor took it as a finish (exit 0)
//! and said so in its diagnostics. Without a confirmed pairing no 1.1 code is ever sent.
use crate::exec::{Child, ExecSide, Next};
use cs_contract::errors::WireVer;
use cs_contract::json::Json;
use cs_wire::msg::Msg;
use cs_wire::session::{Host, HostEvent};
use std::path::Path;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairing {
    pub exe_sha256: String,
    /// What `--wire-versions` printed ("" when the query failed).
    pub versions: String,
    /// Whether the probe run was made (only after the query listed 1.1).
    pub probed: bool,
    pub probe_exit: Option<i64>,
    pub probe_finish_seen: bool,
    pub confirmed: bool,
    pub detail: String,
}

impl Pairing {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![("exeSha256", Json::str(&self.exe_sha256)), ("versions", Json::str(&self.versions)), ("probed", Json::Bool(self.probed)),
            ("probeExit", self.probe_exit.map(Json::Int).unwrap_or(Json::Null)), ("probeFinishSeen", Json::Bool(self.probe_finish_seen)),
            ("confirmed", Json::Bool(self.confirmed)), ("detail", Json::str(&self.detail))])
    }
    /// The code table a run with this executor may use: 1.1 only for the very binary paired.
    pub fn wire_for(p: Option<&Pairing>, exe: &Path) -> WireVer {
        match p { Some(p) if p.confirmed && file_sha256(exe).as_deref() == Some(p.exe_sha256.as_str()) => WireVer::V11Lab, _ => WireVer::V1 }
    }
}

pub fn file_sha256(p: &Path) -> Option<String> { std::fs::read(p).ok().map(|b| cs_contract::sha256_hex(&b)) }

const PROBE: &str = include_str!("../../examples/text/packages/example.askecho.vps");

/// The explicit pairing test (see module doc).
pub fn pair(exe: &Path) -> Pairing {
    let exe_sha256 = file_sha256(exe).unwrap_or_default();
    let mut p = Pairing { exe_sha256, versions: String::new(), probed: false, probe_exit: None, probe_finish_seen: false, confirmed: false, detail: String::new() };
    let q = std::process::Command::new(exe).arg("--wire-versions").env_clear().output();
    match q {
        Ok(o) if o.status.success() => p.versions = String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Ok(o) => { p.detail = format!("版本查询没有成功（exit {:?}），按 wire 1", o.status.code()); return p; }
        Err(e) => { p.detail = format!("无法启动执行器（{:?}），按 wire 1", e.kind()); return p; }
    }
    if !p.versions.split_whitespace().any(|v| v == WireVer::V11Lab.as_str()) { p.detail = format!("执行器只列出 {}，按 wire 1", p.versions); return p; }
    // One synthetic probe run.
    p.probed = true;
    let ids = match crate::ids::RunIds::mint(&mut crate::ids::OsIds::default()) { Ok(i) => i, Err(_) => { p.detail = "运行号生成失败，按 wire 1".into(); return p; } };
    let mut child = Child::spawn_args(exe, &ids.run_id, crate::BUILD, None, &["--wire", "1.1"]);
    let mut n = 0u32;
    let mut host = Host::new(&ids.run_id, crate::BUILD, &ids.challenge, Box::new(move || { n += 1; format!("{:032x}", n) }));
    host.set_wire(WireVer::V11Lab);
    let w = Duration::from_millis(5_000);
    let frame = |nx: Next| match nx { Next::Frame(b) => Some(b), _ => None };
    let ok = (|| {
        let r = frame(child.hello(&host.hello(), w))?;
        if !host.receive(&r).contains(&HostEvent::Ready) { return None; }
        let pkg = cs_contract::package::import_text(PROBE, &cs_contract::package::StructuralOnly).ok()?;
        let start = Msg::Start { run_id: ids.run_id.clone(), mode: "simulation".into(), platform: "windows".into(), source: pkg.canonical.clone(), package_digest: pkg.digest.clone(),
            input: Json::obj(vec![("kind", Json::str("text")), ("text", Json::str("配对"))]), settings: Json::Obj(vec![]), max_calls: 1, run_ms: 2_000 };
        let c = frame(child.send(&host.start(start), w))?;
        if !host.receive(&c).iter().any(|e| matches!(e, HostEvent::Call { .. })) { return None; }
        let fin = host.store_failed_call()?;
        Some(child.finish(Some(&fin)))
    })();
    if ok.is_none() { let _ = child.finish(None); }
    p.probe_exit = child.evidence().get("exit").and_then(Json::as_int);
    p.probe_finish_seen = child.diagnostics().iter().any(|l| l.contains("recv kind=finish end=STORE_FAILED"));
    p.confirmed = ok.is_some() && p.probe_exit == Some(0) && p.probe_finish_seen;
    p.detail = if p.confirmed { "已确认：执行器把 STORE_FAILED/call 当作终止并正常退出".into() } else { format!("探测未通过（exit {:?}），按 wire 1", p.probe_exit) };
    p
}
