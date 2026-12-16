import type { SettingsBridge } from "./SettingsBridge";

export const DEFAULT_WINUI_PANEL_TRANSPARENCY = 50;
export const WINUI_PANEL_TRANSPARENCY_STEP = 5;

export type WinuiPanelTransparencyDisabledReason =
    | "high_contrast"
    | "transparency_off"
    | "unsupported";

export interface WinuiPanelTransparencyState {
    value: number;
    supported: boolean;
    enabled: boolean;
    disabledReason: WinuiPanelTransparencyDisabledReason | null;
}

export function clampWinuiPanelTransparency(value: number): number {
    if (!Number.isFinite(value)) return DEFAULT_WINUI_PANEL_TRANSPARENCY;
    return Math.max(0, Math.min(100, Math.round(value)));
}

export function snapWinuiPanelTransparency(value: number): number {
    const clamped = clampWinuiPanelTransparency(value);
    return Math.max(0, Math.min(100, Math.round(clamped / WINUI_PANEL_TRANSPARENCY_STEP) * WINUI_PANEL_TRANSPARENCY_STEP));
}

export function normalizeWinuiPanelTransparency(value: unknown): number | null {
    if (typeof value !== "number" || !Number.isFinite(value)) return null;
    return clampWinuiPanelTransparency(value);
}

function isDisabledReason(value: unknown): value is WinuiPanelTransparencyDisabledReason {
    return value === "high_contrast" || value === "transparency_off" || value === "unsupported";
}

export function isWinuiPanelTransparencyState(value: unknown): value is WinuiPanelTransparencyState {
    if (!value || typeof value !== "object") return false;
    const state = value as Partial<WinuiPanelTransparencyState>;
    return typeof state.value === "number"
        && Number.isFinite(state.value)
        && state.value >= 0
        && state.value <= 100
        && typeof state.supported === "boolean"
        && typeof state.enabled === "boolean"
        && (state.disabledReason === null || isDisabledReason(state.disabledReason));
}

/** One gesture owns one native session. Finishing closes its pending updates. */
export function createPanelTransparencyPreview(
    bridge: Pick<SettingsBridge, "invoke">,
    initial: number,
    onError: (cause: unknown) => void,
) {
    let desired = clampWinuiPanelTransparency(initial);
    let applied = desired;
    let closed = false;
    let failed = false;
    let finishing: Promise<WinuiPanelTransparencyState | undefined> | undefined;
    const session = bridge.invoke<number>("begin_winui_panel_transparency_preview", {
        transparency: desired,
    });
    const fail = (cause: unknown) => {
        failed = true;
        if (!closed) onError(cause);
    };
    let pending = session.then(() => undefined).catch(fail);

    return {
        update(transparency: number) {
            if (closed || failed) return;
            desired = clampWinuiPanelTransparency(transparency);
            pending = pending.then(async () => {
                if (closed || failed || desired === applied) return;
                const next = desired;
                const sessionId = await session;
                if (closed) return;
                await bridge.invoke("update_winui_panel_transparency_preview", {
                    sessionId,
                    transparency: next,
                });
                applied = next;
            }).catch(fail);
        },
        finish(commit: boolean): Promise<WinuiPanelTransparencyState | undefined> {
            if (finishing) return finishing;
            closed = true;
            finishing = pending.then(async () => {
                const sessionId = await session.catch(() => undefined);
                if (sessionId === undefined) return undefined;
                const result = await bridge.invoke<WinuiPanelTransparencyState>(
                    "finish_winui_panel_transparency_preview",
                    {
                        sessionId,
                        transparency: commit && !failed ? desired : null,
                    },
                );
                if (!isWinuiPanelTransparencyState(result)) {
                    throw new Error("Invalid panel transparency preview result");
                }
                return result;
            });
            return finishing;
        },
    };
}
