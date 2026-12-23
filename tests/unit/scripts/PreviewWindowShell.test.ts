import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

// The preview window commands live in preview_window.rs; the rest of the
// window shell is still in main.rs.
const mainSource = ["main.rs", "preview_window.rs"]
    .map(file => readFileSync(join(process.cwd(), "src-tauri", "src", file), "utf8"))
    .join("\n");
const previewStyles = readFileSync(
    join(process.cwd(), "src", "clipboard", "Preview.module.css"),
    "utf8",
);
const uiTokens = readFileSync(
    join(process.cwd(), "src", "ui", "tokens.css"),
    "utf8",
);
const startupSource = readFileSync(join(process.cwd(), "src-tauri", "src", "startup_panel.rs"), "utf8");
const auxiliarySource = readFileSync(join(process.cwd(), "src-tauri", "src", "auxiliary_windows.rs"), "utf8");
const browserSource = readFileSync(join(process.cwd(), "src-tauri", "src", "browser_preview.rs"), "utf8");

function sourceBetween(start: string, end: string): string {
    const startIndex = mainSource.indexOf(start);
    const endIndex = mainSource.indexOf(end, startIndex + start.length);
    expect(startIndex).toBeGreaterThanOrEqual(0);
    expect(endIndex).toBeGreaterThan(startIndex);
    return mainSource.slice(startIndex, endIndex);
}

