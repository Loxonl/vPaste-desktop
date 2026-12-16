import * as React from "react";
import Alert from "@mui/material/Alert";
import Slider from "@mui/material/Slider";
import { error } from "@tauri-apps/plugin-log";
import { isWindowsPlatform } from "../../clipboard/clipboardDrag";
import { SettingsRow } from "../../ui/settings/SettingsPrimitives";
import {
    createPanelTransparencyPreview,
    DEFAULT_WINUI_PANEL_TRANSPARENCY,
    isWinuiPanelTransparencyState,
    normalizeWinuiPanelTransparency,
    snapWinuiPanelTransparency,
    WINUI_PANEL_TRANSPARENCY_STEP,
    type WinuiPanelTransparencyState,
} from "../panelTransparencyPreview";
import type { SettingsBridge } from "../SettingsBridge";
import type { TFunction } from "../settingsTypes";
import styles from "./PanelTransparencySetting.module.css";

type Gesture = ReturnType<typeof createPanelTransparencyPreview>;

const navigationKeys = new Set([
    "ArrowLeft",
    "ArrowRight",
    "ArrowUp",
    "ArrowDown",
    "Home",
    "End",
    "PageUp",
    "PageDown",
]);

function reportError(message: string) {
    void error(message).catch(() => undefined);
}

const TRANSPARENCY_MARKS = [{ value: 0 }, { value: 50 }, { value: 100 }];

