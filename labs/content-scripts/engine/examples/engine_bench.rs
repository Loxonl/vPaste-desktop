//! PR4 engine comparison (lab only). One binary per feature set, so the release size of each
//! engine can be read against a no-engine baseline built from this same file.
//!
//! Usage (each mode in its own process, so RSS belongs to one engine only):
//!   engine_bench none                     baseline: same JSON work, no engine
//!   engine_bench cold  <quickjs|v8>       first engine (platform init included) + first trim, one line
//!   engine_bench speed <quickjs|v8> <n>   warm create / single trim P50 P95 per input size, K5 set
//!   engine_bench mem   <quickjs|v8>       VmRSS / VmHWM at fixed points, same sample set
//!   engine_bench life  <quickjs|v8> <n>   phase 2 D2: RSS over n back-to-back runs, host cancel lag,
//!                                         engine destroy time, the next run after each failure kind
//! All output is one JSON object per line on stdout.
use cs_contract::json::{self, Json};
#[allow(unused_imports)]
use std::time::{Duration, Instant};

fn text_input(s: &str) -> Json { Json::obj(vec![("kind", Json::str("text")), ("text", Json::str(s))]) }
fn empty() -> Json { Json::obj(Vec::<(&str, Json)>::new()) }
const TRIM: &str = "async function run(ctx) {\n  return { type: \"text\", text: ctx.input.text.trim() };\n}\n";

fn status_kb(key: &str) -> i64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(-1)
}
fn rss() -> Json { Json::obj(vec![("rssKb", Json::Int(status_kb("VmRSS:"))), ("hwmKb", Json::Int(status_kb("VmHWM:")))]) }

fn pct(v: &mut Vec<u128>, p: f64) -> i64 {
    v.sort();
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i] as i64
}

fn sizes() -> Vec<(usize, String)> {
    [1024usize, 64 * 1024, 1 << 20, 4 << 20].iter().map(|&n| (n, "中文 English 👩‍💻\n".repeat(n / 24 + 1))).collect()
}

#[cfg(any(feature = "quickjs", feature = "v8"))]
mod with_engine {
    use super::*;
    use cs_contract::package::{import_text, StructuralOnly};
    use cs_engine::{ops_for, Backend, Limits, Runner, Step};

    fn canned(op: &str, args: &Json) -> Option<Json> {
        Some(match op {
            "process.translate" => Json::str("spring"),
            "ui.order" => args.clone(),
            "document.toPdf" | "image.transform" => Json::obj(vec![("ref", Json::str("55555555555555555555555555555555"))]),
            "ui.crop" => Json::obj(vec![("height", Json::Int(1)), ("width", Json::Int(2)), ("x", Json::Int(0)), ("y", Json::Int(3))]),
            "ui.ask" => Json::obj(vec![("recipient", Json::str("a@example.invalid"))]),
            "mail.send" => Json::obj(vec![("ref", Json::str("44444444444444444444444444444444"))]),
            _ => return None,
        })
    }

    pub fn drive<B: Backend>(b: B, src: &str, input: &Json, ops: &[&str]) -> Vec<Step> {
        let mut r = Runner::new(b, 10_000);
        let mut trace = Vec::new();
        let mut steps = r.start(src, input, &empty(), "windows", ops);
        loop {
            trace.extend(steps.iter().cloned());
            let Some(last) = steps.last().cloned() else { break };
            match last {
                Step::Call { op, args } if steps.len() == 1 => {
                    steps = match canned(&op, &args) { Some(v) => r.reply(&v), None => r.service_failed() };
                }
                _ => break,
            }
        }
        trace
    }

    /// The six K5 samples with the inputs E06 uses.
    pub fn k5() -> Vec<(String, Json, Vec<&'static str>)> {
        let dir = cs_fixtures::design_dir();
        let inputs = [
            text_input("  a  b  "),
            text_input("春天"),
            Json::obj(vec![("kind", Json::str("files")), ("files", Json::Arr(vec![Json::obj(vec![("ref", Json::str("66666666666666666666666666666666"))])]))]),
            text_input("Ab"),
            Json::obj(vec![("kind", Json::str("image")), ("image", Json::obj(vec![("height", Json::Int(4)), ("mime", Json::str("image/png")), ("ref", Json::str("77777777777777777777777777777777")), ("width", Json::Int(2))]))]),
            text_input("周报"),
        ];
        cs_fixtures::k5_samples(&dir).iter().enumerate().map(|(i, raw)| {
            let p = import_text(raw, &StructuralOnly).unwrap();
            let ops = ops_for(p.permissions());
            (p.body.clone(), inputs[i].clone(), ops)
        }).collect()
    }

