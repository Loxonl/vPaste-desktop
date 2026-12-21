//! P12-01: per-phase timing of one run without touching the run itself. `Timed` wraps any
//! `Env` and records when each host call began and ended (wall clock, microseconds since the
//! wrapper was made); `phases` turns those marks plus the executor's own frame trace into the
//! named phases of the work order. Nothing here changes what a run does or decides.
use super::*;
use std::time::Instant;

/// One host call: its name and when it began and ended, in microseconds since `t0`.
#[derive(Clone, Debug)]
pub struct Mark { pub call: &'static str, pub begin_us: u128, pub end_us: u128 }

pub struct Timed<'a> { pub inner: &'a mut dyn Env, pub t0: Instant, pub marks: Vec<Mark> }

impl<'a> Timed<'a> {
    pub fn new(inner: &'a mut dyn Env, t0: Instant) -> Self { Timed { inner, t0, marks: Vec::new() } }
    fn time<T>(&mut self, call: &'static str, f: impl FnOnce(&mut dyn Env) -> T) -> T {
        let b = self.t0.elapsed().as_micros();
        let r = f(&mut *self.inner);
        self.marks.push(Mark { call, begin_us: b, end_us: self.t0.elapsed().as_micros() });
        r
    }
    fn first(&self, call: &str) -> Option<&Mark> { self.marks.iter().find(|m| m.call == call) }
    fn last(&self, call: &str) -> Option<&Mark> { self.marks.iter().rev().find(|m| m.call == call) }
    fn total(&self, call: &str) -> u128 { self.marks.iter().filter(|m| m.call == call).map(|m| m.end_us - m.begin_us).sum() }

    /// The work order's phases for a finished run, in microseconds. `run_begin_us` is when
    /// run_case was entered and `run_end_us` when it returned, both on this wrapper's clock.
    /// None when the run did not reach every phase (refused, cancelled, crashed).
    pub fn phases(&self, run_begin_us: u128, run_end_us: u128) -> Option<Phases> {
        let hs = self.first("handshake")?;
        let commit = self.first("commit")?;
        let start = self.first("start")?;
        let collect = self.last("collect")?;
        let finish = self.last("finish")?;
        Some(Phases {
            prepare: hs.begin_us - run_begin_us,
            handshake: hs.end_us - hs.begin_us,
            commit: self.total("commit"),
            recheck: self.total("start_recheck") + self.total("start_marker") + self.total("start_wait"),
            js: collect.end_us - start.begin_us,
            validate_deliver: finish.begin_us - collect.end_us,
            finish: finish.end_us - finish.begin_us,
            tail: run_end_us.saturating_sub(finish.end_us),
            between: start.begin_us.saturating_sub(commit.end_us).saturating_sub(self.total("start_recheck") + self.total("start_marker")),
        })
    }
}

/// Host-visible phases of one run, microseconds. `prepare` is everything before the
/// handshake (input lock, click recheck, package import and checks, settings); the child
/// process starts in parallel with it. `js` runs from sending start to the terminal frame
/// (frame transfer, engine boot and the script). `validate_deliver` is the host's own
/// result check and simulated delivery. `tail` is the rest of run_case after finish.
#[derive(Clone, Copy, Debug, Default)]
pub struct Phases { pub prepare: u128, pub handshake: u128, pub commit: u128, pub recheck: u128, pub js: u128, pub validate_deliver: u128, pub finish: u128, pub tail: u128, pub between: u128 }

impl<'a> Env for Timed<'a> {
    fn journal(&mut self, e: JEvent) { self.time("journal", |x| x.journal(e)) }
    fn probe(&mut self) -> Fact<SourceIdentity> { self.time("probe", |x| x.probe()) }
    fn read(&mut self) -> Fact<InputPayload> { self.time("read", |x| x.read()) }
    fn publish(&mut self) -> Fact<()> { self.time("publish", |x| x.publish()) }
    fn read_card(&mut self) -> Fact<HistoryRecord> { self.time("read_card", |x| x.read_card()) }
    fn edit_card(&mut self) { self.time("edit_card", |x| x.edit_card()) }
    fn settings(&mut self, manifest: &Json) -> Result<Json, Blocked> { self.time("settings", |x| x.settings(manifest)) }
    fn handshake(&mut self) -> Result<(), WireError> { self.time("handshake", |x| x.handshake()) }
    fn commit(&mut self, original: &Original, mode: &Mode) -> Result<Started, CommitError> { self.time("commit", |x| x.commit(original, mode)) }
    fn start_recheck(&mut self, now: u64) -> Result<(), Code> { self.time("start_recheck", |x| x.start_recheck(now)) }
    fn start_wait(&mut self, busy: u32, now: u64, until: u64) { self.time("start_wait", |x| x.start_wait(busy, now, until)) }
    fn start_marker(&mut self) -> cs_core::start::Marker { self.time("start_marker", |x| x.start_marker()) }
    fn start(&mut self, start: Msg, body: &str, ops: Vec<&'static str>) { self.time("start", |x| x.start(start, body, ops)) }
    fn collect(&mut self) -> Terminal { self.time("collect", |x| x.collect()) }
    fn reply(&mut self, seq: i64, value: Json) { self.time("reply", |x| x.reply(seq, value)) }
    fn transform(&mut self, req: &Request, accepted: Option<Loss>) -> Result<Json, Refusal> { self.time("transform", |x| x.transform(req, accepted)) }
    fn save_file(&mut self, file: &Json, name: &str) -> SavedFile { self.time("save_file", |x| x.save_file(file, name)) }
    fn save_target_exists(&mut self, name: &str) -> bool { self.time("save_target_exists", |x| x.save_target_exists(name)) }
    fn folder(&mut self) -> Vec<(String, String)> { self.time("folder", |x| x.folder()) }
    fn to_pdf(&mut self, order: &Order, seq: &[usize], plan: Option<&cs_document::Plan>) -> Result<(Json, Json), Code> { self.time("to_pdf", |x| x.to_pdf(order, seq, plan)) }
    fn sources_changed(&mut self) -> bool { self.time("sources_changed", |x| x.sources_changed()) }
    fn replace_source(&mut self, i: usize) { self.time("replace_source", |x| x.replace_source(i)) }
    fn translate(&mut self, req: &TranslateRequest, credential: &str) -> ServiceOutcome<String> { self.time("translate", |x| x.translate(req, credential)) }
    fn mail(&mut self, req: &MailRequest, account: &str) -> ServiceOutcome<()> { self.time("mail", |x| x.mail(req, account)) }
    fn issue_ref(&mut self) -> String { self.time("issue_ref", |x| x.issue_ref()) }
    fn service_failed(&mut self, seq: i64) { self.time("service_failed", |x| x.service_failed(seq)) }
    fn received(&mut self) -> [u32; 2] { self.time("received", |x| x.received()) }
    fn tool(&mut self, req: &ExecRequest, fingerprint: &str) -> ToolScript { self.time("tool", |x| x.tool(req, fingerprint)) }
    fn tool_received(&mut self) -> u32 { self.time("tool_received", |x| x.tool_received()) }
    fn finish(&mut self, end: Option<WireError>, delivery: &str) { self.time("finish", |x| x.finish(end, delivery)) }
    fn take_tape(&mut self) -> Vec<Json> { self.time("take_tape", |x| x.take_tape()) }
    fn take_frames(&mut self) -> (Vec<FrameRec>, usize, bool) { self.time("take_frames", |x| x.take_frames()) }
}
