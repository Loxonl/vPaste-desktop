//! Controlled document adapter (K3 `document.toPdf`, I1 ordered occurrences).
//!
//! * [`Order`] holds the occurrences shown before start and the last order the user
//!   approved with `ui.order`. A submission must equal that order exactly: missing,
//!   repeated, old-order, foreign or altered occurrences are refused (V4 pdf-order).
//! * [`plan`] computes each occurrence's page span from the input; an unknown count is
//!   reported so the host can tell the user before converting.
//! * A [`Converter`] turns the sources into one product. [`verify`] then checks the product
//!   page by page against the plan, independently of the converter; a product that cannot
//!   be verified is never delivered.
//! * [`Simulated`] is the only converter in this crate. It writes a page manifest, not a
//!   PDF, and is never approved: [`published_formats`] ignores it, so a passing simulation
//!   never counts as format support.

use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, Json};
use cs_contract::sha256_hex;

/// Engineering budgets (to be reviewed): pages and product size.
#[derive(Clone, Copy, Debug)]
pub struct Limits { pub max_pages: u32, pub max_output: usize }
impl Default for Limits { fn default() -> Self { Limits { max_pages: 500, max_output: 64 << 20 } } }

/// One occurrence of this run: the K3 object the executor sees, plus host-only facts.
#[derive(Clone, Debug)]
pub struct Occurrence {
    /// The K3 file object `{mime,name,ref,size}` exactly as projected at start.
    pub object: Json,
    /// The content digest locked at read time.
    pub digest: String,
    /// Page count the host could determine from the input; `None` when unknown.
    pub pages: Option<u32>,
}
impl Occurrence {
    pub fn reference(&self) -> &str { self.object.get("ref").and_then(Json::as_str).unwrap_or("") }
}

/// Why a submitted list is refused. Every reason ends the call with ARG_INVALID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deny { Shape, Missing, Repeated, OldOrder, Foreign, Altered }

/// The occurrences of one run and the last approved order.
#[derive(Clone, Debug)]
pub struct Order { occ: Vec<Occurrence>, approved: Option<Vec<usize>> }

impl Order {
    pub fn new(occ: Vec<Occurrence>) -> Self { Order { occ, approved: None } }
    pub fn occurrences(&self) -> &[Occurrence] { &self.occ }
    /// The list shown before start, in input order.
    pub fn shown(&self) -> Json { Json::Arr(self.occ.iter().map(|o| o.object.clone()).collect()) }
    /// The order the host will accept: the last approved one, otherwise the shown one.
    pub fn current(&self) -> Vec<usize> { self.approved.clone().unwrap_or_else(|| (0..self.occ.len()).collect()) }
    pub fn approved(&self) -> Option<&[usize]> { self.approved.as_deref() }

    /// `ctx.ui.order(files)`: only this run's own list, as shown, may be passed.
    pub fn ask(&self, args: &Json) -> Result<(), Code> {
        if encode_jcs(args) == encode_jcs(&self.shown()) { Ok(()) } else { Err(Code::ArgInvalid) }
    }
    /// The user's arrangement, given as references. The order editor can only produce a
    /// permutation of this run's occurrences; anything else is blocked and the form stays.
    /// Returns the reply: the same objects, rearranged.
    pub fn answer(&mut self, refs: &Json) -> Result<Json, Deny> {
        let idx = self.indices_of_refs(refs)?;
        self.approved = Some(idx.clone());
        Ok(Json::Arr(idx.iter().map(|&i| self.occ[i].object.clone()).collect()))
    }
    fn indices_of_refs(&self, refs: &Json) -> Result<Vec<usize>, Deny> {
        let arr = refs.as_arr().ok_or(Deny::Shape)?;
        let mut out = Vec::new();
        for r in arr {
            let r = r.as_str().ok_or(Deny::Shape)?;
            let i = self.occ.iter().position(|o| o.reference() == r).ok_or(Deny::Foreign)?;
            if out.contains(&i) { return Err(Deny::Repeated); }
            out.push(i);
        }
        if out.len() != self.occ.len() { return Err(Deny::Missing); }
        Ok(out)
    }

