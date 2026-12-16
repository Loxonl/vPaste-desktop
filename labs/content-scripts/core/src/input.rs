//! Work order 20: one input per run (I1), capture without touching the clipboard (I2),
//! and the candidate decision of P2.
//!
//! Port convention: `SelectionPort::read` answering `Done(Text(""))` or `Done(Files([]))`
//! means the adapter *confirmed* there is no selection ("reliably empty"). A refusal,
//! timeout or unknown is never treated as empty and never falls back to a screenshot.

use cs_contract::errors::Code;
use cs_contract::json::Json;
use cs_contract::ports::{Fact, FileMeta, HistoryPort, HistoryRecord, InputPayload, SelectionPort};

pub const MAX_SAFE: u64 = 9_007_199_254_740_991;

/// Why the main window is being shown. Only an explicit user wake may probe (P1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason { User, Updater, Login, Restart, Rebuild, Notification, Refocus, Reorder, EditorReturn }

/// What the host registered for one explicit wake before focus left the source (I2.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wake {
    pub id: String,
    pub reason: Reason,
    pub source: String,
    pub focus_epoch: u64,
    pub policy_revision: u64,
    pub clipboard_epoch: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy { pub revision: u64, pub paused: bool, pub excluded: bool }

/// A short-lived, single-generation screenshot credential (I2.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenshotCredential {
    pub image: InputPayload,
    pub clipboard_epoch: u64,
    pub policy_revision: u64,
    pub issued_ms: u64,
    pub consumed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin { Selection, Screenshot, History }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retention { Save, Existing, Temporary }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits { pub max_text_bytes: usize, pub max_files: usize, pub screenshot_fresh_ms: u64 }
impl Default for Limits { fn default() -> Self { Limits { max_text_bytes: 1 << 20, max_files: 32, screenshot_fresh_ms: 3_000 } } }

/// Host-side binding that a later click is rechecked against (no new port call).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding { pub wake: String, pub source: String, pub focus_epoch: u64, pub policy_revision: u64, pub clipboard_epoch: u64, pub card: Option<(u64, u64)> }

/// One locked input: exactly one source, one payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input { pub origin: Origin, pub retention: Retention, pub payload: InputPayload, pub binding: Binding }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    NotUserGesture,
    Protected,
    ProtectionUnknown,
    Drift,
    ReadUnknown,
    Refused(Code),
    Empty,
    Invalid(Invalid),
    Stale,
    NotOneInput,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Invalid { EmptyText, TooLong, NoFiles, TooManyFiles, BadName, BadMime, BadSize, DuplicateRef, BadImage }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Candidate {
    /// Nothing shown. No content was read unless the reason says so.
    None(Why),
    /// Paused or excluded source: offer "use once", read nothing (P2).
    TemporaryOnly { wake: String },
    Ready(Input),
}

fn binding(w: &Wake, card: Option<(u64, u64)>) -> Binding {
    Binding { wake: w.id.clone(), source: w.source.clone(), focus_epoch: w.focus_epoch, policy_revision: w.policy_revision, clipboard_epoch: w.clipboard_epoch, card }
}

/// Minimal identity / protection check (counts one probe). Password, protected and
/// unknown are all refused before any read.
fn check_identity(port: &dyn SelectionPort, w: &Wake) -> Result<(), Why> {
    match port.probe_identity(&w.id) {
        Fact::Done(id) if id.protected => Err(Why::Protected),
        Fact::Done(id) if id.source != w.source || id.focus_epoch != w.focus_epoch => Err(Why::Drift),
        Fact::Done(_) => Ok(()),
        Fact::Refused(_) | Fact::Unknown => Err(Why::ProtectionUnknown),
    }
}

