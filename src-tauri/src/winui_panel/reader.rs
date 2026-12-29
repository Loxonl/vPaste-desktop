//! The lightweight reader is private to the Windows WinUI experiment.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::{Emitter, Manager};
use windows::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{GetForegroundWindow, IsChild, IsWindowVisible},
};

static EPOCH: AtomicU64 = AtomicU64::new(0);
static NATIVE: AtomicU64 = AtomicU64::new(0);
static FOCUS_MAIN: AtomicU64 = AtomicU64::new(0);
static ACTIVE_IMAGE: Mutex<Option<(u64, ImageTarget)>> = Mutex::new(None);

#[derive(Clone)]
enum ImageTarget {
    History(String),
    File(String),
}

fn publish_image_target(generation: u64, target: Option<ImageTarget>) {
    *ACTIVE_IMAGE
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = target.map(|target| (generation, target));
}

fn image_target(generation: u64) -> Option<ImageTarget> {
    let active = ACTIVE_IMAGE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let (published, target) = active.as_ref()?;
    (*published == generation && current(generation)).then(|| target.clone())
}

pub(super) fn image_ocr_target(argument: &str) -> Option<(u64, String)> {
    let generation = argument.parse().ok()?;
    match image_target(generation)? {
        ImageTarget::History(hash) => Some((generation, hash)),
        ImageTarget::File(_) => None,
    }
}

pub(super) async fn copy_image(app: tauri::AppHandle, argument: &str) -> Result<Value, String> {
    let generation = argument.parse().unwrap_or_default();
    let target = image_target(generation).ok_or("The image preview is no longer current")?;
    let _guard = super::ClipboardActionGuard::acquire()?;
    match target {
        ImageTarget::History(hash) => {
            crate::copy_history_record(app, hash, false, None).await?;
        }
        ImageTarget::File(path) => {
            tauri::async_runtime::spawn_blocking(move || {
                crate::copy(app, path, "Image".into(), None, None)
            })
            .await
            .map_err(|error| error.to_string())??;
        }
    }
    Ok(json!({"generation":generation}))
}

fn native_body(item_type: &str, rich_html: &str, has_rich_format: bool, text_bytes: usize) -> bool {
    matches!(item_type, "Text" | "TextFile" | "Image" | "Color" | "File")
        && !has_rich_format
        && rich_html.trim().is_empty()
        && (item_type != "Text" || text_bytes <= 2 * 1024 * 1024)
}

pub(super) fn geometry(size: crate::PreviewWindowSize, area: crate::ScreenBounds) -> Value {
    let fit = (area.width / size.width)
        .min(area.height / size.height)
        .min(1.0);
    let width = size.width * fit;
    let height = size.height * fit;
    json!({
        "x": ((area.x + (area.width - width) / 2.0) * area.scale_factor).round(),
        "y": ((area.y + (area.height - height) / 2.0) * area.scale_factor).round(),
        "width": (width * area.scale_factor).round().max(1.0),
        "height": (height * area.scale_factor).round().max(1.0)
    })
}

