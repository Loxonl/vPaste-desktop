import { readFileSync } from "node:fs";
import { resolve } from "node:path";

const directory = "src-tauri/native-demo/windows/winui";
const selfTestInclude = '#include "WinUiPanelSelfTests.inc"\n';

// WinUiPanel.cpp pulls its Debug-only DLL self-tests in from WinUiPanelSelfTests.inc.
// Assertions about that self-test coverage read the translation unit with the include inlined.
export function readWinUiPanelWithSelfTests(): string {
    const panel = readFileSync(resolve(directory, "WinUiPanel.cpp"), "utf8");
    if (!panel.includes(selfTestInclude)) throw new Error("WinUiPanel.cpp no longer includes WinUiPanelSelfTests.inc");
    return panel.replace(selfTestInclude, readFileSync(resolve(directory, "WinUiPanelSelfTests.inc"), "utf8"));
}
