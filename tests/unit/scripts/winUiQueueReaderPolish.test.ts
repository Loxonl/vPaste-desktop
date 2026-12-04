import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const native = (name: string) => readFileSync(`src-tauri/native-demo/windows/winui/${name}`, "utf8");

describe("WinUI queue and reader polish", () => {
    it("keeps the queue affordances on the existing nonactivating surface", () => {
        const queue = native("WinUiQueueView.cpp");
        const window = native("WinUiQueueWindow.cpp");
        expect(queue).toContain("QueueGrip()");
        expect(queue).toContain('L"queue-next"');
        expect(queue).toContain("visual.nextBadge.Padding(next ? Thickness{6, 1, 6, 1} : Thickness{0, 1, 0, 1});");
        expect(queue).toContain("bar.Translation({0, 0, 0});");
        expect(queue).toContain("OpacityTransition(");
        expect(queue).toContain("ScaleTransition(");
        expect(window).toContain("WS_EX_NOACTIVATE");
        expect(window).toContain("return MA_NOACTIVATE;");
    });

    it("routes image tools through reader generations and keeps visual motion on XAML elements", () => {
        const reader = native("WinUiReader.cpp");
        const bridge = readFileSync("src-tauri/src/winui_panel.rs", "utf8");
        expect(reader).toContain('L"reader-image-tools"');
        expect(reader).toContain('L"ToggleButtonBorderBrush"');
        expect(reader).toContain("if (displayedImage) displayedImage->tools.Visibility(");
        expect(reader).toContain("PointerWheelChanged(");
        expect(reader).toContain("std::chrono::milliseconds(1200)");
        expect(reader).toContain('Target(L"Translation")');
        expect(reader).not.toContain("GetElementVisual(");
        expect(bridge).toContain('"nativeReaderCopy"');
        expect(bridge).toContain('"nativeReaderImageText"');
    });
});
