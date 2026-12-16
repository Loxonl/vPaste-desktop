import { matchesKeyboardShortcut } from "../../../src/clipboard/clipboardInteractions";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import ShortcutSettings from "../../../src/config/sections/ShortcutSettings";
import type { SettingsBridge } from "../../../src/config/SettingsBridge";
import { DEFAULT_CONFIG } from "../../../src/config/settingsTypes";
import AppThemeProvider from "../../../src/ui/AppThemeProvider";

afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
});

describe("Shortcut settings recorder", () => {
    it.each([["Win32", "Ctrl + Tab"], ["MacIntel", "⌃Tab"]])("shows one fixed category shortcut without a Shift hint on %s", (platform, key) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const bridge = {
            invoke: vi.fn(), listen: vi.fn(), open: vi.fn(), save: vi.fn(), convertFileSrc: vi.fn(),
        } as unknown as SettingsBridge;
        render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={vi.fn()} t={key => key} /></AppThemeProvider>);
        expect(screen.getByText(platform === "MacIntel" ? "⌘F" : "Ctrl + F")).toBeVisible();
        const label = screen.getByText("settings.shortcuts.switchCategory");
        const row = label.parentElement!.parentElement!;
        expect(row).toHaveTextContent(key);
        expect(row).not.toHaveTextContent("Shift");
        expect(row.querySelector("button, input, [title]")).toBeNull();
        expect(row.previousElementSibling).toHaveTextContent("settings.tabQuickSelectSupport");
    });

    it.each([["Win32", "Delete"], ["MacIntel", "⌫"]])("displays a fixed delete shortcut on %s", (platform, key) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const bridge = {
            invoke: vi.fn(), listen: vi.fn(), open: vi.fn(), save: vi.fn(), convertFileSrc: vi.fn(),
        } as unknown as SettingsBridge;
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} /></AppThemeProvider>);
        const row = screen.getByText("settings.shortcuts.deleteRecord").parentElement!.parentElement!;
        expect(row).toHaveTextContent(key);
        expect(row.querySelector("button, input")).toBeNull();
        const editRow = screen.getByText("menu.editText").parentElement!.parentElement!;
        expect(editRow).toHaveTextContent("F2");
        expect(editRow.querySelector("button, input")).toBeNull();
        expect(onSave).not.toHaveBeenCalled();
    });

    it.each([["Win32", "Delete"], ["MacIntel", "Backspace"], ["Win32", "F2"], ["MacIntel", "F2"]])("reserves panel keys from paste-as-text on %s (%s)", async (platform, key) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const bridge = {
            invoke: vi.fn(), listen: vi.fn(), open: vi.fn(), save: vi.fn(), convertFileSrc: vi.fn(),
        } as unknown as SettingsBridge;
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} /></AppThemeProvider>);
        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.pasteText/ }));
        fireEvent.keyDown(screen.getByRole("button", { name: /settings\.shortcuts\.pasteText.*settings\.shortcut\.recording/ }), { key });
        expect(await screen.findByRole("alert")).toHaveTextContent("settings.shortcut.panelConflict");
        expect(onSave).not.toHaveBeenCalled();
    });

    it.each(["check", "end", "exception"])("reports %s failures without committing a rejected shortcut", async phase => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const invoke = vi.fn(async (name: string) => {
            if (phase === "exception" && name.startsWith("end")) throw new Error("restore failed");
            return { registered: !name.startsWith(phase), conflict: name.startsWith(phase) };
        });
        const bridge = { invoke } as unknown as SettingsBridge;
        const onSave = vi.fn();
        render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} /></AppThemeProvider>);
        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.main/ }));
        const recorder = await screen.findByRole("button", { name: /main.*recording/ });
        fireEvent.keyDown(recorder, phase === "check" ? { key: "q", altKey: true, code: "KeyQ" } : { key: "Escape" });
        expect(await screen.findByRole("alert")).toHaveTextContent(phase === "check" ? "settings.shortcut.occupiedConflict" : "settings.shortcut.restoreFailed");
        expect(onSave).not.toHaveBeenCalled();
    });

    it("records Windows + V from the native interceptor and releases recording on completion", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        let recorded: ((event: { payload: string }) => void) | undefined;
        const unlisten = vi.fn();
        const invoke = vi.fn(async () => ({ registered: true, conflict: false }));
        const bridge: SettingsBridge = {
            invoke: invoke as SettingsBridge["invoke"],
            listen: vi.fn(async (_name, handler) => {
                recorded = handler;
                return unlisten;
            }) as SettingsBridge["listen"],
            open: vi.fn(), save: vi.fn(), convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(), hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} /></AppThemeProvider>);
        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.main.*Alt \+ V/ }));
        await screen.findByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ });
        expect(bridge.listen).toHaveBeenCalledWith("main-shortcut-recorded", expect.any(Function));
        fireEvent.keyDown(screen.getByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ }), {
            key: "Unidentified", code: "", keyCode: 0xE8, metaKey: true,
        });
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
        act(() => recorded?.({ payload: "Super+V" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
            shortcut_keys: { ...DEFAULT_CONFIG.shortcut_keys, main_window: "Super+V" },
        })));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("end_main_shortcut_recording"));
        expect(unlisten).toHaveBeenCalled();
    });

    it.each(["Win32", "MacIntel"])("applies the Win+V policy on %s", async platform => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const bridge: SettingsBridge = {
            invoke: vi.fn(async () => ({ registered: true, conflict: false })) as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as SettingsBridge["listen"],
            open: vi.fn(), save: vi.fn(), convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(), hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} /></AppThemeProvider>);
        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.main/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ });
        fireEvent.keyDown(recorder, { key: "v", code: "KeyV", metaKey: true });
        if (platform === "Win32") {
            await waitFor(() => expect(onSave).toHaveBeenCalledWith(expect.objectContaining({
                shortcut_keys: { ...DEFAULT_CONFIG.shortcut_keys, main_window: "Super+V" },
            })));
        } else {
            expect(await screen.findByRole("alert")).toHaveTextContent("settings.shortcut.unsupportedSystem");
            expect(onSave).not.toHaveBeenCalled();
        }
    });

    it.each(["escape", "blur", "window-blur", "unmount"])("releases native recording on %s and ignores late events", async action => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        let recorded: ((event: { payload: string }) => void) | undefined;
        const unlisten = vi.fn();
        const invoke = vi.fn(async () => ({ registered: true, conflict: false }));
        const bridge: SettingsBridge = {
            invoke: invoke as SettingsBridge["invoke"],
            listen: vi.fn(async (_name, handler) => { recorded = handler; return unlisten; }) as SettingsBridge["listen"],
            open: vi.fn(), save: vi.fn(), convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(), hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        const view = render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} /></AppThemeProvider>);
        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.main/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ });
        if (action === "escape") fireEvent.keyDown(recorder, { key: "Escape" });
        if (action === "blur") fireEvent.blur(recorder);
        if (action === "window-blur") fireEvent.blur(window);
        if (action === "unmount") view.unmount();
        expect(unlisten).toHaveBeenCalledOnce();
        expect(invoke).toHaveBeenCalledWith("end_main_shortcut_recording");
        act(() => recorded?.({ payload: "Super+V" }));
        expect(onSave).not.toHaveBeenCalled();
    });

    it("keeps Win+V unavailable for the paste queue", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        const bridge: SettingsBridge = {
            invoke: vi.fn(async () => null) as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as SettingsBridge["listen"],
            open: vi.fn(), save: vi.fn(), convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(), hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider><ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} /></AppThemeProvider>);
        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.pasteQueue/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.pasteQueue.*settings\.shortcut\.recording/ });
        fireEvent.keyDown(recorder, { key: "v", metaKey: true });
        expect(await screen.findByRole("alert")).toHaveTextContent("settings.shortcut.unsupportedSystem");
        expect(onSave).not.toHaveBeenCalled();
    });

    it("still records and saves keyboard input through MUI ButtonBase", async () => {
        const invoke = vi.fn(async (command: string) => {
            if (command === "check_main_shortcut_registration") return { conflict: false };
            return null;
        });
        const bridge: SettingsBridge = {
            invoke: invoke as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
            open: vi.fn(),
            save: vi.fn(),
            convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(),
            hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(
            <AppThemeProvider>
                <ShortcutSettings
                    bridge={bridge}
                    config={DEFAULT_CONFIG}
                    onSave={onSave}
                    t={key => key}
                />
            </AppThemeProvider>,
        );
        const user = userEvent.setup();

        await user.click(screen.getByRole("button", { name: /settings\.shortcuts\.main.*Alt \+ V/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ });
        await user.type(recorder, "{Control>}k{/Control}");

        await waitFor(() => expect(onSave).toHaveBeenCalledWith({
            ...DEFAULT_CONFIG,
            shortcut_keys: {
                ...DEFAULT_CONFIG.shortcut_keys,
                main_window: "Control+K",
            },
        }));
    });

    it("associates validation errors with the shortcut recorder", async () => {
        const bridge: SettingsBridge = {
            invoke: vi.fn(async () => null) as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
            open: vi.fn(),
            save: vi.fn(),
            convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(),
            hideWindow: vi.fn(),
        };
        render(
            <AppThemeProvider>
                <ShortcutSettings
                    bridge={bridge}
                    config={DEFAULT_CONFIG}
                    onSave={vi.fn(async () => null)}
                    t={key => key}
                />
            </AppThemeProvider>,
        );

        const user = userEvent.setup();
        await user.click(screen.getByRole("button", { name: /settings\.shortcuts\.main.*Alt \+ V/ }));
        await user.keyboard("k");

        const alert = await screen.findByRole("alert");
        const recorder = screen.getByRole("button", { name: /settings\.shortcuts\.main.*Alt \+ V/ });
        expect(alert).toHaveTextContent("settings.shortcut.requiresModifier");
        expect(recorder).toHaveAttribute("aria-describedby", alert.id);
    });

    it.each([
        ["Process key", { key: "Process", code: "KeyK", ctrlKey: true }],
        ["composing Process key", { key: "Process", code: "KeyK", ctrlKey: true, isComposing: true }],
        ["active IME composition", { key: "k", code: "KeyK", ctrlKey: true, isComposing: true }],
        ["IME key code 229", { key: "k", code: "KeyK", ctrlKey: true, keyCode: 229 }],
        ["Unidentified key", { key: "Unidentified", code: "KeyK", ctrlKey: true }],
    ])("keeps %s out of shortcut registration and saving", async (_label, eventInit) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        const invoke = vi.fn(async () => ({ registered: true, conflict: false }));
        const bridge: SettingsBridge = {
            invoke: invoke as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
            open: vi.fn(),
            save: vi.fn(),
            convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(),
            hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(
            <AppThemeProvider>
                <ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} />
            </AppThemeProvider>,
        );

        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.main/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ });
        fireEvent.keyDown(recorder, eventInit);

        expect(invoke).not.toHaveBeenCalledWith("check_main_shortcut_registration", expect.anything());
        await act(async () => {});
        expect(onSave).not.toHaveBeenCalled();
    });

    it.each([
        ["Win32", { key: "ù", code: "Quote" }],
        ["Win32", { key: "@", code: "KeyQ", modifierAltGraph: true }],
        ["Win32", { key: "1", code: "Digit1", modifierAltGraph: true }],
        ["MacIntel", { key: "Enter", code: "Enter", shiftKey: true, keyCode: 229 }],
    ] as const)("keeps layout and IME input out of the paste recorder on %s (%o)", async (platform, eventInit) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider>
            <ShortcutSettings bridge={{} as SettingsBridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} />
        </AppThemeProvider>);

        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.pasteText/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.pasteText.*settings\.shortcut\.recording/ });
        fireEvent.keyDown(recorder, eventInit);
        await act(async () => {});
        expect(onSave).not.toHaveBeenCalled();
    });

    it.each([
        [{ key: "y", code: "KeyZ", metaKey: true }, "Command+Z", "Command + Z"],
        [{ key: "!", code: "Digit1", ctrlKey: true, shiftKey: true }, "Control+Shift+1", "Ctrl + Shift + 1"],
        [{ key: "+", code: "Equal", ctrlKey: true, shiftKey: true }, "Control+Shift+=", "Ctrl + Shift + ="],
        [{ key: "√", code: "KeyV", altKey: true }, "Alt+V", "Option + V"],
        [{ key: "Dead", code: "KeyE", altKey: true, keyCode: 229 }, "Alt+E", "Option + E"],
    ] as const)("matches the same event used to record %s as %s", async (eventInit, expected, label) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const onSave = vi.fn(async (_config: typeof DEFAULT_CONFIG) => null);
        const view = (config = DEFAULT_CONFIG) => <AppThemeProvider>
            <ShortcutSettings bridge={{} as SettingsBridge} config={config} onSave={onSave} t={key => key} />
        </AppThemeProvider>;
        const { rerender } = render(view());

        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.pasteText/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.pasteText.*settings\.shortcut\.recording/ });
        const event = new KeyboardEvent("keydown", { ...eventInit, bubbles: true });
        if ("keyCode" in eventInit) Object.defineProperty(event, "keyCode", { value: eventInit.keyCode });
        fireEvent(recorder, event);
        await waitFor(() => expect(onSave).toHaveBeenCalledOnce());
        const saved = onSave.mock.calls[0][0];
        expect(saved.shortcut_keys.paste_into_plain_text).toBe(expected);
        rerender(view(saved));
        expect(await screen.findByRole("button", { name: `settings.shortcuts.pasteText: ${label}` })).toBeInTheDocument();
        expect(matchesKeyboardShortcut(event, saved.shortcut_keys.paste_into_plain_text)).toBe(true);
    });

    it("records Option + V on macOS via physical key code instead of the composed √ character", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const invoke = vi.fn(async (command: string) => {
            if (command === "check_main_shortcut_registration") return { registered: true, conflict: false };
            return null;
        });
        const bridge: SettingsBridge = {
            invoke: invoke as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
            open: vi.fn(),
            save: vi.fn(),
            convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(),
            hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(
            <AppThemeProvider>
                <ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} />
            </AppThemeProvider>,
        );

        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.main.*Option \+ V/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ });
        fireEvent.keyDown(recorder, { key: "√", code: "KeyV", altKey: true });

        await waitFor(() => expect(invoke).toHaveBeenCalledWith("check_main_shortcut_registration", { shortcut: "Alt+V" }));
        await waitFor(() => expect(onSave).toHaveBeenCalledWith({
            ...DEFAULT_CONFIG,
            shortcut_keys: {
                ...DEFAULT_CONFIG.shortcut_keys,
                main_window: "Alt+V",
            },
        }));
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });

    it.each([
        ["Option + Shift + V", { key: "◊", code: "KeyV", altKey: true, shiftKey: true }, "Alt+Shift+V"],
        ["Option + E dead key", { key: "Dead", code: "KeyE", altKey: true }, "Alt+E"],
        ["Ctrl + Shift + 1", { key: "!", code: "Digit1", ctrlKey: true, shiftKey: true }, "Control+Shift+1"],
        ["Ctrl + Shift + =", { key: "+", code: "Equal", ctrlKey: true, shiftKey: true }, "Control+Shift+="],
    ])("resolves physical key codes for %s on macOS", async (_label, eventInit, expected) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const invoke = vi.fn(async () => ({ registered: true, conflict: false }));
        const bridge: SettingsBridge = {
            invoke: invoke as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
            open: vi.fn(),
            save: vi.fn(),
            convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(),
            hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(
            <AppThemeProvider>
                <ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} />
            </AppThemeProvider>,
        );

        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.pasteQueue/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.pasteQueue.*settings\.shortcut\.recording/ });
        fireEvent.keyDown(recorder, eventInit);

        await waitFor(() => expect(onSave).toHaveBeenCalledWith({
            ...DEFAULT_CONFIG,
            shortcut_keys: {
                ...DEFAULT_CONFIG.shortcut_keys,
                paste_queue_toggle: expected,
            },
        }));
    });

    it.each([
        ["Option + Space", { key: "\u00A0", code: "Space", altKey: true }, "settings.shortcut.unsupportedSystem"],
        ["Option + 1", { key: "¡", code: "Digit1", altKey: true }, "settings.shortcut.quickInputConflict"],
        ["Option + 5 (German layout)", { key: "[", code: "Digit5", altKey: true }, "settings.shortcut.quickInputConflict"],
        ["unresolvable Dead key", { key: "Dead", code: "", altKey: true }, "settings.shortcut.invalid"],
    ])("still enforces shortcut policies for %s on macOS", async (_label, eventInit, expectedAlert) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const bridge: SettingsBridge = {
            invoke: vi.fn(async () => null) as SettingsBridge["invoke"],
            listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
            open: vi.fn(),
            save: vi.fn(),
            convertFileSrc: vi.fn(path => path),
            startWindowDragging: vi.fn(),
            hideWindow: vi.fn(),
        };
        const onSave = vi.fn(async () => null);
        render(
            <AppThemeProvider>
                <ShortcutSettings bridge={bridge} config={DEFAULT_CONFIG} onSave={onSave} t={key => key} />
            </AppThemeProvider>,
        );

        await userEvent.setup().click(screen.getByRole("button", { name: /settings\.shortcuts\.main/ }));
        const recorder = await screen.findByRole("button", { name: /settings\.shortcuts\.main.*settings\.shortcut\.recording/ });
        fireEvent.keyDown(recorder, eventInit);

        expect(await screen.findByRole("alert")).toHaveTextContent(expectedAlert);
        expect(onSave).not.toHaveBeenCalled();
    });
});
