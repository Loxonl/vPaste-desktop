import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const nativeFile = (name: string) => readFileSync(resolve("src-tauri/native-demo/windows/winui", name), "utf8");

describe("WinUI window material ownership", () => {
    it("uses one system Acrylic backdrop on the existing XAML host", () => {
        const panel = nativeFile("WinUiPanel.cpp");
        const backdrop = nativeFile("WinUiBackdrop.h");
        expect(panel).toContain("ConfigureIslandAcrylic(");
        expect(panel).toContain("g_panel.xamlSource, g_panel.window, enabled, g_panel.acrylicBackdrop");
        expect(backdrop).toContain("DesktopAcrylicController::IsSupported()");
        expect(backdrop).toContain("source.SystemBackdrop(material.as<SystemBackdrop>())");
        expect(backdrop).toContain("acrylic.AddSystemBackdropTarget(target)");
        expect(backdrop).toContain("acrylic.SetSystemBackdropConfiguration(configuration)");
    });

    it("shares the Acrylic canvas only within the dock and gives the separate queue a themed canvas", () => {
        for (const file of ["WinUiPanel.cpp", "WinUiTagManager.cpp"]) {
            expect(nativeFile(file).includes("WindowCanvasBackground()")).toBe(true);
        }
        const queue = nativeFile("WinUiQueueView.cpp");
        expect(queue).toContain('ApplyStyle(root, L"VPaste.QueueCanvas")');
        expect(queue).not.toContain("WindowCanvasBackground()");
    });

    it("keeps an explicit opaque fallback and the native caption in the app theme", () => {
        const panel = nativeFile("WinUiPanel.cpp");
        expect(panel.includes("g_panel.windowCanvas.Color(")).toBe(true);
        expect(panel.includes("DWMWA_USE_IMMERSIVE_DARK_MODE")).toBe(true);
        expect(panel.includes("ConfigureAcrylicBackdrop(false)")).toBe(true);
    });

    it("tracks the shared appearance and backdrop headers in both native and Cargo builds", () => {
        const project = nativeFile("WinUiPanel.vcxproj");
        const build = readFileSync(resolve("src-tauri/build.rs"), "utf8");
        for (const header of ["WinUiAppearance.h", "WinUiBackdrop.h"]) {
            expect(project).toContain(`ClInclude Include="${header}"`);
            expect(build).toContain(`native-demo/windows/winui/${header}"`);
        }
    });

    it("detaches the backdrop before destroying its native host", () => {
        const panel = nativeFile("WinUiPanel.cpp");
        const stop = panel.slice(panel.indexOf("case kStopWindow:"), panel.indexOf("case kPanelResponse:"));
        const detach = stop.indexOf("g_panel.xamlSource.SystemBackdrop(nullptr)");
        expect(detach).toBeGreaterThanOrEqual(0);
        expect(detach).toBeLessThan(stop.indexOf("DestroyWindow(window)"));
        const cleanup = panel.slice(panel.indexOf("// Release UI objects on their STA"), panel.indexOf("g_panel.search = nullptr"));
        expect(cleanup.includes(".SystemBackdrop(")).toBe(false);
    });

    it("suppresses the docked Win11 DWM border while keeping an unscaled 1 DIP top stroke and system borders for tag manager/high contrast", () => {
        const panel = nativeFile("WinUiPanel.cpp");
        expect(panel).toContain("void ApplyWindowBorderPolicy(");
        expect(panel).toContain("DWMWA_BORDER_COLOR");
        expect(panel).toContain("DWMWA_COLOR_NONE");
        expect(panel).toContain("DWMWA_COLOR_DEFAULT");
        expect(panel).toContain("SurfaceStrokeColorDefaultBrush");
        expect(panel).toContain("g_panel.dockHost.Children().Append(g_panel.viewport);");
        expect(panel).toContain("g_panel.dockHost.Children().Append(g_panel.topBorder);");
        expect(panel).toContain("g_panel.xamlSource.Content(g_panel.dockHost);");
        expect(panel).toContain("g_panel.topBorder = nullptr;");
        expect(panel).toContain("g_panel.dockHost = nullptr;");
    });
});
