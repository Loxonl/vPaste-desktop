import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { error } from "@tauri-apps/plugin-log";
import { useEffect, useMemo, useState } from "react";
import enUS from "./locales/en-US";
import zhCN from "./locales/zh-CN";
import traditional from "./locales/zh-Hant.json";
import japanese from "./locales/ja.json";
import spanish from "./locales/es.json";
import portuguese from "./locales/pt.json";
import korean from "./locales/ko.json";
import french from "./locales/fr.json";
import german from "./locales/de.json";
import type { LanguageCode, LanguagePack } from "./types";

export const LANGUAGE_PACKS: LanguagePack[] = [enUS, zhCN, traditional, japanese, korean, french, german, spanish, portuguese];
export const FALLBACK_LANGUAGE = "English";

export function localeCode(locale = "") {
    const [primary, ...parts] = locale.trim().toLowerCase().split(/[.@]/)[0].split(/[-_]/);
    if (primary === "zh") {
        const traditional = parts.includes("hant") ||
            (!parts.includes("hans") && parts.some(part => ["tw", "hk", "mo"].includes(part)));
        return traditional ? "zh-Hant" : "Chinese";
    }
    if (primary === "en") return FALLBACK_LANGUAGE;
    return LANGUAGE_PACKS.find(pack => pack.code === primary)?.code;
}

export function resolvedLanguage(language?: LanguageCode,systemLanguage?: LanguageCode) {
    return language === "system" ? systemLanguage : language;
}

export function languageForLocales(locales: readonly string[]) {
    return locales.map(localeCode).find(Boolean) || FALLBACK_LANGUAGE;
}

export const DEFAULT_LANGUAGE = languageForLocales(typeof navigator === "undefined" ? []
    : navigator.languages?.length ? navigator.languages : [navigator.language]);

export interface LanguageBridge {
    invoke: typeof invoke;
    listen: typeof listen;
}

const tauriLanguageBridge: LanguageBridge = { invoke, listen };

type ExternalLanguagePack = {
    code: string;
    name: string;
    native_name?: string;
    nativeName?: string;
    translations: Record<string, string>;
};

function normalizeExternalPack(pack: ExternalLanguagePack): LanguagePack {
    return {
        code: pack.code,
        name: pack.name || pack.code,
        nativeName: pack.nativeName || pack.native_name || pack.name || pack.code,
        translations: pack.translations || {},
    };
}

export function mergeExternalLanguagePacks(
    externalPacks: readonly ExternalLanguagePack[],
    builtInPacks: readonly LanguagePack[] = LANGUAGE_PACKS,
): LanguagePack[] {
    const merged = new Map(builtInPacks.map(pack => [pack.code, pack]));
    externalPacks.map(normalizeExternalPack).forEach(pack => {
        const builtIn = merged.get(pack.code);
        const translations = {
            ...(builtIn?.translations || {}),
            ...pack.translations,
        };
        if (
            Object.prototype.hasOwnProperty.call(pack.translations, "pasteQueue.clear")
            && !Object.prototype.hasOwnProperty.call(pack.translations, "pasteQueue.clearFull")
        ) {
            translations["pasteQueue.clearFull"] = pack.translations["pasteQueue.clear"];
        }
        merged.set(pack.code, {
            ...builtIn,
            ...pack,
            translations,
        });
    });
    return Array.from(merged.values());
}

function packMap(packs: LanguagePack[]) {
    return new Map(packs.map(pack => [pack.code, pack]));
}

export function getLanguagePack(code?: LanguageCode | null, packs: LanguagePack[] = LANGUAGE_PACKS): LanguagePack {
    const map = packMap(packs);
    // 未知语言码与 Rust 后端保持一致，直接回退到 English，避免前后端回退语言分歧。
    return map.get(code || "") || map.get(localeCode(code || "") || "") || map.get(FALLBACK_LANGUAGE) || packs[0] || enUS;
}

export function languageOptions(packs: LanguagePack[] = LANGUAGE_PACKS) {
    return packs.map(pack => ({
        value: pack.code,
        label: pack.nativeName,
    }));
}

const SINGULAR_AGES: Record<string, string> = { "time.monthsAgo": "time.monthAgo", "time.yearsAgo": "time.yearAgo" };