    pub trait Make { fn make(&self) -> Box<dyn FnMut(&str, &Json, &[&str]) -> Vec<Step>>; fn fresh_idle(&self) -> Box<dyn std::any::Any>; fn used(&self, e: &mut Box<dyn std::any::Any>) -> i64; }

    #[cfg(feature = "quickjs")]
    pub struct Q;
    #[cfg(feature = "quickjs")]
    impl Make for Q {
        fn make(&self) -> Box<dyn FnMut(&str, &Json, &[&str]) -> Vec<Step>> {
            Box::new(|s, i, o| drive(cs_engine::quickjs::QuickJs::new(Limits::default()), s, i, o))
        }
        fn fresh_idle(&self) -> Box<dyn std::any::Any> { Box::new(cs_engine::quickjs::QuickJs::new(Limits::default())) }
        fn used(&self, e: &mut Box<dyn std::any::Any>) -> i64 { e.downcast_ref::<cs_engine::quickjs::QuickJs>().map(|q| q.memory_used()).unwrap_or(-1) }
    }
    #[cfg(feature = "v8")]
    pub struct V;
    #[cfg(feature = "v8")]
    impl Make for V {
        fn make(&self) -> Box<dyn FnMut(&str, &Json, &[&str]) -> Vec<Step>> {
            Box::new(|s, i, o| drive(cs_engine::v8engine::V8::new(Limits::default()), s, i, o))
        }
        fn fresh_idle(&self) -> Box<dyn std::any::Any> { Box::new(cs_engine::v8engine::V8::new(Limits::default())) }
        fn used(&self, e: &mut Box<dyn std::any::Any>) -> i64 { e.downcast_mut::<cs_engine::v8engine::V8>().map(|v| v.heap_used() as i64).unwrap_or(-1) }
    }

    pub fn pick(name: &str) -> Box<dyn Make> {
        match name {
            #[cfg(feature = "quickjs")]
            "quickjs" => Box::new(Q),
            #[cfg(feature = "v8")]
            "v8" => Box::new(V),
            other => { eprintln!("engine {other} not built in"); std::process::exit(2) }
        }
    }

    fn ok(t: &[Step]) -> bool { matches!(t, [Step::Result(_)]) }

    pub fn cold(name: &str, t0: Instant) {
        let m = pick(name);
        let t = Instant::now();
        let mut e = m.fresh_idle(); // V8: includes the one-time platform init
        let create = t.elapsed().as_micros();
        drop(std::mem::replace(&mut e, Box::new(())));
        let t = Instant::now();
        let out = (m.make())(TRIM, &text_input("  a  b  "), &[]);
        let first = t.elapsed().as_micros();
        assert!(ok(&out), "{out:?}");
        println!("{}", json::encode_jcs(&Json::obj(vec![("mode", Json::str("cold")), ("engine", Json::str(name)),
            ("firstCreateMicros", Json::Int(create as i64)), ("firstTrimMicros", Json::Int(first as i64)),
            ("mainToFirstResultMicros", Json::Int(t0.elapsed().as_micros() as i64))])));
    }

    pub fn speed(name: &str, n: usize) {
        let m = pick(name);
        let _ = m.fresh_idle(); // warm: platform init out of the numbers
        let mut create = Vec::new();
        for _ in 0..n { let t = Instant::now(); let e = m.fresh_idle(); create.push(t.elapsed().as_micros()); drop(e); }
        let mut rows = vec![Json::obj(vec![("what", Json::str("create")), ("p50Micros", Json::Int(pct(&mut create, 0.5))), ("p95Micros", Json::Int(pct(&mut create, 0.95)))])];
        let mut run = m.make();
        for (n_bytes, s) in sizes() {
            let reps = if n_bytes >= 1 << 20 { (n / 5).max(10) } else { n };
            let input = text_input(&s);
            let mut v = Vec::new();
            for _ in 0..reps { let t = Instant::now(); let out = run(TRIM, &input, &[]); v.push(t.elapsed().as_micros()); assert!(ok(&out)); }
            rows.push(Json::obj(vec![("what", Json::str("trim")), ("inputBytes", Json::Int(s.len() as i64)), ("runs", Json::Int(reps as i64)),
                ("p50Micros", Json::Int(pct(&mut v, 0.5))), ("p95Micros", Json::Int(pct(&mut v, 0.95)))]));
        }
        let k5 = k5();
        let mut v = Vec::new();
        for _ in 0..n {
            let t = Instant::now();
            for (b, i, o) in &k5 { let _ = run(b, i, o); }
            v.push(t.elapsed().as_micros());
        }
        rows.push(Json::obj(vec![("what", Json::str("k5-set (6 samples, fresh engine each)")), ("runs", Json::Int(n as i64)),
            ("p50Micros", Json::Int(pct(&mut v, 0.5))), ("p95Micros", Json::Int(pct(&mut v, 0.95)))]));
        println!("{}", json::encode_jcs(&Json::obj(vec![("mode", Json::str("speed")), ("engine", Json::str(name)), ("rows", Json::Arr(rows))])));
    }

