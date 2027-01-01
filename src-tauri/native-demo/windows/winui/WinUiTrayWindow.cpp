#include "WinUiLanguage.h"
#include "WinUiTrayWindow.h"
#include "WinUiAppearance.h"
#include "WinUiCardArtwork.h"
#include "WinUiGeometry.h"
#include "WinUiHeaderArtwork.h"
#include "WinUiMotion.h"
#include <dwmapi.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <utility>
#include "WinUiBackdrop.h"
#include <winrt/Microsoft.UI.Content.h>
#include <winrt/Microsoft.UI.Input.h>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Text.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Windows.Graphics.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.h>

#ifdef _DEBUG
winrt::Windows::Foundation::IAsyncAction NextNativeFrame();
#endif

namespace vpaste::winui {
namespace {
using namespace winrt::Microsoft::UI::Xaml;
using namespace winrt::Microsoft::UI::Xaml::Controls;
using namespace winrt::Microsoft::UI::Xaml::Media;
using winrt::Microsoft::UI::Xaml::Automation::AutomationProperties;
using winrt::Microsoft::UI::Text::FontWeights;
using winrt::Windows::Data::Json::JsonObject;

constexpr wchar_t TrayClass[] = L"VPasteWinUiTrayWindow";
constexpr UINT_PTR OutsideClickTimer = 1;
constexpr UINT OutsideClickIntervalMs = 30;
// 严格保持托盘原始宽度（280 DIP），右侧收窄为紧凑“时长”下拉框，为左侧图标与标签保留充足空间。
constexpr double ContentWidth = 280, Inset = 5, Spacing = 2, StatusHeight = 44, RowHeight = 34;
constexpr double TimedSelectWidth = 76, TimedSelectHeight = 26, TimedPopupMinWidth = 124;
constexpr double SeparatorHeight = 7;
constexpr double MenuFontSize = 13, OptionFontSize = 12, StatusFontSize = 12.5, StatusSubtitleFontSize = 10.5, ShortcutFontSize = 11.5;
constexpr double SwitchTrackWidth = 34, SwitchTrackHeight = 18, SwitchThumbSize = 12;
constexpr float SwitchThumbOnX = 16.0f;
constexpr double IconGap = 2;
constexpr std::array Commands{
    L"pause", L"showMain", L"settings", L"update", L"quit",
};
constexpr std::size_t Status = 0, Main = 1, Settings = 2, UpdateRow = 3, Quit = 4;
constexpr std::array PauseMinutes{5, 15, 30, 60};
constexpr std::size_t TimedOptionCount = PauseMinutes.size() + 1;
constexpr std::size_t ManualOptionIndex = PauseMinutes.size();
static_assert(Quit + 1 == Commands.size());

// 托盘菜单恒定紧凑 5 行（有更新行时 6 行），不再因定时暂停向下撑高。
constexpr double ContentHeight(bool update) {
    return Inset * 2 + StatusHeight + SeparatorHeight + Spacing + (RowHeight + Spacing) * (update ? 5 : 4);
}

// 为托盘菜单构建 16 DIP 风格统一的 Fluent 24 Regular 双层图标，高对比度下由 ApplyAppearance 统一切为单色。
Grid MakeTrayIcon(CardArtwork::DualLayerGlyph const &glyph) {
    const HeaderIconMetrics metrics{CompactIconSize, glyph.opticalScale, glyph.offsetX, glyph.offsetY};
    Grid container;
    container.Width(CompactIconSize);
    container.Height(CompactIconSize);
    container.HorizontalAlignment(HorizontalAlignment::Center);
    container.VerticalAlignment(VerticalAlignment::Center);
    container.IsHitTestVisible(false);

    auto baseLayer = HeaderIconLayer(glyph.base, metrics, nullptr);
    baseLayer.Name(L"TrayIconBase");
    baseLayer.IsHitTestVisible(false);
    container.Children().Append(baseLayer);

    if (glyph.accent && glyph.accent[0] != L'\0') {
        auto accentLayer = HeaderIconLayer(glyph.accent, metrics, nullptr);
        accentLayer.Name(L"TrayIconAccent");
        accentLayer.IsHitTestVisible(false);
        container.Children().Append(accentLayer);
    }
    return container;
}

PathIcon FindTrayIconLayer(Grid const &icon, wchar_t const *name) {
    if (!icon) return nullptr;
    for (const auto &child : icon.Children()) {
        if (const auto layer = child.try_as<PathIcon>(); layer && layer.Name() == name) return layer;
    }
    return nullptr;
}

struct Placement {
    RECT anchor;
    RECT work;
    RECT monitor;
    double dpiScale;

    constexpr RECT ClientRect(double textScale, bool update) const {
        const auto scale = dpiScale * textScale;
        const auto pixels = [scale](double dips) { return static_cast<LONG>(dips * scale + 0.5); };
        const auto width = pixels(ContentWidth);
        const auto height = pixels(ContentHeight(update));
        const auto gap = static_cast<LONG>(IconGap * dpiScale + 0.5);
        const auto centerX = anchor.left + (anchor.right - anchor.left) / 2;
        const auto centerY = anchor.top + (anchor.bottom - anchor.top) / 2;
        auto x = centerX - width / 2;
        auto y = anchor.top - gap - height;
        if (centerY >= work.top && centerY < work.bottom && centerX < work.left) {
            x = anchor.right + gap;
            y = anchor.bottom - height;
        } else if (centerY >= work.top && centerY < work.bottom && centerX >= work.right) {
            x = anchor.left - gap - width;
            y = anchor.bottom - height;
        } else {
            const auto below = anchor.bottom + gap;
            if ((centerY < work.top || y < monitor.top) && below + height <= monitor.bottom) y = below;
        }
        // 工作区用于判定任务栏方向。裁切以屏幕为界，厚任务栏上的图标也能贴边。
        return ClampToWorkArea({x, y, x + width, y + height}, monitor);
    }
};

#ifdef _DEBUG
constexpr bool TrayPlacementGeometry() {
    constexpr RECT screen{-1920, -180, 0, 900};
    for (const double scale : {1.0, 1.25, 1.5, 2.0}) {
        const auto gap = static_cast<LONG>(2 * scale + 0.5);
        for (const LONG thickness : {32L, 100L, 144L}) {
            const auto bottom = Placement{{-26, 872, -2, 896}, {-1920, -180, 0, 900 - thickness}, screen, scale}.ClientRect(1, true);
            if (bottom.right != 0 || bottom.bottom != 872 - gap || bottom.top < screen.top ||
                bottom.right - bottom.left != static_cast<LONG>(ContentWidth * scale + 0.5) ||
                bottom.bottom - bottom.top != static_cast<LONG>(ContentHeight(true) * scale + 0.5)) return false;
            const auto top = Placement{{-500, -175, -476, -151}, {-1920, -180 + thickness, 0, 900}, screen, scale}.ClientRect(1, false);
            if (top.top != -151 + gap || top.left + (top.right - top.left) / 2 != -488) return false;
            const auto left = Placement{{-1919, 416, -1895, 440}, {-1920 + thickness, -180, 0, 900}, screen, scale}.ClientRect(1, false);
            if (left.left != -1895 + gap || left.bottom != 440) return false;
            const auto right = Placement{{-26, 416, -2, 440}, {-1920, -180, -thickness, 900}, screen, scale}.ClientRect(1, false);
            if (right.right != -26 - gap || right.bottom != 440) return false;
        }
        const auto overflow = Placement{{-64, 730, -64, 730}, {-1920, -180, 0, 852}, screen, scale}.ClientRect(1.25, false);
        if (overflow.right != 0 || overflow.bottom != 730 - gap ||
            overflow.bottom - overflow.top != static_cast<LONG>(ContentHeight(false) * scale * 1.25 + 0.5)) return false;
        const auto edge = Placement{{-1916, -176, -1916, -176}, screen, screen, scale}.ClientRect(1, false);
        if (edge.left != screen.left || edge.top != -176 + gap) return false;
    }
    return true;
}
static_assert(TrayPlacementGeometry());
#endif

SolidColorBrush Brush(std::uint32_t rgb) {
    return SolidColorBrush{winrt::Windows::UI::Color{255, static_cast<std::uint8_t>(rgb >> 16),
        static_cast<std::uint8_t>(rgb >> 8), static_cast<std::uint8_t>(rgb)}};
}

bool MousePressed() noexcept {
    return (GetAsyncKeyState(VK_LBUTTON) | GetAsyncKeyState(VK_RBUTTON) | GetAsyncKeyState(VK_MBUTTON)) < 0;
}

}

struct TrayWindow::Impl : std::enable_shared_from_this<Impl> {
    explicit Impl(Request callback) : request(std::move(callback)) {}
    Request request;
    HWND window = nullptr;
    Hosting::DesktopWindowXamlSource source{nullptr};
    winrt::com_ptr<ActiveAcrylicBackdrop> acrylicBackdrop;
    Grid root{nullptr};
    Viewbox viewport{nullptr};
    StackPanel list{nullptr};
    TextBlock statusLabel{nullptr}, statusSubtitle{nullptr};
    TextBlock mainShortcutLabel{nullptr};
    Grid timedRow{nullptr};
    Grid timedIcon{nullptr};
    TextBlock timedLabel{nullptr};
    ComboBox timedSelect{nullptr};
    std::array<ComboBoxItem, TimedOptionCount> timedOptionItems{nullptr, nullptr, nullptr, nullptr, nullptr};
    Border dot{nullptr}, switchTrack{nullptr}, switchThumb{nullptr}, quitSeparator{nullptr};
    std::array<Button, Commands.size()> buttons{nullptr, nullptr, nullptr, nullptr, nullptr};
    std::array<Button::Click_revoker, Commands.size()> buttonClicks{};
    UIElement::PointerReleased_revoker timedRowReleased{};
    ComboBox::DropDownOpened_revoker timedDropDownOpened{};
    ComboBox::DropDownClosed_revoker timedDropDownClosed{};
    Primitives::Selector::SelectionChanged_revoker timedSelectionChanged{};
    UIElement::PreviewKeyDown_revoker rootPreviewKeyDown{};
    FrameworkElement::ActualThemeChanged_revoker rootActualThemeChanged{};
    FrameworkElement::Loaded_revoker rootLoaded{};
    std::array<TextBlock, Commands.size()> rowLabels{nullptr, nullptr, nullptr, nullptr, nullptr};
    std::array<Grid, Commands.size()> rowIcons{nullptr, nullptr, nullptr, nullptr, nullptr};
    std::array<std::uint64_t, Commands.size()> pending{};
    std::uint64_t pendingTimed = 0;
    Placement placement{};
    double textScale = 1;
    bool paused = false, updateReady = false, mouseWasDown = false, statusInitialized = false;
    bool timedDropdownOpen = false;
    bool suppressTimedSelection = false;
    winrt::hstring mainShortcut;
    ElementTheme theme = ElementTheme::Default;

