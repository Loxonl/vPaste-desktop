//! Work order 26: the harness. One core (cs-core input/run/output, cs-store commit and
//! settings) drives the wire sessions, a real engine and a throwaway SQLite file over
//! synthetic adapters. It replaces the work-order-14 temporary host.
//!
//! Every adapter, store and executor answer goes through an [`Env`]. The live env records
//! each answer on a tape; [`Replay`] plays a tape back without an engine, database or
//! adapter, and must reproduce the same step trace. Real and simulation runs of the same
//! case are compared step by step: a simulation never touches the selection, history or
//! clipboard, so those stages show as skipped or simulated, and every other stage must be
//! identical.
//!
//! Calls: `ui.ask` (work order 30) goes through the wire sessions, the run ledger and the
//! host's own K3 check, with the user's answers scripted per case. `ui.crop` and
//! `image.transform` (31) use the image adapter; `ui.order` and `document.toPdf` (32) use
//! the document adapter, whose only converter here is a simulation. `process.translate` and
//! `mail.send` (33) go through the host's authorizer, grant page and send preview to fake
//! services in this process; receipts come from the host's own ledger. Other ops end the
//! run CAPABILITY_MISSING until their adapters arrive.

pub mod timing;
pub mod exec;
pub use exec::{Child, ExecSide, InProc, Next};
use cs_checks::Es2022Strict;
use cs_contract::errors::{Code, Phase, WireError};
use cs_contract::json::{self, Json};
use cs_contract::package::{import_text, Package};
use cs_contract::ports::{Fact, HistoryPort, HistoryRecord, InputPayload, SelectionPort, SourceIdentity, CommitOutcome};
use cs_contract::sha256_hex;
use cs_core::k4::{self, Item};
use cs_image::{Loss, Refusal, Request};
use cs_document::{Converter, Occurrence, Order, PlanGap, Simulated};
use cs_tool::{Binding, ExecRequest, FakeTool, Settle, ToolScript, TrustRecord, TrustState, TrustStore};
use cs_services::{Behavior, FakeMail, FakeTranslate, MailRequest, Receipt, ReceiptMode, Receipts, ServiceOutcome, TranslateRequest};
use cs_core::policy::{self as authz, Authorizer, Cat, GrantStore, Need, RunFacts};
use cs_core::input::{self, Candidate, Limits, Origin, Policy, Reason, Retention, Wake};
use cs_core::output::{self, Clipboard, Delivered, Facts, Output, Plan, Save};
use cs_core::run::Handover;
use cs_core::run::{Eff, Run};
use cs_store::journal::{ActState, Journal, Stage as JStage, Status as JStatus};
use cs_engine::{ops_for, Backend};
use cs_store::settings::{Blocked, SettingsStore};
use cs_store::{CommitError, Mode, Original, Started, Store};
use cs_wire::session::{Host, HostEvent};
use cs_wire::Msg;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::path::Path;

pub const RUN_ID: &str = "11111111111111111111111111111111";
pub const BUILD: &str = "test-02";
pub const CHALLENGE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub const POLICY_REV: u64 = 7;

// ---------------------------------------------------------------- the case

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunMode { Real, Simulation }
impl RunMode { pub fn as_str(self) -> &'static str { match self { RunMode::Real => "real", RunMode::Simulation => "simulation" } } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// External selection after an explicit wake.
    Selection,
    /// Paused or excluded source: the user chose "use once".
    UseOnce,
    /// A history card, by id (revision 1 as stored).
    Card,
}

/// Something that happens while the executor's terminal frame is in flight, or (for
/// `CardEdited`) between the click and the start commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum During { Nothing, UserCopy(String), Cancel, Revoke, CardEdited }

/// What the synthetic user does with each ask form, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer { Submit(Json), Cancel }

#[derive(Clone, Debug)]
pub struct Case {
    pub name: String,
    pub input: String,
    pub source: Source,
    pub mode: RunMode,
    pub platform: &'static str,
    pub paused: bool,
    pub clipboard_epoch: u64,
    pub during: During,
    pub run_ms: i64,
    pub answers: Vec<Answer>,
    /// An image input (encoded bytes) instead of text; `input` is then unused.
    pub image: Option<Vec<u8>>,
    /// What the user does in the system save dialog.
    pub save: SaveChoice,
    /// A multi-file input (one external selection) instead of text; `input` is then unused.
    pub files: Option<Vec<CaseFile>>,
    /// The converter the host has for `document.toPdf`.
    pub converter: ConverterChoice,
    /// A same-name, different-content replacement of one source occurrence.
    pub replace: Option<Replace>,
    /// Secret keys bound to synthetic references before the run (real mode). A simulation
    /// binds every secret key to its synthetic reference by itself.
    pub bind: Vec<String>,
    /// The fake services the host has. `None`: no adapter (CAPABILITY_MISSING).
    pub translate: Option<Behavior>,
    pub mail: Option<Behavior>,
    /// What the user does with each send preview, in order.
    pub previews: Vec<PreviewAct>,
    /// The scripted fake tool behind local.exec. `None`: no tool proxy (CAPABILITY_MISSING).
    pub tool: Option<ToolScript>,
    /// Tools the user bound by hand on this machine (never searched for by name).
    pub bindings: Vec<Binding>,
    /// What the user does on the high-permission trust preview, if it is shown.
    pub trust: TrustAct,
    /// A package (and its bindings) the user trusted earlier on this installation.
    pub trusted_before: Option<(String, Vec<Binding>)>,
    /// After the start and before the call, the bound tool is replaced by this one.
    pub swap_binding: Option<Binding>,
    /// Before the start the user accepts that the only destination is the result window
    /// (I4: a replaceText script started from a history card has no selection to replace).
    pub accept_panel: bool,
    /// Real time the user takes before answering each ui.ask / ui.order / ui.crop (review
    /// F-02). The host ledger pauses runMs for it; J must not count it either.
    pub user_wait_ms: u64,
}

/// The user's choice on the high-permission trust preview (S4). Default: not trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrustAct { Trust, Cancel }

/// One user action on the host's send preview.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewAct {
    Confirm,
    /// Confirm, then click confirm again (and the host try to hand over again).
    DoubleConfirm,
    Cancel,
    Deny,
    /// "Return to edit" with these field changes; the edited request is previewed anew.
    Edit(Json),
    /// Click confirm on the preview that an edit replaced.
    StaleConfirm,
    /// Nobody answers until the 120 s user wait runs out.
    Expire,
}

/// The only credentials in this lab: a synthetic reference per secret key.
pub fn synthetic_ref(key: &str) -> String { format!("synthetic-{key}") }

/// Host request ids and receipt references share one id space here: 2222…, 3333…, 4444…
/// (32 repeated hex digits), as in the design's F-frames.
pub fn repeated_id(n: u32) -> String { if (1..=0xf).contains(&n) { format!("{n:x}").repeat(32) } else { format!("{:032x}", 0xf0u128 + n as u128) } }

/// One file of a multi-file selection. `pages` is what the host can tell from the input
/// (`None` = unknown); `actual` is what the simulated converter will find.
#[derive(Clone, Debug)]
pub struct CaseFile { pub name: String, pub mime: String, pub bytes: Vec<u8>, pub pages: Option<u32>, pub actual: u32 }

/// Which document converters the host has registered for a case. The choice between them is
/// `cs_document::pick`: a real run needs an approved, non-simulated converter with a reader,
/// a simulation uses the simulator (review P2-D6 F-03).
/// - `None`: nothing registered; the call is refused with CAPABILITY_MISSING.
/// - `Simulated`: only the simulator; a real run is refused with CAPABILITY_MISSING.
/// - `StandIn`: a test-only stand-in for an approved converter, plus the simulator. No PDF
///   library is chosen yet (G-32-1), so this is how the real-mode order, verification and save
///   paths are exercised; evidence names it "stand-in" and it is never a PDF converter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConverterChoice { None, Simulated(Option<cs_document::Fault>), StandIn(Option<cs_document::Fault>) }