    /// Separate process: ten idle engines side by side (V8 isolates must drop newest first).
    pub fn idle10(name: &str) {
        let m = pick(name);
        let start = rss();
        let mut ten: Vec<_> = (0..10).map(|_| m.fresh_idle()).collect();
        let ten_rss = rss();
        let used = m.used(&mut ten[9]);
        while let Some(e) = ten.pop() { drop(e); }
        println!("{}", json::encode_jcs(&Json::obj(vec![("mode", Json::str("idle10")), ("engine", Json::str(name)),
            ("start", start), ("tenEnginesIdle", ten_rss), ("afterDropAll", rss()), ("engineReportedIdleBytesEach", Json::Int(used))])));
    }

    pub fn mem(name: &str) {
        let m = pick(name);
        let mut pts = vec![("start", rss())];
        let mut e = m.fresh_idle();
        pts.push(("oneEngineIdle", rss()));
        let used_idle = m.used(&mut e);
        drop(e);
        // Same sample set as the speed mode: trim at four sizes plus the K5 set.
        let mut run = m.make();
        for (_, s) in sizes() { let _ = run(TRIM, &text_input(&s), &[]); }
        for (b, i, o) in k5() { let _ = run(&b, &i, &o); }
        pts.push(("afterSampleSet", rss()));
        drop(run);
        pts.push(("afterDropAll", rss()));
        let mut o: Vec<(&str, Json)> = vec![("mode", Json::str("mem")), ("engine", Json::str(name)),
            ("engineReportedIdleBytes", Json::Int(used_idle))];
        o.extend(pts);
        println!("{}", json::encode_jcs(&Json::obj(o)));
    }

