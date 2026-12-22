//! P3-02: where the executor J runs. `InProc` keeps J in the test process (unit path, and the
//! P2 evidence path); `Child` runs J as its own process, one per run, and talks wire 1 over
//! the child's stdin/stdout. Both use the same J session code (cs-executor), so the frames
//! must be byte-identical; only the boundary differs.
//!
//! Lockstep model shared by both: after the host sends a frame, it waits for J's next frame
//! (the frame "in flight"). That wait is the reproducible synchronisation point; no sleeps.
//! A child that sends nothing within the host's window is `Silent`; one that closes is `Lost`.

use cs_contract::json::Json;
use cs_engine::Backend;
use cs_executor::{Fault, Out, Session};
use std::io::{Read, Write};
use std::process::{Child as Proc, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// J's next observable act after a host frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Exactly one complete frame (or, from a broken child, the bytes that would be one).
    Frame(Vec<u8>),
    /// Nothing within the host's window; J may still be alive.
    Silent,
    /// J's side closed. Carries any trailing bytes that never formed a complete frame.
    Lost(Vec<u8>),
}

/// What the host learnt while ending the run.
#[derive(Debug, Clone, Default)]
pub struct Ended { pub extra: Vec<u8>, pub clean: bool }

pub trait ExecSide {
    /// Host hello; J's answer within the handshake window.
    fn hello(&mut self, frame: &[u8], window: Duration) -> Next;
    /// Host start, reply or error; J's next frame within `window`.
    fn send(&mut self, frame: &[u8], window: Duration) -> Next;
    /// As `send`, calling `written` once the frame has been handed to J and before waiting
    /// for its answer (a test sync point, P3-04). In process there is no gap: called first.
    fn send_then(&mut self, frame: &[u8], window: Duration, written: &mut dyn FnMut()) -> Next { written(); self.send(frame, window) }
    /// Host finish (None if J is already gone): returns bytes J still sent, and whether the
    /// connection then closed cleanly. Releases J's resources (process reaped).
    fn finish(&mut self, frame: Option<&[u8]>) -> Ended;
    /// Evidence about the boundary (mode, pids, exit status, diagnostics).
    fn evidence(&self) -> Json;
    /// The run id this executor was started with (P16-02: one executor per run id).
    fn run_id(&self) -> &str;
}

// ---------------------------------------------------------------- in process

pub struct InProc<B: Backend> { session: Session<B>, gone: bool, run_id: String }

impl<B: Backend> InProc<B> {
    pub fn new(backend: B, run_id: &str, build: &str) -> Self { InProc { session: Session::new(backend, run_id, build, Fault::None), gone: false, run_id: run_id.into() } }
    fn step(&mut self, frame: &[u8]) -> Next {
        let outs = self.session.on_bytes(frame);
        let mut next = Next::Silent;
        for o in outs {
            match o {
                Out::Write(b) => { assert_eq!(next, Next::Silent, "J sends at most one frame per host frame"); next = Next::Frame(b); }
                Out::Exit(_) => { self.gone = true; if next == Next::Silent { next = Next::Lost(Vec::new()); } }
            }
        }
        next
    }
}

impl<B: Backend> ExecSide for InProc<B> {
    fn hello(&mut self, frame: &[u8], _window: Duration) -> Next { self.step(frame) }
    fn send(&mut self, frame: &[u8], _window: Duration) -> Next { self.step(frame) }
    fn finish(&mut self, frame: Option<&[u8]>) -> Ended {
        if let Some(f) = frame { if !self.gone { let outs = self.session.on_bytes(f); assert!(outs.iter().all(|o| matches!(o, Out::Exit(_))), "J sends nothing after finish"); } }
        Ended { extra: Vec::new(), clean: true }
    }
    fn evidence(&self) -> Json { Json::obj(vec![("mode", Json::str("inProcess"))]) }
    fn run_id(&self) -> &str { &self.run_id }
}

// ---------------------------------------------------------------- child process

enum Chunk { Data(Vec<u8>), Eof }

/// How long the host waits for J to close after finish before killing it.
pub const REAP_MS: u64 = 5_000;

/// A record of one boundary event, for traces (content-free: kinds, sizes, pids, statuses).
#[derive(Debug, Clone)]
pub struct TraceEvent { pub at_ms: u128, pub at_us: u128, pub what: String }

pub struct Child {
    run_id: String,
    proc: Option<Arc<Mutex<Proc>>>,
    stdin: Option<ChildStdin>,
    rx: Option<Receiver<Chunk>>,
    buf: Vec<u8>,
    eof: bool,
    pub child_pid: Option<u32>,
    pub host_pid: u32,
    pub spawn_error: Option<String>,
    pub status: Option<ExitStatus>,
    pub killed: bool,
    stderr: Arc<Mutex<Vec<String>>>,
    err_thread: Option<std::thread::JoinHandle<()>>,
    t0: Instant,
    pub trace: Vec<TraceEvent>,
}