export function translateWithPack(
    pack: LanguagePack,
    key: string,
    params: Record<string, string | number> = {},
): string {
    // Native panels read the same singular labels through nativeKeys.json.
    const singular = params.count === 1 ? SINGULAR_AGES[key] : undefined;
    if (singular && pack.translations[singular]) return pack.translations[singular];
    const fallback = getLanguagePack(FALLBACK_LANGUAGE);
    const template = pack.translations[key] || fallback.translations[key] || key;
    return Object.entries(params).reduce(
        (text, [param, value]) => text.split(`{${param}}`).join(String(value)),
        template,
    );
}

export function useLanguage(bridge: LanguageBridge = tauriLanguageBridge) {
    const [systemLanguage, setSystemLanguage] = useState(DEFAULT_LANGUAGE);
    const [configuredLanguageCode, setLanguageCode] = useState(DEFAULT_LANGUAGE);
    const [previewLanguageCode, setPreviewLanguageCode] = useState<LanguageCode | null>(null);
    const [packs, setPacks] = useState<LanguagePack[]>(LANGUAGE_PACKS);

    useEffect(() => {
        let changes = 0;
        const unlistenLanguageChanged = bridge.listen<string>("language-changed", event => {
            const code = event.payload || DEFAULT_LANGUAGE;
            const change = ++changes;
            if (code !== "system") return setLanguageCode(code);
            // The OS language may have changed since mount; native panels resolve it on every save.
            bridge.invoke<string>("get_config", { skipAutostartRefresh: true })
                .then(config => JSON.parse(config).system_language as string | undefined)
                .catch(e => { error(`Failed to refresh system language: ${e}`); return undefined; })
                .then(system => {
                    if (change !== changes) return;
                    if (system) setSystemLanguage(system);
                    setLanguageCode(code);
                });
        });

        bridge.invoke<ExternalLanguagePack[]>("list_language_packs")
            .then(externalPacks => {
                setPacks(mergeExternalLanguagePacks(externalPacks));
            })
            .catch(e => error(`Failed to load language packs: ${e}`));

        bridge.invoke<string>("get_config")
            .then(config => {
                const parsed = JSON.parse(config);
                setSystemLanguage(parsed.system_language || DEFAULT_LANGUAGE);
                if (!changes) setLanguageCode(parsed.multilingual || DEFAULT_LANGUAGE);
            })
            .catch(e => error(`Failed to load language config: ${e}`));

        return () => {
            unlistenLanguageChanged.then(fn => fn()).catch(e => error(`Failed to unlisten language change: ${e}`));
        };
    }, [bridge]);

    const selected = previewLanguageCode || configuredLanguageCode;
    const resolved = resolvedLanguage(selected, systemLanguage);
    const pack = useMemo(() => getLanguagePack(resolved, packs), [resolved, packs]);
    const languageCode = pack.code;
    const t = useMemo(
        () => (key: string, params?: Record<string, string | number>) => translateWithPack(pack, key, params),
        [pack],
    );

    return {
        languageCode,
        systemLanguage,
        setLanguageCode,
        setPreviewLanguageCode,
        pack,
        t,
        languages: languageOptions(packs),
    };
}

export function formatRelativeTime(timestamp: number, t: (key: string, params?: Record<string, string | number>) => string): string {
    const now = new Date();
    const gmtTimestamp = Date.UTC(
        now.getUTCFullYear(),
        now.getUTCMonth(),
        now.getUTCDate(),
        now.getUTCHours(),
        now.getUTCMinutes(),
        now.getUTCSeconds(),
        now.getUTCMilliseconds(),
    );

    const diff = gmtTimestamp - timestamp;
    const seconds = Math.floor(diff / 1000);
    const minutes = Math.floor(seconds / 60);
    const hours = Math.floor(minutes / 60);
    const days = Math.floor(hours / 24);
    const months = Math.floor(days / 30);
    const years = Math.floor(days / 365);

    if (seconds < 10) return t("time.justNow");
    if (seconds < 60) return t("time.secondsAgo", { count: seconds });
    if (minutes < 60) return t("time.minutesAgo", { count: minutes });
    if (hours < 24) return t("time.hoursAgo", { count: hours });
    if (days < 30) return t("time.daysAgo", { count: days });
    if (months < 12) return t("time.monthsAgo", { count: months });
    return t("time.yearsAgo", { count: years });
}
