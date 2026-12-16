use crate::{strict_body, Backend, Canceller, Limits, Outcome, PRELUDE};
use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Once};
use std::time::Instant;

static INIT: Once = Once::new();

pub fn init_platform() {
    INIT.call_once(|| {
        let platform = v8::new_default_platform(0, false).make_shared();
        v8::V8::initialize_platform(platform);
        v8::V8::initialize();
    });
}

type Posts = Rc<RefCell<Vec<String>>>;

struct HeapGuard { handle: v8::IsolateHandle, hit: Arc<AtomicBool> }

unsafe extern "C" fn near_heap_limit(data: *mut c_void, current: usize, _initial: usize) -> usize {
    let g = &*(data as *const HeapGuard);
    g.hit.store(true, Ordering::SeqCst);
    g.handle.terminate_execution();
    // Give V8 room to unwind; execution is already terminating.
    current * 2
}

/// Field order is drop order: handles first, then the isolate, then the heap guard.
pub struct V8 {
    api: Option<(v8::Global<v8::Function>, v8::Global<v8::Function>)>,
    context: v8::Global<v8::Context>,
    isolate: v8::OwnedIsolate,
    heap_hit: Arc<AtomicBool>,
    /// Declared after `isolate`, so it is dropped after the isolate that may call it.
    _guard: Box<HeapGuard>,
    timed_out: Arc<AtomicBool>,
}

fn post_cb(scope: &mut v8::PinScope, args: v8::FunctionCallbackArguments, _rv: v8::ReturnValue) {
    let s = args.get(0).to_rust_string_lossy(scope);
    if let Some(p) = scope.get_slot::<Posts>() { p.borrow_mut().push(s); }
}

impl V8 {
    pub fn new(limits: Limits) -> Self {
        init_platform();
        let params = v8::CreateParams::default().heap_limits(0, limits.heap_bytes);
        let mut isolate = v8::Isolate::new(params);
        isolate.set_microtasks_policy(v8::MicrotasksPolicy::Explicit);
        isolate.set_slot::<Posts>(Rc::new(RefCell::new(Vec::new())));
        let heap_hit = Arc::new(AtomicBool::new(false));
        let guard = Box::new(HeapGuard { handle: isolate.thread_safe_handle(), hit: heap_hit.clone() });
        isolate.add_near_heap_limit_callback(near_heap_limit, &*guard as *const HeapGuard as *mut c_void);
        let context = {
            v8::scope!(let hs, &mut isolate);
            let ctx = v8::Context::new(hs, Default::default());
            v8::Global::new(hs, ctx)
        };
        V8 { isolate, context, api: None, heap_hit, _guard: guard, timed_out: Arc::new(AtomicBool::new(false)) }
    }

    pub fn heap_used(&mut self) -> usize { self.isolate.get_heap_statistics().used_heap_size() }

    /// Watchdog thread terminating execution at the deadline. Dropping the sender cancels it.
    fn watchdog(&self, deadline: Instant) -> mpsc::Sender<()> {
        let (tx, rx) = mpsc::channel::<()>();
        let handle = self.isolate.thread_safe_handle();
        let flag = self.timed_out.clone();
        std::thread::spawn(move || {
            let wait = deadline.saturating_duration_since(Instant::now());
            if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(wait) {
                flag.store(true, Ordering::SeqCst);
                handle.terminate_execution();
            }
        });
        tx
    }

    fn verdict(&self, ok: bool, what: &str) -> Option<Outcome> {
        if self.heap_hit.load(Ordering::SeqCst) { return Some(Outcome::HeapLimit); }
        if self.timed_out.load(Ordering::SeqCst) { return Some(Outcome::Interrupted); }
        if !ok { return Some(Outcome::Broken(what.into())); }
        None
    }

    fn take_posts(&mut self) -> Outcome {
        let p = self.isolate.get_slot::<Posts>().unwrap().clone();
        let v = std::mem::take(&mut *p.borrow_mut());
        Outcome::Posts(v)
    }
}

impl Drop for V8 {
    fn drop(&mut self) { self.api = None; }
}

impl Backend for V8 {
    fn name(&self) -> &'static str { "v8" }

    fn canceller(&self) -> Canceller {
        let (handle, flag) = (self.isolate.thread_safe_handle(), self.timed_out.clone());
        Canceller::new(move || { flag.store(true, Ordering::SeqCst); handle.terminate_execution(); })
    }

    fn boot(&mut self, body: &str, input: &str, settings: &str, platform: &str, ops: &str, deadline: Instant) -> Outcome {
        let wd = self.watchdog(deadline);
        let mut stage = "prelude";
        let ok = {
            let isolate = &mut self.isolate;
            v8::scope!(let hs, isolate);
            let ctx = v8::Local::new(hs, &self.context);
            let scope = &mut v8::ContextScope::new(hs, ctx);
            v8::tc_scope!(let tc, scope);
            let mut run = || -> Option<(v8::Global<v8::Function>, v8::Global<v8::Function>)> {
                let src = v8::String::new(tc, PRELUDE)?;
                let factory: v8::Local<v8::Function> = v8::Script::compile(tc, src, None)?.run(tc)?.try_into().ok()?;
                let post = v8::Function::new(tc, post_cb)?;
                let undef = v8::undefined(tc).into();
                let api: v8::Local<v8::Object> = factory.call(tc, undef, &[post.into()])?.try_into().ok()?;
                let k = v8::String::new(tc, "start")?;
                let start: v8::Local<v8::Function> = api.get(tc, k.into())?.try_into().ok()?;
                let k = v8::String::new(tc, "settle")?;
                let settle: v8::Local<v8::Function> = api.get(tc, k.into())?.try_into().ok()?;
                stage = "body";
                let b = v8::String::new(tc, &strict_body(body))?;
                v8::Script::compile(tc, b, None)?.run(tc)?;
                let global = ctx.global(tc);
                let k = v8::String::new(tc, "run")?;
                let runf: v8::Local<v8::Function> = global.get(tc, k.into())?.try_into().ok()?;
                ctx.set_allow_generation_from_strings(false);
                stage = "start";
                let a = [input, settings, platform, ops].map(|s| v8::String::new(tc, s).unwrap().into());
                start.call(tc, undef, &[a[0], a[1], a[2], a[3], runf.into()])?;
                stage = "jobs";
                tc.perform_microtask_checkpoint();
                if tc.has_caught() || tc.has_terminated() { return None; }
                Some((v8::Global::new(tc, start), v8::Global::new(tc, settle)))
            };
            let r = run();
            let ok = r.is_some();
            if let Some(api) = r { self.api = Some(api); }
            ok
        };
        drop(wd);
        if let Some(o) = self.verdict(ok, stage) { return o; }
        self.take_posts()
    }

    fn settle(&mut self, kind: &str, text: &str, deadline: Instant) -> Outcome {
        let wd = self.watchdog(deadline);
        let ok = {
            let isolate = &mut self.isolate;
            v8::scope!(let hs, isolate);
            let ctx = v8::Local::new(hs, &self.context);
            let scope = &mut v8::ContextScope::new(hs, ctx);
            v8::tc_scope!(let tc, scope);
            let f = v8::Local::new(tc, &self.api.as_ref().expect("booted").1);
            let undef = v8::undefined(tc).into();
            let a = [kind, text].map(|s| v8::String::new(tc, s).unwrap().into());
            let r = f.call(tc, undef, &a).is_some();
            tc.perform_microtask_checkpoint();
            r && !tc.has_caught() && !tc.has_terminated()
        };
        drop(wd);
        if let Some(o) = self.verdict(ok, "settle") { return o; }
        self.take_posts()
    }
}