pub(super) fn prepare(
    hash: &str,
    area: crate::ScreenBounds,
    mode: crate::PreviewMode,
) -> Result<Option<Value>, String> {
    // 使用与共享预览一致的预算与富文本标记：256 KiB–1 MiB 的富文本与超限富文本
    // 都应交回共享 WebView 阅读器，避免原生纯文本阅读器静默丢失富文本渲染或格式不可用提示。
    let (item, rich_render, has_rich_format) =
        crate::clipboard::history_preview_payload(hash, mode)?;
    let rich_html = rich_render
        .as_ref()
        .map_or("", |render| render.html.as_str());
    let item_type = item.item_type.to_string();
    if !native_body(
        &item_type,
        rich_html,
        has_rich_format,
        item.content.len().max(item.text_content.len()),
    ) {
        return Ok(None);
    }
    let mut body = match item_type.as_str() {
        "Text" | "TextFile" => {
            let text = crate::clipboard::plain_text_preview(hash)?;
            json!({"kind":"text", "text":text.text, "truncated":text.truncated})
        }
        "Image" => {
            let source = if item.content.is_empty() {
                &item.preview_content
            } else {
                &item.content
            };
            let asset = crate::image_preview_asset_path(source)?;
            json!({"kind":"image", "imagePath":asset, "copyHash":hash, "canOcr":true})
        }
        "Color" => {
            let Some(color) = super::native_color(&item.content) else {
                return Ok(None);
            };
            json!({"kind":"color", "text":item.content, "color":color})
        }
        "File" => {
            let info = crate::build_file_preview_info(item.content.clone())?;
            let file_name = std::path::Path::new(&info.display_path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("")
                .to_string();
            match info.kind.as_str() {
                "pdf-preview" => return Ok(None),
                "text-preview" => {
                    let text = crate::read_preview_text_file(info.display_path.clone())?;
                    json!({"kind":"text", "text":text.text, "truncated":text.truncated,
                        "caption": file_name, "detail":info.display_path})
                }
                "single-preview" if !info.preview_path.is_empty() => {
                    let asset = crate::image_preview_asset_path(&info.preview_path)?;
                    json!({"kind":"image", "imagePath":asset, "copyPath":info.preview_path,
                        "caption": file_name, "detail":info.display_path})
                }
                _ => json!({"kind":"files", "text":info.paths.join("\n"),
                    "caption":file_name, "missing":!info.exists,
                    "count":info.paths.len(), "directory":info.contains_directories,
                    "batch":info.kind == "multiple",
                    "file":super::file_icons::presentation(&info,
                        crate::language::native_code(&crate::config::get().multilingual))}),
            }
        }
        _ => return Ok(None),
    };
    // A pathological string can expand when JSON-escaped; keep the private
    // bridge's 4 MiB limit and use the existing reader for larger payloads.
    if serde_json::to_vec(&body)
        .map_err(|error| error.to_string())?
        .len()
        > 3 * 1024 * 1024
    {
        return Ok(None);
    }
    let asset = body["imagePath"].as_str().unwrap_or("");
    if body["kind"] == "image" {
        if let Ok((width, height)) = image::image_dimensions(asset) {
            body["imageWidth"] = json!(width);
            body["imageHeight"] = json!(height);
        }
        body["checkerboard"] = json!(true);
    }
    let asset = body["imagePath"].as_str().unwrap_or("");
    let size = crate::preview_window_size(
        &item_type,
        &item.content,
        &item.preview_content,
        asset,
        "",
        area,
    );
    body["rect"] = geometry(size, area);
    let tokens: Value = serde_json::from_str(include_str!("../../../src/ui/motion/tokens.json"))
        .expect("checked shared motion tokens");
    body["durationMs"] = json!(tokens["duration"]["standard"].as_f64().expect("duration") * 1000.0);
    body["easing"] = tokens["easing"]["enter"].clone();
    body["itemType"] = json!(item_type);
    Ok(Some(body))
}

pub(super) fn begin(request: u64) {
    crate::PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
    EPOCH.store(request, Ordering::Release);
    NATIVE.store(0, Ordering::Release);
    publish_image_target(request, None);
    super::send_response(0, "nativeReaderBegin", Ok(json!({"generation":request})));
}

fn apply_show_focus_guards(mode: crate::PreviewMode, is_ocr: bool) {
    if mode.takes_focus() {
        crate::PREVIEW_PINNED.store(false, Ordering::SeqCst);
        crate::WINUI_IMAGE_TEXT_PREVIEW.store(is_ocr, Ordering::SeqCst);
        crate::begin_preview_opening_grace(true);
        crate::begin_preview_focus_handoff();
    } else {
        crate::begin_preview_opening_grace(false);
    }
}

pub(super) fn show(
    app: &tauri::AppHandle,
    mut body: Value,
    request: u64,
    mode: crate::PreviewMode,
) {
    // Snapshot only the handle before taking the pending lock. The owning
    // native STA reads its bounds at content commit, after any image decoding.
    let handoff_window = app
        .get_webview_window("clipboardPreview")
        .and_then(|window| window.hwnd().ok())
        .map(|hwnd| HWND(hwnd.0 as isize))
        .filter(|hwnd| unsafe { IsWindowVisible(*hwnd).as_bool() });
    // The same lock serializes reservations and closure. A worker that loses
    // its generation cannot overwrite the newer renderer or its ready callback.
    let mut pending = crate::PREVIEW_PENDING
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !super::preview::current(request) {
        return;
    }
    crate::PREVIEW_REQUESTS.cancel();
    crate::WINUI_PDF_PREVIEW.store(false, Ordering::SeqCst);
    *pending = None;
    apply_show_focus_guards(mode, body["kind"] == "ocr");
    NATIVE.store(request, Ordering::Release);
    // 操作绑定后端已经接受的图片，原始路径和记录 ID 无需回传自界面。
    let copy_hash = body
        .as_object_mut()
        .and_then(|data| data.remove("copyHash"));
    let copy_path = body
        .as_object_mut()
        .and_then(|data| data.remove("copyPath"));
    publish_image_target(
        request,
        match (copy_hash, copy_path) {
            (Some(Value::String(hash)), _) => Some(ImageTarget::History(hash)),
            (_, Some(Value::String(path))) => Some(ImageTarget::File(path)),
            _ => None,
        },
    );
    body["generation"] = json!(request);
    if let Some(window) = handoff_window {
        body["handoffWindow"] = json!(window.0 as usize);
    }
    let rect = &body["rect"];
    let cursor_inside = crate::cursor_physical_position().is_some_and(|point| {
        let (x, y) = (f64::from(point.x), f64::from(point.y));
        let left = rect["x"].as_f64().unwrap_or(0.0);
        let top = rect["y"].as_f64().unwrap_or(0.0);
        x >= left
            && y >= top
            && x < left + rect["width"].as_f64().unwrap_or(0.0)
            && y < top + rect["height"].as_f64().unwrap_or(0.0)
    });
    let focus = crate::preview_focus::commit_focus_target(
        mode.takes_focus(),
        cursor_inside,
        body["kind"] == "ocr",
    );
    FOCUS_MAIN.store(
        if focus == Some(crate::preview_focus::FocusTarget::Clipboard) {
            request
        } else {
            0
        },
        Ordering::Release,
    );
    body["takesFocus"] = json!(focus == Some(crate::preview_focus::FocusTarget::Preview));
    body["hover"] = json!(mode == crate::PreviewMode::Hover);
    super::send_response(0, "nativeReader", Ok(body));
}

pub(super) fn current(generation: u64) -> bool {
    generation != 0 && NATIVE.load(Ordering::Acquire) == generation
}

pub(super) fn hide(request: u64) {
    crate::PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
    EPOCH.store(request, Ordering::Release);
    NATIVE.store(0, Ordering::Release);
    publish_image_target(request, None);
    super::send_response(0, "nativeReaderHide", Ok(json!({"generation":request})));
}

pub(super) fn retire() {
    crate::PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
    NATIVE.store(0, Ordering::Release);
    publish_image_target(0, None);
    super::send_response(
        0,
        "nativeReaderHide",
        Ok(json!({"generation":EPOCH.load(Ordering::Acquire)})),
    );
}

fn window() -> Option<HWND> {
    if !crate::main_panel_mode::winui() {
        return None;
    }
    let panel = super::api().ok()?;
    // SAFETY: this export only snapshots an atomic, process-owned HWND.
    let window = HWND(unsafe { (panel.reader_handle)() } as isize);
    (window.0 != 0 && unsafe { IsWindowVisible(window).as_bool() }).then_some(window)
}

pub(super) fn visible() -> bool {
    window().is_some()
}

pub(super) fn visible_rect() -> Option<RECT> {
    let window = window()?;
    // 统一在 Per-Monitor V2 上下文中查询物理外框，避免调用线程 DPI 上下文不同导致交接矩形虚拟化偏移。
    super::layout::physical_geometry(window).map(|(_, bounds, _)| bounds)
}

pub(super) fn foreground() -> bool {
    window().is_some_and(|window| {
        let foreground = unsafe { GetForegroundWindow() };
        window == foreground || unsafe { IsChild(window, foreground).as_bool() }
    })
}

pub(super) fn cursor_inside() -> bool {
    window()
        .zip(crate::cursor_physical_position())
        .is_some_and(|(window, point)| {
            super::layout::physical_geometry(window).is_some_and(|(_, bounds, _)| {
                point.x >= bounds.left
                    && point.x < bounds.right
                    && point.y >= bounds.top
                    && point.y < bounds.bottom
            })
        })
}

pub(super) fn handle(app: &tauri::AppHandle, operation: &str, argument: &str) -> bool {
    if !matches!(
        operation,
        "nativeReaderEnter"
            | "nativeReaderLeave"
            | "nativeReaderBlur"
            | "nativeReaderCancelled"
            | "nativeReaderPin"
            | "nativeReaderUnpin"
            | "nativeReaderReady"
    ) {
        return false;
    }
    let Ok(request) = argument.parse::<u64>() else {
        return true;
    };
    if request == 0 || EPOCH.load(Ordering::Acquire) != request {
        return true;
    }
    match operation {
        "nativeReaderEnter" => super::preview::pointer_changed(true),
        "nativeReaderLeave" => super::preview::pointer_changed(false),
        "nativeReaderBlur" => crate::handle_preview_focus_lost(app.clone()),
        "nativeReaderCancelled" if NATIVE.load(Ordering::Acquire) == request => {
            super::preview::cancel_hover(app);
        }
        "nativeReaderPin" | "nativeReaderUnpin" if NATIVE.load(Ordering::Acquire) == request => {
            let pinned = operation == "nativeReaderPin";
            crate::PREVIEW_PINNED.store(pinned, Ordering::SeqCst);
            if pinned {
                super::preview::pinned();
                crate::cancel_preview_content();
                crate::PREVIEW_HOVER.store(false, Ordering::SeqCst);
                crate::PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
            }
        }
        "nativeReaderReady" if NATIVE.load(Ordering::Acquire) == request => {
            let app = app.clone();
            let owned = app.clone();
            // Never synchronously query Tauri while it might be waiting for
            // this WinUI callback. Only retire the old renderer after commit.
            let _ = app.run_on_main_thread(move || {
                if NATIVE.load(Ordering::Acquire) != request {
                    return;
                }
                if let Some(window) = tauri::Manager::get_webview_window(&owned, "clipboardPreview")
                {
                    let transfer_focus = window.is_focused().unwrap_or(false)
                        || crate::is_native_window_foreground(&window, "native reader handoff");
                    // The native show already invalidated old shared work
                    // under PREVIEW_PENDING. Do not cancel again here: a newer
                    // request can be preparing on a worker while this runs.
                    crate::browser_preview::clear(&owned);
                    let _ = window.emit("preview-clear", ());
                    let _ = window.hide();
                    if transfer_focus
                        && !crate::PREVIEW_HOVER.load(Ordering::SeqCst)
                        && FOCUS_MAIN.load(Ordering::Acquire) != request
                    {
                        crate::begin_preview_focus_handoff();
                        super::preview::focus_reader();
                    }
                }
                if FOCUS_MAIN.load(Ordering::Acquire) == request {
                    crate::move_focus_to_clipboard(&owned, "native preview committed");
                }
            });
        }
        _ => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_payloads_use_real_history_and_preserve_text_media_and_fallback_budgets() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _cleanup = crate::auto_cleanup::pause();
        let directory = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(directory.path().to_string_lossy().into_owned());
        // The multi-file label is localized; pin the language instead of following the host locale.
        crate::config::save(crate::config::Config {
            multilingual: "Chinese".into(),
            ..crate::config::Config::default()
        });
        crate::clipboard::db::init();
        let area = crate::ScreenBounds {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 778.0,
            scale_factor: 1.5,
        };
        let store = |kind: &str, content: &str| {
            let hash =
                crate::clipboard::insert_text_from_app(content.into(), "Native reader fixture", "")
                    .unwrap();
            crate::clipboard::db::db()
                .execute(
                    "update clipboard set item_type=?1, content=?2, source='' where hash=?3",
                    rusqlite::params![kind, content, hash],
                )
                .unwrap();
            hash
        };
        let plain = store("Text", "Native text / 原生文本");
        let body = prepare(&plain, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(body["kind"], "text");
        assert_eq!(body["text"], "Native text / 原生文本");
        assert_eq!(body["durationMs"], 240.0);
        assert_eq!(body["easing"], json!([0.22, 1, 0.36, 1]));
        let raw_text = store(
            "Text",
            &"a".repeat(crate::clipboard_budget::TEXT_PREVIEW_BYTES + 100),
        );
        let raw_body = prepare(&raw_text, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(raw_body["truncated"], true);
        assert!(
            raw_body["text"].as_str().unwrap().len() <= crate::clipboard_budget::TEXT_PREVIEW_BYTES
        );
        let large_path = directory.path().join("bounded-text.txt");
        std::fs::write(&large_path, "较长的文本\n".repeat(200_000)).unwrap();
        let large = store("TextFile", large_path.to_str().unwrap());
        let bounded = prepare(&large, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(bounded["kind"], "text");
        assert_eq!(bounded["truncated"], true);
        assert!(
            bounded["text"].as_str().unwrap().len() <= crate::clipboard_budget::TEXT_PREVIEW_BYTES
        );
        let file = store("File", &json!([large_path]).to_string());
        let file_body = prepare(&file, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(file_body["caption"], "bounded-text.txt");
        assert_eq!(file_body["kind"], "text");
        let picture_path = directory.path().join("图片 #100%.png");
        std::fs::write(
            &picture_path,
            include_bytes!("../../../tests/fixtures/office/picture-a.png"),
        )
        .unwrap();
        let picture = store("File", &json!([picture_path]).to_string());
        let image = prepare(&picture, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(image["kind"], "image");
        assert_eq!(image["caption"], "图片 #100%.png");
        assert!(std::path::Path::new(image["imagePath"].as_str().unwrap()).is_file());
        let multi = store("File", &json!([large_path, picture_path]).to_string());
        let files = prepare(&multi, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(files["kind"], "files");
        assert_eq!(files["count"], 2);
        assert!(files["text"].as_str().unwrap().contains("图片 #100%.png"));
        assert_eq!(files["file"]["label"], "2 个文件");
        assert_eq!(files["file"]["multiple"], true);
        assert_eq!(files["file"]["fullPath"], large_path.to_str().unwrap());
        assert!(
            files["file"]["path"]
                .as_str()
                .unwrap()
                .encode_utf16()
                .count()
                <= 28
        );
        let folder_path = directory.path().join("素材文件夹");
        std::fs::create_dir(&folder_path).unwrap();
        let folder = store("File", &json!([folder_path]).to_string());
        let folder_body = prepare(&folder, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(folder_body["file"]["light"]["name"], "yellow-folder");
        assert_eq!(folder_body["caption"], "素材文件夹");
        let missing_path = directory.path().join("missing-video.mp4");
        let missing = store("File", &json!([missing_path]).to_string());
        let missing_body = prepare(&missing, area, crate::PreviewMode::Manual)
            .unwrap()
            .unwrap();
        assert_eq!(missing_body["kind"], "files");
        assert_eq!(missing_body["file"]["exists"], false);
        assert_eq!(missing_body["caption"], "missing-video.mp4");
        let pdf_path = directory.path().join("document.pdf");
        std::fs::write(&pdf_path, b"%PDF-1.4\n").unwrap();
        let pdf = store("File", &json!([pdf_path]).to_string());
        assert!(prepare(&pdf, area, crate::PreviewMode::Manual)
            .unwrap()
            .is_none());
        let link = store("Link", "https://example.com");
        assert!(prepare(&link, area, crate::PreviewMode::Manual)
            .unwrap()
            .is_none());
        assert!(prepare(
            "missing-native-reader-fixture",
            area,
            crate::PreviewMode::Manual
        )
        .is_err());
    }

    #[test]
    fn image_reader_uses_bounded_asset_dimensions_for_the_transparency_matte() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _cleanup = crate::auto_cleanup::pause();
        let directory = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(directory.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        crate::clipboard::db::init();
        let path = directory.path().join("transparent-image.png");
        std::fs::write(
            &path,
            include_bytes!("../../../tests/fixtures/office/picture-a.png"),
        )
        .unwrap();
        let area = crate::ScreenBounds {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 778.0,
            scale_factor: 1.0,
        };
        for (kind, content) in [
            ("Image", path.to_string_lossy().into_owned()),
            ("File", json!([path]).to_string()),
        ] {
            let hash =
                crate::clipboard::insert_text_from_app(content.clone(), "Reader image fixture", "")
                    .unwrap();
            crate::clipboard::db::db()
                .execute(
                    "update clipboard set item_type=?1, content=?2, source='' where hash=?3",
                    rusqlite::params![kind, content, hash],
                )
                .unwrap();
            if kind == "Image" {
                let preview_dir = directory.path().join("data");
                std::fs::create_dir_all(&preview_dir).unwrap();
                std::fs::copy(&path, preview_dir.join(&hash)).unwrap();
            }
            let body = prepare(&hash, area, crate::PreviewMode::Manual)
                .unwrap()
                .unwrap();
            let (width, height) =
                image::image_dimensions(body["imagePath"].as_str().unwrap()).unwrap();
            assert_eq!(body["imageWidth"], width);
            assert_eq!(body["imageHeight"], height);
            assert_eq!(body["checkerboard"], true);
            if kind == "Image" {
                assert_eq!(body["canOcr"], true);
                assert_eq!(body["copyHash"], hash);
                assert!(body["copyPath"].is_null());
            } else {
                assert!(body["canOcr"].is_null());
                assert!(body["copyHash"].is_null());
                assert_eq!(
                    std::fs::canonicalize(body["copyPath"].as_str().unwrap()).unwrap(),
                    path.canonicalize().unwrap()
                );
            }
        }
    }

    #[test]
    fn ordinary_content_uses_native_controls_without_discarding_rich_or_web_content() {
        for item_type in ["Text", "TextFile", "Image", "Color", "File"] {
            assert!(native_body(item_type, "", false, 512), "{item_type}");
        }
        for item_type in ["Link", "ImageText", "unknown"] {
            assert!(!native_body(item_type, "", false, 512));
        }
        assert!(!native_body(
            "Text",
            "<table><tr><td>rich</td></tr></table>",
            false,
            512
        ));
        assert!(!native_body("Text", "", true, 512));
        assert!(!native_body("Text", "", false, 3 * 1024 * 1024));
        // TextFile is read through its existing bounded preview API.
        assert!(native_body("TextFile", "", false, 3 * 1024 * 1024));
    }

    #[test]
    fn native_geometry_fits_above_the_owner_on_scaled_negative_monitors() {
        for scale in [1.0, 1.5, 2.0] {
            let area = crate::ScreenBounds {
                x: -1920.0,
                y: -200.0,
                width: 1920.0,
                height: 778.0,
                scale_factor: scale,
            };
            let rect = geometry(
                crate::PreviewWindowSize {
                    width: 760.0,
                    height: 900.0,
                },
                area,
            );
            assert!(rect["x"].as_f64().unwrap() >= area.x * scale);
            assert!(rect["y"].as_f64().unwrap() >= area.y * scale);
            assert!(
                rect["y"].as_f64().unwrap() + rect["height"].as_f64().unwrap()
                    <= (area.y + area.height) * scale + 1.0
            );
        }
    }

    #[test]
    fn rich_text_exceeding_card_budget_falls_back_to_shared_preview_reader() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let _cleanup = crate::auto_cleanup::pause();
        let directory = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(directory.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());
        crate::clipboard::db::init();
        let area = crate::ScreenBounds {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 778.0,
            scale_factor: 1.0,
        };
        let store_rich = |hash: &str, html_body_bytes: usize, time: u64| {
            let html = format!(
                "<table><tr><td>{}</td></tr></table>",
                "x".repeat(html_body_bytes)
            );
            crate::clipboard::insert_test_room_rich_text(
                hash.to_string(),
                format!("Plain fallback for {hash}"),
                html.into_bytes(),
                "Rich reader fixture",
                time,
            );
            hash.to_string()
        };

        // 300 KiB 超过卡片 256 KiB 预算，但在 1 MiB 阅读器预算内；必须回退给共享富文本预览。
        let medium_rich = store_rich("winui-reader-medium-rich", 300 * 1024, 100);
        for mode in [
            crate::PreviewMode::Manual,
            crate::PreviewMode::Selection,
            crate::PreviewMode::Hover,
        ] {
            assert!(
                prepare(&medium_rich, area, mode).unwrap().is_none(),
                "300 KiB rich text must fall back to the shared preview reader in mode {mode:?}"
            );
        }
        // 1.2 MiB 超过 1 MiB 阅读器预算，但仍需回退给共享预览展示 richFormatUnavailable 提示。
        let oversized_rich = store_rich("winui-reader-oversized-rich", 1200 * 1024, 101);
        for mode in [
            crate::PreviewMode::Manual,
            crate::PreviewMode::Selection,
            crate::PreviewMode::Hover,
        ] {
            assert!(
                prepare(&oversized_rich, area, mode).unwrap().is_none(),
                "oversized rich text must fall back to the shared preview to show the formatting notice in mode {mode:?}"
            );
        }
    }

    #[test]
    fn ocr_reader_show_arms_opening_grace_against_transient_clipboard_blur() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        crate::PREVIEW_IGNORE_BLUR_UNTIL.store(0, Ordering::SeqCst);
        crate::PREVIEW_FOCUS_HANDOFF_UNTIL.store(0, Ordering::SeqCst);
        crate::WINUI_IMAGE_TEXT_PREVIEW.store(false, Ordering::SeqCst);

        apply_show_focus_guards(crate::PreviewMode::Manual, true);

        let now = crate::now_millis();
        let opening_grace = now < crate::PREVIEW_IGNORE_BLUR_UNTIL.load(Ordering::SeqCst);
        assert!(
            opening_grace,
            "原生 OCR 窗口打开后必须开启失焦宽限期，避免右键菜单异步还焦瞬态触发直接关闭"
        );
        let blur_action = crate::preview_focus::decide(
            crate::preview_focus::State {
                close_on_clipboard_focus: crate::WINUI_IMAGE_TEXT_PREVIEW.load(Ordering::SeqCst),
                clipboard_foreground: true,
                focus_handoff: now < crate::PREVIEW_FOCUS_HANDOFF_UNTIL.load(Ordering::SeqCst),
                ..crate::preview_focus::State::default()
            },
            crate::preview_focus::Phase::Initial { opening_grace },
        );
        assert_eq!(blur_action, crate::preview_focus::Action::Recheck);

        // 悬停预览不应延长开窗宽限期。
        apply_show_focus_guards(crate::PreviewMode::Hover, false);
        assert_eq!(crate::PREVIEW_IGNORE_BLUR_UNTIL.load(Ordering::SeqCst), 0);
        crate::WINUI_IMAGE_TEXT_PREVIEW.store(false, Ordering::SeqCst);
    }

    #[test]
    fn focus_watch_does_not_pull_focus_back_to_panel_during_ocr_opening_handoff() {
        // OCR 冷启动打开交接期内，即使预览窗尚未稳定成为 foreground，也禁止 focus_watch 抢回主面板焦点。
        assert!(!crate::focus_watch_clipboard_available(
            true, false, true, false, true
        ));
        // OCR 窗口已在前台时同样禁止 focus_watch 抢焦。
        assert!(!crate::focus_watch_clipboard_available(
            true, false, true, true, false
        ));
        // 交接期结束后且 OCR 未在前台（例如固定 OCR 后从外部应用移回主面板），恢复正常光标跟随聚焦。
        assert!(crate::focus_watch_clipboard_available(
            true, false, true, false, false
        ));
    }
}
