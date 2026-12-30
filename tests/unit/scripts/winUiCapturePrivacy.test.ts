import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const native = "src-tauri/native-demo/windows/winui/";
const read = (path: string) => readFileSync(path, "utf8");
const cpp = readdirSync(native).filter(name => name.endsWith(".cpp"));
const header = read(`${native}WinUiCapturePrivacy.h`);

describe("WinUI windows and the screen capture setting", () => {
    it("decides for every native window class whether it shows clipboard content", () => {
        const list = header.slice(header.indexOf("CaptureContentWindowClasses{"), header.indexOf("};"));
        const hidden = [...list.matchAll(/L"([^"]+)"/g)].map(match => match[1]);
        expect(hidden).toEqual([
            "VPasteWinUiExperimentWindow",
            "VPasteWinUiReader",
            "VPasteWinUiQueueWindow",
            "Microsoft.UI.Content.PopupWindowSiteBridge",
        ]);
        // The tray menu and the developer tool never show history, so they can be captured.
        const visible = ["VPasteWinUiTrayWindow", "VPasteWinUiAcrylicTunerWindow"];
        const registered = cpp.flatMap(name => [...read(native + name).matchAll(/constexpr wchar_t \w*Class\[\] = L"([^"]+)"/g)].map(match => match[1]));
        expect(registered.sort()).toEqual([...hidden.filter(name => name.startsWith("VPaste")), ...visible].sort());
    });

    it("protects each content window when it is created and when it is shown again", () => {
        for (const name of ["WinUiPanel.cpp", "WinUiReader.cpp", "WinUiQueueWindow.cpp"]) {
            const source = read(native + name);
            expect(source, name).toContain('#include "WinUiCapturePrivacy.h"');
            expect(source, name).toContain("KeepCapturePrivacyWhenShown(");
        }
        for (const name of ["WinUiReader.cpp", "WinUiQueueWindow.cpp"]) {
            expect(read(native + name), name).toContain("ApplyCapturePrivacyToHwnd(");
        }
        expect(read(`${native}WinUiTrayWindow.cpp`)).not.toContain("CapturePrivacy");
    });

    it("loads the export on both sides and applies the saved setting before the first show", () => {
        expect(read(`${native}WinUiPanel.cpp`)).toContain("int32_t vpaste_winui_set_capture_hidden(bool hidden)");
        expect(read("scripts/check-windows-release-binary.ps1")).toContain("'set_capture_hidden'");
        const rust = read("src-tauri/src/winui_panel.rs");
        const initialize = rust.slice(rust.indexOf("pub(crate) fn initialize("), rust.indexOf("let _ = APP.set("));
        expect(initialize).toContain("set_capture_hidden(crate::config::get().hide_in_screen_capture)");
        const version = read("src-tauri/src/winui_panel/bridge.rs").match(/PROTOCOL_VERSION: u32 = (\d+)/)![1];
        expect(read(`${native}WinUiBridge.h`)).toMatch(new RegExp(`BridgeVersion = ${version}\\b`));
    });
});