    ~Impl() { Destroy(); }

    void Destroy() noexcept {
        // 强异常安全清理：撤销事件、解绑并关闭 XAML Source、清空半初始化控件，再销毁并置空 HWND。
        for (auto &revoker : buttonClicks) {
            try { revoker.revoke(); } catch (...) {}
        }
        try { timedRowReleased.revoke(); } catch (...) {}
        try { timedDropDownOpened.revoke(); } catch (...) {}
        try { timedDropDownClosed.revoke(); } catch (...) {}
        try { timedSelectionChanged.revoke(); } catch (...) {}
        try { rootPreviewKeyDown.revoke(); } catch (...) {}
        try { rootActualThemeChanged.revoke(); } catch (...) {}
        try { rootLoaded.revoke(); } catch (...) {}
        timedDropdownOpen = false;
        suppressTimedSelection = false;
        pendingTimed = 0;
        if (window) {
            KillTimer(window, OutsideClickTimer);
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        }
        if (source) {
            try { source.SystemBackdrop(nullptr); } catch (...) {}
            try { source.Content(nullptr); } catch (...) {}
            try { source.Close(); }
            catch (winrt::hresult_error const &error) { OutputDebugStringW(error.message().c_str()); }
            catch (...) {}
            source = nullptr;
        }
        acrylicBackdrop = nullptr;
        root = nullptr;
        viewport = nullptr;
        list = nullptr;
        statusLabel = nullptr;
        statusSubtitle = nullptr;
        mainShortcutLabel = nullptr;
        timedRow = nullptr;
        timedIcon = nullptr;
        timedLabel = nullptr;
        timedSelect = nullptr;
        timedOptionItems.fill(nullptr);
        dot = nullptr;
        switchTrack = nullptr;
        switchThumb = nullptr;
        quitSeparator = nullptr;
        buttons.fill(nullptr);
        rowLabels.fill(nullptr);
        rowIcons.fill(nullptr);
        statusInitialized = false;
        if (window) DestroyWindow(std::exchange(window, nullptr));
    }

    bool Visible() const noexcept { return window && IsWindowVisible(window); }

