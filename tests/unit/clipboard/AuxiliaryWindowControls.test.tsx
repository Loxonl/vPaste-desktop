import type { ReactElement } from "react";
import { act, cleanup, fireEvent, render as renderUi, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import EmojiPicker from "../../../src/clipboard/EmojiPicker";
import PasteQueue from "../../../src/clipboard/PasteQueue";
import PasteFallbackNotice from "../../../src/clipboard/PasteFallbackNotice";
import Preview from "../../../src/clipboard/Preview";
import TabEditor from "../../../src/clipboard/TabEditor";
import TrayMenu from "../../../src/tray/TrayMenu";
import { MotionTestProvider } from "../../../src/ui/motion/MotionTestProvider";

const render = (ui: ReactElement) => renderUi(<MotionTestProvider>{ui}</MotionTestProvider>);

const tauri = vi.hoisted(() => ({
    emit: vi.fn(),
    emitTo: vi.fn(),
    invoke: vi.fn(),
    listen: vi.fn(),
}));
const update = vi.hoisted(() => ({
    state: { status: "idle", source: "direct" },
    openAppStore: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
    convertFileSrc: (path: string) => `asset://${path}`,
    invoke: tauri.invoke,
}));

vi.mock("@tauri-apps/api/event", () => ({
    emit: tauri.emit,
    emitTo: tauri.emitTo,
    listen: tauri.listen,
}));

vi.mock("@tauri-apps/plugin-log", () => ({ error: vi.fn() }));

vi.mock("../../../src/lang", () => ({
    useLanguage: () => ({
        languageCode: "Chinese",
        setLanguageCode: vi.fn(),
        t: (key: string, params?: Record<string, unknown>) =>
            key === "tray.historyPausedRemaining" ? `${key}:${params?.minutes}` : key,
    }),
}));

vi.mock("../../../src/theme", () => ({
    loadAndApplyTheme: vi.fn(async () => undefined),
    setThemePreview: vi.fn(),
}));

vi.mock("../../../src/update", () => ({
    restartReady: () => false,
    storeUpdateAvailable: (state: { status: string; source: string }) =>
        state.source === "macAppStore" && state.status === "available",
    useAppUpdateState: () => ({
        state: update.state,
        restartToUpdate: vi.fn(),
        openAppStore: update.openAppStore,
    }),
}));

afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
});

