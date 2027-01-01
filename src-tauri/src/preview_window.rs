//! Preview window geometry, content requests and lifecycle commands.

use super::*;

pub(super) fn preview_size_for_image(
    width: u32,
    height: u32,
    bounds: ScreenBounds,
) -> PreviewWindowSize {
    let max_width = (bounds.width * 0.86).max(240.0);
    let max_height = (bounds.height * 0.84).max(180.0);
    let min_width = PREVIEW_IMAGE_MIN_WIDTH.min(max_width);
    let min_height = PREVIEW_IMAGE_MIN_HEIGHT.min(max_height);
    let image_width = width as f64;
    let image_height = height as f64;
    let upscale = if image_width > 0.0 && image_height > 0.0 {
        (360.0 / image_width)
            .min(280.0 / image_height)
            .clamp(1.0, 2.2)
    } else {
        1.0
    };
    let natural_width = image_width * upscale + PREVIEW_IMAGE_PADDING;
    let natural_height = image_height * upscale + PREVIEW_IMAGE_PADDING;
    let scale = (max_width / natural_width)
        .min(max_height / natural_height)
        .min(1.0);
    PreviewWindowSize {
        width: (natural_width * scale).clamp(min_width, max_width).round(),
        height: (natural_height * scale)
            .clamp(min_height, max_height)
            .round(),
    }
}

pub(super) fn preview_window_size(
    item_type: &str,
    content: &str,
    preview_content: &str,
    preview_asset_path: &str,
    rich_html: &str,
    bounds: ScreenBounds,
) -> PreviewWindowSize {
    if item_type == "Image" {
        let path = if preview_content.is_empty() {
            content
        } else {
            preview_content
        };
        if let Ok((width, height)) = (!preview_asset_path.is_empty())
            .then(|| image::image_dimensions(preview_asset_path).map_err(|err| err.to_string()))
            .unwrap_or_else(|| Err("no preview asset".to_string()))
            .or_else(|_| image_dimensions_secure(path))
            .or_else(|_| image::image_dimensions(path).map_err(|err| err.to_string()))
        {
            return preview_size_for_image(width, height, bounds);
        }
        return PreviewWindowSize {
            width: 900.0_f64.min(bounds.width * 0.82).round(),
            height: 680.0_f64.min(bounds.height * 0.82).round(),
        };
    }

    if item_type == "File" {
        if let Ok(info) = build_file_preview_info(content.to_string()) {
            if info.kind == "pdf-preview" {
                return PreviewWindowSize {
                    width: (bounds.width * 0.8).round(),
                    height: (bounds.height * 0.8).round(),
                };
            }
            if info.kind == "text-preview" {
                return PreviewWindowSize {
                    width: PREVIEW_WINDOW_WIDTH.min(bounds.width * 0.8).round(),
                    height: PREVIEW_WINDOW_HEIGHT.min(bounds.height * 0.8).round(),
                };
            }
            if info.kind == "single-preview" && !info.preview_path.is_empty() {
                if let Ok((width, height)) = image::image_dimensions(&info.preview_path) {
                    let mut size = preview_size_for_image(width, height, bounds);
                    size.height = (size.height + 54.0).min(bounds.height * 0.8).round();
                    return size;
                }
            }
        }
    }

    if item_type == "Color" {
        return PreviewWindowSize {
            width: 460.0,
            height: 360.0,
        };
    }

    if item_type == "Link" {
        return PreviewWindowSize {
            width: 980.0_f64.min(bounds.width * 0.84).round(),
            height: 700.0_f64.min(bounds.height * 0.84).round(),
        };
    }

    if !rich_html.trim().is_empty() {
        return PreviewWindowSize {
            width: 840.0_f64.min(bounds.width * 0.8).round(),
            height: 620.0_f64.min(bounds.height * 0.8).round(),
        };
    }

    PreviewWindowSize {
        width: PREVIEW_WINDOW_WIDTH.min(bounds.width * 0.8).round(),
        height: PREVIEW_WINDOW_HEIGHT.min(bounds.height * 0.8).round(),
    }
}

pub(super) fn image_text_preview_source(hash: &str) -> String {
    clipboard::db::db()
        .query_row(
            "SELECT content FROM clipboard WHERE hash = ?1 AND item_type = 'Image'",
            [hash],
            |row| row.get(0),
        )
        .unwrap_or_default()
}

pub(super) fn centered_preview_position(
    bounds: ScreenBounds,
    size: PreviewWindowSize,
) -> LogicalPosition<f64> {
    LogicalPosition {
        x: bounds.x + (bounds.width - size.width) / 2.0,
        y: bounds.y + (bounds.height - size.height) / 2.0,
    }
}

