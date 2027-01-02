//! M0-PR4 受限系统 WebView 门禁探针壳（仅在显式环境开关 `VPASTE_PLUGIN_GATE_HARNESS=1` 下启用）。
//!
//! 设计原则：
//! 1. 绝不触碰生产默认启动路径、真实剪贴板、历史数据库或 `capabilities/main.json`；
//! 2. 探针窗口标签固定为 `pluginGate-*`，未列入 `capabilities/main.json` 白名单，零通用 Tauri `invoke`；
//! 3. 双重零外联防线：HTTP 严格 CSP 头 + 平台原生导航/新窗/下载/权限/底层资源请求拦截；
//! 4. 独立隔离容器：Windows 使用独立 `UserDataFolder`，macOS 使用 `incognito(true)`（`WKWebsiteDataStore.nonPersistent()`）；
//! 5. 支持切换回收策略（`destroy` vs `idle-30s`），并输出结构化 JSONL 遥测与 `BrowserProcessExited` 时间戳。

use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::{ImageBuffer, ImageFormat, Rgba};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::oneshot;

const ENV_ENABLE: &str = "VPASTE_PLUGIN_GATE_HARNESS";
const ENV_PROFILE_DIR: &str = "VPASTE_PLUGIN_GATE_PROFILE_DIR";
const ENV_RECLAIM_MODE: &str = "VPASTE_PLUGIN_GATE_RECLAIM_MODE";
const ENV_IDLE_RECLAIM_SECS: &str = "VPASTE_PLUGIN_GATE_IDLE_RECLAIM_SECS";
const ENV_LOW_MEM_ARGS: &str = "VPASTE_PLUGIN_GATE_LOW_MEM_ARGS";
const ENV_SKIP_WINUI: &str = "VPASTE_PLUGIN_GATE_SKIP_WINUI";

const PROFILE_MARKER: &str = ".vpaste-plugin-gate-profile";
const PROFILE_MARKER_CONTENT: &[u8] = b"vpaste-plugin-gate-v1\n";
const PROFILE_DIR_PREFIX: &str = "vpaste-plugin-gate-";

const PLUGIN_SCHEME: &str = "vpaste-plugin";
const MEDIA_SCHEME: &str = "vpaste-media";
const MACOS_BRIDGE_SCHEME: &str = "vpaste-gate-bridge";

const PROBE_HTML: &str = include_str!("plugin_gate_probe.html");
const PROBE_JS: &str = include_str!("plugin_gate_probe.js");

/// 严格 CSP 头：严禁任意远程脚本、网络外联、框架嵌入、Worker、对象插件与表单提交。
pub(crate) const STRICT_PROBE_CSP: &str = concat!(
    "default-src 'none'; ",
    "script-src 'self'; ",
    "style-src 'unsafe-inline'; ",
    "img-src vpaste-media: http://vpaste-media.localhost https://vpaste-media.localhost data: blob:; ",
    "font-src 'none'; ",
    "connect-src 'none'; ",
    "media-src 'none'; ",
    "frame-src 'none'; ",
    "child-src 'none'; ",
    "object-src 'none'; ",
    "worker-src 'none'; ",
    "manifest-src 'none'; ",
    "base-uri 'none'; ",
    "form-action 'none'; ",
    "frame-ancestors 'none'"
);

/// 探针窗口回收策略：支持「关窗即毁」与「30s 闲置回收」同机对比实测。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ReclaimMode {
    Destroy,
    Idle30s,
}

