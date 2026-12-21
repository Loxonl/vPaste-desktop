//! Role-separated Ed25519 signatures over JCS documents (L3: an independent read-only
//! signed catalog, a preinstalled trusted root, role separation and controlled key
//! rotation, after TUF). The app release key, an author's own key or a TLS session never
//! stand in for these roles.

use cs_contract::json::{encode_jcs, Json};
use cs_contract::sha256_hex;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

/// Signing payload: a fixed domain, the document kind, then the JCS body.
pub fn payload(kind: &str, body: &Json) -> Vec<u8> {
    let mut v = format!("vpaste-catalog-v1\0{kind}\0").into_bytes();
    v.extend_from_slice(encode_jcs(body).as_bytes());
    v
}

pub fn key_id(public: &[u8; 32]) -> String { sha256_hex(public)[..16].to_string() }

pub fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) { return None; }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// A synthetic signing key for the lab (deterministic from a label). Real keys never
/// enter this tree.
pub struct Key { sk: SigningKey }

impl Key {
    pub fn synthetic(label: &str) -> Key {
        let seed: [u8; 32] = unhex(&sha256_hex(format!("synthetic-key:{label}").as_bytes())).unwrap().try_into().unwrap();
        Key { sk: SigningKey::from_bytes(&seed) }
    }
    pub fn public(&self) -> [u8; 32] { self.sk.verifying_key().to_bytes() }
    pub fn id(&self) -> String { key_id(&self.public()) }
    pub fn sign(&self, kind: &str, body: &Json) -> Json {
        let sig = self.sk.sign(&payload(kind, body));
        Json::obj([("keyid", Json::str(self.id())), ("sig", Json::str(hex(&sig.to_bytes())))])
    }
}

/// A signed document: `{"signed": body, "signatures": [{keyid, sig}]}`.
pub fn envelope(kind: &str, body: Json, keys: &[&Key]) -> Json {
    let sigs = keys.iter().map(|k| k.sign(kind, &body)).collect();
    Json::obj([("signed", body), ("signatures", Json::Arr(sigs))])
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role { pub keys: Vec<[u8; 32]>, pub threshold: usize }

impl Role {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("keys", Json::Arr(self.keys.iter().map(|k| Json::str(hex(k))).collect())),
            ("threshold", Json::Int(self.threshold as i64)),
        ])
    }
    pub fn from_json(j: &Json) -> Option<Role> {
        let keys = j.get("keys")?.as_arr()?.iter()
            .map(|k| unhex(k.as_str()?).and_then(|b| b.try_into().ok()))
            .collect::<Option<Vec<[u8; 32]>>>()?;
        let threshold = usize::try_from(j.get("threshold")?.as_int()?).ok()?;
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        if threshold == 0 || threshold > keys.len() || sorted.len() != keys.len() { return None; }
        Some(Role { keys, threshold })
    }
    /// Distinct role keys with a valid signature over `payload` must reach the threshold.
    pub fn satisfied(&self, kind: &str, env: &Json) -> bool {
        let (Some(body), Some(sigs)) = (env.get("signed"), env.get("signatures").and_then(Json::as_arr)) else { return false };
        let msg = payload(kind, body);
        let mut good: Vec<[u8; 32]> = Vec::new();
        for s in sigs {
            let (Some(kid), Some(sig)) = (s.get("keyid").and_then(Json::as_str), s.get("sig").and_then(Json::as_str)) else { continue };
            let Some(key) = self.keys.iter().find(|k| key_id(k) == kid) else { continue };
            let Some(sig) = unhex(sig).and_then(|b| <[u8; 64]>::try_from(b).ok()) else { continue };
            let Ok(vk) = VerifyingKey::from_bytes(key) else { continue };
            if vk.verify(&msg, &Signature::from_bytes(&sig)).is_ok() && !good.contains(key) { good.push(*key); }
        }
        good.len() >= self.threshold
    }
}

/// Root metadata: who may sign the root itself, the catalog index and human reviews.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root { pub version: u64, pub expires: i64, pub root: Role, pub catalog: Role, pub review: Role }

pub const ROOT_KIND: &str = "root";

impl Root {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("type", Json::str(ROOT_KIND)),
            ("version", Json::Int(self.version as i64)),
            ("expires", Json::Int(self.expires)),
            ("roles", Json::obj([("catalog", self.catalog.to_json()), ("review", self.review.to_json()), ("root", self.root.to_json())])),
        ])
    }
    pub fn from_json(j: &Json) -> Option<Root> {
        if j.get("type")?.as_str()? != ROOT_KIND { return None; }
        let roles = j.get("roles")?;
        let r = Root {
            version: u64::try_from(j.get("version")?.as_int()?).ok()?,
            expires: j.get("expires")?.as_int()?,
            root: Role::from_json(roles.get("root")?)?,
            catalog: Role::from_json(roles.get("catalog")?)?,
            review: Role::from_json(roles.get("review")?)?,
        };
        // Role separation: no key may hold two roles.
        let all: Vec<_> = r.root.keys.iter().chain(&r.catalog.keys).chain(&r.review.keys).collect();
        let mut d = all.clone();
        d.sort();
        d.dedup();
        if d.len() != all.len() { return None; }
        Some(r)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootRefusal { Malformed, NotNextVersion, OldRootThreshold, NewRootThreshold,
    /// X-P26-1: no rotation on top of a stored chain that cannot be verified.
    TrustChain }

/// Rotation: version N+1, signed by the old root role's threshold and by its own.
pub fn rotate(current: &Root, env: &Json) -> Result<Root, RootRefusal> {
    let next = env.get("signed").and_then(Root::from_json).ok_or(RootRefusal::Malformed)?;
    if next.version != current.version + 1 { return Err(RootRefusal::NotNextVersion); }
    if !current.root.satisfied(ROOT_KIND, env) { return Err(RootRefusal::OldRootThreshold); }
    if !next.root.satisfied(ROOT_KIND, env) { return Err(RootRefusal::NewRootThreshold); }
    Ok(next)
}
