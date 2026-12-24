//! M1: only compiled-in packages, one fresh process per request. No service bindings.
use cs_contract::{
    json::Json,
    package::{check_sdk, import_text, StructuralOnly},
    settings,
};
use cs_core::k4;
use cs_engine::{quickjs::QuickJs, Limits, Runner, Step};
use std::{
    io::{Read, Write},
    process::Stdio,
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    sync::oneshot,
};

const WORKER: &str = "--m1-text-worker";
const FLAG: &str = "VPASTE_M1_SCRIPTS";
const INPUT: usize = 128 * 1024;
const OUTPUT: usize = 512 * 1024;
const FAILED: &str = "script.failed";
const INVALID: &str = "script.invalid";
const LIMIT: &str = "script.limit";
const TIMEOUT: &str = "script.timeout";
const CANCELLED: &str = "script.cancelled";
const DEADLINE: Duration = Duration::from_secs(3);

/// Panel session and the bridge id of its `script-run` request.
pub type RunKey = (u64, u64);
/// The one live run. Dropping it cancels the worker, even while that is starting.
struct Job {
    key: RunKey,
    source: Option<String>,
    _cancel: oneshot::Sender<()>,
}
static JOB: Mutex<Option<Job>> = Mutex::new(None);

fn job() -> MutexGuard<'static, Option<Job>> {
    JOB.lock().unwrap_or_else(|e| e.into_inner())
}
pub fn begin(key: RunKey) -> oneshot::Receiver<()> {
    let (cancel, cancelled) = oneshot::channel();
    *job() = Some(Job {
        key,
        source: None,
        _cancel: cancel,
    });
    cancelled
}
/// Remembers the text a run read, so delivery can tell whether the original has changed.
pub fn loaded(key: RunKey, text: &str) {
    if let Some(job) = job().as_mut().filter(|job| job.key == key) {
        job.source = Some(text.into());
    }
}
pub fn unchanged(key: RunKey, text: &str) -> bool {
    job()
        .as_ref()
        .is_some_and(|job| job.key == key && job.source.as_deref() == Some(text))
}
/// A late cancel of an older run must not touch the current one.
pub fn cancel(key: RunKey) {
    job().take_if(|job| job.key == key);
}
pub fn clear() {
    job().take();
}

pub fn enabled() -> bool {
    std::env::var_os(FLAG).as_deref() == Some("1".as_ref())
}
pub fn worker_requested() -> bool {
    std::env::args_os().nth(1).as_deref() == Some(WORKER.as_ref())
}

fn validate(text: &str, limit: usize) -> Result<(), &'static str> {
    if text.len() > limit {
        return Err(LIMIT);
    }
    if text.contains('\0') {
        return Err(INVALID);
    }
    Ok(())
}

fn execute(action: &str, text: &str) -> Result<String, &'static str> {
    validate(text, INPUT)?;
    let (source, options) = match action {
        "dedupe" => (
            include_str!("../../../labs/content-scripts/examples/text/packages/example.dedupe.vps"),
            Json::obj([]),
        ),
        "blank.collapse" | "blank.delete" => (
            include_str!(
                "../../../labs/content-scripts/examples/text/packages/example.blanklines.vps"
            ),
            Json::obj([(
                "mode",
                Json::str(if action == "blank.delete" {
                    "删除全部空行"
                } else {
                    "合并连续空行"
                }),
            )]),
        ),
        "format" => (
            include_str!(
                "../../../labs/content-scripts/examples/text/packages/example.jsonfmt.vps"
            ),
            Json::obj([]),
        ),
        "trim" | "upper" | "lower" | "compact" | "encode" | "decode" => (
            include_str!("text.vps"),
            Json::obj([("action", Json::str(action))]),
        ),
        _ => return Err(INVALID),
    };
    let pkg = import_text(source, &StructuralOnly).map_err(|_| FAILED)?;
    check_sdk(&pkg).map_err(|_| FAILED)?;
    if !pkg.permissions().is_empty()
        || pkg.manifest.get("input") != Some(&Json::Arr(vec![Json::str("text")]))
    {
        return Err(FAILED);
    }
    let fields = pkg
        .manifest
        .get("settings")
        .and_then(Json::as_arr)
        .ok_or(FAILED)?;
    let settings = settings::resolve(fields, &options).map_err(|_| FAILED)?;
    let input = Json::obj([("type", Json::str("text")), ("text", Json::str(text))]);
    let mut runner = Runner::new(QuickJs::new(Limits::default()), 1000);
    let steps = runner.start(&pkg.body, &input, &settings, "macos", &[]);
    let output = match steps.as_slice() {
        [Step::Result(v)] if action == "format" && pkg.output() == "panel" => {
            k4::panel(v)
                .and_then(|items| items.into_iter().next())
                .filter(|item| item.label == "整理结果")
                .ok_or(INVALID)?
                .text
        }
        [Step::Result(v)] if pkg.output() == "copyText" => k4::text(v).ok_or(FAILED)?,
        [Step::Interrupted] => return Err(TIMEOUT),
        [Step::HeapLimit] => return Err(LIMIT),
        [Step::Fail(_)] => return Err(INVALID),
        _ => return Err(FAILED),
    };
    validate(&output, OUTPUT)?;
    Ok(output)
}

