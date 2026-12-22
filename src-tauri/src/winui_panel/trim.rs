//! Isolated entry before any application setup. Never install the normal command callback.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

static EVENTS: OnceLock<mpsc::Sender<String>> = OnceLock::new();

fn event(op: &str) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(op.into());
    }
}

extern "C" fn visibility(visible: bool) {
    if !visible {
        event("exit");
    }
}

fn post(value: serde_json::Value) {
    if let Ok(panel) = api() {
        let bytes = value.to_string();
        // The panel copies the buffer before posting it to the STA.
        unsafe { (panel.receive)(bytes.as_ptr(), bytes.len()) };
    }
}

unsafe extern "C" fn request(data: *const u8, size: usize) {
    if data.is_null() || size > bridge::MAX_REQUEST_BYTES {
        return;
    }
    // The panel owns this slice for the duration of the callback.
    let Ok((req, _)) = bridge::request(unsafe { std::slice::from_raw_parts(data, size) }) else {
        return;
    };
    match req.op.as_str() {
        "query" => event(&format!("query:{}", req.id)),
        "trimSave" | "trimRun" | "trimDelay" | "trimCancel" | "trimCopy" | "trimConfirm"
        | "trimToggle" | "trimPin" | "trimPreview" | "trimUndo" | "trimApply" | "trimDiscard"
        | "trimPaste"
            if req.hash.bytes().all(|b| b.is_ascii_digit() || b == b':') =>
        {
            event(&format!("{}:{}", req.op, req.hash))
        }
        "panelBlur" | "trimVerified" | "trimVerifyFailed" => event(&req.op),
        "dismiss" => event("exit"),
        _ => {}
    }
}

fn export(panel: &PanelApi, symbol: &std::ffi::CStr) -> Result<PanelShutdown, String> {
    // Both experiment exports are void(void), from this exact loaded panel.
    let ptr = unsafe { GetProcAddress(panel._module.as_ptr(), symbol.as_ptr()) };
    if ptr.is_null() {
        return Err("missing trim Debug export".into());
    }
    Ok(unsafe { std::mem::transmute::<*mut c_void, PanelShutdown>(ptr) })
}

pub(crate) fn run() -> Result<(), String> {
    let dir = runtime_directory()?;
    let (tx, rx) = mpsc::channel();
    EVENTS.set(tx).map_err(|_| "already started")?;
    let _ = NATIVE_LIBRARIES.get_or_init(load_native_libraries);
    let panel = api()?;
    let verify = std::env::var_os("VPASTE_TRIM_EVIDENCE").is_some();
    let start = export(panel, c"vpaste_enable_trim_debug")?;
    let test = export(panel, c"vpaste_verify_trim_debug")?;
    let mut child = Command::new(dir.join("vpaste-trim-host.exe"))
        .arg("--trim-pipe")
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut pipe = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Some(json) = line.strip_prefix("history:") {
                if let Ok(response) = serde_json::from_str(json) {
                    post(response);
                }
                continue;
            }
            let fields: Vec<_> = line.split('\t').collect();
            if let [id, mask, rev, ready, result, state, saves, _] = fields.as_slice() {
                if verify {
                    eprintln!("{line}");
                }
                post(
                    json!({"op":"trimState","task":id,"mask":mask,"rev":rev,"ready":*ready=="true","draft":serde_json::from_str::<serde_json::Value>(result).unwrap_or_default(),"state":state,"saves":saves}),
                );
            }
        }
        event("hostExit");
    });
    let result = (|| {
        // Process-lifetime callbacks restricted to this instance's synthetic card.
        unsafe {
            start();
            check_hresult(
                "initialize",
                (panel.initialize)(visibility, request, false, false),
            )?;
            check_hresult("show", (panel.show)())?;
            if verify {
                test();
            }
        }
        let mut verified = false;
        loop {
            let op = rx
                .recv_timeout(Duration::from_millis(80))
                .unwrap_or_else(|_| "poll".into());
            match op.as_str() {
                "exit" if !verify || verified => return Ok(()),
                "trimVerified" => verified = true,
                "exit" | "trimVerifyFailed" | "hostExit" => return Err(op),
                _ => writeln!(pipe, "{op}").map_err(|e| e.to_string())?,
            }
        }
    })();
    drop(pipe);
    let status = child.wait();
    let _ = reader.join();
    shutdown();
    result?;
    if !status.map_err(|e| e.to_string())?.success() {
        return Err("trim host failed".into());
    }
    Ok(())
}
