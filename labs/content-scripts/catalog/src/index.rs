//! Work order 50: the signed catalog index (L3) and how a device accepts it. Publishing
//! refuses an entry unless both reviews bind the same unit; the client refuses rollback,
//! expiry, bad signatures and clock anomalies and then keeps its last trusted state.

use crate::review::{reviews_agree, unit_digest, version};
use crate::sign::{envelope, Key, Root};
use cs_contract::json::Json;
use cs_contract::sha256_hex;

pub const CATALOG_KIND: &str = "catalog";

/// One reviewed release ready for the index.
#[derive(Clone, Debug)]
pub struct Release { pub unit: Json, pub auto: Json, pub human: Json, pub author: String, pub manifest: Json, pub reviewed_at: String }

/// Status changes the catalog carries (L4), strongest first: risk disable by canonical
/// digest, release revocation by source + id + version, delisting.
#[derive(Clone, Debug, Default)]
pub struct Notices {
    pub risk_disabled: Vec<String>,
    pub revoked: Vec<(String, String, String)>,
    pub delisted: Vec<(String, String)>,
    /// Explicit lifts of a risk disable, each by digest.
    pub lifted: Vec<String>,
}

fn entry(r: &Release) -> Json {
    let m = &r.manifest;
    let caps: Vec<Json> = m.get("permissions").and_then(Json::as_arr).unwrap_or(&[]).iter()
        .filter_map(|p| p.get("op").cloned()).collect();
    let human = r.human.get("signed").unwrap();
    Json::obj([
        ("source", r.unit.get("source").cloned().unwrap()),
        ("id", r.unit.get("id").cloned().unwrap()),
        ("version", r.unit.get("version").cloned().unwrap()),
        ("name", m.get("name").cloned().unwrap()),
        ("description", m.get("description").cloned().unwrap()),
        ("author", Json::str(r.author.clone())),
        ("format", Json::Int(1)),
        ("sdk", m.get("sdk").cloned().unwrap()),
        ("tier", m.get("tier").cloned().unwrap()),
        ("platforms", m.get("platforms").cloned().unwrap()),
        ("capabilities", Json::Arr(caps)),
        ("output", m.get("output").cloned().unwrap()),
        ("settings", m.get("settings").cloned().unwrap()),
        ("license", r.unit.get("license").cloned().unwrap()),
        ("sourceRevision", r.unit.get("sourceRevision").cloned().unwrap()),
        ("rawSha256", r.unit.get("rawSha256").cloned().unwrap()),
        ("canonicalSha256", r.unit.get("canonicalSha256").cloned().unwrap()),
        ("components", r.unit.get("components").cloned().unwrap()),
        ("services", r.unit.get("services").cloned().unwrap()),
        ("unit", Json::str(unit_digest(&r.unit))),
        ("autoRecord", Json::str(sha256_hex(cs_contract::json::encode_jcs(&r.auto).as_bytes()))),
        ("review", r.human.clone()),
        ("reviewedAt", Json::str(r.reviewed_at.clone())),
        ("reviewer", human.get("reviewer").cloned().unwrap()),
    ])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublishRefusal { Review(String, &'static str), Duplicate(String), RevisionNotIncreasing }

/// Build and sign the next catalog revision. `releases` holds every installable release
/// (older versions stay listed so a device can roll back to them).
#[allow(clippy::too_many_arguments)]
pub fn publish(root: &Root, signers: &[&Key], revision: u64, prev_revision: u64, issued: i64, expires: i64,
               releases: &[Release], notices: &Notices) -> Result<Json, PublishRefusal> {
    if revision <= prev_revision { return Err(PublishRefusal::RevisionNotIncreasing); }
    let mut entries = Vec::new();
    let mut seen: Vec<(String, String, String)> = Vec::new();
    for r in releases {
        let id = r.unit.get("id").and_then(Json::as_str).unwrap().to_string();
        reviews_agree(&r.unit, &r.auto, &r.human, &root.review, &r.author).map_err(|e| PublishRefusal::Review(id.clone(), e))?;
        let k = (r.unit.get("source").and_then(Json::as_str).unwrap().to_string(), id.clone(), r.unit.get("version").and_then(Json::as_str).unwrap().to_string());
        if seen.contains(&k) { return Err(PublishRefusal::Duplicate(id)); }
        seen.push(k);
        entries.push(entry(r));
    }
    let triple = |v: &[(String, String, String)]| Json::Arr(v.iter().map(|(s, i, ver)| Json::obj([("id", Json::str(i.clone())), ("source", Json::str(s.clone())), ("version", Json::str(ver.clone()))])).collect());
    let body = Json::obj([
        ("type", Json::str(CATALOG_KIND)),
        ("revision", Json::Int(revision as i64)),
        ("issued", Json::Int(issued)),
        ("expires", Json::Int(expires)),
        ("entries", Json::Arr(entries)),
        ("riskDisabled", Json::Arr(notices.risk_disabled.iter().map(|d| Json::str(d.clone())).collect())),
        ("revoked", triple(&notices.revoked)),
        ("delisted", Json::Arr(notices.delisted.iter().map(|(i, v)| Json::obj([("id", Json::str(i.clone())), ("version", Json::str(v.clone()))])).collect())),
        ("lifted", Json::Arr(notices.lifted.iter().map(|d| Json::str(d.clone())).collect())),
    ]);
    Ok(envelope(CATALOG_KIND, body, signers))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal { Malformed, BadSignature, Rollback, Expired, Clock, RootExpired,
    /// X-P26-1: the device's stored root rotations cannot be verified (see Library::recover).
    TrustChain }

impl Refusal {
    pub fn text(self) -> &'static str {
        match self {
            Refusal::Malformed => "目录格式无效",
            Refusal::BadSignature => "目录验签失败",
            Refusal::Rollback => "目录修订倒退",
            Refusal::Expired => "目录已过期",
            Refusal::Clock => "本机时间异常",
            Refusal::RootExpired => "可信根已过期",
            Refusal::TrustChain => "本机可信根记录无法验证，暂停接收目录",
        }
    }
}

/// A verified catalog body.
#[derive(Clone, Debug)]
pub struct Catalog { pub body: Json }

impl Catalog {
    pub fn revision(&self) -> u64 { self.body.get("revision").and_then(Json::as_int).unwrap() as u64 }
    pub fn expires(&self) -> i64 { self.body.get("expires").and_then(Json::as_int).unwrap() }
    pub fn entries(&self) -> &[Json] { self.body.get("entries").and_then(Json::as_arr).unwrap() }
    pub fn entry(&self, source: &str, id: &str, ver: &str) -> Option<&Json> {
        self.entries().iter().find(|e| s(e, "source") == source && s(e, "id") == id && s(e, "version") == ver)
    }
    /// Newest listed (not delisted) version of an id from a source.
    pub fn latest(&self, source: &str, id: &str) -> Option<&Json> {
        self.entries().iter()
            .filter(|e| s(e, "source") == source && s(e, "id") == id && !self.delisted(id, s(e, "version")) && !self.revoked(source, id, s(e, "version")))
            .max_by_key(|e| version(s(e, "version")))
    }
    pub fn risk_disabled(&self, digest: &str) -> bool { list(&self.body, "riskDisabled").iter().any(|d| d.as_str() == Some(digest)) }
    pub fn lifted(&self, digest: &str) -> bool { list(&self.body, "lifted").iter().any(|d| d.as_str() == Some(digest)) }
    pub fn revoked(&self, source: &str, id: &str, ver: &str) -> bool {
        list(&self.body, "revoked").iter().any(|r| s(r, "source") == source && s(r, "id") == id && s(r, "version") == ver)
    }
    pub fn delisted(&self, id: &str, ver: &str) -> bool { list(&self.body, "delisted").iter().any(|r| s(r, "id") == id && s(r, "version") == ver) }
}

pub fn s<'a>(j: &'a Json, k: &str) -> &'a str { j.get(k).and_then(Json::as_str).unwrap_or("") }
fn list<'a>(j: &'a Json, k: &str) -> &'a [Json] { j.get(k).and_then(Json::as_arr).unwrap_or(&[]) }

/// Clock skew the device tolerates against the catalog's issue time.
pub const SKEW: i64 = 300;

/// Accept a downloaded catalog: signature by the catalog role, revision not lower than the
/// highest trusted one, not expired, and a clock that is not behind the last success or the
/// issue time. Equal revision is accepted only for identical content.
pub fn accept(root: &Root, env: &Json, highest: u64, last_success: Option<i64>, now: i64, current: Option<&Catalog>) -> Result<Catalog, Refusal> {
    if now >= root.expires { return Err(Refusal::RootExpired); }
    let body = env.get("signed").filter(|b| b.get("type").and_then(Json::as_str) == Some(CATALOG_KIND)).ok_or(Refusal::Malformed)?;
    for k in ["revision", "issued", "expires"] { if body.get(k).and_then(Json::as_int).is_none() { return Err(Refusal::Malformed); } }
    if !root.catalog.satisfied(CATALOG_KIND, env) { return Err(Refusal::BadSignature); }
    let c = Catalog { body: body.clone() };
    let issued = body.get("issued").and_then(Json::as_int).unwrap();
    if last_success.map(|t| now < t).unwrap_or(false) || now + SKEW < issued { return Err(Refusal::Clock); }
    if c.revision() < highest { return Err(Refusal::Rollback); }
    if c.revision() == highest {
        if let Some(cur) = current { if cur.body != c.body { return Err(Refusal::Rollback); } }
    }
    if now >= c.expires() { return Err(Refusal::Expired); }
    Ok(c)
}
