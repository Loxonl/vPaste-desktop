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