    /// `ctx.document.toPdf({files})`: exactly one key, and the list must equal the
    /// current order object for object. Returns the occurrence indices in order.
    pub fn check_submit(&self, args: &Json) -> Result<Vec<usize>, Deny> {
        let obj = args.as_obj().ok_or(Deny::Shape)?;
        if obj.len() != 1 || obj[0].0 != "files" { return Err(Deny::Shape); }
        let arr = obj[0].1.as_arr().ok_or(Deny::Shape)?;
        let mut got = Vec::new();
        for f in arr {
            let r = f.get("ref").and_then(Json::as_str).ok_or(Deny::Shape)?;
            let Some(i) = self.occ.iter().position(|o| o.reference() == r) else { return Err(Deny::Foreign) };
            // Same reference, different object: a forged or edited occurrence.
            if encode_jcs(f) != encode_jcs(&self.occ[i].object) { return Err(Deny::Altered); }
            if got.contains(&i) { return Err(Deny::Repeated); }
            got.push(i);
        }
        if got.len() != self.occ.len() { return Err(Deny::Missing); }
        if got != self.current() { return Err(Deny::OldOrder); }
        Ok(got)
    }
}

/// One occurrence's place in the product: 1-based first and last page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span { pub occurrence: usize, pub first: u32, pub last: u32 }

/// The expected product, from the input alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan { pub spans: Vec<Span>, pub total: u32 }
impl Plan {
    pub fn to_json(&self, order: &Order) -> Json {
        Json::obj(vec![
            ("spans", Json::Arr(self.spans.iter().map(|s| Json::obj(vec![
                ("first", Json::Int(s.first as i64)), ("last", Json::Int(s.last as i64)),
                ("ref", Json::str(order.occ[s.occurrence].reference()))])).collect())),
            ("total", Json::Int(self.total as i64)),
        ])
    }
}

