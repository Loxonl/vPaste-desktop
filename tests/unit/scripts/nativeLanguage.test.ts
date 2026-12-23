import { readFileSync, readdirSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { LANGUAGE_PACKS } from "../../../src/lang";
import chinese from "../../../src/lang/nativeChinese.json";
import chineseMac from "../../../src/lang/nativeChineseMac.json";
import nativeKeys from "../../../src/lang/nativeKeys.json";

const read = (path: string) => readFileSync(path, "utf8");
const load = (directory: string, pattern: RegExp) => Object.fromEntries(readdirSync(directory)
    .filter(file => pattern.test(file)).map(file => [file, read(`${directory}/${file}`)]));
const literal = String.raw`"((?:[^"\\]|\\.)*)"`;
const unescape = (text: string) => text.replaceAll("\\n", "\n").replaceAll('\\"', '"');
const matches = (text: string, pattern: string) => Array.from(text.matchAll(new RegExp(pattern, "g")), match => unescape(match[1]));
const uncomment = (source: string) => source.replace(/^\s*\/\/.*|\s\/\/ .*/gm, "");

// ABI, protocol and developer-only failures stay in English for logs.
const diagnostic = /exports? (?:is|are) missing|bridge version|^(?:Unknown|Unsupported|Invalid (?:stored|history|source|WinUI|clipboard)|Missing) |^invalid WinUI|--dev-mode|Debug preview|Vite|^The WinUI panel has|query was cancelled|view expired|valid Unicode|geometry is unavailable|tray monitor|native test|parent directory|^Native (?:panel|preview|history)|AppKit window|too many|editor is no longer open|closed while opening|requires? the /;
const rust = (paths: string[]) => paths.map(path => uncomment(read(path).split("#[cfg(test)]\nmod tests {")[0]));
const rustFiles = (name: string) => readdirSync(`src-tauri/src/${name}`).filter(file => file.endsWith(".rs") && !file.includes("tests"))
    .map(file => `src-tauri/src/${name}/${file}`);
const errors = (sources: string[]) => sources.flatMap(source => matches(source,
    String.raw`(?:Err\(\s*|ok_or\(\s*|\|\| |"message":|"error":|const (?:INVALID|NAME): &str =)\s*"([^"{}]* [^"{}]*)"`)).filter(label => !diagnostic.test(label));

// The WebView also shows this one unlocalized, so it stays bilingual at the source.
const pasteTargetLost = (file: string) => matches(read(`src-tauri/src/${file}.rs`), String.raw`PASTE_TARGET_LOST: &str =\s*${literal}`);

const tables = (simplified: Record<string, string>): Record<string, Record<string, string>> => Object.fromEntries([
    ["Chinese", simplified],
    ...LANGUAGE_PACKS.filter(pack => pack.native).map(pack => [pack.code, {
        ...pack.native,
        ...Object.fromEntries(Object.entries(nativeKeys).map(([label, key]) => [label, pack.translations[key]])),
    }]),
]);
const shared: Record<string, string> = chinese;
const mac: Record<string, string> = chineseMac;

// The tuner is a debug-only window that has always been Chinese-only.
const cpp = load("src-tauri/native-demo/windows/winui", /^(?!.*(?:Artwork|AcrylicTuner)).*\.(?:cpp|h)$/);
// Self-tests assert the rendered text of both built-in languages.
const product = (source: string) => uncomment(source
    .replace(/#ifdef _DEBUG[\s\S]*?\n#(?:endif|else)/g, debug => /check_hresult\(|\brequire\(/.test(debug) ? "" : debug));
const windowsCode = Object.values(cpp).map(product).join("\n");
const windowsRust = rust(["src-tauri/src/winui_panel.rs", ...rustFiles("winui_panel")]);
const windowsLabels = [
    // Labels reach the lookup directly, through a local table, or as a backend message.
    ...matches(windowsCode, String.raw`(?<![.\w])(?:Text|Localized|FormatLabel)\(\s*L${literal}`),
    ...matches(windowsCode, String.raw`L"([^"]* ago)"`),
    ...matches(windowsCode, String.raw`\bset\(\s*L${literal}`),
    ...matches(windowsCode.match(/TypeOption TypeOptions\[\] = \{([\s\S]*?)\n\};/)?.[1] ?? "", String.raw`, L${literal}\}`),
    ...errors(windowsRust),
    ...pasteTargetLost("windows_paste_focus"),
    ...matches(read("src-tauri/src/app_updater.rs"), String.raw`Err\(${literal}\.into\(\)\)`).filter(label => label.startsWith("Update changed")),
];

const swift = load("src-tauri/native-panel", /\.swift$/);
const swiftCode = Object.values(swift).map(uncomment).join("\n");
const emojiNames = Array.from(swift["NativePanelEmojiPicker.swift"].matchAll(/^    \S+\|([^|\n]+)\|([^|\n]+)$/gm), match => [match[1], match[2]]);
const macRust = rust([...rustFiles("native_panel"), "src-tauri/src/macos_tray/mod.rs"]);
const macLabels = [
    ...matches(swiftCode, String.raw`\b(?:text|local)\(\s*${literal}`),
    ...matches(swiftCode, String.raw`\b(?:text|local)\(\w+ \? ${literal}`),
    ...matches(swiftCode, String.raw`\b(?:text|local)\(\w+ \? "[^"]*" : ${literal}`),
    ...matches(swift["NativePanelContextMenu.swift"].match(/labels: \[String: String\] = \[([\s\S]*?)\n  \]/)?.[1] ?? "", String.raw`: ${literal},`),
    ...matches(swift["NativePanelToolbar.swift"], String.raw`\(${literal}, "", "[\w.]+"\)`),
    ...emojiNames.map(([name]) => name),
    ...matches(macRust.join("\n"), String.raw`translate\(\s*"[\w.]+",\s*${literal}`),
    ...errors(macRust),
    ...pasteTargetLost("main"),
];

describe.each([
    ["WinUI", windowsLabels, tables(shared), 300],
    ["macOS", macLabels, tables({ ...shared, ...mac }), 250],
] as const)("%s language table", (_platform, found, languages, minimum) => {
    const labels = [...new Set(found)].filter(Boolean);
    it("translates every native label in all built-in languages", () => {
        expect(labels.length).toBeGreaterThan(minimum);
        const missing = Object.entries(languages).flatMap(([language, table]) =>
            labels.filter(label => !table[label]?.trim()).map(label => `${language}: ${label}`));
        expect(missing).toEqual([]);
        expect(Object.keys(languages).sort()).toEqual(["Chinese", "es", "ja", "pt", "zh-Hant"]);
    });
    it("keeps keys and placeholders aligned across languages", () => {
        const params = (text: string) => text.match(/\{\w+\}|Ctrl[ +]*[A-Z]|⌘|\n/g)?.sort() ?? [];
        for (const label of Object.keys(languages.Chinese)) {
            for (const [language, table] of Object.entries(languages))
                expect(params(table[label] ?? ""), `${language}: ${label}`).toEqual(params(label));
        }
    });
});

describe("native language choices", () => {
    const cjk = /"[^"\n]*[\u4e00-\u9fff][^"\n]*"/;
    const residue = (sources: Record<string, string>, choice: RegExp, allowed: RegExp) => Object.entries(sources)
        .flatMap(([file, source]) => source.split("\n").filter(line => !allowed.test(line) && (cjk.test(line) || choice.test(line)))
            .map(line => `${file}: ${line.trim()}`));
    it("selects WinUI text only through the shared table", () => {
        // The table selection itself and the host's 0/1 message are the only language choices left.
        expect(residue(Object.fromEntries(Object.entries(cpp).map(([file, source]) => [file, product(source)])),
            /\b\w*english\w*\s*\?|English\(\w+\)\s*\?/, /english \? (?:Translations\{\} : chinese|1 : 0|english : key)/)).toEqual([]);
    });
    it("selects macOS text only through the shared table", () => {
        // Simplified Chinese joins "recent 2 weeks" without spaces; everything else is a lookup.
        expect(residue(Object.fromEntries(Object.entries(swift).map(([file, source]) => [file, uncomment(source)])),
            /\b\w*(?:chinese|english)\w*\s*\?(?!\?)|== "Chinese"/i, /relativeAmount/)).toEqual([]);
    });
    it("keeps bilingual text out of the native Rust bridges", () => {
        expect([...windowsRust, ...macRust].flatMap(source => source.split("\n")).filter(line => cjk.test(line))).toEqual([]);
    });
    it("names tab icons with the same words that search matches", () => {
        expect(emojiNames.length).toBeGreaterThan(100);
        for (const [name, keywords] of emojiNames) expect(mac[name], name).toBe(keywords);
    });
    it("keeps only macOS-specific wording in the macOS table", () => {
        for (const [label, text] of Object.entries(mac)) expect(shared[label], label).not.toBe(text);
    });
});
