//! P16-02: run identities minted by the host (16-protocol.md: runId and challenge are
//! host-random, 128 bits, 32 lowercase hex). A failed source refuses the run; it never
//! falls back to a fixed value.
//!
//! Sources:
//! - `OsIds`: the operating system's random source (`/dev/urandom` on unix), with SQLite's
//!   `randomblob(16)` (its own OS-seeded generator) where that file is missing. No new
//!   dependency.
//! - `InjectedIds`: explicit values for deterministic tests (P16-03). Each value is still
//!   checked, so a test cannot inject a malformed id by accident.
//! - `FailingIds`: always fails (tests of "generation failure blocks the run").

use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdError {
    /// The random source could not be read.
    Unavailable(String),
    /// A value is not 32 lowercase hex, or is all zeros.
    Malformed(String),
    /// The run id and the challenge came out equal (a broken source).
    Repeated,
    /// An injected source ran out of values.
    Exhausted,
}

/// One run's identity: the run id (start markers, journal, receipts, wire) and the
/// handshake challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunIds {
    pub run_id: String,
    pub challenge: String,
    /// Host request ids and result references for this run (16-protocol.md: host-random as
    /// well), drawn with the run id so a broken source refuses the run up front. Empty for
    /// the fixture and for injected sources: those keep the deterministic per-run counter.
    pub pool: Vec<String>,
}

/// Request ids and references drawn per minted run (max_calls 8 plus references fit well).
pub const POOL: usize = 48;

impl RunIds {
    /// The fixed fixture identity the P3–P14 tapes and regression baselines were recorded
    /// with. Explicit, never a fallback: only constructors named "fixture" use it.
    pub fn fixture() -> RunIds { RunIds { run_id: crate::RUN_ID.into(), challenge: crate::CHALLENGE.into(), pool: Vec::new() } }
    pub fn mint(src: &mut dyn IdSource) -> Result<RunIds, IdError> {
        let run_id = src.next_id()?;
        let challenge = src.next_id()?;
        if run_id == challenge { return Err(IdError::Repeated); }
        let mut pool = Vec::new();
        if src.random() {
            for _ in 0..POOL {
                let x = src.next_id()?;
                if x == run_id || x == challenge || pool.contains(&x) { return Err(IdError::Repeated); }
                pool.push(x);
            }
            pool.reverse(); // drawn with pop()
        }
        Ok(RunIds { run_id, challenge, pool })
    }
}

/// 32 lowercase hex, not all zeros.
pub fn valid_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && s.bytes().any(|b| b != b'0')
}

pub trait IdSource {
    /// One fresh 128-bit id as 32 lowercase hex.
    fn next_id(&mut self) -> Result<String, IdError>;
    /// Whether the source is random (request ids and references are then drawn from it too).
    fn random(&self) -> bool { false }
}

fn hex(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }

