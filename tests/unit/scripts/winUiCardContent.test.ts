import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const directory = "src-tauri/native-demo/windows/winui/";
const read = (path: string) => readFileSync(path, "utf8");

describe("native card content feedback", () => {
    it("ships file type art in the WinUI DLL and loads it without runtime SVG parsing", () => {
        const content = read(`${directory}WinUiCardContent.cpp`);
        const fileIcons = content.slice(content.indexOf("namespace {"), content.indexOf("LoadTransparencyGrid"));
        expect(fileIcons).toContain("BitmapImage");
        expect(fileIcons).toContain("FindResourceW");
        expect(fileIcons).not.toContain("SvgImageSource");
        expect(read(`${directory}WinUiPanel.vcxproj`)).toContain('ResourceCompile Include="$(VPasteFileIconResources)"');
    });
    it("uses native ranges and the accepted query rather than HTML or a second renderer", () => {
        const content = read(`${directory}WinUiCardContent.cpp`);
        expect(content.includes("FindStringOrdinal")).toBe(true);
        expect(content.includes("TextHighlighter")).toBe(true);
        for (const forbidden of ["WebView", "SetClipboardData", "SendInput", "SetWindowPos"])
            expect(content.includes(forbidden)).toBe(false);
        expect(read("src-tauri/src/winui_panel.rs").includes('"highlightTerms"')).toBe(true);
    });
    it("builds the shared card policy and keeps retry in the native request path", () => {
        const panel = read(`${directory}WinUiPanel.cpp`);
        expect(panel.includes('Text(L"Retry preview")')).toBe(true);
        expect(panel.includes("RequestCardDetails(")).toBe(true);
    });
    it("excludes child actions from both card paste gestures", () => {
        const panel = read(`${directory}WinUiPanel.cpp`);
        const tapCard = panel.match(/const auto tapCard = \[target\][\s\S]*?\n            \};/)?.[0];
        expect(tapCard).toContain("IsCardAction(source)");
        expect(tapCard).toContain("IsCardScrollControl(source)");
        for (const event of ["TappedEvent", "DoubleTappedEvent"]) {
            expect(panel).toContain(`surface.AddHandler(UIElement::${event}(),`);
        }
    });
});