describe("preview window outer shell", () => {
    it("gives the embedded webpage content focus on first show as well as cursor re-entry", () => {
        const focus = browserSource.slice(browserSource.indexOf("fn focus_window_content("), browserSource.indexOf("pub(crate) fn focus_under_cursor("));
        expect(focus).toContain("window.set_focus()");
        expect(focus).toContain("AsRef::<tauri::Webview>::as_ref(window)");
        const sync = browserSource.slice(browserSource.indexOf("pub(crate) async fn sync_preview_browser("));
        expect(sync).toContain("focus_window_content(&browser)?");
        expect(browserSource).toContain("focus_window_content(&window)?");
    });

    it("repairs the clipboard WebView after showing native content without stealing focus on resize or from another app", () => {
        const sync = browserSource.slice(browserSource.indexOf("pub(crate) async fn sync_preview_browser("));
        expect(sync).toContain("let clipboard_had_focus =");
        expect(sync.indexOf("let clipboard_had_focus =")).toBeLessThan(sync.indexOf("let browser = build(&handle)?"));
        expect(sync).toContain("if (navigate || showing)");
        expect(sync).toContain("else if clipboard_had_focus");
        expect(sync).toContain("focus_window_content(&clipboard)?");
        expect(sync).toContain('"webpage focus handoff"');
    });

    it("lets keyboard focus follow the cursor instead of always moving to a Space preview", () => {
        const commit = sourceBetween("fn commit_preview_window", "#[tauri::command]");
        expect(commit).toMatch(/preview_focus::commit_focus_target\(\s*prepared\.mode\.takes_focus\(\),\s*cursor_in_preview,\s*prepared\.payload\.item_type == "ImageText",?\s*\)/);
        expect(commit).toContain("set_focusable(focus_target == Some(preview_focus::FocusTarget::Preview))");
        expect(commit).not.toContain("set_focusable(prepared.mode.takes_focus())");
        expect(commit).not.toContain("if prepared.mode.takes_focus()");
        expect(mainSource).not.toContain("fn focus_window_under_cursor");
    });

    it("returns focus to the clipboard whenever the cursor enters it, without WebView pointer events", () => {
        const watch = sourceBetween("fn ensure_focus_watch", "fn activate_from_background");
        expect(watch).toContain("watch.pending(cursor_focus_region(&app))");
        expect(watch).toContain("preview_focus::eligibility(target, focus_watch_state(&app))");
        expect(watch).toMatch(/activate_from_background\(\s*&clipboard_window/);
        const show = sourceBetween("CLIPBOARD_VISIBLE.store(true, Ordering::SeqCst);", "let x = layout.x;");
        expect(show).toContain("ensure_focus_watch(window.app_handle())");
        const state = sourceBetween("fn focus_watch_state", "fn focus_watch_needed");
        expect(state).toContain("!other_vpaste_window_focused(app)");
        expect(state).toContain("!PREVIEW_HOVER.load(Ordering::SeqCst)");
        expect(mainSource).toContain("AttachThreadInput(current_thread, foreground_thread, 1)");
    });

    it("keeps one cleared hidden preview resident without an idle destruction timer", () => {
        const closing = sourceBetween("fn hide_preview_window", "fn show_main_panel_for_app");
        expect(closing).toContain("close_preview_and_focus(app)");
        expect(closing).toContain("close_preview_window(&app)");
        const retention = sourceBetween("fn close_preview_window", "fn hide_preview_and_clipboard");
        expect(retention).toContain("clear_preview_content(&preview_window)");
        expect(retention).toContain("preview_window.hide()");
        expect(retention).not.toContain("auxiliary_windows::destroy");
        expect(mainSource).not.toContain("PREVIEW_IDLE_RETENTION");
        expect(mainSource).not.toContain("PREVIEW_IDLE_RELEASE");
    });

    it("warms only a blank unfocused preview after the primary page is ready", () => {
        const warming = sourceBetween("fn prewarm_preview_window", "fn build_preview_window");
        expect(warming).toContain("tauri::async_runtime::spawn");
        expect(warming).toContain("auxiliary_windows::ensure");
        expect(warming).toContain("WindowKind::ClipboardPreview");
        for (const forbidden of [".show()", ".hide()", "set_focus", "clear_preview_content", "PREVIEW_REQUESTS.begin", "fetch_link", "image_preview_asset_path", "emit("]) {
            expect(warming).not.toContain(forbidden);
        }
        expect(startupSource).toContain("take_preview_warmup");
        expect(startupSource).toContain("crate::prewarm_preview_window");
        expect(auxiliarySource).toContain("state.creation.lock()");
    });

    it("ignores cancelled content without discarding the resident window and preserves close paths", () => {
        const opening = sourceBetween("async fn show_preview_window", "fn resize_preview_image_window");
        expect(opening).toContain("PREVIEW_REQUESTS.current(request_id)");
        expect(opening).not.toContain("destroy");
        expect(mainSource).not.toContain("discard_cancelled_preview_window");
        const mainHide = sourceBetween("fn finish_hide_window_locked", "fn finish_hide_window(");
        expect(mainHide).toContain("retain_preview_window");
        expect(mainHide).toContain("!PREVIEW_PINNED.load");
        const closeEvent = sourceBetween('if matches!(window.label(), "clipboardPreview" | browser_preview::LABEL) {', 'if window.label() == "tabEditor" {');
        expect(closeEvent).toContain("retain_preview_window");
        expect(closeEvent).not.toContain("auxiliary_windows::destroy_native");
    });

    it("records native readiness, preparation and visible commit timings without content fields", () => {
        const commit = sourceBetween("fn commit_preview_window", "async fn show_preview_window");
        expect(commit).toContain("preview timing:");
        for (const metric of ["window_ready_ms", "prepare_ms", "render_wait_ms", "commit_ms", "total_ms"]) {
            expect(commit).toContain(metric);
        }
        expect(auxiliarySource).toContain("native_create_ms");
        expect(auxiliarySource).toContain("page_ready_ms");
    });

    it("uses one outer frame: CSS for the legacy preview and DWM only for the Windows WinUI fallback", () => {
        const creation = sourceBetween(
            "fn build_preview_window",
            "fn preview_window_active",
        );
        const showing = sourceBetween(
            "fn show_preview_window",
            "fn resize_preview_image_window",
        );
        const preCloseWindowEvents = sourceBetween(
            ".on_window_event(|window, event| {",
            "if let tauri::WindowEvent::CloseRequested",
        );
        const shellRule = previewStyles.match(/\.preview-shell\s*\{([^}]*)\}/)?.[1];
        const systemShellRule = previewStyles.match(/\.preview-shell\[data-chrome="winui"\]\s*\{([^}]*)\}/)?.[1];

        expect(creation).toContain(".transparent(true)");
        expect(creation).toContain(".background_color(tauri::window::Color(0, 0, 0, 0))");
        expect(creation).toMatch(/let system_frame =\s*cfg!\(all\(target_os = "windows", feature = "winui"\)\) && main_panel_mode::winui\(\);/);
        expect(creation).toContain(".shadow(system_frame)");
        expect(creation).toMatch(/if !system_frame \{[^}]*window\.set_shadow\(false\)/);
        expect(creation).toMatch(/if system_frame \{\s*apply_winui_auxiliary_frame\(window\)/);
        expect(creation).toContain("DWMWA_WINDOW_CORNER_PREFERENCE");
        expect(creation).not.toContain("apply_windows_rounded_window_region");
        expect(showing).not.toContain("apply_windows_rounded_window_region");
        expect(preCloseWindowEvents).not.toContain("apply_windows_rounded_window_region");
        expect(preCloseWindowEvents).toContain("browser_preview::follow_parent(window.app_handle())");
        expect(shellRule).toContain("border-radius: var(--ui-radius-window)");
        expect(uiTokens).toContain("--ui-radius-window: 12px");
        expect(shellRule).toContain("overflow: hidden");
        expect(systemShellRule).toContain("border-radius: 0");
        expect(systemShellRule).toContain("background: var(--ui-winui-aux-window-surface)");
        expect(systemShellRule).toContain("backdrop-filter: none");
    });

    it("leaves the HWND unpainted when the WinUI fallback uses Acrylic", () => {
        const material = sourceBetween("fn apply_winui_auxiliary_frame", "fn preview_window_active");
        expect(material).toMatch(/else if material && extended \{\s*None/);
        expect(material).toContain("webview.window().set_background_color(host_fill)");
        expect(material).toContain("webview.set_background_color(Some(");
        expect(material).not.toContain("window.set_background_color(Some(");
    });
});
