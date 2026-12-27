import { describe, expect, it } from "vitest";
import { DEFAULT_CONFIG, parseSettingsConfig } from "../../../src/config/settingsTypes";

describe("parseSettingsConfig", () => {
    it("enables OCR for old settings while preserving an explicit opt-out", () => {
        expect(parseSettingsConfig("{}").image_ocr_engine).toBe("system");
        expect(parseSettingsConfig('{"image_ocr_engine":"local_ppocr_v5"}').image_ocr_engine).toBe("local_ppocr_v5");
        expect(parseSettingsConfig('{"image_ocr_engine":"invalid"}').image_ocr_engine).toBe("system");
        expect(DEFAULT_CONFIG.image_ocr_enabled).toBe(true);
        expect(parseSettingsConfig("{}").image_ocr_enabled).toBe(true);
        expect(parseSettingsConfig('{"image_ocr_enabled":false}').image_ocr_enabled).toBe(false);
    });
    it("keeps windows visible to screen capture until the user opts in", () => {
        expect(parseSettingsConfig("{}").hide_in_screen_capture).toBe(false);
        expect(parseSettingsConfig('{"hide_in_screen_capture":true}').hide_in_screen_capture).toBe(true);
    });
    it("uses automatic sizing for missing preferences and preserves existing manual sizes", () => {
        for (const clipboard_panel_size of [undefined, null, "extra_large", 0.8]) {
            expect(parseSettingsConfig(JSON.stringify({ clipboard_panel_size })).clipboard_panel_size).toBeNull();
        }
        for (const clipboard_panel_size of ["small", "medium", "large"]) {
            expect(parseSettingsConfig(JSON.stringify({ clipboard_panel_size })).clipboard_panel_size).toBe(clipboard_panel_size);
        }
    });
    it("preserves and clamps WinUI panel transparency while ignoring invalid values", () => {
        expect(DEFAULT_CONFIG.winui_panel_transparency).toBeNull();
        expect(parseSettingsConfig("{}").winui_panel_transparency).toBeNull();
        for (const winui_panel_transparency of [undefined, null, "50", Number.NaN]) {
            expect(parseSettingsConfig(JSON.stringify({ winui_panel_transparency })).winui_panel_transparency).toBeNull();
        }
        expect(parseSettingsConfig(JSON.stringify({ winui_panel_transparency: -10 })).winui_panel_transparency).toBe(0);
        expect(parseSettingsConfig(JSON.stringify({ winui_panel_transparency: 75 })).winui_panel_transparency).toBe(75);
        expect(parseSettingsConfig(JSON.stringify({ winui_panel_transparency: 150 })).winui_panel_transparency).toBe(100);
    });
    it("merges persisted values with safe defaults", () => {
        expect(parseSettingsConfig(JSON.stringify({
            multilingual: "en-US",
            theme_mode: "dark",
            ignored_app_sources: null,
            shortcut_keys: { main_window: "Ctrl+Space" },
        }))).toMatchObject({
            multilingual: "en-US",
            theme_mode: "dark",
            ignored_app_sources: [],
            shortcut_keys: {
                main_window: "Ctrl+Space",
                paste_queue_toggle: DEFAULT_CONFIG.shortcut_keys.paste_queue_toggle,
                paste_into_plain_text: DEFAULT_CONFIG.shortcut_keys.paste_into_plain_text,
            },
        });
    });
});
