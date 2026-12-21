//! P34 (研究 03): local content recognition and the reasons shown for a recommendation.
//!
//! Host-built, deterministic and bounded. Four judgements only: a URL, text that looks like
//! JSON, multi-line text and several image files. Nothing here goes online, reads a file's
//! body, runs author JavaScript or a regular expression, or reads the selection a second time:
//! the host hands over the text it already holds for this selection, and only when reading the
//! body is allowed. Pause, an excluded source, a password field and a temporary task win over
//! recommending. Features are never passed to a script, logged or stored.
use cs_contract::json::{parse, Json, ParseOptions};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Cat { Url, Json, Images, Multiline }
impl Cat {
    pub fn key(self) -> &'static str { match self { Cat::Url => "url", Cat::Json => "json", Cat::Images => "images", Cat::Multiline => "multiline" } }
    /// The short reason shown on a row. Fixed text: never a piece of the input.
    pub fn reason(self) -> &'static str {
        match self { Cat::Url => "像一个网址", Cat::Json => "像 JSON 文本", Cat::Images => "多张图片", Cat::Multiline => "包含多行文本" }
    }
    fn from_key(k: &str) -> Option<Cat> { match k { "url" => Some(Cat::Url), "json" => Some(Cat::Json), "images" => Some(Cat::Images), "multiline" => Some(Cat::Multiline), _ => None } }
}

/// Why no recommendation was made (the plain list stays).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quiet {
    Off,
    /// Pause, an excluded source, a password field or a temporary task.
    Policy(&'static str),
    /// The input is incomplete, too large or the budget ran out.
    Degraded(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Features {
    /// Categories found (possibly none). `metadata_only`: the body was not read.
    Found { cats: BTreeSet<Cat>, metadata_only: bool },
    Quiet(Quiet),
}

#[derive(Clone, Copy, Debug)]
pub struct Budget { pub max_bytes: usize, pub max_files: usize, pub time: Duration }
impl Default for Budget { fn default() -> Self { Budget { max_bytes: 64 * 1024, max_files: 256, time: Duration::from_millis(5) } } }

#[derive(Clone, Copy, Debug, Default)]
pub struct Gate { pub paused: bool, pub excluded: bool, pub password: bool, pub temporary: bool, pub may_read_body: bool }

/// What the host already knows about the input. `text` is the buffer it holds for this
/// selection (not a new read); `file_types` are media types from metadata, never from bodies.
pub enum Probe<'a> {
    Text { text: Option<&'a str>, complete: bool },
    Files { file_types: &'a [&'a str], complete: bool },
    Image,
}

pub fn detect(p: &Probe, g: Gate, b: Budget) -> Features {
    if g.password { return Features::Quiet(Quiet::Policy("password")); }
    if g.paused { return Features::Quiet(Quiet::Policy("paused")); }
    if g.excluded { return Features::Quiet(Quiet::Policy("excluded")); }
    if g.temporary { return Features::Quiet(Quiet::Policy("temporary")); }
    let start = Instant::now();
    match p {
        Probe::Image => Features::Found { cats: BTreeSet::new(), metadata_only: true },
        Probe::Files { file_types, complete } => {
            if !complete { return Features::Quiet(Quiet::Degraded("incomplete")); }
            if file_types.len() > b.max_files { return Features::Quiet(Quiet::Degraded("tooMany")); }
            let mut cats = BTreeSet::new();
            if file_types.len() >= 2 && file_types.iter().all(|t| t.starts_with("image/")) { cats.insert(Cat::Images); }
            Features::Found { cats, metadata_only: true }
        }
        Probe::Text { text, complete } => {
            if !g.may_read_body { return Features::Found { cats: BTreeSet::new(), metadata_only: true }; }
            let Some(t) = text else { return Features::Quiet(Quiet::Degraded("noText")) };
            if !complete { return Features::Quiet(Quiet::Degraded("incomplete")); }
            if t.len() > b.max_bytes { return Features::Quiet(Quiet::Degraded("tooLarge")); }
            let mut clock = Clock { start, limit: b.time, steps: 0 };
            match text_cats(t, &mut clock) {
                Some(cats) => Features::Found { cats, metadata_only: false },
                None => Features::Quiet(Quiet::Degraded("timeout")),
            }
        }
    }
}

struct Clock { start: Instant, limit: Duration, steps: usize }
impl Clock {
    /// One unit of work; the clock is read every 1024 units. None once the time is up.
    fn tick(&mut self) -> Option<()> {
        self.steps += 1;
        if self.steps % 1024 == 0 && self.start.elapsed() > self.limit { return None; }
        Some(())
    }
}

fn text_cats(t: &str, c: &mut Clock) -> Option<BTreeSet<Cat>> {
    let mut cats = BTreeSet::new();
    let s = t.trim();
    if s.is_empty() { return Some(cats); }
    let mut lines = 0;
    for l in s.split('\n') { c.tick()?; if !l.trim().is_empty() { lines += 1; } }
    if is_url(s, c)? { cats.insert(Cat::Url); }
    if looks_json(s, c)? { cats.insert(Cat::Json); }
    if lines >= 2 { cats.insert(Cat::Multiline); }
    if c.start.elapsed() > c.limit { return None; }
    Some(cats)
}

/// One http(s) URL and nothing else: scheme, a host with a dot (or a port), ASCII only, no
/// spaces, no look-alike scheme. Character checks only.
fn is_url(s: &str, c: &mut Clock) -> Option<bool> {
    if s.len() > 2048 { return Some(false); }
    let rest = if let Some(r) = s.strip_prefix("https://") { r } else if let Some(r) = s.strip_prefix("http://") { r } else { return Some(false) };
    for ch in s.chars() { c.tick()?; if !ch.is_ascii_graphic() { return Some(false); } }
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let auth = &rest[..host_end];
    if auth.is_empty() || auth.contains('@') { return Some(false); }
    let (host, port) = match auth.rsplit_once(':') { Some((h, p)) => (h, Some(p)), None => (auth, None) };
    if let Some(p) = port { if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) { return Some(false); } }
    let labels: Vec<&str> = host.split('.').collect();
    let ok_label = |l: &&str| !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !l.starts_with('-') && !l.ends_with('-');
    Some(labels.iter().all(ok_label) && (labels.len() >= 2 || port.is_some()))
}

