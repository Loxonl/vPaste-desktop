import { DEFAULT_LANGUAGE } from "../lang";
import type { ThemeMode } from "../theme";
import type { SettingsBridge } from "./SettingsBridge";
import { isPanelSize, type PanelSizePreference } from "./panelSizePreview";
import { normalizeWinuiPanelTransparency } from "./panelTransparencyPreview";
import {
    DEFAULT_MAIN_SHORTCUT,
    DEFAULT_PASTE_AS_TEXT_SHORTCUT,
    DEFAULT_PASTE_QUEUE_SHORTCUT,
} from "./shortcutDefaults";

export interface Shortcutkey {
    main_window?: string;
    paste_queue_toggle?: string;
    copy_and_show_shortcut?: string;
    copy_and_exec_shortcut?: string;
    translate?: string;
    preview?: string;
    paste_into_plain_text?: string;
    quick_selection?: string;
}

export type AutoCleanupPolicy = { mode: "disabled" } | { mode: "days" | "count"; value: number };

export interface ConfigData {
    startup: boolean;
    display_tray_icon: boolean;
    multilingual: string;
    system_language?: string;
    theme_mode: ThemeMode;
    storage_history: number;
    auto_cleanup: AutoCleanupPolicy;
    storage_dir: string;
    retain_search_history: boolean;
    retain_last_position: boolean;
    retain_tab_position: boolean;
    link_auto_preview: boolean;
    image_ocr_enabled: boolean;
    image_ocr_engine: "system" | "local_ppocr_v5";
    ocr_upgrade_hint_dismissed: boolean;
    mouse_paste_mode: "single" | "double";
    clipboard_panel_size: PanelSizePreference;
    winui_panel_transparency: number | null;
    hover_preview_enabled: boolean;
    sensitive_content_protection: boolean;
    hide_in_screen_capture: boolean;
    quick_input_enabled: boolean;
    tab_quick_select_enabled: boolean;
    onboarding_completed: boolean;
    update_check_enabled: boolean;
    last_update_check_at: string;
    ignored_update_version: string;
    ignored_app_sources: string[];
    shortcut_keys: Shortcutkey;
}

export interface StoragePaths {
    app_data_dir: string;
    history_storage_dir: string;
}

export interface StorageCleanupInfo {
    bytes: number;
    items: number;
}

export interface SettingsSaveInfo {
    message: string;
    shortcut_conflict?: boolean;
}

export interface ShortcutRegistrationInfo {
    registered: boolean;
    conflict: boolean;
}

export interface HistoryArchiveInfo {
    archive_path: string;
    merged_items: number;
    skipped_items: number;
    copied_files: number;
    message: string;
}

export interface HistoryArchiveProgressPayload {
    operation: "export" | "import";
    stage: string;
    processed_files: number;
    total_files: number;
    processed_bytes: number;
    total_bytes: number;
}

export type PermissionId = "background" | "paste";

export interface PermissionItemStatus {
    done: boolean;
    needs_settings: boolean;
    error?: string | null;
}

export interface PermissionStatus {
    background: PermissionItemStatus;
    paste: PermissionItemStatus;
}

export type TFunction = (key: string, params?: Record<string, string | number>) => string;
export type LanguageOption = { value: string; label: string };
export type SettingsBlockingOperation = {
    title: string;
    description: string;
    progress?: number | null;
};

export interface SettingsSectionProps {
    bridge: SettingsBridge;
    config: ConfigData;
    onSave: (config: ConfigData) => Promise<SettingsSaveInfo | null>;
    t: TFunction;
}

export const DEFAULT_CONFIG: ConfigData = {
    startup: true,
    display_tray_icon: true,
    multilingual: DEFAULT_LANGUAGE,
    theme_mode: "system",
    storage_history: 0,
    auto_cleanup: { mode: "disabled" },
    storage_dir: "",
    retain_search_history: false,
    retain_last_position: false,
    retain_tab_position: false,
    link_auto_preview: true,
    image_ocr_enabled: true,
    image_ocr_engine: "system",
    ocr_upgrade_hint_dismissed: false,
    mouse_paste_mode: "single",
    clipboard_panel_size: null,
    winui_panel_transparency: null,
    hover_preview_enabled: false,
    sensitive_content_protection: true,
    hide_in_screen_capture: false,
    quick_input_enabled: true,
    tab_quick_select_enabled: true,
    onboarding_completed: false,
    update_check_enabled: true,
    last_update_check_at: "",
    ignored_update_version: "",
    ignored_app_sources: [],
    shortcut_keys: {
        main_window: DEFAULT_MAIN_SHORTCUT,
        paste_queue_toggle: DEFAULT_PASTE_QUEUE_SHORTCUT,
        paste_into_plain_text: DEFAULT_PASTE_AS_TEXT_SHORTCUT,
    },
};

export function parseSettingsConfig(raw: string): ConfigData {
    const parsed = JSON.parse(raw) as Partial<ConfigData>;
    const shortcutKeys = parsed.shortcut_keys ?? {};

    return {
        ...DEFAULT_CONFIG,
        ...parsed,
        ignored_app_sources: Array.isArray(parsed.ignored_app_sources)
            ? parsed.ignored_app_sources
            : [],
        theme_mode: parsed.theme_mode || DEFAULT_CONFIG.theme_mode,
        image_ocr_engine: parsed.image_ocr_engine === "local_ppocr_v5" ? "local_ppocr_v5" : "system",
        ocr_upgrade_hint_dismissed: parsed.ocr_upgrade_hint_dismissed === true,
        clipboard_panel_size: isPanelSize(parsed.clipboard_panel_size) ? parsed.clipboard_panel_size : null,
        winui_panel_transparency: normalizeWinuiPanelTransparency(parsed.winui_panel_transparency),
        shortcut_keys: {
            ...DEFAULT_CONFIG.shortcut_keys,
            ...shortcutKeys,
            paste_queue_toggle:
                shortcutKeys.paste_queue_toggle
                ?? DEFAULT_CONFIG.shortcut_keys.paste_queue_toggle,
            paste_into_plain_text:
                shortcutKeys.paste_into_plain_text
                ?? DEFAULT_CONFIG.shortcut_keys.paste_into_plain_text,
        },
    };
}
