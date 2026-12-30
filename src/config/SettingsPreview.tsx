import * as React from "react";
import { getLanguagePack } from "../lang";
import Config from "./Config";
import type { SettingsBridge } from "./SettingsBridge";
import { DEFAULT_CONFIG } from "./settingsTypes";
import { isWindowsPlatform } from "../shortcutDisplay";
import type { UpdateState } from "../update";
import { isPanelSize, type PanelSizeState } from "./panelSizePreview";
import { DEFAULT_WINUI_PANEL_TRANSPARENCY, normalizeWinuiPanelTransparency, type WinuiPanelTransparencyState } from "./panelTransparencyPreview";

function readPreviewConfig() {
    const params = new URLSearchParams(window.location.search);
    const theme = params.get("theme");
    const language = params.get("lang");
    const privacyOverflow = params.get("privacy") === "overflow";

    return {
        ...DEFAULT_CONFIG,
        multilingual: language ? getLanguagePack(language).code : "system",
        theme_mode: theme === "dark" ? "dark" as const : "light" as const,
        ignored_app_sources: privacyOverflow
            ? ["Code.exe", "chrome.exe", "msedge.exe", "firefox.exe"]
            : [],
    };
}

const previewUpdateState: UpdateState = {
    status: "idle",
    currentVersion: "1.6.0",
    availableVersion: null,
    downloadedBytes: 0,
    totalBytes: null,
    error: null,
    portable: false,
    feedEnabled: true,
    releaseUrl: "https://github.com/Loxonl/vPaste-desktop/releases",
};

