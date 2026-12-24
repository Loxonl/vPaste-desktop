import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const directory = "src-tauri/native-demo/windows/winui/";
const files = readdirSync(directory).filter(file => /\.(?:cpp|h|rc)$/.test(file));
// Fragments #included into a translation unit (for example the panel self-tests).
const includedFragments = readdirSync(directory).filter(file => file.endsWith(".inc"));
const project = readFileSync(`${directory}WinUiPanel.vcxproj`, "utf8");
// Headers that only one translation unit includes and that predate the IDE listing.
const unlistedHeaders = ["WinUiCardPreview.h", "WinUiOnboarding.h"];
const stripComments = (source: string) => source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");

describe("WinUI project sources", () => {
    it("lists every native source, header and resource in the MSBuild project", () => {
        const item = (file: string) => file.endsWith(".cpp") ? "ClCompile" : file.endsWith(".rc") ? "ResourceCompile" : "ClInclude";
        const missing = files
            .filter(file => !unlistedHeaders.includes(file))
            .filter(file => !project.includes(`<${item(file)} Include="${file}" />`));
        expect(missing).toEqual([]);
        for (const header of unlistedHeaders) expect(files).toContain(header);
    });

    it("rebuilds the Cargo WinUI step when any tracked native file changes", () => {
        const build = readFileSync("src-tauri/build.rs", "utf8");
        const tracker = build.slice(build.indexOf("fn rerun_if_winui_sources_change()"));
        expect(build).toContain("    rerun_if_winui_sources_change();\n");
        expect(tracker).toContain('const ROOT: &str = "native-demo/windows/winui";');
        expect(tracker).toContain('const OUTPUT_DIRS: &[&str] = &["obj", "x64", "WinUiPanel"];');
    });

    it("never animates through GetElementVisual outside the tab indicator", () => {
        // Mixing composition visuals with XAML Translation breaks hit testing and
        // shadows. Only the tab indicator owns a composition visual.
        const allowed = ["WinUiTabIndicator.h"];
        const offenders = [...files, ...includedFragments]
            .filter(file => !allowed.includes(file))
            .filter(file => /GetElementVisual\s*\(/.test(stripComments(readFileSync(directory + file, "utf8"))));
        expect(offenders).toEqual([]);
        expect(stripComments(readFileSync(`${directory}WinUiTabIndicator.h`, "utf8"))).toMatch(/GetElementVisual\s*\(/);
    });
});
