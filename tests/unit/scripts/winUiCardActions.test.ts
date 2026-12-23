import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { renderWinUiCardArtworkHeader, validateManifest } from "../../../scripts/generate-winui-card-artwork.mjs";
import { readWinUiPanelWithSelfTests } from "./winUiPanelSource";

describe("WinUI card action wiring", () => {
    const native = "src-tauri/native-demo/windows/winui/";
    it("uses one native presenter for the upward menu and its shortcut row", () => {
        const panel = readWinUiPanelWithSelfTests();
        const start = panel.lastIndexOf("MenuFlyout EnsureCardContextMenu(");
        const menu = panel.slice(start, panel.indexOf("winrt::hstring ItemTypeLabel", start));
        expect(start).toBeGreaterThanOrEqual(0);
        expect(menu).toContain("flyout.AreOpenCloseAnimationsEnabled(false)");
        expect(menu).toContain('winrt::box_value(L"VPaste.CardMenuPresenter")');
        expect(menu).toContain("flyout.Items()");
        expect(menu).not.toMatch(/CommandBarFlyout|AppBarButton|AppBarSeparator|OverflowPopup/);
        expect(menu).not.toMatch(/\b(?:SymbolIcon|FontIcon|CommandGlyph)\b/);
        expect(menu).toContain("FlyoutPlacementMode::TopEdgeAlignedLeft");
        expect(menu).toContain("flyout.ShouldConstrainToRootBounds(false)");
        expect(menu).toMatch(/Append\(pasteItem\)[\s\S]*?AppendCardActions\([\s\S]*?Append\(favoriteItem\)[\s\S]*?Append\(deleteItem\)/);
        expect(menu).toMatch(/items\.Append\(tagSlot\)[\s\S]*?items\.Append\(previewItem\);[\s\S]*?items\.Append\(shortcutSeparator\);\s*items\.Append\(MakeCardShortcutRow\(shortcuts, previewItem\)\)/);
        expect(menu).toMatch(/command == previewItem \|\| command\.Visibility\(\) == Visibility::Collapsed[\s\S]*?command\.Visibility\(Visibility::Collapsed\)/);
        expect(menu).toContain("for (const auto &command : *hidden) command.Visibility(Visibility::Visible)");
        expect(panel).toMatch(/rect\.Y >= secondaryBottom - 1/);
        expect(panel).toContain("popupCount == initialPopups + 1");
        expect(panel).toContain("std::abs(right(f2) - right(space)) <= 1");
    });
    it("keeps card-icons.json valid and strictly synchronized with WinUiCardArtwork.h", () => {
        const manifest = JSON.parse(readFileSync(`${native}icons/card-icons.json`, "utf8"));
        expect(() => validateManifest(manifest)).not.toThrow();
        expect(manifest.schemaVersion).toBe(1);
        expect(manifest.license).toBe("MIT");
        expect(manifest.viewBox).toBe(24);
        const expectedIds = [
            "Paste", "PastePlain", "CopyFolder", "Pin", "PinOff", "Favorite", "RemoveFavorite", "Delete",
            "Preview", "Edit", "ScanText", "Tag", "OpenFolder", "ExportImage", "CopyColor", "Add",
            "Filter", "Update", "OpenMain", "Settings", "Quit",
        ];
        expect(manifest.icons.map((icon: { id: string }) => icon.id)).toEqual(expectedIds);
        for (const icon of manifest.icons) {
            expect(icon.source).toContain("MIT");
            expect(icon.base.trim().length).toBeGreaterThan(0);
            expect(icon.base).toMatch(/^[MmLlHhVvCcSsQqTtAaZz0-9.,+\-\sEe]+$/);
            if (icon.id === "Add") {
                expect(icon.accentRole).toBe("none");
                expect(icon.accent).toBe("");
            } else if (icon.id === "Update") {
                expect(icon.accentRole).toBe("positive-accent");
                expect(icon.accent.trim().length).toBeGreaterThan(0);
                expect(icon.accent).toMatch(/^[MmLlHhVvCcSsQqTtAaZz0-9.,+\-\sEe]+$/);
            } else if (icon.id === "Quit") {
                expect(icon.accentRole).toBe("danger-accent");
                expect(icon.accent.trim().length).toBeGreaterThan(0);
                expect(icon.accent).toMatch(/^[MmLlHhVvCcSsQqTtAaZz0-9.,+\-\sEe]+$/);
            } else {
                expect(icon.accentRole).toBe("action-accent");
                expect(icon.accent.trim().length).toBeGreaterThan(0);
                expect(icon.accent).toMatch(/^[MmLlHhVvCcSsQqTtAaZz0-9.,+\-\sEe]+$/);
            }
        }
        const art = readFileSync(`${native}WinUiCardArtwork.h`, "utf8").replaceAll("\r\n", "\n");
        expect(art).toBe(renderWinUiCardArtworkHeader(manifest));
        expect(art).toContain("struct DualLayerGlyph");
        expect(art).toContain("ic_fluent_star_add_24_regular");
        expect(art).toContain("Copyright (c) 2020 Microsoft Corporation");
        const check = spawnSync(process.execPath, ["scripts/generate-winui-card-artwork.mjs", "--check"], {
            encoding: "utf8",
        });
        expect(check.status, check.stderr || check.stdout).toBe(0);
    });
    it("uses duotone Fluent paths in 16 and 18 DIP slots with four-state and high-contrast fallback", () => {
        const actions = readFileSync(`${native}WinUiCardActions.cpp`, "utf8");
        expect(actions).toContain("MakeCardIcon(glyph, shortcut ? 18.0 : 16.0)");
        expect(actions).toContain("SetCardShortcutIcon(button, artwork)");
        expect(actions).toContain("SetCardMenuItemIcon(item, artwork)");
        expect(actions).toContain("SetCardMenuSubItemIcon(extras.colors, CardArtwork::CopyColor)");
        expect(actions).toContain("BindCardIconAccent(");
        expect(actions).toContain("column.Width({1, GridUnitType::Star})");
        expect(actions).not.toMatch(/\b(?:SymbolIcon|FontIcon|CommandGlyph)\b/);
        const styles = readFileSync(`${native}WinUiAppearance.h`, "utf8");
        for (const brush of [
            'x:Key="VPaste.CardMenuIconAccent"',
            'x:Key="VPaste.CardMenuIconAccentPointerOver"',
            'x:Key="VPaste.CardMenuIconAccentPressed"',
        ]) {
            expect(styles).toContain(brush);
        }
        const start = styles.indexOf('x:Key="VPaste.CardMenuPresenter"');
        const menuStyles = styles.slice(start, styles.indexOf("</ResourceDictionary>", start));
        for (const [name, value] of [["MinWidth", "220"], ["Width", "42"], ["Height", "38"], ["CornerRadius", "4"],
            ["HorizontalAlignment", "Center"], ["Padding", "12,1,12,1"]])
            expect(menuStyles).toContain(`Property="${name}" Value="${value}"`);
        for (const key of ["Foreground", "ForegroundPointerOver", "ForegroundPressed", "ForegroundDisabled",
            "BackgroundPointerOver", "BackgroundPressed"])
            expect(menuStyles).toContain(`{ThemeResource MenuFlyoutItem${key}}`);
        for (const styleKey of ['x:Key="VPaste.CardMenuItem"', 'x:Key="VPaste.CardMenuSubItem"', 'x:Name="AccentBrushHost"']) {
            expect(menuStyles).toContain(styleKey);
        }
        expect(menuStyles).toContain('Target="AccentBrushHost.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundDisabled}"');
        expect(menuStyles).toContain('Target="AccentBrushHost.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundDisabled}"');
        const host = readWinUiPanelWithSelfTests();
        expect(host).toContain("rect.Y >= secondaryBottom - 1");
        expect(host).toContain("rightInset - leftInset");
        expect(host).toContain("SetCardMenuSubItemIcon(tagSlot, CardArtwork::Tag)");
        expect(host).toContain("SetCardMenuItemIcon(createTag, vpaste::winui::CardArtwork::Add)");
        expect(host).toContain("SetCardShortcutIcon(button, pinArtwork(*pinIntent))");
        expect(host).toContain("SetCardShortcutIcon(button, favoriteArtwork(*favoriteIntent))");
    });
    it("dismisses commands before dispatch and describes the icon-only actions to assistive technology", () => {
        const actions = readFileSync(`${native}WinUiCardActions.cpp`, "utf8");
        expect(actions).toMatch(/owner\.Hide\(\);\s*action\(\)/);
        expect(actions).toContain("Automation::Peers::AccessibilityView::Raw");
        expect(actions).toContain("Automation::AutomationProperties::SetName(button, label)");
        expect(actions).toContain("ToolTipService::SetToolTip(button");
        expect(actions).toContain("args.TrySetNewFocusedElement(button)");
        expect(actions).toContain("shortcuts.XYFocusKeyboardNavigation(Input::XYFocusKeyboardNavigationMode::Enabled)");
    });
    it("deletes directly from the menu or an initial Delete keydown and still confirms tab deletion", () => {
        const panel = readFileSync(`${native}WinUiPanel.cpp`, "utf8");
        const menu = panel.slice(panel.indexOf("const auto deleteItem = MakeCardShortcut"), panel.indexOf("shortcuts.Children().Append(deleteItem);"));
        const keyboard = panel.slice(panel.indexOf("bool HandleMainKey("), panel.indexOf("auto result = ResolveMainKey"));
        const deletion = panel.slice(panel.indexOf("void DeleteCard(std::wstring const &hash) {"), panel.indexOf("void EditSelectedItem()"));
        const tabDeletion = panel.slice(panel.indexOf("winrt::fire_and_forget ConfirmDeleteTab(std::wstring id) {"),
            panel.indexOf("bool HistoryRemovalAllowed()"));
        expect(menu).toContain('CardArtwork::Delete, L"Delete"');
        expect(menu).toContain("if (FindCard(target)) DeleteCard(rowHash)");
        expect(keyboard).toContain("if (!input.repeated) DeleteSelectedHistoryCard()");
        expect(keyboard).toContain("!input.blocked && !input.composing");
        expect(keyboard).toContain("!g_queueSelectionMode && input.area == InputArea::History");
        expect(deletion).toContain("QueueHistoryRemoval(hash)");
        expect(deletion).not.toContain("MakeConfirmationDialog");
        expect(tabDeletion).toMatch(/co_await dialog.ShowAsync\(\)[\s\S]*ContentDialogResult::Primary/);
    });
    it("accepts additional history deletion gestures during a delete and uses a non-interactive notice", () => {
        const panel = readFileSync(`${native}WinUiPanel.cpp`, "utf8");
        const eligibility = panel.slice(panel.indexOf("bool HistoryRemovalAllowed() {"),
            panel.indexOf("void UpdateHistoryRemovalUndo()"));
        expect(eligibility).not.toContain("!g_historyRemovalRequest");
        expect(panel).toContain("g_panel.historyRemovalNotice.IsHitTestVisible(false)");
        expect(panel).toContain('SendEditorRequest(L"delete", payload)');
    });
    it("removes the selected card before sending its mutation and reconciles after the burst", () => {
        const panel = readFileSync(`${native}WinUiPanel.cpp`, "utf8");
        const enqueue = panel.slice(panel.indexOf("bool QueueHistoryRemoval("), panel.indexOf("void DeleteCard(std::wstring const &hash) {"));
        expect(enqueue).toMatch(/g_historyRemovalQueue.push_back\(target\);\s*RemoveHistoryRow\([^;]+;\s*SendNextHistoryRemoval\(\);/);
        const reply = panel.slice(panel.indexOf('if (operation == L"delete" || operation == L"undoDelete")'), panel.indexOf('if (operation == L"nativeTrayShow")'));
        expect(reply).not.toContain("RequestHistory(");
        expect(panel).not.toContain("DeferHistoryRemovalReply");
    });
    it("builds the native menu/picker and preserves native auxiliary actions and rich editing", () => {
        const project = readFileSync(`${native}WinUiPanel.vcxproj`, "utf8");
        const build = readFileSync("src-tauri/build.rs", "utf8");
        for (const file of ["WinUiCardActions.cpp", "WinUiCardActions.h", "WinUiCardArtwork.h", "WinUiEditorKeys.h"]) {
            expect(project).toContain(file);
            expect(build).toContain(file);
        }
        expect(build).toContain("icons/card-icons.json");
        const bridge = readFileSync("src-tauri/src/winui_panel.rs", "utf8");
        expect(bridge).toContain('"edit" => editor::open(');
        expect(bridge).toContain('"imageText" => ocr::open(');
        const editor = readFileSync("src-tauri/src/winui_panel/editor.rs", "utf8");
        expect(editor).toContain('"editor.richUnavailable"');
        expect(editor).toContain("crate::open_text_editor_window(");
        expect(bridge).toContain("search::resolve(&query, label)");
        expect(bridge).toContain("hash.clone(), plain_text");
    });
    it("uses an owned OS save dialog without creating a main WebView or touching drag", () => {
        const picker = readFileSync(`${native}WinUiCardActions.cpp`, "utf8");
        for (const token of ["CLSID_FileSaveDialog", "dialog_->Show(owner_)", "FOS_OVERWRITEPROMPT",
            "FOS_STRICTFILETYPES", "modalBegin", "modalEnd", "generation != generation_"])
            expect(picker).toContain(token);
        for (const forbidden of ["WebView", "SetCursor(", "SendInput(", "SetWindowPos(", "DoDragDrop("])
            expect(picker).not.toContain(forbidden);
        const core = readFileSync("src-tauri/src/winui_panel/actions.rs", "utf8");
        for (const helper of ["color_variants", "open_containing_folder", "containing_folder_path",
            "record_text_history", "export_image_item", "reveal_file_in_folder"])
            expect(core).toContain(`${helper}(`);
    });
    it("preserves hit-testable Transparent background on unpinned card pin buttons", () => {
        const panel = readFileSync(`${native}WinUiPanel.cpp`, "utf8");
        const start = panel.indexOf("void StylePinGlyph(");
        const end = panel.indexOf("void UpdatePinButtonVisibility(", start);
        expect(start).toBeGreaterThanOrEqual(0);
        expect(end).toBeGreaterThan(start);
        const stylePinGlyph = panel.slice(start, end);
        expect(stylePinGlyph).not.toContain("pinButton.Background(nullptr)");
        expect(stylePinGlyph).toContain("row.pinButton.ClearValue(Control::BackgroundProperty())");
    });
});
