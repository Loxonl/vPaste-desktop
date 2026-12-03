import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

describe("WinUI card action wiring", () => {
    const native = "src-tauri/native-demo/windows/winui/";
    it("uses one native presenter for the upward menu and its shortcut row", () => {
        const panel = readFileSync(`${native}WinUiPanel.cpp`, "utf8");
        const start = panel.lastIndexOf("MenuFlyout EnsureCardContextMenu(");
        const menu = panel.slice(start, panel.indexOf("winrt::hstring ItemTypeLabel", start));
        expect(start).toBeGreaterThanOrEqual(0);
        expect(menu).toContain("flyout.AreOpenCloseAnimationsEnabled(false)");
        expect(menu).toContain('winrt::box_value(L"VPaste.CardMenuPresenter")');
        expect(menu).toContain("flyout.Items()");
        expect(menu).not.toMatch(/CommandBarFlyout|AppBarButton|AppBarSeparator|OverflowPopup/);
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
    it("uses Fluent paths in 16 and 18 DIP slots and centers compact targets in equal columns", () => {
        const actions = readFileSync(`${native}WinUiCardActions.cpp`, "utf8");
        expect(actions).toContain("HeaderIconMetrics{shortcut ? 18.0 : 16.0");
        expect(actions).toContain("button.Content(CardMenuIcon(artwork, true))");
        expect(actions).toContain("item.Icon(CardMenuIcon(artwork))");
        expect(actions).toContain("column.Width({1, GridUnitType::Star})");
        expect(actions).not.toMatch(/\b(?:SymbolIcon|FontIcon|CommandGlyph)\b/);
        const styles = readFileSync(`${native}WinUiAppearance.h`, "utf8");
        const start = styles.indexOf('x:Key="VPaste.CardMenuPresenter"');
        const menuStyles = styles.slice(start, styles.indexOf("</ResourceDictionary>", start));
        for (const [name, value] of [["MinWidth", "220"], ["Width", "42"], ["Height", "38"], ["CornerRadius", "4"],
            ["HorizontalAlignment", "Center"], ["Padding", "12,1,12,1"]])
            expect(menuStyles).toContain(`Property="${name}" Value="${value}"`);
        for (const key of ["Foreground", "ForegroundPointerOver", "ForegroundPressed", "ForegroundDisabled",
            "BackgroundPointerOver", "BackgroundPressed"])
            expect(menuStyles).toContain(`{ThemeResource MenuFlyoutItem${key}}`);
        const host = readFileSync(`${native}WinUiPanel.cpp`, "utf8");
        expect(host).toContain("rect.Y >= secondaryBottom - 1");
        expect(host).toContain("rightInset - leftInset");
        const art = readFileSync(`${native}WinUiCardArtwork.h`, "utf8");
        for (const icon of ["star", "star_off", "delete", "eye", "edit", "scan_text", "tag", "folder_open", "arrow_download", "color", "folder_link", "add"])
            expect(art).toContain(`ic_fluent_${icon}_24_regular.svg`);
        expect(art).toContain("Copyright (c) 2020 Microsoft Corporation");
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
        const keyboard = panel.slice(panel.indexOf("bool HandleMainKey("), panel.indexOf("const auto result = ResolveMainKey"));
        const deletion = panel.slice(panel.indexOf("void DeleteCard(std::wstring const &hash) {"), panel.indexOf("void EditSelectedItem()"));
        const tabDeletion = panel.slice(panel.indexOf("winrt::fire_and_forget ConfirmDeleteTab(std::wstring id) {"),
            panel.indexOf("bool HistoryRemovalAllowed()"));
        expect(menu).toContain('CardArtwork::Delete, L"Delete"');
        expect(menu).toContain("if (FindCard(target)) DeleteCard(rowHash)");
        expect(keyboard).toContain("if (!input.repeated) DeleteCard(g_selectedHash)");
        expect(keyboard).toContain("!input.blocked && !input.composing");
        expect(keyboard).toContain("!g_queueSelectionMode && input.area == InputArea::History");
        expect(deletion).toContain('SendRequest(L"delete", hash)');
        expect(deletion).not.toContain("MakeConfirmationDialog");
        expect(tabDeletion).toMatch(/co_await dialog.ShowAsync\(\)[\s\S]*ContentDialogResult::Primary/);
    });
    it("builds the native menu/picker and preserves native auxiliary actions and rich editing", () => {
        const project = readFileSync(`${native}WinUiPanel.vcxproj`, "utf8");
        const build = readFileSync("src-tauri/build.rs", "utf8");
        for (const file of ["WinUiCardActions.cpp", "WinUiCardActions.h", "WinUiCardArtwork.h", "WinUiEditorKeys.h"]) {
            expect(project).toContain(file);
            expect(build).toContain(file);
        }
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
});