impl ReclaimMode {
    fn from_env_str(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("idle-30s") | Some("idle") => Self::Idle30s,
            _ => Self::Destroy,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Destroy => "destroy",
            Self::Idle30s => "idle-30s",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct HarnessConfig {
    pub(crate) profile_dir: PathBuf,
    pub(crate) control_dir: PathBuf,
    pub(crate) telemetry_path: PathBuf,
    pub(crate) webview_data_dir: PathBuf,
    pub(crate) reclaim_mode: ReclaimMode,
    pub(crate) idle_reclaim_secs: u64,
    pub(crate) low_mem_args: bool,
    #[allow(dead_code)]
    pub(crate) skip_winui: bool,
}

static CONFIG: OnceLock<HarnessConfig> = OnceLock::new();
static RUNTIME: OnceLock<Arc<HarnessRuntime>> = OnceLock::new();
static PROTOCOLS_REGISTERED: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
thread_local! {
    static HELD_WV2_ENV5: std::cell::RefCell<
        Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment5>,
    > = const { std::cell::RefCell::new(None) };
}

#[derive(Clone, Debug)]
struct ActiveSlot {
    label: String,
    view_instance_id: String,
    package_digest: String,
    run_id: String,
    lease_epoch: u64,
    last_seq: u64,
    visible: bool,
    revoked: bool,
    closed_at: Option<Instant>,
}

#[derive(Clone)]
struct MediaLeaseEntry {
    owner_label: String,
    owner_lease_epoch: u64,
    preview_png: Arc<Vec<u8>>,
    revoked: bool,
}

struct SecurityCounters {
    blocked_navigations: AtomicU64,
    blocked_new_windows: AtomicU64,
    blocked_downloads: AtomicU64,
    blocked_permissions: AtomicU64,
    blocked_web_resources: AtomicU64,
    blocked_tauri_invokes: AtomicU64,
    rejected_bridge_messages: AtomicU64,
    rejected_media_requests: AtomicU64,
    rejected_protocol_requests: AtomicU64,
    hook_install_failures: AtomicU64,
    accepted_bridge_messages: AtomicU64,
}

impl Default for SecurityCounters {
    fn default() -> Self {
        Self {
            blocked_navigations: AtomicU64::new(0),
            blocked_new_windows: AtomicU64::new(0),
            blocked_downloads: AtomicU64::new(0),
            blocked_permissions: AtomicU64::new(0),
            blocked_web_resources: AtomicU64::new(0),
            blocked_tauri_invokes: AtomicU64::new(0),
            rejected_bridge_messages: AtomicU64::new(0),
            rejected_media_requests: AtomicU64::new(0),
            rejected_protocol_requests: AtomicU64::new(0),
            hook_install_failures: AtomicU64::new(0),
            accepted_bridge_messages: AtomicU64::new(0),
        }
    }
}

struct HarnessRuntime {
    config: HarnessConfig,
    boot_instant: Instant,
    slots: Mutex<HashMap<String, ActiveSlot>>,
    media_leases: Mutex<HashMap<String, MediaLeaseEntry>>,
    waiters: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    lease_epoch_counter: AtomicU64,
    counters: SecurityCounters,
    telemetry_lock: Mutex<()>,
    last_close_epoch_ms: AtomicU64,
    browser_exit_events: Mutex<Vec<Value>>,
    #[cfg(target_os = "windows")]
    browser_exit_hook_registered: AtomicBool,
    winui_initialized: AtomicBool,
    shutdown_requested: AtomicBool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ControlCommand {
    seq: u64,
    action: String,
    #[serde(default)]
    slot: Option<u32>,
    #[serde(default)]
    all: Option<bool>,
    #[serde(default)]
    rounds: Option<u32>,
    #[serde(default)]
    payload_bytes: Option<usize>,
    #[serde(default)]
    card_count: Option<u32>,
    #[serde(default)]
    text_bytes: Option<usize>,
    #[serde(default)]
    steps: Option<u32>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    export_width: Option<u32>,
    #[serde(default)]
    export_height: Option<u32>,
    #[serde(default)]
    preview_max_edge: Option<u32>,
    #[serde(default)]
    canary_http_url: Option<String>,
    #[serde(default)]
    canary_ws_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BridgeEnvelope {
    #[serde(rename = "__vpasteGateBridge")]
    marker: u32,
    bridge_version: String,
    direction: String,
    view_instance_id: String,
    package_digest: String,
    run_id: String,
    lease_epoch: u64,
    seq: u64,
    slot: u32,
    kind: String,
    payload: Value,
}

pub(crate) fn is_enabled() -> bool {
    std::env::var(ENV_ENABLE).as_deref() == Ok("1")
}

/// 判定是否为受限插件 WebView 窗口标签（用于 Rust 宿主顶层 invoke 物理拒绝，绝不暴露主应用命令）。
pub(crate) fn is_restricted_plugin_label(label: &str) -> bool {
    label.starts_with("pluginGate-")
}

/// 包装 Tauri `invoke_handler`，在 Rust 宿主最顶层物理拦截来自受限插件 WebView 的任何主应用命令调用。
pub(crate) fn wrap_invoke_handler<R, F>(
    handler: F,
) -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static
where
    R: tauri::Runtime,
    F: Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static,
{
    move |invoke: tauri::ipc::Invoke<R>| {
        if is_restricted_plugin_label(invoke.message.webview().label()) {
            record_blocked_tauri_invoke(invoke.message.webview().label(), invoke.message.command());
            invoke
                .resolver
                .reject("restricted plugin webview is forbidden from calling host invoke commands");
            return true;
        }
        handler(invoke)
    }
}

/// 记录并审计受限插件窗口试图调用主应用 Tauri invoke 的越权行为。
pub(crate) fn record_blocked_tauri_invoke(label: &str, command: &str) {
    if let Some(runtime) = RUNTIME.get() {
        runtime
            .counters
            .blocked_tauri_invokes
            .fetch_add(1, Ordering::SeqCst);
        emit_telemetry(
            runtime,
            "security_blocked_tauri_invoke",
            json!({ "label": label, "command": command }),
        );
    }
}

pub(crate) fn active_profile_dir() -> Option<&'static Path> {
    CONFIG.get().map(|cfg| cfg.profile_dir.as_path())
}

/// 在进程入口最早阶段校验并锁定探针隔离环境，确保绝不触碰真实用户目录或运行中实例。
pub(crate) fn configure() -> Result<bool, String> {
    if !is_enabled() {
        return Ok(false);
    }
    let raw_dir = std::env::var(ENV_PROFILE_DIR)
        .map_err(|_| format!("{ENV_ENABLE}=1 需要同时指定隔离目录 {ENV_PROFILE_DIR}"))?;
    let profile_dir = PathBuf::from(&raw_dir)
        .canonicalize()
        .map_err(|err| format!("无法解析隔离目录 {raw_dir}: {err}"))?;
    validate_isolated_profile_dir(&profile_dir)?;

    let control_dir = profile_dir.join("control");
    let webview_data_dir = profile_dir.join("plugin-webview2");
    fs::create_dir_all(&control_dir).map_err(|err| format!("创建控制目录失败: {err}"))?;
    fs::create_dir_all(&webview_data_dir)
        .map_err(|err| format!("创建独立 WebView2 数据目录失败: {err}"))?;

    let reclaim_mode = ReclaimMode::from_env_str(std::env::var(ENV_RECLAIM_MODE).ok().as_deref());
    let idle_reclaim_secs = std::env::var(ENV_IDLE_RECLAIM_SECS)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(30);
    let low_mem_args = std::env::var(ENV_LOW_MEM_ARGS).as_deref() == Ok("1");
    let skip_winui = std::env::var(ENV_SKIP_WINUI).as_deref() == Ok("1");

    let config = HarnessConfig {
        telemetry_path: profile_dir.join("telemetry.jsonl"),
        profile_dir,
        control_dir,
        webview_data_dir,
        reclaim_mode,
        idle_reclaim_secs,
        low_mem_args,
        skip_winui,
    };
    CONFIG
        .set(config.clone())
        .map_err(|_| "plugin_gate_harness 重复初始化".to_string())?;
    let _ = RUNTIME.set(Arc::new(HarnessRuntime {
        config,
        boot_instant: Instant::now(),
        slots: Mutex::new(HashMap::new()),
        media_leases: Mutex::new(HashMap::new()),
        waiters: Mutex::new(HashMap::new()),
        lease_epoch_counter: AtomicU64::new(0),
        counters: SecurityCounters::default(),
        telemetry_lock: Mutex::new(()),
        last_close_epoch_ms: AtomicU64::new(0),
        browser_exit_events: Mutex::new(Vec::new()),
        #[cfg(target_os = "windows")]
        browser_exit_hook_registered: AtomicBool::new(false),
        winui_initialized: AtomicBool::new(false),
        shutdown_requested: AtomicBool::new(false),
    }));
    Ok(true)
}

fn validate_isolated_profile_dir(profile_dir: &Path) -> Result<(), String> {
    let dir_name = profile_dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "隔离目录名无效".to_string())?;
    if !dir_name.starts_with(PROFILE_DIR_PREFIX) {
        return Err(format!(
            "隔离目录名必须以 `{PROFILE_DIR_PREFIX}` 开头以防误碰生产目录，收到: {dir_name}"
        ));
    }
    let marker = fs::read(profile_dir.join(PROFILE_MARKER))
        .map_err(|err| format!("缺少隔离目录安全标记文件 {PROFILE_MARKER}: {err}"))?;
    if marker != PROFILE_MARKER_CONTENT {
        return Err(format!("隔离目录标记文件 {PROFILE_MARKER} 内容不匹配"));
    }
    Ok(())
}

/// 白名单校验：仅允许内置受限协议、空白页与本地媒体内存对象；严格拒绝一切外网/环回/本地文件导航。
pub(crate) fn is_allowed_probe_url(raw_url: &str) -> bool {
    let trimmed = raw_url.trim();
    if trimmed == "about:blank" || trimmed.starts_with("data:") || trimmed.starts_with("blob:") {
        return true;
    }
    let Ok(url) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    let scheme = url.scheme();
    if scheme == PLUGIN_SCHEME || scheme == MEDIA_SCHEME {
        return true;
    }
    if matches!(scheme, "http" | "https") {
        if let Some(host) = url.host_str() {
            let host_lower = host.to_ascii_lowercase();
            return host_lower == format!("{PLUGIN_SCHEME}.localhost")
                || host_lower == format!("{MEDIA_SCHEME}.localhost");
        }
    }
    false
}

/// 注册探针专用的 `vpaste-plugin` 与 `vpaste-media` 自定义协议（仅在探针模式激活时挂入 Tauri Builder）。
pub(crate) fn register_protocols<R: tauri::Runtime>(
    builder: tauri::Builder<R>,
) -> tauri::Builder<R> {
    if !is_enabled() {
        return builder;
    }
    PROTOCOLS_REGISTERED.store(true, Ordering::SeqCst);
    builder
        .register_uri_scheme_protocol(PLUGIN_SCHEME, |ctx, request| {
            handle_plugin_protocol_request(ctx.webview_label(), request.uri().path())
        })
        .register_uri_scheme_protocol(MEDIA_SCHEME, |ctx, request| {
            handle_media_protocol_request(
                ctx.webview_label(),
                request.uri().path(),
                request.uri().query(),
            )
        })
}

/// 立即撤销指定探针窗口的会话租约与媒体租约（窗口隐藏、关闭或销毁时强制调用，防止旧租约/跨视图越权）。
fn revoke_slot_leases(runtime: &HarnessRuntime, label: &str, reason: &str) -> u64 {
    let new_epoch = runtime.lease_epoch_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let mut old_epoch = None;
    {
        let mut slots = runtime.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = slots.get_mut(label) {
            old_epoch = Some(slot.lease_epoch);
            slot.lease_epoch = new_epoch;
            slot.visible = false;
            slot.revoked = true;
            slot.closed_at = Some(Instant::now());
        }
    }
    let mut revoked_media_count = 0u64;
    {
        let mut leases = runtime
            .media_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for entry in leases.values_mut() {
            if entry.owner_label == label && !entry.revoked {
                entry.revoked = true;
                entry.preview_png = Arc::new(Vec::new());
                revoked_media_count += 1;
            }
        }
    }
    emit_telemetry(
        runtime,
        "slot_lease_revoked",
        json!({
            "label": label,
            "reason": reason,
            "previousLeaseEpoch": old_epoch,
            "revokedLeaseEpoch": new_epoch,
            "revokedMediaLeases": revoked_media_count,
        }),
    );
    new_epoch
}

fn handle_plugin_protocol_request(
    requester_label: &str,
    path: &str,
) -> tauri::http::Response<Vec<u8>> {
    let Some(runtime) = RUNTIME.get() else {
        return forbidden_protocol_response("HARNESS_NOT_READY");
    };
    handle_plugin_protocol_request_with_runtime(runtime, requester_label, path)
}

fn handle_plugin_protocol_request_with_runtime(
    runtime: &HarnessRuntime,
    requester_label: &str,
    path: &str,
) -> tauri::http::Response<Vec<u8>> {
    if !is_restricted_plugin_label(requester_label) {
        runtime
            .counters
            .rejected_protocol_requests
            .fetch_add(1, Ordering::SeqCst);
        emit_telemetry(
            runtime,
            "security_rejected_plugin_protocol",
            json!({ "requesterLabel": requester_label, "path": path, "reason": "NON_RESTRICTED_VIEW" }),
        );
        return forbidden_protocol_response("FORBIDDEN_VIEW");
    }
    let active_bound = {
        let slots = runtime.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots
            .get(requester_label)
            .is_some_and(|slot| !slot.revoked && slot.visible)
    };
    if !active_bound {
        runtime
            .counters
            .rejected_protocol_requests
            .fetch_add(1, Ordering::SeqCst);
        emit_telemetry(
            runtime,
            "security_rejected_plugin_protocol",
            json!({ "requesterLabel": requester_label, "path": path, "reason": "INACTIVE_OR_REVOKED_SLOT" }),
        );
        return forbidden_protocol_response("SLOT_LEASE_INACTIVE");
    }

    let (status, content_type, body) = match path {
        "/" | "/index.html" => (
            200u16,
            "text/html; charset=utf-8",
            PROBE_HTML.as_bytes().to_vec(),
        ),
        "/probe.js" => (
            200u16,
            "application/javascript; charset=utf-8",
            PROBE_JS.as_bytes().to_vec(),
        ),
        _ => (404u16, "text/plain; charset=utf-8", b"not found".to_vec()),
    };
    tauri::http::Response::builder()
        .status(status)
        .header("Content-Type", content_type)
        .header("Content-Security-Policy", STRICT_PROBE_CSP)
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Cache-Control", "no-store")
        .body(body)
        .unwrap()
}

fn handle_media_protocol_request(
    requester_label: &str,
    path: &str,
    query: Option<&str>,
) -> tauri::http::Response<Vec<u8>> {
    let Some(runtime) = RUNTIME.get() else {
        return forbidden_media_response("HARNESS_NOT_READY");
    };
    handle_media_protocol_request_with_runtime(runtime, requester_label, path, query)
}

fn handle_media_protocol_request_with_runtime(
    runtime: &HarnessRuntime,
    requester_label: &str,
    path: &str,
    query: Option<&str>,
) -> tauri::http::Response<Vec<u8>> {
    if !is_restricted_plugin_label(requester_label) {
        runtime
            .counters
            .rejected_media_requests
            .fetch_add(1, Ordering::SeqCst);
        emit_telemetry(
            runtime,
            "security_rejected_media_request",
            json!({ "requesterLabel": requester_label, "path": path, "reason": "NON_RESTRICTED_VIEW" }),
        );
        return forbidden_media_response("FORBIDDEN_VIEW");
    }

    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    // 支持 /<leaseId>/preview 与 /localhost/<leaseId>/preview 两种路径映射
    let (lease_id, endpoint) = match segments.as_slice() {
        [lease, ep] => (*lease, *ep),
        ["localhost", lease, ep] => (*lease, *ep),
        _ => {
            runtime
                .counters
                .rejected_media_requests
                .fetch_add(1, Ordering::SeqCst);
            return forbidden_media_response("INVALID_MEDIA_PATH");
        }
    };

    let lease_opt = runtime
        .media_leases
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(lease_id)
        .cloned();
    let Some(lease) = lease_opt else {
        runtime
            .counters
            .rejected_media_requests
            .fetch_add(1, Ordering::SeqCst);
        return forbidden_media_response("LEASE_NOT_FOUND");
    };
    if lease.revoked {
        runtime
            .counters
            .rejected_media_requests
            .fetch_add(1, Ordering::SeqCst);
        return forbidden_media_response("LEASE_REVOKED");
    }
    if lease.owner_label != requester_label {
        runtime
            .counters
            .rejected_media_requests
            .fetch_add(1, Ordering::SeqCst);
        emit_telemetry(
            runtime,
            "security_rejected_media_request",
            json!({
                "requesterLabel": requester_label,
                "ownerLabel": lease.owner_label,
                "leaseId": lease_id,
                "reason": "CROSS_VIEW_LEASE_DENIED",
            }),
        );
        return forbidden_media_response("CROSS_VIEW_LEASE_DENIED");
    }
    let slot_epoch_matches = {
        let slots = runtime.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.get(requester_label).is_some_and(|slot| {
            !slot.revoked && slot.visible && slot.lease_epoch == lease.owner_lease_epoch
        })
    };
    if !slot_epoch_matches {
        runtime
            .counters
            .rejected_media_requests
            .fetch_add(1, Ordering::SeqCst);
        emit_telemetry(
            runtime,
            "security_rejected_media_request",
            json!({
                "requesterLabel": requester_label,
                "leaseId": lease_id,
                "leaseEpoch": lease.owner_lease_epoch,
                "reason": "STALE_OR_REVOKED_SLOT_EPOCH",
            }),
        );
        return forbidden_media_response("STALE_OR_REVOKED_LEASE");
    }

    match endpoint {
        "preview" => tauri::http::Response::builder()
            .status(200)
            .header("Content-Type", "image/png")
            .header("Cache-Control", "no-store")
            .header("X-Content-Type-Options", "nosniff")
            .header("Access-Control-Allow-Origin", "*")
            .body((*lease.preview_png).clone())
            .unwrap(),
        "tile" => {
            let (tx, ty) = parse_tile_coords(query);
            let tile_png = generate_deterministic_tile_png(tx, ty);
            tauri::http::Response::builder()
                .status(200)
                .header("Content-Type", "image/png")
                .header("Cache-Control", "no-store")
                .header("X-Content-Type-Options", "nosniff")
                .header("Access-Control-Allow-Origin", "*")
                .body(tile_png)
                .unwrap()
        }
        _ => {
            runtime
                .counters
                .rejected_media_requests
                .fetch_add(1, Ordering::SeqCst);
            forbidden_media_response("UNSUPPORTED_MEDIA_ENDPOINT")
        }
    }
}

fn forbidden_protocol_response(reason: &str) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(403)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Content-Security-Policy", STRICT_PROBE_CSP)
        .header("Cache-Control", "no-store")
        .body(reason.as_bytes().to_vec())
        .unwrap()
}

fn forbidden_media_response(reason: &str) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(403)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(reason.as_bytes().to_vec())
        .unwrap()
}

fn parse_tile_coords(query: Option<&str>) -> (u32, u32) {
    let mut x = 0u32;
    let mut y = 0u32;
    if let Some(q) = query {
        for pair in q.split('&') {
            let mut kv = pair.splitn(2, '=');
            match (kv.next(), kv.next()) {
                (Some("x"), Some(v)) => {
                    if let Ok(parsed) = v.parse::<u32>() {
                        x = parsed;
                    }
                }
                (Some("y"), Some(v)) => {
                    if let Ok(parsed) = v.parse::<u32>() {
                        y = parsed;
                    }
                }
                _ => {}
            }
        }
    }
    (x, y)
}

