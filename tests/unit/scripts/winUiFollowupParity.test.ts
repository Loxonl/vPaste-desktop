import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { readWinUiPanelWithSelfTests } from "./winUiPanelSource";

const read = (path: string) => readFileSync(resolve(path), "utf8");
const panel = readWinUiPanelWithSelfTests();

describe("reviewed reference artwork and native window contracts", () => {
    it("uses the Segoe Fluent ClipboardList at toolbar size and keeps the queue motion", () => {
        const start = panel.indexOf("FontIcon queueIcon;");
        const queue = panel.slice(start, panel.indexOf("g_panel.queueOpen.Click", start));
        expect(queue).toContain('Media::FontFamily{L"Segoe Fluent Icons, Segoe MDL2 Assets"}');
        expect(queue).toContain('queueIcon.Glyph(L"\\uF0E3")');
        for (const metric of ["FontSize", "Width", "Height"])
            expect(queue).toContain(`queueIcon.${metric}(vpaste::winui::CompactIconSize)`);
        expect(queue).toContain("BindIconMotion(g_panel.queueOpen)");
        expect(queue).not.toContain("queueIcon.Foreground(");
    });
    it("centers both search states on the same header axis as queue and settings", () => {
        const styles = read("src-tauri/native-demo/windows/winui/WinUiAppearance.h");
        const header = styles.slice(styles.indexOf('x:Key="VPaste.ClipboardHeader"'), styles.indexOf('x:Key="VPaste.CardMenuPresenter"'));
        expect(header).not.toContain('Property="BorderThickness"');
        expect(panel).toContain("alignedWithHeader(trigger)");
        expect(panel).toContain("alignedWithHeader(field)");
    });
    it("keeps a cancellable animation object for a dragged tab instead of an unowned implicit transition", () => {
        const reset = panel.slice(panel.indexOf("void ResetTabDropOffsets()"), panel.indexOf("void BeginTabDropPreview("));
        expect(reset).toContain("tab.StopAnimation(");
        expect(reset).toContain('L"VPaste.TabDropAnimation"');
        const rebuild = panel.slice(panel.indexOf("void RebuildDynamicTabs()"), panel.indexOf("void ApplyFilters("));
        expect(rebuild).not.toContain("g_panel.customTabs.Items().Clear()");
    });
    it("routes the Windows WinUI tray before WebView creation, retaining the existing fallback", () => {
        const main = read("src-tauri/src/main.rs");
        const tray = main.slice(main.indexOf("async fn show_vpaste_tray_menu("), main.indexOf("fn install_vpaste_tray("));
        const nativeRoute = tray.indexOf("winui_panel::tray::open(");
        expect(nativeRoute).toBeGreaterThanOrEqual(0);
        expect(nativeRoute).toBeLessThan(tray.indexOf("auxiliary_windows::ensure("));
        const warmup = main.slice(main.indexOf("install_vpaste_tray(app.handle())?"), main.indexOf("// Register user-facing entry points"));
        expect(warmup.includes("!main_panel_mode::winui()")).toBe(true);
        expect(main).toContain('App("tray-menu".into())');
        const hide = main.slice(main.indexOf("fn hide_tray_menu("), main.indexOf("fn resize_tray_menu("));
        expect(hide).toContain("window.hide()");
        expect(hide).toContain('#[cfg(not(target_os = "windows"))]');
    });
    it("reuses existing tray actions instead of moving capture or updater policy into XAML", () => {
        const rust = read("src-tauri/src/winui_panel.rs");
        expect(rust.includes('"nativeTrayAction" => tray::dispatch')).toBe(true);
        const tray = read("src-tauri/src/winui_panel/tray.rs");
        for (const action of ["history_pause::set_paused", "history_pause::pause_for", "show_main_panel_for_app", "open_config_window_from_source", "restart_and_install_app_update", "quit_app"]) {
            expect(tray).toContain(action);
        }
    });
    it("uses the shipping file icon manifest and same special product glyphs", () => {
        const file = read("src-tauri/src/winui_panel/file_icons.rs");
        expect(file).toContain("node_modules/material-icon-theme/dist/material-icons.json");
        const web = read("src/clipboard/FileTypePresentation.tsx");
        for (const [glyph, asset] of [["DOCUMENT_GLYPH_PATH", "document-stack"], ["FOLDER_GLYPH_PATH", "yellow-folder"]]) {
            const path = web.match(new RegExp(`const ${glyph} = "([^"]+)"`))![1];
            expect(read(`src-tauri/native-demo/windows/winui/file-icons/vpaste-${asset}.svg`)).toContain(path);
        }
        expect(panel).toContain("row.dimensionsFrame.Visibility(row.dimensions.Visibility())");
        expect(panel).not.toContain("GetParent(row.dimensions)");
    });
    it("gives Windows caption dragging to WebView2 rather than a competing IPC move loop", () => {
        const config = read("src/config/Config.tsx");
        expect(config).toContain("nativeWindowsSurface ? undefined :");
        expect(read("src/config/ConfigLayout.module.css")).toContain("-webkit-app-region: drag");
        expect(read("src-tauri/src/main.rs")).not.toContain("config_window_drag::start_config_window_drag");
    });
});