    static LRESULT CALLBACK WindowProc(HWND handle, UINT message, WPARAM wparam, LPARAM lparam) {
        auto self = reinterpret_cast<Impl *>(GetWindowLongPtrW(handle, GWLP_USERDATA));
        if (message == WM_NCCREATE) {
            self = static_cast<Impl *>(reinterpret_cast<CREATESTRUCTW *>(lparam)->lpCreateParams);
            SetWindowLongPtrW(handle, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
        }
        if (!self) return DefWindowProcW(handle, message, wparam, lparam);
        try {
            switch (message) {
            case WM_NCCALCSIZE: if (wparam) return 0; break;
            case WM_NCHITTEST: return HTCLIENT;
            case WM_ERASEBKGND: return 1;
            case WM_DPICHANGED:
            case WM_SIZE: self->ResizeIsland(); return 0;
            case WM_ACTIVATE:
                if (self->acrylicBackdrop) self->acrylicBackdrop->OnWindowActivation(wparam);
                if (LOWORD(wparam) == WA_INACTIVE) {
                    const HWND activated = reinterpret_cast<HWND>(lparam);
                    // 仅当下拉弹窗展开且未切换至明确的外部非自有窗口时保留托盘；
                    // 一旦收到明确的非自有外部窗口激活，立即收起下拉并隐藏托盘窗。
                    const bool switchingToExternal = activated != nullptr && !self->IsOwnedPopupWindow(activated);
                    if (switchingToExternal || (!self->IsTimedDropdownActive() && !self->IsOwnedPopupWindow(activated))) {
                        self->Hide();
                    }
                }
                break;
            case WM_CLOSE: self->Hide(); return 0;
            case WM_KEYDOWN:
                if (wparam == VK_ESCAPE) {
                    if (self->timedDropdownOpen && self->timedSelect) {
                        self->timedSelect.IsDropDownOpen(false);
                    } else {
                        self->Hide();
                    }
                    return 0;
                }
                break;
            case WM_TIMER:
                if (wparam == OutsideClickTimer) { self->CheckOutsidePress(); return 0; }
                break;
            case WM_DISPLAYCHANGE: self->Hide(); break;
            case WM_SETTINGCHANGE:
                if (wparam == SPI_SETWORKAREA) self->Hide();
                self->ApplyAppearance();
                break;
            case WM_THEMECHANGED: self->ApplyAppearance(); break;
            }
        } catch (winrt::hresult_error const &error) {
            std::fprintf(stderr, "WinUI tray message 0x%X failed: 0x%08X\n", message, static_cast<unsigned>(error.code()));
            self->Hide();
        } catch (...) {
            std::fprintf(stderr, "WinUI tray message 0x%X failed with unknown exception\n", message);
            self->Hide();
        }
        return DefWindowProcW(handle, message, wparam, lparam);
    }

    void Build() {
        if (window) return;
        WNDCLASSEXW type{sizeof(WNDCLASSEXW)};
        type.lpfnWndProc = WindowProc; type.hInstance = GetModuleHandleW(nullptr);
        type.hCursor = LoadCursorW(nullptr, IDC_ARROW); type.lpszClassName = TrayClass;
        if (!RegisterClassExW(&type) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) winrt::throw_last_error();
        window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, TrayClass, L"vPaste",
            WS_POPUP | WS_THICKFRAME | WS_SYSMENU, 0, 0, static_cast<int>(ContentWidth), static_cast<int>(ContentHeight(false)),
            nullptr, nullptr, GetModuleHandleW(nullptr), this);
        winrt::check_bool(window != nullptr);
        try {
            source = Hosting::DesktopWindowXamlSource{};
            source.Initialize(winrt::Microsoft::UI::GetWindowIdFromWindow(window));
            root = Grid();
            ApplyStyle(root, L"VPaste.ReaderCanvas");
            viewport = Viewbox();
            viewport.Stretch(Stretch::Uniform);
            root.Children().Append(viewport);
            list = StackPanel();
            list.Width(ContentWidth); list.Padding(UniformThickness(Inset)); list.Spacing(Spacing);
            list.TabFocusNavigation(Input::KeyboardNavigationMode::Cycle);
            AutomationProperties::SetAutomationId(root, L"VPasteTrayMenu");
            viewport.Child(list);
            const auto weak = weak_from_this();
            for (std::size_t i = 0; i < buttons.size(); ++i) {
                if (i == Main) {
                    // 在状态开关卡片下方插入同行左右分栏的定时暂停下拉行（方案 A）。
                    BuildTimedPauseRow(weak);
                    list.Children().Append(timedRow);
                }
                if (i == UpdateRow) {
                    // 在常规操作与底部系统操作（更新并重启 / 退出）之间插入柔和发丝分隔线（左右 12 DIP 缩进，1px）。
                    quitSeparator = Border();
                    quitSeparator.Height(1);
                    quitSeparator.Margin(Thickness{12, 3, 12, 3});
                    quitSeparator.HorizontalAlignment(HorizontalAlignment::Stretch);
                    quitSeparator.IsHitTestVisible(false);
                    AutomationProperties::SetAutomationId(quitSeparator, L"VPasteTray-separator");
                    AutomationProperties::SetAccessibilityView(quitSeparator, Automation::Peers::AccessibilityView::Raw);
                    list.Children().Append(quitSeparator);
                }
                Button button;
                if (i != Status) ApplyStyle(button, L"SubtleButtonStyle");
                else button.BorderThickness(UniformThickness(1));
                button.Height(i == Status ? StatusHeight : RowHeight);
                button.FontSize(MenuFontSize); button.FontWeight(FontWeights::Medium());
                // The viewport accounts for the host's text scale, once.
                button.IsTextScaleFactorEnabled(false);
                button.CornerRadius(UniformRadius(8));
                button.Padding(Thickness{10.0, 0, 10.0, 0});
                button.HorizontalAlignment(HorizontalAlignment::Stretch);
                button.HorizontalContentAlignment(HorizontalAlignment::Stretch);
                AutomationProperties::SetAutomationId(button, L"VPasteTray-" + winrt::hstring{Commands[i]});
                buttonClicks[i] = button.Click(winrt::auto_revoke, [weak, i](auto const &, auto const &) {
                    if (const auto self = weak.lock()) self->Invoke(i);
                });
                list.Children().Append(button);
                buttons[i] = button;
            }
            BuildStatus();
            BuildActionRow(Main, CardArtwork::OpenMain, true);
            BuildActionRow(Settings, CardArtwork::Settings, false);
            BuildActionRow(UpdateRow, CardArtwork::Update, false);
            BuildActionRow(Quit, CardArtwork::Quit, false);
            rootPreviewKeyDown = root.PreviewKeyDown(winrt::auto_revoke, [weak](auto const &, auto const &args) {
                if (const auto self = weak.lock()) args.Handled(self->HandleKey(static_cast<unsigned>(args.Key())));
            });
            rootActualThemeChanged = root.ActualThemeChanged(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (const auto self = weak.lock()) self->ApplyAppearance();
            });
            rootLoaded = root.Loaded(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (const auto self = weak.lock()) self->FocusFirst();
            });
            source.Content(root); source.SiteBridge().Show();
            const auto corners = DWMWCP_ROUND;
            (void)DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, &corners, sizeof(corners));
            const MARGINS shadow{1, 1, 1, 1};
            (void)DwmExtendFrameIntoClientArea(window, &shadow);
        } catch (...) {
            // 初始化中途抛异常时彻底销毁半初始化窗口与控件，杜绝二次打开托盘必现空指针崩溃。
            Destroy();
            throw;
        }
    }

    void BuildStatus() {
        // 方案 A：顶部整张状态卡片为单一可点击按钮，左侧固定名词主副标题 + 右侧 Win11 原生开关滑块视觉。
        // 内部元素全部 IsHitTestVisible(false) 且 AccessibilityView::Raw，绝不嵌套子按钮抢焦点。
        Grid row;
        row.ColumnSpacing(10);
        row.IsHitTestVisible(false);
        ColumnDefinition infoColumn, toggleColumn;
        infoColumn.Width(GridLength{1, GridUnitType::Star});
        toggleColumn.Width(GridLength{1, GridUnitType::Auto});
        row.ColumnDefinitions().Append(infoColumn);
        row.ColumnDefinitions().Append(toggleColumn);

        StackPanel infoStack;
        infoStack.Orientation(Orientation::Vertical);
        infoStack.Spacing(1);
        infoStack.VerticalAlignment(VerticalAlignment::Center);
        infoStack.IsHitTestVisible(false);

        StackPanel titleRow;
        titleRow.Orientation(Orientation::Horizontal);
        titleRow.Spacing(6);
        titleRow.VerticalAlignment(VerticalAlignment::Center);
        titleRow.IsHitTestVisible(false);

        dot = Border();
        dot.Width(7);
        dot.Height(7);
        dot.CornerRadius(UniformRadius(4));
        dot.VerticalAlignment(VerticalAlignment::Center);
        dot.IsHitTestVisible(false);
        AutomationProperties::SetAccessibilityView(dot, Automation::Peers::AccessibilityView::Raw);
        BrushTransition dotTransition;
        dotTransition.Duration(std::chrono::milliseconds(160));
        dot.BackgroundTransition(dotTransition);
        titleRow.Children().Append(dot);

        statusLabel = TextBlock();
        statusLabel.FontSize(StatusFontSize);
        statusLabel.FontWeight(FontWeights::SemiBold());
        statusLabel.IsTextScaleFactorEnabled(false);
        statusLabel.TextTrimming(TextTrimming::CharacterEllipsis);
        statusLabel.VerticalAlignment(VerticalAlignment::Center);
        statusLabel.IsHitTestVisible(false);
        AutomationProperties::SetAccessibilityView(statusLabel, Automation::Peers::AccessibilityView::Raw);
        titleRow.Children().Append(statusLabel);

        statusSubtitle = TextBlock();
        ApplyStyle(statusSubtitle, L"VPaste.Secondary");
        statusSubtitle.FontSize(StatusSubtitleFontSize);
        statusSubtitle.IsTextScaleFactorEnabled(false);
        statusSubtitle.TextTrimming(TextTrimming::CharacterEllipsis);
        statusSubtitle.IsHitTestVisible(false);
        AutomationProperties::SetAccessibilityView(statusSubtitle, Automation::Peers::AccessibilityView::Raw);

        infoStack.Children().Append(titleRow);
        infoStack.Children().Append(statusSubtitle);
        Grid::SetColumn(infoStack, 0);
        row.Children().Append(infoStack);

        switchTrack = Border();
        switchTrack.Width(SwitchTrackWidth);
        switchTrack.Height(SwitchTrackHeight);
        switchTrack.CornerRadius(UniformRadius(SwitchTrackHeight / 2.0));
        switchTrack.BorderThickness(UniformThickness(1));
        switchTrack.VerticalAlignment(VerticalAlignment::Center);
        switchTrack.HorizontalAlignment(HorizontalAlignment::Right);
        switchTrack.IsHitTestVisible(false);
        AutomationProperties::SetAutomationId(switchTrack, L"VPasteTray-pauseSwitch");
        AutomationProperties::SetAccessibilityView(switchTrack, Automation::Peers::AccessibilityView::Raw);
        BrushTransition trackTransition;
        trackTransition.Duration(std::chrono::milliseconds(160));
        switchTrack.BackgroundTransition(trackTransition);

        switchThumb = Border();
        switchThumb.Width(SwitchThumbSize);
        switchThumb.Height(SwitchThumbSize);
        switchThumb.CornerRadius(UniformRadius(SwitchThumbSize / 2.0));
        switchThumb.HorizontalAlignment(HorizontalAlignment::Left);
        switchThumb.VerticalAlignment(VerticalAlignment::Center);
        switchThumb.Margin(Thickness{2, 0, 2, 0});
        switchThumb.IsHitTestVisible(false);
        AutomationProperties::SetAccessibilityView(switchThumb, Automation::Peers::AccessibilityView::Raw);
        BrushTransition thumbTransition;
        thumbTransition.Duration(std::chrono::milliseconds(160));
        switchThumb.BackgroundTransition(thumbTransition);

        switchTrack.Child(switchThumb);
        Grid::SetColumn(switchTrack, 1);
        row.Children().Append(switchTrack);

        // 外层按钮的无障碍名称包含固定名词与当前开关状态说明。
        AutomationProperties::SetAccessibilityView(row, Automation::Peers::AccessibilityView::Raw);
        buttons[Status].Content(row);
    }

    // 构建带 16 DIP 前置图标与可选右对齐快捷键的标准托盘操作行。
    void BuildActionRow(std::size_t index, CardArtwork::DualLayerGlyph const &glyph, bool withShortcut) {
        Grid row;
        row.ColumnSpacing(10);
        ColumnDefinition iconColumn, labelColumn;
        iconColumn.Width(GridLength{CompactIconSize, GridUnitType::Pixel});
        labelColumn.Width(GridLength{1, GridUnitType::Star});
        row.ColumnDefinitions().Append(iconColumn);
        row.ColumnDefinitions().Append(labelColumn);
        if (withShortcut) {
            ColumnDefinition shortcutColumn;
            shortcutColumn.Width(GridLength{1, GridUnitType::Auto});
            row.ColumnDefinitions().Append(shortcutColumn);
        }

        const auto icon = MakeTrayIcon(glyph);
        rowIcons[index] = icon;
        Grid::SetColumn(icon, 0);
        row.Children().Append(icon);

        TextBlock label;
        label.FontSize(MenuFontSize);
        label.FontWeight(FontWeights::Medium());
        label.IsTextScaleFactorEnabled(false);
        label.TextTrimming(TextTrimming::CharacterEllipsis);
        label.VerticalAlignment(VerticalAlignment::Center);
        rowLabels[index] = label;
        Grid::SetColumn(label, 1);
        row.Children().Append(label);

        if (withShortcut) {
            mainShortcutLabel = TextBlock();
            mainShortcutLabel.FontSize(ShortcutFontSize);
            mainShortcutLabel.IsTextScaleFactorEnabled(false);
            mainShortcutLabel.VerticalAlignment(VerticalAlignment::Center);
            mainShortcutLabel.HorizontalAlignment(HorizontalAlignment::Right);
            mainShortcutLabel.TextAlignment(TextAlignment::Right);
            mainShortcutLabel.Margin(Thickness{8, 0, 0, 0});
            mainShortcutLabel.Visibility(Visibility::Collapsed);
            ApplyStyle(mainShortcutLabel, L"VPaste.Secondary");
            mainShortcutLabel.FontSize(ShortcutFontSize);
            Grid::SetColumn(mainShortcutLabel, 2);
            row.Children().Append(mainShortcutLabel);
        }

        AutomationProperties::SetAccessibilityView(row, Automation::Peers::AccessibilityView::Raw);
        buttons[index].Content(row);
    }

    // 方案 A：同行左侧图标+标签，右侧紧凑 Fluent ComboBox；点击整行非下拉区亦可直接展开选择。
    void BuildTimedPauseRow(std::weak_ptr<Impl> const &weak) {
        timedRow = Grid();
        timedRow.Height(RowHeight);
        timedRow.CornerRadius(UniformRadius(8));
        timedRow.Padding(Thickness{10.0, 0, 6.0, 0});
        timedRow.ColumnSpacing(10);
        timedRow.Background(SolidColorBrush{winrt::Windows::UI::Colors::Transparent()});
        ColumnDefinition iconColumn, labelColumn, selectColumn;
        iconColumn.Width(GridLength{CompactIconSize, GridUnitType::Pixel});
        labelColumn.Width(GridLength{1, GridUnitType::Star});
        selectColumn.Width(GridLength{1, GridUnitType::Auto});
        timedRow.ColumnDefinitions().Append(iconColumn);
        timedRow.ColumnDefinitions().Append(labelColumn);
        timedRow.ColumnDefinitions().Append(selectColumn);

        timedIcon = MakeTrayIcon(CardArtwork::TimedPause);
        Grid::SetColumn(timedIcon, 0);
        timedRow.Children().Append(timedIcon);

        timedLabel = TextBlock();
        timedLabel.FontSize(MenuFontSize);
        timedLabel.FontWeight(FontWeights::Medium());
        timedLabel.IsTextScaleFactorEnabled(false);
        timedLabel.TextTrimming(TextTrimming::CharacterEllipsis);
        timedLabel.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(timedLabel, 1);
        timedRow.Children().Append(timedLabel);

        timedSelect = ComboBox();
        timedSelect.Width(TimedSelectWidth);
        timedSelect.MinWidth(TimedSelectWidth);
        timedSelect.Height(TimedSelectHeight);
        timedSelect.MinHeight(TimedSelectHeight);
        timedSelect.FontSize(OptionFontSize);
        timedSelect.IsTextScaleFactorEnabled(false);
        timedSelect.CornerRadius(UniformRadius(6));
        timedSelect.Padding(Thickness{8.0, 0.0, 6.0, 0.0});
        timedSelect.VerticalContentAlignment(VerticalAlignment::Center);
        timedSelect.VerticalAlignment(VerticalAlignment::Center);
        timedSelect.HorizontalAlignment(HorizontalAlignment::Right);
        AutomationProperties::SetAutomationId(timedSelect, L"VPasteTray-timedPause");
        for (std::size_t i = 0; i < TimedOptionCount; ++i) {
            ComboBoxItem item;
            item.FontSize(OptionFontSize);
            item.MinWidth(TimedPopupMinWidth);
            item.MinHeight(28);
            item.IsTextScaleFactorEnabled(false);
            timedOptionItems[i] = item;
            timedSelect.Items().Append(item);
        }
        timedSelect.SelectedIndex(-1);

        // 显式跟踪下拉框展开/收起状态，保护下拉弹窗在获焦期间不被 WA_INACTIVE 误关托盘。
        timedDropDownOpened = timedSelect.DropDownOpened(winrt::auto_revoke, [weak](auto const &, auto const &) {
            if (const auto self = weak.lock()) self->timedDropdownOpen = true;
        });
        timedDropDownClosed = timedSelect.DropDownClosed(winrt::auto_revoke, [weak](auto const &, auto const &) {
            if (const auto self = weak.lock()) self->timedDropdownOpen = false;
        });
        timedSelectionChanged = timedSelect.SelectionChanged(winrt::auto_revoke, [weak](auto const &, auto const &) {
            const auto self = weak.lock();
            if (!self || self->suppressTimedSelection || !self->timedSelect) return;
            const auto selected = self->timedSelect.SelectedIndex();
            if (selected < 0) return;
            // 选中后立即重置为占位提示，再派发定时/手动暂停命令。
            self->suppressTimedSelection = true;
            self->timedSelect.SelectedIndex(-1);
            self->suppressTimedSelection = false;
            self->SelectTimedOption(static_cast<std::size_t>(selected));
        });
        // 点击定时暂停行左侧空白或文字区域时，直接聚焦并展开右侧下拉框。
        timedRowReleased = timedRow.PointerReleased(winrt::auto_revoke, [weak](auto const &, Input::PointerRoutedEventArgs const &args) {
            const auto self = weak.lock();
            if (!self || !self->timedSelect || !self->timedSelect.IsEnabled() || self->timedDropdownOpen) return;
            const auto point = args.GetCurrentPoint(self->timedSelect).Position();
            if (point.X >= 0 && point.X <= self->timedSelect.ActualWidth() &&
                point.Y >= 0 && point.Y <= self->timedSelect.ActualHeight()) {
                return;
            }
            (void)self->timedSelect.Focus(FocusState::Pointer);
            self->timedSelect.IsDropDownOpen(true);
            args.Handled(true);
        });

        Grid::SetColumn(timedSelect, 2);
        timedRow.Children().Append(timedSelect);
    }

    void ApplyAppearance() {
        if (!root || !source || !dot || !switchTrack || !switchThumb) return;
        const bool contrast = HighContrastEnabled();
        const BOOL dark = ResolveDarkTheme(theme, root.ActualTheme());
        (void)DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
        if (ConfigureIslandAcrylic(source, window, !contrast, acrylicBackdrop))
            root.Background(SolidColorBrush{winrt::Windows::UI::Colors::Transparent()});
        else root.ClearValue(Panel::BackgroundProperty());

        const auto resolveAccentColor = [dark]() {
            try {
                const auto color = winrt::Windows::UI::ViewManagement::UISettings().GetColorValue(
                    dark ? winrt::Windows::UI::ViewManagement::UIColorType::AccentLight2
                         : winrt::Windows::UI::ViewManagement::UIColorType::Accent);
                if (color.A > 0) return color;
            } catch (...) {}
            return dark ? winrt::Windows::UI::Color{255, 0x60, 0xCD, 0xFF}
                        : winrt::Windows::UI::Color{255, 0x00, 0x5F, 0xB8};
        };
        const auto accentColor = resolveAccentColor();

        const auto applyAccent = [contrast, dark](Grid const &icon, std::uint32_t lightRgb, std::uint32_t darkRgb) {
            if (const auto accent = FindTrayIconLayer(icon, L"TrayIconAccent")) {
                if (contrast) accent.ClearValue(IconElement::ForegroundProperty());
                else accent.Foreground(Brush(dark ? darkRgb : lightRgb));
            }
        };
        const auto applyThemeAccent = [contrast, dark](Grid const &icon) {
            if (const auto accent = FindTrayIconLayer(icon, L"TrayIconAccent")) {
                if (contrast) {
                    accent.ClearValue(IconElement::ForegroundProperty());
                } else {
                    // 跟随窗口实际浅/深主题解析系统强调色，避免从根字典查到固定的系统默认浅色画刷。
                    const auto color = winrt::Windows::UI::ViewManagement::UISettings().GetColorValue(
                        dark ? winrt::Windows::UI::ViewManagement::UIColorType::AccentLight3
                             : winrt::Windows::UI::ViewManagement::UIColorType::AccentDark2);
                    accent.Foreground(SolidColorBrush{color});
                }
            }
        };

        if (quitSeparator) {
            if (contrast) {
                quitSeparator.Background(Application::Current().Resources()
                    .Lookup(winrt::box_value(L"VPaste.TraySeparatorBrush")).as<Media::Brush>());
            } else {
                quitSeparator.Background(SolidColorBrush{dark
                    ? winrt::Windows::UI::Color{31, 255, 255, 255}
                    : winrt::Windows::UI::Color{24, 0, 0, 0}});
            }
        }

        const auto statusResources = buttons[Status].Resources();
        constexpr std::array StatusStateResourceKeys{
            L"ButtonBackgroundPointerOver",
            L"ButtonBorderBrushPointerOver",
            L"ButtonBackgroundPressed",
            L"ButtonBorderBrushPressed",
        };
        const auto clearStatusStateResources = [&]() {
            for (const auto *key : StatusStateResourceKeys) {
                const auto boxed = winrt::box_value(key);
                if (statusResources.HasKey(boxed)) statusResources.Remove(boxed);
            }
        };

        if (contrast) {
            clearStatusStateResources();
            buttons[Status].ClearValue(Control::BackgroundProperty());
            buttons[Status].ClearValue(Control::BorderBrushProperty());
            dot.Visibility(Visibility::Collapsed);
            const auto lookupBrush = [](wchar_t const *key) -> Media::Brush {
                if (const auto value = Application::Current().Resources().TryLookup(winrt::box_value(key))) {
                    return value.try_as<Media::Brush>();
                }
                return nullptr;
            };
            const auto fgBrush = lookupBrush(L"SystemControlForegroundBaseHighBrush");
            const auto altBrush = lookupBrush(L"SystemControlBackgroundAltHighBrush");
            const auto highlightBrush = lookupBrush(L"SystemControlHighlightAccentBrush");
            if (!paused) {
                switchTrack.Background(highlightBrush ? highlightBrush : SolidColorBrush{accentColor});
                if (fgBrush) switchTrack.BorderBrush(fgBrush);
                else switchTrack.ClearValue(Border::BorderBrushProperty());
                switchThumb.Background(altBrush ? altBrush : SolidColorBrush{winrt::Windows::UI::Colors::White()});
            } else {
                switchTrack.Background(SolidColorBrush{winrt::Windows::UI::Colors::Transparent()});
                if (fgBrush) {
                    switchTrack.BorderBrush(fgBrush);
                    switchThumb.Background(fgBrush);
                } else {
                    switchTrack.ClearValue(Border::BorderBrushProperty());
                    switchThumb.ClearValue(Border::BackgroundProperty());
                }
            }
            buttons[UpdateRow].ClearValue(Control::ForegroundProperty());
            applyAccent(rowIcons[UpdateRow], 0, 0);
            applyThemeAccent(timedIcon);
            applyThemeAccent(rowIcons[Main]);
            applyThemeAccent(rowIcons[Settings]);
            applyAccent(rowIcons[Quit], 0, 0);
            return;
        }

        // 非高对比度下状态卡片保持轻盈中性底 + Hover 柔和强调描边，状态重点由左侧圆点与右侧开关清晰传达。
        dot.Visibility(Visibility::Visible);
        buttons[Status].Background(SolidColorBrush{dark
            ? winrt::Windows::UI::Color{16, 255, 255, 255}
            : winrt::Windows::UI::Color{156, 255, 255, 255}});
        buttons[Status].BorderBrush(SolidColorBrush{dark
            ? winrt::Windows::UI::Color{24, 255, 255, 255}
            : winrt::Windows::UI::Color{22, 0, 0, 0}});
        const winrt::Windows::UI::Color hoverBorderColor{
            static_cast<std::uint8_t>(dark ? 136 : 118), accentColor.R, accentColor.G, accentColor.B};
        const winrt::Windows::UI::Color pressedBorderColor{
            static_cast<std::uint8_t>(dark ? 168 : 152), accentColor.R, accentColor.G, accentColor.B};
        statusResources.Insert(winrt::box_value(L"ButtonBackgroundPointerOver"), SolidColorBrush{dark
            ? winrt::Windows::UI::Color{26, 255, 255, 255}
            : winrt::Windows::UI::Color{220, 255, 255, 255}});
        statusResources.Insert(winrt::box_value(L"ButtonBorderBrushPointerOver"), SolidColorBrush{hoverBorderColor});
        statusResources.Insert(winrt::box_value(L"ButtonBackgroundPressed"), SolidColorBrush{dark
            ? winrt::Windows::UI::Color{12, 255, 255, 255}
            : winrt::Windows::UI::Color{235, 242, 246, 250}});
        statusResources.Insert(winrt::box_value(L"ButtonBorderBrushPressed"), SolidColorBrush{pressedBorderColor});

        dot.Background(Brush(paused ? (dark ? 0xFF928C : 0xB92C35) : (dark ? 0x65D9A0 : 0x16734B)));
        if (!paused) {
            switchTrack.Background(SolidColorBrush{accentColor});
            switchTrack.BorderBrush(SolidColorBrush{accentColor});
            switchThumb.Background(Brush(dark ? 0x0E1117 : 0xFFFFFF));
        } else {
            switchTrack.Background(SolidColorBrush{dark
                ? winrt::Windows::UI::Color{14, 255, 255, 255}
                : winrt::Windows::UI::Color{10, 0, 0, 0}});
            switchTrack.BorderBrush(SolidColorBrush{dark
                ? winrt::Windows::UI::Color{126, 255, 255, 255}
                : winrt::Windows::UI::Color{116, 0, 0, 0}});
            switchThumb.Background(SolidColorBrush{dark
                ? winrt::Windows::UI::Color{190, 255, 255, 255}
                : winrt::Windows::UI::Color{152, 0, 0, 0}});
        }

        buttons[UpdateRow].Foreground(Brush(dark ? 0x65D9A0 : 0x16734B));
        // 更新与退出使用克制的语义点睛色，定时暂停、主窗口与设置使用主题强调点睛色。
        applyAccent(rowIcons[UpdateRow], 0x16734B, 0x65D9A0);
        applyThemeAccent(timedIcon);
        applyThemeAccent(rowIcons[Main]);
        applyThemeAccent(rowIcons[Settings]);
        applyAccent(rowIcons[Quit], 0xC42B1C, 0xFF99A4);
    }

    void ResizeIsland() const {
        if (!source) return;
        RECT client{};
        winrt::check_bool(GetClientRect(window, &client));
        source.SiteBridge().MoveAndResize({0, 0, client.right, client.bottom});
    }

    void Place() const {
        const auto bounds = placement.ClientRect(textScale, updateReady);
        winrt::check_bool(SetWindowPos(window, HWND_TOPMOST, bounds.left, bounds.top,
            bounds.right - bounds.left, bounds.bottom - bounds.top, SWP_NOACTIVATE | SWP_NOOWNERZORDER));
        ResizeIsland();
    }

    void FocusOpeningRow() const {
        // The shell opens the custom popup from a tray click. Programmatic
        // focus can inherit a keyboard cue from the previous activation.
        // Pointer focus is still eligible for Tab/arrow/Enter navigation.
        (void)buttons[Status].Focus(FocusState::Pointer);
    }

    void FocusFirst() const {
        if (!Visible() || !root.IsLoaded() || GetForegroundWindow() != window) return;
        const auto island = winrt::Microsoft::UI::GetWindowFromWindowId(source.SiteBridge().WindowId());
        if (island && GetFocus() != island && !IsChild(island, GetFocus())) SetFocus(island);
        FocusOpeningRow();
    }

    bool HandleKey(unsigned key) {
        if (timedDropdownOpen) {
            // 下拉弹窗展开时，Esc 先仅收起下拉框，其余按键交由 ComboBox 原生键盘导航处理。
            if (key == VK_ESCAPE && timedSelect) {
                timedSelect.IsDropDownOpen(false);
                return true;
            }
            return false;
        }
        if (key == VK_ESCAPE) { Hide(); return true; }
        if (key != VK_UP && key != VK_DOWN && key != VK_HOME && key != VK_END) return false;
        const std::array<Control, 6> focusables{
            buttons[Status], timedSelect, buttons[Main], buttons[Settings], buttons[UpdateRow], buttons[Quit],
        };
        const auto focused = Input::FocusManager::GetFocusedElement(root.XamlRoot());
        const auto current = std::find_if(focusables.begin(), focusables.end(),
            [&](Control const &item) { return item == focused; });
        const auto count = static_cast<int>(focusables.size());
        const bool forward = key == VK_DOWN || key == VK_HOME;
        int index = static_cast<int>(current - focusables.begin());
        if (key == VK_HOME || key == VK_END || current == focusables.end()) index = forward ? count - 1 : 0;
        for (int i = 0; i < count; ++i) {
            index = (index + (forward ? 1 : -1) + count) % count;
            const auto &control = focusables[static_cast<std::size_t>(index)];
            if (control && control.Visibility() == Visibility::Visible && control.IsEnabled() && control.Focus(FocusState::Keyboard)) break;
        }
        return true;
    }

    bool IsTimedDropdownActive() const noexcept {
        if (timedDropdownOpen) return true;
        if (!timedSelect) return false;
        try {
            return timedSelect.IsDropDownOpen();
        } catch (...) {
            return false;
        }
    }

    bool IsOwnedPopupWindow(HWND target) const noexcept {
        if (!window || !target) return false;
        HWND current = GetAncestor(target, GA_ROOT);
        if (!current) current = target;
        for (int depth = 0; depth < 8 && current != nullptr; ++depth) {
            if (current == window) return true;
            HWND owner = GetWindow(current, GW_OWNER);
            if (!owner) owner = GetParent(current);
            if (owner == current) break;
            current = owner ? GetAncestor(owner, GA_ROOT) : nullptr;
        }
        return false;
    }

    bool IsPointInTrayOrOwnedPopup(POINT cursor) const noexcept {
        RECT bounds{};
        if (GetWindowRect(window, &bounds) && PtInRect(&bounds, cursor)) return true;
        if (!IsTimedDropdownActive()) return false;
        return IsOwnedPopupWindow(WindowFromPoint(cursor));
    }

    void Hide() noexcept {
        if (!window) return;
        timedDropdownOpen = false;
        if (timedSelect) {
            try {
                if (timedSelect.IsDropDownOpen()) timedSelect.IsDropDownOpen(false);
                suppressTimedSelection = true;
                timedSelect.SelectedIndex(-1);
                suppressTimedSelection = false;
            } catch (...) {
                suppressTimedSelection = false;
            }
        }
        KillTimer(window, OutsideClickTimer);
        if (Visible()) ShowWindow(window, SW_HIDE);
    }

    void ObservePress(bool pressed, POINT cursor) {
        const auto wasDown = std::exchange(mouseWasDown, pressed);
        if (!Visible() || !pressed || wasDown) return;
        if (!IsPointInTrayOrOwnedPopup(cursor)) Hide();
    }

    void CheckOutsidePress() {
        POINT cursor{};
        if (GetCursorPos(&cursor)) ObservePress(MousePressed(), cursor);
    }

    void SelectTimedOption(std::size_t optionIndex) {
        if (!Visible() || optionIndex >= TimedOptionCount || pending[Status] != 0 || pendingTimed != 0) return;
        const bool isManual = optionIndex == ManualOptionIndex;
        const int minutes = isManual ? 0 : PauseMinutes[optionIndex];
        RECT bounds{}; winrt::check_bool(GetWindowRect(window, &bounds));
        pendingTimed = request({isManual ? L"pauseUntilResumed" : L"pauseFor",
            {bounds.left + (bounds.right - bounds.left) / 2, bounds.top + (bounds.bottom - bounds.top) / 2},
            minutes, paused});
        if (pendingTimed && timedSelect) {
            timedSelect.IsEnabled(false);
            timedSelect.Opacity(0.72);
        }
    }

    void Invoke(std::size_t i) {
        if (!Visible() || i >= Commands.size() || pending[i] || (i == UpdateRow && !updateReady)) return;
        // 同一时刻仅允许一个暂停状态变更请求，防止状态卡与定时暂停并发冲突。
        if (i == Status && pendingTimed != 0) return;
        RECT bounds{}; winrt::check_bool(GetWindowRect(window, &bounds));
        pending[i] = request({Commands[i], {bounds.left + (bounds.right - bounds.left) / 2,
            bounds.top + (bounds.bottom - bounds.top) / 2}, 0, paused});
        if (pending[i] && (i == Status || i == UpdateRow)) {
            buttons[i].Opacity(0.72);
        }
    }

    void Complete(std::uint64_t id, bool success) {
        if (!id) return;
        if (pendingTimed == id) {
            pendingTimed = 0;
            if (timedSelect) {
                timedSelect.IsEnabled(true);
                timedSelect.Opacity(1);
            }
            // 选定定时/手动暂停成功后自动收起托盘菜单。
            if (success) Hide();
            return;
        }
        const auto item = std::find(pending.begin(), pending.end(), id);
        if (item == pending.end()) return;
        *item = 0;
        const auto index = static_cast<std::size_t>(item - pending.begin());
        buttons[index].Opacity(1);
        if (success && (index == Main || index == Settings || index == Quit)) Hide();
    }

    void Update(JsonObject const &data) {
        if (!window) return;
        const auto previousHeight = ContentHeight(updateReady) * textScale;
        const bool previousPaused = paused;
        const bool animateStatus = statusInitialized && Visible();
        paused = data.GetNamedBoolean(L"paused");
        updateReady = data.GetNamedBoolean(L"updateReady");
        textScale = data.GetNamedNumber(L"textScale");
        mainShortcut = data.GetNamedString(L"mainShortcut", L"");
        statusInitialized = true;
        const auto mode = data.GetNamedString(L"theme");
        theme = mode == L"dark" ? ElementTheme::Dark : mode == L"light" ? ElementTheme::Light : ElementTheme::Default;
        root.RequestedTheme(theme);
        const auto title = Text(L"vPaste menu");
        SetWindowTextW(window, title.c_str()); AutomationProperties::SetName(root, title);
        const auto statusTitle = Text(L"Clipboard history");
        const auto remaining = data.GetNamedValue(L"remainingMinutes", nullptr);
        const bool timed = paused && remaining &&
            remaining.ValueType() == winrt::Windows::Data::Json::JsonValueType::Number;
        const auto statusDesc = timed
            ? winrt::hstring{FormatLabel(L"Paused · {minutes} min left", L"{minutes}",
                std::to_wstring(static_cast<int>(remaining.GetNumber())))}
            : paused ? Text(L"Monitoring paused") : Text(L"Monitoring clipboard");
        statusLabel.Text(statusTitle);
        statusSubtitle.Text(statusDesc);
        AutomationProperties::SetName(buttons[Status], statusTitle + L", " + statusDesc);

        const auto timedText = Text(L"Timed Pause");
        timedLabel.Text(timedText);
        timedSelect.PlaceholderText(Text(L"Time"));
        AutomationProperties::SetName(timedSelect, timedText);
        for (std::size_t i = 0; i < TimedOptionCount; ++i) {
            const auto optionText = i == ManualOptionIndex ? Text(L"Until resumed")
                : PauseMinutes[i] == 60 ? Text(L"1 hour")
                : winrt::hstring{FormatLabel(L"{minutes} min", L"{minutes}", std::to_wstring(PauseMinutes[i]))};
            timedOptionItems[i].Content(winrt::box_value(optionText));
            AutomationProperties::SetName(timedOptionItems[i], optionText);
        }

        const auto mainText = Text(L"Show main window");
        const auto settingsText = Text(L"Settings");
        const auto updateText = Text(L"Update and restart");
        const auto quitText = Text(L"Quit");
        rowLabels[Main].Text(mainText);
        AutomationProperties::SetName(buttons[Main], mainText);
        AutomationProperties::SetHelpText(buttons[Main], mainShortcut);
        if (mainShortcutLabel) {
            mainShortcutLabel.Text(mainShortcut);
            mainShortcutLabel.Visibility(mainShortcut.empty() ? Visibility::Collapsed : Visibility::Visible);
        }
        rowLabels[Settings].Text(settingsText);
        AutomationProperties::SetName(buttons[Settings], settingsText);
        rowLabels[UpdateRow].Text(updateText);
        AutomationProperties::SetName(buttons[UpdateRow], updateText);
        buttons[UpdateRow].Visibility(updateReady ? Visibility::Visible : Visibility::Collapsed);
        rowLabels[Quit].Text(quitText);
        AutomationProperties::SetName(buttons[Quit], quitText);

        ApplyAppearance();
        const float targetThumbX = paused ? 0.0f : SwitchThumbOnX;
        if (animateStatus && previousPaused != paused) {
            // 监听/暂停状态切换时，圆球通过 XAML Facade Translation 平滑左右滑动（160ms），圆点轻柔微弹。
            const float fromThumbX = previousPaused ? 0.0f : SwitchThumbOnX;
            AnimateTranslationX(switchThumb, fromThumbX, targetThumbX, 0.16, TraySwitchSlideResource, NativeAnimationsEnabled());
            AnimatePulseScale(dot, 1.24f, 0.18, L"VPaste.TrayDotPulse");
        } else {
            StopResourceAnimation(switchThumb, TraySwitchSlideResource);
            switchThumb.Translation({targetThumbX, 0.0f, 0.0f});
        }
        if (Visible() && previousHeight != ContentHeight(updateReady) * textScale) Place();
    }

    void Show(JsonObject const &data) {
        const auto started = GetTickCount64();
        const bool cold = !window;
        const auto readRect = [&data](const wchar_t *key) {
            const auto array = data.GetNamedArray(key);
            return RECT{static_cast<LONG>(array.GetNumberAt(0)), static_cast<LONG>(array.GetNumberAt(1)),
                static_cast<LONG>(array.GetNumberAt(2)), static_cast<LONG>(array.GetNumberAt(3))};
        };
        placement = {readRect(L"anchor"), readRect(L"workArea"), readRect(L"monitorArea"), data.GetNamedNumber(L"dpiScale")};
        winrt::check_hresult(placement.monitor.right > placement.monitor.left && placement.monitor.bottom > placement.monitor.top &&
            placement.dpiScale > 0 && data.GetNamedNumber(L"textScale") > 0 ? S_OK : E_INVALIDARG);
        if (cold) Build();
        // Older navigation completions must not close a newer popup.
        // A pending pause or update stays guarded across a rapid reopen.
        pending[Main] = pending[Settings] = pending[Quit] = 0;
        if (!Visible()) {
            timedDropdownOpen = false;
            if (timedSelect) {
                suppressTimedSelection = true;
                timedSelect.SelectedIndex(-1);
                suppressTimedSelection = false;
            }
        }
        Update(data); Place(); root.UpdateLayout();
        mouseWasDown = MousePressed();
        ShowWindow(window, SW_SHOWNOACTIVATE);
        // 弹出时对内部菜单列表做克制的轻柔上浮淡入，首帧即响应指针点击与键盘导航。
        SlideUpFadeFeedback(list, 8.0f, NativeAnimationsEnabled(), 0.14);
        (void)ActivateWindowFromBackground(window);
        FocusFirst();
        if (Visible()) SetTimer(window, OutsideClickTimer, OutsideClickIntervalMs, nullptr);
        std::fprintf(stderr, "WinUI tray shown: cold=%d elapsed_ui_ms=%llu\n", cold,
            static_cast<unsigned long long>(GetTickCount64() - started));
    }
};