#[cfg(test)]
mod image_text_preview_tests {
    use super::*;

    #[test]
    fn comparison_uses_the_original_image_path_and_keeps_missing_images_safe() {
        let _guard = TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *GLOBAL_APP_DATA_DIR.lock().unwrap() = Some(root.path().to_string_lossy().into_owned());
        config::save(config::Config::default());
        clipboard::db::init();
        clipboard::db::db()
            .execute_batch(
                "INSERT INTO clipboard(hash,time,content,preview_content,item_type)
                 VALUES('image',1,'original.png','thumbnail.png','Image'),
                       ('text',2,'not an image','text-preview','Text');",
            )
            .unwrap();
        assert_eq!(image_text_preview_source("image"), "original.png");
        assert!(image_text_preview_source("text").is_empty());
        assert!(image_text_preview_source("deleted").is_empty());
    }

    #[test]
    fn image_text_uses_text_preview_dimensions_and_centers_within_the_screen() {
        for bounds in [
            ScreenBounds {
                x: 0.0,
                y: 0.0,
                width: 1920.0,
                height: 1080.0,
                scale_factor: 1.0,
            },
            ScreenBounds {
                x: -1280.0,
                y: -200.0,
                width: 1280.0,
                height: 720.0,
                scale_factor: 1.5,
            },
            ScreenBounds {
                x: 0.0,
                y: 0.0,
                width: 480.0,
                height: 320.0,
                scale_factor: 2.0,
            },
        ] {
            let size = preview_window_size("ImageText", "image-hash", "", "", "", bounds);
            let position = centered_preview_position(bounds, size);
            assert!(size.width <= bounds.width * 0.8);
            assert!(size.height <= bounds.height * 0.8);
            assert_eq!(position.x + size.width / 2.0, bounds.x + bounds.width / 2.0);
            assert_eq!(
                position.y + size.height / 2.0,
                bounds.y + bounds.height / 2.0
            );
        }
    }
}

pub(super) fn preview_position_avoiding_clipboard(
    app: &tauri::AppHandle,
    bounds: ScreenBounds,
    size: PreviewWindowSize,
) -> LogicalPosition<f64> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if let Some(surface) = winui_panel::preview::surface() {
        return centered_preview_position(surface.preview_area(PREVIEW_CLIPBOARD_GAP), size);
    }
    #[cfg(target_os = "macos")]
    if let Some(surface) = native_panel::preview::surface() {
        let area = surface.preview_area(PREVIEW_CLIPBOARD_GAP);
        return centered_preview_position(area, size);
    }
    let fallback = centered_preview_position(bounds, size);

    let Some(clipboard_window) = app.get_webview_window("clipboard") else {
        return fallback;
    };
    if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
        return fallback;
    }

    let Ok(clipboard_position) = clipboard_window.outer_position() else {
        return fallback;
    };
    let Ok(scale_factor) = clipboard_window.scale_factor() else {
        return fallback;
    };

    let clipboard_top = clipboard_position.y as f64 / scale_factor;
    let available_height = (clipboard_top - bounds.y - PREVIEW_CLIPBOARD_GAP).max(0.0);
    let x = (bounds.x + (bounds.width - size.width) / 2.0)
        .clamp(bounds.x, bounds.x + (bounds.width - size.width).max(0.0));

    if available_height >= size.height {
        LogicalPosition {
            x,
            y: bounds.y + (available_height - size.height) / 2.0,
        }
    } else {
        LogicalPosition {
            x,
            y: bounds.y + PREVIEW_CLIPBOARD_GAP,
        }
    }
}

pub(super) fn preview_bounds_avoiding_clipboard(
    app: &tauri::AppHandle,
    bounds: ScreenBounds,
) -> ScreenBounds {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if let Some(surface) = winui_panel::preview::surface() {
        return surface.preview_area(PREVIEW_CLIPBOARD_GAP);
    }
    #[cfg(target_os = "macos")]
    if let Some(surface) = native_panel::preview::surface() {
        return surface.preview_area(PREVIEW_CLIPBOARD_GAP);
    }
    let Some(clipboard_window) = app.get_webview_window("clipboard") else {
        return bounds;
    };
    if !CLIPBOARD_VISIBLE.load(Ordering::SeqCst) {
        return bounds;
    }

    let Ok(clipboard_position) = clipboard_window.outer_position() else {
        return bounds;
    };
    let Ok(scale_factor) = clipboard_window.scale_factor() else {
        return bounds;
    };

    let clipboard_top = clipboard_position.y as f64 / scale_factor;
    let available_height = (clipboard_top - bounds.y - PREVIEW_CLIPBOARD_GAP).max(0.0);
    if available_height <= 0.0 {
        return bounds;
    }

    ScreenBounds {
        height: available_height.min(bounds.height),
        ..bounds
    }
}

