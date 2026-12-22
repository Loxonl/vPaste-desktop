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
pub mod ids;
pub mod boundary;
pub mod phases;
pub mod compare;
pub mod samples;
pub mod wire11;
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
pub enum During {
    Nothing, UserCopy(String), Cancel, Revoke, CardEdited,
    #[cfg(feature = "windows-content-debug")]
    ReviewCopy,
}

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
    /// P24-04: arbitrated while the grant page or the send preview is open, before the user answers.
    pub confirm_event: Option<WaitEvent>,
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
    /// P4 F-12: what happens around the start commit (deadline, lock release, events
    /// arbitrated while the start waits outside the arbiter).
    pub start: StartScript,
    /// P8-04: names already in the chosen folder before the run (each holds other bytes).
    pub existing: Vec<String>,
    /// P8-04: after the run, the user closes the result window (the pickup lease ends).
    pub close_result: bool,
    /// P23-06: the document a replaceText run was started on (synthetic), and what happens
    /// to it while the script runs. None: no selection to replace (P17 behaviour).
    pub target: Option<TargetCase>,
}

/// P4 F-12: something the arbiter decides while the start waits for the write lock.
/// P7-03: `VersionRevoked` is a script upgrade or withdrawal of the chosen version (C3.2:
/// the version has its own revision; the run must not switch versions after consent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitEvent { Pause, Revoke, Cancel, InputChanged, VersionRevoked, AccountSwitch, ServiceChanged }
impl WaitEvent {
    /// The code the arbiter ends a run with. P24-04: an account switch (credential binding
    /// revision) or a changed service declaration is a tightening like a revocation.
    pub fn code(self) -> Code {
        match self {
            WaitEvent::Pause | WaitEvent::Revoke | WaitEvent::VersionRevoked | WaitEvent::AccountSwitch | WaitEvent::ServiceChanged => Code::Revoked,
            WaitEvent::Cancel => Code::Cancelled, WaitEvent::InputChanged => Code::InputChanged,
        }
    }
    pub fn name(self) -> &'static str {
        match self { WaitEvent::Pause => "pause", WaitEvent::Revoke => "revoke", WaitEvent::Cancel => "cancel", WaitEvent::InputChanged => "inputChanged",
            WaitEvent::VersionRevoked => "versionRevoked", WaitEvent::AccountSwitch => "accountSwitch", WaitEvent::ServiceChanged => "serviceChanged" }
    }
}

/// P4 F-12: the start step's script. `deadline_ms` is the start's own (earlier) deadline on
/// the host's monotonic start clock; `u64::MAX` means none. P7-01 (G-P4-1): the step also has
/// a wait cap counted from when it is entered (`entered_at_ms` on the same clock; the time
/// before it, such as the user choosing at the source, is not charged); the earlier wins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartScript {
    pub deadline_ms: u64,
    /// When the run reached the start step, on the start clock (0 unless a test says).
    pub entered_at_ms: u64,
    /// The injectable wait cap (lab value [`cs_core::start::START_WAIT_CAP_MS`]).
    pub cap_ms: u64,
    /// The other connection commits (releases the write lock) after this many busy attempts.
    pub release_after_busy: Option<u32>,
    /// This is arbitrated during the wait that follows the n-th busy attempt.
    pub during_wait: Option<(u32, WaitEvent)>,
}
impl Default for StartScript {
    fn default() -> Self { StartScript { deadline_ms: 10_000, entered_at_ms: 0, cap_ms: cs_core::start::START_WAIT_CAP_MS, release_after_busy: None, during_wait: None } }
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
/// The next host request id or reference: from the run's random pool while it lasts; past
/// it (more than ids::POOL draws in one run) another fresh id from the OS; the counter only
/// for runs without a pool (fixture and injected ids).
fn next_seq_id(pool: &SeqPool, n: u32) -> String {
    let mut p = pool.borrow_mut();
    if let Some(x) = p.0.pop() { return x; }
    if p.1 { if let Ok(x) = ids::IdSource::next_id(&mut ids::OsIds::default()) { return x; } }
    repeated_id(n)
}
/// (remaining random ids, whether this run's ids were minted at random).
type SeqPool = Rc<RefCell<(Vec<String>, bool)>>;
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

/// What the user does in the system save dialog. `Pick` lists the names chosen in turn:
/// the dialog opens again after a name that already exists (C5), and `None` cancels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveChoice { Save, Cancel, Pick(Vec<Option<String>>) }

/// P23-06: a synthetic edit target and what the user or the app does to it while the run is
/// in flight. `Reselected` is the user selecting other text (or another document) for a later
/// run: the old result must not land there. The target's text after delivery is recorded as
/// the stage `target`/`after` (sha256 and text, synthetic only).
#[derive(Clone, Debug, PartialEq)]
pub struct TargetCase { pub target: output::Target, pub change: TargetChange }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetChange { None, SwitchedAwayAndBack, Edited, Reselected, OtherDocument, BlindKeysOnly, Unreadable }
impl TargetCase {
    /// A plain text field holding `text`, with `range` (byte offsets, on char boundaries) selected.
    pub fn field(text: &str, range: (usize, usize)) -> Self {
        TargetCase { target: output::Target { process: 11, window: 2, document: 3, control: 4, range, text: text.into(), switch_gen: 1, conditional_edit: true, blind_keys_only: false, readable: true }, change: TargetChange::None }
    }
    fn after_change(&self) -> output::Target {
        let mut t = self.target.clone();
        match self.change {
            TargetChange::None => {}
            TargetChange::SwitchedAwayAndBack => t.switch_gen += 1,
            TargetChange::Edited => t.text.push_str("（用户又输入）"),
            TargetChange::Reselected => { t.range = (0, t.range.0); t.switch_gen += 1; }
            TargetChange::OtherDocument => { t.document += 1; t.text = "另一份文档".into(); t.range = (0, 2); }
            TargetChange::BlindKeysOnly => { t.blind_keys_only = true; t.conditional_edit = false; }
            TargetChange::Unreadable => t.readable = false,
        }
        t
    }
}

/// What a file that was already in the chosen folder holds (P8-04); it must never change.
pub const EXISTING_BYTES: &[u8] = b"already here before the run";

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
            clipboard_epoch: 17, during: During::Nothing, confirm_event: None, run_ms: 10_000, answers: Vec::new(), image: None, save: SaveChoice::Save,
            files: None, converter: ConverterChoice::None, replace: None, bind: Vec::new(), translate: Some(Behavior::Answer), mail: Some(Behavior::Answer), previews: Vec::new(),
            tool: None, bindings: Vec::new(), trust: TrustAct::Cancel, trusted_before: None, swap_binding: None, accept_panel: false, user_wait_ms: 0, start: StartScript::default(), existing: Vec::new(), close_result: false, target: None }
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
    /// Live only (P8-04): the chosen folder after the run, (name, sha256) sorted.
    pub folder: Vec<(String, String)>,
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

/// P17-05: host-issued request labels for the non-JS constrained actions (C5: write-back and
/// save get their own request rows; at most one of each per run).
const WRITEBACK_REQ: &str = "w1";
const SAVE_REQ: &str = "s1";

/// P17-02: what became of a handover's intent write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntentWrite {
    /// Written now and committed.
    Durable,
    /// Already pending from an earlier write of this run (idempotent).
    Exists,
    /// A temporary run or a run without a journal row: memory only, by design.
    NotJournaled,
    /// Definitely not written (refused before commit, row read back not pending).
    Refused,
    /// The commit's outcome could not be read back.
    Unknown,
    /// The row's state does not allow pending (a backward or repeated transition), or a
    /// pending row this process did not write (R03: a restart remnant) is already there.
    Illegal,
    /// R03: this request already went through the gate in this run; its intent is consumed
    /// and is never the basis for a second handover.
    Duplicate,
    /// R03: an ordinary run whose journal is no longer available. Only the memory-only mode
    /// (a temporary run, by design) may hand over without a record.
    NoJournal,
    /// P20-02: the write lock stayed busy until the lab cap (10 s from the first attempt):
    /// nothing written, nothing handed over. Ends as STORE_FAILED (E-P17-1).
    Busy,
    /// P20-02: the run's own earlier deadline arrived while the write waited outside the
    /// arbiter: nothing written, nothing handed over. Ends as TIMEOUT.
    Deadline,
    /// P20-02: an event arbitrated while the write waited won (pause, revoke, cancel, input
    /// change, a policy change): nothing written, nothing handed over.
    Lost(Code),
}
impl IntentWrite {
    pub fn proceeds(self) -> bool { matches!(self, IntentWrite::Durable | IntentWrite::Exists | IntentWrite::NotJournaled) }
    pub fn as_str(self) -> &'static str {
        match self { IntentWrite::Durable => "durable", IntentWrite::Exists => "exists", IntentWrite::NotJournaled => "notJournaled",
            IntentWrite::Refused => "refused", IntentWrite::Unknown => "unknown", IntentWrite::Illegal => "illegal",
            IntentWrite::Busy => "busy", IntentWrite::Deadline => "deadline",
            IntentWrite::Duplicate => "duplicate", IntentWrite::NoJournal => "noJournal",
            IntentWrite::Lost(Code::Cancelled) => "lostCancelled", IntentWrite::Lost(Code::InputChanged) => "lostInputChanged", IntentWrite::Lost(_) => "lostRevoked" }
    }
    fn parse(s: &str) -> Self {
        match s { "durable" => IntentWrite::Durable, "exists" => IntentWrite::Exists, "notJournaled" => IntentWrite::NotJournaled,
            "refused" => IntentWrite::Refused, "unknown" => IntentWrite::Unknown, "busy" => IntentWrite::Busy, "deadline" => IntentWrite::Deadline,
            "duplicate" => IntentWrite::Duplicate, "noJournal" => IntentWrite::NoJournal,
            "lostCancelled" => IntentWrite::Lost(Code::Cancelled), "lostInputChanged" => IntentWrite::Lost(Code::InputChanged), "lostRevoked" => IntentWrite::Lost(Code::Revoked),
            _ => IntentWrite::Illegal }
    }
}