function createPreviewBridge(): SettingsBridge {
    let config = readPreviewConfig();
    let sizeSession = 0;
    let transparencySession = 0;
    const params = new URLSearchParams(window.location.search);
    const requestedSize = params.get("panel-recommendation");
    const requestedTransparency = params.get("winui-transparency");
    const recommended = isPanelSize(requestedSize) ? requestedSize : "large";
    // Fixed screen fixtures for the development preview; native Rust owns selection.
    const display = {
        small: { pixel_width: 1920, pixel_height: 1080, scale_factor: 1.5, logical_width: 1280, logical_height: 720, work_width: 1280, work_height: 672 },
        medium: { pixel_width: 1920, pixel_height: 1080, scale_factor: 1.25, logical_width: 1536, logical_height: 864, work_width: 1536, work_height: 816 },
        large: { pixel_width: 3840, pixel_height: 2160, scale_factor: 2, logical_width: 1920, logical_height: 1080, work_width: 1920, work_height: 990 },
    }[recommended];
    const panelSizeState = (): PanelSizeState => ({
        preference: config.clipboard_panel_size,
        recommended,
        effective: config.clipboard_panel_size ?? recommended,
        display,
    });
    const transparencyState = (): WinuiPanelTransparencyState => {
        const value = config.winui_panel_transparency ?? DEFAULT_WINUI_PANEL_TRANSPARENCY;
        if (requestedTransparency === "high_contrast") {
            return { value, supported: true, enabled: false, disabledReason: "high_contrast" };
        }
        if (requestedTransparency === "transparency_off") {
            return { value, supported: true, enabled: false, disabledReason: "transparency_off" };
        }
        if (requestedTransparency === "1") {
            return { value, supported: true, enabled: true, disabledReason: null };
        }
        return { value, supported: false, enabled: false, disabledReason: "unsupported" };
    };

    const invoke: SettingsBridge["invoke"] = async <T,>(
        command: string,
        args?: unknown,
    ): Promise<T> => {
        let result: unknown;

        switch (command) {
            case "get_clipboard_panel_size_state":
                result = panelSizeState();
                break;
            case "reset_clipboard_panel_size":
                config = { ...config, clipboard_panel_size: null };
                result = panelSizeState();
                break;
            case "begin_clipboard_size_preview":
                result = ++sizeSession;
                break;
            case "update_clipboard_size_preview":
                result = null;
                break;
            case "finish_clipboard_size_preview": {
                const size = (args as { size?: unknown } | undefined)?.size;
                if (isPanelSize(size)) config = { ...config, clipboard_panel_size: size };
                result = panelSizeState();
                break;
            }
            case "get_winui_panel_transparency_state":
                result = transparencyState();
                break;
            case "begin_winui_panel_transparency_preview":
                result = ++transparencySession;
                break;
            case "update_winui_panel_transparency_preview":
                result = null;
                break;
            case "finish_winui_panel_transparency_preview": {
                const transparency = normalizeWinuiPanelTransparency(
                    (args as { transparency?: unknown } | undefined)?.transparency,
                );
                if (transparency !== null) {
                    config = { ...config, winui_panel_transparency: transparency };
                }
                result = transparencyState();
                break;
            }
            case "get_config":
                result = JSON.stringify(config);
                break;
            case "list_language_packs":
                result = [];
                break;
            case "save_config":
                config = {
                    ...JSON.parse(String((args as { config?: unknown } | undefined)?.config)),
                    clipboard_panel_size: config.clipboard_panel_size,
                    winui_panel_transparency: config.winui_panel_transparency,
                };
                result = {
                    message: "",
                };
                break;
            case "get_app_data_dir":
                result = "C:\\Users\\demo\\AppData\\Roaming\\com.vpaste.app";
                break;
            case "get_storage_paths":
                result = {
                    app_data_dir: "C:\\Users\\demo\\AppData\\Roaming\\com.vpaste.app",
                    history_storage_dir: "C:\\Users\\demo\\Documents\\vPaste",
                };
                break;
            case "list_recent_app_source_options":
                result = [
                    { source: "Code.exe", icon_path: null },
                    { source: "chrome.exe", icon_path: null },
                    { source: "msedge.exe", icon_path: null },
                    { source: "firefox.exe", icon_path: null },
                    { source: "explorer.exe", icon_path: null },
                    { source: "winword.exe", icon_path: null },
                    { source: "excel.exe", icon_path: null },
                    { source: "powerpnt.exe", icon_path: null },
                    { source: "notion.exe", icon_path: null },
                    { source: "obsidian.exe", icon_path: null },
                    { source: "wechat.exe", icon_path: null },
                    { source: "dingtalk.exe", icon_path: null },
                    { source: "feishu.exe", icon_path: null },
                    { source: "slack.exe", icon_path: null },
                    { source: "teams.exe", icon_path: null },
                    { source: "telegram.exe", icon_path: null },
                    { source: "discord.exe", icon_path: null },
                    { source: "idea64.exe", icon_path: null },
                ];
                break;
            case "list_running_app_source_options":
                result = (isWindowsPlatform() ? ["KeePass", "Notepad"] : ["Safari", "Notes"])
                    .map(source => ({ source, icon_path: null }));
                break;
            case "app_source_option_for_file":
                result = { source: "1Password", icon_path: null };
                break;
            case "estimate_storage_cleanup":
            case "estimate_auto_cleanup":
                result = { bytes: 24_870_912, items: 148 };
                break;
            case "get_update_state":
            case "check_for_app_update":
            case "prepare_app_update":
                result = previewUpdateState;
                break;
            case "restart_and_install_app_update":
                result = null;
                break;
            case "open_changelog_window":
                window.open(`/changelog?scenario=history&lang=${["Chinese", "zh-Hant"].includes(config.multilingual) ? "zh" : "en"}`, "_blank", "noopener");
                result = null;
                break;
            default:
                result = null;
        }

        return result as T;
    };

    return {
        invoke,
        listen: async () => () => undefined,
        open: async () => null,
        save: async () => null,
        convertFileSrc: path => path,
        startWindowDragging: async () => undefined,
        hideWindow: async () => undefined,
    };
}

export default function SettingsPreview() {
    const bridge = React.useMemo(createPreviewBridge, []);
    return <Config bridge={bridge} />;
}
