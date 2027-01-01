import React from "react";
import { flushSync } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { error } from "@tauri-apps/plugin-log";
import { notifyAuxiliaryWindowReady } from "../auxiliaryWindowReady";
import MenuItem from "@mui/material/MenuItem";
import MenuList from "@mui/material/MenuList";
import Paper from "@mui/material/Paper";
import Select, { type SelectChangeEvent } from "@mui/material/Select";
import { useLanguage } from "../lang";
import { restartReady, storeUpdateAvailable, useAppUpdateState } from "../update";
import styles from "./TrayMenu.module.css";

type TrayAction = "show_main_panel" | "open_config_window" | "quit_app";
type PauseState = { paused: boolean; remainingMinutes: number | null };

// 保持原 WebView 托盘宽度（260px 内容 + 8px 双侧边距 = 276px），搭配右侧极简“时长”下拉框不撑宽托盘。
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

export default function TrayMenu() {
    const { t } = useLanguage();
    const { state: updateState, restartToUpdate, openAppStore } = useAppUpdateState();
    const [{ paused, remainingMinutes }, setPause] = React.useState<PauseState>({ paused: false, remainingMinutes: null });
    const [timedSelectOpen, setTimedSelectOpen] = React.useState(false);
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
            // 托盘隐藏前先同步收起下拉选择框并恢复标准高度，避免再次打开残留弹出层。
            flushSync(() => setTimedSelectOpen(false));
            void invoke("hide_tray_menu").catch(e => error(`Failed to hide tray menu: ${e}`));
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
    const changePause = async (command: string, args: Record<string, unknown>, closeAfter = false) => {
        if (toggleWorking) return;
        setToggleWorking(true);
        try {
            await invoke(command, args);
            if (closeAfter) {
                await invoke("hide_tray_menu");
            }
        } catch (e) {
            error(`Failed to change clipboard history pause state: ${e}`);
        } finally {
            setToggleWorking(false);
        }
    };

    const handleTimedPauseSelect = (event: SelectChangeEvent<string>) => {
        const selected = event.target.value;
        setTimedSelectOpen(false);
        if (!selected) return;
        if (selected === "manual") {
            void changePause("set_clipboard_history_paused", { paused: true }, true);
            return;
        }
        const minutes = Number(selected);
        if (timedPauseMinutes.includes(minutes)) {
            void changePause("pause_clipboard_history_for", { minutes }, true);
        }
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
                <div
                    className={styles["tray-timed-row"]}
                    onClick={event => {
                        if (toggleWorking || timedSelectOpen) return;
                        if ((event.target as HTMLElement).closest("[role='combobox']")) return;
                        setTimedSelectOpen(true);
                    }}
                >
                    <span className={styles["tray-timed-label"]} title={t("tray.timedPause")}>
                        {t("tray.timedPause")}
                    </span>
                    <Select
                        size="small"
                        displayEmpty
                        value=""
                        open={timedSelectOpen}
                        onOpen={() => setTimedSelectOpen(true)}
                        onClose={() => setTimedSelectOpen(false)}
                        onChange={handleTimedPauseSelect}
                        disabled={toggleWorking}
                        className={styles["tray-timed-select"]}
                        SelectDisplayProps={{ className: styles["tray-timed-select-display"] }}
                        inputProps={{ "aria-label": t("tray.timedPause") }}
                        renderValue={() => (
                            <span className={styles["tray-timed-placeholder"]}>
                                {t("tray.timedPausePlaceholder")}
                            </span>
                        )}
                        MenuProps={{
                            anchorOrigin: { vertical: "bottom", horizontal: "right" },
                            transformOrigin: { vertical: "top", horizontal: "right" },
                            marginThreshold: 6,
                            PaperProps: { className: styles["tray-timed-menu-paper"] },
                            MenuListProps: { dense: true, className: styles["tray-timed-menu-list"] },
                        }}
                    >
                        {timedPauseMinutes.map(minutes => (
                            <MenuItem key={minutes} value={String(minutes)} className={styles["tray-timed-option"]}>
                                {minutes === 60 ? t("tray.durationHour") : t("tray.durationMinutes", { minutes })}
                            </MenuItem>
                        ))}
                        <MenuItem value="manual" className={styles["tray-timed-option"]}>
                            {t("tray.durationUntilResumed")}
                        </MenuItem>
                    </Select>
                </div>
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