pub(super) fn cancel_preview_content() -> u64 {
    let mut pending = PREVIEW_PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let closed = PREVIEW_REQUESTS.cancel();
    *pending = None;
    closed
}

pub(super) fn clear_preview_content(window: &tauri::WebviewWindow) -> u64 {
    let closed = cancel_preview_content();
    browser_preview::clear(window.app_handle());
    let _ = window.emit("preview-clear", ());
    closed
}

#[cfg(target_os = "windows")]
pub(super) fn set_preview_rect(
    window: &tauri::WebviewWindow,
    rect: PreviewRect,
    scale: f64,
) -> Result<(), String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    let handle = window.hwnd().map_err(|err| err.to_string())?;
    let before_scale = window.scale_factor().unwrap_or(scale);
    let apply_once = || -> Result<(), String> {
        // SetWindowPos sizes the outer frame; our target sizes the WebView client area.
        let outer = window.outer_size().map_err(|err| err.to_string())?;
        let inner = window.inner_size().map_err(|err| err.to_string())?;
        let position = tauri::PhysicalPosition::new(
            (rect.x * scale).round() as i32,
            (rect.y * scale).round() as i32,
        );
        // The WinUI fallback now has a system frame. Keep its client attached to
        // the same anchor instead of introducing a jump by the frame inset.
        let position = if main_panel_mode::winui() {
            clipboard_window_outer_position(window, position)?
        } else {
            position
        };
        unsafe {
            SetWindowPos(
                HWND(handle.0 as _),
                HWND::default(),
                position.x,
                position.y,
                (rect.width * scale).round() as i32
                    + outer.width.saturating_sub(inner.width) as i32,
                (rect.height * scale).round() as i32
                    + outer.height.saturating_sub(inner.height) as i32,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
        }
        .map_err(|err| err.to_string())
    };
    apply_once()?;
    // 跨不同 DPI 屏幕首次定位时，SetWindowPos 会同步触发 Tao 的 WM_DPICHANGED 并应用系统建议矩形；
    // 在新 DPI 与边框厚度生效后补写一次目标矩形，避免预览窗被二次缩放或发生外框偏移。
    let after_scale = window.scale_factor().unwrap_or(scale);
    if needs_cross_dpi_reposition(before_scale, scale)
        || needs_cross_dpi_reposition(before_scale, after_scale)
    {
        apply_once()?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn set_preview_rect(
    window: &tauri::WebviewWindow,
    rect: PreviewRect,
    _scale: f64,
) -> Result<(), String> {
    use cocoa::appkit::NSWindow;
    use cocoa::base::{id, YES};
    use cocoa::foundation::{NSPoint, NSRect, NSSize};
    // Called on the AppKit main thread. Keep Tao's screen coordinate conversion,
    // including mixed-DPI monitors, by applying the delta to the current NSRect.
    let position = window
        .outer_position()
        .map_err(|err| err.to_string())?
        .to_logical::<f64>(window.scale_factor().map_err(|err| err.to_string())?);
    let native = window.ns_window().map_err(|err| err.to_string())? as id;
    unsafe {
        let frame = native.frame();
        native.setFrame_display_(
            NSRect::new(
                NSPoint::new(
                    frame.origin.x + rect.x - position.x,
                    frame.origin.y + position.y - rect.y + frame.size.height - rect.height,
                ),
                NSSize::new(rect.width, rect.height),
            ),
            YES,
        );
    }
    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub(super) fn set_preview_rect(
    window: &tauri::WebviewWindow,
    rect: PreviewRect,
    scale: f64,
) -> Result<(), String> {
    set_window_position_for_scale(window, rect.x, rect.y, scale)?;
    set_window_size_for_scale(window, rect.width, rect.height, scale)
}

pub(super) fn current_preview_rect(
    window: &tauri::WebviewWindow,
    scale: f64,
) -> Result<PreviewRect, String> {
    #[cfg(target_os = "windows")]
    let position = if main_panel_mode::winui() {
        window.inner_position()
    } else {
        window.outer_position()
    };
    #[cfg(not(target_os = "windows"))]
    let position = window.outer_position();
    let position = position
        .map_err(|err| err.to_string())?
        .to_logical::<f64>(scale);
    let size = window
        .inner_size()
        .map_err(|err| err.to_string())?
        .to_logical::<f64>(scale);
    Ok(PreviewRect {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    })
}

pub(super) fn animate_preview_rect(
    window: tauri::WebviewWindow,
    prepared: &PreparedPreview,
    from: PreviewRect,
    duration_ms: u64,
    easing: [f64; 4],
) {
    let request = prepared.payload.request_id;
    let target = prepared.rect;
    let scale = prepared.scale_factor;
    std::thread::spawn(move || {
        let started = Instant::now();
        let duration = std::time::Duration::from_millis(duration_ms.clamp(1, 320));
        let mut frames = 0;
        let mut longest_frame = std::time::Duration::ZERO;
        while PREVIEW_REQUESTS.current(request) {
            let progress = (started.elapsed().as_secs_f64() / duration.as_secs_f64()).min(1.0);
            let rect = from.interpolate(target, preview_motion::eased_progress(progress, easing));
            let update_window = window.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let frame_started = Instant::now();
            // One frame in flight, with the version check at the actual native write.
            if window
                .run_on_main_thread(move || {
                    let result = if PREVIEW_REQUESTS.current(request) {
                        set_preview_rect(&update_window, rect, scale)
                    } else {
                        Ok(())
                    };
                    let _ = tx.send(result);
                })
                .is_err()
            {
                return;
            }
            match rx.recv() {
                Ok(Ok(())) => {}
                failure => {
                    error!("Failed to animate preview rectangle: {:?}", failure);
                    return;
                }
            }
            longest_frame = longest_frame.max(frame_started.elapsed());
            frames += 1;
            if progress >= 1.0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(
                CLIPBOARD_ANIMATION_FRAME_MS,
            ));
        }
        log::debug!("Preview geometry request={request}, frames={frames}, elapsed_ms={}, longest_frame_ms={}",
            started.elapsed().as_millis(), longest_frame.as_millis());
    });
}

#[tauri::command]
pub(super) fn pending_preview_item() -> Option<PreviewPayload> {
    PREVIEW_PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        .filter(|pending| PREVIEW_REQUESTS.current(pending.payload.request_id))
        .map(|pending| pending.payload.clone())
}

#[tauri::command]
pub(super) fn commit_preview_window(
    app: tauri::AppHandle,
    request_id: u64,
    reduced_motion: bool,
    duration_ms: u64,
    easing: [f64; 4],
) -> Result<bool, String> {
    let prepared = {
        let mut pending = PREVIEW_PENDING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !PREVIEW_REQUESTS.current(request_id)
            || pending
                .as_ref()
                .is_none_or(|pending| pending.payload.request_id != request_id)
        {
            return Ok(false);
        }
        pending.take().unwrap()
    };
    let render_wait_ms = prepared
        .started
        .elapsed()
        .as_millis()
        .saturating_sub(prepared.window_ready_ms + prepared.prepare_ms);
    let commit_started = Instant::now();
    let Some(window) = app.get_webview_window("clipboardPreview") else {
        return Ok(false);
    };
    if !auxiliary_windows::is_open(&window) || !PREVIEW_REQUESTS.current(request_id) {
        return Ok(false);
    }
    let visible = window.is_visible().unwrap_or(false);
    if !preview_request_allowed(prepared.mode, visible || PREVIEW_REQUESTS.active()) {
        return Ok(false);
    }
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let (native_reader_handoff, native_reader_rect) = if main_panel_mode::winui() {
        let Some(handoff) = winui_panel::preview::reader_handoff(request_id) else {
            return Ok(false);
        };
        handoff
    } else {
        (false, None)
    };
    let cursor_in_preview = cursor_physical_position().is_some_and(|cursor| {
        let rect = prepared.rect;
        preview_focus::rect_contains_point(
            (rect.x, rect.y, rect.width, rect.height),
            prepared.scale_factor,
            (cursor.x, cursor.y),
        )
    });
    browser_preview::prepare(
        &app,
        request_id,
        (prepared.payload.item_type == "Link").then_some(prepared.payload.content.as_str()),
    );
    let focus_target = preview_focus::commit_focus_target(
        prepared.mode.takes_focus(),
        cursor_in_preview,
        prepared.payload.item_type == "ImageText",
    );
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let focus_target = focus_target.or_else(|| {
        (native_reader_handoff && prepared.mode != PreviewMode::Hover)
            .then_some(preview_focus::FocusTarget::Preview)
    });
    let from = current_preview_rect(&window, prepared.scale_factor)?;
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let from = native_reader_rect.map_or(from, |rect| PreviewRect {
        x: f64::from(rect.left) / prepared.scale_factor,
        y: f64::from(rect.top) / prepared.scale_factor,
        width: f64::from(rect.right - rect.left) / prepared.scale_factor,
        height: f64::from(rect.bottom - rect.top) / prepared.scale_factor,
    });
    let continuous = visible;
    #[cfg(all(target_os = "windows", feature = "winui"))]
    let continuous = continuous || native_reader_rect.is_some();
    let animated = continuous
        && !reduced_motion
        && !system_reduces_motion()
        && !from.near(prepared.rect)
        && easing.iter().all(|value| value.is_finite());
    if !animated {
        set_preview_rect(&window, prepared.rect, prepared.scale_factor)?;
    } else if !visible {
        set_preview_rect(&window, from, prepared.scale_factor)?;
    }
    if prepared.payload.native_toolbar {
        // The shared window can switch between a regular preview and the OCR
        // editor without being destroyed. Restore the appropriate Z-order.
        let topmost = prepared.payload.item_type != "ImageText";
        if window.is_always_on_top().unwrap_or(!topmost) != topmost {
            window
                .set_always_on_top(topmost)
                .map_err(|err| err.to_string())?;
        }
    }
    if prepared.payload.protect_image_text_draft {
        window
            .set_always_on_top(false)
            .map_err(|err| err.to_string())?;
    }
    if !visible {
        window
            .set_focusable(focus_target == Some(preview_focus::FocusTarget::Preview))
            .map_err(|err| err.to_string())?;
        crate::capture_privacy::reapply_on_show(&window);
        window.show().map_err(|err| err.to_string())?;
        window.set_focusable(true).map_err(|err| err.to_string())?;
        // On macOS this API queues a floating-level write after our native
        // level, putting the preview below the main panel (101).
        #[cfg(not(target_os = "macos"))]
        if !prepared.payload.native_toolbar {
            let _ = window.set_always_on_top(true);
        }
    }
    notify_preview_visibility(&app, true);
    MACOS_IMAGE_TEXT_DRAFT_PROTECTED
        .store(prepared.payload.protect_image_text_draft, Ordering::SeqCst);
    // Keep the native content visible until the ready shared window is mapped.
    // A stale shared commit must not retire a newer native selection.
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::retire_reader(request_id);
    }
    if animated {
        animate_preview_rect(window.clone(), &prepared, from, duration_ms, easing);
    }
    #[cfg(target_os = "macos")]
    native_panel::preview::set_pdf_window(prepared.is_pdf.then_some(&window));
    // Restore the native level for first show and visible-window reuse alike.
    #[cfg(target_os = "macos")]
    if !prepared.payload.protect_image_text_draft {
        let level = 102;
        #[cfg(debug_assertions)]
        let level = if native_panel::preview::active() {
            104
        } else {
            level
        };
        set_macos_window_level(&window, level);
        #[cfg(debug_assertions)]
        if let Some(browser) = app.get_webview_window(browser_preview::LABEL) {
            set_macos_window_level(&browser, level);
        }
    }
    match focus_target {
        Some(preview_focus::FocusTarget::Preview) => {
            focus_preview_window(&window, "preview show under cursor")?
        }
        Some(preview_focus::FocusTarget::Clipboard) => {
            move_focus_to_clipboard(&app, "preview show keeps clipboard focus")
        }
        None => {}
    }
    #[cfg(all(debug_assertions, target_os = "macos"))]
    if native_panel::preview::active() && std::env::args().any(|arg| arg == "--native-panel-check")
    {
        eprintln!(
            "[native-preview] mode={:?} direction={} rect={:?} main={:?} visible={} mainKey={} animated={} reduced={}",
            prepared.mode,
            prepared.payload.navigation_direction,
            prepared.rect,
            native_panel::preview::surface().map(|surface| surface.rect),
            window.is_visible().unwrap_or(false),
            native_panel::is_key_window(),
            animated,
            reduced_motion || system_reduces_motion()
        );
    }
    info!(
        "preview timing: request={} first_show={} window_ready_ms={} prepare_ms={} render_wait_ms={} commit_ms={} total_ms={}",
        request_id,
        !visible,
        prepared.window_ready_ms,
        prepared.prepare_ms,
        render_wait_ms,
        commit_started.elapsed().as_millis(),
        prepared.started.elapsed().as_millis()
    );
    Ok(true)
}

pub(super) fn preview_origin_current(native_request: Option<u64>) -> bool {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    {
        return native_request.is_none_or(winui_panel::preview::current);
    }
    #[cfg(target_os = "macos")]
    {
        native_request.is_none_or(native_panel::preview::current)
    }
    #[cfg(not(any(target_os = "macos", all(target_os = "windows", feature = "winui"))))]
    {
        let _ = native_request;
        true
    }
}

#[tauri::command]
pub(super) async fn show_preview_window(
    app: tauri::AppHandle,
    item_type: String,
    content: String,
    preview_content: String,
    text_content: String,
    rich_html: String,
    app_source: String,
    mode: Option<PreviewMode>,
    hover_request: Option<u64>,
    navigation_direction: Option<i8>,
    rich_resources: Option<Vec<rich_card_assets::RichImageResource>>,
    history_hash: Option<String>,
    text_truncated: Option<bool>,
) -> Result<(), String> {
    prepare_preview_window(
        app,
        item_type,
        content,
        preview_content,
        text_content,
        rich_html,
        app_source,
        mode,
        hover_request,
        navigation_direction,
        rich_resources,
        history_hash,
        text_truncated,
        None,
    )
    .await
}

pub(super) async fn prepare_preview_window(
    app: tauri::AppHandle,
    item_type: String,
    content: String,
    preview_content: String,
    text_content: String,
    rich_html: String,
    app_source: String,
    mode: Option<PreviewMode>,
    hover_request: Option<u64>,
    navigation_direction: Option<i8>,
    rich_resources: Option<Vec<rich_card_assets::RichImageResource>>,
    history_hash: Option<String>,
    text_truncated: Option<bool>,
    native_request: Option<u64>,
) -> Result<(), String> {
    let started = Instant::now();
    let mode = mode.unwrap_or_default();
    let image_text = item_type == "ImageText";
    let native_toolbar = cfg!(target_os = "windows") && main_panel_mode::winui();
    let protect_image_text_draft = cfg!(target_os = "macos") && image_text;
    if mode == PreviewMode::Hover {
        let navigation_foreground =
            app_window_is_foreground(&app, "clipboard", "hover preview native guard")
                || ["clipboard", "clipboardPreview"].iter().any(|label| {
                    (*label == "clipboard" || PREVIEW_HOVER.load(Ordering::SeqCst))
                        && app.get_webview_window(label).is_some_and(|window| {
                            window.is_focused().unwrap_or(false)
                                || is_native_window_foreground(
                                    &window,
                                    "hover preview foreground guard",
                                )
                        })
                });
        if !main_surface_visible()
            || !navigation_foreground
            || !matches!(item_type.as_str(), "Text" | "TextFile" | "Image" | "Link")
            || hover_request.unwrap_or(0) < PREVIEW_HOVER_REQUEST.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        PREVIEW_HOVER_REQUEST.fetch_max(hover_request.unwrap_or(0), Ordering::SeqCst);
    }
    if !preview_request_allowed(
        mode,
        preview_window_visible(&app) || PREVIEW_REQUESTS.active(),
    ) {
        return Ok(());
    }
    let request_id = {
        let mut pending = PREVIEW_PENDING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !preview_origin_current(native_request)
            || MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
        let request_id = PREVIEW_REQUESTS.begin();
        *pending = None;
        PREVIEW_HOVER.store(mode == PreviewMode::Hover, Ordering::SeqCst);
        if mode == PreviewMode::Manual {
            PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
            // The WinUI OCR editor protects its draft without starting pinned.
            WINUI_IMAGE_TEXT_PREVIEW.store(image_text && native_toolbar, Ordering::SeqCst);
            PREVIEW_PINNED.store(
                image_text && !native_toolbar && !protect_image_text_draft,
                Ordering::SeqCst,
            );
        }
        request_id
    };
    let window =
        auxiliary_windows::ensure(&app, auxiliary_windows::WindowKind::ClipboardPreview).await?;
    let window_ready_ms = started.elapsed().as_millis();
    if !PREVIEW_REQUESTS.current(request_id) || !preview_origin_current(native_request) {
        #[cfg(all(target_os = "windows", feature = "winui"))]
        if main_panel_mode::winui() {
            if let Some(closed) = PREVIEW_REQUESTS.inactive_version() {
                winui_panel::preview::release_closed_renderer(&app, window, closed);
            }
        }
        return Ok(());
    }
    let prepare_started = Instant::now();
    let bounds = clipboard_screen_bounds(&app, &window);
    let preview_bounds = if image_text {
        bounds
    } else {
        preview_bounds_avoiding_clipboard(&app, bounds)
    };
    let native_layout = native_request.is_some() && !image_text;
    if native_layout && (preview_bounds.width <= 0.0 || preview_bounds.height <= 0.0) {
        return Err("No screen space is available above the main panel".into());
    }
    let (payload, size, is_pdf_preview) = tauri::async_runtime::spawn_blocking(move || {
        let (
            item_type,
            content,
            preview_content,
            text_content,
            rich_html,
            rich_resources,
            app_source,
            text_truncated,
            has_rich_format,
        ) = if let Some(hash) = history_hash {
            let (item, render, has_rich_format) = clipboard::history_preview_payload(&hash, mode)?;
            let (text, truncated) = if item.item_type == clipboard::item::ItemType::TextFile {
                let preview = clipboard::plain_text_preview(&hash)?;
                (preview.text, preview.truncated)
            } else {
                (item.text_content, false)
            };
            let render = render.unwrap_or_default();
            (
                item.item_type.to_string(),
                item.content,
                item.preview_content,
                text,
                render.html,
                Some(render.resources),
                item.app_source,
                truncated,
                has_rich_format,
            )
        } else {
            let has_rich_format = !rich_html.trim().is_empty();
            (
                item_type,
                content,
                preview_content,
                text_content,
                rich_html,
                rich_resources,
                app_source,
                text_truncated.unwrap_or(false),
                has_rich_format,
            )
        };
        let preview_content = if item_type == "ImageText" {
            image_text_preview_source(&content)
        } else {
            preview_content
        };
        let source_image_path = if content.is_empty() {
            &preview_content
        } else {
            &content
        };
        let preview_asset_path = if item_type == "Image" {
            image_preview_asset_path(source_image_path).unwrap_or_default()
        } else {
            String::new()
        };
        let mut size = preview_window_size(
            &item_type,
            &content,
            &preview_content,
            &preview_asset_path,
            &rich_html,
            preview_bounds,
        );
        if native_layout {
            let fit = (preview_bounds.width / size.width)
                .min(preview_bounds.height / size.height)
                .min(1.0);
            size.width *= fit;
            size.height *= fit;
        }
        let is_pdf_preview = item_type == "File"
            && build_file_preview_info(content.clone())
                .is_ok_and(|info| info.kind == "pdf-preview");
        Ok::<_, String>((
            PreviewPayload {
                text_truncated,
                request_id,
                navigation_direction: navigation_direction.unwrap_or(0).clamp(-1, 1),
                hover: mode == PreviewMode::Hover,
                native_toolbar,
                protect_image_text_draft,
                item_type,
                content,
                preview_content,
                preview_asset_path,
                text_content,
                rich_html,
                has_rich_format,
                rich_resources: rich_resources.unwrap_or_default(),
                app_source,
            },
            size,
            is_pdf_preview,
        ))
    })
    .await
    .map_err(|err| err.to_string())??;
    let prepare_ms = prepare_started.elapsed().as_millis();
    if !PREVIEW_REQUESTS.current(request_id) || !preview_origin_current(native_request) {
        return Ok(());
    }
    if mode == PreviewMode::Hover
        && hover_request.unwrap_or(0) != PREVIEW_HOVER_REQUEST.load(Ordering::SeqCst)
    {
        return Ok(());
    }
    if !preview_request_allowed(
        mode,
        preview_window_visible(&app) || PREVIEW_REQUESTS.active(),
    ) {
        return Ok(());
    }
    auxiliary_windows::on_main_thread(app.clone(), move || {
        if !auxiliary_windows::is_open(&window)
            || !PREVIEW_REQUESTS.current(request_id)
            || !preview_origin_current(native_request)
        {
            return Ok(());
        }
        PREVIEW_WINDOW_GENERATION.fetch_add(1, Ordering::SeqCst);
        begin_preview_opening_grace(mode != PreviewMode::Hover);
        let position = if image_text {
            centered_preview_position(bounds, size)
        } else {
            preview_position_avoiding_clipboard(&app, bounds, size)
        };
        {
            let mut pending = PREVIEW_PENDING
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if !PREVIEW_REQUESTS.current(request_id) || !preview_origin_current(native_request) {
                return Ok(());
            }
            WINUI_PDF_PREVIEW.store(is_pdf_preview, Ordering::SeqCst);
            *pending = Some(PreparedPreview {
                payload: payload.clone(),
                #[cfg(target_os = "macos")]
                is_pdf: is_pdf_preview,
                mode,
                rect: PreviewRect {
                    x: position.x,
                    y: position.y,
                    width: size.width,
                    height: size.height,
                },
                scale_factor: bounds.scale_factor,
                started,
                window_ready_ms,
                prepare_ms,
            });
        }
        window
            .emit("preview-item", payload)
            .map_err(|err| err.to_string())
    })
    .await
}

#[tauri::command]
pub(super) fn resize_preview_image_window(
    app: tauri::AppHandle,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let Some(window) = app.get_webview_window("clipboardPreview") else {
        return Ok(());
    };
    let bounds = clipboard_screen_bounds(&app, &window);
    let preview_bounds = preview_bounds_avoiding_clipboard(&app, bounds);
    let size = preview_size_for_image(width, height, preview_bounds);
    set_window_size_for_scale(&window, size.width, size.height, bounds.scale_factor)?;
    let position = preview_position_avoiding_clipboard(&app, bounds, size);
    set_window_position_for_scale(&window, position.x, position.y, bounds.scale_factor)
}

#[tauri::command]
pub(super) fn preview_navigate_selection(
    app: tauri::AppHandle,
    direction: i8,
    key: String,
    ctrl_key: Option<bool>,
) -> Result<(), String> {
    let direction = if direction < 0 { -1 } else { 1 };
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::navigate(direction, &key, ctrl_key.unwrap_or(false));
        return Ok(());
    }
    let payload =
        serde_json::json!({"direction":direction,"key":key,"ctrlKey":ctrl_key.unwrap_or(false)});
    #[cfg(target_os = "macos")]
    if native_panel::preview::route(serde_json::json!({"event":"preview-navigation",
        "direction":direction,"key":key,"ctrlKey":ctrl_key.unwrap_or(false)}))
    {
        return Ok(());
    }
    app.emit_to("clipboard", "preview-navigate-selection", payload)
        .map_err(|error| error.to_string())
}
#[tauri::command]
pub(super) fn preview_pointer_changed(app: tauri::AppHandle, inside: bool) -> Result<(), String> {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::pointer_changed(inside);
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if native_panel::preview::route(serde_json::json!({"event":"preview-hover","inside":inside})) {
        return Ok(());
    }
    app.emit_to("clipboard", "preview-hover", inside)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(super) fn is_preview_window_visible(app: tauri::AppHandle) -> bool {
    preview_window_visible(&app) || PREVIEW_REQUESTS.active()
}

/// 统一向三端主面板广播独立/悬停预览窗的真实显隐状态，覆盖不抢焦窗口的全生命周期 GIF 阻断（红线 05）。
pub(crate) fn notify_preview_visibility(app: &tauri::AppHandle, visible: bool) {
    #[cfg(all(target_os = "windows", feature = "winui"))]
    if main_panel_mode::winui() {
        winui_panel::preview::notify_shared_preview_visibility(visible);
    }
    #[cfg(target_os = "macos")]
    {
        let _ = native_panel::preview::route(serde_json::json!({
            "event": "preview-visibility",
            "visible": visible,
        }));
    }
    let _ = app.emit_to("clipboard", "preview-window-visibility", visible);
}

pub(super) fn preview_protected_from_replacement() -> bool {
    PREVIEW_PINNED.load(Ordering::SeqCst) || WINUI_IMAGE_TEXT_PREVIEW.load(Ordering::SeqCst)
}

pub(super) fn preview_request_allowed(mode: PreviewMode, visible: bool) -> bool {
    !MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst)
        && mode.allows(
            visible,
            PREVIEW_HOVER.load(Ordering::SeqCst),
            preview_protected_from_replacement(),
        )
}