/// The plan, or the occurrences whose page count is unknown (the host says so first).
pub fn plan(order: &Order, seq: &[usize], lim: &Limits) -> Result<Plan, PlanGap> {
    let unknown: Vec<usize> = seq.iter().copied().filter(|&i| order.occ[i].pages.is_none()).collect();
    if !unknown.is_empty() { return Err(PlanGap::Unknown(unknown)); }
    let mut spans = Vec::new();
    let mut next = 1u32;
    for &i in seq {
        let p = order.occ[i].pages.unwrap();
        if p == 0 { return Err(PlanGap::Empty(i)); }
        spans.push(Span { occurrence: i, first: next, last: next + p - 1 });
        next += p;
        if next - 1 > lim.max_pages { return Err(PlanGap::TooMany); }
    }
    Ok(Plan { spans, total: next - 1 })
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanGap { Unknown(Vec<usize>), Empty(usize), TooMany }

/// The bytes of one source, in submission order, read again just before conversion.
pub struct SourceBytes<'a> { pub bytes: &'a [u8], pub mime: &'a str }

/// A converter fixed by the host: fixed format and options, read-only sources, a new output.
pub trait Converter {
    fn id(&self) -> &'static str;
    /// Only an approved, registered converter may publish formats.
    fn approved(&self) -> bool;
    fn formats(&self) -> &'static [&'static str];
    /// Whether the product is the simulation manifest rather than a PDF.
    fn simulated(&self) -> bool;
    fn convert(&self, sources: &[SourceBytes<'_>], lim: &Limits) -> Result<Vec<u8>, Code>;
}

/// The formats the host publishes for `document.toPdf`. A simulation never contributes.
pub fn published_formats(converters: &[&dyn Converter]) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = converters.iter().filter(|c| c.approved() && !c.simulated()).flat_map(|c| c.formats().iter().copied()).collect();
    v.sort();
    v.dedup();
    v
}

/// Test faults for the simulation: each must be caught by [`verify`] or end with no product.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault { DropLastPage, SwapFirstTwo, ForeignPage, ExtraPage, FailMidway }

/// The simulated converter. Its page count per source comes from a lookup the test
/// provides (by content digest), standing in for a real format reader.
pub struct Simulated { pub fault: Option<Fault>, pub pages_of: Vec<(String, u32)> }

pub const SIM_MAGIC: &str = "%VPASTE-SIMULATED-PDF 1";

impl Converter for Simulated {
    fn id(&self) -> &'static str { "simulated" }
    fn approved(&self) -> bool { false }
    fn formats(&self) -> &'static [&'static str] { &["image/png", "image/jpeg"] }
    fn simulated(&self) -> bool { true }
    fn convert(&self, sources: &[SourceBytes<'_>], lim: &Limits) -> Result<Vec<u8>, Code> {
        let mut pages: Vec<(usize, u32, u32, String)> = Vec::new();
        for (i, s) in sources.iter().enumerate() {
            if self.fault == Some(Fault::FailMidway) && i == sources.len() / 2 { return Err(Code::ConversionFailed); }
            let d = sha256_hex(s.bytes);
            let n = self.pages_of.iter().find(|(k, _)| *k == d).map(|(_, n)| *n).ok_or(Code::ConversionFailed)?;
            for k in 1..=n { pages.push((i, k, n, d.clone())); }
        }
        match self.fault {
            Some(Fault::DropLastPage) => { pages.pop(); }
            Some(Fault::SwapFirstTwo) if pages.len() > 1 => pages.swap(0, 1),
            Some(Fault::ForeignPage) => { if let Some(p) = pages.last_mut() { p.3 = sha256_hex(b"elsewhere"); } }
            Some(Fault::ExtraPage) => { if let Some(p) = pages.last().cloned() { pages.push(p); } }
            _ => {}
        }
        if pages.len() as u32 > lim.max_pages { return Err(Code::LimitExceeded); }
        let mut out = format!("{SIM_MAGIC}\npages {}\n", pages.len());
        for (n, (i, k, of, d)) in pages.iter().enumerate() {
            out.push_str(&format!("page {} source {} part {}/{} sha256 {}\n", n + 1, i, k, of, d));
        }
        if out.len() > lim.max_output { return Err(Code::LimitExceeded); }
        Ok(out.into_bytes())
    }
}

/// What verification saw: the page sequence by occurrence reference, for the preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview { pub pages: Vec<(String, u32)>, pub total: u32, pub spans: Vec<Span> }
impl Preview {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("pages", Json::Arr(self.pages.iter().map(|(r, k)| Json::str(format!("{r}#{k}"))).collect())),
            ("total", Json::Int(self.total as i64)),
        ])
    }
}

/// One page of a product as an independent reader sees it: which submitted source it came
/// from, its place in that source (part of of), and the digest of the source content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageOrigin { pub source: usize, pub part: u32, pub of: u32, pub digest: String }

/// Phase 2 D4 internal adaptation point: the host's independent reader of a converter's
/// product. A real PDF library plugs in here (and as a [`Converter`]); the public SDK call,
/// its argument shape and its result do not change. A product no reader can read is never
/// delivered.
pub trait ProductReader {
    fn id(&self) -> &'static str;
    /// Whether this reader reads products of `converter` (by converter id).
    fn reads(&self, converter: &str) -> bool;
    fn pages(&self, product: &[u8]) -> Result<Vec<PageOrigin>, Code>;
}

/// Reads the simulation manifest only.
pub struct SimulatedReader;
impl ProductReader for SimulatedReader {
    fn id(&self) -> &'static str { "simulated-reader" }
    fn reads(&self, converter: &str) -> bool { converter == "simulated" }
    fn pages(&self, product: &[u8]) -> Result<Vec<PageOrigin>, Code> {
        let text = std::str::from_utf8(product).map_err(|_| Code::ConversionFailed)?;
        let mut lines = text.lines();
        if lines.next() != Some(SIM_MAGIC) { return Err(Code::ConversionFailed); }
        let total: usize = lines.next().and_then(|l| l.strip_prefix("pages ")).and_then(|n| n.parse().ok()).ok_or(Code::ConversionFailed)?;
        let mut out = Vec::new();
        for (n, l) in lines.enumerate() {
            let f: Vec<&str> = l.split(' ').collect();
            let ok = f.len() == 8 && f[0] == "page" && f[2] == "source" && f[4] == "part" && f[6] == "sha256";
            if !ok || f[1].parse::<usize>().ok() != Some(n + 1) { return Err(Code::ConversionFailed); }
            let source: usize = f[3].parse().map_err(|_| Code::ConversionFailed)?;
            let (part, of) = f[5].split_once('/').and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))).ok_or(Code::ConversionFailed)?;
            out.push(PageOrigin { source, part, of, digest: f[7].to_string() });
        }
        if out.len() != total { return Err(Code::ConversionFailed); }
        Ok(out)
    }
}