pub trait Env {
    /// P16-02: this run's id (start frame, store, journal, receipts). Replay keeps the
    /// fixture id its tapes were recorded with.
    fn run_id(&self) -> String { RUN_ID.into() }
    /// Run-journal write (P3-03). Default: nothing (replay, units without a journal).
    /// Diagnostic and display rows only: a refused write never stops the run (P12-04).
    fn journal(&mut self, _e: JEvent) {}
    /// P17-01: the intent of a handover (the action row `pending`), written before it. The
    /// caller hands over only when `proceeds()`; this is the one journal write whose result
    /// decides anything. Default (replay without a record, no journal): not journaled.
    fn intent(&mut self, _request: &str, _kind: &'static str, _check: &str) -> IntentWrite { IntentWrite::NotJournaled }
    /// P17-06: what the arbiter decided between the durable intent and the handover
    /// (cancel, pause, revoke, input or target change). Err: the handover loses.
    fn handover_recheck(&mut self, _now: u64) -> Result<(), Code> { Ok(()) }
    /// P18-02: the run's permit is handed to the executor only once the `delegated` stage is
    /// durable, so that a task left at `approved` truly never ran (recovery can then say "原文已
    /// 保存，脚本未运行" on evidence). false: nothing is delegated. Default: allowed.
    fn delegate(&mut self) -> bool { true }
    fn probe(&mut self) -> Fact<SourceIdentity>;
    fn read(&mut self) -> Fact<InputPayload>;
    fn publish(&mut self) -> Fact<()>;
    fn read_card(&mut self) -> Fact<HistoryRecord>;
    fn edit_card(&mut self);
    /// P23: the (id, revision) of the card the user clicked; (1, 1) when the environment does
    /// not keep a library (the card is then the only record).
    fn card_ref(&self) -> (u64, u64) { (1, 1) }
    fn settings(&mut self, manifest: &Json) -> Result<Json, Blocked>;
    /// Empty-executor handshake (hello / ready). Err is the terminal the host locked:
    /// SDK_UNSUPPORTED from J, PROTOCOL_ERROR, DISCONNECTED or TIMEOUT (Q2). Nothing starts.
    fn handshake(&mut self) -> Result<(), WireError>;
    fn commit(&mut self, original: &Original, mode: &Mode) -> Result<Started, CommitError>;
    /// P4 F-12: the arbitrated re-check before each commit attempt (C3.3). Default: nothing changed.
    fn start_recheck(&mut self, _now: u64) -> Result<(), Code> { Ok(()) }
    /// P19 X-P19-1: the policy revision this wake was prepared under (Live: read from the
    /// library when the task is created; replay and simulation: the fixture revision).
    fn policy_revision(&self) -> u64 { POLICY_REV }
    /// P19 X-P19-2: the library's policy revision now. A change made for any wake voids the
    /// read and processing permits bound to the old revision (05-core C3.2).
    fn policy_now(&mut self) -> u64 { self.policy_revision() }
    /// P4 F-12: wait outside the arbiter after the `busy`-th busy attempt, from `now` to `until`.
    fn start_wait(&mut self, _busy: u32, _now: u64, _until: u64) {}
    /// P4 F-12: the start marker after an unknown commit (only reported; the end stays COMMIT_UNKNOWN).
    fn start_marker(&mut self) -> cs_core::start::Marker { cs_core::start::Marker::Unreadable }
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
    /// P8-04: whether the name the user just chose is already taken in the chosen folder.
    fn save_target_exists(&mut self, name: &str) -> bool;
    /// P8-04: every entry of the chosen folder after the run, as (name, sha256), sorted;
    /// shows what was left behind. Default: nothing to list (replay).
    fn folder(&mut self) -> Vec<(String, String)> { Vec::new() }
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
        Err(Blocked::Store(k)) => e("store", k),
    }
}
fn json_blocked(j: &Json) -> Result<Json, Blocked> {
    if let Some(v) = j.get("ok") { return Ok(v.clone()); }
    let e = j.get("err").unwrap();
    let key = e.get("key").and_then(Json::as_str).unwrap().to_string();
    Err(match e.get("kind").and_then(Json::as_str).unwrap() {
        "missing" => Blocked::Missing(key), "reselect" => Blocked::Reselect(key), "invalid" => Blocked::Invalid(key), "store" => Blocked::Store(key), _ => Blocked::Capability(key),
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
/// P4 F-12: why the start step did not start.
enum StartErr { Store(CommitError), Arbiter(Code) }

/// P4 F-12: the harness host's side of the shared start step. The start clock is the host's
/// monotonic clock for this step; in the lab it is simulated (deterministic in live and
/// replay), and a wait moves it to the end of the wait.
struct StartVia<'a, E: Env + ?Sized> { env: &'a mut E, original: &'a Original, mode: &'a Mode, now: u64, busy: u32, last: Option<CommitError> }
impl<E: Env + ?Sized> cs_core::start::StartHost for StartVia<'_, E> {
    type Started = Started;
    fn now(&self) -> u64 { self.now }
    fn recheck(&mut self) -> Result<(), Code> { self.env.start_recheck(self.now) }
    fn try_commit(&mut self) -> cs_core::start::Attempt<Started> {
        use cs_core::start::Attempt;
        let r = self.env.commit(self.original, self.mode);
        self.last = r.as_ref().err().cloned();
        match r {
            Ok(s) => Attempt::Committed(s),
            Err(CommitError::Busy) => { self.busy += 1; Attempt::Busy }
            Err(CommitError::Unknown) => Attempt::Unknown,
            Err(e) => Attempt::Refused(e.code().unwrap_or(Code::StoreFailed)),
        }
    }
    fn check_marker(&mut self) -> cs_core::start::Marker { self.env.start_marker() }
    fn wait_outside(&mut self, until: u64) { self.env.start_wait(self.busy, self.now, until); self.now = until; }
}

/// P4 F-12 evidence: is the history file's write lock held by someone else right now?
/// A probe connection asks for it without waiting and gives it back at once.
fn write_lock_held(save_dir: &Path) -> bool {
    let p = save_dir.parent().unwrap().join("history.sqlite");
    let c = rusqlite::Connection::open(p).unwrap();
    c.busy_timeout(std::time::Duration::from_millis(0)).unwrap();
    match c.execute_batch("BEGIN IMMEDIATE") { Ok(()) => { c.execute_batch("ROLLBACK").unwrap(); false } Err(_) => true }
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
    /// P16-02: this run's identity (host-minted, or the explicit fixture).
    pub run_ids: ids::RunIds,
    seq_pool: SeqPool,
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
    /// R03: the start was memory-only by design (temporary run); only then may an intent be
    /// "not journaled".
    pub memory_only: bool,
    /// R03: requests whose intent already went through the gate in this process.
    pub consumed: Vec<String>,
    /// P32-03: the settings snapshot a preset start froze before it began (cs-personal
    /// `Personal::freeze`); used once, by this run only.
    pub frozen_settings: Option<Json>,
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
    /// P19 X-P19-1: the library's policy revision when this task was woken.
    pub wake_rev: u64,
    /// P12-04: task-journal writes the library refused (locked by another writer, out of
    /// space). The run goes on and ends as it would have; the journal keeps its last row, which
    /// recovery reads as stopped. Never a reason to panic, resend or change the end.
    pub journal_errors: Vec<&'static str>,
    /// P17-03 fault injection: journal writes of these kinds are refused as the library would
    /// refuse them (nothing written): "prepared", "pending", "receipt" (accepted / failed),
    /// "unknown", "notSubmitted", "stage", "status". Real lock faults are in tests/risks.rs.
    /// R07 (S12): journal write faults exist in test builds only (feature `lab-faults`).
    #[cfg(feature = "lab-faults")]
    pub refuse_writes: Vec<&'static str>,
    /// P49-07 fault injection: the pending (intent) write of the n-th intent of this run
    /// (1-based) and of every later one is refused; earlier ones are written normally.
    #[cfg(feature = "lab-faults")]
    pub refuse_pending_from: Option<u32>,
    /// P17-06: an arbiter event that arrives between the n-th durable intent (1-based) and
    /// its handover.
    pub handover_event: Option<(u32, WaitEvent)>,
    intents: u32,
    /// P17: the run ended with a terminal the wire 1 table does not allow in its phase
    /// (STORE_FAILED in call): recorded on the host only, pending ruling E-P17-1.
    pub withheld_terminal: Option<WireError>,
    /// P18-02: the end this session knows (code, delivery) whose row could not be written.
    pub unsaved_end: Option<(String, String, &'static str)>,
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
    /// P4 F-12: the other connection that holds the write lock, if the test set one up.
    pub holder: Option<rusqlite::Connection>,
    start_script: StartScript,
    /// Arbitrated while the start waited; applied by the next re-check.
    start_pending: Option<WaitEvent>,
    /// The arbiter's log of the start step (evidence): what was decided, when, and whether
    /// the write lock was still held by the other connection at that moment.
    pub start_log: Vec<String>,
    /// P7-04: what the start marker read said after an unknown commit (None: never read).
    pub marker_read: Option<cs_core::start::Marker>,
    /// P7-04: make that read fail, as a store that cannot be read at that moment.
    pub marker_unreadable: bool,
    /// P20-02: how long one journal write may wait for the write lock, outside the arbiter,
    /// counted from its first attempt (lab cap, as for the start commit). An earlier deadline
    /// the run already has wins.
    pub journal_wait_cap_ms: u64,
    /// P20-02: an event arbitrated while a journal write waits, after its n-th busy attempt.
    pub journal_wait_event: Option<(u32, WaitEvent)>,
    journal_wait_pending: Option<WaitEvent>,
    /// P20-02: evidence of every journal wait (what, attempt, waited until, why it ended).
    pub journal_wait_log: Vec<String>,
    /// The run's own deadline once the start was sent (runMs after it).
    run_deadline: Option<std::time::Instant>,
    /// P20-07: when set, every invocation of a fake service appends one line here before the
    /// service acts (the services' own log: it survives a killed host, so a restart test can
    /// count what really went out, independent of the host's ledger and journal).
    pub service_log: Option<std::path::PathBuf>,
    /// P20-03 fault injection: at this sync point (before its hook), apply this pragma to the
    /// run's journal and store connections (`query_only=1`, `max_page_count=1`).
    #[cfg(feature = "lab-faults")]
    pub inject_at: Option<(&'static str, String)>,
}

/// P20-02: how a journal write that waits outside the arbiter ended.
enum Waited<T> { Done(rusqlite::Result<T>), Cap, Deadline, Lost(Code) }

/// Extra time the host allows J beyond runMs before calling it silent (child process only;
/// J's own interrupt fires at runMs of engine time and then sends nothing).
pub const J_GRACE_MS: u64 = 2_000;

impl<B: Backend> Live<InProc<B>> {
    /// J in this process (unit path). `dir` must be a fresh directory.
    pub fn new(backend: B, dir: &Path, case: &Case) -> Self { Live::with_exec(InProc::new(backend, RUN_ID, BUILD), dir, case) }
    /// P16-02: a run with a host-minted identity from `src`. A failed source refuses the run
    /// before anything is opened or written.
    pub fn fresh_with(backend: B, dir: &Path, case: &Case, src: &mut dyn ids::IdSource) -> Result<Self, ids::IdError> {
        let ids = ids::RunIds::mint(src)?;
        Ok(Live::with_ids(InProc::new(backend, &ids.run_id, BUILD), dir, case, ids))
    }
    pub fn fresh(backend: B, dir: &Path, case: &Case) -> Result<Self, ids::IdError> { Self::fresh_with(backend, dir, case, &mut ids::OsIds::default()) }
}

impl Live<Child> {
    /// P16-02: J as a child process started with a host-minted identity. A failed source
    /// refuses the run before any process is started or any file opened.
    /// P49: as `spawn_fresh`; the run uses the wire 1.1 experimental code table only when
    /// `pairing` confirmed this very executor binary (wire11::Pairing::wire_for).
    pub fn spawn_fresh_paired(exe: &Path, dir: &Path, case: &Case, fault: Option<&str>, src: &mut dyn ids::IdSource, pairing: Option<&wire11::Pairing>) -> Result<Self, ids::IdError> {
        let wire = wire11::Pairing::wire_for(pairing, exe);
        let ids = ids::RunIds::mint(src)?;
        let extra: &[&str] = if wire == cs_contract::errors::WireVer::V11Lab { &["--wire", "1.1"] } else { &[] };
        let mut l = Live::with_ids(Child::spawn_args(exe, &ids.run_id, BUILD, fault, extra), dir, case, ids);
        l.host.set_wire(wire);
        l.start_log.push(format!("wire {} ({})", wire.as_str(), if wire == cs_contract::errors::WireVer::V11Lab { "pairing confirmed for this executor" } else { "no confirmed pairing" }));
        Ok(l)
    }
    pub fn spawn_fresh(exe: &Path, dir: &Path, case: &Case, fault: Option<&str>, src: &mut dyn ids::IdSource) -> Result<Self, ids::IdError> {
        let ids = ids::RunIds::mint(src)?;
        Ok(Live::with_ids(Child::spawn(exe, &ids.run_id, BUILD, fault), dir, case, ids))
    }
}

impl<X: ExecSide> Live<X> {
    /// `dir` must be a fresh directory; the case's input becomes the selection, and for a
    /// card case it is stored as an ordinary listener record first.
    ///
    /// Uses the fixed fixture identity (RUN_ID / CHALLENGE) the recorded baselines rely on;
    /// the executor must have been started with RUN_ID. New runs use `with_ids` with minted ids.
    pub fn with_exec(exec: X, dir: &Path, case: &Case) -> Self { Live::with_ids(exec, dir, case, ids::RunIds::fixture()) }
    /// As `with_exec`, with the run's identity. The executor must carry the same run id.
    pub fn with_ids(exec: X, dir: &Path, case: &Case, run_ids: ids::RunIds) -> Self {
        assert_eq!(exec.run_id(), run_ids.run_id, "the executor was started for another run");
        let (host_run, host_challenge) = (run_ids.run_id.clone(), run_ids.challenge.clone());
        // Request ids and references: from the run's random pool when minted, else the
        // deterministic per-run counter (fixture and injected ids). Both draw from one place.
        let pool: SeqPool = Rc::new(RefCell::new((run_ids.pool.clone(), !run_ids.pool.is_empty())));
        crate::boundary::note_exec(exec.evidence().get("mode").and_then(Json::as_str).unwrap_or("?"));
        let store = Store::open(&dir.join("history.sqlite")).unwrap();
        let card = (case.source == Source::Card).then(|| (store.ordinary_copy(&Original::text(&case.input), "listener").unwrap(), 1));
        let ids = Rc::new(Cell::new(1u32));
        let host_ids = ids.clone();
        // An image is accepted only if its header can be read and its budget holds (I1).
        let selection = match case_payload(case) { Ok(p) => Fact::Done(p), Err(c) => Fact::Refused(c) };
        let save_dir = dir.join("chosen-folder");
        std::fs::create_dir_all(&save_dir).unwrap();
        for n in &case.existing { std::fs::write(save_dir.join(n), EXISTING_BYTES).unwrap(); }
        let wake_rev = store.policy_revision() as u64;
        Live {
            exec,
            run_ids,
            seq_pool: pool.clone(),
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
            memory_only: false,
            consumed: Vec::new(),
            frozen_settings: None,
            acts: Vec::new(),
            reached: None,
            hook: None,
            wake_rev,
            journal_errors: Vec::new(),
            #[cfg(feature = "lab-faults")]
            refuse_writes: Vec::new(),
            #[cfg(feature = "lab-faults")]
            refuse_pending_from: None,
            handover_event: None,
            intents: 0,
            withheld_terminal: None,
            unsaved_end: None,
            host: Host::new(&host_run, BUILD, &host_challenge, { let pool = pool.clone(); Box::new(move || { host_ids.set(host_ids.get() + 1); next_seq_id(&pool, host_ids.get()) }) }),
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
            holder: None,
            start_script: case.start.clone(),
            start_pending: None,
            start_log: Vec::new(),
            marker_read: None,
            marker_unreadable: false,
            journal_wait_cap_ms: cs_core::start::START_WAIT_CAP_MS,
            journal_wait_event: None,
            journal_wait_pending: None,
            journal_wait_log: Vec::new(),
            run_deadline: None,
            service_log: None,
            #[cfg(feature = "lab-faults")]
            inject_at: None,
        }
    }
}

impl<X: ExecSide> Live<X> {
    fn at(&mut self, point: &'static str) {
        #[cfg(feature = "lab-faults")]
        if let Some((p, pragma)) = &self.inject_at {
            if *p == point && pragma == "fill" {
                // A library that cannot grow: no file page left (journal connection fills
                // the file to its page limit; the store connection gets the same limit).
                // Writes that fit existing pages still succeed, as on a full disk.
                let _ = self.journal.fill_to_limit();
                let _ = self.store.inject_pragma(&format!("max_page_count={}", self.journal.page_count().unwrap_or(1)));
                self.journal_wait_log.push(format!("injected fill at {point}"));
            } else if *p == point {
                let _ = self.journal.inject_pragma(pragma);
                let _ = self.store.inject_pragma(pragma);
                self.journal_wait_log.push(format!("injected {pragma} at {point}"));
            }
        }
        if let Some(h) = self.hook.as_mut() { h(point); }
    }
    /// P17-03: whether an injected fault refuses this kind of write.
    #[cfg(feature = "lab-faults")]
    fn injected(&self, what: &'static str) -> bool { self.refuse_writes.contains(&what) }
    /// R07 (S12): an ordinary build has no fault switch on the live path.
    #[cfg(not(feature = "lab-faults"))]
    fn injected(&self, _what: &'static str) -> bool { false }
    #[cfg(feature = "lab-faults")]
    fn pending_refused(&self) -> bool { self.injected("pending") || self.refuse_pending_from.map_or(false, |n| self.intents + 1 >= n) }
    #[cfg(not(feature = "lab-faults"))]
    fn pending_refused(&self) -> bool { false }
    fn service_logged(&self, kind: &str) {
        if let Some(p) = &self.service_log {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(p).unwrap();
            writeln!(f, "{kind}\t{}", self.run_ids.run_id).unwrap();
            f.sync_all().unwrap();
        }
    }
    /// P20-02 (X-P20-2): one journal write that may meet a busy write lock. The write itself
    /// never waits (the journal has no busy handler): on busy nothing was written, and the
    /// wait happens here, outside the arbiter and holding nothing, with a doubling back-off.
    /// Before every attempt the arbiter's decisions are applied when `arbitrated` (the
    /// intent: a policy change or an event decided meanwhile wins, at once, even while the
    /// other connection still holds the lock). The wait ends at the lab cap counted from the
    /// first attempt, or at the run's own deadline when that is earlier (`by_run`).
    fn write_waiting<T>(&mut self, what: &'static str, arbitrated: bool, by_run: bool, mut f: impl FnMut(&Journal) -> rusqlite::Result<T>) -> Waited<T> {
        use std::time::{Duration, Instant};
        let entered = Instant::now();
        let cap = entered + Duration::from_millis(self.journal_wait_cap_ms);
        let run = if by_run { self.run_deadline } else { None };
        let deadline = run.map_or(cap, |d| d.min(cap));
        let mut delay = cs_core::start::RETRY_FIRST_MS;
        let mut busy = 0u32;
        loop {
            if arbitrated {
                if self.store.policy_revision() as u64 != self.wake_rev {
                    self.journal_wait_log.push(format!("{what}: busy={busy} policy revision changed while waiting -> REVOKED"));
                    return Waited::Lost(Code::Revoked);
                }
                if let Some(e) = self.journal_wait_pending.take() {
                    let code = e.code();
                    self.journal_wait_log.push(format!("{what}: busy={busy} {e:?} arbitrated while waiting -> {}", code.as_str()));
                    return Waited::Lost(code);
                }
            }
            let now = Instant::now();
            if busy > 0 && now >= deadline {
                let by_cap = run.map_or(true, |d| cap <= d);
                self.journal_wait_log.push(format!("{what}: busy={busy} waited {} ms -> {}", (now - entered).as_millis(), if by_cap { "cap" } else { "run deadline" }));
                return if by_cap { Waited::Cap } else { Waited::Deadline };
            }
            match f(&self.journal) {
                Err(e) if cs_store::is_busy(&e) => {
                    busy += 1;
                    if arbitrated {
                        if let Some((n, ev)) = self.journal_wait_event { if n == busy {
                            let held = self.holder.is_some() || write_lock_held(&self.save_dir);
                            self.journal_wait_log.push(format!("{what}: busy={busy} {ev:?} decided at once (write lock still held: {held})"));
                            self.journal_wait_pending = Some(ev);
                            continue;
                        } }
                    }
                    let until = (Instant::now() + Duration::from_millis(delay)).min(deadline);
                    std::thread::sleep(until.saturating_duration_since(Instant::now()));
                    delay = (delay * 2).min(cs_core::start::RETRY_MAX_MS);
                }
                r => {
                    if busy > 0 { self.journal_wait_log.push(format!("{what}: busy={busy} written after {} ms", entered.elapsed().as_millis())); }
                    return Waited::Done(r);
                }
            }
        }
    }
    /// A journal write that is not on the handover path: waits outside the arbiter up to the
    /// cap; a cap reached is a refused write like any other (P12-04: the run goes on).
    fn write_or_busy<T>(&mut self, what: &'static str, f: impl FnMut(&Journal) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        match self.write_waiting(what, false, false, f) {
            Waited::Done(r) => r,
            _ => Err(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY), Some(format!("{what}: busy until the cap")))),
        }
    }
    /// P17-03: the adapters' own call counts [translate, mail, tool], independent of the
    /// host's ledger and journal (every invocation of the fake, taken or not).
    pub fn adapter_calls(&self) -> [u32; 3] {
        [self.fake_translate.as_ref().map(|f| f.calls).unwrap_or(0), self.fake_mail.as_ref().map(|f| f.calls).unwrap_or(0), self.fake_tool.as_ref().map(|f| f.calls).unwrap_or(0)]
    }
    /// P24-03: exactly what the fake services received (request, credential or account reference).
    pub fn mail_received(&self) -> Vec<(MailRequest, String)> { self.fake_mail.as_ref().map(|f| f.received.clone()).unwrap_or_default() }
    pub fn translate_received(&self) -> Vec<(TranslateRequest, String)> { self.fake_translate.as_ref().map(|f| f.received.clone()).unwrap_or_default() }
    /// P18-02: what this session tells the user when the end row could not be written. The
    /// known fact comes first (a copy that happened stays "已复制"), then that the record was
    /// not saved, so a failure prompt never invites doing it again.
    pub fn session_note(&self) -> Option<String> {
        let (code, delivery, phase) = self.unsaved_end.as_ref()?;
        let fact = match (code.as_str(), delivery.as_str()) {
            ("OK", "copied") => "已复制",
            ("OK", "replaced") => "已替换原选区",
            ("OK", "saved") => "已另存",
            ("OK", "receipt") => "已发送（服务已受理）",
            ("OK", _) => "已完成，结果在结果窗",
            // Ended before the permit left (P18-02): provably nothing ran.
            (_, _) if *phase == "prepare" => return Some("脚本未运行，原文已保存。记录未保存，可稍后重新运行".into()),
            // E-P17-1: the intent could not be stored, so nothing was handed over.
            // X-P49-1: only when nothing went out earlier in this run is "可稍后重试" safe; an
            // action already handed over keeps its own result and is never redone.
            ("STORE_FAILED", _) if *phase == "call" => {
                let out = self.acts.iter().filter(|(_, a)| matches!(a, ActState::Pending | ActState::Accepted | ActState::Failed | ActState::Unknown)).count();
                if out == 0 { return Some("未交出（未发送 / 未执行），因为记录无法保存。可稍后重试".into()); }
                return Some(format!("最后一步未交出（未发送 / 未执行），因为记录无法保存；此前已交出的 {out} 项保持各自结果，不会撤回，也不会自动重复。记录未保存，重启后可能显示为“不确定”，请先查看各项结果，不要整次重新运行"));
            }
            (c, _) => return Some(format!("已结束（{c}）。记录未保存，重启后可能显示为“不确定”，请先查看各项结果再决定是否重试")),
        };
        Some(format!("{fact}。记录未保存，重启后可能显示为“不确定”，无需重复操作"))
    }
    /// P18-04: one idempotent re-write of the end this session saw, in this session only and
    /// only while the row is still live (the store refuses a finished or recovered row). It
    /// writes the same end and nothing else: no action is replayed, no row is moved.
    pub fn resave(&mut self) -> bool {
        let Some((code, delivery, _)) = self.unsaved_end.clone() else { return false };
        if self.injected("status") { self.journal_failed("status"); return false; }
        let run = self.run_ids.run_id.clone();
        if self.write_or_busy("status", |j| j.status(&run, JStatus::Done, Some(&code), delivery == "panel")).is_err() { self.journal_failed("status"); return false; }
        let done = self.journal.summaries().ok().and_then(|v| v.into_iter().find(|t| t.run_id == run))
            .map_or(false, |t| t.status == JStatus::Done && t.end_code.as_deref() == Some(code.as_str()));
        if done { self.unsaved_end = None; }
        done
    }
    fn journal_failed(&mut self, what: &'static str) {
        self.journal_errors.push(what);
        self.tape.push(rec("journal-refused", Json::str(what)));
    }
    fn stage(&mut self, to: JStage, point: &'static str) {
        if self.reached.map_or(false, |r| r >= to) { return; }
        self.reached = Some(to);
        let run = self.run_ids.run_id.clone();
        if self.journaled && (self.injected("stage") || self.write_or_busy("stage", |j| j.stage(&run, to)).is_err()) { self.journal_failed("stage"); }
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
    fn run_id(&self) -> String { self.run_ids.run_id.clone() }
    fn probe(&mut self) -> Fact<SourceIdentity> { let f = self.identity.clone(); self.tape.push(rec("probe", fact_json(&f, ident_json))); f }
    fn read(&mut self) -> Fact<InputPayload> { let f = self.selection.clone(); self.tape.push(rec("read", fact_json(&f, payload_json))); f }
    fn publish(&mut self) -> Fact<()> { let f = Fact::Done(()); self.tape.push(rec("publish", fact_json(&f, |_| Json::Null))); f }
    fn card_ref(&self) -> (u64, u64) { self.card.map(|(i, r)| (i as u64, r as u64)).unwrap_or((1, 1)) }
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
        // P32-03: a preset start. The ordinary projection still runs first (every capability
        // and reselect check applies); then the snapshot frozen before the start replaces the
        // values, once. Nothing reads the preset after this point.
        let r = match (r, self.frozen_settings.take()) { (Ok(_), Some(f)) => Ok(f), (r, _) => r };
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
        let r = self.store.commit_start_with(&self.run_ids.run_id, original, mode, self.wake_rev as i64, "editor-A", self.script_id.as_deref());
        // The journal row was in the start transaction: it exists exactly when the marker does
        // (an unknown commit is settled by looking the marker up, never by resending).
        self.memory_only = matches!(r, Ok(Started::InMemory));
        self.journaled = match &r {
            Ok(Started::InMemory) => false,
            Ok(_) => true,
            Err(CommitError::Unknown) => self.store.check_marker(&self.run_ids.run_id) == cs_store::MarkerCheck::Committed,
            Err(_) => false,
        };
        self.tape.push(rec("commit", started_json(&r)));
        if self.journaled { self.at("committed"); }
        r
    }
    fn start_recheck(&mut self, now: u64) -> Result<(), Code> {
        // The arbiter applies what it decided while the start waited: the start loses.
        let Some(e) = self.start_pending.take() else { return Ok(()) };
        let code = e.code();
        self.start_log.push(format!("t={now} recheck {e:?} -> {}", code.as_str()));
        self.tape.push(rec("recheck", Json::str(code.as_str())));
        Err(code)
    }
    fn start_wait(&mut self, busy: u32, now: u64, until: u64) {
        // Outside the arbiter and the commit section: nothing of ours is locked here.
        if let Some((n, e)) = self.start_script.during_wait {
            if n == busy {
                // Arbitrated at once in memory, while the other connection may still hold the
                // write lock: a pause never waits for the database.
                let held = self.holder.is_some() && write_lock_held(&self.save_dir);
                self.start_log.push(format!("t={now} arbitrated {e:?} at once (other connection holds the write lock: {held})"));
                self.start_pending = Some(e);
            }
        }
        if self.start_script.release_after_busy == Some(busy) {
            if let Some(h) = self.holder.take() { h.execute_batch("COMMIT").unwrap(); }
            self.start_log.push(format!("t={now} other connection released the write lock"));
        }
        // P20-02 (X-P20-3): with a real other connection (not the scripted holder of the P4
        // tests), the wait is real too. The start clock used to jump to `until` without any
        // time passing, so a 300 ms busy spent the whole 10 s budget in a few milliseconds
        // and ended as TIMEOUT with the lock long free again.
        if self.holder.is_none() { std::thread::sleep(std::time::Duration::from_millis(until.saturating_sub(now))); }
        self.start_log.push(format!("t={now} busy #{busy}: waited outside until {until}"));
    }
    fn start_marker(&mut self) -> cs_core::start::Marker {
        let m = if self.marker_unreadable { cs_core::start::Marker::Unreadable } else {
            match self.store.check_marker(&self.run_ids.run_id) {
                cs_store::MarkerCheck::Committed => cs_core::start::Marker::Committed,
                cs_store::MarkerCheck::NotCommitted => cs_core::start::Marker::NotCommitted,
                cs_store::MarkerCheck::Unreadable => cs_core::start::Marker::Unreadable,
            }
        };
        self.marker_read = Some(m);
        m
    }
    fn start(&mut self, start: Msg, body: &str, ops: Vec<&'static str>) {
        // J derives body and ops from the start frame itself (one path for both boundaries).
        let _ = (body, ops);
        if let Msg::Start { run_ms, .. } = &start {
            self.window = std::time::Duration::from_millis(*run_ms as u64 + J_GRACE_MS);
            self.run_deadline = Some(std::time::Instant::now() + std::time::Duration::from_millis(*run_ms as u64));
        }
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
    fn save_target_exists(&mut self, name: &str) -> bool {
        // Only a taken name goes on the tape, so runs whose names are free keep the tape
        // they had before P8-04 (replay reads a free name from the absence of the record).
        let taken = std::fs::symlink_metadata(self.save_dir.join(name)).is_ok();
        if taken { self.tape.push(rec("exists", Json::Bool(true))); }
        taken
    }
    fn save_file(&mut self, file: &Json, name: &str) -> SavedFile {
        let r = file.get("ref").and_then(Json::as_str).unwrap();
        let bytes = self.derived.iter().find(|(k, _)| k == r).map(|(_, b)| b.clone()).expect("a derived file");
        // C5: a restricted temporary object in the same folder first, checked, then completed
        // under the chosen name without ever replacing anything (a hard link fails if the
        // name exists), and the temporary object removed on every path.
        let tmp = self.save_dir.join(format!(".vpaste-save-{r}.part"));
        let path = self.save_dir.join(name);
        let outcome = (|| -> std::io::Result<Vec<u8>> {
            { use std::io::Write; let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?; f.write_all(&bytes)?; f.sync_all()?; }
            let back = std::fs::read(&tmp)?;
            if back != bytes { return Err(std::io::Error::other("temporary object differs from the product")); }
            std::fs::hard_link(&tmp, &path)?;
            Ok(back)
        })();
        let _ = std::fs::remove_file(&tmp);
        let back = outcome.expect("the proxy completes a new name (the name was checked free just before)");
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
    fn folder(&mut self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = std::fs::read_dir(&self.save_dir).unwrap()
            .map(|e| { let e = e.unwrap(); (e.file_name().to_string_lossy().into_owned(), sha256_hex(&std::fs::read(e.path()).unwrap())) }).collect();
        v.sort();
        v
    }
    fn sources_changed(&mut self) -> bool {
        let locked = match &self.selection { Fact::Done(InputPayload::Files(fs)) => fs.iter().map(|f| f.digest.clone()).collect::<Vec<_>>(), _ => Vec::new() };
        let changed = self.sources.iter().zip(&locked).any(|(f, d)| sha256_hex(&f.bytes) != *d);
        self.tape.push(rec("recheck", Json::Bool(changed)));
        changed
    }
    fn replace_source(&mut self, i: usize) { self.sources[i].bytes.extend_from_slice(b"-replaced"); }
    fn translate(&mut self, req: &TranslateRequest, credential: &str) -> ServiceOutcome<String> {
        self.service_logged("translate");
        let r = self.fake_translate.as_mut().expect("a translate adapter").handle(req, credential);
        self.tape.push(rec("translate", match &r { ServiceOutcome::Done(t) => Json::obj(vec![("done", Json::str(t))]), ServiceOutcome::Refused => Json::str("refused"), ServiceOutcome::NoAnswer => Json::str("silent"), ServiceOutcome::NotTaken => Json::str("notTaken") }));
        // P52: the stand-in has the request and answered in memory; nothing about it is durable yet.
        self.at("service-returned");
        r
    }
    fn mail(&mut self, req: &MailRequest, account: &str) -> ServiceOutcome<()> {
        self.service_logged("mail");
        let r = self.fake_mail.as_mut().expect("a mail adapter").handle(req, account);
        self.tape.push(rec("mail", Json::str(match r { ServiceOutcome::Done(()) => "done", ServiceOutcome::Refused => "refused", ServiceOutcome::NoAnswer => "silent", ServiceOutcome::NotTaken => "notTaken" })));
        self.at("service-returned");
        r
    }
    fn issue_ref(&mut self) -> String {
        self.ids.set(self.ids.get() + 1);
        let r = next_seq_id(&self.seq_pool, self.ids.get());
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
        self.service_logged("tool");
        let r = self.fake_tool.as_mut().expect("a tool proxy").handle(req, fingerprint);
        self.tape.push(rec("tool", script_json(&r)));
        self.at("service-returned");
        r
    }
    fn tool_received(&mut self) -> u32 {
        let n = self.fake_tool.as_ref().map(|t| t.received.len() as u32).unwrap_or(0);
        self.tape.push(rec("toolReceived", Json::Int(n as i64)));
        n
    }
    fn delegate(&mut self) -> bool {
        if !self.journaled || self.reached.map_or(false, |r| r >= JStage::Delegated) { return true; }
        let run = self.run_ids.run_id.clone();
        let ok = !self.injected("stage") && matches!(self.write_or_busy("stage", |j| j.stage(&run, JStage::Delegated)), Ok(true));
        if !ok {
            self.journal_failed("stage");
            self.tape.push(rec("delegateRefused", Json::Null));
            return false;
        }
        self.reached = Some(JStage::Delegated);
        self.at("delegated");
        true
    }
    fn intent(&mut self, request: &str, kind: &'static str, check: &str) -> IntentWrite {
        if !self.journaled {
            if self.memory_only { self.consumed.push(request.to_string()); return IntentWrite::NotJournaled; }
            self.journal_failed("intent");
            return IntentWrite::NoJournal;
        }
        // R03: one handover per request label and process; a consumed intent is not reused.
        if self.consumed.iter().any(|q| q == request) { self.journal_failed("intent"); return IntentWrite::Duplicate; }
        let run = self.run_ids.run_id.clone();
        let prev = self.acts.iter().find(|(r, _)| r == request).map(|(_, s)| *s);
        self.at("intent-write");
        let r = if prev == Some(ActState::Pending) { IntentWrite::Exists } else {
            let w = if self.pending_refused() { Waited::Done(Err(rusqlite::Error::InvalidQuery)) } else { self.write_waiting("intent", true, true, |j| j.action(&run, request, kind, ActState::Pending, check)) };
            let w = match w {
                Waited::Done(w) => Ok(w),
                Waited::Cap => Err(IntentWrite::Busy),
                Waited::Deadline => Err(IntentWrite::Deadline),
                Waited::Lost(c) => Err(IntentWrite::Lost(c)),
            };
            match w { Err(r) => r, Ok(w) => match w {
                Ok(true) => IntentWrite::Durable,
                // Refused by the forward-only rule. R03: a pending row this process never wrote
                // (memory had no pending for it) is a remnant or a duplicate, never reused.
                Ok(false) => IntentWrite::Illegal,
                // The write failed: read the row back. Pending means the commit landed.
                Err(_) => match self.journal.action_state(&run, request) {
                    Ok(Some(ActState::Pending)) if !self.pending_refused() => IntentWrite::Durable,
                    Ok(_) => IntentWrite::Refused,
                    Err(_) => IntentWrite::Unknown,
                },
            } }
        };
        if r.proceeds() {
            match self.acts.iter_mut().find(|(q, _)| q == request) { Some(x) => x.1 = ActState::Pending, None => self.acts.push((request.to_string(), ActState::Pending)) }
            self.intents += 1;
            self.consumed.push(request.to_string());
            self.at("intent");
        } else {
            self.journal_failed("intent");
            self.tape.push(rec("intent", Json::str(r.as_str())));
            // P52: the intent could not be stored; nothing of this action was handed over.
            self.at("intent-refused");
        }
        r
    }
    fn policy_revision(&self) -> u64 { self.wake_rev }
    fn policy_now(&mut self) -> u64 { self.store.policy_revision() as u64 }
    fn handover_recheck(&mut self, now: u64) -> Result<(), Code> {
        // P19 X-P19-2: a source-policy change arbitrated for another wake since this one was
        // prepared voids this run's processing permit before anything is handed over.
        if self.store.policy_revision() as u64 != self.wake_rev {
            self.start_log.push(format!("t={now} handover recheck policy revision changed -> REVOKED"));
            self.tape.push(rec("handoverRecheck", Json::str("REVOKED")));
            return Err(Code::Revoked);
        }
        match self.handover_event {
            Some((n, e)) if n == self.intents => {
                self.handover_event = None;
                let code = e.code();
                self.start_log.push(format!("t={now} handover recheck {e:?} -> {}", code.as_str()));
                self.tape.push(rec("handoverRecheck", Json::str(code.as_str())));
                Err(code)
            }
            _ => Ok(()),
        }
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
                let what = match to { ActState::Prepared => "prepared", ActState::Pending => "pending", ActState::Accepted | ActState::Failed => "receipt",
                    ActState::Unknown => "unknown", ActState::NotSubmitted => "notSubmitted" };
                let w = if self.injected(what) { Err(rusqlite::Error::InvalidQuery) }
                    else if prev == Some(ActState::Pending) && to == ActState::NotSubmitted { let run = self.run_ids.run_id.clone(); self.write_or_busy(what, |j| j.not_taken(&run, &request)) }
                    else { let run = self.run_ids.run_id.clone(); self.write_or_busy(what, |j| j.action(&run, &request, kind, to, &check)) };
                let ok = w.unwrap_or_else(|_| { self.journal_failed("action"); false });
                if ok {
                    match self.acts.iter_mut().find(|(r, _)| *r == request) { Some(x) => x.1 = to, None => self.acts.push((request, to)) }
                    if to == ActState::Pending { self.at("intent"); }
                    if to == ActState::Prepared { self.at("prepared"); }
                    // P22-02: a receipt is durable, the run's terminal not yet written.
                    if to == ActState::Accepted || to == ActState::Failed { self.at("receipt"); }
                }
            }
        }
    }
    fn finish(&mut self, end: Option<WireError>, delivery: &str) {
        // Settlement is written before J is told (the terminal is the host's, C3).
        if self.journaled {
            let code = end.map(|e| e.code.as_str()).unwrap_or("OK");
            let run = self.run_ids.run_id.clone();
            if self.injected("status") || self.write_or_busy("status", |j| j.status(&run, JStatus::Done, Some(code), delivery == "panel")).is_err() {
                self.journal_failed("status");
                self.unsaved_end = Some((code.to_string(), delivery.to_string(), end.map(|e| e.phase.as_str()).unwrap_or("deliver")));
            }
            self.at("settling");
        }
        // P49: in a session paired for wire 1.1 the host's code table has STORE_FAILED/call, and
        // it travels in an ordinary finish below; in wire 1 it is withheld (choice A).
        if let Some(e) = end.filter(|e| !self.host.may_send(*e)) {
            // P17 / E-P17-1: wire 1 has no code for "the intent could not be stored" in the
            // call phase. The host keeps that terminal to itself (task centre, journal) and
            // closes the executor without a finish frame rather than send an illegal pair or
            // mask it as another code. J sees EOF; nothing was handed over.
            self.withheld_terminal = Some(e);
            self.tape.push(rec("withheld", e.to_json()));
            let _ = self.host.finish(end, delivery);
            let x = self.exec.finish(None);
            self.ended_clean = false;
            self.late += x.extra.len();
            return;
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
    /// A record that is only on the tape when something happened (P17): taken if next.
    fn optional(&mut self, op: &str) -> Option<Json> {
        if self.tape.front().and_then(|e| e.get("op")).and_then(Json::as_str) == Some(op) { Some(self.next(op)) } else { None }
    }
}
impl Env for Replay {
    fn delegate(&mut self) -> bool {
        let _ = self.optional("journal-refused");
        self.optional("delegateRefused").is_none()
    }
    fn intent(&mut self, _r: &str, _k: &'static str, _c: &str) -> IntentWrite {
        self.optional("intent").and_then(|j| j.as_str().map(IntentWrite::parse)).unwrap_or(IntentWrite::NotJournaled)
    }
    fn handover_recheck(&mut self, _now: u64) -> Result<(), Code> {
        match self.optional("handoverRecheck").and_then(|j| j.as_str().map(String::from)) {
            // P29 X-P29-1: a code the wire does not know means the tape does not match; fail
            // like any other divergence instead of replaying it as a cancellation.
            Some(c) => Err(Code::parse(&c).unwrap_or_else(|| panic!("replay diverged: handoverRecheck {c:?} is not a code"))),
            None => Ok(()),
        }
    }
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
    fn start_recheck(&mut self, _now: u64) -> Result<(), Code> {
        // Live records a re-check only when a change won; replay follows the tape.
        if self.tape.front().and_then(|e| e.get("op")).and_then(Json::as_str) == Some("recheck") {
            let c = self.next("recheck");
            return Err(Code::parse(c.as_str().unwrap()).unwrap());
        }
        Ok(())
    }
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
    fn save_target_exists(&mut self, _n: &str) -> bool {
        let taken = self.tape.front().and_then(|e| e.get("op")).and_then(Json::as_str) == Some("exists");
        if taken { self.next("exists"); }
        taken
    }
    fn replace_source(&mut self, _i: usize) {}
    fn translate(&mut self, _r: &TranslateRequest, _c: &str) -> ServiceOutcome<String> {
        let j = self.next("translate");
        match (j.get("done").and_then(Json::as_str), j.as_str()) { (Some(t), _) => ServiceOutcome::Done(t.into()), (_, Some("refused")) => ServiceOutcome::Refused, (_, Some("notTaken")) => ServiceOutcome::NotTaken, _ => ServiceOutcome::NoAnswer }
    }
    fn mail(&mut self, _r: &MailRequest, _a: &str) -> ServiceOutcome<()> {
        match self.next("mail").as_str() { Some("done") => ServiceOutcome::Done(()), Some("refused") => ServiceOutcome::Refused, Some("notTaken") => ServiceOutcome::NotTaken, _ => ServiceOutcome::NoAnswer }
    }
    fn issue_ref(&mut self) -> String { self.next("ref").as_str().unwrap().into() }
    fn service_failed(&mut self, _s: i64) {}
    fn received(&mut self) -> [u32; 2] { let j = self.next("received"); let a = j.as_arr().unwrap(); [a[0].as_int().unwrap() as u32, a[1].as_int().unwrap() as u32] }
    fn tool(&mut self, _r: &ExecRequest, _f: &str) -> ToolScript { json_script(&self.next("tool")) }
    fn tool_received(&mut self) -> u32 { self.next("toolReceived").as_int().unwrap() as u32 }
    fn finish(&mut self, _e: Option<WireError>, _d: &str) { let _ = self.optional("withheld"); }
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

/// The host's own check before anything starts: the package SDK (F-10), then the platforms
/// the manifest names (P9-05: a package for one platform is refused on the other with
/// PLATFORM_UNSUPPORTED, the same answer as the library's start check and the offline check).
pub fn prepare_check(pkg: &cs_contract::package::Package, platform: &str) -> Result<(), Code> {
    cs_contract::package::check_sdk(pkg)?;
    let listed = pkg.manifest.get("platforms").and_then(Json::as_arr).map(|a| a.iter().any(|p| p.as_str() == Some(platform))).unwrap_or(false);
    if listed { Ok(()) } else { Err(Code::PlatformUnsupported) }
}

pub fn run_case(env: &mut dyn Env, package_text: &str, case: &Case) -> Outcome {
    let real = case.mode == RunMode::Real;
    let lim = Limits::default();
    let mut stages = Vec::new();
    let mut counts: [Option<u32>; 7] = [Some(0); 7];
    let mut clip = Clipboard::new(case.clipboard_epoch, "old");
    // P19 X-P19-1: the wake reads the library's current policy revision (a host never wakes
    // under a revision it cached from an earlier task).
    let rev = env.policy_revision();
    let mut policy = Policy { revision: rev, paused: case.paused, excluded: false };
    let wake = Wake { id: "w1".into(), reason: Reason::User, source: "editor-A".into(), focus_epoch: 1, policy_revision: rev, clipboard_epoch: case.clipboard_epoch };
    let mut probe = [0u32; 3];
    let no_run = |stages: Vec<Stage>, counts, probe, clip, env: &mut dyn Env, end: &str| {
        let tape = env.take_tape();
        Outcome { stages, counts, probe, end: end.into(), error: None, delivery: "none", note: None, panel: None, items: Vec::new(), asks: 0, replies: 0, files: None, saved: Vec::new(), folder: Vec::new(), clipboard: clip, frames: Vec::new(), tape, late_bytes_discarded: 0, clean_eof: true, effects: Vec::new(), received: [0, 0], tool: None }
    };

    // 1. Input (P1/P2, I1/I2). A simulation uses the synthetic input and reads nothing real.
    let inp = if !real {
        for s in ["probe", "read", "publish"] { stages.push(st(s, "skipped", Json::str("simulation"))); }
        let payload = match case_payload(case) {
            Ok(p) => p,
            Err(c) => { stages.push(st("input", "refused", Json::str(c.as_str()))); return no_run(stages, counts, probe, clip, env, "noRun"); }
        };
        input::Input { origin: Origin::Selection, retention: Retention::Temporary, payload,
            binding: input::Binding { wake: wake.id.clone(), source: wake.source.clone(), focus_epoch: 1, policy_revision: rev, clipboard_epoch: case.clipboard_epoch, card: None } }
    } else {
        let (card_id, card_rev) = env.card_ref();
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
                Source::Card => input::from_card(&ports, &wake, card_id, card_rev, &policy, &lim).map_err(why),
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
    if let Err(c) = prepare_check(&pkg, case.platform) {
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
        return Outcome { stages, counts, probe, end: e.code.as_str().into(), error: Some(e), delivery: "none", note: None, panel: None, items: Vec::new(), asks: 0, replies: 0, files: None, saved: Vec::new(), folder: Vec::new(), clipboard: clip, frames, tape, late_bytes_discarded: late, clean_eof: clean, effects: Vec::new(), received: [0, 0], tool: None };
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
        // P4 F-12: the shared start step (cs_core::start): busy leaves the commit section,
        // waits outside the arbiter, re-checks and retries within the start's deadline.
        let budget = cs_core::start::StartBudget { cap_ms: case.start.cap_ms, earlier: (case.start.deadline_ms != u64::MAX).then_some(case.start.deadline_ms) };
        let mut via = StartVia { env: &mut *env, original: &original, mode: &mode, now: case.start.entered_at_ms, busy: 0, last: None };
        let report = cs_core::start::commit_start_within(&mut via, budget);
        let deadline = report.deadline;
        let last = via.last.take();
        let committed: Result<Started, StartErr> = match report.outcome {
            cs_core::start::StartOutcome::Started(s) => Ok(s),
            cs_core::start::StartOutcome::Uncertain(_) => Err(StartErr::Store(CommitError::Unknown)),
            // The store's own refusal keeps its detail; anything else the arbiter decided.
            cs_core::start::StartOutcome::NotStarted(c) => Err(match last { Some(e) if e != CommitError::Busy && e.code() == Some(c) => StartErr::Store(e), _ => StartErr::Arbiter(c) }),
        };
        if report.busy > 0 { stages.push(st("commit", "busy", Json::obj(vec![("attempts", Json::Int(report.attempts as i64)), ("busy", Json::Int(report.busy as i64)), ("deadline", Json::Int(deadline as i64))]))); }
        match committed {
            Ok(s) => {
                if matches!(s, Started::NewRecord(_)) { counts[2] = Some(1); }
                stages.push(st("commit", "done", why(&s)));
            }
            Err(e) => {
                let code = match &e { StartErr::Store(c) => { stages.push(st("commit", "refused", why(c))); c.code().unwrap_or(Code::StoreFailed) }
                    StartErr::Arbiter(c) => { stages.push(st("commit", "refused", why(c))); *c } };
                if code == Code::CommitUnknown { counts[1] = None; counts[2] = None; }
                let end = Some(WireError::new(code, Phase::Prepare));
                env.finish(end, "none");
                let (frames, late, clean) = env.take_frames();
                let tape = env.take_tape();
                return Outcome { stages, counts, probe, end: code.as_str().into(), error: end, delivery: "none", note: None, panel: None, items: Vec::new(), asks: 0, replies: 0, files: None, saved: Vec::new(), folder: Vec::new(), clipboard: clip, frames, tape, late_bytes_discarded: late, clean_eof: clean, effects: Vec::new(), received: [0, 0], tool: None };
            }
        }
    } else {
        stages.push(st("commit", "skipped", Json::str("simulation")));
    }

    let mut run = Run::new(case.run_ms as u64, 0);
    // External action rows the journal follows: (request, kind, anti-duplicate check value).
    let mut jrows: Vec<(String, &'static str, String)> = Vec::new();
    let start_settings_nonempty = settings.as_obj().map(|o| !o.is_empty()).unwrap_or(false);
    let run_id = env.run_id();
    // P18-02: no durable `delegated` stage, no delegation (the original stays saved; nothing
    // ran, so the session and recovery can both say so on evidence). STORE_FAILED/prepare.
    if real && !env.delegate() {
        stages.push(st("delegate", "refused", Json::obj(vec![("ruling", Json::str("P18-02")), ("stage", Json::str("delegated"))])));
        let end = Some(WireError::new(Code::StoreFailed, Phase::Prepare));
        env.finish(end, "none");
        let (frames, late, clean) = env.take_frames();
        let tape = env.take_tape();
        return Outcome { stages, counts, probe, end: Code::StoreFailed.as_str().into(), error: end, delivery: "none", note: None, panel: None, items: Vec::new(), asks: 0, replies: 0, files: None, saved: Vec::new(), folder: Vec::new(), clipboard: clip, frames, tape, late_bytes_discarded: late, clean_eof: clean, effects: Vec::new(), received: [0, 0], tool: None };
    }
    let start = Msg::Start { run_id: run_id.clone(), mode: case.mode.as_str().into(), platform: case.platform.into(), source: pkg.canonical.clone(),
        package_digest: pkg.digest.clone(), input: input::projection(&inp.payload), settings, max_calls: 8, run_ms: case.run_ms };
    env.start(start, &body_of(&pkg.canonical), ops_for(pkg.permissions()));
    counts[1] = Some(1);
    stages.push(st("start", "done", Json::obj(vec![("mode", Json::str(case.mode.as_str()))])));

    // 5. While the terminal frame is in flight.
    match &case.during {
        During::UserCopy(t) => { clip.user_copy(t); stages.push(st("during", "done", Json::obj(vec![("userCopy", Json::Int(clip.epoch as i64))]))); }
        During::Cancel => { run.cancel(1); stages.push(st("during", "done", Json::str("cancel"))); }
        During::Revoke => { policy = Policy { revision: rev + 1, paused: true, ..policy }; run.revoke(1); stages.push(st("during", "done", Json::str("revoke"))); }
        #[cfg(feature = "windows-content-debug")]
        During::ReviewCopy => {}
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
        policy_revision: rev, account_revision: 1, origin: inp.origin,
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
                "ui.progress" => {
                    // P9-01: the host's own K3 check; a bad call is never shown. Progress is
                    // not a question, so nothing waits on the user and the reply is null.
                    match k4::progress(&args) {
                        Err(ptr) => {
                            stages.push(st("progress", "refused", Json::obj(vec![("field", Json::str(&ptr)), ("why", Json::str("ARG_INVALID"))])));
                            run.reject_call(seq, Code::ArgInvalid, now);
                        }
                        Ok((step, total, label)) => {
                            assert!(run.call_local(seq, now) && run.local_done(seq, now), "the ledger takes the progress call");
                            stages.push(st("progress", "shown", Json::obj(vec![("label", Json::str(&label)), ("step", Json::Int(step)), ("total", Json::Int(total))])));
                            env.reply(seq, Json::Null);
                            replies += 1;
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
                            // S3: the page names what the service would receive (the scope being granted).
                            let mut scope: Vec<String> = auth.cats.iter().map(authz::cat_name).collect();
                            scope.sort();
                            stages.push(st("grant", "shown", Json::obj(vec![("op", Json::str("process.translate")),
                                ("scope", Json::Arr(scope.iter().map(Json::str).collect())), ("service", Json::str(&req.service))])));
                            if let Some(e) = case.confirm_event {
                                // P24-04: the open page is void; the user's late answer counts for nothing.
                                stages.push(st("grant", "void", Json::str(e.name())));
                                if let Some(late) = answers.next() { stages.push(st("grant", "late", match late { Answer::Submit(j) => j.clone(), Answer::Cancel => Json::str("cancel") })); }
                                match e.code() { Code::Cancelled => run.cancel(now), Code::Revoked => run.revoke(now), c => run.fail(c, now) }
                                continue;
                            }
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
                            Behavior::NotTaken => panic!("the not-taken branch is for sends only (P4 F-11c)"),
                        }
                        continue;
                    }
                    if !gate(env, &mut run, &mut stages, &q, "process.translate", &req.digest(), now) { continue; }
                    assert!(run.delegate(&q, now, Handover::Taken));
                    jsync(env, &run, &jrows); // pending (already durable)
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
                        ServiceOutcome::NotTaken => unreachable!("the translate adapter has no not-taken branch (P4 F-11c is send-only)"),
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
                    if let Some(e) = case.confirm_event {
                        stages.push(st("preview", "void", Json::str(e.name())));
                        match e.code() { Code::Cancelled => run.cancel(now), Code::Revoked => run.revoke(now), c => run.fail(c, now) }
                        // The old button stays on screen for a moment: a click on it confirms nothing.
                        if let Some(PreviewAct::Confirm | PreviewAct::DoubleConfirm) = previews.next() {
                            assert!(!run.confirm(&q, now), "a voided preview cannot be confirmed");
                            stages.push(st("preview", "late", Json::str(&q)));
                        }
                        jsync(env, &run, &jrows);
                        continue;
                    }
                    // Every preview an edit replaced; a click on any of them is void (P24-03).
                    let mut stale: Vec<String> = Vec::new();
                    // The preview stays until confirmed, cancelled, refused or expired.
                    while !run.ended() {
                        now += 1;
                        let act = previews.next().unwrap_or_else(|| panic!("case {} has no action for preview {q}", case.name));
                        match act {
                            PreviewAct::Cancel => { run.cancel_preview(&q, now); stages.push(st("preview", "cancelled", Json::str(&q))); }
                            PreviewAct::Deny => { run.deny_preview(&q, now); stages.push(st("preview", "denied", Json::str(&q))); }
                            PreviewAct::Expire => { run.reach_deadline(); stages.push(st("preview", "expired", Json::str(&q))); }
                            PreviewAct::StaleConfirm => {
                                assert!(!stale.is_empty(), "a replaced preview");
                                for old in &stale {
                                    assert!(!run.confirm(old, now), "a replaced preview cannot be confirmed");
                                    stages.push(st("preview", "stale", Json::str(old)));
                                }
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
                                        stale.push(q.clone());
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
                                    // The pending intent is durable before the handover (C5 "委托前"); the
                                    // adapter's answer then says whether it took the request.
                                    if !gate(env, &mut run, &mut stages, &q, "mail.send", &mail.digest(), now) { continue; }
                                    let outcome = env.mail(&mail, &account);
                                    if outcome == ServiceOutcome::NotTaken {
                                        // P4 F-11c: proven not taken. The row is notSubmitted, nothing was
                                        // delegated, and the call settles at once (no wait for runMs).
                                        assert!(run.delegate(&q, now, Handover::NotTaken));
                                        if *act == PreviewAct::DoubleConfirm { assert!(!run.delegate(&q, now, Handover::Taken), "a not-taken row is never handed over again"); }
                                        jsync(env, &run, &jrows); // pending -> notSubmitted
                                        stages.push(st("send", "notTaken", Json::obj(vec![("request", Json::str(&q)), ("submitted", Json::Bool(false))])));
                                        // Before F-11c the run waited for its own deadline; keep that path
                                        // explicit so a regression shows up as TIMEOUT, never as a hang.
                                        if !run.ended() { run.reach_deadline(); }
                                        continue;
                                    }
                                    assert!(run.delegate(&q, now, Handover::Taken));
                                    if *act == PreviewAct::DoubleConfirm { assert!(!run.delegate(&q, now, Handover::Taken), "one handover per confirmation"); }
                                    jsync(env, &run, &jrows); // pending (already durable)
                                    match outcome {
                                        ServiceOutcome::Done(()) => { run.accepted(&q, now); true }
                                        ServiceOutcome::Refused => { run.service_refused(&q, now, false); false }
                                        ServiceOutcome::NoAnswer => { run.service_lost(&q, now); stages.push(st("send", "lost", Json::str(&q))); continue; }
                                        ServiceOutcome::NotTaken => unreachable!(),
                                    }
                                };
                                if !ok {
                                    // Clearly rejected: never retried, and not catchable by the script.
                                    if !run.ended() { run.fail(Code::SendRejected, now); }
                                    stages.push(st("send", if real { "rejected" } else { "simulated" }, Json::obj(vec![("rejected", Json::Bool(true)), ("request", Json::str(&q))])));
                                    continue;
                                }
                                let reference = env.issue_ref();
                                let value = receipts.issue(Receipt { reference, run: run_id.clone(), request: q.clone(), mode: receipt_mode, payload: mail.digest() });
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
                    if !gate(env, &mut run, &mut stages, &t, "local.exec", &req.digest(), now) { continue; }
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
                            policy_revision: rev, target: None, registered_ms: 2 };
                        let cur = env.policy_now();
                        let facts = Facts { policy_revision: if cur != rev { cur } else { policy.revision }, paused: policy.paused, user_acted: false, events_missed: false, now_ms: 2 };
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
                if receipts.check_result(&v, &run_id, receipt_mode) {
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
                    } else if policy.revision != rev || env.policy_now() != rev || (policy.paused && inp.retention != Retention::Temporary) {
                        stages.push(st("deliver", "done", Json::str("Revoked")));
                        run.revoke(now);
                    } else {
                        // C5: the system dialog, then handover to the save proxy, which never overwrites.
                        let mut save = Save::register(now, case.run_ms as u64);
                        // The names the user picks in turn; the dialog opens again after a taken one.
                        let picks: Vec<Option<String>> = match &case.save {
                            SaveChoice::Cancel => vec![None],
                            SaveChoice::Save => vec![Some(name.clone())],
                            SaveChoice::Pick(p) => p.clone(),
                        };
                        let mut picks = picks.into_iter();
                        let mut first_pick = true;
                        let save_check = sha256_hex(encode(&file).as_bytes());
                        let mut save_intent = false;
                        loop {
                            let Some(Some(name)) = picks.next() else { save.cancel_dialog(now); break };
                            if order.is_some() && first_pick {
                                if let Some(Replace { at: ReplaceAt::InSaveDialog, index }) = case.replace { env.replace_source(index); }
                            }
                            first_pick = false;
                            save.choose(now);
                            // C5 "冲突重选": a name already in the folder sends the user back to
                            // the dialog; nothing is handed over and nothing is overwritten.
                            if env.save_target_exists(&name) {
                                stages.push(st("dialog", "conflict", Json::str(&name)));
                                save.conflict(now);
                                continue;
                            }
                            // The host rechecks the original occurrences before handing over.
                            let changed = order.is_some() && env.sources_changed();
                            if changed { save.input_replaced(now); }
                            // P17-05 (C5 另存): the save's intent is made durable before the product
                            // goes to the proxy. Refused: a disk failure proven before handover
                            // (STORE_FAILED/deliver, notSubmitted, 0 handoffs, 0 files).
                            if !changed && !save.ended() {
                                let w = env.intent(SAVE_REQ, "file.save", &save_check);
                                if !w.proceeds() {
                                    stages.push(st("intent", "refused", Json::obj(vec![("request", Json::str(SAVE_REQ)), ("ruling", Json::str("P17-05")), ("write", Json::str(w.as_str()))])));
                                    save.disk_failed(now, output::DiskFail::BeforeHandover);
                                    break;
                                }
                                save_intent = w != IntentWrite::NotJournaled;
                            }
                            save.handover(now, Handover::Taken);
                            if save.handoffs == Some(1) {
                                saved.push(env.save_file(&file, &name));
                                save.written(now);
                            }
                            break;
                        }
                        // P8-04: the user closes the result window; only the pickup entry goes.
                        if case.close_result {
                            save.lease_lost(now);
                            stages.push(st("result", "closed", Json::obj(vec![("pickup", Json::Bool(save.reclaim))])));
                        }
                        if save_intent { env.journal(JEvent::Action { request: SAVE_REQ.into(), kind: "file.save", check: save_check.clone(), state: save.effect }); }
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
                        // P23-06: the bound target is the one at the start; what the user did since
                        // is applied to the live copy the adapter would see at delivery.
                        let bound = case.target.as_ref().filter(|_| out == Output::ReplaceText && inp.origin == Origin::Selection);
                        let mut live_target = bound.map(TargetCase::after_change);
                        let plan = Plan { output: out, temporary: inp.retention == Retention::Temporary, origin: inp.origin, clipboard_epoch: case.clipboard_epoch,
                            policy_revision: rev, target: bound.map(|t| t.target.clone()), registered_ms: 2 };
                        let cur = env.policy_now();
                        #[cfg(feature = "windows-content-debug")]
                        let user_acted = case.during == During::ReviewCopy && out == Output::CopyText;
                        #[cfg(not(feature = "windows-content-debug"))]
                        let user_acted = false;
                        let facts = Facts { policy_revision: if cur != rev { cur } else { policy.revision }, paused: policy.paused, user_acted, events_missed: false, now_ms: 2 };
                        // P17-05 (C5 写回): replacing text in another app's document is a constrained
                        // action: its intent is made durable right before the one write; refused,
                        // nothing is written and the result stays in the window. A clipboard copy
                        // is neither gated nor journaled (as in P14): the user can undo it and its
                        // epoch is the session's own evidence (P18-02 keeps that fact).
                        let replace = out == Output::ReplaceText;
                        let wkind: &'static str = if replace { "text.replace" } else { "text.copy" };
                        let wcheck = sha256_hex(text.as_bytes());
                        let mut wrote: Option<IntentWrite> = None;
                        let d = output::deliver_text_gated(&plan, &text, 1, &facts, &mut clip, live_target.as_mut(),
                            &mut || { if !replace { return true; } let w = env.intent(WRITEBACK_REQ, wkind, &wcheck); wrote = Some(w); w.proceeds() });
                        if let Some(t) = &live_target {
                            stages.push(st("target", "after", Json::obj(vec![("range", Json::Arr(vec![Json::Int(t.range.0 as i64), Json::Int(t.range.1 as i64)])), ("text", Json::str(&t.text))])));
                        }
                        match wrote {
                            Some(w) if !w.proceeds() => stages.push(st("intent", "refused", Json::obj(vec![("request", Json::str(WRITEBACK_REQ)), ("ruling", Json::str("P17-05")), ("write", Json::str(w.as_str()))]))),
                            Some(IntentWrite::NotJournaled) | None => {}
                            Some(_) => if let Some(e) = d.effect() { env.journal(JEvent::Action { request: WRITEBACK_REQ.into(), kind: wkind, check: wcheck.clone(), state: e }); },
                        }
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
    Outcome { stages, counts, probe, end: run.end_str(), error, delivery: run.delivery, note, panel, items, asks, replies, files, saved, folder: env.folder(), clipboard: clip, frames, tape, late_bytes_discarded: late, clean_eof: clean, effects, received, tool }
}

/// P17: the handover gate. The intent (`pending`) must be durable, then the arbiter's
/// recheck must let the handover win. On false the run has ended and nothing was handed over
/// (the in-memory row is notSubmitted; a durable pending row becomes notSubmitted at jsync).
fn gate(env: &mut dyn Env, run: &mut Run, stages: &mut Vec<Stage>, q: &str, kind: &'static str, check: &str, now: u64) -> bool {
    let w = env.intent(q, kind, check);
    // P20-02: the wait for the write lock ended before anything was written or handed over.
    if w == IntentWrite::Deadline {
        stages.push(st("intent", "deadline", Json::obj(vec![("request", Json::str(q))])));
        run.reach_deadline();
        return false;
    }
    if let IntentWrite::Lost(code) = w {
        stages.push(st("handover", "lost", Json::obj(vec![("code", Json::str(code.as_str())), ("request", Json::str(q)), ("whileWaiting", Json::Bool(true))])));
        match code { Code::Cancelled => run.cancel(now), Code::Revoked => run.revoke(now), c => run.fail(c, now) }
        return false;
    }
    if !w.proceeds() {
        // E-P17-1: wire 1 has no call-phase code for this; the host ends the run with
        // STORE_FAILED/call on its own record only (see Live::finish) and never hands over.
        stages.push(st("intent", "refused", Json::obj(vec![("request", Json::str(q)), ("ruling", Json::str("E-P17-1")), ("write", Json::str(w.as_str()))])));
        run.fail_in(Code::StoreFailed, Phase::Call, now);
        return false;
    }
    if let Err(code) = env.handover_recheck(now) {
        stages.push(st("handover", "lost", Json::obj(vec![("code", Json::str(code.as_str())), ("request", Json::str(q))])));
        match code { Code::Cancelled => run.cancel(now), Code::Revoked => run.revoke(now), c => run.fail(c, now) }
        return false;
    }
    true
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
    // P6-01: with CS_BOUNDARY=child, the same case also runs with J as a real child process.
    boundary::check(prefix, package_text, case, &q);
    q
}

/// Kept for existing callers: the same as [`on_engines`].
pub fn on_both_engines(package_text: &str, case: &Case, prefix: &str) -> Outcome { on_engines(package_text, case, prefix) }