TrayWindow::TrayWindow(Request request) : impl_(std::make_shared<Impl>(std::move(request))) {}
TrayWindow::~TrayWindow() = default;
void TrayWindow::Show(JsonObject const &data) { impl_->Show(data); }
void TrayWindow::Update(JsonObject const &data) { impl_->Update(data); }
void TrayWindow::Complete(std::uint64_t request, bool succeeded) { impl_->Complete(request, succeeded); }

#ifdef _DEBUG
HWND TrayWindow::Handle() const { return impl_->window; }
FrameworkElement TrayWindow::TestRoot() const { return impl_->root; }

winrt::Windows::Foundation::IAsyncAction TestTrayWindow(TrayWindow &tray, std::uint32_t &stage) {
    auto &popup = *tray.impl_;
    auto require = [](bool condition) { winrt::check_hresult(condition ? S_OK : E_FAIL); };
    stage = 27802;
    for (int frame = 0; frame < 15 && !popup.buttons[Quit].IsLoaded(); ++frame) co_await NextNativeFrame();
    popup.root.UpdateLayout();
    RECT bounds{};
    require(popup.Visible() && GetWindowRect(popup.window, &bounds) && !GetWindow(popup.window, GW_OWNER) &&
        bounds.right - bounds.left == static_cast<LONG>(ContentWidth) &&
        bounds.bottom - bounds.top == static_cast<LONG>(ContentHeight(false)) &&
        bounds.left == 390 - static_cast<LONG>(ContentWidth) / 2 && bounds.bottom == 478);
    stage = 27803;
    const auto rowFits = [&popup](FrameworkElement const &element, double height, double lastEdge) {
        const auto origin = element.TransformToVisual(popup.list).TransformPoint({0, 0});
        return element.IsLoaded() && std::abs(element.ActualWidth() - (ContentWidth - Inset * 2)) < 0.5 &&
            std::abs(element.ActualHeight() - height) < 0.5 && origin.Y + element.ActualHeight() <= lastEdge + 0.5;
    };
    require(rowFits(popup.buttons[Status], StatusHeight, 49) && rowFits(popup.timedRow, RowHeight, 85) &&
        rowFits(popup.buttons[Main], RowHeight, 121) && rowFits(popup.buttons[Settings], RowHeight, 157) &&
        rowFits(popup.buttons[Quit], RowHeight, 202) &&
        popup.timedLabel.Text() == L"定时暂停" && popup.timedIcon &&
        popup.timedSelect && popup.timedSelect.PlaceholderText() == L"时长" &&
        std::abs(popup.timedSelect.ActualWidth() - TimedSelectWidth) < 0.5 &&
        popup.timedSelect.SelectedIndex() == -1 &&
        popup.timedSelect.Items().Size() == TimedOptionCount &&
        popup.timedOptionItems[0].Content().as<winrt::hstring>() == L"5 分钟" &&
        popup.timedOptionItems[3].Content().as<winrt::hstring>() == L"1 小时" &&
        popup.timedOptionItems[ManualOptionIndex].Content().as<winrt::hstring>() == L"手动恢复" &&
        popup.buttons[UpdateRow].Visibility() == Visibility::Collapsed &&
        popup.buttons[Quit].FontSize() == 13 &&
        popup.statusLabel.Text() == L"剪贴板记录" &&
        popup.statusSubtitle.Text() == L"正在监听新复制内容" &&
        popup.statusLabel.FontSize() == StatusFontSize &&
        popup.statusSubtitle.FontSize() == StatusSubtitleFontSize &&
        popup.switchTrack && popup.switchThumb &&
        std::abs(popup.switchTrack.Width() - SwitchTrackWidth) < 0.5 &&
        std::abs(popup.switchTrack.Height() - SwitchTrackHeight) < 0.5 &&
        std::abs(popup.switchThumb.Translation().x - SwitchThumbOnX) < 0.1f &&
        !popup.switchTrack.IsHitTestVisible() && !popup.switchThumb.IsHitTestVisible() &&
        popup.quitSeparator && popup.quitSeparator.Height() == 1 &&
        popup.quitSeparator.Margin().Left == 12 && popup.quitSeparator.Margin().Right == 12 &&
        popup.rowIcons[UpdateRow] && popup.rowIcons[Main] && popup.rowIcons[Settings] && popup.rowIcons[Quit] &&
        popup.mainShortcutLabel && popup.mainShortcutLabel.Visibility() == Visibility::Collapsed);
    stage = 27804;
    const auto profile = JsonObject::Parse(LR"({"paused":true,"updateReady":false,"theme":"dark","textScale":1,"mainShortcut":"Alt+V"})");
    UseLanguage(true);
    popup.Update(profile);
    RECT afterPause{};
    require(popup.Visible() && GetWindowRect(popup.window, &afterPause) && EqualRect(&bounds, &afterPause) &&
        popup.root.RequestedTheme() == ElementTheme::Dark &&
        popup.statusLabel.Text() == L"Clipboard history" &&
        popup.statusSubtitle.Text() == L"Monitoring paused" &&
        AutomationProperties::GetName(popup.buttons[Status]) == L"Clipboard history, Monitoring paused" &&
        std::abs(popup.switchThumb.Translation().x) < 0.1f &&
        popup.timedLabel.Text() == L"Timed Pause" &&
        popup.timedSelect.PlaceholderText() == L"Time" &&
        popup.timedOptionItems[0].Content().as<winrt::hstring>() == L"5 min" &&
        popup.timedOptionItems[3].Content().as<winrt::hstring>() == L"1 hour" &&
        popup.timedOptionItems[ManualOptionIndex].Content().as<winrt::hstring>() == L"Until resumed" &&
        popup.rowLabels[Main].Text() == L"Show main window" &&
        popup.mainShortcutLabel.Visibility() == Visibility::Visible && popup.mainShortcutLabel.Text() == L"Alt+V");
    stage = 27805;
    profile.SetNamedValue(L"updateReady", winrt::Windows::Data::Json::JsonValue::CreateBooleanValue(true));
    popup.Update(profile);
    co_await NextNativeFrame();
    popup.root.UpdateLayout();
    RECT withUpdate{};
    const auto sepY = popup.quitSeparator.TransformToVisual(popup.list).TransformPoint({0, 0}).Y;
    const auto updateY = popup.buttons[UpdateRow].TransformToVisual(popup.list).TransformPoint({0, 0}).Y;
    const auto quitY = popup.buttons[Quit].TransformToVisual(popup.list).TransformPoint({0, 0}).Y;
    require(popup.Visible() && GetWindowRect(popup.window, &withUpdate) &&
        withUpdate.bottom - withUpdate.top == static_cast<LONG>(ContentHeight(true)) &&
        rowFits(popup.buttons[UpdateRow], RowHeight, 202) && rowFits(popup.buttons[Quit], RowHeight, 238) &&
        sepY < updateY && updateY < quitY &&
        popup.rowLabels[UpdateRow].Text() == L"Update and restart");
    stage = 27806;
    // 验证倒计时展示、480px 矮屏仍恒定紧凑贴紧锚底、以及下拉展开期间 WA_INACTIVE 不误关托盘。
    popup.Update(JsonObject::Parse(LR"({"paused":true,"remainingMinutes":14,"updateReady":true,"theme":"dark","textScale":1})"));
    require(popup.statusSubtitle.Text() == L"Paused · 14 min left" &&
        AutomationProperties::GetName(popup.buttons[Status]) == L"Clipboard history, Paused · 14 min left");
    popup.Update(JsonObject::Parse(LR"({"paused":true,"remainingMinutes":null,"updateReady":true,"theme":"dark","textScale":1})"));
    require(popup.statusSubtitle.Text() == L"Monitoring paused");
    const auto savedPlacement = popup.placement;
    popup.placement = {{378, 360, 402, 384}, {0, 0, 640, 420}, {0, 0, 640, 480}, 1.0};
    popup.Place();
    RECT shortScreenRect{};
    require(GetWindowRect(popup.window, &shortScreenRect) &&
        shortScreenRect.bottom == 358 &&
        shortScreenRect.bottom - shortScreenRect.top == static_cast<LONG>(ContentHeight(true)));
    popup.placement = savedPlacement;
    popup.Place();
    // 打开右侧 ComboBox 下拉框后：托盘高度保持不变，自有 popup 内部点击与自有窗口激活均不误关托盘，Esc 优先收起下拉框。
    popup.timedSelect.IsDropDownOpen(true);
    for (int frame = 0; frame < 15 && !popup.timedDropdownOpen; ++frame) co_await NextNativeFrame();
    RECT whileOpen{};
    require(popup.timedDropdownOpen && GetWindowRect(popup.window, &whileOpen) && EqualRect(&whileOpen, &withUpdate));
    HWND ownedPopup = nullptr;
    struct OwnedPopupSearch {
        TrayWindow::Impl const *impl;
        HWND found;
    } search{&popup, nullptr};
    EnumThreadWindows(GetCurrentThreadId(), [](HWND hwnd, LPARAM param) -> BOOL {
        auto *ctx = reinterpret_cast<OwnedPopupSearch *>(param);
        if (hwnd != ctx->impl->window && IsWindowVisible(hwnd) && ctx->impl->IsOwnedPopupWindow(hwnd)) {
            ctx->found = hwnd;
            return FALSE;
        }
        return TRUE;
    }, reinterpret_cast<LPARAM>(&search));
    ownedPopup = search.found;
    if (ownedPopup) {
        RECT popupRect{};
        require(GetWindowRect(ownedPopup, &popupRect));
        // 点击自有下拉弹窗内部坐标绝不可误关托盘窗。
        const POINT insideOwned{(popupRect.left + popupRect.right) / 2, (popupRect.top + popupRect.bottom) / 2};
        popup.ObservePress(false, insideOwned);
        popup.ObservePress(true, insideOwned);
        require(popup.Visible() && popup.timedDropdownOpen);
        SendMessageW(popup.window, WM_ACTIVATE, WA_INACTIVE, reinterpret_cast<LPARAM>(ownedPopup));
        require(popup.Visible() && popup.timedDropdownOpen);
    }
    SendMessageW(popup.window, WM_ACTIVATE, WA_INACTIVE, 0);
    require(popup.Visible() && popup.timedDropdownOpen);
    require(popup.HandleKey(VK_ESCAPE) && popup.Visible());
    for (int frame = 0; frame < 15 && popup.timedDropdownOpen; ++frame) co_await NextNativeFrame();
    require(!popup.timedDropdownOpen && popup.Visible());
    stage = 27807;
    popup.ObservePress(false, {});
    popup.ObservePress(true, {withUpdate.left + 1, withUpdate.top + 1});
    const POINT outside{withUpdate.left - 1, withUpdate.top - 1};
    popup.ObservePress(true, outside); // A drag out isn't a new click.
    require(popup.Visible());
    popup.ObservePress(false, outside);
    popup.ObservePress(true, outside);
    require(!popup.Visible());
    stage = 27807;
    // 验证键盘上下/Home/End 在状态卡、右侧 ComboBox 与所有常规按钮之间顺畅切换。
    ShowWindow(popup.window, SW_SHOWNOACTIVATE);
    const auto &first = popup.buttons[Status];
    (void)first.Focus(FocusState::Keyboard);
    popup.FocusOpeningRow();
    require(Input::FocusManager::GetFocusedElement(popup.root.XamlRoot()) == first &&
        first.FocusState() == FocusState::Pointer && first.UseSystemFocusVisuals());
    require(popup.HandleKey(VK_DOWN) && popup.timedSelect.FocusState() == FocusState::Keyboard);
    require(popup.HandleKey(VK_DOWN) && popup.buttons[Main].FocusState() == FocusState::Keyboard);
    require(popup.HandleKey(VK_DOWN) && popup.buttons[Settings].FocusState() == FocusState::Keyboard);
    require(popup.HandleKey(VK_DOWN) && popup.buttons[UpdateRow].FocusState() == FocusState::Keyboard);
    require(popup.HandleKey(VK_DOWN) && popup.buttons[Quit].FocusState() == FocusState::Keyboard);
    require(popup.HandleKey(VK_HOME) && first.FocusState() == FocusState::Keyboard);
    require(popup.HandleKey(VK_END) && popup.buttons[Quit].FocusState() == FocusState::Keyboard);
    popup.Hide();
    ShowWindow(popup.window, SW_SHOWNOACTIVATE);
    popup.FocusOpeningRow();
    require(first.FocusState() == FocusState::Pointer);
    require(popup.HandleKey(VK_ESCAPE) && !popup.Visible());
}
#endif
}
