import nativeKeys from "../../src/lang/nativeKeys.json";
import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { getLanguagePack, languageForLocales, languageOptions, LANGUAGE_PACKS, resolvedLanguage, translateWithPack, useLanguage, type LanguageBridge } from "../../src/lang";

describe("built-in languages", () => {
    it("keeps names independent of the current language", () => {
        expect(languageOptions().map(option => option.label)).toEqual([
            "English", "简体中文", "繁體中文", "日本語", "Español", "Português",
        ]);
    });
    it("honors scripts before regions and skips unsupported preferences", () => {
        for (const locale of ["zh_TW.UTF-8", "zh-HK", "zh-MO", "zh-Hant-CN"]) {
            expect(languageForLocales(["fr", locale, "en"])).toBe("zh-Hant");
        }
        expect(languageForLocales(["zh-Hans-HK"])).toBe("Chinese");
        expect(languageForLocales(["fr", "pt_BR"])).toBe("pt");
        expect(languageForLocales(["zha", "eng"])).toBe("English");
        expect(getLanguagePack("zh-CN").code).toBe("Chinese");
        expect(getLanguagePack("en-US").code).toBe("English");
        // 未知语言码始终直接回退到 English，与 Rust 后端保持一致。
        for (const unknown of ["fr-FR", "ko", "unknown-pack", ""]) {
            expect(getLanguagePack(unknown).code).toBe("English");
        }
    });
    it("preserves custom codes, fills absent keys and substitutes literal values", () => {
        expect(translateWithPack(getLanguagePack("pt"), "time.monthsAgo", { count: 1 })).toBe("há 1 mês");
        const custom = { ...LANGUAGE_PACKS[0], code: "ja-JP", translations: {} };
        expect(getLanguagePack(custom.code, [...LANGUAGE_PACKS, custom])).toBe(custom);
        expect(translateWithPack(custom, "settings.language")).toBe("Language");
        expect(translateWithPack(getLanguagePack("ja"), "time.daysAgo", { count: 3 })).toBe("3日前");
    });
    it("shares singular ages, the system label and system resolution", () => {
        const custom = { ...LANGUAGE_PACKS[0], code: "custom", translations: { "time.monthsAgo": "{count} M" } };
        expect(translateWithPack(getLanguagePack("es"), "time.monthsAgo", { count: 1 })).toBe("hace 1 mes");
        expect(translateWithPack(getLanguagePack("pt"), "time.yearsAgo", { count: 1 })).toBe("há 1 ano");
        expect(translateWithPack(getLanguagePack("es"), "time.monthsAgo", { count: 2 })).toBe("Hace 2 meses");
        expect(translateWithPack(getLanguagePack("English"), "time.yearsAgo", { count: 1 })).toBe("1y ago");
        expect(translateWithPack(custom, "time.monthsAgo", { count: 1 })).toBe("1 M");
        expect(nativeKeys["1mo ago"]).toBe("time.monthAgo");
        expect(translateWithPack(getLanguagePack("ja"), "settings.language.system")).toBe("システムに合わせる");
        expect(translateWithPack(getLanguagePack("Chinese"), "settings.language.systemWithCurrent", { language: "简体中文" })).toBe("跟随系统（简体中文）");
        expect(translateWithPack(getLanguagePack("English"), "settings.language.systemWithCurrent", { language: "English" })).toBe("Follow system (English)");
        expect(translateWithPack(getLanguagePack("zh-Hant"), "settings.language.systemWithCurrent", { language: "繁體中文" })).toBe("跟隨系統（繁體中文）");
        expect(translateWithPack(getLanguagePack("es"), "tutorial.debug.mac")).toBe("Probar tutorial de macOS");
        expect(translateWithPack(getLanguagePack("es"), "clipboard.updateInstallingAction")).toBe("Instalando actualización...");
        expect(translateWithPack(getLanguagePack("zh-Hant"), "settings.tabs.general")).toBe("一般");
        expect(translateWithPack(getLanguagePack("zh-Hant"), "tray.quit")).toBe("結束");
        expect(resolvedLanguage("system", "ja")).toBe("ja");
        expect(resolvedLanguage("es", "ja")).toBe("es");
    });
    it("unifies six-language OCR engine names, subtitles, and fixed wording", () => {
        const expected: Record<string, [string, string, string]> = {
            "Chinese": ["Windows 内置模型", "macOS 内置模型", "PP-OCRv5 模型"],
            "zh-Hant": ["Windows 內建模型", "macOS 內建模型", "PP-OCRv5 模型"],
            "English": ["Windows built-in", "macOS built-in", "PP-OCRv5"],
            "ja": ["Windows 内蔵モデル", "macOS 内蔵モデル", "PP-OCRv5 モデル"],
            "es": ["Integrado en Windows", "Integrado en macOS", "PP-OCRv5"],
            "pt": ["Integrado ao Windows", "Integrado ao macOS", "PP-OCRv5"],
        };
        for (const [code, [win, mac, ppocr]] of Object.entries(expected)) {
            const pack = getLanguagePack(code);
            expect(translateWithPack(pack, "ocr.engineWindows"), code).toBe(win);
            expect(translateWithPack(pack, "ocr.engineMac"), code).toBe(mac);
            expect(translateWithPack(pack, "ocr.enginePpocr"), code).toBe(ppocr);
            expect(translateWithPack(pack, "ocr.downloadConfirmDesc"), code).toContain("PP-OCRv5 Mobile");
            expect(translateWithPack(pack, "ocr.downloadConfirmDesc"), code).toContain("26–34 MB");
        }
        expect(translateWithPack(getLanguagePack("es"), "ocr.model_unavailable")).not.toContain("desaparecido");
        expect(translateWithPack(getLanguagePack("es"), "ocr.downloading", { percent: 50 })).toBe("Descargando 50%");
        expect(translateWithPack(getLanguagePack("ja"), "ocr.recognizing")).toBe("テキストを認識中…");
        expect(translateWithPack(getLanguagePack("ja"), "ocr.macUnavailable")).not.toContain("モバイル");
        expect(translateWithPack(getLanguagePack("pt"), "ocr.downloadConfirmTitle")).toBe("Baixar modelo offline PP-OCRv5");
    });
    it("restores the native system choice and responds to language changes", async () => {
        let change!: (event: { payload: string }) => void;
        const bridge = {
            invoke: async (command: string) => command === "get_config"
                ? JSON.stringify({ multilingual: "system", system_language: "zh-Hant" }) : [],
            listen: async (_: string, handler: typeof change) => { change = handler; return vi.fn(); },
        } as unknown as LanguageBridge;
        const { result } = renderHook(() => useLanguage(bridge));
        await waitFor(() => expect(result.current.t("settings.language")).toBe("語言"));
        act(() => change({ payload: "es" }));
        expect(result.current.t("settings.language")).toBe("Idioma");
        act(() => change({ payload: "system" }));
        await waitFor(() => expect(result.current.languageCode).toBe("zh-Hant"));
    });
    it("re-reads the system language when follow system is chosen again", async () => {
        let change!: (event: { payload: string }) => void;
        const systems = ["ja", "es"];
        const invoke = vi.fn(async (command: string) => command === "get_config"
            ? JSON.stringify({ multilingual: "English", system_language: systems.shift() ?? "es" }) : []);
        const bridge = {
            invoke,
            listen: async (_: string, handler: typeof change) => { change = handler; return vi.fn(); },
        } as unknown as LanguageBridge;
        const { result } = renderHook(() => useLanguage(bridge));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_config"));
        await waitFor(() => expect(result.current.languageCode).toBe("English"));
        act(() => change({ payload: "system" }));
        await waitFor(() => expect(result.current.languageCode).toBe("es"));
        act(() => change({ payload: "pt" }));
        expect(result.current.languageCode).toBe("pt");
    });
    it("checks the native labels and shared WebView keys", () => {
        const english = getLanguagePack("English").translations;
        const reference = Object.keys(getLanguagePack("ja").native!).sort();
        const tokens = (text: string) => text.match(/\{\w+\}|⌘[ +]*[A-Z]|Ctrl[ +]*[A-Z]|\n/g)?.sort() ?? [];
        for (const [label, key] of Object.entries(nativeKeys)) {
            expect(english[key]?.toLowerCase(), key).toBe(label.toLowerCase());
        }
        for (const pack of LANGUAGE_PACKS.filter(p => !["Chinese", "English"].includes(p.code))) {
            expect(Object.keys(pack.native!).sort(), pack.code).toEqual(reference);
            for (const [key, value] of Object.entries(pack.native!)) {
                expect(value.trim(), key).not.toBe("");
                expect(tokens(value), key).toEqual(tokens(key));
            }
        }
    });
    for (const pack of LANGUAGE_PACKS) {
        it(`checks exact keys and placeholders for ${pack.code}`, () => {
            const reference = getLanguagePack("English").translations;
            const params = (value: string) => value.match(/\{\w+\}/g)?.sort() ?? [];
            expect(Object.keys(pack.translations).sort()).toEqual(Object.keys(reference).sort());
            for (const [key, value] of Object.entries(pack.translations)) {
                expect(value.trim(), key).not.toBe("");
                expect(params(value), key).toEqual(params(reference[key]));
            }
        });
    }
});
