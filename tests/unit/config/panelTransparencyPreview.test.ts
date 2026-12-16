import { describe, expect, it, vi } from "vitest";
import {
    clampWinuiPanelTransparency,
    createPanelTransparencyPreview,
    isWinuiPanelTransparencyState,
    normalizeWinuiPanelTransparency,
    snapWinuiPanelTransparency,
    type WinuiPanelTransparencyState,
} from "../../../src/config/panelTransparencyPreview";
import type { SettingsBridge } from "../../../src/config/SettingsBridge";

function deferred<T>() {
    let resolve!: (value: T) => void;
    const promise = new Promise<T>(done => {
        resolve = done;
    });
    return { promise, resolve };
}

const state = (value: number): WinuiPanelTransparencyState => ({
    value,
    supported: true,
    enabled: true,
    disabledReason: null,
});

describe("panel transparency helpers and preview ownership", () => {
    it("clamps, snaps, and validates transparency values and states", () => {
        expect(clampWinuiPanelTransparency(-10)).toBe(0);
        expect(clampWinuiPanelTransparency(43.6)).toBe(44);
        expect(clampWinuiPanelTransparency(150)).toBe(100);
        expect(clampWinuiPanelTransparency(Number.NaN)).toBe(50);

        expect(snapWinuiPanelTransparency(12)).toBe(10);
        expect(snapWinuiPanelTransparency(13)).toBe(15);
        expect(snapWinuiPanelTransparency(108)).toBe(100);

        expect(normalizeWinuiPanelTransparency(undefined)).toBeNull();
        expect(normalizeWinuiPanelTransparency("50")).toBeNull();
        expect(normalizeWinuiPanelTransparency(120)).toBe(100);

        expect(isWinuiPanelTransparencyState(state(50))).toBe(true);
        expect(isWinuiPanelTransparencyState({
            value: 50,
            supported: true,
            enabled: false,
            disabledReason: "high_contrast",
        })).toBe(true);
        expect(isWinuiPanelTransparencyState({
            value: 101,
            supported: true,
            enabled: true,
            disabledReason: null,
        })).toBe(false);
        expect(isWinuiPanelTransparencyState({
            value: 50,
            supported: true,
            enabled: false,
            disabledReason: "invalid_reason",
        })).toBe(false);
    });

    it("closes a slow begin and saves the last choice once without replaying late updates", async () => {
        const begin = deferred<number>();
        const invoke = vi.fn(async (command: string) => (
            command === "begin_winui_panel_transparency_preview" ? begin.promise : state(75)
        ));
        const preview = createPanelTransparencyPreview(
            { invoke: invoke as SettingsBridge["invoke"] },
            50,
            vi.fn(),
        );
        preview.update(65);
        preview.update(75);
        const finished = preview.finish(true);
        expect(preview.finish(true)).toBe(finished);
        preview.update(90);
        begin.resolve(7);
        expect(await finished).toEqual(state(75));
        expect(invoke.mock.calls.map(([command]) => command)).toEqual([
            "begin_winui_panel_transparency_preview",
            "finish_winui_panel_transparency_preview",
        ]);
        expect(invoke).toHaveBeenLastCalledWith("finish_winui_panel_transparency_preview", {
            sessionId: 7,
            transparency: 75,
        });
    });

    it("waits for an in-flight update before cancelling and never commits that draft", async () => {
        const entered = deferred<void>();
        const updated = deferred<void>();
        const invoke = vi.fn(async (command: string) => {
            if (command === "begin_winui_panel_transparency_preview") return 11;
            if (command === "update_winui_panel_transparency_preview") {
                entered.resolve();
                await updated.promise;
                return undefined;
            }
            return state(50);
        });
        const preview = createPanelTransparencyPreview(
            { invoke: invoke as SettingsBridge["invoke"] },
            50,
            vi.fn(),
        );
        preview.update(25);
        await entered.promise;
        const finished = preview.finish(false);
        preview.update(80);
        updated.resolve();
        expect(await finished).toEqual(state(50));
        expect(invoke).toHaveBeenLastCalledWith("finish_winui_panel_transparency_preview", {
            sessionId: 11,
            transparency: null,
        });
        expect(
            invoke.mock.calls.filter(([command]) => command === "update_winui_panel_transparency_preview"),
        ).toHaveLength(1);
    });

    it("turns failed updates into cancellation instead of saving an unpreviewed value", async () => {
        const failed = deferred<void>();
        const invoke = vi.fn(async (command: string) => {
            if (command === "begin_winui_panel_transparency_preview") return 19;
            if (command === "update_winui_panel_transparency_preview") {
                throw new Error("native transparency preview failed");
            }
            return state(50);
        });
        const preview = createPanelTransparencyPreview(
            { invoke: invoke as SettingsBridge["invoke"] },
            50,
            () => failed.resolve(),
        );
        preview.update(85);
        await failed.promise;
        expect(await preview.finish(true)).toEqual(state(50));
        expect(invoke).toHaveBeenLastCalledWith("finish_winui_panel_transparency_preview", {
            sessionId: 19,
            transparency: null,
        });
    });
});