pub fn worker() -> i32 {
    if !enabled() {
        return 1;
    }
    let Some(action) = std::env::args().nth(2) else {
        return 1;
    };
    let mut input = String::new();
    if std::io::stdin()
        .take(INPUT as u64 + 1)
        .read_to_string(&mut input)
        .is_err()
    {
        return 1;
    }
    match execute(&action, &input) {
        Ok(text) if std::io::stdout().write_all(text.as_bytes()).is_ok() => 0,
        Err(INVALID) => 2,
        Err(LIMIT) => 3,
        Err(TIMEOUT) => 4,
        _ => 1,
    }
}

pub async fn run(
    action: &str,
    text: String,
    mut cancelled: oneshot::Receiver<()>,
) -> Result<String, &'static str> {
    if !enabled() {
        return Err(FAILED);
    }
    validate(&text, INPUT)?;
    if cancelled.try_recv() != Err(oneshot::error::TryRecvError::Empty) {
        return Err(CANCELLED);
    }
    let mut worker = Command::new(std::env::current_exe().map_err(|_| FAILED)?);
    worker
        .args([WORKER, action])
        .env_clear()
        .env(FLAG, "1")
        .current_dir("/");
    supervise(spawn(&mut worker)?, &text, cancelled, DEADLINE).await
}

fn spawn(command: &mut Command) -> Result<Child, &'static str> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| FAILED)
}

/// Answers only once the child has been reaped, whatever the outcome.
async fn supervise(
    mut child: Child,
    text: &str,
    cancelled: oneshot::Receiver<()>,
    deadline: Duration,
) -> Result<String, &'static str> {
    let result = tokio::select! {
        biased;
        _ = cancelled => Err(CANCELLED),
        _ = tokio::time::sleep(deadline) => Err(TIMEOUT),
        result = exchange(&mut child, text) => result,
    };
    if result.is_err() {
        // Fails only when the child has already been waited for.
        let _ = child.kill().await;
    }
    result
}