#[tauri::command]
pub(super) fn set_preview_pinned(app: tauri::AppHandle, pinned: bool) -> Result<(), String> {
    if MACOS_IMAGE_TEXT_DRAFT_PROTECTED.load(Ordering::SeqCst)
        || WINUI_IMAGE_TEXT_PREVIEW.load(Ordering::SeqCst)
    {
        if let Some(window) = app.get_webview_window("clipboardPreview") {
            window
                .set_always_on_top(pinned)
                .map_err(|err| err.to_string())?;
        }
    }
    PREVIEW_PINNED.store(pinned, Ordering::SeqCst);
    if pinned {
        #[cfg(all(target_os = "windows", feature = "winui"))]
        if main_panel_mode::winui() {
            winui_panel::preview::pinned();
        }
        cancel_preview_content();
        PREVIEW_HOVER.store(false, Ordering::SeqCst);
        PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
        if let Some(window) = app.get_webview_window("clipboardPreview") {
            let _ = window.emit("preview-promoted", ());
        }
    }
    Ok(())
}

#[tauri::command]
pub(super) fn dismiss_hover_preview_window(
    app: tauri::AppHandle,
    request: Option<u64>,
) -> Result<(), String> {
    if let Some(request) = request {
        if request < PREVIEW_HOVER_REQUEST.load(Ordering::SeqCst) {
            return Ok(());
        }
        PREVIEW_HOVER_REQUEST.fetch_max(request, Ordering::SeqCst);
    } else {
        PREVIEW_HOVER_REQUEST.fetch_add(1, Ordering::SeqCst);
    }
    if PREVIEW_HOVER.swap(false, Ordering::SeqCst) && !PREVIEW_PINNED.load(Ordering::SeqCst) {
        retain_preview_window(&app)?;
    }
    Ok(())
}