/// Independent page check of a product against the submitted sequence and (when known)
/// the plan, with the simulation reader. Any other product cannot be verified in this
/// environment and is refused (no delivery without verification).
pub fn verify(product: &[u8], order: &Order, seq: &[usize], digests_now: &[String], plan: Option<&Plan>) -> Result<Preview, Code> {
    verify_with(&SimulatedReader, product, order, seq, digests_now, plan)
}

/// The same check with any reader: the rules do not depend on the product format.
pub fn verify_with(reader: &dyn ProductReader, product: &[u8], order: &Order, seq: &[usize], digests_now: &[String], plan: Option<&Plan>) -> Result<Preview, Code> {
    let origins = reader.pages(product)?;
    let total = origins.len() as u32;
    let mut pages = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let (mut cur_src, mut cur_part, mut cur_of) = (0usize, 0u32, 0u32);
    for (n, o) in origins.iter().enumerate() {
        let (src, k, of) = (o.source, o.part, o.of);
        // Sources appear in submission order, each as one contiguous run 1..of.
        let expect_src = if n == 0 { 0 } else if cur_part == cur_of { cur_src + 1 } else { cur_src };
        if src != expect_src || src >= seq.len() { return Err(Code::ConversionFailed); }
        let expect_k = if n == 0 || src != cur_src { 1 } else { cur_part + 1 };
        if k != expect_k || of == 0 || k > of || (k > 1 && of != cur_of) { return Err(Code::ConversionFailed); }
        // Each page carries the source it came from; it must be this run's locked content.
        let occ = seq[src];
        if o.digest != digests_now[src] || o.digest != order.occ[occ].digest { return Err(Code::ConversionFailed); }
        if k == 1 { spans.push(Span { occurrence: occ, first: n as u32 + 1, last: n as u32 + of }); }
        pages.push((order.occ[occ].reference().to_string(), k));
        (cur_src, cur_part, cur_of) = (src, k, of);
    }
    if total == 0 || cur_part != cur_of || cur_src + 1 != seq.len() { return Err(Code::ConversionFailed); }
    if let Some(p) = plan { if p.spans != spans || p.total != total { return Err(Code::ConversionFailed); } }
    Ok(Preview { pages, total, spans })
}

/// Picks the converter and reader the host would use for this run: only an approved,
/// non-simulated converter with a reader that reads it counts as real support; a simulation
/// is used only when the run is a simulation. `None`: CAPABILITY_MISSING for a real run.
pub fn pick<'a>(converters: &'a [&'a dyn Converter], readers: &'a [&'a dyn ProductReader], simulation: bool)
    -> Option<(&'a dyn Converter, &'a dyn ProductReader)> {
    converters.iter().copied()
        .filter(|c| if simulation { c.simulated() } else { c.approved() && !c.simulated() })
        .find_map(|c| readers.iter().copied().find(|r| r.reads(c.id())).map(|r| (c, r)))
}

/// The derived File the host issues for a verified product. The simulation's product is
/// typed as the manifest it is, so it can never pass for a PDF anywhere downstream.
pub fn derived_object(reference: &str, product: &[u8], simulated: bool) -> Json {
    let (mime, name) = if simulated { ("text/x-vpaste-simulated-pdf", "document.sim.txt") } else { ("application/pdf", "document.pdf") };
    Json::obj(vec![("mime", Json::str(mime)), ("name", Json::str(name)), ("ref", Json::str(reference)), ("size", Json::Int(product.len() as i64))])
}
