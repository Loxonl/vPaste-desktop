//! `cs-executor --run-id <32 hex> --build <id> [--fault <hook>] [--wire 1|1.1]`  |  `cs-executor --wire-versions`
//! The executor J for exactly one run (P3-02). stdin: host frames; stdout: J frames;
//! stderr: one diagnostic line per event, without bodies, inputs, settings or results.

use cs_executor::{exit, Fault, FinishWatch, Out, Session};
use std::io::{Read, Write};
use std::sync::mpsc;

fn main() { std::process::exit(run()); }

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let pid = std::process::id();
    let diag = |s: &str| { let _ = writeln!(std::io::stderr(), "cs-executor pid={pid} {s}"); };
    // P49: an explicit capability query for pairing; never part of a run.
    if args.iter().any(|a| a == "--wire-versions") { println!("{}", cs_executor::WIRE_VERSIONS); return 0; }
    let wire = match arg(&args, "--wire").as_deref() { None | Some("1") => cs_contract::errors::WireVer::V1, Some("1.1") => cs_contract::errors::WireVer::V11Lab, Some(_) => { diag("unknown wire version"); return exit::USAGE; } };
    let (Some(run_id), Some(build)) = (arg(&args, "--run-id"), arg(&args, "--build")) else { diag("usage: --run-id <id> --build <id> [--fault <hook>]"); return exit::USAGE; };
    let fault = match arg(&args, "--fault") { None => Fault::None, Some(f) => match Fault::parse(&f) { Some(f) => f, None => { diag("unknown fault hook"); return exit::USAGE; } } };
    diag(&format!("start engine={} fault={fault:?} wire={}", engine_name(), wire.as_str()));
    let mut session = Session::with_wire(engine(), &run_id, &build, fault, wire);
    let canceller = session.canceller();

    // Reader thread: forwards host bytes and interrupts the engine at finish or EOF.
    let (tx, rx) = mpsc::channel::<Option<Vec<u8>>>();
    std::thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut watch = FinishWatch::default();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match stdin.read(&mut buf) {
                Ok(0) | Err(_) => { canceller.cancel(); let _ = tx.send(None); return; }
                Ok(n) => {
                    if watch.saw_finish(&buf[..n]) { canceller.cancel(); }
                    if tx.send(Some(buf[..n].to_vec())).is_err() { return; }
                }
            }
        }
    });

    let mut stdout = std::io::stdout().lock();
    let mut flushed = 0;
    let code = loop {
        let outs = match rx.recv() {
            Ok(Some(chunk)) => session.on_bytes(&chunk),
            Ok(None) | Err(_) => break session.on_eof(),
        };
        let mut done = None;
        for o in outs {
            match o {
                Out::Write(b) => { if stdout.write_all(&b).and_then(|_| stdout.flush()).is_err() { done = Some(exit::HOST_GONE); break; } }
                Out::Exit(c) => { done = Some(c); break; }
            }
        }
        for line in &session.diag[flushed..] { diag(line); }
        flushed = session.diag.len();
        if let Some(c) = done { break c; }
    };
    for line in &session.diag[flushed..] { diag(line); }
    diag(&format!("exit code={code}"));
    code
}


fn engine() -> cs_engine::quickjs::QuickJs { cs_engine::quickjs::QuickJs::new(cs_engine::Limits::default()) }

fn engine_name() -> &'static str { "quickjs-ng" }