/// Starts with { or [, brackets balance outside strings, and the whole text parses (bounded by
/// the size budget). A fragment does not count.
fn looks_json(s: &str, c: &mut Clock) -> Option<bool> {
    let b = s.as_bytes();
    if !matches!(b.first(), Some(b'{') | Some(b'[')) { return Some(false); }
    let (mut depth, mut in_str, mut esc) = (0i64, false, false);
    for &ch in b {
        c.tick()?;
        if in_str { if esc { esc = false } else if ch == b'\\' { esc = true } else if ch == b'"' { in_str = false } continue; }
        match ch { b'"' => in_str = true, b'{' | b'[' => depth += 1, b'}' | b']' => { depth -= 1; if depth < 0 { return Some(false); } } _ => {} }
    }
    if depth != 0 || in_str { return Some(false); }
    Some(parse(s, &ParseOptions::WIRE).is_ok())
}

/// A row of the reviewable capability map (capabilities.json).
#[derive(Clone, Debug)]
pub struct CapRow { pub origin: String, pub id: String, pub digest: Option<String>, pub min: (u32, u32, u32), pub below: (u32, u32, u32), pub fits: Vec<Cat> }

pub const CAPABILITIES_JSON: &str = include_str!("capabilities.json");

pub fn version(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.split('.').map(|p| p.parse::<u32>().ok());
    let r = (it.next()??, it.next()??, it.next()??);
    if it.next().is_some() { return None; }
    Some(r)
}

