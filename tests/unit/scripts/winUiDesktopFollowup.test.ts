import { readFileSync } from "node:fs";
import { expect, it } from "vitest";

const native = "src-tauri/native-demo/windows/winui/";
const panel = readFileSync(native + "WinUiPanel.cpp", "utf8");
const appActions = readFileSync(native + "WinUiAppActions.cpp", "utf8");
const reference = readFileSync("src/clipboard/Clipboard.module.css", "utf8");

it("uses symmetric fixed-tab padding, M1 in-place muted A/F hints, and a 1x16 pinned divider", () => {
    const appearance = readFileSync(native + "WinUiAppearance.h", "utf8");
    const rule = reference.match(/\.alt-tab-hint\s*\{([^}]+)\}/)?.[1];
    expect(rule).toContain("width: 16px");
    expect(rule).toContain("height: 16px");
    expect(rule).toContain("font-weight: 400");
    expect(reference).not.toContain("padding-right: 23px");
    expect(reference).toContain(".header-tabs-divider");
    expect(appearance).toContain('x:Key="VPaste.CategoryShortcutHint"');
    expect(appearance).toContain('x:Key="VPaste.CategoryShortcutHintText" TargetType="TextBlock" BasedOn="{StaticResource VPaste.Secondary}"');
    expect(appearance).toContain('<Setter Property="FontWeight" Value="Normal"/>');
    expect(appearance).toContain('x:Key="VPaste.TabDivider"');
    const hints = panel.slice(panel.indexOf("void UpdateCategoryShortcutHints("), panel.indexOf("void UpdateFilterLabels("));
    expect(hints).toContain('ApplyStyle(hint, L"VPaste.CategoryShortcutHint")');
    expect(hints).toContain('ApplyStyle(label, L"VPaste.CategoryShortcutHintText")');
    expect(hints).toContain("icon.Opacity(visible ? 0.0 : 1.0)");
    expect(hints).toContain("PositionCategoryShortcutHint(root, icon, hint)");
    expect(panel).toContain("TranslateTransform");
    const filterLabels = panel.slice(panel.indexOf("void UpdateFilterLabels("), panel.indexOf("bool RebuildTagFilter("));
    expect(filterLabels).toContain("tab.MinWidth(58);");
    expect(filterLabels).toContain("Thickness{10, 0, 10, 0}");
    expect(panel).toContain('AutomationProperties::SetAutomationId(g_panel.tabDivider, L"filter-tab-divider")');
    expect(panel).toContain("g_panel.tabArea.Children().Append(g_panel.filter)");
    expect(panel).toContain("g_panel.tabArea.Children().Append(g_panel.tabDivider)");
});

it("uses one live WinUI editor for search text rather than a deferred suggestion wrapper", () => {
    expect(panel.match(/<TextBox x:Name="SearchEditor"/g)).toHaveLength(1);
    expect(panel).toContain('g_panel.search = searchGroup.FindName(L"SearchEditor").as<TextBox>()');
    expect(panel).toContain("g_panel.searchLead.Click");
    expect(panel).toContain("g_panel.search.TextChanging(");
    expect(panel).not.toContain("AutoSuggestBox::TextProperty()");
    expect(panel).toContain("g_panel.search.TextCompositionEnded(");
});

it("uses explicit reference toolbar spacing and the Fluent update artwork with InfoBadge", () => {
    expect(reference.match(/\.header-actions\s*\{([^}]+)\}/)?.[1]).toContain("gap: 8px");
    expect(panel).toContain("g_panel.commands.Spacing(8)");
    const cardArtwork = readFileSync(native + "WinUiCardArtwork.h", "utf8");
    expect(cardArtwork).toContain("inline constexpr DualLayerGlyph Update{");
    expect(appActions).toContain("CardArtwork::Update");
    expect(appActions).toContain("InfoBadge updateBadge");
    expect(appActions).toContain('updateBadge.Name(L"UpdateReadyBadge")');
    expect(appActions).not.toContain("HeaderArtwork::SyncRounded");
});

it("bounds offscreen history prefetch and reuses live file icon sources", () => {
    const cardContent = readFileSync(native + "WinUiCardContent.cpp", "utf8");
    expect(panel.includes('CacheLength="0.5"')).toBe(true);
    expect(cardContent.includes("image.Source(SharedFileIcon(icon))")).toBe(true);
});