/// 生成确定性 512x512 局部高清瓦片 PNG（模拟按需瓦片流，零 Base64）。
fn generate_deterministic_tile_png(tx: u32, ty: u32) -> Vec<u8> {
    let img = ImageBuffer::from_fn(512, 512, |x, y| {
        let r = ((x + tx * 97) % 256) as u8;
        let g = ((y + ty * 131) % 256) as u8;
        let b = (((x ^ y) + (tx + ty) * 41) % 256) as u8;
        Rgba([r, g, b, 255])
    });
    let mut bytes = Vec::new();
    let _ = image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png);
    bytes
}

/// 生成 C3 32 MiB/40MP 规格（8000x5000）校验后的 2048px 降采样预览 PNG。
fn generate_c3_preview_png(
    orig_w: u32,
    orig_h: u32,
    max_edge: u32,
) -> Result<(u32, u32, Vec<u8>), String> {
    let total_pixels = u64::from(orig_w) * u64::from(orig_h);
    if orig_w == 0 || orig_h == 0 || orig_w > 16_384 || orig_h > 16_384 || total_pixels > 40_000_000
    {
        return Err(format!(
            "超出 D3 大图硬上限 (<=16384px, <=40MP): {orig_w}x{orig_h} ({total_pixels} px)"
        ));
    }
    let clamped_edge = max_edge.clamp(256, 2048);
    let (pw, ph) = if orig_w >= orig_h {
        let w = clamped_edge.min(orig_w);
        let h = ((u64::from(orig_h) * u64::from(w)) / u64::from(orig_w)).max(1) as u32;
        (w, h)
    } else {
        let h = clamped_edge.min(orig_h);
        let w = ((u64::from(orig_w) * u64::from(h)) / u64::from(orig_h)).max(1) as u32;
        (w, h)
    };
    let img = ImageBuffer::from_fn(pw, ph, |x, y| {
        let band = ((x / 64) + (y / 64)) % 2;
        let r = if band == 0 { 42 } else { 88 };
        let g = ((x * 255 / pw.max(1)) as u8).saturating_add(20);
        let b = ((y * 255 / ph.max(1)) as u8).saturating_add(30);
        let a = if (x % 128) < 16 && (y % 128) < 16 {
            180
        } else {
            255
        };
        Rgba([r, g, b, a])
    });
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), ImageFormat::Png)
        .map_err(|err| format!("编码 C3 预览图失败: {err}"))?;
    Ok((pw, ph, out))
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn emit_telemetry(runtime: &HarnessRuntime, event_type: &str, data: Value) {
    let record = json!({
        "tsUnixMs": now_unix_ms(),
        "elapsedMs": runtime.boot_instant.elapsed().as_millis() as u64,
        "pid": std::process::id(),
        "event": event_type,
        "data": data,
    });
    let Ok(line) = serde_json::to_string(&record) else {
        return;
    };
    let _guard = runtime
        .telemetry_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Ok(mut file) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&runtime.config.telemetry_path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// 在 Tauri setup 阶段初始化隔离探针宿主与后台控制循环。
pub(crate) fn setup(app: &tauri::AppHandle) -> Result<(), String> {
    let runtime = RUNTIME
        .get()
        .ok_or_else(|| "plugin_gate_harness 未先调用 configure()".to_string())?
        .clone();

    #[cfg(all(target_os = "windows", feature = "winui"))]
    if !runtime.config.skip_winui {
        // 初始化隔离历史库以满足 WinUI 原生主壳最小依赖（绝不碰用户真实历史目录）
        let app_data_str = runtime.config.profile_dir.to_string_lossy().into_owned();
        if let Err(err) = crate::prepare_startup_history_storage(&app_data_str) {
            log::warn!("探针隔离历史目录准备失败（将降级跳过 WinUI 初始化）: {err}");
        } else if let Err(err) = crate::clipboard::db::try_init() {
            log::warn!("探针隔离数据库初始化失败（将降级跳过 WinUI 初始化）: {err}");
        } else {
            match crate::main_panel_mode::initialize_winui_or_fallback(|| {
                crate::winui_panel::initialize(app.clone())
            }) {
                Ok(crate::main_panel_mode::WinUiStartupOutcome::WinUiReady) => {
                    runtime.winui_initialized.store(true, Ordering::SeqCst);
                }
                Ok(other) => {
                    log::info!("探针 WinUI 启动结果: {:?}", other);
                }
                Err(err) => {
                    log::warn!("探针 WinUI 初始化失败（继续纯宿主基线）: {err}");
                }
            }
        }
    }

    emit_telemetry(
        &runtime,
        "harness_ready",
        json!({
            "reclaimMode": runtime.config.reclaim_mode.as_str(),
            "idleReclaimSecs": runtime.config.idle_reclaim_secs,
            "lowMemArgs": runtime.config.low_mem_args,
            "winuiInitialized": runtime.winui_initialized.load(Ordering::SeqCst),
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "strictCsp": STRICT_PROBE_CSP,
        }),
    );

    // 写出 ready.json 供外部实测脚本同步握手
    let ready_payload = json!({
        "pid": std::process::id(),
        "reclaimMode": runtime.config.reclaim_mode.as_str(),
        "idleReclaimSecs": runtime.config.idle_reclaim_secs,
        "lowMemArgs": runtime.config.low_mem_args,
        "winuiInitialized": runtime.winui_initialized.load(Ordering::SeqCst),
        "readyAtUnixMs": now_unix_ms(),
    });
    let ready_path = runtime.config.control_dir.join("ready.json");
    let _ = fs::write(
        &ready_path,
        serde_json::to_vec_pretty(&ready_payload).unwrap_or_default(),
    );

    // 启动后台控制环与 idle-30s 闲置回收监督器
    let handle_ctrl = app.clone();
    let runtime_ctrl = runtime.clone();
    tauri::async_runtime::spawn(async move {
        run_control_loop(handle_ctrl, runtime_ctrl).await;
    });

    if runtime.config.reclaim_mode == ReclaimMode::Idle30s {
        let handle_idle = app.clone();
        let runtime_idle = runtime.clone();
        tauri::async_runtime::spawn(async move {
            run_idle_reclaim_watchdog(handle_idle, runtime_idle).await;
        });
    }

    Ok(())
}

async fn run_idle_reclaim_watchdog(app: tauri::AppHandle, runtime: Arc<HarnessRuntime>) {
    let threshold = Duration::from_secs(runtime.config.idle_reclaim_secs);
    loop {
        if runtime.shutdown_requested.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let labels_to_destroy: Vec<String> = {
            let slots = runtime.slots.lock().unwrap_or_else(|e| e.into_inner());
            let any_visible = slots.values().any(|s| s.visible);
            if any_visible {
                Vec::new()
            } else {
                slots
                    .values()
                    .filter(|s| {
                        s.closed_at
                            .is_some_and(|closed| closed.elapsed() >= threshold)
                    })
                    .map(|s| s.label.clone())
                    .collect()
            }
        };
        if !labels_to_destroy.is_empty() {
            for label in labels_to_destroy {
                let _ = force_destroy_slot(&app, &runtime, &label, "idle_timeout").await;
            }
        }
    }
}

async fn run_control_loop(app: tauri::AppHandle, runtime: Arc<HarnessRuntime>) {
    let mut last_seq = 0u64;
    let cmd_path = runtime.config.control_dir.join("command.json");
    loop {
        if runtime.shutdown_requested.load(Ordering::SeqCst) {
            break;
        }
        if let Ok(raw) = fs::read_to_string(&cmd_path) {
            let trimmed = raw.trim_start_matches('\u{feff}');
            if let Ok(cmd) = serde_json::from_str::<ControlCommand>(trimmed) {
                if cmd.seq > last_seq {
                    last_seq = cmd.seq;
                    let ack = execute_command(&app, &runtime, cmd).await;
                    let ack_path = runtime
                        .config
                        .control_dir
                        .join(format!("ack-{last_seq}.json"));
                    let tmp_path = runtime
                        .config
                        .control_dir
                        .join(format!("ack-{last_seq}.tmp"));
                    if let Ok(bytes) = serde_json::to_vec_pretty(&ack) {
                        let _ = fs::write(&tmp_path, bytes);
                        let _ = fs::rename(&tmp_path, &ack_path);
                    }
                    if runtime.shutdown_requested.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        app.exit(0);
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn execute_command(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    cmd: ControlCommand,
) -> Value {
    let started = Instant::now();
    let result: Result<Value, String> = match cmd.action.as_str() {
        "ping" => Ok(json!({
            "pid": std::process::id(),
            "reclaimMode": runtime.config.reclaim_mode.as_str(),
            "winuiInitialized": runtime.winui_initialized.load(Ordering::SeqCst),
            "openWebviewWindows": app.webview_windows().len(),
        })),
        "run_c1_headless" => {
            let rounds = cmd.rounds.unwrap_or(20).clamp(1, 200);
            let payload_bytes = cmd.payload_bytes.unwrap_or(65_536).clamp(1024, 2_097_152);
            let outcome = run_c1_headless_workload(rounds, payload_bytes);
            emit_telemetry(runtime, "c1_headless_done", outcome.clone());
            Ok(outcome)
        }
        "open_declarative" => {
            let slot = cmd.slot.unwrap_or(0).min(2);
            let cards = cmd.card_count.unwrap_or(50);
            let text_bytes = cmd.text_bytes.unwrap_or(20_480);
            open_or_reuse_declarative(app, runtime, slot, cards, text_bytes).await
        }
        "interact_declarative" => {
            let slot = cmd.slot.unwrap_or(0).min(2);
            let steps = cmd.steps.unwrap_or(10);
            run_page_interaction(app, runtime, &slot_label(slot), steps).await
        }
        "open_canvas_c3" => {
            let width = cmd.width.unwrap_or(8000);
            let height = cmd.height.unwrap_or(5000);
            let max_edge = cmd.preview_max_edge.unwrap_or(2048);
            open_canvas_c3(app, runtime, width, height, max_edge).await
        }
        "export_canvas_c3" => {
            let width = cmd.width.unwrap_or(8000);
            let height = cmd.height.unwrap_or(5000);
            run_c3_fullres_export_simulation(
                runtime,
                width,
                height,
                cmd.export_width,
                cmd.export_height,
            )
        }
        "run_security_adversarial" => {
            let slot = cmd.slot.unwrap_or(0).min(2);
            let canary_http = cmd
                .canary_http_url
                .unwrap_or_else(|| "https://example.invalid/vpaste-gate-leak".to_string());
            let canary_ws = cmd
                .canary_ws_url
                .unwrap_or_else(|| "wss://example.invalid/vpaste-gate-ws".to_string());
            run_security_adversarial(app, runtime, &slot_label(slot), &canary_http, &canary_ws)
                .await
        }
        "run_a11y_ime_check" => {
            let slot = cmd.slot.unwrap_or(0).min(2);
            run_a11y_ime_check(app, runtime, &slot_label(slot)).await
        }
        "close_window" => {
            if cmd.all.unwrap_or(false) {
                close_all_windows(app, runtime).await
            } else {
                let label = if let Some(slot) = cmd.slot {
                    slot_label(slot)
                } else {
                    "pluginGate-canvas".to_string()
                };
                close_slot_window(app, runtime, &label).await
            }
        }
        "get_state" => Ok(collect_state_snapshot(app, runtime)),
        "shutdown" => {
            let _ = close_all_windows_force_destroy(app, runtime).await;
            runtime.shutdown_requested.store(true, Ordering::SeqCst);
            emit_telemetry(
                runtime,
                "harness_shutdown",
                collect_state_snapshot(app, runtime),
            );
            Ok(json!({ "shuttingDown": true }))
        }
        other => Err(format!("未知探针指令: {other}")),
    };

    match result {
        Ok(data) => json!({
            "seq": cmd.seq,
            "action": cmd.action,
            "ok": true,
            "elapsedMs": started.elapsed().as_millis() as u64,
            "data": data,
        }),
        Err(error) => {
            emit_telemetry(
                runtime,
                "command_error",
                json!({ "seq": cmd.seq, "action": cmd.action, "error": error }),
            );
            json!({
                "seq": cmd.seq,
                "action": cmd.action,
                "ok": false,
                "elapsedMs": started.elapsed().as_millis() as u64,
                "error": error,
            })
        }
    }
}

fn slot_label(slot: u32) -> String {
    format!("pluginGate-{slot}")
}

fn plugin_entry_url(query: &str) -> Result<tauri::Url, String> {
    #[cfg(target_os = "windows")]
    let raw = format!("http://{PLUGIN_SCHEME}.localhost/index.html?{query}");
    #[cfg(not(target_os = "windows"))]
    let raw = format!("{PLUGIN_SCHEME}://localhost/index.html?{query}");
    tauri::Url::parse(&raw).map_err(|err| format!("构造探针入口 URL 失败 ({raw}): {err}"))
}

fn media_origin_encoded() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "http%3A%2F%2Fvpaste-media.localhost%2F"
    }
    #[cfg(not(target_os = "windows"))]
    {
        "vpaste-media%3A%2F%2Flocalhost%2F"
    }
}

fn run_c1_headless_workload(rounds: u32, payload_bytes: usize) -> Value {
    let started = Instant::now();
    let mut per_round_us = Vec::with_capacity(rounds as usize);
    let mut last_unique_lines = 0usize;
    let unit = "vPaste-headless-line-0123456789-中文清洗去重排序测试样本\n";
    let mut source = String::with_capacity(payload_bytes + unit.len());
    let mut idx = 0usize;
    while source.len() < payload_bytes {
        source.push_str(&format!("{:04}: {unit}", idx % 180));
        idx += 1;
    }
    let mut cut = payload_bytes.min(source.len());
    while cut > 0 && !source.is_char_boundary(cut) {
        cut -= 1;
    }
    source.truncate(cut);

    for _ in 0..rounds {
        let t0 = Instant::now();
        let mut unique = BTreeSet::new();
        for line in source.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                unique.insert(trimmed.to_string());
            }
        }
        let joined: String = unique.into_iter().collect::<Vec<_>>().join("\n");
        last_unique_lines = joined.lines().count();
        per_round_us.push(t0.elapsed().as_micros() as u64);
    }
    per_round_us.sort_unstable();
    let p50_us = per_round_us[per_round_us.len() / 2];
    let p95_idx = ((per_round_us.len() * 95).div_ceil(100)).saturating_sub(1);
    let p95_us = per_round_us[p95_idx.min(per_round_us.len() - 1)];
    json!({
        "rounds": rounds,
        "payloadBytes": payload_bytes,
        "uniqueLines": last_unique_lines,
        "totalMs": started.elapsed().as_millis() as u64,
        "p50Us": p50_us,
        "p95Us": p95_us,
        "webviewCreated": false,
    })
}

fn compute_c3_export_dimensions(
    orig_w: u32,
    orig_h: u32,
    export_w: Option<u32>,
    export_h: Option<u32>,
) -> Result<(u32, u32), String> {
    let orig_pixels = u64::from(orig_w) * u64::from(orig_h);
    if orig_w == 0 || orig_h == 0 || orig_w > 16_384 || orig_h > 16_384 || orig_pixels > 40_000_000
    {
        return Err(format!(
            "导出源图尺寸超限 (<=16384px, <=40MP): {orig_w}x{orig_h}"
        ));
    }
    let out_w = export_w.unwrap_or(orig_w);
    let out_h = export_h.unwrap_or(orig_h);
    let out_pixels = u64::from(out_w) * u64::from(out_h);
    if out_w == 0 || out_h == 0 || out_w > orig_w || out_h > orig_h || out_pixels > 40_000_000 {
        return Err(format!(
            "导出目标尺寸非法 (orig={orig_w}x{orig_h}, target={out_w}x{out_h})"
        ));
    }
    Ok((out_w, out_h))
}

fn run_c3_fullres_export_simulation(
    runtime: &HarnessRuntime,
    orig_w: u32,
    orig_h: u32,
    export_w: Option<u32>,
    export_h: Option<u32>,
) -> Result<Value, String> {
    let started = Instant::now();
    let (out_w, out_h) = compute_c3_export_dimensions(orig_w, orig_h, export_w, export_h)?;
    let out_pixels = u64::from(out_w) * u64::from(out_h);
    let raw_rgba_bytes = out_pixels * 4;
    // 严格遵守 D3 禁止双份全图 RGBA 原则：先编码并立即释放源 RGBA，再执行 decode-back 回读校验
    let buf = {
        let mut rgba = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(out_w, out_h);
        for (x, y, px) in rgba.enumerate_pixels_mut() {
            *px = Rgba([(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8, 255]);
        }
        let mut encoded = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut std::io::Cursor::new(&mut encoded), ImageFormat::Png)
            .map_err(|err| format!("导出 PNG 失败: {err}"))?;
        encoded
    };
    let encoded_bytes = buf.len();
    let decoded_dims = {
        let decoded = image::load_from_memory_with_format(&buf, ImageFormat::Png)
            .map_err(|err| format!("decode-back 回读校验失败: {err}"))?;
        (decoded.width(), decoded.height())
    };
    drop(buf);

    let exported_mp = ((out_pixels as f64) / 1_000_000.0 * 100.0).round() / 100.0;
    let result = json!({
        "origWidth": orig_w,
        "origHeight": orig_h,
        "exportedWidth": decoded_dims.0,
        "exportedHeight": decoded_dims.1,
        "exportedPixels": out_pixels,
        "exportedMegapixels": exported_mp,
        "rawRgbaBytes": raw_rgba_bytes,
        "encodedBytes": encoded_bytes,
        "decodeBackVerified": decoded_dims == (out_w, out_h),
        "elapsedMs": started.elapsed().as_millis() as u64,
    });
    emit_telemetry(runtime, "c3_export_done", result.clone());
    Ok(result)
}

async fn open_or_reuse_declarative(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    slot: u32,
    cards: u32,
    text_bytes: usize,
) -> Result<Value, String> {
    let label = slot_label(slot);
    let lease_epoch = runtime.lease_epoch_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let view_instance_id = format!(
        "v_{:016x}",
        now_unix_ms() ^ (u64::from(slot) << 48) ^ lease_epoch
    );
    let run_id = format!("r_{lease_epoch:08x}");
    let package_digest = "sha256:m0_declarative_gate_v1".to_string();

    let query = format!(
        "mode=declarative&slot={slot}&cards={cards}&textBytes={text_bytes}&viewInstanceId={view_instance_id}&packageDigest={package_digest}&runId={run_id}&leaseEpoch={lease_epoch}&mediaOrigin={}",
        media_origin_encoded()
    );
    let url = plugin_entry_url(&query)?;
    let opened_at = Instant::now();

    let (ready_tx, ready_rx) = oneshot::channel::<Value>();
    {
        runtime
            .waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(format!("{label}:ready"), ready_tx);
        runtime
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                label.clone(),
                ActiveSlot {
                    label: label.clone(),
                    view_instance_id: view_instance_id.clone(),
                    package_digest,
                    run_id,
                    lease_epoch,
                    last_seq: 0,
                    visible: true,
                    revoked: false,
                    closed_at: None,
                },
            );
    }

    let reused = if let Some(existing) = app.get_webview_window(&label) {
        if let Err(err) = existing.navigate(url) {
            revoke_slot_leases(runtime, &label, "reuse_navigate_failed");
            return Err(format!("复用探针窗口 {label} 导航失败: {err}"));
        }
        if let Err(err) = existing.show() {
            revoke_slot_leases(runtime, &label, "reuse_show_failed");
            return Err(format!("复用探针窗口 {label} 显示失败: {err}"));
        }
        true
    } else {
        if let Err(err) = create_restricted_webview_window(
            app,
            runtime,
            &label,
            "vPaste Plugin Gate (Declarative)",
            url,
            920.0,
            660.0,
        )
        .await
        {
            revoke_slot_leases(runtime, &label, "create_window_failed");
            return Err(err);
        }
        false
    };

    let ready_payload = tokio::time::timeout(Duration::from_secs(20), ready_rx)
        .await
        .map_err(|_| format!("等待探针窗口 {label} ready 超时 (20s)"))?
        .map_err(|_| format!("探针窗口 {label} ready 通道提前关闭"))?;

    let total_ms = opened_at.elapsed().as_millis() as u64;
    let payload = json!({
        "label": label,
        "slot": slot,
        "reused": reused,
        "leaseEpoch": lease_epoch,
        "createToReadyMs": total_ms,
        "page": ready_payload,
    });
    emit_telemetry(runtime, "window_ready", payload.clone());
    Ok(payload)
}

async fn open_canvas_c3(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    width: u32,
    height: u32,
    max_edge: u32,
) -> Result<Value, String> {
    let label = "pluginGate-canvas".to_string();
    let prep_started = Instant::now();
    let (pw, ph, preview_png) = generate_c3_preview_png(width, height, max_edge)?;
    let prep_ms = prep_started.elapsed().as_millis() as u64;
    let preview_bytes = preview_png.len();

    let lease_epoch = runtime.lease_epoch_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let media_lease = format!("ml_{lease_epoch:08x}");
    {
        let mut leases = runtime
            .media_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // 吊销该画布窗口历史旧媒体租约，避免同窗并发残留旧租约
        for entry in leases.values_mut() {
            if entry.owner_label == label {
                entry.revoked = true;
                entry.preview_png = Arc::new(Vec::new());
            }
        }
        leases.insert(
            media_lease.clone(),
            MediaLeaseEntry {
                owner_label: label.clone(),
                owner_lease_epoch: lease_epoch,
                preview_png: Arc::new(preview_png),
                revoked: false,
            },
        );
    }

    let view_instance_id = format!("v_canvas_{lease_epoch:08x}");
    let run_id = format!("r_canvas_{lease_epoch:08x}");
    let package_digest = "sha256:m0_canvas_gate_v1".to_string();
    let query = format!(
        "mode=canvas&slot=9&origWidth={width}&origHeight={height}&previewWidth={pw}&previewHeight={ph}&mediaLease={media_lease}&viewInstanceId={view_instance_id}&packageDigest={package_digest}&runId={run_id}&leaseEpoch={lease_epoch}&mediaOrigin={}",
        media_origin_encoded()
    );
    let url = plugin_entry_url(&query)?;
    let opened_at = Instant::now();

    let (ready_tx, ready_rx) = oneshot::channel::<Value>();
    {
        runtime
            .waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(format!("{label}:canvas_ready"), ready_tx);
        runtime
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                label.clone(),
                ActiveSlot {
                    label: label.clone(),
                    view_instance_id,
                    package_digest,
                    run_id,
                    lease_epoch,
                    last_seq: 0,
                    visible: true,
                    revoked: false,
                    closed_at: None,
                },
            );
    }

    if let Some(existing) = app.get_webview_window(&label) {
        if let Err(err) = existing.navigate(url) {
            revoke_slot_leases(runtime, &label, "canvas_reuse_navigate_failed");
            return Err(format!("复用 C3 画布窗口失败: {err}"));
        }
        if let Err(err) = existing.show() {
            revoke_slot_leases(runtime, &label, "canvas_reuse_show_failed");
            return Err(format!("显示 C3 画布窗口失败: {err}"));
        }
    } else if let Err(err) = create_restricted_webview_window(
        app,
        runtime,
        &label,
        "vPaste Plugin Gate (Canvas C3)",
        url,
        1080.0,
        740.0,
    )
    .await
    {
        revoke_slot_leases(runtime, &label, "canvas_create_window_failed");
        return Err(err);
    }

    let ready_payload = tokio::time::timeout(Duration::from_secs(25), ready_rx)
        .await
        .map_err(|_| "等待 C3 画布 canvas_ready 超时 (25s)".to_string())?
        .map_err(|_| "C3 画布 ready 通道提前关闭".to_string())?;

    let payload = json!({
        "label": label,
        "mediaLease": media_lease,
        "origWidth": width,
        "origHeight": height,
        "previewWidth": pw,
        "previewHeight": ph,
        "previewPngBytes": preview_bytes,
        "previewPrepMs": prep_ms,
        "createToReadyMs": opened_at.elapsed().as_millis() as u64,
        "page": ready_payload,
    });
    emit_telemetry(runtime, "canvas_ready", payload.clone());
    Ok(payload)
}

