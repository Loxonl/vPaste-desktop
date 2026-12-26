import nativeKeys from "../../src/lang/nativeKeys.json";
import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { getLanguagePack, languageForLocales, languageOptions, LANGUAGE_PACKS, mergeExternalLanguagePacks, resolvedLanguage, translateWithPack, useLanguage, type LanguageBridge } from "../../src/lang";

describe("built-in languages", () => {
    it("keeps names independent of the current language", () => {
        expect(languageOptions().map(option => option.label)).toEqual([
            "English", "简体中文", "繁體中文", "日本語", "한국어", "Français", "Deutsch", "Español", "Português",
        ]);
    });
    it("honors scripts before regions and skips unsupported preferences", () => {
        for (const locale of ["zh_TW.UTF-8", "zh-HK", "zh-MO", "zh-Hant-CN"]) {
            expect(languageForLocales(["it", locale, "en"])).toBe("zh-Hant");
        }
        expect(languageForLocales(["zh-Hans-HK"])).toBe("Chinese");
        expect(languageForLocales(["it", "pt_BR"])).toBe("pt");
        expect(languageForLocales(["zha", "eng"])).toBe("English");
        expect(getLanguagePack("zh-CN").code).toBe("Chinese");
        expect(getLanguagePack("en-US").code).toBe("English");
        // 未知语言码始终直接回退到 English，与 Rust 后端保持一致。
        for (const unknown of ["it-IT", "nl", "unknown-pack", ""]) {
            expect(getLanguagePack(unknown).code).toBe("English");
        }
    });
    it.each([
        ["ko", ["ko-KR", "ko_KR.UTF-8", "KO"]],
        ["fr", ["fr-FR", "fr-CA", "fr_CH.UTF-8", "fr-BE"]],
        ["de", ["de-DE", "de-AT", "de_CH.UTF-8@euro", "de-LU"]],
    ])("resolves %s regions and ordered preferences", (code, locales) => {
        for (const locale of locales) {
            expect(languageForLocales(["it-IT", locale, "en-US"])).toBe(code);
            expect(getLanguagePack(locale).code).toBe(code);
            expect(languageForLocales(["ja-JP", locale])).toBe("ja");
        }
    });
    it.each(["ko", "fr", "de"])("restores %s and switches back to the system language", async code => {
        let change!: (event: { payload: string }) => void;
        const bridge = {
            invoke: async (command: string) => command === "get_config"
                ? JSON.stringify({ multilingual: code, system_language: "ja" }) : [],
            listen: async (_: string, handler: typeof change) => { change = handler; return vi.fn(); },
        } as unknown as LanguageBridge;
        const { result } = renderHook(() => useLanguage(bridge));
        await waitFor(() => expect(result.current.languageCode).toBe(code));
        expect(result.current.t("settings.language")).toBe(getLanguagePack(code).translations["settings.language"]);
        act(() => change({ payload: "system" }));
        await waitFor(() => expect(result.current.languageCode).toBe("ja"));
        act(() => change({ payload: code }));
        expect(result.current.languageCode).toBe(code);
        act(() => change({ payload: "unknown-pack" }));
        expect(result.current.languageCode).toBe("English");
    });
    it("keeps built-in order with external overrides and appends custom packs", async () => {
        const bridge = {
            invoke: async (command: string) => command === "get_config"
                ? JSON.stringify({ multilingual: "fr", system_language: "de" })
                : [
                    { code: "custom", name: "Custom", nativeName: "Custom", translations: {} },
                    { code: "fr", name: "Français", nativeName: "Français", translations: { "settings.language": "Langue personnalisée" } },
                ],
            listen: async () => vi.fn(),
        } as unknown as LanguageBridge;
        const { result } = renderHook(() => useLanguage(bridge));
        await waitFor(() => expect(result.current.t("settings.language")).toBe("Langue personnalisée"));
        expect(result.current.languages.map(option => option.value)).toEqual([
            "English", "Chinese", "zh-Hant", "ja", "ko", "fr", "de", "es", "pt", "custom",
        ]);
        expect(result.current.t("common.cancel")).toBe("Annuler");
    });
    it.each([["ko", "ko-KR"], ["fr", "fr-FR"], ["de", "de-DE"]])("uses a valid WinUI pager locale for %s", (code, locale) => {
        expect(getLanguagePack(code).native?.["en-US"]).toBe(locale);
    });
    it("enforces trilingual wording, Korean batchim safety, and French non-breaking punctuation", () => {
        const de = getLanguagePack("de");
        expect(translateWithPack(de, "settings.language.system")).toBe("Systemsprache");
        expect(translateWithPack(de, "settings.theme.system")).toBe("Systemeinstellung");
        expect(translateWithPack(de, "clipboard.pinRemoved")).toBe("Nicht mehr angeheftet");
        expect(translateWithPack(de, "pasteQueue.clear")).toBe("Leeren");
        expect(translateWithPack(de, "pasteQueue.clearFull")).toBe("Warteschlange leeren");
        expect(translateWithPack(de, "time.daysAgo", { count: 3 })).toBe("Vor 3 Tg.");
        expect(de.native?.["Clear filters"]).toBe("Filter aufheben");
        expect(de.native?.["Delete filter"]).toBe("Filter löschen");
        for (const pack of LANGUAGE_PACKS.filter(candidate => candidate.code !== "de")) {
            expect(pack.translations["pasteQueue.clearFull"], pack.code).toBe(pack.translations["pasteQueue.clear"]);
        }

        const merged = mergeExternalLanguagePacks([
            { code: "it", name: "Italiano", translations: { "pasteQueue.clear": "Svuota coda" } },
            { code: "nl", name: "Nederlands", translations: { "common.search": "Zoeken" } },
            { code: "de", name: "Deutsch", translations: { "pasteQueue.clear": "Liste leeren" } },
        ]);
        expect(getLanguagePack("it", merged).translations["pasteQueue.clearFull"]).toBe("Svuota coda");
        expect(Object.prototype.hasOwnProperty.call(getLanguagePack("nl", merged).translations, "pasteQueue.clearFull")).toBe(false);
        expect(getLanguagePack("de", merged).translations["pasteQueue.clearFull"]).toBe("Liste leeren");

        const ko = getLanguagePack("ko");
        expect(translateWithPack(ko, "clipboard.multipleFiles")).toBe("외 여러 파일");
        for (const value of [...Object.values(ko.translations), ...Object.values(ko.native!)]) {
            expect(value).not.toMatch(/\}["”’]?(?:을|를|이|가|은|는|과|와|으로)(?!\()/);
        }

        const fr = getLanguagePack("fr");
        expect(fr.native?.["Failed to create macOS Event Tap"]).toBe("Échec de la création de l’Event Tap macOS");
        expect(fr.native?.["macOS Event Tap stopped or could not recover"]).toBe("L’Event Tap macOS s’est arrêté ou n’a pas pu être rétabli");
        for (const value of [...Object.values(fr.translations), ...Object.values(fr.native!)]) {
            expect(value).not.toMatch(/ [:;?!»]|« /);
            expect(value).not.toMatch(/(?:du|le|Le) Event/);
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
    it("unifies built-in OCR engine names, subtitles, and fixed wording", () => {
        const expected: Record<string, [string, string, string]> = {
            "Chinese": ["Windows 内置模型", "macOS 内置模型", "PP-OCRv5 模型"],
            "zh-Hant": ["Windows 內建模型", "macOS 內建模型", "PP-OCRv5 模型"],
            "English": ["Windows built-in", "macOS built-in", "PP-OCRv5"],
            "ja": ["Windows 内蔵モデル", "macOS 内蔵モデル", "PP-OCRv5 モデル"],
            "es": ["Integrado en Windows", "Integrado en macOS", "PP-OCRv5"],
            "pt": ["Integrado ao Windows", "Integrado ao macOS", "PP-OCRv5"],
            "ko": ["Windows 내장", "macOS 내장", "PP-OCRv5"],
            "fr": ["Intégré à Windows", "Intégré à macOS", "PP-OCRv5"],
            "de": ["In Windows integriert", "In macOS integriert", "PP-OCRv5"],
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
