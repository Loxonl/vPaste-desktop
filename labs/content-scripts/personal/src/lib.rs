//! P31–P46: the personal tool library on a throwaway lab library (design:
//! round2/design/PERSONAL-DATA.md). Everything here is host-side; no script reads it, and no
//! new entry is on unless `Experiments` turns it on (P31-06: all off == P30 behaviour).
//!
//! Ownership: presets and samples belong to an install identity (catalog `install`, new on
//! every install); order, aliases and glossaries belong to the user. A script name or an
//! author's id never binds data across sources.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

pub mod presets;
pub mod order;
pub mod detect;
pub mod samples;
pub mod diff;
pub mod impact;
pub mod glossary;
pub mod derived;
pub mod inventory;
pub mod pack;
pub mod demo;

/// The experimental entries of this round. Default: all off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Experiments {
    pub presets: bool,
    pub order: bool,
    pub recommend: bool,
    pub samples: bool,
    pub diff: bool,
    pub derived: bool,
    pub glossary: bool,
    pub data_view: bool,
    pub pack: bool,
}
impl Experiments {
    pub fn all() -> Self { Experiments { presets: true, order: true, recommend: true, samples: true, diff: true, derived: true, glossary: true, data_view: true, pack: true } }
    pub fn none() -> Self { Self::default() }
}

/// Who an install is, as the catalog knows it. `install` is the identity; the rest is shown
/// to the user and used to check, never to bind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallRef {
    pub install: String,
    pub script_id: String,
    /// Origin label (local, curated, imported…) and the digest of the active version.
    pub origin: String,
    pub version: String,
    pub digest: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The library has no personal tables (layout 3 not reached): the feature is unavailable.
    Unavailable,
    /// The experimental entry is off.
    Off,
    Store(String),
}
impl From<rusqlite::Error> for Error { fn from(e: rusqlite::Error) -> Self { Error::Store(e.to_string()) } }

pub struct Personal { pub conn: Connection, pub on: Experiments, pub now: i64 }

impl Personal {
    /// Open the personal library in the history library file (layout 3, P31-04).
    pub fn open(path: &Path, on: Experiments) -> Result<Personal, Error> {
        let s = cs_store::Store::open(path).map_err(Error::from)?;
        if !s.personal { return Err(Error::Unavailable); }
        drop(s);
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(0))?;
        Ok(Personal { conn, on, now: 0 })
    }
    pub fn tick(&mut self) -> i64 { self.now += 1; self.now }
}

pub(crate) fn j(text: &str) -> Json { parse(text, &ParseOptions::WIRE).unwrap_or(Json::Null) }
pub(crate) fn jcs(v: &Json) -> String { encode_jcs(v) }
pub(crate) fn opt<T>(r: rusqlite::Result<T>) -> Result<Option<T>, Error> { r.optional().map_err(Error::from) }