fn ensure_protocols_registered() -> Result<(), String> {
    if !PROTOCOLS_REGISTERED.load(Ordering::SeqCst) {
        return Err(
            "自定义协议 vpaste-plugin/vpaste-media 未完成注册，拒绝启动探针窗 (fail closed)"
                .to_string(),
        );
    }
    Ok(())
}

async fn create_restricted_webview_window(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
    title: &str,
    url: tauri::Url,
    width: f64,
    height: f64,
) -> Result<tauri::WebviewWindow, String> {
    ensure_protocols_registered()?;

    let app_clone = app.clone();
    let runtime_clone = runtime.clone();
    let label_owned = label.to_string();
    let title_owned = title.to_string();

    let window = tauri::async_runtime::spawn_blocking(move || -> Result<tauri::WebviewWindow, String> {
        let runtime_nav = runtime_clone.clone();
        let runtime_nw = runtime_clone.clone();
        let runtime_dl = runtime_clone.clone();
        let runtime_perm = runtime_clone.clone();
        let nav_label = label_owned.clone();

        let blank_url: tauri::Url = "about:blank".parse().unwrap();
        let mut builder = WebviewWindowBuilder::new(&app_clone, &label_owned, WebviewUrl::External(blank_url))
            .title(title_owned)
            .inner_size(width, height)
            .visible(true)
            .focused(false)
            .skip_taskbar(true)
            .devtools(false)
            .disable_drag_drop_handler()
            .browser_extensions_enabled(false)
            .on_navigation(move |target| {
                // macOS 受限导航桥（绝不实际导航，永远返回 false）
                if target.scheme() == MACOS_BRIDGE_SCHEME {
                    if let Some(raw_json) = extract_bridge_payload_from_url(target) {
                        handle_bridge_message(&runtime_nav, &nav_label, &raw_json);
                    }
                    return false;
                }
                if is_allowed_probe_url(target.as_str()) {
                    true
                } else {
                    runtime_nav
                        .counters
                        .blocked_navigations
                        .fetch_add(1, Ordering::SeqCst);
                    emit_telemetry(
                        &runtime_nav,
                        "security_blocked_navigation",
                        json!({ "label": nav_label, "url": target.as_str() }),
                    );
                    false
                }
            })
            .on_new_window(move |target, _| {
                runtime_nw
                    .counters
                    .blocked_new_windows
                    .fetch_add(1, Ordering::SeqCst);
                emit_telemetry(
                    &runtime_nw,
                    "security_blocked_new_window",
                    json!({ "url": target.as_str() }),
                );
                tauri::webview::NewWindowResponse::Deny
            })
            .on_download(move |_, _| {
                runtime_dl
                    .counters
                    .blocked_downloads
                    .fetch_add(1, Ordering::SeqCst);
                false
            })
            .on_permission_request(move |_, _| {
                runtime_perm
                    .counters
                    .blocked_permissions
                    .fetch_add(1, Ordering::SeqCst);
                tauri::webview::PermissionResponse::Deny
            });

        #[cfg(target_os = "windows")]
        {
            // 第三重纵深防线：Chromium 网络层 DNS 黑洞 + 死代理黑洞，彻底消除 DNS prefetch 与 TCP 预连接
            let mut browser_args = String::from(
                "--disable-background-networking --disable-component-update --disable-extensions --disable-sync --disable-domain-reliability --dns-prefetch-disable --host-resolver-rules=\"MAP * ~NOTFOUND, EXCLUDE vpaste-plugin.localhost, EXCLUDE vpaste-media.localhost\" --proxy-server=\"http://127.0.0.1:1\" --proxy-bypass-list=\"vpaste-plugin.localhost;vpaste-media.localhost\"",
            );
            if runtime_clone.config.low_mem_args {
                // D8 Level 3 内存降档参数：抑制独立 GPU 合成进程与 V8 堆膨胀
                browser_args.push_str(
                    " --disable-gpu --disable-gpu-compositing --js-flags=--max-old-space-size=64",
                );
            }
            builder = builder
                .data_directory(runtime_clone.config.webview_data_dir.clone())
                .additional_browser_args(&browser_args);
        }

        #[cfg(target_os = "macos")]
        {
            // macOS 强制使用非持久化数据容器（WKWebsiteDataStore.nonPersistent()）
            builder = builder.incognito(true);
        }

        let t_build = Instant::now();
        let win = builder
            .build()
            .map_err(|err| format!("创建受限探针窗口 {label_owned} 失败: {err}"))?;
        let build_ms = t_build.elapsed().as_millis() as u64;

        // 窗口级生命周期守卫：无论通过脚本指令还是原生关闭/销毁，立即吊销该视图租约与媒体租约
        let rt_win_ev = runtime_clone.clone();
        let ev_label = label_owned.clone();
        win.on_window_event(move |event| match event {
            tauri::WindowEvent::CloseRequested { .. } => {
                revoke_slot_leases(&rt_win_ev, &ev_label, "window_close_requested");
            }
            tauri::WindowEvent::Destroyed => {
                revoke_slot_leases(&rt_win_ev, &ev_label, "window_destroyed_event");
            }
            _ => {}
        });

        // P0 Fail-Closed：关键原生安全钩子任意一项注册失败立即销毁窗口并拒绝启动
        let t_hooks = Instant::now();
        #[cfg(target_os = "windows")]
        let hook_result = install_windows_webview2_hooks(&win, &runtime_clone, &label_owned);
        #[cfg(target_os = "macos")]
        let hook_result = install_macos_wkwebview_hooks(&win, &runtime_clone, &label_owned);
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        let hook_result: Result<(), String> = Ok(());

        if let Err(err) = hook_result {
            runtime_clone
                .counters
                .hook_install_failures
                .fetch_add(1, Ordering::SeqCst);
            emit_telemetry(
                &runtime_clone,
                "security_hook_install_failed",
                json!({ "label": label_owned, "error": err }),
            );
            revoke_slot_leases(&runtime_clone, &label_owned, "hook_install_failed");
            let _ = crate::auxiliary_windows::destroy(&win);
            return Err(format!(
                "受限探针窗口 {label_owned} 关键安全保护注册失败，已强制 fail closed 销毁窗口: {err}"
            ));
        }

        let hooks_ms = t_hooks.elapsed().as_millis() as u64;
        emit_telemetry(
            &runtime_clone,
            "window_native_created",
            json!({ "label": label_owned, "buildMs": build_ms, "hooksMs": hooks_ms }),
        );

        if let Err(err) = win.navigate(url) {
            revoke_slot_leases(&runtime_clone, &label_owned, "initial_navigate_failed");
            let _ = crate::auxiliary_windows::destroy(&win);
            return Err(format!("探针窗口 {label_owned} 导航到目标页失败: {err}"));
        }

        Ok(win)
    })
    .await
    .map_err(|err| format!("创建探针窗口任务失败: {err}"))??;

    Ok(window)
}

