import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { readWinUiPanelWithSelfTests } from "./winUiPanelSource";

const native = (name: string) => readFileSync(resolve("src-tauri/native-demo/windows/winui", name), "utf8");
const contains = (source: string, token: string) => expect(source.includes(token), token).toBe(true);

describe("WinUI complete native presentation", () => {
    it("drives both tab indicator edges from one interruptible Composition animation", () => {
        const indicator = native("WinUiTabIndicator.h");
        contains(indicator, "CreateVector2KeyFrameAnimation()");
        contains(indicator, "this.StartingValue");
        contains(indicator, 'line.StartAnimation(L"Offset"');
        contains(indicator, 'line.StartAnimation(L"Size"');
        expect(indicator).not.toContain("SelectionSpring");
    });

    it("uses native search animations and gives settings and tag commands a shared hover scale", () => {
        const panel = native("WinUiPanel.cpp");
        const tags = native("WinUiTagManager.cpp");
        for (const [source, visual] of [
            [panel, "AnimatedSettingsVisualSource"], [panel, "AnimatedFindVisualSource"],
            [tags, "AnimatedBackVisualSource"], [tags, "AnimatedAcceptVisualSource"],
        ]) contains(source, visual);
        const motion = native("WinUiIconMotion.h");
        contains(motion, "FallbackIconSource(");
        contains(motion, "NativeAnimationsEnabled()");
        contains(motion, "else if (!scaleHost &&");
        contains(motion, "scaleHost.Children().Append(icon)");
        contains(motion, 'interaction == IconInteraction::Pressed) state = L"Pressed"');
        contains(motion, "interaction == IconInteraction::Pressed ? IconInteraction::Normal : interaction");
        contains(panel, "BindAnimatedIcon(g_panel.settings, vpaste::winui::AnimatedIconHover::Scale)");
        const search = panel.slice(panel.indexOf("AnimatedFindVisualSource{}"), panel.indexOf("g_panel.searchButton.Click("));
        contains(search, "BindAnimatedIcon(button);");
        for (const button of ["closeButton", "save"])
            contains(tags, "BindAnimatedIcon(" + button + ", AnimatedIconHover::Scale)");
        for (const marker of ["NormalToPressed_Start", "NormalToPressed_End", "PressedToNormal_Start", "PressedToNormal_End"])
            contains(tags, 'L"' + marker + '"');
    });

    it("binds icon-only actions and tracks the current glyph when the artwork changes", () => {
        const panel = native("WinUiPanel.cpp");
        const tags = native("WinUiTagManager.cpp");
        for (const button of ["queueOpen", "addTag", "undoDelete", "cancelSelection"])
            contains(panel, "BindIconMotion(g_panel." + button + ")");
        for (const button of ["favoriteButton", "retryDetails"]) contains(panel, "BindIconMotion(" + button + ")");
        for (const button of ["rename", "cancel", "remove"]) contains(tags, "BindIconMotion(" + button + ")");
        const queue = native("WinUiQueueView.cpp");
        for (const button of ["undoRemoval", "reverse", "clear", "closeButton", "remove"])
            contains(queue, "BindIconMotion(" + button + ")");
        contains(queue, "BindIconMotion(undo, undoGlyph)");
        const card = native("WinUiCardActions.cpp");
        const shortcut = card.slice(card.indexOf("Button MakeCardShortcut("), card.indexOf("MenuFlyoutItem MakeCardShortcutRow("));
        contains(shortcut, "BindIconMotion(button)");
        contains(panel, "SetCardShortcutIcon(button, favoriteArtwork(*favoriteIntent));");
        const motion = native("WinUiIconMotion.h");
        contains(motion, "ContentControl::ContentProperty()");
        contains(motion, "resolveGlyph(current)) SetGlyphInteraction(glyph, interaction)");
        contains(motion, "{1.08f, 1.08f, 1}");
        contains(motion, "{0.92f, 0.92f, 1}");
    });

    it("uses the shipping WebView composition rather than a generic Windows card", () => {
        const panel = native("WinUiPanel.cpp");
        contains(panel, "constexpr double kCardHeaderHeight = 48");
        contains(panel, "constexpr double kCardRadius = 14");
        contains(panel, "sourceIcon.Width(54)");
        contains(panel, "titleBlock.Children().Append(timeText)");
        contains(panel, 'ApplyCardHeaderText(row.type, row.time, contrast)');
        contains(panel, 'ApplyStyle(title, contrast ? L"VPaste.ContrastCardTitle" : L"VPaste.CardTitle")');
        contains(panel, '<Button x:Name="SearchTrigger" Style="{StaticResource VPaste.SearchTrigger}"');
        contains(native("WinUiAppearance.h"), 'Value="{ThemeResource CircleElevationBorderBrush}"');
        contains(panel, "tagChip.Margin(Thickness{10, 38, 10, 0})");
    });
    it("keeps only the shipping header and the two tag-creation entries", () => {
        const panel = native("WinUiPanel.cpp");
        const labels = panel.slice(panel.indexOf("void UpdateFilterLabels()"), panel.indexOf("void RebuildDynamicTabs()"));
        contains(labels, "item.Visibility(index < 2 ? Visibility::Visible : Visibility::Collapsed)");
        expect(panel).not.toContain("tagFilterButton");
        const addMenu = panel.slice(panel.indexOf("MenuFlyout addMenu;"), panel.indexOf("g_panel.addTag.Flyout(addMenu);"));
        expect(addMenu.match(/MenuFlyoutItem /g)).toHaveLength(2);
        contains(addMenu, "ShowFilterEditor(draft)");
        contains(addMenu, "ShowRecordTagEditor()");
        const reference = readFileSync(resolve("src/clipboard/ClipboardOverlays.tsx"), "utf8");
        const referenceChoices = reference.slice(reference.indexOf("export function TagCreateChoicePopover"), reference.indexOf("type ClipboardContextMenusProps"));
        expect(referenceChoices.match(/<InlineMenuItem\b/g)).toHaveLength(2);
    });
    it("uses the rounded card surface instead of duplicate ListView selection chrome", () => {
        const panel = native("WinUiPanel.cpp");
        contains(panel, "ApplyCardPresenterChrome(");
        contains(panel, "ApplyCardPresenterChrome(container, contrast)");
        contains(panel, "SelectionIndicatorVisualEnabled(contrast)");
        contains(panel, "SelectionCheckMarkVisualEnabled(true)");
        const appearance = native("WinUiAppearance.h");
        contains(appearance, '<Setter Property="BorderThickness" Value="2"/>');
    });
    it("shares theme-aware Fluent surfaces, type icons and text hierarchy", () => {
        const appearance = native("WinUiAppearance.h");
        contains(appearance, "InstallAppearanceResources(");
        contains(appearance, "{ThemeResource TextFillColorPrimaryBrush}");
        contains(appearance, "{ThemeResource ControlStrokeColorDefaultBrush}");
        contains(appearance, "TypeGlyph(");
        for (const name of ["WinUiPanel.cpp", "WinUiQueueView.cpp", "WinUiTagManager.cpp"]) {
            contains(native(name), "ApplyStyle(");
        }
    });

    it("does not mistake aggregate WinRT geometry for uniform XAML shorthand", () => {
        for (const file of ["WinUiPanel.cpp", "WinUiQueueView.cpp", "WinUiTagManager.cpp", "WinUiAppearance.h"]) {
            expect(native(file).match(/\b(?:Thickness|CornerRadius)\{(?!0\})[^,{}]+\}/g), file).toBeNull();
        }
    });

    it("presents different clipboard content without changing the shared bridge", () => {
        const panel = readWinUiPanelWithSelfTests();
        contains(panel, "UpdateCardContent(");
        contains(panel, "FormatCardTime(");
        contains(panel, "colorSwatch");
        contains(panel, "KeyboardAcceleratorTextOverride");
        contains(panel, "ToggleMenuFlyoutItem tagOption");
    });

    it("loads stored source icons and colors through the existing lazy card request", () => {
        const bridge = readFileSync(resolve("src-tauri/src/winui_panel.rs"), "utf8");
        contains(bridge, '"appIconPath": source_icon');
        contains(bridge, "crate::clipboard::color::parse_color(input)");
        contains(native("WinUiPanel.cpp"), 'GetNamedString(L"appIconPath"');
        contains(native("WinUiPanel.cpp"), 'GetNamedString(L"titleColor"');
        contains(native("WinUiPanel.cpp"), 'GetNamedValue(L"swatchColor"');
    });

    it("provides loading, filtered-empty and error recovery states", () => {
        const panel = native("WinUiPanel.cpp");
        contains(panel, "UpdateHistoryState(");
        contains(panel, "g_panel.loading.IsIndeterminate(true)");
        contains(panel, "g_panel.resetFilters");
        contains(panel, "g_panel.retry");
        contains(panel, "g_panel.cancelSelection");
        contains(panel, "ShowFeedback(");
        contains(panel, "InfoBarSeverity::Success");
        contains(panel, "InfoBarSeverity::Error");
    });

    it("releases every new XAML owner on the UI thread before COM shutdown", () => {
        const panel = readWinUiPanelWithSelfTests();
        const cleanup = panel.slice(panel.indexOf("// Release UI objects on their STA"), panel.indexOf("CoUninitialize();"));
        for (const owner of ["loading", "emptyState", "resetFilters", "retry", "cancelSelection", "deletionDialog", "feedback", "filterStrip", "customTabs", "addTag"]) {
            contains(cleanup, `g_panel.${owner} = nullptr;`);
        }
        contains(cleanup, "g_panel.queueWindow.reset();");
        expect(panel.includes("TryEnqueue([completion]() -> winrt::fire_and_forget")).toBe(false);
        contains(panel, "RunNativePresentationRegression(completion, files)");
    });

    it("finishes management context and feedback with native primitives", () => {
        const queue = native("WinUiQueueView.cpp");
        const tags = native("WinUiTagManager.cpp");
        contains(queue, "TypeLabel(item.itemType)");
        contains(queue, 'GridLength{34, GridUnitType::Pixel}');
        contains(queue, "InfoBar feedback");
        contains(tags, "InfoBar feedback");
        contains(tags, "TextBlock count");
        contains(tags, "EmptyState(");
    });

    it("hides the link media placeholder when linkAutoPreview is disabled and reloads thumbnails on re-enable", () => {
        const panel = native("WinUiPanel.cpp");
        const behavior = readFileSync(resolve("src-tauri/src/winui_panel/behavior.rs"), "utf8");
        contains(behavior, '"linkAutoPreview":config.link_auto_preview');
        contains(panel, 'next.linkAutoPreview = data.GetNamedBoolean(L"linkAutoPreview", true);');
        contains(panel, 'const bool showLinkMedia = row.itemType == L"Link" && g_behavior.linkAutoPreview;');
        contains(panel, 'const bool compactLink = row.itemType == L"Link" && !g_behavior.linkAutoPreview;');

        // 切回开启态时必须重新请求已加载链接卡片详情以恢复缩略图，且能覆盖在途旧请求
        const applyBehavior = panel.slice(panel.indexOf("void ApplyBehavior("), panel.indexOf("void DismissFeedback("));
        contains(applyBehavior, "RequestCardDetails(g_hashes[index], true, true)");
        contains(applyBehavior, "++g_visibleLinkPreviewSession;");
        contains(panel, "if (visible) ScheduleVisibleLinkPreviewSync();");

        // 关闭态下迟到的 Bitmap 回调（含失败分支）和媒体错误不得污染卡片
        const completeBitmap = panel.slice(panel.indexOf("void CompleteCardBitmap("), panel.indexOf("void HighlightCard("));
        expect(completeBitmap.indexOf('row->itemType == L"Link" && !g_behavior.linkAutoPreview'))
            .toBeLessThan(completeBitmap.indexOf("if (loaded)"));
        contains(panel, 'const bool allowMedia = row.itemType != L"Link" || g_behavior.linkAutoPreview;');
    });
});
