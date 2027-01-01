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
// 放宽托盘弹出宽度以兼容西语、葡语等长文案（含右侧开关与快捷键提示）而不截断。
constexpr double ContentWidth = 280, Inset = 5, Spacing = 2, StatusHeight = 44, RowHeight = 34, OptionHeight = 30;
constexpr double SeparatorHeight = 7;
constexpr double MenuFontSize = 13, OptionFontSize = 12.5, StatusFontSize = 12.5, StatusSubtitleFontSize = 10.5, ShortcutFontSize = 11.5;
constexpr double SwitchTrackWidth = 34, SwitchTrackHeight = 18, SwitchThumbSize = 12;
constexpr float SwitchThumbOnX = 16.0f;
constexpr double IconGap = 2;
constexpr std::array Commands{
    L"pause", L"timedPause", L"pauseFor", L"pauseFor", L"pauseFor", L"pauseFor", L"pauseUntilResumed",
    L"showMain", L"settings", L"update", L"quit",
};
constexpr std::size_t Status = 0, Timed = 1, FirstOption = 2, UntilResumed = 6, Main = 7, Settings = 8,
    UpdateRow = 9, Quit = 10;
constexpr std::array PauseMinutes{5, 15, 30, 60};
static_assert(FirstOption + PauseMinutes.size() == UntilResumed && Quit + 1 == Commands.size());

constexpr bool IsPauseOption(std::size_t index) { return index >= FirstOption && index <= UntilResumed; }
constexpr int OptionMinutes(std::size_t index) {
    return index >= FirstOption && index < UntilResumed ? PauseMinutes[index - FirstOption] : 0;
}

