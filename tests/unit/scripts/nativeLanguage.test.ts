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

// 扫描 Rust 后端面向用户的 translate / translate_current / 窗口标题键，确保 6 语言全部覆盖。
const rustLocalizedSources = [
    "src-tauri/src/main.rs",
    "src-tauri/src/paste_queue.rs",
    "src-tauri/src/clipboard/mod.rs",
    "src-tauri/src/clipboard/native_removal.rs",
    "src-tauri/src/clipboard/windows/listen.rs",
    "src-tauri/src/clipboard_budget.rs",
    "src-tauri/src/image_export.rs",
    "src-tauri/src/windows_main_shortcut.rs",
    "src-tauri/src/windows_paste_focus.rs",
];
const stripRustTests = (source: string) => {
    const lines = uncomment(source).split(/\r?\n/);
    const out: string[] = [];
    let inTest = false;
    let depth = 0;
    for (const line of lines) {
        const trimmed = line.trim();
        if (trimmed.startsWith("#[cfg(test)]") || trimmed.startsWith("#[cfg(all(test,")) {
            inTest = true;
            depth = 0;
            continue;
        }
        if (inTest) {
            for (const ch of line) {
                if (ch === "{") depth++;
                else if (ch === "}") depth--;
            }
            if (depth <= 0 && trimmed.includes("}")) inTest = false;
            continue;
        }
        out.push(line);
    }
    return out.join("\n");
};
const backendProdSources = Object.fromEntries(rustLocalizedSources.map(file => [file, stripRustTests(read(file))]));
const backendLabels = Object.values(backendProdSources).flatMap(source => [
    ...matches(source, String.raw`language::translate(?:_current)?(?:_with)?\(\s*(?:[^,"]+,\s*)?${literal}`),
    ...matches(source, String.raw`\(\s*"(?:config|clipboardPreview|changelog|onboardingPermission|trayMenu|emojiPicker|tabEditor|pasteQueue)",\s*${literal}\)`),
    ...matches(source, String.raw`(?:const\s+(?:LIMIT_ERROR_KEY|CAPTURE_LIMIT_ERROR_KEY)\s*:\s*&str\s*=\s*)${literal}`),
    ...matches(source, String.raw`parse_optional_shortcut\([^,]+,\s*${literal}\)`),
]);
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
    ...backendLabels,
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
        expect(Object.keys(languages).sort()).toEqual(["Chinese", "de", "es", "fr", "ja", "ko", "pt", "zh-Hant"]);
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
        // 移除所有二元语言判断后，macOS 原生代码仅允许通过共享查表获取译文。
        expect(residue(Object.fromEntries(Object.entries(swift).map(([file, source]) => [file, uncomment(source)])),
            /\b\w*(?:chinese|english)\w*\s*\?(?!\?)|== "Chinese"/i, /(?!)/)).toEqual([]);
    });
    it("keeps bilingual text out of the native Rust bridges", () => {
        expect([...windowsRust, ...macRust].flatMap(source => source.split("\n")).filter(line => cjk.test(line))).toEqual([]);
    });
    it("keeps hardcoded Chinese user-facing errors out of Rust backend modules", () => {
        // 仅允许日志宏、旧历史查询兼容字面量（个人收藏）及剪贴板占位符识别词（文件/文件夹）与安全限制兼容关键字。
        const allowed = /(?:info!|warn!|error!|debug!|trace!|eprintln!)\(|"个人收藏"|"文件"\s*\|\s*"File"|"安全大小限制"|vPaste 测试间|测试间只在带 --dev-mode/;
        const leaks = Object.entries(backendProdSources).flatMap(([file, source]) =>
            source.split(/\r?\n/)
                .filter(line => cjk.test(line) && !allowed.test(line))
                .map(line => `${file}: ${line.trim()}`),
        );
        expect(leaks).toEqual([]);
    });
    it("runs Rust and macOS checks in CI when src/lang changes", () => {
        const prChecks = read(".github/workflows/pr-checks.yml");
        expect(prChecks).toContain("src/lang/*) code=true; rust=true ;;");
        expect(prChecks.indexOf("src/lang/*)")).toBeLessThan(prChecks.indexOf("src/*|tests/*"));
        expect(prChecks).toContain("run: npm run check:languages");
    });
    it("names tab icons with the same words that search matches", () => {
        expect(emojiNames.length).toBeGreaterThan(100);
        for (const [name, keywords] of emojiNames) expect(mac[name], name).toBe(keywords);
    });
    it("keeps only macOS-specific wording in the macOS table", () => {
        for (const [label, text] of Object.entries(mac)) expect(shared[label], label).not.toBe(text);
    });
});
