import React from "react";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { error } from "@tauri-apps/plugin-log";
import { notifyAuxiliaryWindowReady } from "../auxiliaryWindowReady";
import ExpandLessRoundedIcon from "@mui/icons-material/ExpandLessRounded";
import ExpandMoreRoundedIcon from "@mui/icons-material/ExpandMoreRounded";
import MenuItem from "@mui/material/MenuItem";
import MenuList from "@mui/material/MenuList";
import Paper from "@mui/material/Paper";
import { useLanguage } from "../lang";
import { restartReady, storeUpdateAvailable, useAppUpdateState } from "../update";
import styles from "./TrayMenu.module.css";

type TrayAction = "show_main_panel" | "open_config_window" | "quit_app";
type PauseState = { paused: boolean; remainingMinutes: number | null };

// 放宽 WebView 回退托盘宽度，避免西语/葡语等长文案在窄宽下截断或换行裁切。
const TRAY_MENU_CONTENT_WIDTH = 260;
const WINDOW_SURFACE_GUTTER = 8;
const MACOS_TRAY_MENU_GUTTER_X = 10;
const isMacOS = navigator.userAgent.toLowerCase().includes("macintosh");

const items: Array<{ labelKey: string; action: TrayAction }> = [
    { labelKey: "tray.showMain", action: "show_main_panel" },
    { labelKey: "tray.settings", action: "open_config_window" },
    { labelKey: "tray.quit", action: "quit_app" },
];
const timedPauseMinutes = [5, 15, 30, 60];
// Opening the options moves them under the pointer. The second click of a
// double-click must not choose one.
const TIMED_PAUSE_CLICK_GUARD_MS = 500;