describe("auxiliary window controls", () => {
    beforeEach(() => {
        update.state = { status: "idle", source: "direct" };
        update.openAppStore.mockReset().mockResolvedValue(undefined);
        localStorage.clear();
        tauri.emit.mockReset().mockResolvedValue(undefined);
        tauri.emitTo.mockReset().mockResolvedValue(undefined);
        tauri.invoke.mockReset().mockImplementation(async (command: string) => {
            if (command === "get_clipboard_history_pause") return { paused: false, remainingMinutes: null };
            if (command === "list_recent_app_source_options") return [];
            return undefined;
        });
        tauri.listen.mockReset().mockResolvedValue(() => undefined);
    });

    it.each(["never", "always"] as const)("exits the queue in one click with reduced motion %s", async reducedMotion => {
        vi.stubGlobal("__TAURI_INTERNALS__", {});
        const queued = {
            active: true,
            busy: false,
            capacity: 100,
            revision: 1,
            items: [{ id: 1, hash: "A", itemType: "Text", content: "Queued fixture", time: 1 }],
        };
        tauri.invoke.mockImplementation(async (name: string) => {
            if (name === "get_paste_queue_state") return queued;
            if (name === "set_paste_queue_active") {
                return { ...queued, active: false, revision: 2, items: [] };
            }
        });
        const user = userEvent.setup();
        try {
            renderUi(<MotionTestProvider reducedMotion={reducedMotion}><PasteQueue /></MotionTestProvider>);
            await screen.findByText("Queued fixture");
            await user.click(screen.getByRole("button", { name: "pasteQueue.close" }));
            await waitFor(() => expect(screen.queryByText("Queued fixture")).not.toBeInTheDocument());
            expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
            expect(tauri.invoke.mock.calls.filter(([command]) => command === "set_paste_queue_active"))
                .toEqual([["set_paste_queue_active", { active: false }]]);
            expect(tauri.listen.mock.calls.map(([event]) => event)).not.toContain("paste-queue-exit-requested");
        } finally {
            cleanup();
            vi.unstubAllGlobals();
        }
    });

    it("shows a rejected macOS queue exit without discarding its contents", async () => {
        vi.stubGlobal("__TAURI_INTERNALS__", {});
        const platform = vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "get_paste_queue_state") {
                return {
                    active: true,
                    busy: true,
                    capacity: 100,
                    revision: 1,
                    items: [{ id: 1, hash: "A", itemType: "Text", content: "Queued fixture", time: 1 }],
                };
            }
            if (command === "set_paste_queue_active") throw new Error("Paste in progress");
        });
        try {
            renderUi(<PasteQueue />);
            await screen.findByText("Queued fixture");
            await userEvent.setup().click(screen.getByRole("button", { name: "pasteQueue.close" }));
            expect(await screen.findByRole("alert")).toHaveTextContent("Paste in progress");
            expect(screen.getByText("Queued fixture")).toBeInTheDocument();
            expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
        } finally {
            cleanup();
            platform.mockRestore();
            vi.unstubAllGlobals();
        }
    });

    it("opens permission settings before destroying the fallback notice", async () => {
        const user = userEvent.setup();
        render(<PasteFallbackNotice />);

        await user.click(screen.getByRole("button", { name: "common.settings" }));

        expect(tauri.invoke.mock.calls.slice(-2)).toEqual([
            ["open_config_window", { target: "permissions" }],
            ["hide_paste_fallback_notice"],
        ]);
    });

    it("renders generic paste failure guidance without a permission action", () => {
        render(<PasteFallbackNotice showSettingsAction={false} />);

        expect(screen.getByRole("status")).toHaveTextContent(
            "clipboard.copyFallbackNotice",
        );
        expect(screen.queryByRole("button")).not.toBeInTheDocument();
    });

    it("keeps Emoji selection on the existing event and close path", async () => {
        const user = userEvent.setup();
        render(<EmojiPicker />);

        await user.pointer({
            keys: "[MouseLeft]",
            target: screen.getByRole("menuitem", { name: "tabs.emojiPrefix 📋" }),
        });

        await waitFor(() => expect(tauri.emitTo).toHaveBeenCalledWith("tabEditor", "emoji-prefix-selected", "📋"));
        expect(tauri.emit).toHaveBeenCalledWith("emoji-prefix-selected", "📋");
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("hide_emoji_picker_window"));
    });

    it("keeps preview pin state and its Tauri command synchronized", async () => {
        const user = userEvent.setup();
        render(<Preview />);

        const pin = screen.getByRole("button", { name: "preview.pin" });
        await user.click(pin);
        expect(tauri.invoke).toHaveBeenLastCalledWith("set_preview_pinned", { pinned: true });
        expect(screen.getByRole("button", { name: "preview.unpin" })).toHaveAttribute("aria-pressed", "true");
    });

    it("reports hover entry and exit only until the preview is promoted", async () => {
        const listeners = new Map<string, (event: { payload: unknown }) => void>();
        tauri.listen.mockImplementation(async (name: string, callback: (event: { payload: unknown }) => void) => {
            listeners.set(name, callback);
            return () => undefined;
        });
        const { container } = render(<Preview />);
        act(() => listeners.get("preview-item")?.({ payload: { itemType: "Text", content: "Hover content", hover: true } }));
        await waitFor(() => expect(screen.getByText("Hover content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        const shell = container.querySelector('[class*="preview-shell"]')!;
        fireEvent.mouseEnter(shell);
        expect(tauri.invoke).toHaveBeenLastCalledWith("preview_pointer_changed", { inside: true });
        fireEvent.mouseLeave(shell);
        expect(tauri.invoke).toHaveBeenLastCalledWith("preview_pointer_changed", { inside: false });
        tauri.invoke.mockClear();
        act(() => listeners.get("preview-promoted")?.({ payload: null }));
        fireEvent.mouseEnter(shell);
        fireEvent.mouseLeave(shell);
        expect(tauri.invoke.mock.calls.filter(([command]) => command === "preview_pointer_changed"))
            .toEqual([]);
    });

    it("uses the requested direction when preview content moves backward and forward", async () => {
        const listeners = new Map<string, (event: { payload: unknown }) => void>();
        tauri.listen.mockImplementation(async (event: string, callback: (event: { payload: unknown }) => void) => {
            listeners.set(event, callback);
            return () => undefined;
        });
        render(<Preview />);
        await waitFor(() => expect(listeners.has("preview-item")).toBe(true));

        act(() => {
            listeners.get("preview-item")?.({
                payload: { itemType: "Text", content: "First preview" },
            });
        });
        expect((await screen.findByText("First preview")).closest("[data-preview-direction]"))
            .toHaveAttribute("data-preview-direction", "neutral");

        fireEvent.keyDown(window, { key: "ArrowLeft" });
        expect(tauri.invoke).toHaveBeenLastCalledWith(
            "preview_navigate_selection",
            { direction: -1, key: "ArrowLeft" },
        );
        act(() => {
            listeners.get("preview-item")?.({
                payload: { itemType: "Text", content: "Previous preview" },
            });
        });

        await waitFor(() => expect(screen.getByText("Previous preview")).toBeVisible());
        expect(screen.getByText("Previous preview").closest("[data-preview-direction]"))
            .toHaveAttribute("data-preview-direction", "backward");
        expect(screen.getByText("Previous preview").closest("[data-motion-preset]"))
            .toHaveAttribute("data-motion-preset", "preview");

        fireEvent.keyDown(window, { key: "ArrowRight" });
        expect(tauri.invoke).toHaveBeenLastCalledWith(
            "preview_navigate_selection",
            { direction: 1, key: "ArrowRight" },
        );
        act(() => {
            listeners.get("preview-item")?.({
                payload: { itemType: "Text", content: "Next preview" },
            });
        });
        await waitFor(() => expect(screen.getByText("Next preview")).toBeVisible());
        expect(screen.getByText("Next preview").closest("[data-preview-direction]"))
            .toHaveAttribute("data-preview-direction", "forward");
    });

    it("forwards category shortcuts from preview while keeping ordinary Tab navigation", () => {
        render(<Preview />);
        fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
        expect(tauri.invoke).toHaveBeenLastCalledWith("preview_navigate_selection", { direction: 1, key: "Tab", ctrlKey: true });
        fireEvent.keyDown(window, { key: "Tab", ctrlKey: true, shiftKey: true });
        expect(tauri.invoke).toHaveBeenLastCalledWith("preview_navigate_selection", { direction: -1, key: "Tab", ctrlKey: true });
        fireEvent.keyDown(window, { key: "Tab", shiftKey: true });
        expect(tauri.invoke).toHaveBeenLastCalledWith("preview_navigate_selection", { direction: -1, key: "Tab" });
        tauri.invoke.mockClear();
        for (const modifiers of [{ metaKey: true }, { altKey: true }, { ctrlKey: true, metaKey: true }, { ctrlKey: true, isComposing: true }]) {
            fireEvent.keyDown(window, { key: "Tab", ...modifiers });
        }
        expect(tauri.invoke.mock.calls.filter(([command]) => command === "preview_navigate_selection"))
            .toEqual([]);
    });

    it("keeps the Emoji picker anchored to the editor trigger rectangle", async () => {
        const user = userEvent.setup();
        localStorage.setItem("vpaste.pendingTabEditorPayload", JSON.stringify({
            mode: "add",
            kind: "filter",
            tabs: [],
            languageCode: "Chinese",
        }));
        render(<TabEditor />);

        const trigger = await screen.findByRole("button", { name: "tabs.emojiPrefix" });
        vi.spyOn(trigger, "getBoundingClientRect").mockReturnValue({
            x: 10,
            y: 20,
            width: 34,
            height: 32,
            top: 20,
            right: 44,
            bottom: 52,
            left: 10,
            toJSON: () => ({}),
        });
        await user.click(trigger);

        expect(tauri.invoke).toHaveBeenCalledWith("open_emoji_picker_window", expect.objectContaining({
            anchorLeft: 10,
            anchorTop: 20,
            anchorRight: 44,
            anchorBottom: 52,
        }));
    });

    it("keeps tray commands and dismissal in sequence", async () => {
        const user = userEvent.setup();
        const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function () {
            const height = this.className.includes("tray-menu-frame") ? 184 : 168;
            return {
                x: 0,
                y: 0,
                width: 216,
                height,
                top: 0,
                right: 216,
                bottom: height,
                left: 0,
                toJSON: () => ({}),
            };
        });
        render(<TrayMenu />);

        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("resize_tray_menu", {
            width: 276,
            height: 184,
        }));
        tauri.invoke.mockClear();

        await user.click(await screen.findByRole("menuitem", { name: "tray.settings" }));

        expect(tauri.invoke.mock.calls.slice(-2)).toEqual([
            ["open_config_window"],
            ["hide_tray_menu"],
        ]);
        bounds.mockRestore();
    });

    async function renderTray(state: { paused: boolean; remainingMinutes: number | null }) {
        tauri.invoke.mockImplementation(async (command: string) => command === "get_clipboard_history_pause" ? state : undefined);
        render(<TrayMenu />);
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("get_clipboard_history_pause"));
        await act(async () => undefined);
        tauri.invoke.mockClear();
        const listener = tauri.listen.mock.calls.find(([event]) => event === "clipboard-history-pause-changed")![1];
        return (payload: unknown) => act(() => listener({ payload }));
    }

    it.each([
        ["tray.pauseForMinutes", 0, "pause_clipboard_history_for", { minutes: 5 }],
        ["tray.pauseForMinutes", 1, "pause_clipboard_history_for", { minutes: 15 }],
        ["tray.pauseForMinutes", 2, "pause_clipboard_history_for", { minutes: 30 }],
        ["tray.pauseForHour", 0, "pause_clipboard_history_for", { minutes: 60 }],
        ["tray.pauseUntilResumed", 0, "set_clipboard_history_paused", { paused: true }],
    ])("starts a timed pause from the tray: %s %i", async (name, index, command, args) => {
        await renderTray({ paused: false, remainingMinutes: null });
        const timed = screen.getByRole("menuitem", { name: "tray.timedPause" });
        expect(timed).toHaveAttribute("aria-expanded", "false");
        expect(screen.queryByRole("menuitem", { name: "tray.pauseUntilResumed" })).not.toBeInTheDocument();
        fireEvent.click(timed);
        expect(timed).toHaveAttribute("aria-expanded", "true");
        expect(screen.getAllByRole("menuitem", { name: "tray.pauseForMinutes" })).toHaveLength(3);
        fireEvent.click(screen.getAllByRole("menuitem", { name })[index]);
        await waitFor(() => expect(timed).toHaveAttribute("aria-expanded", "false"));
        expect(tauri.invoke.mock.calls).toContainEqual([command, args]);
        expect(tauri.invoke).not.toHaveBeenCalledWith("hide_tray_menu");
    });

    it("does not choose an option with the second click of a double-click", async () => {
        const now = vi.spyOn(performance, "now").mockReturnValue(1_000);
        await renderTray({ paused: false, remainingMinutes: null });
        fireEvent.click(screen.getByRole("menuitem", { name: "tray.timedPause" }), { detail: 1 });
        const option = screen.getByRole("menuitem", { name: "tray.pauseForHour" });
        now.mockReturnValue(1_200);
        fireEvent.click(option, { detail: 2 });
        expect(tauri.invoke).not.toHaveBeenCalledWith("pause_clipboard_history_for", expect.anything());
        now.mockReturnValue(1_600);
        fireEvent.click(option, { detail: 1 });
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("pause_clipboard_history_for", { minutes: 60 }));
    });

    it("counts a timed pause down and resumes with one click", async () => {
        const change = await renderTray({ paused: true, remainingMinutes: 15 });
        const status = screen.getByRole("menuitem", { name: /tray\.resumeHistory/ });
        expect(status).toHaveTextContent("tray.historyPausedRemaining:15");
        change({ paused: true, remainingMinutes: 14 });
        expect(status).toHaveTextContent("tray.historyPausedRemaining:14");
        fireEvent.click(status);
        // The click asks for what the menu showed, not for a toggle.
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("set_clipboard_history_paused", { paused: false }));
        change({ paused: false, remainingMinutes: null });
        expect(status).toHaveTextContent("tray.pauseHistory");
        expect(status).toHaveTextContent("tray.historyRecordingShort");
        change({ paused: true, remainingMinutes: null });
        expect(status).toHaveTextContent("tray.historyPausedShort");
        expect(status).not.toHaveTextContent("tray.historyPausedRemaining");
    });

    it("closes the options and restores the height when the tray menu is dismissed", async () => {
        const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function () {
            const height = 220 + 32 * this.querySelectorAll("[class*='tray-timed-option']").length;
            return { x: 0, y: 0, width: 216, height, top: 0, right: 216, bottom: height, left: 0, toJSON: () => ({}) };
        });
        let observed!: ResizeObserverCallback;
        vi.stubGlobal("ResizeObserver", class {
            constructor(callback: ResizeObserverCallback) { observed = callback; }
            observe = vi.fn();
            disconnect = vi.fn();
        });
        try {
            await renderTray({ paused: false, remainingMinutes: null });
            fireEvent.click(screen.getByRole("menuitem", { name: "tray.timedPause" }));
            act(() => observed([], {} as ResizeObserver));
            await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("resize_tray_menu", { width: 276, height: 380 }));
            tauri.invoke.mockClear();
            // A hidden window gets no animation frames.
            vi.stubGlobal("requestAnimationFrame", vi.fn(() => 0));
            act(() => { window.dispatchEvent(new Event("blur")); });
            expect(tauri.invoke.mock.calls).toEqual([["hide_tray_menu"], ["resize_tray_menu", { width: 276, height: 220 }]]);
        } finally {
            cleanup();
            bounds.mockRestore();
            vi.unstubAllGlobals();
        }
    });

    it("opens an available store update from the tray", async () => {
        update.state = { status: "available", source: "macAppStore" };
        render(<TrayMenu />);
        await userEvent.click(screen.getByRole("menuitem", { name: "tray.updateOpenAppStore" }));
        await waitFor(() => expect(update.openAppStore).toHaveBeenCalledOnce());
        expect(tauri.invoke).toHaveBeenCalledWith("hide_tray_menu");
    });

    it("waits for the first tray resize before acknowledging native readiness", async () => {
        const previous = Object.getOwnPropertyDescriptor(window, "__TAURI_INTERNALS__");
        Object.defineProperty(window, "__TAURI_INTERNALS__", { configurable: true, value: {} });
        let finishResize!: () => void;
        const resized = new Promise<void>(resolve => { finishResize = resolve; });
        const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect")
            .mockReturnValue({ x: 0, y: 0, width: 216, height: 184, top: 0, right: 216, bottom: 184, left: 0, toJSON: () => ({}) });
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "resize_tray_menu") return resized;
            if (command === "get_clipboard_history_pause") return { paused: false, remainingMinutes: null };
            return undefined;
        });
        try {
            render(<TrayMenu />);
            await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("resize_tray_menu", { width: 276, height: 184 }));
            expect(tauri.invoke).not.toHaveBeenCalledWith("auxiliary_window_ready");
            await act(async () => { finishResize(); await resized; });
            await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("auxiliary_window_ready"));
        } finally {
            finishResize();
            cleanup();
            bounds.mockRestore();
            if (previous) Object.defineProperty(window, "__TAURI_INTERNALS__", previous);
            else delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
        }
    });

    it("remeasures the complete tray after layout changes without a state toggle", async () => {
        let contentHeight = 184;
        let observerCallback: ResizeObserverCallback | undefined;
        const disconnect = vi.fn();
        vi.stubGlobal("ResizeObserver", class {
            constructor(callback: ResizeObserverCallback) { observerCallback = callback; }
            observe = vi.fn();
            disconnect = disconnect;
        });
        const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect")
            .mockImplementation(() => ({ x: 0, y: 0, width: 216, height: contentHeight, top: 0, right: 216, bottom: contentHeight, left: 0, toJSON: () => ({}) }));
        try {
            const view = render(<TrayMenu />);
            await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("resize_tray_menu", { width: 276, height: 184 }));
            expect(observerCallback).toBeTypeOf("function");
            tauri.invoke.mockClear();
            contentHeight = 260;
            act(() => observerCallback!([], {} as ResizeObserver));
            await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("resize_tray_menu", { width: 276, height: 260 }));
            view.unmount();
            expect(disconnect).toHaveBeenCalled();
        } finally {
            bounds.mockRestore();
            vi.unstubAllGlobals();
        }
    });

    it("measures overflowing menu content even when the viewport caps the frame height", async () => {
        let observeChange: ResizeObserverCallback | undefined;
        vi.stubGlobal("ResizeObserver", class {
            constructor(callback: ResizeObserverCallback) { observeChange = callback; }
            observe = vi.fn();
            disconnect = vi.fn();
        });
        const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect")
            .mockReturnValue({ x: 0, y: 0, width: 216, height: 184, top: 0, right: 216, bottom: 184, left: 0, toJSON: () => ({}) });
        try {
            render(<TrayMenu />);
            await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("resize_tray_menu", { width: 276, height: 184 }));
            const frame = document.querySelector("[class*='tray-menu-frame']")!;
            Object.defineProperty(frame, "scrollHeight", { configurable: true, value: 260 });
            tauri.invoke.mockClear();
            act(() => observeChange!([], {} as ResizeObserver));
            await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("resize_tray_menu", { width: 276, height: 260 }));
        } finally {
            cleanup();
            bounds.mockRestore();
            vi.unstubAllGlobals();
        }
    });
});