impl Child {
    /// A fault hook can interrupt only this unreaped executor. try_wait caches
    /// its status for the normal reaper, including the Unix signal evidence.
    #[cfg(feature = "lab-faults")]
    pub fn interrupt_for_test(&self) -> impl Fn() -> std::io::Result<ExitStatus> {
        let proc = Arc::downgrade(self.proc.as_ref().expect("spawned executor"));
        move || {
            let proc = proc.upgrade().ok_or_else(|| std::io::Error::other("executor already reaped"))?;
            let mut child = proc.lock().unwrap();
            if child.try_wait()?.is_some() { return Err(std::io::Error::other("executor already exited")); }
            child.kill()?;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(status) = child.try_wait()? { return Ok(status); }
                if Instant::now() >= deadline { return Err(std::io::ErrorKind::TimedOut.into()); }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    /// Starts `exe --run-id <run_id> --build <build> [--fault f]` with a clean environment.
    /// A failed spawn is recorded, never replaced by an in-process executor.
    pub fn spawn(exe: &std::path::Path, run_id: &str, build: &str, fault: Option<&str>) -> Child { Self::spawn_args(exe, run_id, build, fault, &[]) }
    /// P49: as `spawn`, with extra arguments (`--wire 1.1` after a confirmed pairing).
    pub fn spawn_args(exe: &std::path::Path, run_id: &str, build: &str, fault: Option<&str>, extra: &[&str]) -> Child {
        let mut c = Child { run_id: run_id.into(), proc: None, stdin: None, rx: None, buf: Vec::new(), eof: false, child_pid: None, host_pid: std::process::id(),
            spawn_error: None, status: None, killed: false, stderr: Arc::new(Mutex::new(Vec::new())), err_thread: None, t0: Instant::now(), trace: Vec::new() };
        let mut cmd = Command::new(exe);
        #[cfg(all(windows, feature = "windows-content-debug", debug_assertions))]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW for the GUI host's pipe-only child.
        }
        cmd.args(["--run-id", run_id, "--build", build]).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(f) = fault { cmd.args(["--fault", f]); }
        cmd.args(extra);
        match cmd.spawn() {
            Err(e) => { c.spawn_error = Some(format!("{:?}", e.kind())); c.eof = true; c.note(format!("spawn failed kind={:?}", e.kind())); }
            Ok(mut p) => {
                c.child_pid = Some(p.id());
                c.note(format!("spawn hostPid={} childPid={}", c.host_pid, p.id()));
                c.stdin = p.stdin.take();
                let mut out = p.stdout.take().unwrap();
                let (tx, rx) = channel();
                std::thread::spawn(move || {
                    let mut b = vec![0u8; 64 * 1024];
                    loop {
                        match out.read(&mut b) {
                            Ok(0) | Err(_) => { let _ = tx.send(Chunk::Eof); return; }
                            Ok(n) => { if tx.send(Chunk::Data(b[..n].to_vec())).is_err() { return; } }
                        }
                    }
                });
                let mut err = p.stderr.take().unwrap();
                let lines = c.stderr.clone();
                c.err_thread = Some(std::thread::spawn(move || {
                    let mut s = String::new();
                    let _ = err.read_to_string(&mut s);
                    lines.lock().unwrap().extend(s.lines().map(String::from));
                }));
                c.rx = Some(rx);
                c.proc = Some(Arc::new(Mutex::new(p)));
            }
        }
        c
    }

    /// Reaps a child the run never addressed (the host decided `noRun` before any frame).
    /// Drop would reap it too; calling this first makes the exit status part of the evidence.
    pub fn close_unused(&mut self) { if self.proc.is_some() { self.note("closed: host sent nothing".into()); self.reap(); } }

    fn note(&mut self, what: String) { { let e = self.t0.elapsed(); self.trace.push(TraceEvent { at_ms: e.as_millis(), at_us: e.as_micros(), what }); } }

    /// Diagnostics the child wrote to stderr (kinds, sizes, reasons).
    pub fn diagnostics(&self) -> Vec<String> { self.stderr.lock().unwrap().clone() }

    fn write(&mut self, frame: &[u8]) {
        let kind = kind_of(frame);
        let ok = match self.stdin.as_mut() { Some(s) => s.write_all(frame).and_then(|_| s.flush()).is_ok(), None => false };
        self.note(format!("H->J kind={kind} bytes={} {}", frame.len(), if ok { "written" } else { "not written (J side closed)" }));
    }

    /// One complete frame from the child's stdout, waiting at most `window`.
    fn next_frame(&mut self, window: Duration) -> Next {
        let deadline = Instant::now() + window;
        loop {
            if self.buf.len() >= 4 {
                let n = u32::from_be_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
                // An impossible length is handed over as is; the host's decoder locks PROTOCOL_ERROR.
                if n == 0 || n > cs_wire::MAX_BODY { let b = std::mem::take(&mut self.buf); return self.got(b); }
                if self.buf.len() >= 4 + n { let rest = self.buf.split_off(4 + n); let b = std::mem::replace(&mut self.buf, rest); return self.got(b); }
            }
            if self.eof {
                let partial = std::mem::take(&mut self.buf);
                self.note(format!("J->H eof partialBytes={}", partial.len()));
                return Next::Lost(partial);
            }
            let Some(rx) = self.rx.as_ref() else { self.eof = true; continue; };
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Chunk::Data(d)) => self.buf.extend(d),
                Ok(Chunk::Eof) | Err(RecvTimeoutError::Disconnected) => self.eof = true,
                Err(RecvTimeoutError::Timeout) => { self.note(format!("J->H silent for {}ms", window.as_millis())); return Next::Silent; }
            }
        }
    }

    fn got(&mut self, b: Vec<u8>) -> Next { self.note(format!("J->H kind={} bytes={}", kind_of(&b), b.len())); Next::Frame(b) }

    /// Waits for the child to exit (it closes after finish or when its host stream ends),
    /// killing it after `REAP_MS`. Always reaps, so no zombie or orphan stays behind.
    fn reap(&mut self) {
        self.stdin = None; // EOF on J's stdin: the host has nothing more to say.
        let Some(proc) = self.proc.take() else { return };
        let mut p = proc.lock().unwrap();
        let deadline = Instant::now() + Duration::from_millis(REAP_MS);
        let status = loop {
            match p.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) if Instant::now() < deadline => {
                    // Wait on the stdout channel instead of sleeping: J closing stdout is the signal.
                    let open = match self.rx.as_ref().map(|rx| rx.recv_timeout(Duration::from_millis(20))) {
                        Some(Ok(Chunk::Data(d))) => { self.buf.extend(d); true }
                        Some(Err(std::sync::mpsc::RecvTimeoutError::Timeout)) => true,
                        _ => false,
                    };
                    // stdout is closed: J is on its way out; poll its exit status.
                    if !open { std::thread::sleep(Duration::from_millis(2)); }
                }
                _ => { let _ = p.kill(); self.killed = true; break p.wait().expect("reap after kill"); }
            }
        };
        // stderr ends when J has exited: join so the diagnostics are complete.
        if let Some(t) = self.err_thread.take() { let _ = t.join(); }
        self.note(format!("reaped childPid={} status={:?} killed={}", p.id(), status.code(), self.killed));
        self.status = Some(status);
    }
}