export default function TrayMenu() {
    const { t } = useLanguage();
    const { state: updateState, restartToUpdate, openAppStore } = useAppUpdateState();
    const [{ paused, remainingMinutes }, setPause] = React.useState<PauseState>({ paused: false, remainingMinutes: null });
    const [timedPauseOpen, setTimedPauseOpen] = React.useState(false);
    const timedPauseOpenedAt = React.useRef(0);
    const [toggleWorking, setToggleWorking] = React.useState(false);
    const menuRef = React.useRef<HTMLDivElement | null>(null);
    const resizeRef = React.useRef<() => void>(() => undefined);

    React.useEffect(() => {
        let disposed = false;
        let frame = 0;
        let lastHeight = 0;
        let resolveFirstResize!: () => void;
        let rejectFirstResize!: (reason: unknown) => void;
        const firstResize = new Promise<void>((resolve, reject) => {
            resolveFirstResize = resolve;
            rejectFirstResize = reject;
        });
        const resizeNow = () => {
            cancelAnimationFrame(frame);
            if (disposed) return;
            const menu = menuRef.current;
            const height = Math.ceil(Math.max(menu?.getBoundingClientRect().height ?? 0, menu?.scrollHeight ?? 0));
            if (height <= 0 || height === lastHeight) return;
            lastHeight = height;
            const width = isMacOS
                ? TRAY_MENU_CONTENT_WIDTH + MACOS_TRAY_MENU_GUTTER_X * 2
                : TRAY_MENU_CONTENT_WIDTH + WINDOW_SURFACE_GUTTER * 2;
            void invoke("resize_tray_menu", { width, height })
                .then(() => { if (!disposed) resolveFirstResize(); })
                .catch(reason => {
                    lastHeight = 0;
                    rejectFirstResize(reason);
                    void error(`Failed to resize tray menu: ${reason}`);
                });
        };
        const resizeToContent = () => {
            cancelAnimationFrame(frame);
            frame = requestAnimationFrame(resizeNow);
        };
        resizeRef.current = resizeNow;
        const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(resizeToContent);
        if (menuRef.current) {
            observer?.observe(menuRef.current);
            if (menuRef.current.firstElementChild) observer?.observe(menuRef.current.firstElementChild);
        }
        resizeToContent();
        void invoke<PauseState>("get_clipboard_history_pause")
            .then(setPause)
            .catch(e => error(`Failed to load clipboard history pause state: ${e}`));
        const unlisten = listen<PauseState>("clipboard-history-pause-changed", event => {
            setPause(event.payload);
        });
        const cancelReady = notifyAuxiliaryWindowReady([unlisten, firstResize]);
        return () => {
            disposed = true;
            cancelAnimationFrame(frame);
            observer?.disconnect();
            cancelReady();
            unlisten.then(fn => fn()).catch(e => error(`Failed to unlisten pause state: ${e}`));
        };
    }, []);

    React.useEffect(() => {
        const handleBlur = () => {
            void invoke("hide_tray_menu").catch(e => error(`Failed to hide tray menu: ${e}`));
            // The hidden window is shown again later, and gets no frames until
            // then. Close the options and restore the height right away.
            flushSync(() => setTimedPauseOpen(false));
            resizeRef.current();
        };
        const preventContextMenu = (event: MouseEvent) => {
            event.preventDefault();
        };
        window.addEventListener("blur", handleBlur);
        window.addEventListener("contextmenu", preventContextMenu);
        return () => {
            window.removeEventListener("blur", handleBlur);
            window.removeEventListener("contextmenu", preventContextMenu);
        };
    }, []);

    // The new state arrives with the change event. Each command does what the
    // menu showed, also when a timed pause ends just before the click.
    const changePause = async (command: string, args: Record<string, unknown>) => {
        if (toggleWorking) return;
        setToggleWorking(true);
        try {
            await invoke(command, args);
            setTimedPauseOpen(false);
        } catch (e) {
            error(`Failed to change clipboard history pause state: ${e}`);
        } finally {
            setToggleWorking(false);
        }
    };

    const toggleTimedPause = () => {
        timedPauseOpenedAt.current = performance.now();
        setTimedPauseOpen(open => !open);
    };

    const chooseTimedPause = (event: React.MouseEvent, command: string, args: Record<string, unknown>) => {
        // A click from the keyboard has no click count.
        if (event.detail > 0 && performance.now() - timedPauseOpenedAt.current < TIMED_PAUSE_CLICK_GUARD_MS) return;
        void changePause(command, args);
    };

    const runAction = async (action: TrayAction) => {
        try {
            await invoke(action);
            if (action !== "quit_app") {
                await invoke("hide_tray_menu");
            }
        } catch (e) {
            error(`Failed to run tray action ${action}: ${e}`);
        }
    };

    const restartForUpdate = async () => {
        try {
            await restartToUpdate();
        } catch (e) {
            error(`Failed to restart and install update: ${e}`);
        }
    };

    const openStoreUpdate = async () => {
        try {
            await openAppStore();
            await invoke("hide_tray_menu");
        } catch (e) {
            error(`Failed to open App Store: ${e}`);
        }
    };

    const timed = paused && remainingMinutes !== null;

    return (
        <div ref={menuRef} className={[styles["tray-menu-frame"], isMacOS ? styles.macos : ""].join(" ")}>
            <Paper component="nav" square elevation={0} className={styles["tray-menu-shell"]} aria-label={t("tray.menu")}>
                <MenuList disablePadding className={styles["tray-menu-list"]}>
                <MenuItem
                    className={[styles["tray-status-card"], styles[paused ? "paused" : "recording"], timed ? styles.timed : ""].join(" ")}
                    onClick={() => void changePause("set_clipboard_history_paused", { paused: !paused })}
                    disabled={toggleWorking}
                    aria-pressed={paused}
                    title={t(paused ? "tray.resumeHistory" : "tray.pauseHistory")}
                >
                    <span className={styles["tray-status-indicator"]} />
                    <span className={styles["tray-status-copy"]}>
                        {t(paused ? "tray.resumeHistory" : "tray.pauseHistory")}
                        {timed && (
                            <span className={styles["tray-status-remaining"]}>
                                {t("tray.historyPausedRemaining", { minutes: remainingMinutes })}
                            </span>
                        )}
                    </span>
                    {!timed && (
                        <span className={styles["tray-status-state"]}>
                            {t(paused ? "tray.historyPausedShort" : "tray.historyRecordingShort")}
                        </span>
                    )}
                </MenuItem>
                <MenuItem
                    className={`${styles["tray-menu-item"]} ${styles["tray-timed-pause"]}`}
                    onClick={toggleTimedPause}
                    aria-expanded={timedPauseOpen}
                    title={t("tray.timedPause")}
                >
                    <span>{t("tray.timedPause")}</span>
                    {timedPauseOpen ? <ExpandLessRoundedIcon /> : <ExpandMoreRoundedIcon />}
                </MenuItem>
                {timedPauseOpen && timedPauseMinutes.map(minutes => (
                    <MenuItem
                        key={minutes}
                        className={`${styles["tray-menu-item"]} ${styles["tray-timed-option"]}`}
                        onClick={event => chooseTimedPause(event, "pause_clipboard_history_for", { minutes })}
                        disabled={toggleWorking}
                    >
                        {minutes === 60 ? t("tray.pauseForHour") : t("tray.pauseForMinutes", { minutes })}
                    </MenuItem>
                ))}
                {timedPauseOpen && (
                    <MenuItem
                        className={`${styles["tray-menu-item"]} ${styles["tray-timed-option"]}`}
                        onClick={event => chooseTimedPause(event, "set_clipboard_history_paused", { paused: true })}
                        disabled={toggleWorking}
                        title={t("tray.pauseUntilResumed")}
                    >
                        {t("tray.pauseUntilResumed")}
                    </MenuItem>
                )}
                {restartReady(updateState) && (
                    <MenuItem
                        className={`${styles["tray-menu-item"]} ${styles["update-ready"]}`}
                        onClick={() => void restartForUpdate()}
                        title={t("tray.updateRestart")}
                    >
                        {t("tray.updateRestart")}
                    </MenuItem>
                )}
                {storeUpdateAvailable(updateState) && (
                    <MenuItem
                        className={`${styles["tray-menu-item"]} ${styles["update-ready"]}`}
                        onClick={() => void openStoreUpdate()}
                        title={t("tray.updateOpenAppStore")}
                    >
                        {t("tray.updateOpenAppStore")}
                    </MenuItem>
                )}
                {items.map(item => (
                    <MenuItem
                        key={item.action}
                        className={styles["tray-menu-item"]}
                        onClick={() => void runAction(item.action)}
                        title={t(item.labelKey)}
                    >
                        {t(item.labelKey)}
                    </MenuItem>
                ))}
                </MenuList>
            </Paper>
        </div>
    );
}
