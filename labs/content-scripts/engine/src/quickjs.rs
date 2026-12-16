use crate::{strict_body, Backend, Canceller, Limits, Outcome, PRELUDE};
use rquickjs::allocator::{Allocator, RustAllocator};
use rquickjs::{Context, Ctx, Function, Object, Persistent, Runtime, Value};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Heap budget enforced by the allocator itself, so hitting the cap is a fact the host
/// observes (a refused allocation), not a guess from an error message a script could forge.
/// Once refused, the run is over: the interrupt handler stops it even if the script caught
/// QuickJS's catchable out-of-memory error, and the outcome is HeapLimit (LIMIT_EXCEEDED),
/// the same as V8's uncatchable termination at its heap limit (G-13-1).
struct CappedAlloc { inner: RustAllocator, used: usize, cap: usize, hit: Arc<AtomicBool> }

impl CappedAlloc {
    fn admit(&mut self, extra: usize) -> bool {
        if self.used.saturating_add(extra) > self.cap { self.hit.store(true, Ordering::SeqCst); false } else { true }
    }
}

unsafe impl Allocator for CappedAlloc {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !self.admit(size) { return std::ptr::null_mut(); }
        let p = self.inner.alloc(size);
        if !p.is_null() { self.used += unsafe { RustAllocator::usable_size(p) }; }
        p
    }
    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        let Some(total) = count.checked_mul(size) else { return std::ptr::null_mut() };
        if !self.admit(total) { return std::ptr::null_mut(); }
        let p = self.inner.calloc(count, size);
        if !p.is_null() { self.used += unsafe { RustAllocator::usable_size(p) }; }
        p
    }
    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        self.used = self.used.saturating_sub(RustAllocator::usable_size(ptr));
        self.inner.dealloc(ptr)
    }
    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        let old = RustAllocator::usable_size(ptr);
        if new_size > old && !self.admit(new_size - old) { return std::ptr::null_mut(); }
        let p = self.inner.realloc(ptr, new_size);
        if !p.is_null() { self.used = self.used - old + RustAllocator::usable_size(p); }
        p
    }
    unsafe fn usable_size(ptr: *mut u8) -> usize { RustAllocator::usable_size(ptr) }
}

pub struct QuickJs {
    rt: Runtime,
    heap_hit: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    ctx: Context,
    posts: Rc<RefCell<Vec<String>>>,
    deadline: Arc<Mutex<Option<Instant>>>,
    fired: Arc<AtomicBool>,
    api: Option<(Persistent<Function<'static>>, Persistent<Function<'static>>)>,
}

impl QuickJs {
    pub fn new(limits: Limits) -> Self {
        let heap_hit = Arc::new(AtomicBool::new(false));
        let rt = Runtime::new_with_alloc(CappedAlloc { inner: RustAllocator, used: 0, cap: limits.heap_bytes, hit: heap_hit.clone() })
            .expect("quickjs runtime");
        rt.set_max_stack_size(limits.stack_bytes);
        let deadline: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let fired = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::new(AtomicBool::new(false));
        let (d, f, h, c) = (deadline.clone(), fired.clone(), heap_hit.clone(), cancelled.clone());
        rt.set_interrupt_handler(Some(Box::new(move || {
            if h.load(Ordering::SeqCst) || c.load(Ordering::SeqCst) { return true; }
            let hit = d.lock().unwrap().map(|x| Instant::now() >= x).unwrap_or(false);
            if hit { f.store(true, Ordering::SeqCst); }
            hit
        })));
        let ctx = Context::full(&rt).expect("quickjs context");
        QuickJs { rt, heap_hit, cancelled, ctx, posts: Rc::new(RefCell::new(Vec::new())), deadline, fired, api: None }
    }

    pub fn memory_used(&self) -> i64 { self.rt.memory_usage().memory_used_size }

    /// Order of evidence: heap cap first (a refused allocation is proof), then a host
    /// cancel or the deadline (both stop the run), otherwise nothing to override.
    fn stopped(&self) -> Option<Outcome> {
        if self.heap_hit.load(Ordering::SeqCst) { return Some(Outcome::HeapLimit); }
        if self.fired.load(Ordering::SeqCst) || self.cancelled.load(Ordering::SeqCst) { return Some(Outcome::Interrupted); }
        None
    }

    fn drain(&mut self) -> Outcome {
        let r = self.ctx.with(|c| {
            let r = c.drain_jobs();
            if r.is_err() { let _ = c.catch(); }
            r.is_ok()
        });
        if let Some(o) = self.stopped() { return o; }
        if !r { return Outcome::Broken("job exception".into()); }
        Outcome::Posts(std::mem::take(&mut *self.posts.borrow_mut()))
    }

    fn classify(&self, c: &Ctx<'_>, what: &str) -> Outcome {
        let ex: Value = c.catch();
        if let Some(o) = self.stopped() { return o; }
        let msg = ex.as_object().and_then(|o| o.get::<_, String>("message").ok()).unwrap_or_default();
        Outcome::Broken(format!("{what}: {msg}"))
    }
}

impl Backend for QuickJs {
    fn name(&self) -> &'static str { "quickjs" }

    fn canceller(&self) -> Canceller {
        let c = self.cancelled.clone();
        Canceller::new(move || c.store(true, Ordering::SeqCst))
    }

    fn boot(&mut self, body: &str, input: &str, settings: &str, platform: &str, ops: &str, deadline: Instant) -> Outcome {
        *self.deadline.lock().unwrap() = Some(deadline);
        let posts = self.posts.clone();
        let res: Result<(Persistent<Function<'static>>, Persistent<Function<'static>>), Outcome> = self.ctx.with(|c| {
            let post = Function::new(c.clone(), move |s: String| { posts.borrow_mut().push(s); })
                .map_err(|_| Outcome::Broken("post binding".into()))?;
            let factory: Function = c.eval(PRELUDE).map_err(|_| self.classify(&c, "prelude"))?;
            let api: Object = factory.call((post,)).map_err(|_| self.classify(&c, "prelude call"))?;
            let start: Function = api.get("start").map_err(|_| Outcome::Broken("start".into()))?;
            let settle: Function = api.get("settle").map_err(|_| Outcome::Broken("settle".into()))?;
            c.eval::<(), _>(strict_body(body)).map_err(|_| self.classify(&c, "body"))?;
            let run: Function = c.globals().get("run").map_err(|_| Outcome::Broken("run missing".into()))?;
            start.call::<_, ()>((input, settings, platform, ops, run)).map_err(|_| self.classify(&c, "start"))?;
            Ok((Persistent::save(&c, start), Persistent::save(&c, settle)))
        });
        match res {
            Ok(api) => { self.api = Some(api); self.drain() }
            Err(o) => o,
        }
    }

    fn settle(&mut self, kind: &str, text: &str, deadline: Instant) -> Outcome {
        *self.deadline.lock().unwrap() = Some(deadline);
        let settle = self.api.as_ref().expect("booted").1.clone();
        let r = self.ctx.with(|c| {
            let f = settle.restore(&c).map_err(|_| Outcome::Broken("restore".into()))?;
            f.call::<_, ()>((kind, text)).map_err(|_| self.classify(&c, "settle"))
        });
        match r { Ok(()) => self.drain(), Err(o) => o }
    }
}

impl Drop for QuickJs {
    fn drop(&mut self) { self.api = None; }
}