/// Test-only stand-in for an approved converter: the simulator's per-page provenance under
/// its own id, so the product can only be read by [`StandInReader`].
struct StandIn(Simulated);
impl Converter for StandIn {
    fn id(&self) -> &'static str { "stand-in" }
    fn approved(&self) -> bool { true }
    fn formats(&self) -> &'static [&'static str] { self.0.formats() }
    fn simulated(&self) -> bool { false }
    fn convert(&self, sources: &[cs_document::SourceBytes<'_>], lim: &cs_document::Limits) -> Result<Vec<u8>, Code> { self.0.convert(sources, lim) }
}
struct StandInReader;
impl cs_document::ProductReader for StandInReader {
    fn id(&self) -> &'static str { "stand-in-reader" }
    fn reads(&self, converter: &str) -> bool { converter == "stand-in" }
    fn pages(&self, product: &[u8]) -> Result<Vec<cs_document::PageOrigin>, Code> { cs_document::SimulatedReader.pages(product) }
}

/// Runs `f` with the converter and reader the host would pick for this choice and mode, or
/// returns CAPABILITY_MISSING when there is none.
fn with_converter<T>(choice: ConverterChoice, simulation: bool, pages_of: Vec<(String, u32)>,
    f: impl FnOnce(&dyn Converter, &dyn cs_document::ProductReader) -> Result<T, Code>) -> Result<T, Code> {
    let fault = match choice { ConverterChoice::None => None, ConverterChoice::Simulated(x) | ConverterChoice::StandIn(x) => x };
    let sim = Simulated { fault, pages_of: pages_of.clone() };
    let stand = StandIn(Simulated { fault, pages_of });
    let convs: Vec<&dyn Converter> = match choice { ConverterChoice::None => vec![], ConverterChoice::Simulated(_) => vec![&sim], ConverterChoice::StandIn(_) => vec![&stand, &sim] };
    let readers: [&dyn cs_document::ProductReader; 2] = [&cs_document::SimulatedReader, &StandInReader];
    match cs_document::pick(&convs, &readers, simulation) { Some((c, r)) => f(c, r), None => Err(Code::CapabilityMissing) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceAt { BeforePdf, InSaveDialog }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replace { pub at: ReplaceAt, pub index: usize }

/// The reference the host issues for source occurrence `i` (0-based) of a run.
pub fn source_ref(i: usize) -> String { format!("src-{:04}", i + 1) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveChoice { Save, Cancel }

/// The reference the host issues for the one image occurrence of a run.
pub const IMAGE_REF: &str = "img-0001";

/// The case's input as the adapter would report it: text, or an image whose header and
/// budget were read (an unreadable or over-budget image is refused).
pub fn case_payload(case: &Case) -> Result<InputPayload, Code> {
    if let Some(fs) = &case.files {
        return Ok(InputPayload::Files(fs.iter().enumerate().map(|(i, f)| cs_contract::ports::FileMeta {
            reference: source_ref(i), name: f.name.clone(), size: f.bytes.len() as u64, mime: f.mime.clone(), digest: sha256_hex(&f.bytes) }).collect()));
    }
    match &case.image {
        None => Ok(InputPayload::Text(case.input.clone())),
        Some(bytes) => cs_image::probe(bytes, &cs_image::Limits::default()).map(|h| {
            let (w, hh) = h.display();
            InputPayload::Image { reference: IMAGE_REF.into(), width: w as u64, height: hh as u64, mime: h.format.mime().into() }
        }),
    }
}

impl Case {
    pub fn image(name: &str, bytes: Vec<u8>) -> Self { Case { image: Some(bytes), ..Case::new(name, "") } }
    pub fn files(name: &str, files: Vec<CaseFile>) -> Self { Case { files: Some(files), converter: ConverterChoice::StandIn(None), ..Case::new(name, "") } }
    pub fn new(name: &str, input: &str) -> Self {
        Case { name: name.into(), input: input.into(), source: Source::Selection, mode: RunMode::Real, platform: "windows", paused: false,
            clipboard_epoch: 17, during: During::Nothing, run_ms: 10_000, answers: Vec::new(), image: None, save: SaveChoice::Save,
            files: None, converter: ConverterChoice::None, replace: None, bind: Vec::new(), translate: Some(Behavior::Answer), mail: Some(Behavior::Answer), previews: Vec::new(),
            tool: None, bindings: Vec::new(), trust: TrustAct::Cancel, trusted_before: None, swap_binding: None, accept_panel: false, user_wait_ms: 0 }
    }
}

// ---------------------------------------------------------------- trace

#[derive(Clone, Debug, PartialEq)]
pub struct Stage { pub stage: &'static str, pub status: &'static str, pub detail: Json }
impl Stage {
    pub fn to_json(&self) -> Json { Json::obj(vec![("detail", self.detail.clone()), ("stage", Json::str(self.stage)), ("status", Json::str(self.status))]) }
}

#[derive(Clone, Debug)]
pub struct FrameRec { pub from: char, pub body: String, pub sha256: String }
impl FrameRec {
    fn of(from: char, bytes: &[u8]) -> Self { FrameRec { from, body: String::from_utf8_lossy(&bytes[4..]).into_owned(), sha256: sha256_hex(bytes) } }
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub stages: Vec<Stage>,
    pub counts: [Option<u32>; 7],
    pub probe: [u32; 3],
    pub end: String,
    pub error: Option<WireError>,
    pub delivery: &'static str,
    pub note: Option<&'static str>,
    pub panel: Option<String>,
    /// A panel result's rows (output panel), shown with explicit copy buttons only.
    pub items: Vec<Item>,
    /// Ask forms shown, replies sent, and calls J made after a cancel or refusal.
    pub asks: u32,
    pub replies: u32,
    /// saveFile: files the save proxy wrote (None: must be checked), and what was written.
    pub files: Option<u32>,
    pub saved: Vec<SavedFile>,
    pub clipboard: Clipboard,
    /// Live only.
    pub frames: Vec<FrameRec>,
    pub tape: Vec<Json>,
    pub late_bytes_discarded: usize,
    pub clean_eof: bool,
    /// External action rows in arbiter order (C5), and what the fake services received.
    pub effects: Vec<String>,
    pub received: [u32; 2],
    /// Packages that declare local.exec: (tool starts, requests the fake tool received).
    pub tool: Option<(Option<u32>, u32)>,
}

impl Outcome {
    pub fn counts_json(&self) -> Json { Json::Arr(self.counts.iter().map(|c| c.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null)).collect()) }
    /// The comparable part: stages, counts, end, delivery and what the user is left with.
    pub fn summary(&self) -> Json {
        Json::obj(vec![
            ("clipboard", Json::obj(vec![("epoch", Json::Int(self.clipboard.epoch as i64)), ("recorded", Json::Arr(self.clipboard.recorded.iter().map(Json::str).collect())), ("text", Json::str(&self.clipboard.text))])),
            ("counts", self.counts_json()),
            ("delivery", Json::str(self.delivery)),
            ("end", Json::str(&self.end)),
            ("files", self.files.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null)),
            ("items", Json::Arr(self.items.iter().map(|i| Json::obj(vec![("label", Json::str(&i.label)), ("text", Json::str(&i.text))])).collect())),
            ("note", self.note.map(Json::str).unwrap_or(Json::Null)),
            ("panel", self.panel.as_deref().map(Json::str).unwrap_or(Json::Null)),
            ("probe", Json::Arr(self.probe.iter().map(|n| Json::Int(*n as i64)).collect())),
            ("replies", Json::Int(self.replies as i64)),
            ("saved", Json::Arr(self.saved.iter().map(SavedFile::to_json).collect())),
            ("stages", Json::Arr(self.stages.iter().map(Stage::to_json).collect())),
        ]).with_services(&self.effects, self.received).with_tool(self.tool)
    }
}

trait WithServices { fn with_services(self, effects: &[String], received: [u32; 2]) -> Json; fn with_tool(self, tool: Option<(Option<u32>, u32)>) -> Json; }
impl WithServices for Json {
    /// Runs without external actions keep the summary they had before work order 33.
    fn with_services(self, effects: &[String], received: [u32; 2]) -> Json {
        if effects.is_empty() && received == [0, 0] { return self; }
        let Json::Obj(mut v) = self else { unreachable!() };
        v.push(("effects".into(), Json::Arr(effects.iter().map(Json::str).collect())));
        v.push(("received".into(), Json::Arr(received.iter().map(|n| Json::Int(*n as i64)).collect())));
        v.sort_by(|a, b| a.0.cmp(&b.0));
        Json::Obj(v)
    }
    /// Only packages that declare local.exec carry the tool tally (summaries before 34 keep their shape).
    fn with_tool(self, tool: Option<(Option<u32>, u32)>) -> Json {
        let Some((starts, received)) = tool else { return self };
        let Json::Obj(mut v) = self else { unreachable!() };
        v.push(("tool".into(), Json::obj(vec![("received", Json::Int(received as i64)), ("starts", starts.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null))])));
        v.sort_by(|a, b| a.0.cmp(&b.0));
        Json::Obj(v)
    }
}

/// A file the save proxy wrote. `bytes` is kept only by the live run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedFile { pub name: String, pub size: u64, pub sha256: String, pub bytes: Vec<u8> }
impl SavedFile {
    pub fn to_json(&self) -> Json { Json::obj(vec![("name", Json::str(&self.name)), ("sha256", Json::str(&self.sha256)), ("size", Json::Int(self.size as i64))]) }
    fn from_json(j: &Json) -> Self {
        SavedFile { name: j.get("name").and_then(Json::as_str).unwrap().into(), size: j.get("size").and_then(Json::as_int).unwrap() as u64, sha256: j.get("sha256").and_then(Json::as_str).unwrap().into(), bytes: Vec::new() }
    }
}

// ---------------------------------------------------------------- environment

/// What came back from the executor once its terminal frame reached the host.
#[derive(Clone, Debug, PartialEq)]
pub enum Terminal { Result(Json), Fail(WireError), Locked(Code), Silent, Call { seq: i64, op: String, args: Json } }

/// What the host writes to the run journal (P3-03). Replay ignores it; the tapes and the
/// evidence summaries do not include it.
#[derive(Clone, Debug)]
pub enum JEvent {
    /// The script about to be started (its id goes into the journal row of the start commit).
    Script(String),
    /// An external action's row: its state as the run ledger has it, or `Pending` written
    /// ahead of a handover (intent registered before delegation, C5).
    Action { request: String, kind: &'static str, check: String, state: Eff },
}

pub trait Env {
    /// Run-journal write (P3-03). Default: nothing (replay, units without a journal).
    fn journal(&mut self, _e: JEvent) {}
    fn probe(&mut self) -> Fact<SourceIdentity>;
    fn read(&mut self) -> Fact<InputPayload>;
    fn publish(&mut self) -> Fact<()>;
    fn read_card(&mut self) -> Fact<HistoryRecord>;
    fn edit_card(&mut self);
    fn settings(&mut self, manifest: &Json) -> Result<Json, Blocked>;
    /// Empty-executor handshake (hello / ready). Err is the terminal the host locked:
    /// SDK_UNSUPPORTED from J, PROTOCOL_ERROR, DISCONNECTED or TIMEOUT (Q2). Nothing starts.
    fn handshake(&mut self) -> Result<(), WireError>;
    fn commit(&mut self, original: &Original, mode: &Mode) -> Result<Started, CommitError>;
    /// Send start; the executor runs and its terminal frame is now in flight.
    fn start(&mut self, start: Msg, body: &str, ops: Vec<&'static str>);
    /// Deliver the in-flight frame to the host.
    fn collect(&mut self) -> Terminal;
    /// The host's reply to call `seq`; the executor resumes and its next frame goes in flight.
    fn reply(&mut self, seq: i64, value: Json);
    /// The controlled image adapter on this run's image; Ok is the derived File object.
    fn transform(&mut self, req: &Request, accepted: Option<Loss>) -> Result<Json, Refusal>;
    /// The save proxy writes a derived file under the name the user chose.
    fn save_file(&mut self, file: &Json, name: &str) -> SavedFile;
    /// Convert the sources in `seq` order, then verify the product independently against
    /// the order and plan. Returns the derived File and the preview, or why nothing came out.
    fn to_pdf(&mut self, order: &Order, seq: &[usize], plan: Option<&cs_document::Plan>) -> Result<(Json, Json), Code>;
    /// The host's recheck of every source occurrence against the digest locked at read.
    fn sources_changed(&mut self) -> bool;
    /// Test hook: a same-name, different-content file replaces source `i`.
    fn replace_source(&mut self, i: usize);
    /// The handover to the fake translate service (real mode only).
    fn translate(&mut self, req: &TranslateRequest, credential: &str) -> ServiceOutcome<String>;
    /// The handover to the fake mail service (real mode only).
    fn mail(&mut self, req: &MailRequest, account: &str) -> ServiceOutcome<()>;
    /// A fresh receipt reference from the host's id space.
    fn issue_ref(&mut self) -> String;
    /// The host's SERVICE_FAILED error frame for call `seq`; the executor's promise rejects.
    fn service_failed(&mut self, seq: i64);
    /// What the fakes received: [translate requests, mail requests].
    fn received(&mut self) -> [u32; 2];
    /// The handover to the scripted fake tool. Nothing is ever launched.
    fn tool(&mut self, req: &ExecRequest, fingerprint: &str) -> ToolScript;
    /// Requests the fake tool received.
    fn tool_received(&mut self) -> u32;
    /// Send finish. If the terminal frame was never collected it arrives late and is dropped.
    fn finish(&mut self, end: Option<WireError>, delivery: &str);
    fn take_tape(&mut self) -> Vec<Json>;
    fn take_frames(&mut self) -> (Vec<FrameRec>, usize, bool);
}

// ---- tape encoding

fn fact_json<T>(f: &Fact<T>, done: impl Fn(&T) -> Json) -> Json {
    match f { Fact::Done(t) => Json::obj(vec![("done", done(t))]), Fact::Refused(c) => Json::obj(vec![("refused", Json::str(c.as_str()))]), Fact::Unknown => Json::str("unknown") }
}
fn json_fact<T>(j: &Json, done: impl Fn(&Json) -> T) -> Fact<T> {
    if let Some(d) = j.get("done") { return Fact::Done(done(d)); }
    if let Some(c) = j.get("refused").and_then(Json::as_str) { return Fact::Refused(Code::parse(c).unwrap()); }
    Fact::Unknown
}
fn ident_json(i: &SourceIdentity) -> Json { Json::obj(vec![("focusEpoch", Json::Int(i.focus_epoch as i64)), ("protected", Json::Bool(i.protected)), ("source", Json::str(&i.source))]) }
fn json_ident(j: &Json) -> SourceIdentity { SourceIdentity { source: j.get("source").and_then(Json::as_str).unwrap().into(), focus_epoch: j.get("focusEpoch").and_then(Json::as_int).unwrap() as u64, protected: j.get("protected").and_then(Json::as_bool).unwrap() } }
fn text_of(p: &InputPayload) -> &str { match p { InputPayload::Text(t) => t, _ => panic!("harness cards are text") } }
fn payload_json(p: &InputPayload) -> Json {
    match p {
        InputPayload::Text(t) => Json::str(t),
        InputPayload::Image { .. } => input::projection(p).get("image").unwrap().clone(),
        InputPayload::Files(_) => input::projection(p),
    }
}
fn json_payload(j: &Json) -> InputPayload {
    if j.get("kind").and_then(Json::as_str) == Some("files") {
        // The tape keeps only the projection; digests are not needed to replay a read.
        return InputPayload::Files(j.get("files").and_then(Json::as_arr).unwrap().iter().map(|f| cs_contract::ports::FileMeta {
            reference: f.get("ref").and_then(Json::as_str).unwrap().into(), name: f.get("name").and_then(Json::as_str).unwrap().into(),
            size: f.get("size").and_then(Json::as_int).unwrap() as u64, mime: f.get("mime").and_then(Json::as_str).unwrap().into(), digest: String::new() }).collect());
    }
    match j.as_str() {
        Some(t) => InputPayload::Text(t.into()),
        None => InputPayload::Image {
            reference: j.get("ref").and_then(Json::as_str).unwrap().into(), width: j.get("width").and_then(Json::as_int).unwrap() as u64,
            height: j.get("height").and_then(Json::as_int).unwrap() as u64, mime: j.get("mime").and_then(Json::as_str).unwrap().into(),
        },
    }
}
fn refusal_json(r: &Result<Json, Refusal>) -> Json {
    match r {
        Ok(f) => Json::obj(vec![("file", f.clone())]),
        Err(Refusal::Code(c)) => Json::obj(vec![("code", Json::str(c.as_str()))]),
        Err(Refusal::NeedsConsent(l)) => Json::obj(vec![("consent", Json::obj(vec![("animation", Json::Bool(l.animation)), ("transparency", Json::Bool(l.transparency))]))]),
    }
}
fn json_refusal(j: &Json) -> Result<Json, Refusal> {
    if let Some(f) = j.get("file") { return Ok(f.clone()); }
    if let Some(c) = j.get("code").and_then(Json::as_str) { return Err(Refusal::Code(Code::parse(c).unwrap())); }
    let l = j.get("consent").unwrap();
    Err(Refusal::NeedsConsent(Loss { animation: l.get("animation").and_then(Json::as_bool).unwrap(), transparency: l.get("transparency").and_then(Json::as_bool).unwrap() }))
}
fn loss_json(l: &Loss) -> Json { Json::obj(vec![("animation", Json::Bool(l.animation)), ("transparency", Json::Bool(l.transparency))]) }
fn started_json(r: &Result<Started, CommitError>) -> Json {
    match r {
        Ok(Started::NewRecord(i)) => Json::obj(vec![("new", Json::Int(*i))]),
        Ok(Started::Reused(i)) => Json::obj(vec![("reused", Json::Int(*i))]),
        Ok(Started::Existing(i)) => Json::obj(vec![("existing", Json::Int(*i))]),
        Ok(Started::InMemory) => Json::str("memory"),
        Err(e) => Json::obj(vec![("err", Json::str(format!("{e:?}")))]),
    }
}
fn json_started(j: &Json) -> Result<Started, CommitError> {
    if let Some(i) = j.get("new").and_then(Json::as_int) { return Ok(Started::NewRecord(i)); }
    if let Some(i) = j.get("reused").and_then(Json::as_int) { return Ok(Started::Reused(i)); }
    if let Some(i) = j.get("existing").and_then(Json::as_int) { return Ok(Started::Existing(i)); }
    if j.as_str() == Some("memory") { return Ok(Started::InMemory); }
    Err(match j.get("err").and_then(Json::as_str).unwrap() {
        "Busy" => CommitError::Busy, "Revoked" => CommitError::Revoked, "InputChanged" => CommitError::InputChanged,
        "NotStorable" => CommitError::NotStorable, "StoreFailed" => CommitError::StoreFailed, _ => CommitError::Unknown,
    })
}
fn blocked_json(r: &Result<Json, Blocked>) -> Json {
    let e = |k: &str, key: &str| Json::obj(vec![("err", Json::obj(vec![("key", Json::str(key)), ("kind", Json::str(k))]))]);
    match r {
        Ok(v) => Json::obj(vec![("ok", v.clone())]),
        Err(Blocked::Missing(k)) => e("missing", k),
        Err(Blocked::Reselect(k)) => e("reselect", k),
        Err(Blocked::Invalid(k)) => e("invalid", k),
        Err(Blocked::Capability(k)) => e("capability", k),
    }
}
fn json_blocked(j: &Json) -> Result<Json, Blocked> {
    if let Some(v) = j.get("ok") { return Ok(v.clone()); }
    let e = j.get("err").unwrap();
    let key = e.get("key").and_then(Json::as_str).unwrap().to_string();
    Err(match e.get("kind").and_then(Json::as_str).unwrap() {
        "missing" => Blocked::Missing(key), "reselect" => Blocked::Reselect(key), "invalid" => Blocked::Invalid(key), _ => Blocked::Capability(key),
    })
}
fn terminal_json(t: &Terminal) -> Json {
    match t {
        Terminal::Result(v) => Json::obj(vec![("result", v.clone())]),
        Terminal::Fail(e) => Json::obj(vec![("fail", e.to_json())]),
        Terminal::Locked(c) => Json::obj(vec![("locked", Json::str(c.as_str()))]),
        Terminal::Silent => Json::str("silent"),
        Terminal::Call { seq, op, args } => Json::obj(vec![("call", Json::obj(vec![("args", args.clone()), ("op", Json::str(op)), ("seq", Json::Int(*seq))]))]),
    }
}
fn json_terminal(j: &Json) -> Terminal {
    if let Some(v) = j.get("result") { return Terminal::Result(v.clone()); }
    if let Some(v) = j.get("fail") { return Terminal::Fail(WireError::from_json(v).unwrap()); }
    if let Some(c) = j.get("call") {
        return Terminal::Call { seq: c.get("seq").and_then(Json::as_int).unwrap(), op: c.get("op").and_then(Json::as_str).unwrap().into(), args: c.get("args").unwrap().clone() };
    }
    if let Some(c) = j.get("locked").and_then(Json::as_str) { return Terminal::Locked(Code::parse(c).unwrap()); }
    Terminal::Silent
}
fn rec(op: &str, answer: Json) -> Json { Json::obj(vec![("answer", answer), ("op", Json::str(op))]) }
fn hexs(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
/// The tape form of what the fake tool did (bytes as hex, so undecodable output survives).
fn script_json(s: &ToolScript) -> Json {
    match s {
        ToolScript::Exit { code, stdout, stderr } => Json::obj(vec![("exit", Json::Int(*code as i64)), ("stderr", Json::str(hexs(stderr))), ("stdout", Json::str(hexs(stdout)))]),
        ToolScript::Crash => Json::str("crash"),
        ToolScript::NotStarted => Json::str("notStarted"),
        ToolScript::Lost => Json::str("lost"),
        ToolScript::Silent => Json::str("silent"),
    }
}
fn json_script(j: &Json) -> ToolScript {
    match j.as_str() {
        Some("crash") => ToolScript::Crash,
        Some("notStarted") => ToolScript::NotStarted,
        Some("lost") => ToolScript::Lost,
        Some("silent") => ToolScript::Silent,
        _ => ToolScript::Exit { code: j.get("exit").and_then(Json::as_int).unwrap() as i32,
            stdout: cs_tool::hex(j.get("stdout").and_then(Json::as_str).unwrap()).unwrap(), stderr: cs_tool::hex(j.get("stderr").and_then(Json::as_str).unwrap()).unwrap() },
    }
}

// ---- live

/// Synthetic adapters, a throwaway SQLite store and settings file, wire sessions and an engine.
pub struct Live<X: ExecSide> {
    /// Where J runs: in this process or as a child process (P3-02).
    pub exec: X,
    /// How long the host waits for J's next frame after a send (runMs + grace).
    window: std::time::Duration,
    /// Bytes from a closed J that never formed a complete frame.
    partial: Vec<u8>,
    ended_clean: bool,
    pub selection: Fact<InputPayload>,
    pub identity: Fact<SourceIdentity>,
    pub store: Store,
    pub settings_store: SettingsStore,
    pub card: Option<(i64, i64)>,
    /// The run journal, on the same history file as the store (P3-03).
    pub journal: Journal,
    script_id: Option<String>,
    /// Whether the start commit wrote this run's journal row (never for temporary runs).
    pub journaled: bool,
    /// Last journal state written per action request.
    acts: Vec<(String, ActState)>,
    /// How far the start went (also for runs that are not journaled).
    reached: Option<JStage>,
    /// Test sync points (P3-04), each called after the journal write of that point, if any:
    /// "approving" (right before the start commit), "committed", "delegated", "started"
    /// (start frame written to J, before its answer), "js",
    /// "prepared", "intent" (pending written, handover not yet made), "settling". Never set
    /// outside tests.
    pub hook: Option<Box<dyn FnMut(&'static str)>>,
    pub host: Host,
    in_flight: Option<Vec<u8>>,
    /// The executor stopped without a frame it could stand behind (engine broke, crashed):
    /// its side of the connection is gone. Q3: the host sees EOF between frames.
    exec_lost: bool,
    tape: Vec<Json>,
    frames: Vec<FrameRec>,
    late: usize,
    /// The image occurrence's source bytes (read-only), derived files by ref, save folder.
    image_src: Option<Vec<u8>>,
    derived: Vec<(String, Vec<u8>)>,
    save_dir: std::path::PathBuf,
    /// Source occurrences of a multi-file run (bytes as they are now) and the converter.
    sources: Vec<CaseFile>,
    converter: ConverterChoice,
    /// The fake online services, the keys to bind, and the shared id space.
    fake_translate: Option<FakeTranslate>,
    fake_mail: Option<FakeMail>,
    bind: Vec<String>,
    simulation: bool,
    ids: Rc<Cell<u32>>,
    fake_tool: Option<FakeTool>,
    /// The case's user wait, and whether the outstanding call is one the user answers.
    user_wait: std::time::Duration,
    awaiting_user: bool,
}

/// Extra time the host allows J beyond runMs before calling it silent (child process only;
/// J's own interrupt fires at runMs of engine time and then sends nothing).
pub const J_GRACE_MS: u64 = 2_000;

impl<B: Backend> Live<InProc<B>> {
    /// J in this process (unit path). `dir` must be a fresh directory.
    pub fn new(backend: B, dir: &Path, case: &Case) -> Self { Live::with_exec(InProc::new(backend, RUN_ID, BUILD), dir, case) }
}

impl<X: ExecSide> Live<X> {
    /// `dir` must be a fresh directory; the case's input becomes the selection, and for a
    /// card case it is stored as an ordinary listener record first.
    pub fn with_exec(exec: X, dir: &Path, case: &Case) -> Self {
        let store = Store::open(&dir.join("history.sqlite")).unwrap();
        let card = (case.source == Source::Card).then(|| (store.ordinary_copy(&Original::text(&case.input), "listener").unwrap(), 1));
        let ids = Rc::new(Cell::new(1u32));
        let host_ids = ids.clone();
        // An image is accepted only if its header can be read and its budget holds (I1).
        let selection = match case_payload(case) { Ok(p) => Fact::Done(p), Err(c) => Fact::Refused(c) };
        let save_dir = dir.join("chosen-folder");
        std::fs::create_dir_all(&save_dir).unwrap();
        Live {
            exec,
            window: std::time::Duration::from_millis(case.run_ms as u64 + J_GRACE_MS),
            partial: Vec::new(),
            ended_clean: true,
            selection,
            identity: Fact::Done(SourceIdentity { source: "editor-A".into(), focus_epoch: 1, protected: false }),
            store,
            settings_store: SettingsStore::open(&dir.join("settings.sqlite")).unwrap(),
            card,
            journal: Journal::open(&dir.join("history.sqlite")).unwrap(),
            script_id: None,
            journaled: false,
            acts: Vec::new(),
            reached: None,
            hook: None,
            host: Host::new(RUN_ID, BUILD, CHALLENGE, Box::new(move || { host_ids.set(host_ids.get() + 1); repeated_id(host_ids.get()) })),
            in_flight: None,
            exec_lost: false,
            tape: Vec::new(),
            frames: Vec::new(),
            late: 0,
            image_src: case.image.clone(),
            derived: Vec::new(),
            save_dir,
            sources: case.files.clone().unwrap_or_default(),
            converter: case.converter,
            fake_translate: case.translate.map(FakeTranslate::new),
            fake_mail: case.mail.map(FakeMail::new),
            bind: case.bind.clone(),
            simulation: case.mode == RunMode::Simulation,
            ids,
            fake_tool: case.tool.clone().map(FakeTool::new),
            user_wait: std::time::Duration::from_millis(case.user_wait_ms),
            awaiting_user: false,
        }
    }
}

impl<X: ExecSide> Live<X> {
    fn at(&mut self, point: &'static str) { if let Some(h) = self.hook.as_mut() { h(point); } }
    fn stage(&mut self, to: JStage, point: &'static str) {
        if self.reached.map_or(false, |r| r >= to) { return; }
        self.reached = Some(to);
        if self.journaled { self.journal.stage(RUN_ID, to).unwrap(); }
        self.at(point);
    }
    /// J's answer to the frame just sent becomes the frame in flight (or J is gone).
    fn take_next(&mut self, n: Next) {
        // The first frame J sends after the start: the script ran (stage js).
        if matches!(n, Next::Frame(_)) { self.stage(JStage::Js, "js"); }
        self.in_flight = match n {
            Next::Frame(b) => Some(b),
            Next::Silent => None,
            // J closed without a frame it could stand behind: the host sees EOF (Q3).
            Next::Lost(partial) => { self.exec_lost = true; self.partial = partial; None }
        };
    }
}

impl<X: ExecSide> Env for Live<X> {
    fn probe(&mut self) -> Fact<SourceIdentity> { let f = self.identity.clone(); self.tape.push(rec("probe", fact_json(&f, ident_json))); f }
    fn read(&mut self) -> Fact<InputPayload> { let f = self.selection.clone(); self.tape.push(rec("read", fact_json(&f, payload_json))); f }
    fn publish(&mut self) -> Fact<()> { let f = Fact::Done(()); self.tape.push(rec("publish", fact_json(&f, |_| Json::Null))); f }
    fn read_card(&mut self) -> Fact<HistoryRecord> {
        let f = match self.card {
            Some((id, rev)) => match self.store.payload(id) {
                Some((_, bytes, egress)) => Fact::Done(HistoryRecord { id: id as u64, revision: rev as u64, payload: InputPayload::Text(String::from_utf8(bytes).unwrap()), no_auto_egress: egress == 1, source: "listener".into() }),
                None => Fact::Refused(Code::InputChanged),
            },
            None => Fact::Refused(Code::CapabilityMissing),
        };
        self.tape.push(rec("readCard", fact_json(&f, |r| Json::obj(vec![("id", Json::Int(r.id as i64)), ("revision", Json::Int(r.revision as i64)), ("text", Json::str(text_of(&r.payload)))]))));
        f
    }
    fn edit_card(&mut self) {
        if let Some((id, _)) = self.card {
            self.store.conn.execute("UPDATE records SET payload=?1, revision=revision+1 WHERE id=?2", rusqlite::params![b"edited".to_vec(), id]).unwrap();
        }
    }
    fn settings(&mut self, manifest: &Json) -> Result<Json, Blocked> {
        // Only synthetic bindings exist here: the case's keys in real mode, every secret
        // key in a simulation (which never looks up a real credential).
        let secrets: Vec<String> = manifest.get("settings").and_then(Json::as_arr).map(|a| a.iter()
            .filter(|f| f.get("type").and_then(Json::as_str) == Some("secret"))
            .filter_map(|f| f.get("key").and_then(Json::as_str).map(String::from)).collect()).unwrap_or_default();
        let keys: Vec<String> = if self.simulation { secrets } else { self.bind.clone() };
        for k in keys { self.settings_store.bind(manifest, &k, &synthetic_ref(&k)).expect("a synthetic binding"); }
        let r = self.settings_store.project(manifest);
        self.tape.push(rec("settings", blocked_json(&r)));
        r
    }
    fn handshake(&mut self) -> Result<(), WireError> {
        let f = self.host.hello();
        self.frames.push(FrameRec::of('H', &f));
        let locked = |c: Code| Err(WireError::new(c, Phase::Prepare));
        match self.exec.hello(&f, std::time::Duration::from_millis(cs_wire::session::HANDSHAKE_MS)) {
            Next::Frame(r) => {
                self.frames.push(FrameRec::of('J', &r));
                match self.host.receive(&r).as_slice() {
                    [HostEvent::Ready] => Ok(()),
                    [HostEvent::Locked(_), HostEvent::Fail(e)] => Err(*e),
                    [HostEvent::Locked(c), ..] => locked(*c),
                    other => panic!("unexpected host events at handshake: {other:?}"),
                }
            }
            // Q2: no verified ready within the window: TIMEOUT, never started.
            Next::Silent => match self.host.handshake_tick(cs_wire::session::HANDSHAKE_MS) { Some(HostEvent::Locked(c)) => locked(c), other => panic!("{other:?}") },
            Next::Lost(p) => {
                self.exec_lost = true;
                if !p.is_empty() { self.frames.push(FrameRec::of('J', &p)); let _ = self.host.receive(&p); }
                match self.host.eof() { HostEvent::Locked(c) => locked(c), other => panic!("{other:?}") }
            }
        }
    }
    fn commit(&mut self, original: &Original, mode: &Mode) -> Result<Started, CommitError> {
        let r = self.store.commit_start_with(RUN_ID, original, mode, POLICY_REV as i64, "editor-A", self.script_id.as_deref());
        // The journal row was in the start transaction: it exists exactly when the marker does
        // (an unknown commit is settled by looking the marker up, never by resending).
        self.journaled = match &r {
            Ok(Started::InMemory) => false,
            Ok(_) => true,
            Err(CommitError::Unknown) => self.store.check_marker(RUN_ID) == cs_store::MarkerCheck::Committed,
            Err(_) => false,
        };
        self.tape.push(rec("commit", started_json(&r)));
        if self.journaled { self.at("committed"); }
        r
    }
    fn start(&mut self, start: Msg, body: &str, ops: Vec<&'static str>) {
        // J derives body and ops from the start frame itself (one path for both boundaries).
        let _ = (body, ops);
        if let Msg::Start { run_ms, .. } = &start { self.window = std::time::Duration::from_millis(*run_ms as u64 + J_GRACE_MS); }
        let f = self.host.start(start);
        self.frames.push(FrameRec::of('H', &f));
        // The permit is recorded as handed over before the frame is written (C5 order).
        self.stage(JStage::Delegated, "delegated");
        let hook = &mut self.hook;
        let n = self.exec.send_then(&f, self.window, &mut || if let Some(h) = hook.as_mut() { h("started") });
        self.take_next(n);
    }
    fn collect(&mut self) -> Terminal {
        let t = match self.in_flight.take() {
            None if self.exec_lost => match { if !self.partial.is_empty() { let p = std::mem::take(&mut self.partial); self.frames.push(FrameRec::of('J', &p)); let _ = self.host.receive(&p); } self.host.eof() } {
                HostEvent::Locked(c) => Terminal::Locked(c),
                other => panic!("unexpected host event at executor loss: {other:?}"),
            },
            None => Terminal::Silent,
            Some(bytes) => {
                self.frames.push(FrameRec::of('J', &bytes));
                match self.host.receive(&bytes).as_slice() {
                    [HostEvent::Result(v)] => Terminal::Result(v.clone()),
                    [HostEvent::Fail(e)] => Terminal::Fail(*e),
                    // A failure J reported outside the run phase keeps the phase it was reported
                    // in: an uncaught service failure (F14/F15), and J's own argument check
                    // (ARG_INVALID / LIMIT_EXCEEDED in `call`, Q1 "JS 送出前"; review F-01).
                    [HostEvent::Locked(c), HostEvent::Fail(e)] if e.code == *c && e.phase != Phase::Run => Terminal::Fail(*e),
                    [HostEvent::Locked(c), ..] => Terminal::Locked(*c),
                    [HostEvent::Call { seq, op, args, .. }] => {
                        self.awaiting_user = matches!(op.as_str(), "ui.ask" | "ui.order" | "ui.crop");
                        Terminal::Call { seq: *seq, op: op.clone(), args: args.clone() }
                    }
                    other => panic!("unexpected host events {other:?}"),
                }
            }
        };
        self.tape.push(rec("collect", terminal_json(&t)));
        t
    }
    fn reply(&mut self, seq: i64, value: Json) {
        if std::mem::take(&mut self.awaiting_user) && !self.user_wait.is_zero() { std::thread::sleep(self.user_wait); }
        let f = self.host.reply(seq, value);
        self.frames.push(FrameRec::of('H', &f));
        let n = self.exec.send(&f, self.window);
        self.take_next(n);
    }
    fn transform(&mut self, req: &Request, accepted: Option<Loss>) -> Result<Json, Refusal> {
        let src = self.image_src.as_deref().expect("an image run");
        let r = cs_image::transform(src, req, &cs_image::Limits::default(), accepted).map(|d| {
            let reference = format!("file-{:04}", self.derived.len() + 1);
            let name = match d.format { cs_image::Format::Png => "image.png", cs_image::Format::Jpeg => "image.jpg" };
            let file = Json::obj(vec![("mime", Json::str(d.format.mime())), ("name", Json::str(name)), ("ref", Json::str(&reference)), ("size", Json::Int(d.bytes.len() as i64))]);
            self.derived.push((reference, d.bytes));
            file
        });
        self.tape.push(rec("transform", refusal_json(&r)));
        r
    }
    fn save_file(&mut self, file: &Json, name: &str) -> SavedFile {
        let r = file.get("ref").and_then(Json::as_str).unwrap();
        let bytes = self.derived.iter().find(|(k, _)| k == r).map(|(_, b)| b.clone()).expect("a derived file");
        // Never overwrite: a new destination inside the chosen folder.
        let path = self.save_dir.join(name);
        assert!(!path.exists(), "the proxy never overwrites");
        std::fs::write(&path, &bytes).unwrap();
        let back = std::fs::read(&path).unwrap();
        let saved = SavedFile { name: name.into(), size: back.len() as u64, sha256: sha256_hex(&back), bytes: back };
        self.tape.push(rec("save", saved.to_json()));
        saved
    }
    fn to_pdf(&mut self, order: &Order, seq: &[usize], plan: Option<&cs_document::Plan>) -> Result<(Json, Json), Code> {
        let lim = cs_document::Limits::default();
        let pages_of = self.sources.iter().map(|f| (sha256_hex(&f.bytes), f.actual)).collect();
        let src: Vec<cs_document::SourceBytes> = seq.iter().map(|&i| cs_document::SourceBytes { bytes: &self.sources[i].bytes, mime: &self.sources[i].mime }).collect();
        let now: Vec<String> = seq.iter().map(|&i| sha256_hex(&self.sources[i].bytes)).collect();
        let r = with_converter(self.converter, self.simulation, pages_of, |conv, reader| {
            let product = conv.convert(&src, &lim)?;
            let preview = cs_document::verify_with(reader, &product, order, seq, &now, plan)?;
            Ok((product, preview, conv.simulated()))
        }).map(|(product, preview, simulated)| {
            let reference = format!("file-{:04}", self.derived.len() + 1);
            let file = cs_document::derived_object(&reference, &product, simulated);
            self.derived.push((reference, product));
            (file, preview.to_json())
        });
        self.tape.push(rec("toPdf", match &r { Ok((f, p)) => Json::obj(vec![("file", f.clone()), ("preview", p.clone())]), Err(c) => Json::obj(vec![("refused", Json::str(c.as_str()))]) }));
        r
    }
    fn sources_changed(&mut self) -> bool {
        let locked = match &self.selection { Fact::Done(InputPayload::Files(fs)) => fs.iter().map(|f| f.digest.clone()).collect::<Vec<_>>(), _ => Vec::new() };
        let changed = self.sources.iter().zip(&locked).any(|(f, d)| sha256_hex(&f.bytes) != *d);
        self.tape.push(rec("recheck", Json::Bool(changed)));
        changed
    }
    fn replace_source(&mut self, i: usize) { self.sources[i].bytes.extend_from_slice(b"-replaced"); }
    fn translate(&mut self, req: &TranslateRequest, credential: &str) -> ServiceOutcome<String> {
        let r = self.fake_translate.as_mut().expect("a translate adapter").handle(req, credential);
        self.tape.push(rec("translate", match &r { ServiceOutcome::Done(t) => Json::obj(vec![("done", Json::str(t))]), ServiceOutcome::Refused => Json::str("refused"), ServiceOutcome::NoAnswer => Json::str("silent") }));
        r
    }
    fn mail(&mut self, req: &MailRequest, account: &str) -> ServiceOutcome<()> {
        let r = self.fake_mail.as_mut().expect("a mail adapter").handle(req, account);
        self.tape.push(rec("mail", Json::str(match r { ServiceOutcome::Done(()) => "done", ServiceOutcome::Refused => "refused", ServiceOutcome::NoAnswer => "silent" })));
        r
    }
    fn issue_ref(&mut self) -> String {
        self.ids.set(self.ids.get() + 1);
        let r = repeated_id(self.ids.get());
        self.tape.push(rec("ref", Json::str(&r)));
        r
    }
    fn service_failed(&mut self, seq: i64) {
        let f = self.host.service_failed(seq);
        self.frames.push(FrameRec::of('H', &f));
        let n = self.exec.send(&f, self.window);
        self.take_next(n);
    }
    fn received(&mut self) -> [u32; 2] {
        let r = [self.fake_translate.as_ref().map(|f| f.received.len() as u32).unwrap_or(0), self.fake_mail.as_ref().map(|f| f.received.len() as u32).unwrap_or(0)];
        self.tape.push(rec("received", Json::Arr(r.iter().map(|n| Json::Int(*n as i64)).collect())));
        r
    }
    fn tool(&mut self, req: &ExecRequest, fingerprint: &str) -> ToolScript {
        let r = self.fake_tool.as_mut().expect("a tool proxy").handle(req, fingerprint);
        self.tape.push(rec("tool", script_json(&r)));
        r
    }
    fn tool_received(&mut self) -> u32 {
        let n = self.fake_tool.as_ref().map(|t| t.received.len() as u32).unwrap_or(0);
        self.tape.push(rec("toolReceived", Json::Int(n as i64)));
        n
    }
    fn journal(&mut self, e: JEvent) {
        match e {
            JEvent::Script(id) => { self.script_id = Some(id); self.at("approving"); }
            JEvent::Action { request, kind, check, state } => {
                if !self.journaled { return; }
                let to = match state { Eff::Prepared => ActState::Prepared, Eff::NotSubmitted => ActState::NotSubmitted, Eff::Pending => ActState::Pending,
                    Eff::Accepted => ActState::Accepted, Eff::Failed => ActState::Failed, Eff::Unknown => ActState::Unknown };
                let prev = self.acts.iter().find(|(r, _)| *r == request).map(|(_, s)| *s);
                if prev == Some(to) { return; }
                let ok = if prev == Some(ActState::Pending) && to == ActState::NotSubmitted { self.journal.not_taken(RUN_ID, &request).unwrap() }
                    else { self.journal.action(RUN_ID, &request, kind, to, &check).unwrap() };
                if ok {
                    match self.acts.iter_mut().find(|(r, _)| *r == request) { Some(x) => x.1 = to, None => self.acts.push((request, to)) }
                    if to == ActState::Pending { self.at("intent"); }
                    if to == ActState::Prepared { self.at("prepared"); }
                }
            }
        }
    }
    fn finish(&mut self, end: Option<WireError>, delivery: &str) {
        // Settlement is written before J is told (the terminal is the host's, C3).
        if self.journaled {
            let code = end.map(|e| e.code.as_str()).unwrap_or("OK");
            self.journal.status(RUN_ID, JStatus::Done, Some(code), delivery == "panel").unwrap();
            self.at("settling");
        }
        if self.exec_lost {
            // No trusted, writable connection: the terminal is recorded on the host only.
            let _ = self.host.finish(end, delivery);
            let e = self.exec.finish(None);
            self.ended_clean = false;
            self.late += e.extra.len();
            return;
        }
        let f = self.host.finish(end, delivery);
        self.frames.push(FrameRec::of('H', &f));
        let e = self.exec.finish(Some(&f));
        self.ended_clean = e.clean;
        let mut late = self.in_flight.take().unwrap_or_default();
        late.extend(e.extra);
        if !late.is_empty() {
            self.frames.push(FrameRec::of('J', &late));
            let before = self.host.discarded_bytes;
            assert!(self.host.receive(&late).is_empty(), "late frame must be discarded");
            self.late = self.host.discarded_bytes - before;
        }
    }
    fn take_tape(&mut self) -> Vec<Json> { std::mem::take(&mut self.tape) }
    fn take_frames(&mut self) -> (Vec<FrameRec>, usize, bool) {
        let clean = !self.exec_lost && self.ended_clean && self.host.eof() == HostEvent::CleanEof;
        (std::mem::take(&mut self.frames), self.late, clean)
    }
}


// ---- replay

/// Plays a tape back. Any difference in the order of operations is a failure.
pub struct Replay { tape: std::collections::VecDeque<Json> }
impl Replay {
    pub fn new(tape: Vec<Json>) -> Self { Replay { tape: tape.into() } }
    fn next(&mut self, op: &str) -> Json {
        let e = self.tape.pop_front().unwrap_or_else(|| panic!("tape ended before {op}"));
        assert_eq!(e.get("op").and_then(Json::as_str), Some(op), "replay diverged");
        e.get("answer").unwrap().clone()
    }
    pub fn exhausted(&self) -> bool { self.tape.is_empty() }
}
impl Env for Replay {
    fn probe(&mut self) -> Fact<SourceIdentity> { json_fact(&self.next("probe"), json_ident) }
    fn read(&mut self) -> Fact<InputPayload> { json_fact(&self.next("read"), json_payload) }
    fn publish(&mut self) -> Fact<()> { json_fact(&self.next("publish"), |_| ()) }
    fn read_card(&mut self) -> Fact<HistoryRecord> {
        json_fact(&self.next("readCard"), |j| HistoryRecord { id: j.get("id").and_then(Json::as_int).unwrap() as u64, revision: j.get("revision").and_then(Json::as_int).unwrap() as u64,
            payload: InputPayload::Text(j.get("text").and_then(Json::as_str).unwrap().into()), no_auto_egress: false, source: "listener".into() })
    }
    fn edit_card(&mut self) {}
    fn settings(&mut self, _m: &Json) -> Result<Json, Blocked> { json_blocked(&self.next("settings")) }
    fn handshake(&mut self) -> Result<(), WireError> { Ok(()) }
    fn commit(&mut self, _o: &Original, _m: &Mode) -> Result<Started, CommitError> { json_started(&self.next("commit")) }
    fn start(&mut self, _s: Msg, _b: &str, _o: Vec<&'static str>) {}
    fn collect(&mut self) -> Terminal { json_terminal(&self.next("collect")) }
    fn reply(&mut self, _s: i64, _v: Json) {}
    fn transform(&mut self, _r: &Request, _a: Option<Loss>) -> Result<Json, Refusal> { json_refusal(&self.next("transform")) }
    fn save_file(&mut self, _f: &Json, _n: &str) -> SavedFile { SavedFile::from_json(&self.next("save")) }
    fn to_pdf(&mut self, _o: &Order, _s: &[usize], _p: Option<&cs_document::Plan>) -> Result<(Json, Json), Code> {
        let j = self.next("toPdf");
        match j.get("refused").and_then(Json::as_str) {
            Some(c) => Err(Code::parse(c).unwrap()),
            None => Ok((j.get("file").unwrap().clone(), j.get("preview").unwrap().clone())),
        }
    }
    fn sources_changed(&mut self) -> bool { self.next("recheck").as_bool().unwrap() }
    fn replace_source(&mut self, _i: usize) {}
    fn translate(&mut self, _r: &TranslateRequest, _c: &str) -> ServiceOutcome<String> {
        let j = self.next("translate");
        match (j.get("done").and_then(Json::as_str), j.as_str()) { (Some(t), _) => ServiceOutcome::Done(t.into()), (_, Some("refused")) => ServiceOutcome::Refused, _ => ServiceOutcome::NoAnswer }
    }
    fn mail(&mut self, _r: &MailRequest, _a: &str) -> ServiceOutcome<()> {
        match self.next("mail").as_str() { Some("done") => ServiceOutcome::Done(()), Some("refused") => ServiceOutcome::Refused, _ => ServiceOutcome::NoAnswer }
    }
    fn issue_ref(&mut self) -> String { self.next("ref").as_str().unwrap().into() }
    fn service_failed(&mut self, _s: i64) {}
    fn received(&mut self) -> [u32; 2] { let j = self.next("received"); let a = j.as_arr().unwrap(); [a[0].as_int().unwrap() as u32, a[1].as_int().unwrap() as u32] }
    fn tool(&mut self, _r: &ExecRequest, _f: &str) -> ToolScript { json_script(&self.next("tool")) }
    fn tool_received(&mut self) -> u32 { self.next("toolReceived").as_int().unwrap() as u32 }
    fn finish(&mut self, _e: Option<WireError>, _d: &str) {}
    fn take_tape(&mut self) -> Vec<Json> { Vec::new() }
    fn take_frames(&mut self) -> (Vec<FrameRec>, usize, bool) { (Vec::new(), 0, true) }
}

// ---- port adapters over an Env (the core's input functions take ports)

/// Counts adapter operations (identity query, body read, summary published) as V3 `probe`.
struct Ports<'a> { env: RefCell<&'a mut dyn Env>, probe: RefCell<[u32; 3]> }
impl SelectionPort for Ports<'_> {
    fn probe_identity(&self, _w: &str) -> Fact<SourceIdentity> { self.probe.borrow_mut()[0] += 1; self.env.borrow_mut().probe() }
    fn read(&self, _w: &str) -> Fact<InputPayload> { self.probe.borrow_mut()[1] += 1; self.env.borrow_mut().read() }
    fn publish_summary(&self, _w: &str, _s: &str) -> Fact<()> { self.probe.borrow_mut()[2] += 1; self.env.borrow_mut().publish() }
}
impl HistoryPort for Ports<'_> {
    fn find_same_value(&self, _p: &InputPayload) -> Fact<Option<u64>> { Fact::Refused(Code::CapabilityMissing) }
    fn commit_start(&self, _r: &str, _p: &InputPayload, _u: Option<u64>) -> Fact<CommitOutcome> { Fact::Refused(Code::CapabilityMissing) }
    fn query_start_marker(&self, _r: &str) -> Fact<bool> { Fact::Refused(Code::CapabilityMissing) }
    fn read_card(&self, _i: u64, _v: u64) -> Fact<HistoryRecord> { self.env.borrow_mut().read_card() }
}

// ---------------------------------------------------------------- the driver

fn st(stage: &'static str, status: &'static str, detail: Json) -> Stage { Stage { stage, status, detail } }
fn why(w: impl std::fmt::Debug) -> Json { Json::str(format!("{w:?}")) }

/// K4 for copyText/replaceText/panel text: exactly {type:"text", text:string}.
pub fn k4_text(v: &Json) -> Option<String> { k4::text(v) }

/// Line 3 onwards of the canonical package text.
pub fn body_of(source: &str) -> String {
    let mut it = source.splitn(3, '\n');
    it.next(); it.next();
    it.next().unwrap_or("").to_string()
}

fn output_of(p: &Package) -> Output {
    match p.output() { "copyText" => Output::CopyText, "replaceText" => Output::ReplaceText, "panel" => Output::Panel, "saveFile" => Output::SaveFile, _ => Output::MailReceipt }
}

pub fn run_case(env: &mut dyn Env, package_text: &str, case: &Case) -> Outcome {
    let real = case.mode == RunMode::Real;
    let lim = Limits::default();
    let mut stages = Vec::new();
    let mut counts: [Option<u32>; 7] = [Some(0); 7];
    let mut clip = Clipboard::new(case.clipboard_epoch, "old");
    let mut policy = Policy { revision: POLICY_REV, paused: case.paused, excluded: false };
    let wake = Wake { id: "w1".into(), reason: Reason::User, source: "editor-A".into(), focus_epoch: 1, policy_revision: POLICY_REV, clipboard_epoch: case.clipboard_epoch };
    let mut probe = [0u32; 3];
    let no_run = |stages: Vec<Stage>, counts, probe, clip, env: &mut dyn Env, end: &str| {
        let tape = env.take_tape();
        Outcome { stages, counts, probe, end: end.into(), error: None, delivery: "none", note: None, panel: None, items: Vec::new(), asks: 0, replies: 0, files: None, saved: Vec::new(), clipboard: clip, frames: Vec::new(), tape, late_bytes_discarded: 0, clean_eof: true, effects: Vec::new(), received: [0, 0], tool: None }
    };

    // 1. Input (P1/P2, I1/I2). A simulation uses the synthetic input and reads nothing real.
    let inp = if !real {
        for s in ["probe", "read", "publish"] { stages.push(st(s, "skipped", Json::str("simulation"))); }
        let payload = match case_payload(case) {
            Ok(p) => p,
            Err(c) => { stages.push(st("input", "refused", Json::str(c.as_str()))); return no_run(stages, counts, probe, clip, env, "noRun"); }
        };
        input::Input { origin: Origin::Selection, retention: Retention::Temporary, payload,
            binding: input::Binding { wake: wake.id.clone(), source: wake.source.clone(), focus_epoch: 1, policy_revision: POLICY_REV, clipboard_epoch: case.clipboard_epoch, card: None } }
    } else {
        let picked = {
            let ports = Ports { env: RefCell::new(&mut *env), probe: RefCell::new([0; 3]) };
            let r = match case.source {
                Source::Selection => match input::candidate(&ports, &wake, &policy, None, 0, &lim) {
                    Candidate::Ready(i) => Ok(i),
                    other => Err(why(other)),
                },
                Source::UseOnce => match input::candidate(&ports, &wake, &policy, None, 0, &lim) {
                    Candidate::TemporaryOnly { .. } => input::allow_once(&ports, &wake, &policy, &lim).map_err(why),
                    other => Err(why(other)),
                },
                Source::Card => input::from_card(&ports, &wake, 1, 1, &policy, &lim).map_err(why),
            };
            probe = *ports.probe.borrow();
            r
        };
        match picked {
            Ok(i) => {
                stages.push(st("input", "done", Json::obj(vec![("origin", why(i.origin)), ("retention", why(i.retention)), ("summary", Json::str(input::summary(&i.payload)))])));
                i
            }
            Err(w) => { stages.push(st("input", "refused", w)); return no_run(stages, counts, probe, clip, env, "noRun"); }
        }
    };
    counts[0] = Some(1);

    // 2. The click: the host's own chain, no adapter call.
    let now = input::Now { wake: inp.binding.wake.clone(), source: inp.binding.source.clone(), focus_epoch: inp.binding.focus_epoch, policy_revision: policy.revision, clipboard_epoch: case.clipboard_epoch, chain_intact: true };
    match input::revalidate(&inp, &now) {
        Ok(()) => stages.push(st("click", "done", Json::Null)),
        Err(w) => { stages.push(st("click", "refused", why(w))); return no_run(stages, counts, probe, clip, env, "noRun"); }
    }

    // 3. Package, announced destination, settings.
    let pkg = import_text(package_text, &Es2022Strict).expect("package imports");
    let out = output_of(&pkg);
    let ann = output::announce(out, inp.origin);
    stages.push(st("prepare", "done", Json::obj(vec![("announce", Json::str(ann.text)), ("digest", Json::str(&pkg.digest)), ("id", Json::str(pkg.id()))])));
    if ann.needs_accept {
        if !case.accept_panel { stages.push(st("announce", "refused", Json::str("needsAccept"))); return no_run(stages, counts, probe, clip, env, "noRun"); }
        stages.push(st("announce", "accepted", Json::str("panelOnly")));
    }
    let settings = match env.settings(&pkg.manifest) {
        Ok(s) => { stages.push(st("settings", "done", s.clone())); s }
        Err(b) => {
            stages.push(st("settings", "refused", why(&b)));
            let end = b.code().map(|c| c.as_str()).unwrap_or("noRun");
            return no_run(stages, counts, probe, clip, env, end);
        }
    };

    // 3b. High permission (S4), only for packages that declare local.exec: every key resolves
    // to a tool the user bound by hand (or an asset of the package) that is new enough for
    // this platform, then the exact trust record must be trusted. Default: not trusted.
    let exec_keys: Vec<String> = pkg.permissions().iter().filter(|p| p.get("op").and_then(Json::as_str) == Some("local.exec"))
        .filter_map(|p| p.get("key").and_then(Json::as_str).map(String::from)).collect();
    let declares_tool = !exec_keys.is_empty();
    let install = format!("install-{}", pkg.id());
    let mut trust_store = TrustStore::default();
    let mut trust_prompts = 0u32;
    if let Some((old_text, old_bindings)) = &case.trusted_before {
        let old = import_text(old_text, &Es2022Strict).expect("the earlier package imports");
        if let Ok(r) = cs_tool::resolve(&old.manifest, case.platform, old_bindings) {
            trust_store.trust(TrustRecord::new(&install, "local", &old.manifest, &old.digest, case.platform, &r));
        }
    }
    if declares_tool {
        let resolved = match cs_tool::resolve(&pkg.manifest, case.platform, &case.bindings) {
            Ok(r) => r,
            Err(g) => {
                stages.push(st("tool", "refused", Json::obj(vec![("key", Json::str(&g.key)), ("why", Json::str(g.why))])));
                let mut o = no_run(stages, counts, probe, clip, env, g.code().as_str());
                o.tool = Some((Some(0), 0));
                return o;
            }
        };
        let record = TrustRecord::new(&install, "local", &pkg.manifest, &pkg.digest, case.platform, &resolved);
        match trust_store.check(&record) {
            TrustState::Trusted => stages.push(st("trust", "reused", Json::Null)),
            state => {
                // The host's own trust preview: fixed notice, what runs, and what changed.
                trust_prompts += 1;
                let changed = match &state { TrustState::Changed(f) => Json::Arr(f.iter().map(|x| Json::str(*x)).collect()), _ => Json::str("new") };
                stages.push(st("trust", "shown", Json::obj(vec![("changed", changed), ("notice", Json::str(cs_tool::NOTICE)), ("sources", Json::Arr(resolved.iter().map(|r| r.to_json()).collect()))])));
                match case.trust {
                    TrustAct::Trust => { trust_store.trust(record); stages.push(st("trust", "given", Json::Null)); }
                    TrustAct::Cancel => {
                        stages.push(st("trust", "refused", Json::str("notTrusted")));
                        counts[3] = Some(trust_prompts);
                        let mut o = no_run(stages, counts, probe, clip, env, "noRun");
                        o.tool = Some((Some(0), 0));
                        return o;
                    }
                }
            }
        }
    }

    // 4. Empty-executor handshake, then the single start commit (C3.4), then release.
    // F-10: the host checks the package SDK before anything starts (J backstops it at start).
    if let Err(c) = cs_contract::package::check_sdk(&pkg) {
        stages.push(st("prepare", "refused", Json::str(c.as_str())));
        let mut o = no_run(stages, counts, probe, clip, env, c.as_str());
        o.error = Some(WireError::new(c, Phase::Prepare));
        return o;
    }
    if let Err(e) = env.handshake() {
        // Q2: failed handshake, zero commits, never started. The host still tells J the end.
        stages.push(st("handshake", "refused", e.to_json()));
        env.finish(Some(e), "none");
        let (frames, late, clean) = env.take_frames();
        let tape = env.take_tape();
        return Outcome { stages, counts, probe, end: e.code.as_str().into(), error: Some(e), delivery: "none", note: None, panel: None, items: Vec::new(), asks: 0, replies: 0, files: None, saved: Vec::new(), clipboard: clip, frames, tape, late_bytes_discarded: late, clean_eof: clean, effects: Vec::new(), received: [0, 0], tool: None };
    }
    stages.push(st("handshake", "done", Json::Null));
    if case.during == During::CardEdited { env.edit_card(); }
    if real {
        let mode = match inp.retention {
            Retention::Save => Mode::Save,
            Retention::Existing => { let (id, rev) = inp.binding.card.unwrap(); Mode::Existing { record: id as i64, revision: rev as i64 } }
            Retention::Temporary => Mode::Temporary,
        };
        let original = match (&inp.payload, &case.image) {
            (InputPayload::Image { mime, .. }, Some(bytes)) => Original { kind: "image".into(), format: mime.clone(), bytes: bytes.clone() },
            // One external selection of several files is one input: kept as one record of
            // the ordered occurrences (name, type, size, digest), never their content here.
            (InputPayload::Files(fs), _) => Original { kind: "files".into(), format: "application/vnd.vpaste.files+json".into(), bytes: json::encode_jcs(&Json::Arr(fs.iter().map(|f| Json::obj(vec![
                ("mime", Json::str(&f.mime)), ("name", Json::str(&f.name)), ("sha256", Json::str(&f.digest)), ("size", Json::Int(f.size as i64))])).collect())).into_bytes() },
            (p, _) => Original::text(text_of(p)),
        };
        env.journal(JEvent::Script(pkg.id().into()));
        match env.commit(&original, &mode) {
            Ok(s) => {
                if matches!(s, Started::NewRecord(_)) { counts[2] = Some(1); }
                stages.push(st("commit", "done", why(&s)));
            }
            Err(e) => {
                stages.push(st("commit", "refused", why(&e)));
                let code = e.code().unwrap_or(Code::StoreFailed);
                if code == Code::CommitUnknown { counts[1] = None; counts[2] = None; }
                let end = Some(WireError::new(code, Phase::Prepare));
                env.finish(end, "none");
                let (frames, late, clean) = env.take_frames();
                let tape = env.take_tape();
                return Outcome { stages, counts, probe, end: code.as_str().into(), error: end, delivery: "none", note: None, panel: None, items: Vec::new(), asks: 0, replies: 0, files: None, saved: Vec::new(), clipboard: clip, frames, tape, late_bytes_discarded: late, clean_eof: clean, effects: Vec::new(), received: [0, 0], tool: None };
            }
        }
    } else {
        stages.push(st("commit", "skipped", Json::str("simulation")));
    }

    let mut run = Run::new(case.run_ms as u64, 0);
    // External action rows the journal follows: (request, kind, anti-duplicate check value).
    let mut jrows: Vec<(String, &'static str, String)> = Vec::new();
    let start_settings_nonempty = settings.as_obj().map(|o| !o.is_empty()).unwrap_or(false);
    let start = Msg::Start { run_id: RUN_ID.into(), mode: case.mode.as_str().into(), platform: case.platform.into(), source: pkg.canonical.clone(),
        package_digest: pkg.digest.clone(), input: input::projection(&inp.payload), settings, max_calls: 8, run_ms: case.run_ms };
    env.start(start, &body_of(&pkg.canonical), ops_for(pkg.permissions()));
    counts[1] = Some(1);
    stages.push(st("start", "done", Json::obj(vec![("mode", Json::str(case.mode.as_str()))])));

    // 5. While the terminal frame is in flight.
    match &case.during {
        During::UserCopy(t) => { clip.user_copy(t); stages.push(st("during", "done", Json::obj(vec![("userCopy", Json::Int(clip.epoch as i64))]))); }
        During::Cancel => { run.cancel(1); stages.push(st("during", "done", Json::str("cancel"))); }
        During::Revoke => { policy = Policy { revision: POLICY_REV + 1, paused: true, ..policy }; run.revoke(1); stages.push(st("during", "done", Json::str("revoke"))); }
        During::Nothing | During::CardEdited => {}
    }

    // 6. Calls (ui.ask) in order, then the result, K4 and delivery.
    let mut note = None;
    let mut panel = None;
    let mut items = Vec::new();
    let (mut asks, mut replies) = (0u32, 0u32);
    // V3 `prompts` counts the host's own trusted notices (consent, confirmation), not the
    // script's ui.* forms: files-one-card orders with 0 prompts, mail-early asks with 0.
    let mut prompts = 0u32;
    let mut answers = case.answers.iter();
    let mut now = 1u64;
    let image_obj = input::projection(&inp.payload).get("image").cloned();
    let mut confirmed: Option<cs_image::Rect> = None;
    let mut derived: Vec<Json> = Vec::new();
    let mut files: Option<u32> = None;
    let mut saved: Vec<SavedFile> = Vec::new();
    // The run's occurrences for ui.order and document.toPdf (I1): order locked per approval.
    let mut order = match &inp.payload {
        InputPayload::Files(fs) => Some(Order::new(fs.iter().enumerate().map(|(i, f)| Occurrence {
            object: input::projection(&inp.payload).get("files").and_then(Json::as_arr).unwrap()[i].clone(),
            digest: f.digest.clone(),
            pages: case.files.as_ref().and_then(|c| c.get(i)).and_then(|c| c.pages) }).collect())),
        _ => None,
    };
    // Online services (33): the host's authorizer over the synthetic registry, this run's
    // receipt ledger, and the declared service permissions with their credential keys.
    let registry = authz::test_registry();
    let mut auth = Authorizer::new(RunFacts {
        user: "user-1".into(), install: "install-1".into(), source_proof: "local".into(), package_digest: pkg.digest.clone(),
        version: pkg.manifest.get("version").and_then(Json::as_str).unwrap_or("").into(), review_unit: pkg.digest.clone(),
        policy_revision: POLICY_REV, account_revision: 1, origin: inp.origin,
        origin_app: if real && inp.origin == Origin::Selection { "editor-A".into() } else { String::new() },
        retention: inp.retention, original_kind: authz::kind_of(&inp.payload),
    }, &registry, &inp.payload, start_settings_nonempty);
    let mut grants = GrantStore::default();
    let mut receipts = Receipts::default();
    let receipt_mode = if real { ReceiptMode::Real } else { ReceiptMode::Simulated };
    let mut requests = 0u32;
    let mut previews = case.previews.iter();
    let mut tool_calls = 0u32;
    let declared = |op: &str| -> Vec<(String, Vec<String>, String)> {
        pkg.permissions().iter().filter(|p| p.get("op").and_then(Json::as_str) == Some(op)).map(|p| (
            p.get("service").and_then(Json::as_str).unwrap_or("").to_string(),
            p.get("types").and_then(Json::as_arr).map(|a| a.iter().filter_map(Json::as_str).map(String::from).collect()).unwrap_or_default(),
            p.get("credential").and_then(Json::as_str).unwrap_or("").to_string())).collect()
    };
    let credential_of = |op: &str, service: &str| declared(op).into_iter().find(|d| d.0 == service).map(|d| synthetic_ref(&d.2)).unwrap_or_default();
    while !run.ended() {
        now += 1;
        match env.collect() {
            Terminal::Call { seq, op, args } => match op.as_str() {
                "ui.ask" => {
                    // The host's own K3 check: an invalid form is never shown.
                    let form = match k4::ask_form(&args) {
                        Ok(f) => f,
                        Err(ptr) => {
                            stages.push(st("ask", "refused", Json::obj(vec![("pointer", Json::str(ptr)), ("why", Json::str("ARG_INVALID"))])));
                            run.reject_call(seq, Code::ArgInvalid, now);
                            continue;
                        }
                    };
                    run.call_form(seq, now);
                    asks += 1;
                    stages.push(st("ask", "shown", Json::obj(vec![("fields", Json::Int(form.fields.len() as i64)), ("title", Json::str(&form.title))])));
                    // The form stays open until a submission resolves or the user cancels.
                    loop {
                        match answers.next().unwrap_or_else(|| panic!("case {} has no answer for ask {asks}", case.name)) {
                            Answer::Cancel => { run.cancel(now); stages.push(st("ask", "cancelled", Json::Null)); break; }
                            Answer::Submit(user) => match form.submit(user) {
                                Err(r) => stages.push(st("ask", "blocked", why(&r))),
                                Ok(ans) => {
                                    assert!(run.answer_form(seq, now), "the ledger takes the answer");
                                    auth.add(Cat::Answer);
                                    stages.push(st("ask", "answered", ans.clone()));
                                    env.reply(seq, ans);
                                    replies += 1;
                                    break;
                                }
                            },
                        }
                    }
                }
                "ui.crop" => {
                    // Only this run's own image object may be passed.
                    let Some(img) = image_obj.as_ref().filter(|i| encode(i) == encode(&args)) else {
                        stages.push(st("crop", "refused", Json::str("ARG_INVALID")));
                        run.reject_call(seq, Code::ArgInvalid, now);
                        continue;
                    };
                    let (w, h) = (img.get("width").and_then(Json::as_int).unwrap() as u64, img.get("height").and_then(Json::as_int).unwrap() as u64);
                    run.call_form(seq, now);
                    asks += 1;
                    stages.push(st("crop", "shown", Json::obj(vec![("height", Json::Int(h as i64)), ("width", Json::Int(w as i64))])));
                    loop {
                        match answers.next().unwrap_or_else(|| panic!("case {} has no answer for the crop box", case.name)) {
                            Answer::Cancel => { run.cancel(now); stages.push(st("crop", "cancelled", Json::Null)); break; }
                            Answer::Submit(r) => match cs_image::Rect::from_json(r, w, h) {
                                // The box editor cannot confirm an empty or out-of-bounds box.
                                None => stages.push(st("crop", "blocked", r.clone())),
                                Some(rect) => {
                                    assert!(run.answer_form(seq, now), "the ledger takes the box");
                                    confirmed = Some(rect);
                                    stages.push(st("crop", "answered", rect.to_json()));
                                    env.reply(seq, rect.to_json());
                                    replies += 1;
                                    break;
                                }
                            },
                        }
                    }
                }
                "image.transform" => {
                    let req = match image_obj.as_ref().ok_or(Code::ArgInvalid).and_then(|i| cs_image::parse_request(&args, i, confirmed)) {
                        Ok(r) => r,
                        Err(c) => { stages.push(st("transform", "refused", Json::str(c.as_str()))); run.reject_call(seq, c, now); continue; }
                    };
                    assert!(run.call_local(seq, now));
                    let mut accepted = None;
                    loop {
                        match env.transform(&req, accepted) {
                            Ok(file) => {
                                assert!(run.local_done(seq, now));
                                stages.push(st("transform", "done", file.clone()));
                                derived.push(file.clone());
                                env.reply(seq, file);
                                replies += 1;
                                break;
                            }
                            Err(Refusal::Code(c)) => { stages.push(st("transform", "refused", Json::str(c.as_str()))); run.fail(c, now); break; }
                            Err(Refusal::NeedsConsent(l)) => {
                                assert!(accepted.is_none(), "consent is asked once");
                                run.consent_wait(seq, now);
                                asks += 1;
                                prompts += 1;
                                stages.push(st("consent", "shown", loss_json(&l)));
                                match answers.next().unwrap_or_else(|| panic!("case {} has no answer for the loss notice", case.name)) {
                                    Answer::Cancel => { run.cancel(now); stages.push(st("consent", "declined", Json::Null)); break; }
                                    Answer::Submit(_) => { assert!(run.consent_given(seq, now)); stages.push(st("consent", "accepted", Json::Null)); accepted = Some(l); }
                                }
                            }
                        }
                    }
                }
                "ui.order" => {
                    let Some(ord) = order.as_mut().filter(|o| o.ask(&args).is_ok()) else {
                        stages.push(st("order", "refused", Json::str("ARG_INVALID")));
                        run.reject_call(seq, Code::ArgInvalid, now);
                        continue;
                    };
                    run.call_form(seq, now);
                    asks += 1;
                    stages.push(st("order", "shown", Json::obj(vec![("files", Json::Int(ord.occurrences().len() as i64))])));
                    loop {
                        match answers.next().unwrap_or_else(|| panic!("case {} has no answer for the order", case.name)) {
                            Answer::Cancel => { run.cancel(now); stages.push(st("order", "cancelled", Json::Null)); break; }
                            Answer::Submit(refs) => match ord.answer(refs) {
                                Err(d) => stages.push(st("order", "blocked", why(d))),
                                Ok(reply) => {
                                    assert!(run.answer_form(seq, now), "the ledger takes the order");
                                    stages.push(st("order", "answered", refs.clone()));
                                    env.reply(seq, reply);
                                    replies += 1;
                                    break;
                                }
                            },
                        }
                    }
                }
                "document.toPdf" => {
                    let Some(ord) = order.as_ref() else {
                        stages.push(st("pdf", "refused", Json::str("ARG_INVALID")));
                        run.reject_call(seq, Code::ArgInvalid, now);
                        continue;
                    };
                    let seq_ix = match ord.check_submit(&args) {
                        Ok(v) => v,
                        Err(d) => {
                            stages.push(st("pdf", "refused", Json::obj(vec![("deny", why(d)), ("why", Json::str("ARG_INVALID"))])));
                            run.reject_call(seq, Code::ArgInvalid, now);
                            continue;
                        }
                    };
                    // The converter the host would pick for this mode (cs_document::pick). With no
                    // approved real converter a real run is refused, even if a simulator exists.
                    let Ok(conv_id) = with_converter(case.converter, case.mode == RunMode::Simulation, Vec::new(), |c, _| Ok(c.id())) else {
                        stages.push(st("pdf", "refused", Json::str("CAPABILITY_MISSING")));
                        run.reject_call(seq, Code::CapabilityMissing, now);
                        continue;
                    };
                    assert!(run.call_local(seq, now));
                    let refs: Vec<Json> = seq_ix.iter().map(|&i| Json::str(source_ref(i))).collect();
                    stages.push(st("pdf", "accepted", Json::obj(vec![("formatSupport", Json::Bool(false)), ("order", Json::Arr(refs)), ("converter", Json::str(conv_id))])));
                    if let Some(Replace { at: ReplaceAt::BeforePdf, index }) = case.replace { env.replace_source(index); }
                    // Recheck every source against the digest locked at read, before converting.
                    if env.sources_changed() {
                        stages.push(st("pdf", "refused", Json::str("INPUT_CHANGED")));
                        run.fail(Code::InputChanged, now);
                        continue;
                    }
                    let plan = match cs_document::plan(ord, &seq_ix, &cs_document::Limits::default()) {
                        Ok(p) => { stages.push(st("pages", "planned", p.to_json(ord))); Some(p) }
                        Err(PlanGap::TooMany) => { stages.push(st("pages", "refused", Json::str("LIMIT_EXCEEDED"))); run.fail(Code::LimitExceeded, now); continue; }
                        Err(PlanGap::Empty(_)) => { stages.push(st("pages", "refused", Json::str("CONVERSION_FAILED"))); run.fail(Code::ConversionFailed, now); continue; }
                        Err(PlanGap::Unknown(ix)) => {
                            // Unknown page counts are told first; the user may stop here.
                            run.consent_wait(seq, now);
                            asks += 1;
                            prompts += 1;
                            stages.push(st("pages", "unknown", Json::Arr(ix.iter().map(|&i| Json::str(source_ref(i))).collect())));
                            match answers.next().unwrap_or_else(|| panic!("case {} has no answer for the page notice", case.name)) {
                                Answer::Cancel => { run.cancel(now); stages.push(st("pages", "declined", Json::Null)); continue; }
                                Answer::Submit(_) => { assert!(run.consent_given(seq, now)); stages.push(st("pages", "accepted", Json::Null)); None }
                            }
                        }
                    };
                    match env.to_pdf(ord, &seq_ix, plan.as_ref()) {
                        Ok((file, preview)) => {
                            assert!(run.local_done(seq, now));
                            stages.push(st("pdf", "verified", Json::obj(vec![("file", file.clone()), ("preview", preview)])));
                            derived.push(file.clone());
                            env.reply(seq, file);
                            replies += 1;
                        }
                        Err(c) => { stages.push(st("pdf", "refused", Json::str(c.as_str()))); run.fail(c, now); }
                    }
                }
                "process.translate" => {
                    let services: Vec<String> = declared("process.translate").into_iter().map(|d| d.0).collect();
                    let req = match cs_services::parse_translate(&args, &services) {
                        Ok(r) => r,
                        Err(c) => { stages.push(st("translate", "refused", Json::str(c.as_str()))); run.reject_call(seq, c, now); continue; }
                    };
                    if case.translate.is_none() {
                        stages.push(st("translate", "refused", Json::str("CAPABILITY_MISSING")));
                        run.reject_call(seq, Code::CapabilityMissing, now);
                        continue;
                    }
                    match auth.need("process.translate", &req.service, &grants) {
                        Need::Reject(c) => { stages.push(st("translate", "refused", Json::str(c.as_str()))); run.reject_call(seq, c, now); continue; }
                        Need::Preview => unreachable!("online processing has no preview"),
                        Need::Reuse => {}
                        Need::Ask { rememberable } => {
                            // The host's own grant page: only this time / remember / deny.
                            assert!(run.call_local(seq, now));
                            run.consent_wait(seq, now);
                            asks += 1;
                            stages.push(st("grant", "shown", Json::obj(vec![("op", Json::str("process.translate")), ("service", Json::str(&req.service))])));
                            let a = match answers.next().unwrap_or_else(|| panic!("case {} has no answer for the grant", case.name)) {
                                Answer::Submit(j) if j.as_str() == Some("once") => authz::Answer::Once,
                                Answer::Submit(j) if j.as_str() == Some("remember") => authz::Answer::Remember,
                                _ => authz::Answer::Deny,
                            };
                            if auth.ask("process.translate", &req.service, &mut grants, a).is_err() {
                                stages.push(st("grant", "denied", Json::Null));
                                run.fail(Code::PermissionDenied, now);
                                continue;
                            }
                            assert!(run.consent_given(seq, now));
                            stages.push(st("grant", "given", Json::str(if a == authz::Answer::Remember && rememberable { "remember" } else { "once" })));
                        }
                    }
                    requests += 1;
                    let q = format!("q{requests}");
                    if !run.call_service(seq, &q, now) { continue; }
                    jrows.push((q.clone(), "process.translate", req.digest().to_string()));
                    if !real {
                        // The isolated simulator: nothing is handed over, nothing is counted.
                        match case.translate.unwrap() {
                            Behavior::Answer => {
                                assert!(run.simulated_accept(&q, now));
                                let text = FakeTranslate::answer_for(&req);
                                stages.push(st("service", "simulated", Json::obj(vec![("request", Json::str(&q)), ("sha256", Json::str(req.digest()))])));
                                auth.add(Cat::ServiceResult(req.service.clone()));
                                env.reply(seq, Json::str(text));
                                replies += 1;
                            }
                            Behavior::Refuse => {
                                stages.push(st("service", "simulated", Json::obj(vec![("refused", Json::Bool(true)), ("request", Json::str(&q))])));
                                run.simulated_refuse(&q, now, true);
                                env.service_failed(seq);
                            }
                            Behavior::Silent => { stages.push(st("service", "simulated", Json::obj(vec![("silent", Json::Bool(true)), ("request", Json::str(&q))]))); run.reach_deadline(); }
                        }
                        continue;
                    }
                    assert!(run.delegate(&q, now, Handover::Taken));
                    jsync(env, &run, &jrows); // pending, durably, before the handover
                    match env.translate(&req, &credential_of("process.translate", &req.service)) {
                        ServiceOutcome::Done(text) => {
                            run.accepted(&q, now);
                            stages.push(st("service", "accepted", Json::obj(vec![("request", Json::str(&q)), ("sha256", Json::str(req.digest()))])));
                            auth.add(Cat::ServiceResult(req.service.clone()));
                            env.reply(seq, Json::str(text));
                            replies += 1;
                        }
                        ServiceOutcome::Refused => {
                            // Clearly refused: the only error a script may catch (SERVICE_FAILED).
                            run.service_refused(&q, now, true);
                            stages.push(st("service", "refused", Json::obj(vec![("request", Json::str(&q))])));
                            env.service_failed(seq);
                        }
                        ServiceOutcome::NoAnswer => {
                            run.service_lost(&q, now);
                            stages.push(st("service", "lost", Json::obj(vec![("request", Json::str(&q))])));
                        }
                    }
                }
                "mail.send" => {
                    let decl: Vec<(String, Vec<String>)> = declared("mail.send").into_iter().map(|d| (d.0, d.1)).collect();
                    let mut allowed: Vec<Json> = input::projection(&inp.payload).get("files").and_then(Json::as_arr).map(|a| a.to_vec()).unwrap_or_default();
                    allowed.extend(derived.iter().cloned());
                    let mut mail = match cs_services::parse_mail(&args, &decl, &allowed) {
                        Ok(m) => m,
                        Err(c) => { stages.push(st("send", "refused", Json::str(c.as_str()))); run.reject_call(seq, c, now); continue; }
                    };
                    if case.mail.is_none() {
                        stages.push(st("send", "refused", Json::str("CAPABILITY_MISSING")));
                        run.reject_call(seq, Code::CapabilityMissing, now);
                        continue;
                    }
                    match auth.need("mail.send", &mail.service, &grants) {
                        Need::Preview => {}
                        Need::Reject(c) => { stages.push(st("send", "refused", Json::str(c.as_str()))); run.reject_call(seq, c, now); continue; }
                        n => unreachable!("a send is always previewed: {n:?}"),
                    }
                    let account = credential_of("mail.send", &mail.service);
                    requests += 1;
                    let mut q = format!("q{requests}");
                    let mut preview = cs_services::Preview { request: q.clone(), mail: mail.clone(), account: account.clone() };
                    run.call_send(seq, &q, now, true);
                    jrows.push((q.clone(), "mail.send", mail.digest().to_string()));
                    jsync(env, &run, &jrows);
                    stages.push(st("preview", "shown", preview.to_json()));
                    let mut stale: Option<String> = None;
                    // The preview stays until confirmed, cancelled, refused or expired.
                    while !run.ended() {
                        now += 1;
                        let act = previews.next().unwrap_or_else(|| panic!("case {} has no action for preview {q}", case.name));
                        match act {
                            PreviewAct::Cancel => { run.cancel_preview(&q, now); stages.push(st("preview", "cancelled", Json::str(&q))); }
                            PreviewAct::Deny => { run.deny_preview(&q, now); stages.push(st("preview", "denied", Json::str(&q))); }
                            PreviewAct::Expire => { run.reach_deadline(); stages.push(st("preview", "expired", Json::str(&q))); }
                            PreviewAct::StaleConfirm => {
                                let old = stale.clone().expect("a replaced preview");
                                assert!(!run.confirm(&old, now), "a replaced preview cannot be confirmed");
                                stages.push(st("preview", "stale", Json::str(&old)));
                            }
                            PreviewAct::Edit(patch) => {
                                requests += 1;
                                let nq = format!("q{requests}");
                                match preview.edited(patch, &nq) {
                                    Err(c) => { requests -= 1; stages.push(st("preview", "blocked", Json::str(c.as_str()))); }
                                    Ok(p) => {
                                        run.edit(&q, &nq, now);
                                        jrows.push((nq.clone(), "mail.send", p.mail.digest().to_string()));
                                        jsync(env, &run, &jrows);
                                        stale = Some(q.clone());
                                        q = nq;
                                        preview = p;
                                        mail = preview.mail.clone();
                                        stages.push(st("preview", "edited", preview.to_json()));
                                    }
                                }
                            }
                            PreviewAct::Confirm | PreviewAct::DoubleConfirm => {
                                assert!(run.confirm(&q, now));
                                stages.push(st("preview", "confirmed", Json::str(&q)));
                                if *act == PreviewAct::DoubleConfirm {
                                    // A second click finds no open preview and no prepared row.
                                    assert!(!run.confirm(&q, now));
                                    stages.push(st("preview", "ignored", Json::str(&q)));
                                }
                                let ok = if !real {
                                    if case.mail == Some(Behavior::Refuse) { run.simulated_refuse(&q, now, false); false } else { assert!(run.simulated_accept(&q, now)); true }
                                } else {
                                    assert!(run.delegate(&q, now, Handover::Taken));
                                    if *act == PreviewAct::DoubleConfirm { assert!(!run.delegate(&q, now, Handover::Taken), "one handover per confirmation"); }
                                    jsync(env, &run, &jrows); // pending, durably, before the handover
                                    match env.mail(&mail, &account) {
                                        ServiceOutcome::Done(()) => { run.accepted(&q, now); true }
                                        ServiceOutcome::Refused => { run.service_refused(&q, now, false); false }
                                        ServiceOutcome::NoAnswer => { run.service_lost(&q, now); stages.push(st("send", "lost", Json::str(&q))); continue; }
                                    }
                                };
                                if !ok {
                                    // Clearly rejected: never retried, and not catchable by the script.
                                    if !run.ended() { run.fail(Code::SendRejected, now); }
                                    stages.push(st("send", if real { "rejected" } else { "simulated" }, Json::obj(vec![("rejected", Json::Bool(true)), ("request", Json::str(&q))])));
                                    continue;
                                }
                                let reference = env.issue_ref();
                                let value = receipts.issue(Receipt { reference, run: RUN_ID.into(), request: q.clone(), mode: receipt_mode, payload: mail.digest() });
                                stages.push(st("send", if real { "accepted" } else { "simulated" }, Json::obj(vec![("receipt", value.clone()), ("request", Json::str(&q))])));
                                env.reply(seq, value);
                                replies += 1;
                                break;
                            }
                        }
                    }
                }
                "local.exec" => {
                    let req = match cs_tool::parse_exec(&args, &exec_keys) {
                        Ok(r) => r,
                        Err(c) => { stages.push(st("tool", "refused", Json::str(c.as_str()))); run.reject_call(seq, c, now); continue; }
                    };
                    if !real || case.tool.is_none() {
                        // There is no tool simulator: a simulation never stands in for a
                        // tool, and never reports one as successful by default.
                        stages.push(st("tool", "refused", Json::obj(vec![("mode", Json::str(case.mode.as_str())), ("why", Json::str("CAPABILITY_MISSING"))])));
                        run.reject_call(seq, Code::CapabilityMissing, now);
                        continue;
                    }
                    // Recheck right before the start: binding, minimum version, trusted record.
                    let current: Vec<Binding> = case.bindings.iter().map(|b| match &case.swap_binding {
                        Some(n) if n.key == b.key && n.platform == b.platform => n.clone(),
                        _ => b.clone(),
                    }).collect();
                    let source = match cs_tool::resolve(&pkg.manifest, case.platform, &current) {
                        Err(g) => {
                            stages.push(st("tool", "refused", Json::obj(vec![("key", Json::str(&g.key)), ("why", Json::str(g.why))])));
                            run.reject_call(seq, g.code(), now);
                            continue;
                        }
                        Ok(r) => {
                            let record = TrustRecord::new(&install, "local", &pkg.manifest, &pkg.digest, case.platform, &r);
                            if let TrustState::Changed(f) = trust_store.check(&record) {
                                stages.push(st("tool", "refused", Json::obj(vec![("changed", Json::Arr(f.iter().map(|x| Json::str(*x)).collect())), ("why", Json::str("PERMISSION_DENIED"))])));
                                run.reject_call(seq, Code::PermissionDenied, now);
                                continue;
                            }
                            r.into_iter().find(|s| s.key() == req.key).expect("declared key resolved")
                        }
                    };
                    tool_calls += 1;
                    let t = format!("t{tool_calls}");
                    if !run.call_tool(seq, &t, now) { continue; }
                    jrows.push((t.clone(), "local.exec", req.digest().to_string()));
                    // The tool's start is a handover: its intent is pending in the journal before
                    // the tool is launched; a definite "not started" moves it to notSubmitted.
                    env.journal(JEvent::Action { request: t.clone(), kind: "local.exec", check: req.digest().to_string(), state: Eff::Pending });
                    let script = env.tool(&req, source.fingerprint());
                    match cs_tool::settle(&script) {
                        Settle::NotStarted => {
                            run.start_tool(&t, now, Handover::NotTaken);
                            stages.push(st("tool", "notStarted", Json::obj(vec![("request", Json::str(&t))])));
                        }
                        settled => {
                            assert!(run.start_tool(&t, now, Handover::Taken));
                            stages.push(st("tool", "started", Json::obj(vec![("fingerprint", Json::str(source.fingerprint())), ("request", Json::str(&t)), ("sha256", Json::str(req.digest()))])));
                            match settled {
                                Settle::Reply { value, zero } => {
                                    run.tool_exited(&t, zero, now);
                                    stages.push(st("tool", "exited", Json::obj(vec![("exitCode", value.get("exitCode").cloned().unwrap()), ("request", Json::str(&t))])));
                                    auth.add(Cat::ToolOutput);
                                    env.reply(seq, value);
                                    replies += 1;
                                }
                                Settle::Fail { code, exit_zero } => {
                                    run.tool_broken(&t, code, exit_zero, now);
                                    stages.push(st("tool", "failed", Json::obj(vec![("code", Json::str(code.as_str())), ("request", Json::str(&t))])));
                                }
                                Settle::Lost => { run.service_lost(&t, now); stages.push(st("tool", "lost", Json::obj(vec![("request", Json::str(&t))]))); }
                                Settle::Silent => { run.reach_deadline(); stages.push(st("tool", "silent", Json::obj(vec![("request", Json::str(&t))]))); }
                                Settle::NotStarted => unreachable!(),
                            }
                        }
                    }
                }
                _ => {
                    stages.push(st("call", "refused", Json::obj(vec![("op", Json::str(&op)), ("why", Json::str("CAPABILITY_MISSING"))])));
                    run.reject_call(seq, Code::CapabilityMissing, now);
                }
            },
            Terminal::Silent => { run.reach_deadline(); stages.push(st("result", "refused", Json::str("silent"))); }
            Terminal::Fail(e) => { stages.push(st("result", "refused", e.to_json())); run_fail(&mut run, e); }
            Terminal::Locked(c) => { stages.push(st("result", "refused", Json::str(c.as_str()))); run_fail(&mut run, WireError::new(c, Phase::Run)); }
            Terminal::Result(v) if out == Output::Panel => match k4::panel(&v) {
                None => { stages.push(st("result", "refused", Json::str("RESULT_INVALID"))); run.result(false, "none", now); }
                Some(rows) => {
                    stages.push(st("result", "done", Json::obj(vec![("items", Json::Int(rows.len() as i64)), ("sha256", Json::str(sha256_hex(encode(&v).as_bytes())))])));
                    if !real {
                        stages.push(st("deliver", "simulated", Json::str("panel")));
                        counts[6] = Some(0);
                        items = rows;
                        run.result(true, "panel", now);
                    } else {
                        // A declared panel never writes; deliver_text still applies revocation first.
                        let plan = Plan { output: out, temporary: inp.retention == Retention::Temporary, origin: inp.origin, clipboard_epoch: case.clipboard_epoch,
                            policy_revision: POLICY_REV, target: None, registered_ms: 2 };
                        let facts = Facts { policy_revision: policy.revision, paused: policy.paused, user_acted: false, events_missed: false, now_ms: 2 };
                        let d = output::deliver_text(&plan, "", 1, &facts, &mut clip, None);
                        stages.push(st("deliver", "done", why(&d)));
                        counts[6] = d.automatic_writes();
                        match d {
                            Delivered::Revoked => run.revoke(now),
                            _ => { items = rows; run.result(true, "panel", now); }
                        }
                    }
                }
            },
            Terminal::Result(v) if out == Output::MailReceipt => {
                // K4: only the last receipt this run accepted, in this mode.
                if receipts.check_result(&v, RUN_ID, receipt_mode) {
                    stages.push(st("result", "done", Json::obj(vec![("receipt", v.get("receipt").cloned().unwrap())])));
                    stages.push(st("deliver", if real { "done" } else { "simulated" }, Json::str("receipt")));
                    counts[6] = Some(0);
                    run.result(true, "receipt", now);
                } else {
                    stages.push(st("result", "refused", Json::str("RESULT_INVALID")));
                    run.result(false, "none", now);
                }
            }
            Terminal::Result(v) if out == Output::SaveFile => match k4::file(&v, &derived) {
                None => { stages.push(st("result", "refused", Json::str("RESULT_INVALID"))); run.result(false, "none", now); }
                Some((file, name)) => {
                    stages.push(st("result", "done", Json::obj(vec![("file", file.clone()), ("suggestedName", Json::str(&name))])));
                    if !real {
                        // Simulation: the derived file is shown, never written anywhere.
                        stages.push(st("deliver", "simulated", Json::str("panel")));
                        counts[6] = Some(0);
                        files = Some(0);
                        run.result(true, "panel", now);
                    } else if policy.revision != POLICY_REV || (policy.paused && inp.retention != Retention::Temporary) {
                        stages.push(st("deliver", "done", Json::str("Revoked")));
                        run.revoke(now);
                    } else {
                        // C5: the system dialog, then handover to the save proxy, which never overwrites.
                        let mut save = Save::register(now, case.run_ms as u64);
                        match case.save {
                            SaveChoice::Cancel => save.cancel_dialog(now),
                            SaveChoice::Save => {
                                if order.is_some() {
                                    if let Some(Replace { at: ReplaceAt::InSaveDialog, index }) = case.replace { env.replace_source(index); }
                                }
                                save.choose(now);
                                // The host rechecks the original occurrences before handing over.
                                if order.is_some() && env.sources_changed() { save.input_replaced(now); }
                                save.handover(now, Handover::Taken);
                                if save.handoffs == Some(1) {
                                    saved.push(env.save_file(&file, &name));
                                    save.written(now);
                                }
                            }
                        }
                        files = save.files;
                        counts[6] = Some(0);
                        stages.push(st("deliver", "done", Json::obj(vec![("delivery", Json::str(save.delivery)), ("end", Json::str(save.end_str())), ("files", files.map(|n| Json::Int(n as i64)).unwrap_or(Json::Null))])));
                        run.conclude(save.end.clone().expect("the save decided"), save.delivery, now);
                    }
                }
            },
            Terminal::Result(v) => match k4::text(&v) {
                None => { stages.push(st("result", "refused", Json::str("RESULT_INVALID"))); run.result(false, "none", now); }
                Some(text) => {
                    stages.push(st("result", "done", Json::obj(vec![("sha256", Json::str(sha256_hex(text.as_bytes())))])));
                    if !real {
                        // Simulation: show the result, never write anything real.
                        stages.push(st("deliver", "simulated", Json::str("panel")));
                        panel = Some(text);
                        counts[6] = Some(0);
                        run.result(true, "panel", now);
                    } else {
                        let plan = Plan { output: out, temporary: inp.retention == Retention::Temporary, origin: inp.origin, clipboard_epoch: case.clipboard_epoch,
                            policy_revision: POLICY_REV, target: None, registered_ms: 2 };
                        let facts = Facts { policy_revision: policy.revision, paused: policy.paused, user_acted: false, events_missed: false, now_ms: 2 };
                        let d = output::deliver_text(&plan, &text, 1, &facts, &mut clip, None);
                        stages.push(st("deliver", "done", why(&d)));
                        counts[6] = d.automatic_writes();
                        match &d {
                            Delivered::Revoked => run.revoke(now),
                            Delivered::Panel { note: n, .. } => { note = *n; panel = Some(text); run.result(true, "panel", now); }
                            Delivered::Unknown => { panel = Some(text); run.result(true, "panel", now); }
                            _ => run.result(true, d.delivery(), now),
                        }
                    }
                }
            },
        }
    }
    counts[3] = Some(prompts + run.prompts + auth.prompts + trust_prompts);
    counts[4] = run.delegations;
    let effects: Vec<String> = run.effects().iter().map(|e| { let s = format!("{e:?}"); s[..1].to_lowercase() + &s[1..] }).collect();
    let declares_service = pkg.permissions().iter().any(|p| matches!(p.get("op").and_then(Json::as_str), Some("process.translate" | "mail.send")));
    let received = if declares_service { env.received() } else { [0, 0] };
    let tool = declares_tool.then(|| (run.tool_starts, env.tool_received()));
    let error = match &run.end { Some(Err(e)) => Some(*e), _ => None };
    jsync(env, &run, &jrows);
    env.finish(error, run.delivery);
    stages.push(st("finish", "done", Json::obj(vec![("delivery", Json::str(run.delivery)), ("end", Json::str(run.end_str()))])));
    clip.poll();
    let (frames, late, clean) = env.take_frames();
    let tape = env.take_tape();
    Outcome { stages, counts, probe, end: run.end_str(), error, delivery: run.delivery, note, panel, items, asks, replies, files, saved, clipboard: clip, frames, tape, late_bytes_discarded: late, clean_eof: clean, effects, received, tool }
}

/// Writes each followed action's ledger state to the journal (forward only; Live ignores
/// repeats and backward moves).
fn jsync(env: &mut dyn Env, run: &Run, rows: &[(String, &'static str, String)]) {
    for (r, k, c) in rows {
        if let Some(a) = run.actions.iter().find(|a| a.request == *r) {
            env.journal(JEvent::Action { request: r.clone(), kind: k, check: c.clone(), state: a.state });
        }
    }
}

/// An executor-reported failure ends the run with that code (phase as reported).
fn run_fail(run: &mut Run, e: WireError) {
    match e.code {
        Code::Cancelled => run.cancel(2),
        Code::Revoked => run.revoke(2),
        Code::Timeout => { run.reach_deadline(); }
        // Anything else ends the run in the phase J reported it in: an uncaught SERVICE_FAILED
        // or J's own ARG_INVALID / LIMIT_EXCEEDED stay in `call` (review F-01). The session has
        // already checked the pair against Q4 (`executor_may_report`).
        c => run.fail_in(c, e.phase, 2),
    }
}

/// Step-by-step alignment of a real and a simulated run of the same case: identical stage
/// list, and every stage identical except those a simulation must skip or simulate.
pub fn align(real: &Outcome, sim: &Outcome) -> Result<(), String> {
    // The real run's input stage stands for the simulation's three skipped adapter stages.
    // A real run converts with an approved converter, a simulation with the simulated one
    // (F-03). The converter id on the pdf stage and the derived File's mime and name (wherever
    // that File appears) are the one permitted difference; its ref and size must still match.
    fn converter_neutral(s: &Stage) -> Stage {
        let mut s = s.clone();
        if let Json::Obj(m) = &mut s.detail {
            if s.stage == "pdf" { m.retain(|(k, _)| k != "converter"); }
            for (k, v) in m.iter_mut() {
                if let (true, Json::Obj(f)) = (k == "file", v) { f.retain(|(fk, _)| fk != "mime" && fk != "name"); }
            }
        }
        s
    }
    let keep = |o: &Outcome| o.stages.iter().filter(|s| !["input", "probe", "read", "publish"].contains(&s.stage)).map(converter_neutral).collect::<Vec<_>>();
    let (r, s) = (keep(real), keep(sim));
    let names = |v: &[Stage]| v.iter().map(|x| x.stage).collect::<Vec<_>>();
    if names(&r) != names(&s) { return Err(format!("stage lists differ: {:?} vs {:?}", names(&r), names(&s))); }
    for (rs, ss) in r.iter().zip(&s) {
        match (rs.stage, ss.status) {
            ("commit", "skipped") | ("deliver", "simulated") | ("service", "simulated") | ("send", "simulated") => {}
            ("start", _) => {}
            ("finish", _) if ss.status == rs.status => {}
            _ if rs == ss => {}
            _ => return Err(format!("stage {} differs: {:?} vs {:?}", rs.stage, rs, ss)),
        }
    }
    let real_effects = sim.counts[2].unwrap_or(1) + sim.counts[6].unwrap_or(1) + sim.probe.iter().sum::<u32>();
    if real_effects != 0 || sim.received != [0, 0] || sim.counts[4] != Some(0) { return Err("simulation touched something real".into()); }
    Ok(())
}

pub fn encode(j: &Json) -> String { json::encode_jcs(j) }

// ---------------------------------------------------------------- both engines

/// Runs `case` on QuickJS (the first-release engine) in a fresh directory under the system
/// temp dir, checks that its tape replays to the same summary, and with $CS_EVIDENCE_DIR set
/// writes `<prefix>-<case>-quickjs.json`. Built with the `v8` feature (the explicit comparison
/// backend), it also runs V8: frames must then match byte for byte, summaries must match, both
/// tapes must replay, and `<prefix>-<case>-v8.json` is written too.
pub fn on_engines(package_text: &str, case: &Case, prefix: &str) -> Outcome {
    use cs_engine::{quickjs::QuickJs, Limits};
    let fresh = |tag: &str| {
        let d = std::env::temp_dir().join(format!("cs-harness-{}-{prefix}-{}-{tag}", std::process::id(), case.name));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let dq = fresh("q");
    let q = run_case(&mut Live::new(QuickJs::new(Limits::default()), &dq, case), package_text, case);
    #[allow(unused_mut)]
    let mut runs: Vec<(&str, &Outcome)> = vec![("quickjs", &q)];
    #[cfg(feature = "v8")]
    let dv = fresh("v");
    #[cfg(feature = "v8")]
    let v = run_case(&mut Live::new(cs_engine::v8engine::V8::new(Limits::default()), &dv, case), package_text, case);
    #[cfg(feature = "v8")]
    {
        let fq: Vec<_> = q.frames.iter().map(|f| &f.sha256).collect();
        let fv: Vec<_> = v.frames.iter().map(|f| &f.sha256).collect();
        assert_eq!(fq, fv, "{}: frames differ between engines", case.name);
        assert_eq!(encode(&q.summary()), encode(&v.summary()), "{}: traces differ between engines", case.name);
        runs.push(("v8", &v));
    }
    for (e, o) in runs {
        let mut r = Replay::new(o.tape.clone());
        let again = run_case(&mut r, package_text, case);
        assert!(r.exhausted(), "{} {e}: tape not fully used", case.name);
        assert_eq!(encode(&again.summary()), encode(&o.summary()), "{} {e}: replay differs", case.name);
        if let Some(dir) = std::env::var_os("CS_EVIDENCE_DIR") {
            let j = Json::obj(vec![
                ("case", Json::str(&case.name)), ("engine", Json::str(e)),
                ("frames", Json::Arr(o.frames.iter().map(|f| Json::obj(vec![("body", Json::str(&f.body)), ("from", Json::str(f.from.to_string())), ("sha256", Json::str(&f.sha256))])).collect())),
                ("summary", o.summary()), ("tape", Json::Arr(o.tape.clone())),
            ]);
            std::fs::write(Path::new(&dir).join(format!("{prefix}-{}-{e}.json", case.name)), encode(&j) + "\n").unwrap();
        }
    }
    let _ = std::fs::remove_dir_all(&dq);
    #[cfg(feature = "v8")]
    let _ = std::fs::remove_dir_all(&dv);
    q
}

/// Kept for existing callers: the same as [`on_engines`].
pub fn on_both_engines(package_text: &str, case: &Case, prefix: &str) -> Outcome { on_engines(package_text, case, prefix) }
