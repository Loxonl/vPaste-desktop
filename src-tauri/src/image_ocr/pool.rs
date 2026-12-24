//! One serialized OCR queue, one warm worker. Closing stdin requests graceful exit.
use super::{models, worker, OcrError};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    },
    time::{Duration, Instant},
};

type Reply = Result<String, OcrError>;
const IDLE: Duration = Duration::from_secs(45);
static POOL: Mutex<Option<Worker>> = Mutex::new(None);
static STOPPING: AtomicBool = AtomicBool::new(false);

struct Worker {
    child: Child,
    output: mpsc::Receiver<Reply>,
    last: Instant,
}
impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(500) {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    fn new(root: &Path) -> std::io::Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command
            .args([worker::WORKER_ARG, "--persistent"])
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let (send, output) = mpsc::sync_channel(1);
        std::thread::spawn(move || loop {
            let mut line = String::new();
            if !matches!(
                reader
                    .by_ref()
                    .take((worker::MAX_TEXT_BYTES * 6 + 1024) as u64)
                    .read_line(&mut line),
                Ok(1..)
            ) {
                break;
            }
            let Ok(reply) = serde_json::from_str::<Reply>(&line) else {
                break;
            };
            if send.send(reply).is_err() {
                break;
            }
        });
        Ok(Self {
            child,
            output,
            last: Instant::now(),
        })
    }
    fn request(&mut self, path: &str) -> Reply {
        writeln!(
            self.child.stdin.as_mut().unwrap(),
            "{}",
            serde_json::to_string(path).unwrap()
        )
        .map_err(|_| OcrError::Failed)?;
        let start = Instant::now();
        while !STOPPING.load(Ordering::Acquire) && !super::STOPPED.load(Ordering::Acquire) {
            match self.output.recv_timeout(Duration::from_millis(25)) {
                Ok(reply) => {
                    self.last = Instant::now();
                    return reply;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ if start.elapsed() >= Duration::from_secs(30) => return Err(OcrError::Timeout),
                _ => {}
            }
        }
        Err(OcrError::Failed)
    }
}

pub(super) fn run(app: &tauri::AppHandle, path: &str) -> Reply {
    let root = models::root(app).map_err(|_| OcrError::ModelUnavailable)?;
    let mut pool = POOL.lock().unwrap();
    if STOPPING.load(Ordering::Acquire)
        || super::STOPPED.load(Ordering::Acquire)
        || super::version() != 100
    {
        return Err(OcrError::Failed);
    }
    if !models::installed(&root) {
        pool.take();
        return Err(OcrError::ModelUnavailable);
    }
    if pool
        .as_mut()
        .is_some_and(|w| w.last.elapsed() >= IDLE || !matches!(w.child.try_wait(), Ok(None)))
    {
        pool.take();
    }
    if pool.is_none() {
        *pool = Some(Worker::new(&root).map_err(|_| OcrError::Failed)?);
    }
    let result = pool.as_mut().unwrap().request(path);
    if result.is_err() || !crate::config::get().image_ocr_enabled {
        pool.take();
    }
    result
}

pub(super) fn stop() {
    STOPPING.store(true, Ordering::Release);
    POOL.lock().unwrap().take();
    STOPPING.store(false, Ordering::Release);
}

pub(super) fn idle_timeout() -> Option<Duration> {
    let mut pool = POOL.lock().unwrap();
    if pool.as_ref()?.last.elapsed() >= IDLE {
        pool.take();
        return None;
    }
    Some(IDLE.saturating_sub(pool.as_ref()?.last.elapsed()))
}

pub(super) fn serve(root: &Path) {
    let mut environment = None;
    let mut engine = None;
    let (send, incoming) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    while let Ok(line) = incoming.recv_timeout(IDLE) {
        let Ok(path) = serde_json::from_str::<String>(&line) else {
            break;
        };
        let result = (|| -> Reply {
            if environment.is_none() {
                environment = Some(super::ppocr::initialize(root)?);
            }
            if engine.is_none() {
                engine = Some(super::ppocr::Engine::new(root)?);
            }
            let image = worker::prepare_ppocr_image(Path::new(&path))?;
            let text = engine.as_mut().unwrap().recognize(&image)?;
            if text.len() > worker::MAX_TEXT_BYTES {
                return Err(OcrError::ResourceLimit);
            }
            Ok(text)
        })();
        if writeln!(
            std::io::stdout().lock(),
            "{}",
            serde_json::to_string(&result).unwrap()
        )
        .is_err()
        {
            break;
        }
    }
    drop(engine);
    #[cfg(target_os = "macos")]
    if let Some(env) = environment {
        use ort::AsPointer;
        // ort rc.10 keeps its environment in a static. Release it before macOS destroys
        // ONNX Runtime's mutexes. No session or other ORT caller survives this point.
        unsafe { (ort::api().ReleaseEnv)(env.ptr().cast_mut()) };
    }
    std::process::exit(0);
}