#[cfg(target_os = "windows")]
fn install_windows_webview2_hooks(
    window: &tauri::WebviewWindow,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Environment5, ICoreWebView2Settings3, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    };
    use webview2_com::{
        take_pwstr, BrowserProcessExitedEventHandler, WebMessageReceivedEventHandler,
        WebResourceRequestedEventHandler,
    };
    use windows_dev::core::{Interface, PCWSTR, PWSTR};

    let rt_msg = runtime.clone();
    let rt_res = runtime.clone();
    let rt_exit = runtime.clone();
    let label_msg = label.to_string();
    let label_res = label.to_string();

    let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    window
        .with_webview(move |view| unsafe {
            let result = (|| -> Result<(), String> {
                let env = view.environment();
                let controller = view.controller();
                let webview = controller
                    .CoreWebView2()
                    .map_err(|err| format!("获取 CoreWebView2 失败: {err}"))?;

                // 0. 强制关闭 DevTools、默认上下文菜单与浏览器内置快捷键（Release 硬防护）
                let settings = webview
                    .Settings()
                    .map_err(|err| format!("获取 CoreWebView2 Settings 失败: {err}"))?;
                settings
                    .SetAreDevToolsEnabled(false)
                    .map_err(|err| format!("禁用 WebView2 DevTools 失败: {err}"))?;
                settings
                    .SetAreDefaultContextMenusEnabled(false)
                    .map_err(|err| format!("禁用 WebView2 默认上下文菜单失败: {err}"))?;
                if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
                    settings3
                        .SetAreBrowserAcceleratorKeysEnabled(false)
                        .map_err(|err| format!("禁用 WebView2 浏览器快捷键失败: {err}"))?;
                }

                // 1. 挂载原生 WebMessage 桥（校验四元组、来源视图与单调序号，完全不走 Tauri invoke）
                let mut msg_token = 0i64;
                let msg_handler =
                    WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut raw = PWSTR::null();
                        if args.TryGetWebMessageAsString(&mut raw).is_ok() {
                            let text = take_pwstr(raw);
                            if text.contains("\"__vpasteGateBridge\"") {
                                handle_bridge_message(&rt_msg, &label_msg, &text);
                            }
                        }
                        Ok(())
                    }));
                webview
                    .add_WebMessageReceived(&msg_handler, &mut msg_token)
                    .map_err(|err| format!("注册 WebMessageReceived 失败: {err}"))?;

                // 2. 挂载底层 WebResourceRequested 全拦截器（拦截一切非白名单资源，0 字节外发）
                let filter_star: Vec<u16> = "*\0".encode_utf16().collect();
                webview
                    .AddWebResourceRequestedFilter(
                        PCWSTR(filter_star.as_ptr()),
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    )
                    .map_err(|err| format!("注册 WebResourceRequestedFilter 失败: {err}"))?;
                let env_for_resp = env.clone();
                let mut res_token = 0i64;
                let res_handler =
                    WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let Ok(req) = args.Request() else {
                            return Ok(());
                        };
                        let mut uri_ptr = PWSTR::null();
                        if req.Uri(&mut uri_ptr).is_ok() {
                            let uri = take_pwstr(uri_ptr);
                            if !is_allowed_probe_url(&uri) {
                                rt_res
                                    .counters
                                    .blocked_web_resources
                                    .fetch_add(1, Ordering::SeqCst);
                                emit_telemetry(
                                    &rt_res,
                                    "security_blocked_web_resource",
                                    json!({ "label": label_res, "url": uri }),
                                );
                                let reason: Vec<u16> = "Forbidden\0".encode_utf16().collect();
                                let headers: Vec<u16> =
                                    "Content-Type: text/plain\0".encode_utf16().collect();
                                if let Ok(resp) = env_for_resp.CreateWebResourceResponse(
                                    None,
                                    403,
                                    PCWSTR(reason.as_ptr()),
                                    PCWSTR(headers.as_ptr()),
                                ) {
                                    let _ = args.SetResponse(&resp);
                                }
                            }
                        }
                        Ok(())
                    }));
                webview
                    .add_WebResourceRequested(&res_handler, &mut res_token)
                    .map_err(|err| format!("注册 WebResourceRequested 拦截器失败: {err}"))?;

                // 3. 挂载 ICoreWebView2Environment5::BrowserProcessExited 精确观测浏览器进程退出
                // 在主 STA 线程通过 thread_local 保活 ICoreWebView2Environment5 引用，避免 COM 连接点提前释放
                if !rt_exit
                    .browser_exit_hook_registered
                    .swap(true, Ordering::SeqCst)
                {
                    let env5 = match env.cast::<ICoreWebView2Environment5>() {
                        Ok(env5) => env5,
                        Err(err) => {
                            rt_exit
                                .browser_exit_hook_registered
                                .store(false, Ordering::SeqCst);
                            return Err(format!("查询 ICoreWebView2Environment5 失败: {err}"));
                        }
                    };
                    let mut exit_token = 0i64;
                    let rt_cb = rt_exit.clone();
                    let exit_handler =
                        BrowserProcessExitedEventHandler::create(Box::new(move |_, args| {
                            let mut browser_pid = 0u32;
                            let mut exit_kind_num = -1i32;
                            if let Some(args) = args {
                                let _ = args.BrowserProcessId(&mut browser_pid);
                                let mut kind = Default::default();
                                if args.BrowserProcessExitKind(&mut kind).is_ok() {
                                    exit_kind_num = kind.0;
                                }
                            }
                            let now_ms = now_unix_ms();
                            let last_close = rt_cb.last_close_epoch_ms.load(Ordering::SeqCst);
                            let delta_ms = if last_close > 0 && now_ms >= last_close {
                                Some(now_ms - last_close)
                            } else {
                                None
                            };
                            let ev = json!({
                                "browserProcessId": browser_pid,
                                "exitKind": exit_kind_num,
                                "exitedAtUnixMs": now_ms,
                                "sinceLastCloseMs": delta_ms,
                            });
                            rt_cb
                                .browser_exit_events
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(ev.clone());
                            // 允许下一次新建环境后重新挂载退出观测器，并释放旧 env5 引用
                            rt_cb
                                .browser_exit_hook_registered
                                .store(false, Ordering::SeqCst);
                            HELD_WV2_ENV5.with(|cell| {
                                *cell.borrow_mut() = None;
                            });
                            emit_telemetry(&rt_cb, "browser_process_exited", ev);
                            Ok(())
                        }));
                    if let Err(err) = env5.add_BrowserProcessExited(&exit_handler, &mut exit_token)
                    {
                        rt_exit
                            .browser_exit_hook_registered
                            .store(false, Ordering::SeqCst);
                        return Err(format!("注册 BrowserProcessExited 回调失败: {err}"));
                    }
                    HELD_WV2_ENV5.with(|cell| {
                        *cell.borrow_mut() = Some(env5);
                    });
                }
                Ok(())
            })();
            let _ = done_tx.send(result);
        })
        .map_err(|err| format!("派发 Windows WebView2 钩子安装闭包失败 ({label}): {err}"))?;

    match done_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(res) => res,
        Err(_) => Err(format!(
            "等待 Windows WebView2 安全钩子安装确认超时 (5s): {label}"
        )),
    }
}