async fn exchange(child: &mut Child, text: &str) -> Result<String, &'static str> {
    child
        .stdin
        .take()
        .ok_or(FAILED)?
        .write_all(text.as_bytes())
        .await
        .map_err(|_| FAILED)?;
    let mut result = String::new();
    child
        .stdout
        .take()
        .ok_or(FAILED)?
        .take(OUTPUT as u64 + 1)
        .read_to_string(&mut result)
        .await
        .map_err(|_| FAILED)?;
    validate(&result, OUTPUT)?;
    match child.wait().await.map_err(|_| FAILED)?.code() {
        Some(0) => Ok(result),
        Some(2) => Err(INVALID),
        Some(3) => Err(LIMIT),
        Some(4) => Err(TIMEOUT),
        _ => Err(FAILED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtins() {
        for (action, input, expected) in [
            ("dedupe", "甲\n乙\n甲", "甲\n乙"),
            ("trim", "  甲 \n", "甲"),
            ("upper", "Straße", "STRASSE"),
            ("lower", "AB", "ab"),
            ("format", "[1,2]", "[\n  1,\n  2\n]"),
            (
                "compact",
                r#"[ "a b", 12345678901234567890 ]"#,
                r#"["a b",12345678901234567890]"#,
            ),
            ("encode", "中 🌿+", "%E4%B8%AD%20%F0%9F%8C%BF%2B"),
            ("decode", "%E4%B8%AD%20%F0%9F%8C%BF%2B", "中 🌿+"),
        ] {
            assert_eq!(execute(action, input).as_deref(), Ok(expected), "{action}");
        }
    }
    #[test]
    fn rejects_invalid() {
        for (action, input) in [
            ("format", "{"),
            ("compact", "{"),
            ("decode", "%"),
            ("decode", "%ED%A0%80"),
            ("decode", "%00"),
            ("local.exec", "x"),
            ("trim", "\0"),
        ] {
            assert!(execute(action, input).is_err(), "{action}");
        }
        assert_eq!(execute("trim", &"a".repeat(INPUT + 1)), Err(LIMIT));
    }
    #[test]
    fn shared_cases() {
        let cases: Vec<[String; 3]> = serde_json::from_str(include_str!(
            "../../../labs/content-scripts/examples/text/shared-actions.json"
        ))
        .unwrap();
        for action in ["trim", "dedupe", "blank.collapse", "blank.delete"] {
            assert!(cases.iter().any(|case| case[0] == action), "{action}");
        }
        for [action, input, expected] in cases {
            assert_eq!(execute(&action, &input), Ok(expected), "{action} {input:?}");
        }
    }
    #[test]
    fn runs_are_told_apart_by_session_and_id() {
        let empty = Err(oneshot::error::TryRecvError::Empty);
        let mut old = begin((1, 1));
        loaded((1, 1), "old");
        assert!(unchanged((1, 1), "old") && !unchanged((1, 1), "edited"));

        let mut new = begin((1, 2));
        assert_ne!(old.try_recv(), empty, "a newer run cancels the old one");
        loaded((1, 1), "old");
        assert!(!unchanged((1, 1), "old") && !unchanged((1, 2), "old"));
        loaded((1, 2), "new");
        for stale in [(1, 1), (2, 2)] {
            cancel(stale);
        }
        assert_eq!(new.try_recv(), empty, "a late cancel leaves it running");
        assert!(unchanged((1, 2), "new"));

        cancel((1, 2));
        assert_ne!(new.try_recv(), empty);
        assert!(!unchanged((1, 2), "new"));
        let mut closing = begin((1, 3));
        clear();
        assert_ne!(closing.try_recv(), empty);
    }
    #[tokio::test]
    async fn every_outcome_reaps_the_worker() {
        for (script, expected) in [
            ("cat", Ok("in")),
            ("cat >/dev/null", Ok("")),
            ("printf late; exec sleep 30", Err(TIMEOUT)),
            ("kill -STOP $$", Err(TIMEOUT)),
            ("printf part; kill -KILL $$", Err(FAILED)),
            ("cat >/dev/null; exec yes", Err(LIMIT)),
            ("cat >/dev/null; exit 2", Err(INVALID)),
        ] {
            let child = spawn(Command::new("/bin/sh").args(["-c", script])).unwrap();
            let (_cancel, cancelled) = oneshot::channel();
            assert_reaped(
                child,
                cancelled,
                Duration::from_millis(500),
                script,
                expected,
            )
            .await;
        }
        let child = spawn(Command::new("/bin/sleep").arg("30")).unwrap();
        let (cancel, cancelled) = oneshot::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(cancel);
        });
        assert_reaped(child, cancelled, DEADLINE, "cancel", Err(CANCELLED)).await;
    }
    async fn assert_reaped(
        child: Child,
        cancelled: oneshot::Receiver<()>,
        deadline: Duration,
        name: &str,
        expected: Result<&str, &'static str>,
    ) {
        let pid = child.id().unwrap().to_string();
        let result = supervise(child, "in", cancelled, deadline).await;
        assert_eq!(result.as_deref(), expected.as_ref().copied(), "{name}");
        // ps also lists zombies, so no row means the worker was reaped.
        let ps = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&ps.stdout), "", "{name}");
    }
}