export default function PanelTransparencySetting({
    bridge,
    value,
    onSaved,
    t,
}: {
    bridge: SettingsBridge;
    value: number | null;
    onSaved?: (transparency: number) => void;
    t: TFunction;
}) {
    const windows = isWindowsPlatform();
    const initialValue = normalizeWinuiPanelTransparency(value) ?? DEFAULT_WINUI_PANEL_TRANSPARENCY;
    const [draft, setDraft] = React.useState<number>(initialValue);
    const [state, setState] = React.useState<WinuiPanelTransparencyState | null>(null);
    const [saving, setSaving] = React.useState(false);
    const [failed, setFailed] = React.useState(false);

    const gesture = React.useRef<Gesture | null>(null);
    const mounted = React.useRef(true);
    const savingRef = React.useRef(false);
    const keyboardGesture = React.useRef(false);
    const requestSequence = React.useRef(0);
    const current = React.useRef({
        onSaved,
        fallback: initialValue,
        enabled: false,
    });
    current.current = {
        onSaved,
        fallback: state?.value ?? initialValue,
        enabled: state?.enabled === true,
    };

    const applyState = React.useCallback((nextState: WinuiPanelTransparencyState) => {
        setState(nextState);
        setDraft(nextState.value);
        current.current.onSaved?.(nextState.value);
        if (!nextState.enabled) {
            setFailed(false);
        }
    }, []);

    const refresh = React.useCallback(() => {
        if (!windows || gesture.current || savingRef.current) return;
        const request = ++requestSequence.current;
        void bridge
            .invoke<WinuiPanelTransparencyState>("get_winui_panel_transparency_state")
            .then(nextState => {
                if (
                    !mounted.current
                    || request !== requestSequence.current
                    || gesture.current
                    || savingRef.current
                ) {
                    return;
                }
                if (!isWinuiPanelTransparencyState(nextState)) {
                    setState(null);
                    return;
                }
                applyState(nextState);
                setFailed(false);
            })
            .catch(cause => {
                if (!mounted.current || request !== requestSequence.current) return;
                reportError(`Failed to read WinUI panel transparency state: ${cause}`);
                setState(null);
            });
    }, [applyState, bridge, windows]);

    const finish = React.useCallback((commit: boolean) => {
        const active = gesture.current;
        if (!active) return;
        gesture.current = null;
        ++requestSequence.current;
        keyboardGesture.current = false;
        savingRef.current = true;
        if (mounted.current) setSaving(true);
        void active
            .finish(commit)
            .then(nextState => {
                if (nextState) {
                    current.current.onSaved?.(nextState.value);
                }
                if (!mounted.current) return;
                if (nextState) {
                    setState(nextState);
                    setDraft(nextState.value);
                } else {
                    setDraft(current.current.fallback);
                }
            })
            .catch(cause => {
                reportError(`Failed to finish WinUI panel transparency preview: ${cause}`);
                if (mounted.current) {
                    setDraft(current.current.fallback);
                    setFailed(true);
                }
            })
            .finally(() => {
                savingRef.current = false;
                if (mounted.current) setSaving(false);
            });
    }, []);

    const begin = (initial: number) => {
        if (!current.current.enabled || gesture.current || savingRef.current) return;
        ++requestSequence.current;
        setFailed(false);
        setDraft(initial);
        gesture.current = createPanelTransparencyPreview(bridge, initial, cause => {
            reportError(`Failed to preview WinUI panel transparency: ${cause}`);
            if (mounted.current) setFailed(true);
            finish(false);
        });
    };

    React.useEffect(() => {
        if (!gesture.current && !savingRef.current && state?.supported) {
            setDraft(normalizeWinuiPanelTransparency(value) ?? state.value);
        }
    }, [value, state?.supported, state?.value]);

    React.useEffect(() => {
        if (!windows) return;
        mounted.current = true;
        refresh();
        let refreshTimer: ReturnType<typeof window.setTimeout> | undefined;
        const scheduleRefresh = () => {
            window.clearTimeout(refreshTimer);
            refreshTimer = window.setTimeout(refresh, 80);
        };
        const openedListener = bridge.listen("config-opened", scheduleRefresh);
        const capabilityListener = bridge.listen<WinuiPanelTransparencyState>(
            "winui-panel-transparency-capabilities-changed",
            event => {
                if (!mounted.current) return;
                if (isWinuiPanelTransparencyState(event.payload)) {
                    if (!event.payload.enabled && gesture.current) {
                        finish(false);
                    }
                    if (!gesture.current && !savingRef.current) {
                        applyState(event.payload);
                    }
                } else {
                    scheduleRefresh();
                }
            },
        );
        const release = () => {
            const active = gesture.current;
            window.setTimeout(() => {
                if (gesture.current === active) finish(true);
            }, 0);
        };
        const cancel = () => finish(false);
        const keydown = (event: KeyboardEvent) => {
            if (event.key === "Escape" && gesture.current) {
                event.preventDefault();
                event.stopPropagation();
                cancel();
            }
        };
        const keyup = (event: KeyboardEvent) => {
            if (navigationKeys.has(event.key)) release();
        };
        const visibility = () => {
            if (document.visibilityState !== "visible") cancel();
            else refresh();
        };
        window.addEventListener("pointerup", release);
        window.addEventListener("pointercancel", cancel);
        window.addEventListener("blur", cancel);
        window.addEventListener("focus", refresh);
        window.addEventListener("keydown", keydown, true);
        window.addEventListener("keyup", keyup);
        document.addEventListener("visibilitychange", visibility);
        return () => {
            mounted.current = false;
            ++requestSequence.current;
            cancel();
            window.clearTimeout(refreshTimer);
            for (const listener of [openedListener, capabilityListener]) {
                void listener
                    .then(unlisten => unlisten())
                    .catch(cause => reportError(`Failed to remove panel transparency listener: ${cause}`));
            }
            window.removeEventListener("pointerup", release);
            window.removeEventListener("pointercancel", cancel);
            window.removeEventListener("blur", cancel);
            window.removeEventListener("focus", refresh);
            window.removeEventListener("keydown", keydown, true);
            window.removeEventListener("keyup", keyup);
            document.removeEventListener("visibilitychange", visibility);
        };
    }, [applyState, bridge, finish, refresh, windows]);

    if (!windows || !state || !state.supported) {
        return null;
    }

    const disabledDescription = !state.enabled
        ? state.disabledReason === "high_contrast"
            ? t("settings.panelTransparency.disabledHighContrast")
            : state.disabledReason === "transparency_off"
                ? t("settings.panelTransparency.disabledTransparencyOff")
                : undefined
        : undefined;

    const describedBy = [
        disabledDescription ? "settings-panel-transparency-description" : undefined,
        failed ? "settings-panel-transparency-error" : undefined,
    ]
        .filter(Boolean)
        .join(" ") || undefined;

    const ariaText = (percent: number) => `${percent}%${
        percent === DEFAULT_WINUI_PANEL_TRANSPARENCY ? ` · ${t("settings.panelTransparency.default")}` : ""
    }`;

    const change = (_event: Event, next: number | number[]) => {
        const nextValue = snapWinuiPanelTransparency(Number(next));
        if (!state.enabled || savingRef.current) return;
        if (!gesture.current) begin(nextValue);
        setDraft(nextValue);
        gesture.current?.update(nextValue);
    };

    return (
        <SettingsRow
            labelId="settings-panel-transparency-label"
            descriptionId={disabledDescription ? "settings-panel-transparency-description" : undefined}
            label={t("settings.panelTransparency")}
            description={disabledDescription}
            control={
                <div className={styles.control}>
                    <div className={styles.slider}>
                        <Slider
                            min={0}
                            max={100}
                            step={WINUI_PANEL_TRANSPARENCY_STEP}
                            value={draft}
                            disabled={!state.enabled || saving}
                            marks={TRANSPARENCY_MARKS}
                            aria-labelledby="settings-panel-transparency-label"
                            slotProps={{ input: { "aria-describedby": describedBy } }}
                            getAriaValueText={ariaText}
                            valueLabelDisplay="off"
                            onPointerDownCapture={event => {
                                if (!state.enabled || event.button !== 0 || savingRef.current) return;
                                keyboardGesture.current = false;
                                const rect = event.currentTarget.getBoundingClientRect();
                                const ratio = rect.width > 0
                                    ? Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width))
                                    : DEFAULT_WINUI_PANEL_TRANSPARENCY / 100;
                                begin(snapWinuiPanelTransparency(ratio * 100));
                                if (event.target instanceof HTMLElement) {
                                    event.target.setPointerCapture?.(event.pointerId);
                                }
                            }}
                            onKeyDownCapture={event => {
                                if (navigationKeys.has(event.key)) {
                                    keyboardGesture.current = true;
                                    begin(draft);
                                }
                            }}
                            onBlur={() => finish(false)}
                            onChange={change}
                            onChangeCommitted={() => {
                                if (!keyboardGesture.current) finish(true);
                            }}
                        />
                        <span className={styles.defaultMark} aria-hidden="true">
                            {t("settings.panelTransparency.default")}
                        </span>
                    </div>
                    {failed && (
                        <Alert id="settings-panel-transparency-error" severity="error">
                            {t("settings.panelTransparency.error")}
                        </Alert>
                    )}
                </div>
            }
        />
    );
}