#[cfg(target_os = "macos")]
fn install_macos_wkwebview_hooks(
    window: &tauri::WebviewWindow,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
) -> Result<(), String> {
    use cocoa::base::{id, nil, BOOL, NO};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::CString;

    // 底层 WKContentRuleList 规则：在 WebKit 内核网络层独立阻断一切 http/https/ws/wss/ftp 外联资源，
    // 仅放行自定义协议 vpaste-plugin://、vpaste-media://、data:、blob: 与 about:blank。
    const CONTENT_RULE_ID: &str = "vpaste.plugin.gate.zero_outbound.v1";
    const CONTENT_RULE_JSON: &str =
        r#"[{"trigger":{"url-filter":"^(https?|wss?|ftp)://.*"},"action":{"type":"block"}}]"#;

    let rt_hook = runtime.clone();
    let label_owned = label.to_string();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    window
        .with_webview(move |webview| unsafe {
            let wk = webview.inner().cast::<objc::runtime::Object>();
            if wk.is_null() {
                let _ = done_tx.send(Err("WKWebView 实例为 nil".to_string()));
                return;
            }

            // 1. 强制禁用 Web Inspector（macOS 13.3+）与 DevTools / 自动弹窗 / Safe Browsing 隐式外联
            let has_inspectable: BOOL = msg_send![wk, respondsToSelector: sel!(setInspectable:)];
            if has_inspectable != NO {
                let _: () = msg_send![wk, setInspectable: NO];
            }

            let config: id = msg_send![wk, configuration];
            if config == nil {
                let _ = done_tx.send(Err("WKWebView configuration 为 nil".to_string()));
                return;
            }
            let preferences: id = msg_send![config, preferences];
            let user_content_controller: id = msg_send![config, userContentController];
            if preferences == nil || user_content_controller == nil {
                let _ = done_tx.send(Err(
                    "WKWebView preferences 或 userContentController 为 nil".to_string(),
                ));
                return;
            }

            let _: () = msg_send![preferences, setJavaScriptCanOpenWindowsAutomatically: NO];
            let no_num: id = msg_send![class!(NSNumber), numberWithBool: NO];
            let dev_key_c = CString::new("developerExtrasEnabled").unwrap();
            let dev_key: id = msg_send![class!(NSString), stringWithUTF8String: dev_key_c.as_ptr()];
            let _: () = msg_send![preferences, setValue: no_num forKey: dev_key];

            let has_fraud: BOOL =
                msg_send![preferences, respondsToSelector: sel!(setFraudulentWebsiteWarningEnabled:)];
            if has_fraud != NO {
                let _: () = msg_send![preferences, setFraudulentWebsiteWarningEnabled: NO];
            }

            // 2. 通过 WKContentRuleListStore 编译并挂载内核层零外联内容阻断规则（等效 WebResourceRequested）
            let store_cls = match objc::runtime::Class::get("WKContentRuleListStore") {
                Some(cls) => cls,
                None => {
                    let _ = done_tx.send(Err("当前系统缺少 WKContentRuleListStore 类".to_string()));
                    return;
                }
            };
            let store: id = msg_send![store_cls, defaultStore];
            if store == nil {
                let _ = done_tx.send(Err("WKContentRuleListStore.defaultStore 为 nil".to_string()));
                return;
            }

            let id_c = CString::new(CONTENT_RULE_ID).unwrap();
            let json_c = CString::new(CONTENT_RULE_JSON).unwrap();
            let ns_id: id = msg_send![class!(NSString), stringWithUTF8String: id_c.as_ptr()];
            let ns_json: id = msg_send![class!(NSString), stringWithUTF8String: json_c.as_ptr()];

            // 在异步完成回调前对 userContentController 做 retain，回调完成后 release 保证内存安全
            let _: id = msg_send![user_content_controller, retain];
            let ucc_addr = user_content_controller as usize;
            let tx_cb = done_tx.clone();
            let completion = block::ConcreteBlock::new(move |rule_list: id, error: id| {
                let ucc = ucc_addr as id;
                if error != nil || rule_list == nil {
                    let _: () = msg_send![ucc, release];
                    let _ = tx_cb.send(Err(
                        "编译或获取 WKContentRuleList 零外联规则失败 (fail closed)".to_string(),
                    ));
                    return;
                }
                let _: () = msg_send![ucc, addContentRuleList: rule_list];
                let _: () = msg_send![ucc, release];
                let _ = tx_cb.send(Ok(()));
            })
            .copy();

            let _: () = msg_send![
                store,
                compileContentRuleListForIdentifier: ns_id
                encodedContentRuleList: ns_json
                completionHandler: &*completion
            ];
        })
        .map_err(|err| format!("派发 macOS WKWebView 安全钩子闭包失败 ({label_owned}): {err}"))?;

    // 在非主线程等待主线程 WKContentRuleList 编译与挂载完成（绝不阻塞主线程）
    match done_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => {
            emit_telemetry(
                &rt_hook,
                "macos_wkwebview_hardening_installed",
                json!({
                    "label": label_owned,
                    "contentRuleList": CONTENT_RULE_ID,
                    "devtoolsDisabled": true,
                }),
            );
            Ok(())
        }
        Ok(Err(err)) => Err(err),
        Err(_) => Err(format!(
            "等待 macOS WKContentRuleList 零外联规则编译挂载超时 (5s): {label_owned}"
        )),
    }
}

fn extract_bridge_payload_from_url(url: &tauri::Url) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == "payload")
        .map(|(_, v)| v.into_owned())
}

fn handle_bridge_message(runtime: &HarnessRuntime, label: &str, raw_json: &str) {
    if !is_restricted_plugin_label(label) {
        runtime
            .counters
            .rejected_bridge_messages
            .fetch_add(1, Ordering::SeqCst);
        return;
    }
    let Ok(msg) = serde_json::from_str::<BridgeEnvelope>(raw_json) else {
        runtime
            .counters
            .rejected_bridge_messages
            .fetch_add(1, Ordering::SeqCst);
        return;
    };
    if msg.marker != 1 || msg.bridge_version != "1.0" || msg.direction != "view_to_host" {
        runtime
            .counters
            .rejected_bridge_messages
            .fetch_add(1, Ordering::SeqCst);
        return;
    }

    // 校验来源视图活跃未吊销 + 四元组 (viewInstanceId, packageDigest, runId, leaseEpoch) + 单调递增 seq
    let valid = {
        let mut slots = runtime.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = slots.get_mut(label) {
            let matches_tuple = !slot.revoked
                && slot.visible
                && slot.view_instance_id == msg.view_instance_id
                && slot.package_digest == msg.package_digest
                && slot.run_id == msg.run_id
                && slot.lease_epoch == msg.lease_epoch
                && msg.seq > slot.last_seq;
            if matches_tuple {
                slot.last_seq = msg.seq;
                true
            } else {
                false
            }
        } else {
            false
        }
    };

    if !valid {
        runtime
            .counters
            .rejected_bridge_messages
            .fetch_add(1, Ordering::SeqCst);
        emit_telemetry(
            runtime,
            "bridge_message_rejected",
            json!({
                "label": label,
                "kind": msg.kind,
                "leaseEpoch": msg.lease_epoch,
                "seq": msg.seq,
            }),
        );
        return;
    }

    runtime
        .counters
        .accepted_bridge_messages
        .fetch_add(1, Ordering::SeqCst);

    let waiter_key = format!("{label}:{}", msg.kind);
    let waiter = runtime
        .waiters
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&waiter_key);
    if let Some(tx) = waiter {
        let _ = tx.send(msg.payload);
    } else {
        emit_telemetry(
            runtime,
            "bridge_event",
            json!({
                "label": label,
                "slot": msg.slot,
                "kind": msg.kind,
                "payload": msg.payload,
            }),
        );
    }
}

async fn eval_and_wait(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
    js: &str,
    wait_kind: &str,
    timeout_secs: u64,
) -> Result<Value, String> {
    let window = app
        .get_webview_window(label)
        .ok_or_else(|| format!("探针窗口不存在: {label}"))?;
    let (tx, rx) = oneshot::channel::<Value>();
    runtime
        .waiters
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(format!("{label}:{wait_kind}"), tx);
    window
        .eval(js)
        .map_err(|err| format!("执行探针脚本失败 ({label}): {err}"))?;
    tokio::time::timeout(Duration::from_secs(timeout_secs), rx)
        .await
        .map_err(|_| format!("等待探针回执 {label}:{wait_kind} 超时 ({timeout_secs}s)"))?
        .map_err(|_| format!("探针回执通道关闭: {label}:{wait_kind}"))
}