constexpr double ContentHeight(bool update, bool timedOpen = false) {
    return Inset * 2 + StatusHeight + SeparatorHeight + Spacing + (RowHeight + Spacing) * (update ? 5 : 4) +
        (timedOpen ? (OptionHeight + Spacing) * static_cast<double>(PauseMinutes.size() + 1) : 0);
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

    constexpr RECT ClientRect(double textScale, bool update, bool timedOpen = false) const {
        const auto scale = dpiScale * textScale;
        const auto pixels = [scale](double dips) { return static_cast<LONG>(dips * scale + 0.5); };
        const auto width = pixels(ContentWidth);
        const auto height = pixels(ContentHeight(update, timedOpen));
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
            // Opening the options grows away from the icon and keeps the anchored edge.
            const auto open = Placement{{-26, 872, -2, 896}, {-1920, -180, 0, 900 - thickness}, screen, scale}.ClientRect(1, true, true);
            if (open.bottom != bottom.bottom || open.top >= bottom.top || open.top < screen.top || open.left != bottom.left) return false;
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
    FontIcon timedChevron{nullptr};
    Border dot{nullptr}, switchTrack{nullptr}, switchThumb{nullptr}, quitSeparator{nullptr};
    std::array<Button, Commands.size()> buttons{nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
        nullptr, nullptr, nullptr, nullptr, nullptr};
    std::array<Button::Click_revoker, Commands.size()> buttonClicks{};
    std::array<UIElement::PreviewKeyDown_revoker, Commands.size()> buttonKeyDowns{};
    UIElement::PreviewKeyDown_revoker rootPreviewKeyDown{};
    FrameworkElement::ActualThemeChanged_revoker rootActualThemeChanged{};
    FrameworkElement::Loaded_revoker rootLoaded{};
    std::array<TextBlock, Commands.size()> rowLabels{nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
        nullptr, nullptr, nullptr, nullptr, nullptr};
    std::array<Grid, Commands.size()> rowIcons{nullptr, nullptr, nullptr, nullptr, nullptr, nullptr,
        nullptr, nullptr, nullptr, nullptr, nullptr};
    std::array<std::uint64_t, Commands.size()> pending{};
    std::array<bool, Commands.size()> pointerClickPending{};
    Placement placement{};
    double textScale = 1;
    bool paused = false, updateReady = false, mouseWasDown = false, statusInitialized = false;
    bool timedOpen = false;
    bool timedOpenedByPointer = false;
    std::uint64_t timedOpenedAt = 0;
    winrt::hstring mainShortcut;
    ElementTheme theme = ElementTheme::Default;

    ~Impl() { Destroy(); }

    void Destroy() noexcept {
        // 强异常安全清理：撤销事件、解绑并关闭 XAML Source、清空半初始化控件，再销毁并置空 HWND。
        for (auto &revoker : buttonClicks) {
            try { revoker.revoke(); } catch (...) {}
        }
        try { rootPreviewKeyDown.revoke(); } catch (...) {}
        try { rootActualThemeChanged.revoke(); } catch (...) {}
        try { rootLoaded.revoke(); } catch (...) {}
        for (auto &revoker : buttonKeyDowns) {
            try { revoker.revoke(); } catch (...) {}
        }
        pointerClickPending.fill(false);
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
        timedChevron = nullptr;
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
                if (LOWORD(wparam) == WA_INACTIVE) self->Hide();
                break;
            case WM_CLOSE: self->Hide(); return 0;
            case WM_KEYDOWN:
                if (wparam == VK_ESCAPE) { self->Hide(); return 0; }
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
                button.Height(i == Status ? StatusHeight : IsPauseOption(i) ? OptionHeight : RowHeight);
                button.FontSize(MenuFontSize); button.FontWeight(FontWeights::Medium());
                // The viewport accounts for the host's text scale, once.
                button.IsTextScaleFactorEnabled(false);
                button.CornerRadius(UniformRadius(8));
                button.Padding(Thickness{10.0, 0, 10.0, 0});
                button.HorizontalAlignment(HorizontalAlignment::Stretch);
                button.HorizontalContentAlignment(HorizontalAlignment::Stretch);
                AutomationProperties::SetAutomationId(button, L"VPasteTray-" + winrt::hstring{Commands[i]} +
                    (OptionMinutes(i) > 0 ? winrt::to_hstring(OptionMinutes(i)) : winrt::hstring{}));
                if (IsPauseOption(i)) button.Visibility(Visibility::Collapsed);
                // 追踪指针按下与键盘激活，仅对指针展开后的指针双击余波启用防误触护栏。
                button.AddHandler(UIElement::PointerPressedEvent(),
                    winrt::box_value(Input::PointerEventHandler([weak, i](auto const &, auto const &) {
                        if (const auto self = weak.lock()) self->pointerClickPending[i] = true;
                    })), true);
                buttonKeyDowns[i] = button.PreviewKeyDown(winrt::auto_revoke, [weak, i](auto const &, auto const &) {
                    if (const auto self = weak.lock()) self->pointerClickPending[i] = false;
                });
                buttonClicks[i] = button.Click(winrt::auto_revoke, [weak, i](auto const &, auto const &) {
                    if (const auto self = weak.lock()) {
                        const bool fromPointer = std::exchange(self->pointerClickPending[i], false);
                        self->Invoke(i, fromPointer);
                    }
                });
                list.Children().Append(button);
                buttons[i] = button;
            }
            BuildStatus();
            BuildActionRow(Timed, CardArtwork::TimedPause, false);
            BuildTimedPause();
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

    // The options open inside the menu. A flyout would be a second window, and
    // a press outside this one closes the menu.
    void BuildTimedPause() {
        const auto row = buttons[Timed].Content().as<Grid>();
        ColumnDefinition chevronColumn;
        chevronColumn.Width(GridLength{1, GridUnitType::Auto});
        row.ColumnDefinitions().Append(chevronColumn);
        timedChevron = FontIcon();
        timedChevron.Glyph(L"\uE70D");
        timedChevron.FontSize(10);
        timedChevron.IsTextScaleFactorEnabled(false);
        timedChevron.VerticalAlignment(VerticalAlignment::Center);
        timedChevron.IsHitTestVisible(false);
        AutomationProperties::SetAccessibilityView(timedChevron, Automation::Peers::AccessibilityView::Raw);
        Grid::SetColumn(timedChevron, 2);
        row.Children().Append(timedChevron);
        for (auto i = FirstOption; i <= UntilResumed; ++i) {
            TextBlock label;
            label.FontSize(OptionFontSize);
            label.FontWeight(FontWeights::Normal());
            label.IsTextScaleFactorEnabled(false);
            label.TextTrimming(TextTrimming::CharacterEllipsis);
            label.VerticalAlignment(VerticalAlignment::Center);
            // Lines up with the labels of the rows that have an icon.
            label.Margin(Thickness{CompactIconSize + 10, 0, 0, 0});
            rowLabels[i] = label;
            buttons[i].Padding(Thickness{10.0, 0, 6.0, 0});
            buttons[i].Content(label);
        }
    }

    void SetTimedOpen(bool open, bool fromPointer = false) {
        if (timedOpen == open) return;
        timedOpen = open;
        timedOpenedByPointer = open && fromPointer;
        timedOpenedAt = timedOpenedByPointer ? GetTickCount64() : 0;
        for (auto i = FirstOption; i <= UntilResumed; ++i)
            buttons[i].Visibility(open ? Visibility::Visible : Visibility::Collapsed);
        timedChevron.Glyph(open ? L"\uE70E" : L"\uE70D");
        if (Visible()) Place();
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
            applyThemeAccent(rowIcons[Timed]);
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
        // 更新与退出使用克制的语义点睛色，主窗口与设置使用主题强调点睛色。
        applyAccent(rowIcons[UpdateRow], 0x16734B, 0x65D9A0);
        applyThemeAccent(rowIcons[Timed]);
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
        const auto bounds = placement.ClientRect(textScale, updateReady, timedOpen);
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
        if (key == VK_ESCAPE) { Hide(); return true; }
        if (key != VK_UP && key != VK_DOWN && key != VK_HOME && key != VK_END) return false;
        const auto focused = Input::FocusManager::GetFocusedElement(root.XamlRoot());
        const auto current = std::find(buttons.begin(), buttons.end(), focused);
        const auto count = static_cast<int>(buttons.size());
        const bool forward = key == VK_DOWN || key == VK_HOME;
        int index = static_cast<int>(current - buttons.begin());
        if (key == VK_HOME || key == VK_END || current == buttons.end()) index = forward ? count - 1 : 0;
        for (int i = 0; i < count; ++i) {
            index = (index + (forward ? 1 : -1) + count) % count;
            const auto &button = buttons[static_cast<std::size_t>(index)];
            if (button.Visibility() == Visibility::Visible && button.IsEnabled() && button.Focus(FocusState::Keyboard)) break;
        }
        return true;
    }

    void Hide() noexcept {
        if (!window) return;
        KillTimer(window, OutsideClickTimer);
        if (Visible()) ShowWindow(window, SW_HIDE);
    }

    void ObservePress(bool pressed, POINT cursor) {
        const auto wasDown = std::exchange(mouseWasDown, pressed);
        if (!Visible() || !pressed || wasDown) return;
        RECT bounds{};
        if (GetWindowRect(window, &bounds) && !PtInRect(&bounds, cursor)) Hide();
    }

    void CheckOutsidePress() {
        POINT cursor{};
        if (GetCursorPos(&cursor)) ObservePress(MousePressed(), cursor);
    }

    void Invoke(std::size_t i, bool fromPointer = false) {
        if (!Visible() || pending[i] || (i == UpdateRow && !updateReady)) return;
        if (i == Timed) { SetTimedOpen(!timedOpen, fromPointer); return; }
        const bool changesPause = i == Status || IsPauseOption(i);
        // One pause change at a time, so the state shown is the state it changes.
        if (changesPause && std::any_of(pending.begin(), pending.begin() + UntilResumed + 1,
            [](auto id) { return id != 0; })) return;
        // 仅在指针展开定时暂停后的双击时间窗内拦截指针余波点击，键盘与 UIA 激活始终放行。
        if (IsPauseOption(i) && (!timedOpen ||
            (fromPointer && timedOpenedByPointer && GetTickCount64() - timedOpenedAt < GetDoubleClickTime()))) return;
        RECT bounds{}; winrt::check_bool(GetWindowRect(window, &bounds));
        pending[i] = request({Commands[i], {bounds.left + (bounds.right - bounds.left) / 2,
            bounds.top + (bounds.bottom - bounds.top) / 2}, OptionMinutes(i), paused});
        if (pending[i] && (changesPause || i == UpdateRow)) {
            // Keep keyboard focus during the short request. Invoke already
            // suppresses re-entry until the shared command replies.
            buttons[i].Opacity(0.72);
        }
    }

    void Complete(std::uint64_t id, bool success) {
        if (!id) return;
        const auto item = std::find(pending.begin(), pending.end(), id);
        if (item == pending.end()) return;
        *item = 0;
        const auto index = static_cast<std::size_t>(item - pending.begin());
        buttons[index].Opacity(1);
        if (success && (index == Main || index == Settings || index == Quit)) Hide();
        if (success && IsPauseOption(index)) SetTimedOpen(false);
    }

    void Update(JsonObject const &data) {
        if (!window) return;
        const auto previousHeight = ContentHeight(updateReady, timedOpen) * textScale;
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
        rowLabels[Timed].Text(timedText);
        AutomationProperties::SetName(buttons[Timed], timedText);
        for (auto i = FirstOption; i <= UntilResumed; ++i) {
            const auto minutes = OptionMinutes(i);
            const auto optionText = minutes == 0 ? Text(L"Pause until resumed manually")
                : minutes == 60 ? Text(L"Pause for 1 hour")
                : winrt::hstring{FormatLabel(L"Pause for {minutes} minutes", L"{minutes}", std::to_wstring(minutes))};
            rowLabels[i].Text(optionText);
            AutomationProperties::SetName(buttons[i], optionText);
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
        if (Visible() && previousHeight != ContentHeight(updateReady, timedOpen) * textScale) Place();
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
        if (!Visible()) SetTimedOpen(false);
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
    const auto rowFits = [&popup](std::size_t i, double height, double lastEdge) {
        const auto &button = popup.buttons[i];
        const auto origin = button.TransformToVisual(popup.list).TransformPoint({0, 0});
        return button.IsLoaded() && std::abs(button.ActualWidth() - (ContentWidth - Inset * 2)) < 0.5 &&
            std::abs(button.ActualHeight() - height) < 0.5 && origin.Y + button.ActualHeight() <= lastEdge + 0.5;
    };
    require(rowFits(Status, StatusHeight, 49) && rowFits(Timed, RowHeight, 85) && rowFits(Main, RowHeight, 121) &&
        rowFits(Settings, RowHeight, 157) && rowFits(Quit, RowHeight, 202) &&
        popup.buttons[FirstOption].Visibility() == Visibility::Collapsed &&
        popup.buttons[UntilResumed].Visibility() == Visibility::Collapsed &&
        popup.rowLabels[Timed].Text() == L"定时暂停" && popup.rowIcons[Timed] &&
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
        rowFits(UpdateRow, RowHeight, 202) && rowFits(Quit, RowHeight, 238) &&
        sepY < updateY && updateY < quitY &&
        popup.rowLabels[UpdateRow].Text() == L"Update and restart");
    stage = 27806;
    // 夹具 1（足高保锚）：展开定时暂停后仍贴紧锚底，不发生偏移。
    popup.Update(JsonObject::Parse(LR"({"paused":true,"remainingMinutes":14,"updateReady":true,"theme":"dark","textScale":1})"));
    require(popup.statusSubtitle.Text() == L"Paused · 14 min left" &&
        AutomationProperties::GetName(popup.buttons[Status]) == L"Clipboard history, Paused · 14 min left");
    popup.Update(JsonObject::Parse(LR"({"paused":true,"remainingMinutes":null,"updateReady":true,"theme":"dark","textScale":1})"));
    require(popup.statusSubtitle.Text() == L"Monitoring paused");
    // 使用指针方式展开定时暂停，验证双击时间窗内拦截指针余波、但立即放行键盘/UIA。
    popup.Invoke(Timed, true);
    co_await NextNativeFrame();
    popup.root.UpdateLayout();
    RECT withOptions{};
    require(popup.timedOpen && popup.pending[Timed] == 0 && GetWindowRect(popup.window, &withOptions) &&
        withOptions.bottom == withUpdate.bottom &&
        withOptions.bottom - withOptions.top == static_cast<LONG>(ContentHeight(true, true)) &&
        rowFits(FirstOption, OptionHeight, 117) && rowFits(UntilResumed, OptionHeight, 245) &&
        rowFits(Main, RowHeight, 281) &&
        popup.rowLabels[FirstOption].Text() == L"Pause for 5 minutes" &&
        popup.rowLabels[FirstOption + 3].Text() == L"Pause for 1 hour" &&
        popup.rowLabels[UntilResumed].Text() == L"Pause until resumed manually");
    // 负对照：指针展开后 <500ms 内的第二次指针点击必须被拦截。
    popup.Invoke(UntilResumed, true);
    require(popup.pending[UntilResumed] == 0);
    // 同在指针展开后的 <500ms 护栏期内（未清零 timedOpenedAt）：验证真实键盘 Enter 消息经由
    // InputSiteWindowClass -> button.PreviewKeyDown（清除残留 pointerClickPending）-> Click -> Invoke(..., false) 立即放行。
    {
        HWND inputSite = nullptr;
        EnumChildWindows(popup.window, [](HWND child, LPARAM result) -> BOOL {
            wchar_t kind[64]{};
            if (!GetClassNameW(child, kind, 64) || std::wstring_view{kind} != L"InputSiteWindowClass") return TRUE;
            *reinterpret_cast<HWND *>(result) = child;
            return FALSE;
        }, reinterpret_cast<LPARAM>(&inputSite));
        require(inputSite != nullptr && GetWindowThreadProcessId(inputSite, nullptr) == GetCurrentThreadId());
        require(popup.buttons[FirstOption].Focus(FocusState::Keyboard));
        co_await NextNativeFrame();
        // 故意置位残留指针标志，验证真实键盘 PreviewKeyDown 会先将其清零再由 Click 放行。
        popup.pointerClickPending[FirstOption] = true;
        const auto bits = 1u | (MapVirtualKeyW(VK_RETURN, MAPVK_VK_TO_VSC) << 16);
        const auto elapsedBeforeKey = GetTickCount64() - popup.timedOpenedAt;
        require(elapsedBeforeKey < GetDoubleClickTime());
        winrt::check_bool(PostMessageW(inputSite, WM_KEYDOWN, VK_RETURN, static_cast<LPARAM>(bits)));
        co_await NextNativeFrame();
        winrt::check_bool(PostMessageW(inputSite, WM_KEYUP, VK_RETURN, static_cast<LPARAM>(bits | (3u << 30))));
        for (int frame = 0; frame < 15 && popup.pending[FirstOption] == 0; ++frame) co_await NextNativeFrame();
        const auto elapsedAfterKey = GetTickCount64() - popup.timedOpenedAt;
        std::fprintf(stderr,
            "WinUI tray pointer-guard keyboard bypass check: pending=%llu elapsedMs=%llu dblClickMs=%u pointerFlag=%d\n",
            static_cast<unsigned long long>(popup.pending[FirstOption]),
            static_cast<unsigned long long>(elapsedAfterKey),
            static_cast<unsigned>(GetDoubleClickTime()),
            popup.pointerClickPending[FirstOption] ? 1 : 0);
        require(popup.pending[FirstOption] != 0 && !popup.pointerClickPending[FirstOption] &&
            elapsedAfterKey < GetDoubleClickTime());
        popup.Complete(popup.pending[FirstOption], false);
        require(popup.pending[FirstOption] == 0 && popup.timedOpen);
    }
    // 夹具 2（矮屏钳制）：屏幕高度不足以在锚点上方展开时，产品窗口必须合法钳制在屏幕顶部 [0, 403]。
    const auto savedPlacement = popup.placement;
    popup.placement = {{378, 360, 402, 384}, {0, 0, 640, 420}, {0, 0, 640, 480}, 1.0};
    popup.Place();
    RECT clampedOptions{};
    require(GetWindowRect(popup.window, &clampedOptions) &&
        clampedOptions.top == 0 &&
        clampedOptions.bottom == static_cast<LONG>(ContentHeight(true, true)));
    popup.placement = savedPlacement;
    popup.Invoke(Timed, false);
    require(!popup.timedOpen && popup.buttons[FirstOption].Visibility() == Visibility::Collapsed);
    popup.Place();
    stage = 27807;
    popup.ObservePress(false, {});
    popup.ObservePress(true, {withUpdate.left + 1, withUpdate.top + 1});
    const POINT outside{withUpdate.left - 1, withUpdate.top - 1};
    popup.ObservePress(true, outside); // A drag out isn't a new click.
    require(popup.Visible());
    popup.ObservePress(false, outside);
    popup.ObservePress(true, outside);
    require(!popup.Visible());
    stage = 27811;
    // Check the opening focus transition in the real controls even when the
    // isolated desktop cannot take physical foreground from Explorer.
    ShowWindow(popup.window, SW_SHOWNOACTIVATE);
    const auto &first = popup.buttons[Status];
    (void)first.Focus(FocusState::Keyboard);
    popup.FocusOpeningRow();
    require(Input::FocusManager::GetFocusedElement(popup.root.XamlRoot()) == first &&
        first.FocusState() == FocusState::Pointer && first.UseSystemFocusVisuals());
    require(popup.HandleKey(VK_DOWN) && popup.buttons[Timed].FocusState() == FocusState::Keyboard);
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