fn kind_of(frame: &[u8]) -> String {
    frame.get(4..).and_then(|b| cs_wire::decode_body(b).ok()).and_then(|v| v.get("kind").and_then(Json::as_str).map(String::from)).unwrap_or_else(|| "?".into())
}

impl ExecSide for Child {
    fn run_id(&self) -> &str { &self.run_id }
    fn hello(&mut self, frame: &[u8], window: Duration) -> Next { self.write(frame); self.next_frame(window) }
    fn send(&mut self, frame: &[u8], window: Duration) -> Next { self.write(frame); self.next_frame(window) }
    fn send_then(&mut self, frame: &[u8], window: Duration, written: &mut dyn FnMut()) -> Next { self.write(frame); written(); self.next_frame(window) }
    fn finish(&mut self, frame: Option<&[u8]>) -> Ended {
        if let Some(f) = frame { self.write(f); }
        self.reap();
        // Whatever J still wrote is late: collect it all (the stream is closed once reaped).
        let mut extra = std::mem::take(&mut self.buf);
        if let Some(rx) = self.rx.take() {
            while let Ok(c) = rx.recv_timeout(Duration::from_millis(REAP_MS)) {
                match c { Chunk::Data(d) => extra.extend(d), Chunk::Eof => break }
            }
        }
        if !extra.is_empty() { self.note(format!("J->H late bytes={}", extra.len())); }
        let clean = frame.is_some() && !self.killed && self.status.map(|s| s.code() == Some(cs_executor::exit::FINISHED)).unwrap_or(false);
        Ended { extra, clean }
    }
    fn evidence(&self) -> Json {
        Json::obj(vec![
            ("mode", Json::str("childProcess")),
            ("hostPid", Json::Int(self.host_pid as i64)),
            ("childPid", self.child_pid.map(|p| Json::Int(p as i64)).unwrap_or(Json::Null)),
            ("spawnError", self.spawn_error.as_deref().map(Json::str).unwrap_or(Json::Null)),
            ("exit", self.status.and_then(|s| s.code()).map(|c| Json::Int(c as i64)).unwrap_or(Json::Null)),
            ("signal", self.status.map(|s| signal_of(&s)).unwrap_or(Json::Null)),
            ("killed", Json::Bool(self.killed)),
        ])
    }
}

#[cfg(unix)]
fn signal_of(s: &ExitStatus) -> Json { use std::os::unix::process::ExitStatusExt; s.signal().map(|n| Json::Int(n as i64)).unwrap_or(Json::Null) }
#[cfg(not(unix))]
fn signal_of(_: &ExitStatus) -> Json { Json::Null }

impl Drop for Child {
    fn drop(&mut self) { if self.proc.is_some() { self.reap(); } }
}