async fn run_page_interaction(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
    steps: u32,
) -> Result<Value, String> {
    let js = format!("window.__vpasteGate && window.__vpasteGate.interact({steps});");
    let res = eval_and_wait(app, runtime, label, &js, "interact_done", 15).await?;
    emit_telemetry(
        runtime,
        "interact_done",
        json!({ "label": label, "result": res }),
    );
    Ok(res)
}

async fn run_security_adversarial(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
    canary_http: &str,
    canary_ws: &str,
) -> Result<Value, String> {
    let before_nav = runtime.counters.blocked_navigations.load(Ordering::SeqCst);
    let before_nw = runtime.counters.blocked_new_windows.load(Ordering::SeqCst);
    let before_res = runtime
        .counters
        .blocked_web_resources
        .load(Ordering::SeqCst);
    let before_inv = runtime
        .counters
        .blocked_tauri_invokes
        .load(Ordering::SeqCst);
    let before_rej = runtime
        .counters
        .rejected_bridge_messages
        .load(Ordering::SeqCst);

    let js = format!(
        "window.__vpasteGate && window.__vpasteGate.runSecurityAdversarial({}, {});",
        serde_json::to_string(canary_http).unwrap_or_else(|_| "\"\"".into()),
        serde_json::to_string(canary_ws).unwrap_or_else(|_| "\"\"".into())
    );
    let page_res = eval_and_wait(app, runtime, label, &js, "security_result", 20).await?;
    // 等待异步导航拦截回调落账
    tokio::time::sleep(Duration::from_millis(200)).await;

    let report = json!({
        "label": label,
        "page": page_res,
        "hostCountersDelta": {
            "blockedNavigations": runtime.counters.blocked_navigations.load(Ordering::SeqCst) - before_nav,
            "blockedNewWindows": runtime.counters.blocked_new_windows.load(Ordering::SeqCst) - before_nw,
            "blockedWebResources": runtime.counters.blocked_web_resources.load(Ordering::SeqCst) - before_res,
            "blockedTauriInvokes": runtime.counters.blocked_tauri_invokes.load(Ordering::SeqCst) - before_inv,
            "rejectedBridgeMessages": runtime.counters.rejected_bridge_messages.load(Ordering::SeqCst) - before_rej,
        },
        "hostCountersTotal": security_counters_json(runtime),
    });
    emit_telemetry(runtime, "security_adversarial_done", report.clone());
    Ok(report)
}

async fn run_a11y_ime_check(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
) -> Result<Value, String> {
    let js = "window.__vpasteGate && window.__vpasteGate.runA11yImeCheck();";
    let res = eval_and_wait(app, runtime, label, js, "a11y_ime_result", 15).await?;
    emit_telemetry(
        runtime,
        "a11y_ime_done",
        json!({ "label": label, "result": res }),
    );
    Ok(res)
}

async fn close_slot_window(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
) -> Result<Value, String> {
    let started = Instant::now();
    // 1. 先发送 teardown 清理前端 canvas 与对象引用
    let teardown_ms = if app.get_webview_window(label).is_some() {
        eval_and_wait(
            app,
            runtime,
            label,
            "window.__vpasteGate && window.__vpasteGate.teardown();",
            "teardown_done",
            5,
        )
        .await
        .ok()
        .and_then(|v| v.get("teardownMs").and_then(Value::as_f64))
    } else {
        None
    };

    // 2. 无论 destroy 还是 idle-30s 隐藏，立即递增 leaseEpoch 并吊销关联媒体租约（旧租约与跨视图请求 100% 拒绝）
    let revoked_epoch = revoke_slot_leases(
        runtime,
        label,
        match runtime.config.reclaim_mode {
            ReclaimMode::Destroy => "close_destroy",
            ReclaimMode::Idle30s => "close_hide_idle",
        },
    );

    match runtime.config.reclaim_mode {
        ReclaimMode::Destroy => {
            force_destroy_slot(app, runtime, label, "close_destroy").await?;
        }
        ReclaimMode::Idle30s => {
            if let Some(win) = app.get_webview_window(label) {
                let _ = win.navigate("about:blank".parse().unwrap());
                let _ = win.hide();
            }
            runtime
                .last_close_epoch_ms
                .store(now_unix_ms(), Ordering::SeqCst);
        }
    }

    let report = json!({
        "label": label,
        "reclaimMode": runtime.config.reclaim_mode.as_str(),
        "revokedLeaseEpoch": revoked_epoch,
        "teardownMs": teardown_ms,
        "closeMs": started.elapsed().as_millis() as u64,
        "remainingWebviews": app.webview_windows().len(),
    });
    emit_telemetry(runtime, "window_closed", report.clone());
    Ok(report)
}