    /// Phase 2 D2: what a long session does to one process.
    pub fn life<B: Backend>(name: &str, new: impl Fn() -> B, n: usize) {
        use std::sync::{mpsc, Arc, Mutex};
        let input64 = text_input(&"中文 English 👩‍💻\n".repeat(64 * 1024 / 24 + 1));
        let input1m = text_input(&"中文 English 👩‍💻\n".repeat((1 << 20) / 24 + 1));
        // 1. Back-to-back runs, a fresh engine each (one engine per run, as the host does).
        let mut series = vec![Json::obj(vec![("runs", Json::Int(0)), ("rssKb", Json::Int(status_kb("VmRSS:")))])];
        let step = (n / 8).max(1);
        for k in 1..=n {
            let out = drive(new(), TRIM, &input64, &[]);
            assert!(ok(&out));
            if k % step == 0 || k == n { series.push(Json::obj(vec![("runs", Json::Int(k as i64)), ("rssKb", Json::Int(status_kb("VmRSS:")))])); }
        }
        // 2. Host cancel from another thread while the script spins.
        let mut lag = Vec::new();
        for _ in 0..30 {
            let b = new();
            let c = b.canceller();
            let at = Arc::new(Mutex::new(None::<Instant>));
            let (tx, rx) = mpsc::channel::<()>();
            let at2 = at.clone();
            let h = std::thread::spawn(move || { let _ = rx.recv(); std::thread::sleep(Duration::from_millis(20)); *at2.lock().unwrap() = Some(Instant::now()); c.cancel(); });
            let mut r = Runner::new(b, 10_000);
            tx.send(()).unwrap();
            let steps = r.start("async function run(ctx) { for (;;) {} }", &text_input("x"), &empty(), "windows", &[]);
            let back = Instant::now();
            h.join().unwrap();
            assert!(matches!(steps.as_slice(), [Step::Interrupted]), "{steps:?}");
            lag.push(back.duration_since(at.lock().unwrap().unwrap()).as_micros());
        }
        // 3. Destroying an engine after a run (small and 1 MiB input).
        let mut destroy = Vec::new();
        for (label, inp, reps) in [("after 64 KiB trim", &input64, 100usize), ("after 1 MiB trim", &input1m, 20)] {
            let mut v = Vec::new();
            for _ in 0..reps {
                let mut r = Runner::new(new(), 10_000);
                let out = r.start(TRIM, inp, &empty(), "windows", &[]);
                assert!(ok(&out));
                let t = Instant::now(); drop(r); v.push(t.elapsed().as_micros());
            }
            destroy.push(Json::obj(vec![("what", Json::str(label)), ("runs", Json::Int(reps as i64)), ("p50Micros", Json::Int(pct(&mut v, 0.5))), ("p95Micros", Json::Int(pct(&mut v, 0.95)))]));
        }
        // 4. The next run after each kind of failure: fresh engine, must be an ordinary result.
        let kinds: [(&str, &str, u64); 4] = [
            ("none (baseline)", TRIM, 10_000),
            ("heap cap", "async function run(ctx) { const a = []; for (;;) a.push(new Array(1e5).fill(1)); }", 10_000),
            ("deadline", "async function run(ctx) { for (;;) {} }", 50),
            ("script error", "async function run(ctx) { throw new Error('x'); }", 10_000),
        ];
        let mut after = Vec::new();
        for (label, src, ms) in kinds {
            let mut first = Vec::new(); let mut next = Vec::new(); let mut what = String::new();
            for _ in 0..20 {
                let t = Instant::now();
                let mut r = Runner::new(new(), ms);
                let out = r.start(src, &text_input("  a  "), &empty(), "windows", &[]);
                drop(r);
                first.push(t.elapsed().as_micros());
                what = format!("{:?}", out.last().map(|s| match s { Step::Result(_) => "Result", Step::Fail(_) => "Fail", Step::HeapLimit => "HeapLimit", Step::Interrupted => "Interrupted", _ => "other" }));
                let t = Instant::now();
                let out = drive(new(), TRIM, &text_input("  a  b  "), &[]);
                next.push(t.elapsed().as_micros());
                assert!(ok(&out), "{label}: next run {out:?}");
            }
            after.push(Json::obj(vec![("failure", Json::str(label)), ("step", Json::str(&what)), ("failingRunP50Micros", Json::Int(pct(&mut first, 0.5))),
                ("nextRunP50Micros", Json::Int(pct(&mut next, 0.5))), ("nextRunP95Micros", Json::Int(pct(&mut next, 0.95))), ("runs", Json::Int(20))]));
        }
        println!("{}", json::encode_jcs(&Json::obj(vec![("mode", Json::str("life")), ("engine", Json::str(name)),
            ("backToBack64KiB", Json::Arr(series)), ("hwmKb", Json::Int(status_kb("VmHWM:"))),
            ("cancelLagMicros", Json::obj(vec![("runs", Json::Int(30)), ("p50", Json::Int(pct(&mut lag.clone(), 0.5))), ("p95", Json::Int(pct(&mut lag.clone(), 0.95))), ("max", Json::Int(*lag.iter().max().unwrap() as i64))])),
            ("destroy", Json::Arr(destroy)), ("nextRunAfter", Json::Arr(after))])));
    }
}

fn baseline() {
    // Same JSON work as a trim run on the host side, without any engine.
    let mut total = 0usize;
    for (_, s) in sizes() { total += json::encode_jcs(&text_input(&s)).len(); }
    total += TRIM.len();
    println!("{}", json::encode_jcs(&Json::obj(vec![("mode", Json::str("none")), ("bytes", Json::Int(total as i64)), ("start", rss())])));
}

fn main() {
    let t0 = Instant::now();
    let a: Vec<String> = std::env::args().skip(1).collect();
    let _ = (&empty, &pct, &t0);
    match a.first().map(String::as_str) {
        #[cfg(any(feature = "quickjs", feature = "v8"))]
        Some("cold") => with_engine::cold(&a[1], t0),
        #[cfg(any(feature = "quickjs", feature = "v8"))]
        Some("speed") => with_engine::speed(&a[1], a.get(2).and_then(|n| n.parse().ok()).unwrap_or(100)),
        #[cfg(any(feature = "quickjs", feature = "v8"))]
        Some("mem") => with_engine::mem(&a[1]),
        #[cfg(feature = "quickjs")]
        Some("life") if a[1] == "quickjs" => with_engine::life("quickjs", || cs_engine::quickjs::QuickJs::new(cs_engine::Limits::default()), a.get(2).and_then(|n| n.parse().ok()).unwrap_or(1000)),
        #[cfg(feature = "v8")]
        Some("life") if a[1] == "v8" => with_engine::life("v8", || cs_engine::v8engine::V8::new(cs_engine::Limits::default()), a.get(2).and_then(|n| n.parse().ok()).unwrap_or(1000)),
        #[cfg(any(feature = "quickjs", feature = "v8"))]
        Some("idle10") => with_engine::idle10(&a[1]),
        _ => baseline(),
    }
}
