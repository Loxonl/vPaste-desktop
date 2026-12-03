import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";

const source = (name: string) => readFileSync(resolve(name), "utf8");
const has = (text: string, token: string) => expect(text.includes(token), token).toBe(true);

describe("WinUI native drag contract", () => {
    it("connects native gestures to a bounded Rust preparation request, not clipboard paste", () => {
        const panel = source("src-tauri/native-demo/windows/winui/WinUiPanel.cpp");
        const bridge = source("src-tauri/src/winui_panel.rs");
        for (const token of ["CardDragSource", ".DragStarting(", ".DropCompleted(", "g_historyRefreshAfterDrag"]) has(panel, token);
        has(bridge, '"dragPrepare"');
        has(bridge, '"dragBegin" | "dragEnd"');
        has(source("src-tauri/src/main.rs"), "winui_panel::dragging()");
    });

    it("uses standard storage items and always cancels pending deferrals on shutdown", () => {
        const drag = source("src-tauri/native-demo/windows/winui/WinUiDrag.cpp");
        for (const token of ["SetStorageItems", "SetText", "SetWebLink", "CreateHtmlFormat", "deferral.Complete()", "session->ended", "GetAsyncKeyState"]) has(drag, token);
        for (const forbidden of ["SetCursor(", "SetWindowsHookEx", "SHDoDragDrop", "SetCapture("]) expect(drag.includes(forbidden)).toBe(false);
    });

    it("configures system drag visuals before deferring data preparation", () => {
        const drag = source("src-tauri/native-demo/windows/winui/WinUiDrag.cpp");
        const start = drag.slice(drag.indexOf("void CardDragSource::Start("), drag.indexOf("void CardDragSource::Receive("));
        const deferred = drag.slice(drag.indexOf("static winrt::fire_and_forget Populate("), drag.indexOf("CardDragSource::CardDragSource("));
        const deferral = start.indexOf("args.GetDeferral()");
        expect(deferral).toBeGreaterThanOrEqual(0);
        for (const configuration of ["args.AllowedOperations(", "args.DragUI().SetContentFromDataPackage()"]) {
            const position = start.indexOf(configuration);
            expect(position, configuration).toBeGreaterThanOrEqual(0);
            expect(position, configuration).toBeLessThan(deferral);
            expect(deferred, configuration).not.toContain(configuration);
        }
    });

    it("retains queue move menus while adding a local-only reorder grip", () => {
        const queue = source("src-tauri/native-demo/windows/winui/WinUiQueueView.cpp");
        for (const token of ["QueueDropOrder", "QueuePointerSlot", "pendingDragState", "CapturePointer(args.Pointer())", "PointerCaptureLost", "queueReorder", "MenuFlyout rowMenu"]) has(queue, token);
    });

    it("releases the drag owner before closing the XAML apartment", () => {
        const panel = source("src-tauri/native-demo/windows/winui/WinUiPanel.cpp");
        const cleanup = panel.slice(panel.indexOf("// Release UI objects on their STA"), panel.indexOf("CoUninitialize();"));
        has(cleanup, "g_panel.cardDrag.reset()");
        expect(cleanup.indexOf("g_panel.cardDrag.reset()") < cleanup.indexOf("g_panel.xamlSource.Close()")).toBe(true);
        const prepare = source("src-tauri/src/winui_panel/drag.rs");
        has(prepare, "MAX_DRAG_JSON_BYTES");
        has(prepare, "crate::materialize_native_drag_image");
        has(prepare, "crate::parse_file_clipboard_content");
    });

    it("hides the WinUI panel on first drag-out after deferral without canceling the drag session", () => {
        const dragHeader = source("src-tauri/native-demo/windows/winui/WinUiDrag.h");
        const dragSource = source("src-tauri/native-demo/windows/winui/WinUiDrag.cpp");
        const panel = source("src-tauri/native-demo/windows/winui/WinUiPanel.cpp");
        const rustPanel = source("src-tauri/src/winui_panel.rs");

        for (const token of ["IsCursorOutsidePanelRect", "bool Ready() const;", "void StopBoundaryPolling();"]) {
            has(dragHeader, token);
        }
        for (const token of ["PtInRect(&panelRect, cursorPt)", "milliseconds(33)", "StartBoundaryPollingAfterReady", "StopBoundaryPolling()"]) {
            has(dragSource, token);
        }
        // deferral 完成后的轮询阶段绝不因为 VK_LBUTTON 抬起就主动 Cancel()
        const stripLineComments = (code: string) => code.replace(/\/\/[^\n]*/g, "");
        const tickStart = dragSource.indexOf("session->timer.Tick(");
        const tickEnd = dragSource.indexOf("session->timer.Start();", tickStart);
        expect(tickStart).toBeGreaterThanOrEqual(0);
        expect(tickEnd).toBeGreaterThan(tickStart);
        const tickBlock = stripLineComments(dragSource.slice(tickStart, tickEnd));
        const pollBranch = tickBlock.slice(tickBlock.indexOf("pollBoundary"));
        expect(pollBranch).not.toContain("VK_LBUTTON");
        expect(pollBranch).not.toContain("Reset(");
        expect(pollBranch).not.toContain("Cancel(");

        // 面板侧独立拖出隐藏状态、双保险检测与生命周期守卫
        for (const token of [
            "bool g_hiddenForCardDrag = false;",
            "void HidePanelForCardDrag() noexcept",
            "bool MaybeHidePanelForCardDrag(",
            "root.DragLeave(",
            "g_panel.cardDrag->Ready()",
            "IsCursorOutsidePanelRect(panelRect, cursorPt)",
            "std::exchange(g_hiddenForCardDrag, false)",
            "VPASTE_WINUI_DRAG_OUT_HIDE_CHECK",
        ]) {
            has(panel, token);
        }

        const hideForDragStart = panel.indexOf("void HidePanelForCardDrag() noexcept");
        const hideForDragEnd = panel.indexOf("bool MaybeHidePanelForCardDrag(", hideForDragStart);
        expect(hideForDragStart).toBeGreaterThanOrEqual(0);
        expect(hideForDragEnd).toBeGreaterThan(hideForDragStart);
        const hideForDragBody = stripLineComments(panel.slice(hideForDragStart, hideForDragEnd));
        has(hideForDragBody, "g_panel.dockMotion->SetVisible(false, false)");
        has(hideForDragBody, "g_visibilityChanged(false)");
        expect(hideForDragBody).not.toContain("cardDrag->Cancel()");
        expect(hideForDragBody).not.toContain("xamlSource.Content(nullptr)");

        // 隐藏期内窗口消息守卫与 Rust 侧重入保护，且不升级 BridgeVersion
        const wndProc = panel.slice(panel.indexOf("LRESULT CALLBACK WindowProc("), panel.indexOf("case kSetLanguage:"));
        for (const msg of ["case kShowWindow:", "case kHideWindow:", "case kHideForQueuePaste:", "case kToggleWindow:", "case kFocusHistory:"]) {
            const pos = wndProc.indexOf(msg);
            expect(pos, msg).toBeGreaterThanOrEqual(0);
            expect(wndProc.slice(pos, pos + 160), msg).toContain("if (g_hiddenForCardDrag) return S_OK;");
        }
        has(rustPanel, "should_ignore_visibility_command_during_hidden_drag");
        has(source("src-tauri/native-demo/windows/winui/WinUiBridge.h"), "BridgeVersion = 11;");
    });
});