pub fn capabilities() -> Vec<CapRow> {
    let j = parse(CAPABILITIES_JSON, &ParseOptions::WIRE).expect("capabilities.json");
    let s = |r: &Json, k: &str| r.get(k).and_then(Json::as_str).map(str::to_string);
    j.get("rows").and_then(Json::as_arr).unwrap_or(&[]).iter().map(|r| CapRow {
        origin: s(r, "origin").unwrap_or_default(), id: s(r, "id").unwrap_or_default(), digest: s(r, "digest"),
        min: version(&s(r, "min").unwrap_or_default()).expect("min"), below: version(&s(r, "below").unwrap_or_default()).expect("below"),
        fits: r.get("fits").and_then(Json::as_arr).unwrap_or(&[]).iter().filter_map(|f| f.as_str().and_then(Cat::from_key)).collect(),
    }).collect()
}

/// The identity a tool is matched by: origin, id, version and the active digest. A tool from
/// an unverified source never matches; a local tool matches only its exact digest.
pub struct Ident<'a> { pub install: &'a str, pub origin: &'a str, pub id: &'a str, pub version: &'a str, pub digest: &'a str }

pub fn fits(map: &[CapRow], t: &Ident) -> Vec<Cat> {
    if !(t.origin == "local" || t.origin.starts_with("curated:")) { return vec![]; }
    let Some(v) = version(t.version) else { return vec![] };
    map.iter().filter(|r| r.origin == t.origin && r.id == t.id && r.min <= v && v < r.below
        && (t.origin != "local" || r.digest.as_deref() == Some(t.digest)))
        .flat_map(|r| r.fits.iter().copied()).collect()
}

/// For each tool the categories select: install -> the one reason shown (most specific first).
pub fn recommend(map: &[CapRow], f: &Features, tools: &[Ident]) -> Vec<(String, &'static str)> {
    let Features::Found { cats, .. } = f else { return vec![] };
    let mut out = vec![];
    for t in tools {
        let fit = fits(map, t);
        // Cat's order is the specificity order: url, json, images, multiline.
        if let Some(c) = cats.iter().find(|c| fit.contains(c)) { out.push((t.install.to_string(), c.reason())); }
    }
    out
}

/// The host's selection buffer, counted: detection must never cause a read of its own.
pub trait Source { fn read(&mut self) -> Option<String>; }

/// How the host opens the picker for one selection (P34-05, zero extra reads): it reads the
/// selection once, as it always did, unless policy forbids reading; recommendation reuses that
/// buffer. With recommendation off, the same single read happens and nothing is detected.
pub fn host_open(src: &mut dyn Source, g: Gate, recommend_on: bool, b: Budget) -> (Option<String>, Features) {
    let blocked = g.password || g.paused || g.excluded;
    let text = if blocked { None } else { src.read() };
    if !recommend_on { return (text, Features::Quiet(Quiet::Off)); }
    let f = detect(&Probe::Text { text: text.as_deref(), complete: true }, g, b);
    (text, f)
}

/// The JSON the picker gets: state, categories and install -> reason. Never the text.
pub fn to_json(f: &Features, rec: &[(String, &'static str)]) -> Json {
    let (state, cats) = match f {
        Features::Found { cats, metadata_only } => (if *metadata_only { "metadataOnly" } else { "found" }, cats.iter().map(|c| Json::str(c.key())).collect()),
        Features::Quiet(Quiet::Off) => ("off", vec![]),
        Features::Quiet(Quiet::Policy(w)) => (*w, vec![]),
        Features::Quiet(Quiet::Degraded(w)) => (*w, vec![]),
    };
    let quiet = matches!(f, Features::Quiet(_));
    Json::obj(vec![
        ("state", Json::str(state)), ("quiet", Json::Bool(quiet)), ("cats", Json::Arr(cats)),
        ("fits", Json::Obj(rec.iter().map(|(k, r)| (k.clone(), Json::str(*r))).collect())),
    ])
}