/// P2: what the main window may show for this wake.
pub fn candidate(port: &dyn SelectionPort, w: &Wake, policy: &Policy, shot: Option<&ScreenshotCredential>, now_ms: u64, lim: &Limits) -> Candidate {
    if w.reason != Reason::User { return Candidate::None(Why::NotUserGesture); }
    if let Err(why) = check_identity(port, w) { return Candidate::None(why); }
    if policy.paused || policy.excluded { return Candidate::TemporaryOnly { wake: w.id.clone() }; }
    if policy.revision != w.policy_revision { return Candidate::None(Why::Stale); }
    let input = match port.read(&w.id) {
        Fact::Done(p) if is_reliably_empty(&p) => {
            // External selection always wins; only a confirmed-empty selection lets a screenshot in.
            match shot {
                Some(s) if !s.consumed && s.clipboard_epoch == w.clipboard_epoch && s.policy_revision == policy.revision
                    && now_ms >= s.issued_ms && now_ms - s.issued_ms <= lim.screenshot_fresh_ms =>
                {
                    match validate(&s.image, lim) {
                        Ok(()) => Input { origin: Origin::Screenshot, retention: Retention::Save, payload: s.image.clone(), binding: binding(w, None) },
                        Err(e) => return Candidate::None(Why::Invalid(e)),
                    }
                }
                _ => return Candidate::None(Why::Empty),
            }
        }
        Fact::Done(p) => match validate(&p, lim) {
            Ok(()) => Input { origin: Origin::Selection, retention: Retention::Save, payload: p, binding: binding(w, None) },
            Err(e) => return Candidate::None(Why::Invalid(e)),
        },
        Fact::Refused(c) => return Candidate::None(Why::Refused(c)),
        Fact::Unknown => return Candidate::None(Why::ReadUnknown),
    };
    match port.publish_summary(&w.id, &summary(&input.payload)) {
        Fact::Done(()) => Candidate::Ready(input),
        // Not published: nothing on screen to click, so no candidate.
        _ => Candidate::None(Why::ReadUnknown),
    }
}

/// "Use once" from a paused/excluded source: recheck protection, policy and the chain,
/// then read exactly once. Nothing is saved; failure destroys the permission.
pub fn allow_once(port: &dyn SelectionPort, w: &Wake, policy_now: &Policy, lim: &Limits) -> Result<Input, Why> {
    if w.reason != Reason::User { return Err(Why::NotUserGesture); }
    check_identity(port, w)?;
    if policy_now.revision != w.policy_revision { return Err(Why::Stale); }
    match port.read(&w.id) {
        Fact::Done(p) if is_reliably_empty(&p) => Err(Why::Empty),
        Fact::Done(p) => { validate(&p, lim).map_err(Why::Invalid)?; Ok(Input { origin: Origin::Selection, retention: Retention::Temporary, payload: p, binding: binding(w, None) }) }
        Fact::Refused(c) => Err(Why::Refused(c)),
        Fact::Unknown => Err(Why::ReadUnknown),
    }
}

/// History right-click: lock exactly the card that was clicked and restore it.
/// While paused the run is a temporary task (nothing new is saved either way).
pub fn from_card(port: &dyn HistoryPort, w: &Wake, card: u64, revision: u64, policy: &Policy, lim: &Limits) -> Result<Input, Why> {
    let rec: HistoryRecord = match port.read_card(card, revision) {
        Fact::Done(r) => r,
        Fact::Refused(c) => return Err(Why::Refused(c)),
        Fact::Unknown => return Err(Why::ReadUnknown),
    };
    if rec.id != card || rec.revision != revision { return Err(Why::Stale); }
    validate(&rec.payload, lim).map_err(Why::Invalid)?;
    let retention = if policy.paused { Retention::Temporary } else { Retention::Existing };
    Ok(Input { origin: Origin::History, retention, payload: rec.payload, binding: binding(w, Some((card, revision))) })
}

/// I1: a run takes exactly one source. Two wakes, two cards, multi-select or a queue are refused.
pub fn single(mut picks: Vec<Input>) -> Result<Input, Why> {
    if picks.len() != 1 { return Err(Why::NotOneInput); }
    Ok(picks.pop().unwrap())
}