#[derive(Default)]
pub struct OsIds { pub source: Option<&'static str> }

impl OsIds {
    fn urandom() -> std::io::Result<[u8; 16]> {
        use std::io::Read;
        let mut b = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
        Ok(b)
    }
    fn sqlite() -> Result<[u8; 16], String> {
        let c = rusqlite::Connection::open_in_memory().map_err(|e| e.to_string())?;
        let v: Vec<u8> = c.query_row("SELECT randomblob(16)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        v.try_into().map_err(|_| "randomblob length".to_string())
    }
}

impl IdSource for OsIds {
    fn random(&self) -> bool { true }
    fn next_id(&mut self) -> Result<String, IdError> {
        let b = match Self::urandom() {
            Ok(b) => { self.source = Some("urandom"); b }
            Err(e1) => match Self::sqlite() {
                Ok(b) => { self.source = Some("sqlite-randomblob"); b }
                Err(e2) => return Err(IdError::Unavailable(format!("urandom: {e1}; sqlite: {e2}"))),
            },
        };
        let s = hex(&b);
        if !valid_id(&s) { return Err(IdError::Malformed(s)); }
        Ok(s)
    }
}

/// Explicit values, in order (P16-03). Malformed values are refused, not repaired.
pub struct InjectedIds(pub VecDeque<String>);
impl InjectedIds {
    pub fn new<I: IntoIterator<Item = S>, S: Into<String>>(v: I) -> Self { InjectedIds(v.into_iter().map(Into::into).collect()) }
    /// `n` distinct ids derived from a seed: deterministic, valid, never the fixture value.
    pub fn seeded(seed: u64, n: usize) -> Self {
        InjectedIds((0..n as u64).map(|i| format!("{:016x}{:016x}", 0x5eed_0000_0000_0000u64 ^ seed, i + 1)).collect())
    }
}
impl IdSource for InjectedIds {
    fn next_id(&mut self) -> Result<String, IdError> {
        let s = self.0.pop_front().ok_or(IdError::Exhausted)?;
        if !valid_id(&s) { return Err(IdError::Malformed(s)); }
        Ok(s)
    }
}

pub struct FailingIds;
impl IdSource for FailingIds {
    fn next_id(&mut self) -> Result<String, IdError> { Err(IdError::Unavailable("injected failure".into())) }
}

/// P16-03: a consistent mapping of run ids to stable labels for comparisons. Each distinct
/// id gets the next label (run-1, run-2, ...), so relations (same run / different run) are
/// kept while the random values themselves drop out.
#[derive(Default)]
pub struct IdMap(Vec<String>);
impl IdMap {
    pub fn label(&mut self, id: &str) -> String {
        let i = match self.0.iter().position(|x| x == id) { Some(i) => i, None => { self.0.push(id.into()); self.0.len() - 1 } };
        format!("run-{}", i + 1)
    }
    /// Replaces every known id in `s` by its label.
    pub fn apply(&self, s: &str) -> String {
        let mut out = s.to_string();
        for (i, id) in self.0.iter().enumerate() { out = out.replace(id.as_str(), &format!("run-{}", i + 1)); }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn os_ids_are_valid_and_distinct() {
        let mut s = OsIds::default();
        let v: Vec<String> = (0..64).map(|_| s.next_id().unwrap()).collect();
        assert!(v.iter().all(|x| valid_id(x)));
        let mut d = v.clone(); d.sort(); d.dedup();
        assert_eq!(d.len(), v.len());
        assert!(v.iter().all(|x| x != crate::RUN_ID));
        let r = RunIds::mint(&mut OsIds::default()).unwrap();
        assert_eq!(r.pool.len(), POOL);
        assert!(r.pool.iter().all(|x| valid_id(x) && *x != r.run_id && *x != r.challenge));
    }
    #[test]
    fn sqlite_fallback_is_valid() { let b = OsIds::sqlite().unwrap(); assert!(valid_id(&hex(&b))); }
    #[test]
    fn malformed_and_exhausted_are_refused() {
        assert_eq!(RunIds::mint(&mut InjectedIds::new(["ABCDEF00000000000000000000000000", "1".repeat(32).as_str()])), Err(IdError::Malformed("ABCDEF00000000000000000000000000".into())));
        assert_eq!(RunIds::mint(&mut InjectedIds::new(["0".repeat(32)])), Err(IdError::Malformed("0".repeat(32))));
        assert_eq!(RunIds::mint(&mut InjectedIds::new(["1".repeat(32)])), Err(IdError::Exhausted));
        assert_eq!(RunIds::mint(&mut InjectedIds::new(["1".repeat(32), "1".repeat(32)])), Err(IdError::Repeated));
        assert!(matches!(RunIds::mint(&mut FailingIds), Err(IdError::Unavailable(_))));
    }
    #[test]
    fn id_map_keeps_relations() {
        let mut m = IdMap::default();
        let (a, b) = ("a".repeat(32), "b".repeat(32));
        assert_eq!(m.label(&a), "run-1"); assert_eq!(m.label(&b), "run-2"); assert_eq!(m.label(&a), "run-1");
        assert_eq!(m.apply(&format!("{a}/{b}/{a}")), "run-1/run-2/run-1");
    }
}
