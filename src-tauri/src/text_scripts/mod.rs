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
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const WORKER: &str = "--m1-text-worker";
const FLAG: &str = "VPASTE_M1_SCRIPTS";
const INPUT: usize = 128 * 1024;
const OUTPUT: usize = 512 * 1024;
const FAILED: &str = "script.failed";
const INVALID: &str = "script.invalid";
const LIMIT: &str = "script.limit";
const TIMEOUT: &str = "script.timeout";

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
        "blank" => (
            include_str!(
                "../../../labs/content-scripts/examples/text/packages/example.blanklines.vps"
            ),
            Json::obj([("mode", Json::str("删除全部空行"))]),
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
    cancelled: tokio::sync::oneshot::Receiver<()>,
) -> Result<String, &'static str> {
    if !enabled() {
        return Err(FAILED);
    }
    validate(&text, INPUT)?;
    let work = async {
        let mut child = tokio::process::Command::new(std::env::current_exe().map_err(|_| FAILED)?)
            .args([WORKER, action])
            .env_clear()
            .env(FLAG, "1")
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| FAILED)?;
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
    };
    tokio::select! {
        biased;
        _ = cancelled => Err("script.cancelled"),
        _ = tokio::time::sleep(Duration::from_secs(3)) => Err(TIMEOUT),
        result = work => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builtins() {
        for (action, input, expected) in [
            ("dedupe", "甲\n乙\n甲", "甲\n乙"),
            ("blank", "a\n \nb", "a\nb"),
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
}