/// The host's current view when the user clicks the candidate (I2.1). Pure comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Now { pub wake: String, pub source: String, pub focus_epoch: u64, pub policy_revision: u64, pub clipboard_epoch: u64, pub chain_intact: bool }

pub fn revalidate(i: &Input, now: &Now) -> Result<(), Why> {
    let b = &i.binding;
    let ok = now.chain_intact && now.wake == b.wake && now.source == b.source && now.focus_epoch == b.focus_epoch
        && now.policy_revision == b.policy_revision
        // A screenshot candidate is bound to its single clipboard generation.
        && (i.origin != Origin::Screenshot || now.clipboard_epoch == b.clipboard_epoch);
    if ok { Ok(()) } else { Err(Why::Stale) }
}

fn is_reliably_empty(p: &InputPayload) -> bool {
    matches!(p, InputPayload::Text(t) if t.is_empty()) || matches!(p, InputPayload::Files(f) if f.is_empty())
}

fn valid_leaf(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}
fn valid_mime(m: &str) -> bool {
    let mut parts = m.split('/');
    let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else { return false };
    let tok = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"!#$&-^_.+".contains(&c));
    tok(a) && tok(b)
}

/// I1 projection rules. Text keeps every character; files keep their order.
pub fn validate(p: &InputPayload, lim: &Limits) -> Result<(), Invalid> {
    match p {
        InputPayload::Text(t) => {
            if t.is_empty() { return Err(Invalid::EmptyText); }
            if t.len() > lim.max_text_bytes { return Err(Invalid::TooLong); }
        }
        InputPayload::Files(fs) => {
            if fs.is_empty() { return Err(Invalid::NoFiles); }
            if fs.len() > lim.max_files { return Err(Invalid::TooManyFiles); }
            let mut seen = std::collections::BTreeSet::new();
            for f in fs {
                if !valid_leaf(&f.name) { return Err(Invalid::BadName); }
                if !valid_mime(&f.mime) { return Err(Invalid::BadMime); }
                if f.size > MAX_SAFE { return Err(Invalid::BadSize); }
                if !seen.insert(f.reference.as_str()) { return Err(Invalid::DuplicateRef); }
            }
        }
        InputPayload::Image { width, height, mime, .. } => {
            if *width == 0 || *height == 0 || *width > MAX_SAFE || *height > MAX_SAFE { return Err(Invalid::BadImage); }
            if !valid_mime(mime) || !mime.starts_with("image/") { return Err(Invalid::BadMime); }
        }
    }
    Ok(())
}

/// The executor's view of the input (K3). No digest, path, thumbnail or source app.
pub fn projection(p: &InputPayload) -> Json {
    match p {
        InputPayload::Text(t) => Json::obj(vec![("kind", Json::str("text")), ("text", Json::str(t))]),
        InputPayload::Files(fs) => Json::obj(vec![("files", Json::Arr(fs.iter().map(file_json).collect())), ("kind", Json::str("files"))]),
        InputPayload::Image { reference, width, height, mime } => Json::obj(vec![
            ("image", Json::obj(vec![("height", Json::Int(*height as i64)), ("mime", Json::str(mime)), ("ref", Json::str(reference)), ("width", Json::Int(*width as i64))])),
            ("kind", Json::str("image")),
        ]),
    }
}
fn file_json(f: &FileMeta) -> Json {
    Json::obj(vec![("mime", Json::str(&f.mime)), ("name", Json::str(&f.name)), ("ref", Json::str(&f.reference)), ("size", Json::Int(f.size as i64))])
}

/// Safe short summary for the main window: type and count only, never content (P1).
pub fn summary(p: &InputPayload) -> String {
    match p {
        InputPayload::Text(t) => format!("text:{}", t.chars().count()),
        InputPayload::Files(f) => format!("files:{}", f.len()),
        InputPayload::Image { .. } => "image:1".into(),
    }
}
