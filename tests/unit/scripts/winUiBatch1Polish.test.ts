import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import chinese from "../../../src/lang/nativeChinese.json";

const native = (name: string) => readFileSync(resolve("src-tauri/native-demo/windows/winui", name), "utf8");

describe("WinUI Batch 1 polish contracts", () => {
    it("unifies custom tab context menu and add-tag menu presenter, Fluent duotone icons, and separator", () => {
        const panel = native("WinUiPanel.cpp");
        const appearance = native("WinUiAppearance.h");
        expect(appearance).toContain('x:Key="VPaste.CompactMenuPresenter"');
        expect(appearance).toContain('x:Key="VPaste.CardMenuSeparator"');

        const tabMenuStart = panel.indexOf("void RebuildDynamicTabs()");
        const tabMenuEnd = panel.indexOf("void ApplyFilters(", tabMenuStart);
        const tabMenu = panel.slice(tabMenuStart, tabMenuEnd);
        expect(tabMenu).toContain('winrt::box_value(L"VPaste.CompactMenuPresenter")');
        expect(tabMenu).toContain("menu.ShouldConstrainToRootBounds(true);");
        expect(tabMenu).toContain("SetCardMenuItemIcon(edit, vpaste::winui::CardArtwork::Edit)");
        expect(tabMenu).toContain("SetCardMenuItemIcon(remove, vpaste::winui::CardArtwork::Delete)");
        expect(tabMenu).toContain('ApplyStyle(tabDivider, L"VPaste.CardMenuSeparator")');

        const addMenuStart = panel.indexOf("MenuFlyout addMenu;");
        const addMenuEnd = panel.indexOf("g_panel.addTag.Flyout(addMenu);", addMenuStart);
        const addMenu = panel.slice(addMenuStart, addMenuEnd);
        expect(addMenu).toContain('winrt::box_value(L"VPaste.CompactMenuPresenter")');
        expect(addMenu).toContain("SetCardMenuItemIcon(addFilter, vpaste::winui::CardArtwork::Filter)");
        expect(addMenu).toContain("SetCardMenuItemIcon(addRecordTag, vpaste::winui::CardArtwork::Tag)");
    });

    it("adds horizontal edge fade masks for overflowing tabs without blocking pointer hits or high contrast", () => {
        const panel = native("WinUiPanel.cpp");
        expect(panel).toContain("void UpdateFilterEdgeFades(");
        expect(panel).toContain("g_panel.filterFadeLeft.IsHitTestVisible(false)");
        expect(panel).toContain("g_panel.filterFadeRight.IsHitTestVisible(false)");
        expect(panel).toContain('L"filter-edge-fade-left"');
        expect(panel).toContain('L"filter-edge-fade-right"');
        expect(panel).toContain("g_panel.filterFadeLeft = nullptr;");
        expect(panel).toContain("g_panel.filterFadeRight = nullptr;");
    });

    it("upgrades selectionBar, InfoBar, and search expand/collapse motion", () => {
        const motion = native("WinUiMotion.h");
        const panel = native("WinUiPanel.cpp");
        expect(motion).toContain("SlideUpFadeFeedback(");
        expect(motion).toContain("AnimateSearchExpand(");
        expect(motion).toContain("AnimateSearchCollapseTrigger(");
        expect(motion).toContain("AnimatePulseScale(");
        expect(motion).toContain("AnimateOpacityTo(");
        expect(panel).toContain("SlideUpFadeFeedback(g_panel.selectionBar, 12.0f)");
        expect(panel).toContain("SlideUpFadeFeedback(g_panel.feedback, 10.0f)");
        expect(panel).toContain("AnimateSearchExpand(g_panel.searchField)");
        expect(panel).toContain("AnimateSearchCollapseTrigger(g_panel.searchButton)");
    });

    it("upgrades tray menu with Plan A toggle status card, ordered footer update item, Fluent icons, shortcut, and motion", () => {
        const tray = native("WinUiTrayWindow.cpp");
        const motion = native("WinUiMotion.h");
        const trayRs = readFileSync(resolve("src-tauri/src/winui_panel/tray.rs"), "utf8");
        expect(trayRs).toContain("format_tray_shortcut");
        expect(trayRs).toContain('"mainShortcut"');
        // 菜单固定顺序：状态开关卡片 -> 定时暂停（同行右侧紧凑 ComboBox）-> 显示主面板 -> 设置 -> 发丝分隔线 -> 更新并重启 -> 退出
        expect(tray.replace(/\s+/g, " ")).toContain('L"pause", L"showMain", L"settings", L"update", L"quit"');
        expect(tray.replace(/\s+/g, " ")).toContain("Status = 0, Main = 1, Settings = 2, UpdateRow = 3, Quit = 4");
        expect(tray).toContain("ComboBox timedSelect");
        expect(tray).toContain("DropDownOpened");
        expect(tray).toContain("DropDownClosed");
        expect(tray).toContain("PauseMinutes{5, 15, 30, 60}");
        expect(readFileSync(resolve("src-tauri/src/history_pause.rs"), "utf8")).toContain("TIMED_PAUSE_MINUTES: [u64; 4] = [5, 15, 30, 60]");
        expect(readFileSync(resolve("src/tray/TrayMenu.tsx"), "utf8")).toContain("timedPauseMinutes = [5, 15, 30, 60]");
        expect(tray).toContain("if (i == UpdateRow)");
        expect(tray).toContain('L"Show main window"');
        // 方案 A：固定名词 + 双行副态 + Win11 34x18 滑块开关 + 单按钮无障碍聚合
        expect(tray).toContain("StatusHeight = 44");
        expect(tray).toContain("SwitchTrackWidth = 34, SwitchTrackHeight = 18, SwitchThumbSize = 12");
        expect(tray).toContain('L"Clipboard history"');
        expect(tray).toContain('L"Monitoring clipboard"');
        expect(tray).toContain('L"Monitoring paused"');
        expect(chinese).toMatchObject({
            "Clipboard history": "剪贴板记录",
            "Monitoring clipboard": "正在监听新复制内容",
            "Monitoring paused": "已暂停监听剪贴板",
        });
        expect(tray).toContain("switchTrack.IsHitTestVisible(false)");
        expect(tray).toContain("switchThumb.IsHitTestVisible(false)");
        expect(tray).toContain("AnimateTranslationX(switchThumb");
        expect(motion).toContain("AnimateTranslationX(");
        // 图标、快捷键、分隔线、PR #467 定位几何与动效安全护栏
        expect(tray).toContain("CardArtwork::Update");
        expect(tray).toContain("CardArtwork::OpenMain");
        expect(tray).toContain("CardArtwork::Settings");
        expect(tray).toContain("CardArtwork::TimedPause");
        expect(tray).toContain("CardArtwork::Quit");
        expect(tray).toContain("quitSeparator.Margin(Thickness{12, 3, 12, 3})");
        expect(tray).toContain('GetNamedString(L"mainShortcut", L"")');
        expect(tray).toContain("SlideUpFadeFeedback(list");
        expect(tray).toContain("AnimatePulseScale(dot");
        expect(tray).toContain("static_assert(TrayPlacementGeometry());");
    });

    it("adds card hover 1px highlight border, favorite star bounce, and contextual empty states", () => {
        const panel = native("WinUiPanel.cpp");
        const appearance = native("WinUiAppearance.h");
        expect(appearance).toContain('x:Key="VPaste.CardHoverBorderBrush"');
        expect(appearance).toContain('x:Key="VPaste.CardHoverOutline"');
        expect(appearance).toContain('x:Key="VPaste.EmptyIconBadge"');
        expect(appearance).toContain('x:Key="VPaste.FavoriteStarFillBrush"');
        expect(panel).toContain("UpdateCardHoverVisual(");
        expect(panel).toContain("TriggerFavoriteChange(");
        expect(panel).toContain("AnimatePulseScale(glyph, 1.22f, 0.18");
        for (const [label, text] of [
            ["No matching items", "没有找到匹配的内容"],
            ["No favorites yet", "还没有收藏的剪贴项"],
            ["No items in this tab", "当前标签下暂无剪贴项"],
        ] as const) {
            expect(panel).toContain(`Text(L"${label}")`);
            expect(chinese[label]).toBe(text);
        }
    });
});