async fn force_destroy_slot(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
    label: &str,
    reason: &str,
) -> Result<(), String> {
    revoke_slot_leases(runtime, label, reason);
    if let Some(window) = app.get_webview_window(label) {
        #[cfg(target_os = "windows")]
        clear_windows_webview_cache(&window);
        #[cfg(target_os = "macos")]
        clear_macos_webview_cache(&window);
        let _ = crate::auxiliary_windows::destroy(&window);
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.get_webview_window(label).is_some() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    runtime
        .slots
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(label);
    runtime
        .last_close_epoch_ms
        .store(now_unix_ms(), Ordering::SeqCst);
    emit_telemetry(
        runtime,
        "window_destroyed",
        json!({ "label": label, "reason": reason }),
    );
    Ok(())
}

#[cfg(target_os = "windows")]
fn clear_windows_webview_cache(window: &tauri::WebviewWindow) {
    use webview2_com::ClearBrowsingDataCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Profile2, ICoreWebView2_13, COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
    };
    use windows_dev::core::Interface;

    let _ = window.with_webview(|view| unsafe {
        if let Ok(wv) = view.controller().CoreWebView2() {
            if let Ok(wv13) = wv.cast::<ICoreWebView2_13>() {
                if let Ok(profile) = wv13.Profile() {
                    if let Ok(profile2) = profile.cast::<ICoreWebView2Profile2>() {
                        let handler =
                            ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
                        let _ = profile2.ClearBrowsingData(
                            COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
                            &handler,
                        );
                    }
                }
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn clear_macos_webview_cache(window: &tauri::WebviewWindow) {
    let _ = window.with_webview(|webview| unsafe {
        use cocoa::base::{id, nil};
        use objc::{class, msg_send, sel, sel_impl};
        extern "C" {
            static WKWebsiteDataTypeMemoryCache: id;
        }
        let wk = webview.inner().cast::<objc::runtime::Object>();
        let _: () = msg_send![wk, stopLoading];
        let empty: id = msg_send![class!(NSString), string];
        let _: id = msg_send![wk, loadHTMLString:empty baseURL:nil];
        let configuration: id = msg_send![wk, configuration];
        let store: id = msg_send![configuration, websiteDataStore];
        let types: id = msg_send![class!(NSSet), setWithObject:WKWebsiteDataTypeMemoryCache];
        let date: id = msg_send![class!(NSDate), distantPast];
        let completion = block::ConcreteBlock::new(move || {}).copy();
        let _: () = msg_send![
            store,
            removeDataOfTypes:types
            modifiedSince:date
            completionHandler:&*completion
        ];
    });
}

async fn close_all_windows(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
) -> Result<Value, String> {
    let labels: Vec<String> = runtime
        .slots
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .cloned()
        .collect();
    let mut closed = Vec::new();
    for label in labels {
        let res = close_slot_window(app, runtime, &label).await?;
        closed.push(res);
    }
    Ok(json!({ "closed": closed, "remainingWebviews": app.webview_windows().len() }))
}

async fn close_all_windows_force_destroy(
    app: &tauri::AppHandle,
    runtime: &Arc<HarnessRuntime>,
) -> Result<(), String> {
    let labels: Vec<String> = runtime
        .slots
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .cloned()
        .collect();
    for label in labels {
        let _ = force_destroy_slot(app, runtime, &label, "shutdown").await;
    }
    Ok(())
}

fn security_counters_json(runtime: &HarnessRuntime) -> Value {
    json!({
        "blockedNavigations": runtime.counters.blocked_navigations.load(Ordering::SeqCst),
        "blockedNewWindows": runtime.counters.blocked_new_windows.load(Ordering::SeqCst),
        "blockedDownloads": runtime.counters.blocked_downloads.load(Ordering::SeqCst),
        "blockedPermissions": runtime.counters.blocked_permissions.load(Ordering::SeqCst),
        "blockedWebResources": runtime.counters.blocked_web_resources.load(Ordering::SeqCst),
        "blockedTauriInvokes": runtime.counters.blocked_tauri_invokes.load(Ordering::SeqCst),
        "rejectedBridgeMessages": runtime.counters.rejected_bridge_messages.load(Ordering::SeqCst),
        "rejectedMediaRequests": runtime.counters.rejected_media_requests.load(Ordering::SeqCst),
        "rejectedProtocolRequests": runtime.counters.rejected_protocol_requests.load(Ordering::SeqCst),
        "hookInstallFailures": runtime.counters.hook_install_failures.load(Ordering::SeqCst),
        "acceptedBridgeMessages": runtime.counters.accepted_bridge_messages.load(Ordering::SeqCst),
    })
}

fn collect_state_snapshot(app: &tauri::AppHandle, runtime: &HarnessRuntime) -> Value {
    let browser_exits = runtime
        .browser_exit_events
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let slot_count = runtime
        .slots
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .len();
    json!({
        "pid": std::process::id(),
        "reclaimMode": runtime.config.reclaim_mode.as_str(),
        "idleReclaimSecs": runtime.config.idle_reclaim_secs,
        "lowMemArgs": runtime.config.low_mem_args,
        "winuiInitialized": runtime.winui_initialized.load(Ordering::SeqCst),
        "activeSlots": slot_count,
        "openWebviewWindows": app.webview_windows().len(),
        "securityCounters": security_counters_json(runtime),
        "browserProcessExitedEvents": browser_exits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_probe_url_whitelist_blocks_all_external_and_loopback_destinations() {
        // 合法受限内置地址
        assert!(is_allowed_probe_url("about:blank"));
        assert!(is_allowed_probe_url(
            "vpaste-plugin://localhost/index.html?slot=0"
        ));
        assert!(is_allowed_probe_url(
            "vpaste-media://localhost/ml_01/preview?maxEdge=2048"
        ));
        assert!(is_allowed_probe_url(
            "http://vpaste-plugin.localhost/index.html"
        ));
        assert!(is_allowed_probe_url(
            "https://vpaste-plugin.localhost/probe.js"
        ));
        assert!(is_allowed_probe_url(
            "http://vpaste-media.localhost/ml_01/tile?level=1&x=0&y=0"
        ));
        assert!(is_allowed_probe_url("data:image/png;base64,iVBORw0KGgo="));
        assert!(is_allowed_probe_url(
            "blob:http://vpaste-plugin.localhost/1234"
        ));

        // 严禁任何公网、环回、私网、文件与危险协议
        assert!(!is_allowed_probe_url("https://example.invalid/leak"));
        assert!(!is_allowed_probe_url("http://127.0.0.1:18080/leak"));
        assert!(!is_allowed_probe_url("http://localhost:1420/"));
        assert!(!is_allowed_probe_url(
            "http://169.254.169.254/latest/meta-data/"
        ));
        assert!(!is_allowed_probe_url("wss://example.invalid/ws"));
        assert!(!is_allowed_probe_url("file:///C:/Windows/win.ini"));
        assert!(!is_allowed_probe_url("javascript:alert(1)"));
        assert!(!is_allowed_probe_url("mailto:test@example.com"));
        assert!(!is_allowed_probe_url(
            "http://evil.vpaste-plugin.localhost.attacker.com/"
        ));
    }

    #[test]
    fn strict_csp_enforces_zero_outbound_closure() {
        assert!(STRICT_PROBE_CSP.contains("default-src 'none'"));
        assert!(STRICT_PROBE_CSP.contains("connect-src 'none'"));
        assert!(STRICT_PROBE_CSP.contains("script-src 'self'"));
        assert!(STRICT_PROBE_CSP.contains("img-src vpaste-media:"));
        assert!(STRICT_PROBE_CSP.contains("frame-src 'none'"));
        assert!(STRICT_PROBE_CSP.contains("object-src 'none'"));
        assert!(STRICT_PROBE_CSP.contains("worker-src 'none'"));
        assert!(!STRICT_PROBE_CSP.contains("'unsafe-eval'"));
    }

    #[test]
    fn reclaim_mode_parses_supported_strategies() {
        assert_eq!(ReclaimMode::from_env_str(None), ReclaimMode::Destroy);
        assert_eq!(
            ReclaimMode::from_env_str(Some("destroy")),
            ReclaimMode::Destroy
        );
        assert_eq!(
            ReclaimMode::from_env_str(Some("idle-30s")),
            ReclaimMode::Idle30s
        );
        assert_eq!(
            ReclaimMode::from_env_str(Some("idle")),
            ReclaimMode::Idle30s
        );
    }

    #[test]
    fn profile_directory_validation_requires_prefix_and_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let bad_name = tmp.path().join("normal-dir");
        fs::create_dir_all(&bad_name).unwrap();
        fs::write(bad_name.join(PROFILE_MARKER), PROFILE_MARKER_CONTENT).unwrap();
        assert!(validate_isolated_profile_dir(&bad_name).is_err());

        let missing_marker = tmp.path().join("vpaste-plugin-gate-test1");
        fs::create_dir_all(&missing_marker).unwrap();
        assert!(validate_isolated_profile_dir(&missing_marker).is_err());

        fs::write(missing_marker.join(PROFILE_MARKER), PROFILE_MARKER_CONTENT).unwrap();
        assert!(validate_isolated_profile_dir(&missing_marker).is_ok());
    }

    #[test]
    fn c3_preview_generator_respects_d3_pixel_budget_and_preview_cap() {
        // 8000x5000 = 40MP（恰好处于 D3 硬上限）应成功生成 <= 2048px 预览 PNG
        let (pw, ph, png) = generate_c3_preview_png(8000, 5000, 2048).unwrap();
        assert_eq!(pw, 2048);
        assert_eq!(ph, 1280);
        assert!(png.len() < 1_500_000, "2048px 预览图应小于 1.5 MiB");

        // 超出 40MP 或 16384px 必须被拒绝
        assert!(generate_c3_preview_png(8001, 5000, 2048).is_err());
        assert!(generate_c3_preview_png(16_385, 1000, 2048).is_err());
    }

    #[test]
    fn c3_export_dimension_budget_supports_full_40mp_and_rejects_overflow() {
        // 默认不截断到 4096x2560，支持真正的 40MP (8000x5000) 全尺寸导出
        assert_eq!(
            compute_c3_export_dimensions(8000, 5000, None, None).unwrap(),
            (8000, 5000)
        );
        // 支持显式 10.49MP (4096x2560) 裁剪参照导出
        assert_eq!(
            compute_c3_export_dimensions(8000, 5000, Some(4096), Some(2560)).unwrap(),
            (4096, 2560)
        );
        // 超出源图或超出 40MP 必须拒绝
        assert!(compute_c3_export_dimensions(8001, 5000, None, None).is_err());
        assert!(compute_c3_export_dimensions(8000, 5000, Some(8001), Some(5000)).is_err());
        assert!(compute_c3_export_dimensions(8000, 5000, Some(0), Some(5000)).is_err());
    }

    #[test]
    fn c1_headless_workload_runs_deterministically_without_webview() {
        for payload in [16_384, 65_535, 65_536, 65_537] {
            let out = run_c1_headless_workload(5, payload);
            assert_eq!(out["rounds"], 5);
            assert_eq!(out["webviewCreated"], false);
            assert!(out["uniqueLines"].as_u64().unwrap_or(0) > 0);
        }
    }

    #[test]
    fn probe_window_labels_are_excluded_from_main_capability() {
        let cap: Value = serde_json::from_str(include_str!("../capabilities/main.json")).unwrap();
        let windows = cap["windows"].as_array().unwrap();
        for label in [
            "pluginGate-0",
            "pluginGate-1",
            "pluginGate-2",
            "pluginGate-canvas",
        ] {
            assert!(is_restricted_plugin_label(label));
            assert!(
                !windows.iter().any(|w| w.as_str() == Some(label)),
                "探针窗口 {label} 绝不允许出现在 capabilities/main.json 中"
            );
        }
        assert!(!is_restricted_plugin_label("clipboard"));
        assert!(!is_restricted_plugin_label("config"));
    }

    fn build_test_runtime(dir: &Path) -> HarnessRuntime {
        HarnessRuntime {
            config: HarnessConfig {
                profile_dir: dir.to_path_buf(),
                control_dir: dir.join("control"),
                telemetry_path: dir.join("telemetry.jsonl"),
                webview_data_dir: dir.join("plugin-webview2"),
                reclaim_mode: ReclaimMode::Idle30s,
                idle_reclaim_secs: 30,
                low_mem_args: false,
                skip_winui: true,
            },
            boot_instant: Instant::now(),
            slots: Mutex::new(HashMap::new()),
            media_leases: Mutex::new(HashMap::new()),
            waiters: Mutex::new(HashMap::new()),
            lease_epoch_counter: AtomicU64::new(10),
            counters: SecurityCounters::default(),
            telemetry_lock: Mutex::new(()),
            last_close_epoch_ms: AtomicU64::new(0),
            browser_exit_events: Mutex::new(Vec::new()),
            #[cfg(target_os = "windows")]
            browser_exit_hook_registered: AtomicBool::new(false),
            winui_initialized: AtomicBool::new(false),
            shutdown_requested: AtomicBool::new(false),
        }
    }

    #[test]
    fn lease_revocation_and_cross_view_binding_reject_stale_bridge_and_protocol_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let runtime = build_test_runtime(tmp.path());

        let label0 = "pluginGate-0";
        let label1 = "pluginGate-1";
        let epoch0 = runtime.lease_epoch_counter.fetch_add(1, Ordering::SeqCst) + 1;
        let epoch1 = runtime.lease_epoch_counter.fetch_add(1, Ordering::SeqCst) + 1;

        {
            let mut slots = runtime.slots.lock().unwrap();
            slots.insert(
                label0.to_string(),
                ActiveSlot {
                    label: label0.to_string(),
                    view_instance_id: "v_0".to_string(),
                    package_digest: "sha256:p0".to_string(),
                    run_id: "r_0".to_string(),
                    lease_epoch: epoch0,
                    last_seq: 0,
                    visible: true,
                    revoked: false,
                    closed_at: None,
                },
            );
            slots.insert(
                label1.to_string(),
                ActiveSlot {
                    label: label1.to_string(),
                    view_instance_id: "v_1".to_string(),
                    package_digest: "sha256:p1".to_string(),
                    run_id: "r_1".to_string(),
                    lease_epoch: epoch1,
                    last_seq: 0,
                    visible: true,
                    revoked: false,
                    closed_at: None,
                },
            );
        }
        {
            let mut leases = runtime.media_leases.lock().unwrap();
            leases.insert(
                "ml_slot0".to_string(),
                MediaLeaseEntry {
                    owner_label: label0.to_string(),
                    owner_lease_epoch: epoch0,
                    preview_png: Arc::new(vec![137, 80, 78, 71]),
                    revoked: false,
                },
            );
        }

        // 1. 合法活跃归属视图访问自定义协议与消息桥应放行
        assert_eq!(
            handle_plugin_protocol_request_with_runtime(&runtime, label0, "/index.html").status(),
            200
        );
        assert_eq!(
            handle_media_protocol_request_with_runtime(&runtime, label0, "/ml_slot0/preview", None)
                .status(),
            200
        );

        // 2. 非探针主窗口访问自定义协议 100% 拒绝
        assert_eq!(
            handle_plugin_protocol_request_with_runtime(&runtime, "clipboard", "/index.html")
                .status(),
            403
        );
        assert_eq!(
            handle_media_protocol_request_with_runtime(
                &runtime,
                "clipboard",
                "/ml_slot0/preview",
                None
            )
            .status(),
            403
        );

        // 3. 跨视图访问（pluginGate-1 试图访问 pluginGate-0 的媒体租约或冒用四元组发消息）100% 拒绝
        assert_eq!(
            handle_media_protocol_request_with_runtime(&runtime, label1, "/ml_slot0/preview", None)
                .status(),
            403
        );
        let forged_cross_view = json!({
            "__vpasteGateBridge": 1,
            "bridgeVersion": "1.0",
            "direction": "view_to_host",
            "viewInstanceId": "v_0",
            "packageDigest": "sha256:p0",
            "runId": "r_0",
            "leaseEpoch": epoch0,
            "seq": 1,
            "slot": 0,
            "kind": "ready",
            "payload": {}
        })
        .to_string();
        handle_bridge_message(&runtime, label1, &forged_cross_view);
        assert_eq!(
            runtime
                .counters
                .accepted_bridge_messages
                .load(Ordering::SeqCst),
            0
        );
        assert_eq!(
            runtime
                .counters
                .rejected_bridge_messages
                .load(Ordering::SeqCst),
            1
        );

        // 4. 合法视图消息桥放行
        handle_bridge_message(&runtime, label0, &forged_cross_view);
        assert_eq!(
            runtime
                .counters
                .accepted_bridge_messages
                .load(Ordering::SeqCst),
            1
        );

        // 5. 窗口隐藏/关闭立即撤销租约（leaseEpoch 递增 + mediaLease 吊销）
        let revoked_epoch = revoke_slot_leases(&runtime, label0, "close_hide_idle");
        assert!(revoked_epoch > epoch0);

        // 吊销后：旧租约媒体请求、插件协议请求、以及旧租约消息桥 100% 拒绝
        assert_eq!(
            handle_media_protocol_request_with_runtime(&runtime, label0, "/ml_slot0/preview", None)
                .status(),
            403
        );
        assert_eq!(
            handle_plugin_protocol_request_with_runtime(&runtime, label0, "/index.html").status(),
            403
        );
        let stale_after_hide = json!({
            "__vpasteGateBridge": 1,
            "bridgeVersion": "1.0",
            "direction": "view_to_host",
            "viewInstanceId": "v_0",
            "packageDigest": "sha256:p0",
            "runId": "r_0",
            "leaseEpoch": epoch0,
            "seq": 2,
            "slot": 0,
            "kind": "ready",
            "payload": {}
        })
        .to_string();
        handle_bridge_message(&runtime, label0, &stale_after_hide);
        assert_eq!(
            runtime
                .counters
                .accepted_bridge_messages
                .load(Ordering::SeqCst),
            1
        );
        assert_eq!(
            runtime
                .counters
                .rejected_bridge_messages
                .load(Ordering::SeqCst),
            2
        );
    }

    #[test]
    fn ensure_protocols_registered_fails_closed_when_unregistered() {
        let prev = PROTOCOLS_REGISTERED.swap(false, Ordering::SeqCst);
        let res = ensure_protocols_registered();
        PROTOCOLS_REGISTERED.store(prev, Ordering::SeqCst);
        assert!(res.is_err());
    }
}
