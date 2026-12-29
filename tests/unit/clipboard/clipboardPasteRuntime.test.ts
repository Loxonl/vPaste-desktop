import { beforeEach, describe, expect, it, vi } from "vitest";
import {
    createClipboardPasteRuntime,
    PASTE_CLIPBOARD_CHANGED_ERROR_CODE,
} from "../../../src/clipboard/clipboardPasteRuntime";
import { Item, ItemType } from "../../../src/clipboard/Item";

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));
const logger = vi.hoisted(() => ({ error: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/plugin-log", () => ({ error: logger.error }));

function item(
    type: ItemType = ItemType.Text,
    content = "content",
    textContent = "plain content",
) {
    return new Item(
        1,
        "item-hash",
        type,
        content,
        0,
        undefined,
        "",
        textContent,
    );
}

function options(items: Item[]) {
    return {
        pasteInFlight: { current: false },
        closeContextMenu: vi.fn(),
        getItems: vi.fn(() => items),
        hideWindow: vi.fn(async () => undefined),
        refreshHistory: vi.fn(async () => undefined),
        selectItem: vi.fn(),
        showToast: vi.fn(),
        t: vi.fn((key: string) => key),
    };
}

describe("clipboard paste runtime", () => {
    it.each(["ordinary", "quick", "plain", "history"])("forwards the macOS write receipt for %s paste", async entry => {
        const target = item();
        const receipt = { changeCount: 42, targetPid: 123 };
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") return { granted: true };
            if (command === "history_item_action_info") return { itemType: "Text", missingPaths: [] };
            if (command.startsWith("copy")) return receipt;
        });
        const runtime = createClipboardPasteRuntime({ ...options([target]), nativeHistory: () => entry === "history" });
        if (entry === "plain") await runtime.pastePlainTextItem(target);
        else await runtime.pasteItem(target.getHash(), false, entry === "quick");
        expect(tauri.invoke).toHaveBeenCalledWith("paste", expect.objectContaining({ receipt }));
    });

    it("pastes an evicted selection by hash without requesting its body from the main window", async () => {
        const callbacks = { ...options([]), nativeHistory: () => true };
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") return { granted: true };
            if (command === "history_item_action_info") return { itemType: "Text", missingPaths: [] };
            return undefined;
        });
        await createClipboardPasteRuntime(callbacks).pasteItem("evicted-hash", true);
        expect(callbacks.getItems).not.toHaveBeenCalled();
        expect(tauri.invoke).toHaveBeenCalledWith("copy_history_record", { hash: "evicted-hash", plainText: true, autoPaste: true });
        expect(tauri.invoke).toHaveBeenCalledWith("paste", { hash: "evicted-hash", restoreAlt: false, triggerKey: "" });
        expect(tauri.invoke).not.toHaveBeenCalledWith("copy", expect.anything());
    });

    it.each(["copy failed", "permission failed", "success"])("gates Windows paste on %s", async outcome => {
        const target = item();
        const receipt = {
            sequence: 9,
            owner: 0x1234,
            marker: Array.from({ length: 16 }, (_, idx) => idx + 1),
            target: { window: 10, process: 20 },
        };
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") {
                if (outcome === "permission failed") throw new Error("denied");
                return { granted: true };
            }
            if (command === "history_item_action_info") return { itemType: "Text", missingPaths: [] };
            if (command === "copy_history_record") {
                if (outcome === "copy failed") throw new Error("attachment unavailable");
                return receipt;
            }
        });
        const runtime = createClipboardPasteRuntime({ ...options([target]), nativeHistory: () => true });
        await runtime.pasteItem(target.getHash());
        if (outcome === "success") {
            expect(tauri.invoke).toHaveBeenCalledWith("paste", expect.objectContaining({ receipt }));
        } else {
            expect(tauri.invoke).not.toHaveBeenCalledWith("paste", expect.anything());
        }
    });

    beforeEach(() => {
        tauri.invoke.mockReset();
        logger.error.mockReset();
    });

    const entries = ["ordinary", "quick", "plain"] as const;
    const startPaste = (
        runtime: ReturnType<typeof createClipboardPasteRuntime>,
        target: Item,
        entry: typeof entries[number],
    ) => entry === "plain"
        ? runtime.pastePlainTextItem(target)
        : runtime.pasteItem(target.getHash(), false, entry === "quick", entry === "quick" ? "1" : "");

    it.each(entries.flatMap(first => entries.map(second => [first, second] as const)))(
        "blocks overlapping %s / %s operations across renders and permits the next paste",
        async (firstEntry, secondEntry) => {
            const target = item();
            const callbacks = options([target]);
            let release!: () => void;
            const permission = new Promise<void>(resolve => { release = resolve; });
            tauri.invoke.mockImplementation(async (command: string) => {
                if (command === "check_paste_accessibility_permission") {
                    await permission;
                    return { granted: true };
                }
                return false;
            });
            const first = startPaste(createClipboardPasteRuntime(callbacks), target, firstEntry);
            const second = startPaste(createClipboardPasteRuntime(callbacks), target, secondEntry);
            release();
            await Promise.all([first, second]);
            expect(tauri.invoke.mock.calls.filter(([command]) => command === "check_paste_accessibility_permission")).toHaveLength(1);
            expect(tauri.invoke.mock.calls.filter(([command]) => command === "copy" || command === "copy_history_item")).toHaveLength(1);
            expect(tauri.invoke.mock.calls.filter(([command]) => command === "paste")).toHaveLength(1);
            await startPaste(createClipboardPasteRuntime(callbacks), target, secondEntry);
            expect(tauri.invoke.mock.calls.filter(([command]) => command === "paste")).toHaveLength(2);
        },
    );

    it("coalesces quick presses across runtime recreation and unlocks after completion", async () => {
        const target = item();
        const callbacks = options([target]);
        let release!: (pressed: boolean) => void;
        const held = new Promise<boolean>(resolve => { release = resolve; });
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") return { granted: true };
            if (command === "is_quick_input_modifier_pressed") return held;
        });
        const first = createClipboardPasteRuntime(callbacks).pasteItem(target.getHash(), false, true, "1");
        const second = createClipboardPasteRuntime(callbacks).pasteItem(target.getHash(), false, true, "1");
        release(false);
        await Promise.all([first, second]);
        expect(tauri.invoke.mock.calls.filter(([command]) => command === "paste")).toHaveLength(1);
        expect(callbacks.hideWindow).toHaveBeenCalledTimes(1);
        await createClipboardPasteRuntime(callbacks).pasteItem(target.getHash(), false, true, "1");
        expect(tauri.invoke.mock.calls.filter(([command]) => command === "paste")).toHaveLength(2);
    });

    it.each([ItemType.Text, ItemType.TextFile, ItemType.Image])(
        "orders quick input hide, modifier wait, copy and paste properly for %s",
        async type => {
            const target = item(type);
            const callbacks = options([target]);
            const calls: string[] = [];
            callbacks.hideWindow.mockImplementation(async () => { calls.push("hide"); });
            tauri.invoke.mockImplementation(async (command: string) => {
                if (command === "check_paste_accessibility_permission") return { granted: true };
                calls.push(command);
                return false;
            });
            await createClipboardPasteRuntime(callbacks).pasteItem(target.getHash(), false, true, "1");
            if (type === ItemType.Image) {
                expect(calls).toEqual([
                    "copy", "hide", "is_quick_input_modifier_pressed", "paste",
                ]);
            } else {
                expect(calls).toEqual([
                    "hide", "is_quick_input_modifier_pressed",
                    type === ItemType.TextFile ? "copy_history_item" : "copy", "paste",
                ]);
            }
        },
    );

    it.each(entries)("keeps %s input locked during native paste and unlocks after failure", async entry => {
        const target = item();
        const callbacks = options([target]);
        let rejectPaste!: (reason: Error) => void;
        let pasteStarted!: () => void;
        const started = new Promise<void>(resolve => { pasteStarted = resolve; });
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") return { granted: true };
            if (command === "is_quick_input_modifier_pressed") return false;
            if (command === "paste") {
                pasteStarted();
                return new Promise<void>((_, reject) => { rejectPaste = reject; });
            }
        });
        const first = startPaste(createClipboardPasteRuntime(callbacks), target, entry);
        await started;
        await startPaste(createClipboardPasteRuntime(callbacks), target, entry);
        expect(tauri.invoke.mock.calls.filter(([command]) => command === "paste")).toHaveLength(1);
        rejectPaste(new Error("native paste failed"));
        await first;
        expect(callbacks.pasteInFlight.current).toBe(false);
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") return { granted: true };
            return false;
        });
        await startPaste(createClipboardPasteRuntime(callbacks), target, entry);
        expect(tauri.invoke.mock.calls.filter(([command]) => command === "paste")).toHaveLength(2);
    });

    it("does not hide invalid quick input or leave it locked", async () => {
        const target = item(ItemType.File, "missing.txt");
        const callbacks = options([target]);
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") return { granted: true };
            if (command === "validate_file_item") return ["missing.txt"];
        });
        const runtime = createClipboardPasteRuntime(callbacks);
        await runtime.pasteItem(target.getHash(), false, true, "1");
        await runtime.pasteItem("unknown-hash", false, true, "1");
        expect(callbacks.hideWindow).not.toHaveBeenCalled();
        expect(callbacks.pasteInFlight.current).toBe(false);
        expect(callbacks.showToast).toHaveBeenCalledWith("clipboard.sourceMissingOne", "warning");
    });

    it("validates file sources and stops before copying missing files", async () => {
        const target = item(ItemType.File, "missing.txt");
        const callbacks = options([target]);
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") {
                return { granted: true, needs_settings: false };
            }
            if (command === "validate_file_item") return ["C:\\missing.txt"];
            return undefined;
        });
        const runtime = createClipboardPasteRuntime(callbacks);

        await runtime.pasteItem(target.getHash());

        expect(callbacks.showToast).toHaveBeenCalledWith(
            "clipboard.sourceMissingOne",
            "warning",
        );
        expect(tauri.invoke).not.toHaveBeenCalledWith(
            "copy",
            expect.anything(),
        );
        expect(callbacks.hideWindow).not.toHaveBeenCalled();
    });

    it("copies and pastes after hiding when accessibility is available", async () => {
        const target = item();
        const callbacks = options([target]);
        const calls: string[] = [];
        callbacks.hideWindow.mockImplementation(async () => {
            calls.push("hide");
        });
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") {
                return { granted: true, needs_settings: false };
            }
            calls.push(command);
            return undefined;
        });
        const runtime = createClipboardPasteRuntime(callbacks);

        await runtime.pasteItem(target.getHash());

        expect(calls).toEqual(["copy", "hide", "paste"]);
        expect(tauri.invoke).toHaveBeenCalledWith("paste", {
            hash: "item-hash",
            restoreAlt: false,
            triggerKey: "",
        });
        expect(callbacks.refreshHistory).toHaveBeenCalledOnce();
    });

    it("shows the copy-only fallback when native paste fails", async () => {
        const target = item();
        const callbacks = options([target]);
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") {
                return { granted: true, needs_settings: false };
            }
            if (command === "paste") {
                throw new Error("SendInput sent 0 of 4 paste events");
            }
            return undefined;
        });
        const runtime = createClipboardPasteRuntime(callbacks);

        await runtime.pasteItem(target.getHash());

        expect(tauri.invoke).toHaveBeenCalledWith(
            "show_paste_fallback_notice",
        );
        expect(callbacks.refreshHistory).not.toHaveBeenCalled();
        expect(callbacks.showToast).toHaveBeenCalledWith(
            "clipboard.actionFailed",
            "error",
        );
    });

    it.each(["ordinary", "history", "plain"] as const)(
        "clipboard_changed_paste_failure_does_not_show_manual_paste_fallback_notice (%s)",
        async entry => {
            const target = item();
            const callbacks = options([target]);
            const receipt = {
                sequence: 15,
                owner: 0x4321,
                marker: Array.from({ length: 16 }, () => 7),
                target: { window: 10, process: 20 },
            };
            const friendlyMessage = "Clipboard content changed; paste cancelled. Please try again.";
            tauri.invoke.mockImplementation(async (command: string) => {
                if (command === "check_paste_accessibility_permission") {
                    return { granted: true, needs_settings: false };
                }
                if (command === "history_item_action_info") {
                    return { itemType: "Text", missingPaths: [] };
                }
                if (command.startsWith("copy")) {
                    return receipt;
                }
                if (command === "paste") {
                    throw `${PASTE_CLIPBOARD_CHANGED_ERROR_CODE}${friendlyMessage}`;
                }
                return undefined;
            });
            const runtime = createClipboardPasteRuntime({
                ...callbacks,
                nativeHistory: () => entry === "history",
            });
            if (entry === "plain") {
                await runtime.pastePlainTextItem(target);
            } else {
                await runtime.pasteItem(target.getHash());
            }

            // 换板失效严禁弹出“请手动粘贴”误导提示，且展示给用户的报错不含内部码前缀。
            expect(tauri.invoke).not.toHaveBeenCalledWith("show_paste_fallback_notice");
            expect(callbacks.t).toHaveBeenCalledWith("clipboard.actionFailed", {
                error: friendlyMessage,
            });
            expect(callbacks.showToast).toHaveBeenCalledWith(
                "clipboard.actionFailed",
                "error",
            );
        },
    );

    it("uses the copy-only fallback when accessibility is unavailable", async () => {
        const target = item();
        const callbacks = options([target]);
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") {
                return { granted: false, needs_settings: true };
            }
            return undefined;
        });
        const runtime = createClipboardPasteRuntime(callbacks);

        await runtime.pasteItem(target.getHash());

        expect(tauri.invoke).toHaveBeenCalledWith("copy", {
            item: "content",
            itemType: "Text",
            hash: "item-hash",
        });
        expect(tauri.invoke).toHaveBeenCalledWith("show_paste_fallback_notice");
        expect(tauri.invoke).toHaveBeenCalledWith("restore_foreground_app");
        expect(tauri.invoke).not.toHaveBeenCalledWith("paste", expect.anything());
        expect(callbacks.hideWindow).toHaveBeenCalledOnce();
    });

    it("pastes a large text item entirely in the backend without transferring its body", async () => {
        const target = item(ItemType.TextFile, "file.txt", "");
        const callbacks = options([target]);
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") {
                return { granted: true, needs_settings: false };
            }
            return undefined;
        });
        const runtime = createClipboardPasteRuntime(callbacks);

        await runtime.pasteItem(target.getHash());

        expect(tauri.invoke).toHaveBeenCalledWith("copy_history_item", {
            hash: "item-hash",
            plainText: false,
        });
        expect(tauri.invoke).not.toHaveBeenCalledWith("plain_text_content", expect.anything());
        expect(tauri.invoke).not.toHaveBeenCalledWith("copy", expect.anything());
        expect(tauri.invoke).toHaveBeenCalledWith("paste", {
            hash: "item-hash",
            restoreAlt: false,
            triggerKey: "",
        });
    });

    it("pastes the plain-text projection through the same backend-only path", async () => {
        const target = item(ItemType.TextFile, "file.txt", "");
        const callbacks = options([target]);
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "check_paste_accessibility_permission") {
                return { granted: true, needs_settings: false };
            }
            return undefined;
        });
        const runtime = createClipboardPasteRuntime(callbacks);

        await runtime.pastePlainTextItem(target);

        expect(callbacks.closeContextMenu).toHaveBeenCalledOnce();
        expect(tauri.invoke).toHaveBeenCalledWith("copy_history_item", {
            hash: "item-hash",
            plainText: true,
        });
        expect(tauri.invoke).not.toHaveBeenCalledWith("plain_text_content", expect.anything());
        expect(tauri.invoke).not.toHaveBeenCalledWith("copy", expect.anything());
        expect(tauri.invoke).toHaveBeenCalledWith("paste", {
            hash: "item-hash",
            triggerKey: "",
        });
    });

    it.each(["history", "ordinary"] as const)(
        "awaits image clipboard write with autoPaste before hiding the window (%s)",
        async mode => {
            const target = item(ItemType.Image, "C:\\cache\\anim.gif", "");
            const callbacks = {
                ...options([target]),
                nativeHistory: () => mode === "history",
            };
            const events: string[] = [];
            let resolveCopy!: (value: unknown) => void;
            const receipt = {
                sequence: 77,
                owner: 0x5555,
                marker: Array.from({ length: 16 }, () => 9),
                target: { window: 100, process: 200 },
            };
            callbacks.hideWindow.mockImplementation(async () => {
                events.push("hide");
            });
            tauri.invoke.mockImplementation(async (command: string) => {
                if (command === "check_paste_accessibility_permission") {
                    return { granted: true, needs_settings: false };
                }
                if (command === "history_item_action_info") {
                    return { itemType: "Image", missingPaths: [] };
                }
                if (command === "copy_history_record" || command === "copy") {
                    events.push(`start:${command}`);
                    return await new Promise(resolve => {
                        resolveCopy = resolve;
                    });
                }
                events.push(command);
                return undefined;
            });

            const runtime = createClipboardPasteRuntime(callbacks);
            const run = runtime.pasteItem(target.getHash());
            await vi.waitFor(() => {
                expect(events).toEqual([
                    mode === "history" ? "start:copy_history_record" : "start:copy",
                ]);
            });
            // 写板未返回回执前，严禁提前调用 hideWindow 制造目标窗口竞争。
            expect(callbacks.hideWindow).not.toHaveBeenCalled();

            resolveCopy(receipt);
            await run;

            expect(events).toEqual([
                mode === "history" ? "start:copy_history_record" : "start:copy",
                "hide",
                "paste",
            ]);
            if (mode === "history") {
                expect(tauri.invoke).toHaveBeenCalledWith("copy_history_record", {
                    hash: "item-hash",
                    plainText: false,
                    autoPaste: true,
                });
            } else {
                expect(tauri.invoke).toHaveBeenCalledWith("copy", {
                    item: "C:\\cache\\anim.gif",
                    itemType: "Image",
                    hash: "item-hash",
                    autoPaste: true,
                });
            }
            expect(tauri.invoke).toHaveBeenCalledWith(
                "paste",
                expect.objectContaining({ receipt }),
            );
        },
    );

    it.each(["history", "ordinary"] as const)(
        "awaits quick Alt+number image clipboard write with receipt before hiding and waiting modifier release (%s)",
        async mode => {
            const target = item(ItemType.Image, "C:\\cache\\quick-anim.gif", "");
            const callbacks = {
                ...options([target]),
                nativeHistory: () => mode === "history",
            };
            const events: string[] = [];
            let resolveCopy!: (value: unknown) => void;
            const receipt = {
                sequence: 91,
                owner: 0x6666,
                marker: Array.from({ length: 16 }, () => 5),
                target: { window: 300, process: 400 },
            };
            callbacks.hideWindow.mockImplementation(async () => {
                events.push("hide");
            });
            tauri.invoke.mockImplementation(async (command: string) => {
                if (command === "check_paste_accessibility_permission") {
                    return { granted: true, needs_settings: false };
                }
                if (command === "history_item_action_info") {
                    return { itemType: "Image", missingPaths: [] };
                }
                if (command === "copy_history_record" || command === "copy") {
                    events.push(`start:${command}`);
                    return await new Promise(resolve => {
                        resolveCopy = resolve;
                    });
                }
                if (command === "is_quick_input_modifier_pressed") {
                    events.push("wait_modifier");
                    return false;
                }
                events.push(command);
                return undefined;
            });

            const runtime = createClipboardPasteRuntime(callbacks);
            const run = runtime.pasteItem(target.getHash(), false, true, "1");
            await vi.waitFor(() => {
                expect(events).toEqual([
                    mode === "history" ? "start:copy_history_record" : "start:copy",
                ]);
            });
            // Alt+数字 快捷图像粘贴在写板回执返回前，绝不能先隐藏窗口或进入修饰键等待。
            expect(callbacks.hideWindow).not.toHaveBeenCalled();

            resolveCopy(receipt);
            await run;

            expect(events).toEqual([
                mode === "history" ? "start:copy_history_record" : "start:copy",
                "hide",
                "wait_modifier",
                "paste",
            ]);
            expect(tauri.invoke).toHaveBeenCalledWith(
                "paste",
                expect.objectContaining({
                    hash: "item-hash",
                    restoreAlt: true,
                    triggerKey: "1",
                    receipt,
                }),
            );
        },
    );
});
