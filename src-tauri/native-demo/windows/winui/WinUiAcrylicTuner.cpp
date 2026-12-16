#include "WinUiAcrylicTuner.h"

#ifdef _DEBUG

#include "WinUiAppearance.h"
#include "WinUiGeometry.h"

#include <dwmapi.h>
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <fstream>
#include <sstream>
#include <utility>

#include <winrt/Microsoft.UI.h>
#include <winrt/Microsoft.UI.Content.h>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Text.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Graphics.h>

namespace vpaste::winui {
namespace {

constexpr wchar_t kTunerWindowClass[] = L"VPasteWinUiAcrylicTunerWindow";
constexpr wchar_t kTunerWindowTitle[] = L"vPaste 材质与透明度实时调参台 (DEV)";
constexpr wchar_t kPresetFileName[] = L"vpaste-winui-material-preset.json";
constexpr double kTunerDefaultWidthDip = 410.0;
constexpr double kTunerDefaultHeightDip = 680.0;
constexpr double kTunerMinWidthDip = 360.0;
constexpr double kTunerMinHeightDip = 420.0;
constexpr double kEstimatedMainPanelHeightDip = 302.0;

struct SwatchOption {
    const wchar_t *name;
    const char *hex;
    std::uint8_t r;
    std::uint8_t g;
    std::uint8_t b;
};

constexpr std::array<SwatchOption, 4> kLightSwatches = {{
    {L"纯白", "#FFFFFF", 0xFF, 0xFF, 0xFF},
    {L"1.7暖白", "#E8EBE5", 0xE8, 0xEB, 0xE5},
    {L"柔和自然白", "#F4F6F4", 0xF4, 0xF6, 0xF4},
    {L"冷灰白", "#F2F5FA", 0xF2, 0xF5, 0xFA},
}};

constexpr std::array<SwatchOption, 4> kDarkSwatches = {{
    {L"极夜黑", "#080A0D", 0x08, 0x0A, 0x0D},
    {L"1.7深炭", "#12161D", 0x12, 0x16, 0x1D},
    {L"深蓝炭", "#14181F", 0x14, 0x18, 0x1F},
    {L"中性炭灰", "#202020", 0x20, 0x20, 0x20},
}};

constexpr std::array<const wchar_t *, 6> kPresetLabels = {{
    L"正式默认 (2.0)",
    L"旧版默认 (Base)",
    L"方案1 官方Thin",
    L"方案2 平衡通透",
    L"方案3 致敬1.7",
    L"方案4 透底实卡",
}};

struct ScopedFlag {
    bool &flag;
    explicit ScopedFlag(bool &target) : flag(target) { flag = true; }
    ~ScopedFlag() { flag = false; }
};

std::wstring FormatFixed2(double value) {
    wchar_t buf[32]{};
    std::swprintf(buf, std::size(buf), L"%.2f", value);
    return buf;
}

std::wstring FormatPercent(int pct, bool showNativeAt100 = false) {
    wchar_t buf[32]{};
    if (showNativeAt100 && pct >= 100) {
        std::swprintf(buf, std::size(buf), L"%d%% (原生)", pct);
    } else {
        std::swprintf(buf, std::size(buf), L"%d%%", pct);
    }
    return buf;
}

std::wstring CurrentTimeHms() {
    SYSTEMTIME st{};
    GetLocalTime(&st);
    wchar_t buf[32]{};
    std::swprintf(buf, std::size(buf), L"%02u:%02u:%02u", st.wHour, st.wMinute, st.wSecond);
    return buf;
}

std::string CurrentIsoTimestamp() {
    SYSTEMTIME st{};
    GetLocalTime(&st);
    TIME_ZONE_INFORMATION tzi{};
    const DWORD tzResult = GetTimeZoneInformation(&tzi);
    LONG biasMinutes = tzi.Bias;
    if (tzResult == TIME_ZONE_ID_DAYLIGHT) biasMinutes += tzi.DaylightBias;
    else if (tzResult == TIME_ZONE_ID_STANDARD) biasMinutes += tzi.StandardBias;
    const LONG offsetMinutes = -biasMinutes;
    const char sign = offsetMinutes >= 0 ? '+' : '-';
    const LONG absMinutes = std::abs(offsetMinutes);
    char buf[64]{};
    std::snprintf(buf, sizeof(buf), "%04u-%02u-%02uT%02u:%02u:%02u%c%02ld:%02ld",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond,
        sign, absMinutes / 60, absMinutes % 60);
    return buf;
}

std::wstring TempPresetFilePath() {
    wchar_t tempDir[MAX_PATH + 2]{};
    const DWORD len = GetTempPathW(static_cast<DWORD>(std::size(tempDir)), tempDir);
    if (len == 0 || len >= std::size(tempDir)) {
        return std::wstring{kPresetFileName};
    }
    std::wstring path(tempDir, len);
    if (!path.empty() && path.back() != L'\\' && path.back() != L'/') {
        path.push_back(L'\\');
    }
    path += kPresetFileName;
    return path;
}

const char *ModeToString(AcrylicMaterialMode mode) noexcept {
    switch (mode) {
    case AcrylicMaterialMode::Thin: return "thin";
    case AcrylicMaterialMode::Custom: return "custom";
    case AcrylicMaterialMode::Default:
    default: return "default";
    }
}

const char *BorderStyleToString(CardBorderStyle style) noexcept {
    return style == CardBorderStyle::SoftGlass ? "softGlass" : "systemDefault";
}

void AppendProfileJson(std::ostringstream &out, TunerProfile const &p, int indent) {
    const std::string pad(static_cast<std::size_t>(indent), ' ');
    const std::string pad2(static_cast<std::size_t>(indent + 2), ' ');
    const std::string pad4(static_cast<std::size_t>(indent + 4), ' ');
    char lumBuf[16]{};
    char tintBuf[16]{};
    std::snprintf(lumBuf, sizeof(lumBuf), "%.2f", std::clamp(p.luminosityOpacity, 0.0, 1.0));
    std::snprintf(tintBuf, sizeof(tintBuf), "%.2f", std::clamp(p.tintOpacity, 0.0, 1.0));

    out << "{\n";
    out << pad2 << "\"acrylic\": {\n";
    out << pad4 << "\"mode\": \"" << ModeToString(p.mode) << "\",\n";
    out << pad4 << "\"luminosityOpacity\": " << lumBuf << ",\n";
    out << pad4 << "\"tintOpacity\": " << tintBuf << ",\n";
    out << pad4 << "\"tintColor\": \"" << FormatRgbHex(p.tintR, p.tintG, p.tintB) << "\"\n";
    out << pad2 << "},\n";
    out << pad2 << "\"header\": {\n";
    out << pad4 << "\"gradientEnabled\": " << (p.headerGradientEnabled ? "true" : "false") << ",\n";
    out << pad4 << "\"topOpacityPct\": " << p.headerTopOpacityPct << ",\n";
    out << pad4 << "\"bottomOpacityPct\": " << p.headerBottomOpacityPct << ",\n";
    out << pad4 << "\"bottomDivider\": " << (p.headerBottomDivider ? "true" : "false") << ",\n";
    out << pad4 << "\"topHighlight\": " << (p.headerTopHighlight ? "true" : "false") << "\n";
    out << pad2 << "},\n";
    out << pad2 << "\"canvasOverlay\": {\n";
    out << pad4 << "\"enabled\": " << (p.canvasOverlayEnabled ? "true" : "false") << ",\n";
    out << pad4 << "\"topOpacityPct\": " << p.canvasTopOpacityPct << ",\n";
    out << pad4 << "\"bottomOpacityPct\": " << p.canvasBottomOpacityPct << "\n";
    out << pad2 << "},\n";
    out << pad2 << "\"card\": {\n";
    out << pad4 << "\"opacityPct\": " << p.cardOpacityPct << ",\n";
    out << pad4 << "\"borderStyle\": \"" << BorderStyleToString(p.cardBorderStyle) << "\"\n";
    out << pad2 << "}\n";
    out << pad << "}";
}

void StyleToggleButton(winrt::Microsoft::UI::Xaml::Controls::Button const &button, bool active) {
    if (!button) return;
    ApplyStyle(button, active ? L"AccentButtonStyle" : L"DefaultButtonStyle");
}

winrt::Microsoft::UI::Xaml::Controls::TextBlock MakeSectionTitle(std::wstring const &text) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    TextBlock title;
    ApplyStyle(title, L"VPaste.CompactTitle");
    title.Text(text);
    title.FontSize(13);
    return title;
}

winrt::Microsoft::UI::Xaml::Controls::Grid MakeSliderRow(
    std::wstring const &label,
    double minimum,
    double maximum,
    double step,
    winrt::Microsoft::UI::Xaml::Controls::Slider &sliderOut,
    winrt::Microsoft::UI::Xaml::Controls::TextBlock &valueOut) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Microsoft::UI::Xaml::Controls::Primitives;

    Grid container;
    container.RowSpacing(2);
    container.RowDefinitions().Append(RowDefinition{});
    container.RowDefinitions().Append(RowDefinition{});

    Grid headerRow;
    headerRow.ColumnDefinitions().Append(ColumnDefinition{});
    ColumnDefinition rightCol;
    rightCol.Width(GridLength{1, GridUnitType::Auto});
    headerRow.ColumnDefinitions().Append(rightCol);

    TextBlock caption;
    ApplyStyle(caption, L"VPaste.Secondary");
    caption.Text(label);
    caption.VerticalAlignment(VerticalAlignment::Center);

    TextBlock valueText;
    ApplyStyle(valueText, L"VPaste.Secondary");
    valueText.FontWeight(winrt::Microsoft::UI::Text::FontWeights::SemiBold());
    valueText.VerticalAlignment(VerticalAlignment::Center);
    Grid::SetColumn(valueText, 1);

    headerRow.Children().Append(caption);
    headerRow.Children().Append(valueText);

    Slider slider;
    slider.Minimum(minimum);
    slider.Maximum(maximum);
    slider.StepFrequency(step);
    slider.SmallChange(step);
    slider.SnapsTo(SliderSnapsTo::StepValues);
    slider.IsThumbToolTipEnabled(false);
    Grid::SetRow(slider, 1);

    container.Children().Append(headerRow);
    container.Children().Append(slider);

    sliderOut = slider;
    valueOut = valueText;
    return container;
}

winrt::Microsoft::UI::Xaml::Controls::Border WrapGroupCard(
    winrt::Microsoft::UI::Xaml::Controls::StackPanel const &content) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    Border card;
    ApplyStyle(card, L"VPaste.AuxiliaryGroup");
    card.Padding(winrt::Microsoft::UI::Xaml::Thickness{10, 10, 10, 10});
    card.Child(content);
    return card;
}

} // namespace

std::string FormatRgbHex(std::uint8_t r, std::uint8_t g, std::uint8_t b) {
    char buf[16]{};
    std::snprintf(buf, sizeof(buf), "#%02X%02X%02X",
        static_cast<unsigned>(r), static_cast<unsigned>(g), static_cast<unsigned>(b));
    return buf;
}

TunerProfile MakeTunerPreset(int presetIndex, bool dark) noexcept {
    TunerProfile p;
    switch (presetIndex) {
    case 0: // 正式默认 (2.0) — 与主面板正式默认外观完全一致
        return DefaultPanelMaterialProfile(dark);

    case 1: // 旧版默认 (Base) — 保留旧版纯默认作为对比基准
        p.mode = AcrylicMaterialMode::Default;
        if (!dark) {
            p.luminosityOpacity = 0.85;
            p.tintOpacity = 0.00;
            p.tintR = 0xFF; p.tintG = 0xFF; p.tintB = 0xFF;
        } else {
            p.luminosityOpacity = 0.96;
            p.tintOpacity = 0.15;
            p.tintR = 0x20; p.tintG = 0x20; p.tintB = 0x20;
        }
        p.headerGradientEnabled = false;
        p.headerTopOpacityPct = 0;
        p.headerBottomOpacityPct = 0;
        p.headerBottomDivider = false;
        p.headerTopHighlight = false;
        p.canvasOverlayEnabled = false;
        p.canvasTopOpacityPct = 0;
        p.canvasBottomOpacityPct = 0;
        p.cardOpacityPct = 100;
        p.cardBorderStyle = CardBorderStyle::SystemDefault;
        break;

    case 2: // 方案1 官方Thin
        p.mode = AcrylicMaterialMode::Thin;
        if (!dark) {
            p.luminosityOpacity = 0.44;
            p.tintOpacity = 0.00;
            p.tintR = 0xF4; p.tintG = 0xF6; p.tintB = 0xF4;
            p.headerTopOpacityPct = 24;
            p.headerBottomOpacityPct = 10;
        } else {
            p.luminosityOpacity = 0.64;
            p.tintOpacity = 0.15;
            p.tintR = 0x14; p.tintG = 0x18; p.tintB = 0x1F;
            p.headerTopOpacityPct = 7;
            p.headerBottomOpacityPct = 2;
        }
        p.headerGradientEnabled = true;
        p.headerBottomDivider = true;
        p.headerTopHighlight = true;
        p.canvasOverlayEnabled = false;
        p.canvasTopOpacityPct = 0;
        p.canvasBottomOpacityPct = 0;
        p.cardOpacityPct = 90;
        p.cardBorderStyle = CardBorderStyle::SoftGlass;
        break;

    case 3: // 方案2 平衡通透
        p.mode = AcrylicMaterialMode::Custom;
        if (!dark) {
            p.luminosityOpacity = 0.58;
            p.tintOpacity = 0.14;
            p.tintR = 0xF4; p.tintG = 0xF6; p.tintB = 0xF4;
            p.headerTopOpacityPct = 36;
            p.headerBottomOpacityPct = 16;
        } else {
            p.luminosityOpacity = 0.62;
            p.tintOpacity = 0.22;
            p.tintR = 0x14; p.tintG = 0x18; p.tintB = 0x1F;
            p.headerTopOpacityPct = 40;
            p.headerBottomOpacityPct = 22;
        }
        p.headerGradientEnabled = true;
        p.headerBottomDivider = true;
        p.headerTopHighlight = true;
        p.canvasOverlayEnabled = false;
        p.canvasTopOpacityPct = 0;
        p.canvasBottomOpacityPct = 0;
        p.cardOpacityPct = 82;
        p.cardBorderStyle = CardBorderStyle::SoftGlass;
        break;

    case 4: // 方案3 致敬1.7
        p.mode = AcrylicMaterialMode::Custom;
        if (!dark) {
            p.luminosityOpacity = 0.38;
            p.tintOpacity = 0.06;
            p.tintR = 0xE8; p.tintG = 0xEB; p.tintB = 0xE5;
            p.headerTopOpacityPct = 42;
            p.headerBottomOpacityPct = 22;
            p.canvasTopOpacityPct = 14;
            p.canvasBottomOpacityPct = 6;
        } else {
            p.luminosityOpacity = 0.45;
            p.tintOpacity = 0.18;
            p.tintR = 0x0C; p.tintG = 0x10; p.tintB = 0x16;
            p.headerTopOpacityPct = 50;
            p.headerBottomOpacityPct = 34;
            p.canvasTopOpacityPct = 12;
            p.canvasBottomOpacityPct = 22;
        }
        p.headerGradientEnabled = true;
        p.headerBottomDivider = true;
        p.headerTopHighlight = true;
        p.canvasOverlayEnabled = true;
        p.cardOpacityPct = 74;
        p.cardBorderStyle = CardBorderStyle::SoftGlass;
        break;

    case 5: // 方案4 透底实卡
    default:
        p.mode = AcrylicMaterialMode::Custom;
        if (!dark) {
            p.luminosityOpacity = 0.38;
            p.tintOpacity = 0.06;
            p.tintR = 0xE8; p.tintG = 0xEB; p.tintB = 0xE5;
            p.headerTopOpacityPct = 38;
            p.headerBottomOpacityPct = 18;
        } else {
            p.luminosityOpacity = 0.45;
            p.tintOpacity = 0.18;
            p.tintR = 0x0C; p.tintG = 0x10; p.tintB = 0x16;
            p.headerTopOpacityPct = 44;
            p.headerBottomOpacityPct = 24;
        }
        p.headerGradientEnabled = true;
        p.headerBottomDivider = true;
        p.headerTopHighlight = true;
        p.canvasOverlayEnabled = false;
        p.canvasTopOpacityPct = 0;
        p.canvasBottomOpacityPct = 0;
        p.cardOpacityPct = 95;
        p.cardBorderStyle = CardBorderStyle::SoftGlass;
        break;
    }
    return p;
}

std::string SerializeTunerProfilesJson(
    TunerProfile const &light,
    TunerProfile const &dark,
    bool activeDark) {
    std::ostringstream out;
    out << "{\n";
    out << "  \"schema\": \"vpaste.winui.acrylic-tuner.v1\",\n";
    out << "  \"savedAt\": \"" << CurrentIsoTimestamp() << "\",\n";
    out << "  \"activeTheme\": \"" << (activeDark ? "dark" : "light") << "\",\n";
    out << "  \"notes\": {\n";
    out << "    \"mode\": \"default (Base) | thin | custom — DesktopAcrylicController 底层材质模式\",\n";
    out << "    \"luminosityOpacity\": \"0.00~1.00 — 亚克力白雾/雾度压灰浓度\",\n";
    out << "    \"tintOpacity\": \"0.00~1.00 — 亚克力底色染色浓度\",\n";
    out << "    \"tintColor\": \"HEX 色温，如 #F4F6F4 / #14181F\",\n";
    out << "    \"header\": \"顶栏 g_panel.header 玻璃渐变与 1 DIP 底部分隔发丝线/顶部玻璃高光边\",\n";
    out << "    \"canvasOverlay\": \"卡片背面主画布轻渐变叠层（关闭时全透明裸露底层亚克力）\",\n";
    out << "    \"card\": \"卡片本体 row.surface 不透明度(55~100%, 100%=原生实心)与描边风格(systemDefault | softGlass)\"\n";
    out << "  },\n";
    out << "  \"light\": ";
    AppendProfileJson(out, light, 2);
    out << ",\n";
    out << "  \"dark\": ";
    AppendProfileJson(out, dark, 2);
    out << "\n}\n";
    return out.str();
}

AcrylicTunerWindow::AcrylicTunerWindow(
    HWND mainPanelWindow,
    bool initialDark,
    TunerCallbacks cb)
    : mainWindow(mainPanelWindow),
      callbacks(std::move(cb)),
      lightProfile(callbacks.fallbackProfile ? callbacks.fallbackProfile(false) : MakeTunerPreset(0, false)),
      darkProfile(callbacks.fallbackProfile ? callbacks.fallbackProfile(true) : MakeTunerPreset(0, true)),
      activeDark(initialDark) {
    WNDCLASSEXW cls{sizeof(WNDCLASSEXW)};
    cls.lpfnWndProc = WindowProc;
    cls.hInstance = GetModuleHandleW(nullptr);
    cls.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    cls.lpszClassName = kTunerWindowClass;
    if (!RegisterClassExW(&cls) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
        winrt::throw_last_error();
    }

    const DWORD style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME;
    const DWORD exStyle = WS_EX_TOPMOST;
    window = CreateWindowExW(
        exStyle,
        kTunerWindowClass,
        kTunerWindowTitle,
        style,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        420,
        700,
        nullptr,
        nullptr,
        GetModuleHandleW(nullptr),
        this);
    winrt::check_bool(window != nullptr);

    try {
        source = winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource();
        source.Initialize(winrt::Microsoft::UI::GetWindowIdFromWindow(window));
        BuildUi();
        source.Content(root);
        source.SiteBridge().Show();
        UpdateWindowTheme();
        SyncControlsFromProfile();
    } catch (...) {
        if (source) {
            source.Content(nullptr);
            source.Close();
            source = nullptr;
        }
        if (window) {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            DestroyWindow(window);
            window = nullptr;
        }
        throw;
    }
}

AcrylicTunerWindow::~AcrylicTunerWindow() {
    if (source) {
        source.Content(nullptr);
        source.Close();
        source = nullptr;
    }
    if (window) {
        SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        DestroyWindow(window);
        window = nullptr;
    }
}

void AcrylicTunerWindow::BuildUi() {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Microsoft::UI::Xaml::Media;

    root = Grid();
    ApplyStyle(root, L"VPaste.QueueCanvas");

    RowDefinition topRow;
    topRow.Height(GridLength{1, GridUnitType::Auto});
    RowDefinition bodyRow;
    bodyRow.Height(GridLength{1, GridUnitType::Star});
    RowDefinition footerRow;
    footerRow.Height(GridLength{1, GridUnitType::Auto});
    root.RowDefinitions().Append(topRow);
    root.RowDefinitions().Append(bodyRow);
    root.RowDefinitions().Append(footerRow);

    // ===== 顶部固定区（VPaste.AuxiliaryCaption 仅支持 TargetType="Grid"，使用 Grid 承载避免类型异常） =====
    StackPanel topPanel;
    topPanel.Spacing(8);
    topPanel.Padding(Thickness{12, 10, 12, 10});

    // 行 1：标题提示 + 快捷展开主面板
    Grid titleBarRow;
    titleBarRow.ColumnDefinitions().Append(ColumnDefinition{});
    ColumnDefinition showBtnCol;
    showBtnCol.Width(GridLength{1, GridUnitType::Auto});
    titleBarRow.ColumnDefinitions().Append(showBtnCol);

    TextBlock subtitle;
    ApplyStyle(subtitle, L"VPaste.CompactTitle");
    subtitle.Text(L"实时调参 · 拖动滑块即刻生效");
    subtitle.FontSize(13);
    subtitle.VerticalAlignment(VerticalAlignment::Center);

    Button topShowPanelBtn;
    ApplyStyle(topShowPanelBtn, L"AccentButtonStyle");
    topShowPanelBtn.Content(winrt::box_value(L"展开主面板"));
    topShowPanelBtn.Padding(Thickness{10, 4, 10, 4});
    topShowPanelBtn.FontSize(12);
    topShowPanelBtn.Click([this](auto const &, auto const &) {
        if (callbacks.onShowMainPanel) callbacks.onShowMainPanel();
    });
    Grid::SetColumn(topShowPanelBtn, 1);

    titleBarRow.Children().Append(subtitle);
    titleBarRow.Children().Append(topShowPanelBtn);
    topPanel.Children().Append(titleBarRow);

    // 行 2：防失焦锁定开关（打开时默认勾选）
    lockCheck = CheckBox();
    lockCheck.Content(winrt::box_value(L"锁定主面板展开并保持激活态亚克力"));
    lockCheck.IsChecked(true);
    lockCheck.FontSize(12);
    lockCheck.MinHeight(24);
    lockCheck.Checked([this](auto const &, auto const &) {
        if (updatingUi) return;
        lockEnabled = true;
        if (callbacks.onLockChanged) callbacks.onLockChanged(true);
        SetStatusMessage(L"已锁定：切换窗口/点击滑块不隐藏主面板，亚克力保持激活态");
    });
    lockCheck.Unchecked([this](auto const &, auto const &) {
        if (updatingUi) return;
        lockEnabled = false;
        if (callbacks.onLockChanged) callbacks.onLockChanged(false);
        SetStatusMessage(L"已解锁：恢复正常失焦隐藏与非激活态退化表现");
    });
    topPanel.Children().Append(lockCheck);

    // 行 3：浅色 / 深色主题切换（两套参数独立存储，与主面板 DEV 主题联动）
    Grid themeRow;
    themeRow.ColumnSpacing(8);
    themeRow.ColumnDefinitions().Append(ColumnDefinition{});
    themeRow.ColumnDefinitions().Append(ColumnDefinition{});

    lightThemeBtn = Button();
    lightThemeBtn.Content(winrt::box_value(L"浅色 (Light)"));
    lightThemeBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
    lightThemeBtn.FontSize(12);
    lightThemeBtn.Padding(Thickness{8, 5, 8, 5});
    lightThemeBtn.Click([this](auto const &, auto const &) { SwitchTheme(false); });

    darkThemeBtn = Button();
    darkThemeBtn.Content(winrt::box_value(L"深色 (Dark)"));
    darkThemeBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
    darkThemeBtn.FontSize(12);
    darkThemeBtn.Padding(Thickness{8, 5, 8, 5});
    darkThemeBtn.Click([this](auto const &, auto const &) { SwitchTheme(true); });
    Grid::SetColumn(darkThemeBtn, 1);

    themeRow.Children().Append(lightThemeBtn);
    themeRow.Children().Append(darkThemeBtn);
    topPanel.Children().Append(themeRow);

    Grid topCaptionHost;
    ApplyStyle(topCaptionHost, L"VPaste.AuxiliaryCaption");
    topCaptionHost.Children().Append(topPanel);
    Grid::SetRow(topCaptionHost, 0);
    root.Children().Append(topCaptionHost);

    // ===== 中间 ScrollViewer（全部可滚动分组，绝不裁切） =====
    ScrollViewer scroll;
    scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
    scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
    Grid::SetRow(scroll, 1);

    StackPanel content;
    content.Spacing(10);
    content.Padding(Thickness{12, 10, 12, 12});

    // --- 快捷预设卡片（6 档一键载入：正式默认 + 旧版对照 + 4 套候选方案） ---
    {
        StackPanel group;
        group.Spacing(8);
        group.Children().Append(MakeSectionTitle(L"一键载入预设（Light / Dark 独立生效）"));

        Grid presetGrid;
        presetGrid.ColumnSpacing(6);
        presetGrid.RowSpacing(6);
        presetGrid.ColumnDefinitions().Append(ColumnDefinition{});
        presetGrid.ColumnDefinitions().Append(ColumnDefinition{});
        for (int r = 0; r < 3; ++r) {
            RowDefinition rd;
            rd.Height(GridLength{1, GridUnitType::Auto});
            presetGrid.RowDefinitions().Append(rd);
        }

        presetButtons.clear();
        for (int i = 0; i < static_cast<int>(kPresetLabels.size()); ++i) {
            Button btn;
            btn.Content(winrt::box_value(kPresetLabels[static_cast<std::size_t>(i)]));
            btn.HorizontalAlignment(HorizontalAlignment::Stretch);
            btn.FontSize(12);
            btn.Padding(Thickness{6, 5, 6, 5});
            btn.Click([this, i](auto const &, auto const &) { LoadPreset(i); });
            Grid::SetRow(btn, i / 2);
            Grid::SetColumn(btn, i % 2);
            presetGrid.Children().Append(btn);
            presetButtons.push_back(btn);
        }
        group.Children().Append(presetGrid);
        content.Children().Append(WrapGroupCard(group));
    }

    // --- 分组 1 · 底层亚克力（DesktopAcrylicController 真实属性） ---
    {
        StackPanel group;
        group.Spacing(8);
        group.Children().Append(MakeSectionTitle(L"1. 底层亚克力（DesktopAcrylicController）"));

        Grid modeGrid;
        modeGrid.ColumnSpacing(6);
        for (int c = 0; c < 3; ++c) modeGrid.ColumnDefinitions().Append(ColumnDefinition{});

        modeDefaultBtn = Button();
        modeDefaultBtn.Content(winrt::box_value(L"Default (Base)"));
        modeDefaultBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
        modeDefaultBtn.FontSize(11);
        modeDefaultBtn.Padding(Thickness{4, 5, 4, 5});
        modeDefaultBtn.Click([this](auto const &, auto const &) {
            auto &p = activeDark ? darkProfile : lightProfile;
            p.mode = AcrylicMaterialMode::Default;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdateModeHighlights();
            UpdatePresetHighlights();
            ApplyCurrentProfile();
            SetStatusMessage(L"已重置并切换为系统原生 Default (Base) 亚克力");
        });

        modeThinBtn = Button();
        modeThinBtn.Content(winrt::box_value(L"Thin"));
        modeThinBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
        modeThinBtn.FontSize(11);
        modeThinBtn.Padding(Thickness{4, 5, 4, 5});
        modeThinBtn.Click([this](auto const &, auto const &) {
            auto &p = activeDark ? darkProfile : lightProfile;
            p.mode = AcrylicMaterialMode::Thin;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdateModeHighlights();
            UpdatePresetHighlights();
            ApplyCurrentProfile();
            SetStatusMessage(L"已重置并切换为系统原生 Thin 亚克力");
        });
        Grid::SetColumn(modeThinBtn, 1);

        modeCustomBtn = Button();
        modeCustomBtn.Content(winrt::box_value(L"Custom (自定义)"));
        modeCustomBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
        modeCustomBtn.FontSize(11);
        modeCustomBtn.Padding(Thickness{4, 5, 4, 5});
        modeCustomBtn.Click([this](auto const &, auto const &) {
            auto &p = activeDark ? darkProfile : lightProfile;
            p.mode = AcrylicMaterialMode::Custom;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdateModeHighlights();
            UpdatePresetHighlights();
            ApplyCurrentProfile();
            SetStatusMessage(L"已切换为 Custom 自定义亚克力配方");
        });
        Grid::SetColumn(modeCustomBtn, 2);

        modeGrid.Children().Append(modeDefaultBtn);
        modeGrid.Children().Append(modeThinBtn);
        modeGrid.Children().Append(modeCustomBtn);
        group.Children().Append(modeGrid);

        group.Children().Append(MakeSliderRow(
            L"LuminosityOpacity（雾度 / 白雾压灰）", 0.0, 1.0, 0.01,
            luminositySlider, luminosityValue));
        luminositySlider.ValueChanged([this](auto const &, auto const &args) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.luminosityOpacity = std::clamp(args.NewValue(), 0.0, 1.0);
            p.mode = AcrylicMaterialMode::Custom;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            luminosityValue.Text(FormatFixed2(p.luminosityOpacity));
            UpdateModeHighlights();
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        group.Children().Append(MakeSliderRow(
            L"TintOpacity（底色染色浓度）", 0.0, 1.0, 0.01,
            tintOpacitySlider, tintOpacityValue));
        tintOpacitySlider.ValueChanged([this](auto const &, auto const &args) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.tintOpacity = std::clamp(args.NewValue(), 0.0, 1.0);
            p.mode = AcrylicMaterialMode::Custom;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            tintOpacityValue.Text(FormatFixed2(p.tintOpacity));
            UpdateModeHighlights();
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        Grid tintHeader;
        tintHeader.ColumnDefinitions().Append(ColumnDefinition{});
        ColumnDefinition hexCol;
        hexCol.Width(GridLength{1, GridUnitType::Auto});
        tintHeader.ColumnDefinitions().Append(hexCol);

        TextBlock tintLabel;
        ApplyStyle(tintLabel, L"VPaste.Secondary");
        tintLabel.Text(L"TintColor 色温快捷色块");
        tintLabel.VerticalAlignment(VerticalAlignment::Center);

        StackPanel hexBadge;
        hexBadge.Orientation(Orientation::Horizontal);
        hexBadge.Spacing(6);
        hexBadge.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(hexBadge, 1);

        currentTintPreview = Border();
        currentTintPreview.Width(14);
        currentTintPreview.Height(14);
        currentTintPreview.CornerRadius(UniformRadius(3));
        currentTintPreview.BorderThickness(UniformThickness(1));
        currentTintPreview.BorderBrush(SolidColorBrush{winrt::Windows::UI::Color{110, 128, 128, 128}});

        currentTintHex = TextBlock();
        ApplyStyle(currentTintHex, L"VPaste.Secondary");
        currentTintHex.FontWeight(winrt::Microsoft::UI::Text::FontWeights::SemiBold());

        hexBadge.Children().Append(currentTintPreview);
        hexBadge.Children().Append(currentTintHex);
        tintHeader.Children().Append(tintLabel);
        tintHeader.Children().Append(hexBadge);
        group.Children().Append(tintHeader);

        swatchGrid = Grid();
        swatchGrid.ColumnSpacing(6);
        swatchGrid.RowSpacing(6);
        swatchGrid.ColumnDefinitions().Append(ColumnDefinition{});
        swatchGrid.ColumnDefinitions().Append(ColumnDefinition{});
        swatchGrid.RowDefinitions().Append(RowDefinition{});
        swatchGrid.RowDefinitions().Append(RowDefinition{});
        group.Children().Append(swatchGrid);

        content.Children().Append(WrapGroupCard(group));
    }

    // --- 分组 2 · 标题栏 / 顶栏 (g_panel.header) ---
    {
        StackPanel group;
        group.Spacing(8);
        group.Children().Append(MakeSectionTitle(L"2. 标题栏 / 顶栏（g_panel.header）"));

        headerGradientSwitch = ToggleSwitch();
        headerGradientSwitch.Header(winrt::box_value(L"顶栏玻璃竖向渐变"));
        headerGradientSwitch.OnContent(winrt::box_value(L"开启"));
        headerGradientSwitch.OffContent(winrt::box_value(L"关闭（全透明）"));
        headerGradientSwitch.MinWidth(0);
        headerGradientSwitch.Toggled([this](auto const &, auto const &) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.headerGradientEnabled = headerGradientSwitch.IsOn();
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });
        group.Children().Append(headerGradientSwitch);

        group.Children().Append(MakeSliderRow(
            L"顶部不透明度", 0.0, 70.0, 1.0, headerTopSlider, headerTopValue));
        headerTopSlider.ValueChanged([this](auto const &, auto const &args) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.headerTopOpacityPct = static_cast<int>(std::clamp(std::lround(args.NewValue()), 0L, 70L));
            headerTopValue.Text(FormatPercent(p.headerTopOpacityPct));
            if (!p.headerGradientEnabled && p.headerTopOpacityPct > 0) {
                p.headerGradientEnabled = true;
                ScopedFlag guard(updatingUi);
                headerGradientSwitch.IsOn(true);
            }
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        group.Children().Append(MakeSliderRow(
            L"底部不透明度", 0.0, 60.0, 1.0, headerBottomSlider, headerBottomValue));
        headerBottomSlider.ValueChanged([this](auto const &, auto const &args) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.headerBottomOpacityPct = static_cast<int>(std::clamp(std::lround(args.NewValue()), 0L, 60L));
            headerBottomValue.Text(FormatPercent(p.headerBottomOpacityPct));
            if (!p.headerGradientEnabled && p.headerBottomOpacityPct > 0) {
                p.headerGradientEnabled = true;
                ScopedFlag guard(updatingUi);
                headerGradientSwitch.IsOn(true);
            }
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        headerDividerCheck = CheckBox();
        headerDividerCheck.Content(winrt::box_value(L"底部分隔发丝线（1 DIP）"));
        headerDividerCheck.FontSize(12);
        headerDividerCheck.MinHeight(24);
        headerDividerCheck.Checked([this](auto const &, auto const &) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.headerBottomDivider = true;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });
        headerDividerCheck.Unchecked([this](auto const &, auto const &) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.headerBottomDivider = false;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });
        group.Children().Append(headerDividerCheck);

        headerHighlightCheck = CheckBox();
        headerHighlightCheck.Content(winrt::box_value(L"顶部玻璃高光边（1 DIP 微白）"));
        headerHighlightCheck.FontSize(12);
        headerHighlightCheck.MinHeight(24);
        headerHighlightCheck.Checked([this](auto const &, auto const &) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.headerTopHighlight = true;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });
        headerHighlightCheck.Unchecked([this](auto const &, auto const &) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.headerTopHighlight = false;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });
        group.Children().Append(headerHighlightCheck);

        content.Children().Append(WrapGroupCard(group));
    }

    // --- 分组 3 · 卡片背面区域（主画布叠层） ---
    {
        StackPanel group;
        group.Spacing(8);
        group.Children().Append(MakeSectionTitle(L"3. 卡片背面区域（主画布叠层）"));

        canvasOverlaySwitch = ToggleSwitch();
        canvasOverlaySwitch.Header(winrt::box_value(L"背面轻渐变叠层"));
        canvasOverlaySwitch.OnContent(winrt::box_value(L"开启"));
        canvasOverlaySwitch.OffContent(winrt::box_value(L"关闭（全透明裸露亚克力）"));
        canvasOverlaySwitch.MinWidth(0);
        canvasOverlaySwitch.Toggled([this](auto const &, auto const &) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.canvasOverlayEnabled = canvasOverlaySwitch.IsOn();
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });
        group.Children().Append(canvasOverlaySwitch);

        group.Children().Append(MakeSliderRow(
            L"背面顶部不透明度", 0.0, 45.0, 1.0, canvasTopSlider, canvasTopValue));
        canvasTopSlider.ValueChanged([this](auto const &, auto const &args) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.canvasTopOpacityPct = static_cast<int>(std::clamp(std::lround(args.NewValue()), 0L, 45L));
            canvasTopValue.Text(FormatPercent(p.canvasTopOpacityPct));
            if (!p.canvasOverlayEnabled && p.canvasTopOpacityPct > 0) {
                p.canvasOverlayEnabled = true;
                ScopedFlag guard(updatingUi);
                canvasOverlaySwitch.IsOn(true);
            }
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        group.Children().Append(MakeSliderRow(
            L"背面底部不透明度", 0.0, 45.0, 1.0, canvasBottomSlider, canvasBottomValue));
        canvasBottomSlider.ValueChanged([this](auto const &, auto const &args) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.canvasBottomOpacityPct = static_cast<int>(std::clamp(std::lround(args.NewValue()), 0L, 45L));
            canvasBottomValue.Text(FormatPercent(p.canvasBottomOpacityPct));
            if (!p.canvasOverlayEnabled && p.canvasBottomOpacityPct > 0) {
                p.canvasOverlayEnabled = true;
                ScopedFlag guard(updatingUi);
                canvasOverlaySwitch.IsOn(true);
            }
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        content.Children().Append(WrapGroupCard(group));
    }

    // --- 分组 4 · 卡片本体 (row.surface) ---
    {
        StackPanel group;
        group.Spacing(8);
        group.Children().Append(MakeSectionTitle(L"4. 卡片本体（row.surface）"));

        group.Children().Append(MakeSliderRow(
            L"卡片不透明度（100% = 原生实心）", 55.0, 100.0, 1.0, cardOpacitySlider, cardOpacityValue));
        cardOpacitySlider.ValueChanged([this](auto const &, auto const &args) {
            if (updatingUi) return;
            auto &p = activeDark ? darkProfile : lightProfile;
            p.cardOpacityPct = static_cast<int>(std::clamp(std::lround(args.NewValue()), 55L, 100L));
            cardOpacityValue.Text(FormatPercent(p.cardOpacityPct, true));
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        TextBlock borderLabel;
        ApplyStyle(borderLabel, L"VPaste.Secondary");
        borderLabel.Text(L"卡片描边风格");
        group.Children().Append(borderLabel);

        Grid borderGrid;
        borderGrid.ColumnSpacing(6);
        borderGrid.ColumnDefinitions().Append(ColumnDefinition{});
        borderGrid.ColumnDefinitions().Append(ColumnDefinition{});

        borderDefaultBtn = Button();
        borderDefaultBtn.Content(winrt::box_value(L"系统默认描边"));
        borderDefaultBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
        borderDefaultBtn.FontSize(12);
        borderDefaultBtn.Padding(Thickness{6, 5, 6, 5});
        borderDefaultBtn.Click([this](auto const &, auto const &) {
            auto &p = activeDark ? darkProfile : lightProfile;
            p.cardBorderStyle = CardBorderStyle::SystemDefault;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdateBorderStyleHighlights();
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });

        borderSoftGlassBtn = Button();
        borderSoftGlassBtn.Content(winrt::box_value(L"柔和玻璃亮边"));
        borderSoftGlassBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
        borderSoftGlassBtn.FontSize(12);
        borderSoftGlassBtn.Padding(Thickness{6, 5, 6, 5});
        borderSoftGlassBtn.Click([this](auto const &, auto const &) {
            auto &p = activeDark ? darkProfile : lightProfile;
            p.cardBorderStyle = CardBorderStyle::SoftGlass;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdateBorderStyleHighlights();
            UpdatePresetHighlights();
            ApplyCurrentProfile();
        });
        Grid::SetColumn(borderSoftGlassBtn, 1);

        borderGrid.Children().Append(borderDefaultBtn);
        borderGrid.Children().Append(borderSoftGlassBtn);
        group.Children().Append(borderGrid);

        content.Children().Append(WrapGroupCard(group));
    }

    scroll.Content(content);
    root.Children().Append(scroll);

    // ===== 底部固定操作栏（保存参数到文件 / 复制 JSON / 重置当前主题） =====
    StackPanel footerPanel;
    footerPanel.Spacing(6);
    footerPanel.Padding(Thickness{12, 8, 12, 10});

    Grid actionRow;
    actionRow.ColumnSpacing(6);
    actionRow.ColumnDefinitions().Append(ColumnDefinition{});
    actionRow.ColumnDefinitions().Append(ColumnDefinition{});
    actionRow.ColumnDefinitions().Append(ColumnDefinition{});

    Button saveBtn;
    ApplyStyle(saveBtn, L"AccentButtonStyle");
    saveBtn.Content(winrt::box_value(L"保存参数到文件"));
    saveBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
    saveBtn.FontSize(12);
    saveBtn.Padding(Thickness{6, 6, 6, 6});
    saveBtn.Click([this](auto const &, auto const &) { SaveToTempJson(); });

    Button copyBtn;
    copyBtn.Content(winrt::box_value(L"复制 JSON"));
    copyBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
    copyBtn.FontSize(12);
    copyBtn.Padding(Thickness{6, 6, 6, 6});
    copyBtn.Click([this](auto const &, auto const &) { CopyJsonToClipboard(); });
    Grid::SetColumn(copyBtn, 1);

    Button resetBtn;
    resetBtn.Content(winrt::box_value(L"重置当前主题"));
    resetBtn.HorizontalAlignment(HorizontalAlignment::Stretch);
    resetBtn.FontSize(12);
    resetBtn.Padding(Thickness{6, 6, 6, 6});
    resetBtn.Click([this](auto const &, auto const &) { ResetCurrentTheme(); });
    Grid::SetColumn(resetBtn, 2);

    actionRow.Children().Append(saveBtn);
    actionRow.Children().Append(copyBtn);
    actionRow.Children().Append(resetBtn);
    footerPanel.Children().Append(actionRow);

    statusText = TextBlock();
    ApplyStyle(statusText, L"VPaste.Caption");
    statusText.Text(L"就绪 · Light / Dark 参数各自独立存储");
    statusText.TextWrapping(TextWrapping::Wrap);
    footerPanel.Children().Append(statusText);

    Border footerBorder;
    ApplyStyle(footerBorder, L"VPaste.AuxiliaryFooter");
    footerBorder.Padding(Thickness{0});
    footerBorder.Child(footerPanel);
    Grid::SetRow(footerBorder, 2);
    root.Children().Append(footerBorder);
}

void AcrylicTunerWindow::RebuildColorSwatches() {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Microsoft::UI::Xaml::Media;

    if (!swatchGrid) return;
    swatchGrid.Children().Clear();
    swatchButtons.clear();

    auto const &swatches = activeDark ? kDarkSwatches : kLightSwatches;
    for (int i = 0; i < 4; ++i) {
        auto const &opt = swatches[static_cast<std::size_t>(i)];

        StackPanel inner;
        inner.Orientation(Orientation::Horizontal);
        inner.Spacing(6);
        inner.VerticalAlignment(VerticalAlignment::Center);

        Border chip;
        chip.Width(14);
        chip.Height(14);
        chip.CornerRadius(UniformRadius(3));
        chip.Background(SolidColorBrush{winrt::Windows::UI::Color{255, opt.r, opt.g, opt.b}});
        chip.BorderThickness(UniformThickness(1));
        chip.BorderBrush(SolidColorBrush{winrt::Windows::UI::Color{120, 128, 128, 128}});

        TextBlock label;
        label.Text(std::wstring(opt.name) + L" " + winrt::to_hstring(opt.hex).c_str());
        label.FontSize(11);
        label.VerticalAlignment(VerticalAlignment::Center);

        inner.Children().Append(chip);
        inner.Children().Append(label);

        Button btn;
        btn.Content(inner);
        btn.HorizontalAlignment(HorizontalAlignment::Stretch);
        btn.HorizontalContentAlignment(HorizontalAlignment::Left);
        btn.Padding(Thickness{6, 5, 6, 5});
        btn.Click([this, opt](auto const &, auto const &) {
            auto &p = activeDark ? darkProfile : lightProfile;
            p.tintR = opt.r;
            p.tintG = opt.g;
            p.tintB = opt.b;
            p.mode = AcrylicMaterialMode::Custom;
            (activeDark ? darkOverridden : lightOverridden) = true;
            (activeDark ? activeDarkPreset : activeLightPreset) = -1;
            UpdateModeHighlights();
            UpdatePresetHighlights();
            UpdateSwatchHighlights();
            ApplyCurrentProfile();
        });
        Grid::SetRow(btn, i / 2);
        Grid::SetColumn(btn, i % 2);
        swatchGrid.Children().Append(btn);
        swatchButtons.push_back(btn);
    }
    UpdateSwatchHighlights();
}

void AcrylicTunerWindow::UpdateThemeHighlights() {
    StyleToggleButton(lightThemeBtn, !activeDark);
    StyleToggleButton(darkThemeBtn, activeDark);
}

void AcrylicTunerWindow::UpdatePresetHighlights() {
    const int activePreset = activeDark ? activeDarkPreset : activeLightPreset;
    for (std::size_t i = 0; i < presetButtons.size(); ++i) {
        StyleToggleButton(presetButtons[i], static_cast<int>(i) == activePreset);
    }
}

void AcrylicTunerWindow::UpdateModeHighlights() {
    auto const &p = ActiveProfile();
    StyleToggleButton(modeDefaultBtn, p.mode == AcrylicMaterialMode::Default);
    StyleToggleButton(modeThinBtn, p.mode == AcrylicMaterialMode::Thin);
    StyleToggleButton(modeCustomBtn, p.mode == AcrylicMaterialMode::Custom);
}

void AcrylicTunerWindow::UpdateBorderStyleHighlights() {
    auto const &p = ActiveProfile();
    StyleToggleButton(borderDefaultBtn, p.cardBorderStyle == CardBorderStyle::SystemDefault);
    StyleToggleButton(borderSoftGlassBtn, p.cardBorderStyle == CardBorderStyle::SoftGlass);
}

void AcrylicTunerWindow::UpdateSwatchHighlights() {
    using namespace winrt::Microsoft::UI::Xaml::Media;
    auto const &p = ActiveProfile();
    if (currentTintPreview) {
        currentTintPreview.Background(SolidColorBrush{winrt::Windows::UI::Color{255, p.tintR, p.tintG, p.tintB}});
    }
    if (currentTintHex) {
        currentTintHex.Text(winrt::to_hstring(FormatRgbHex(p.tintR, p.tintG, p.tintB)));
    }
    auto const &swatches = activeDark ? kDarkSwatches : kLightSwatches;
    for (std::size_t i = 0; i < swatchButtons.size() && i < swatches.size(); ++i) {
        const bool matched = p.tintR == swatches[i].r && p.tintG == swatches[i].g && p.tintB == swatches[i].b;
        StyleToggleButton(swatchButtons[i], matched);
    }
}

void AcrylicTunerWindow::UpdateWindowTheme() {
    using winrt::Microsoft::UI::Xaml::ElementTheme;
    if (root) {
        root.RequestedTheme(activeDark ? ElementTheme::Dark : ElementTheme::Light);
    }
    if (window) {
        const BOOL darkTitle = activeDark ? TRUE : FALSE;
        (void)DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &darkTitle, sizeof(darkTitle));
    }
}

void AcrylicTunerWindow::SyncControlsFromProfile() {
    ScopedFlag guard(updatingUi);
    auto const &p = ActiveProfile();

    if (lockCheck) lockCheck.IsChecked(lockEnabled);

    UpdateThemeHighlights();
    UpdatePresetHighlights();
    UpdateModeHighlights();
    UpdateBorderStyleHighlights();

    if (luminositySlider) luminositySlider.Value(p.luminosityOpacity);
    if (luminosityValue) luminosityValue.Text(FormatFixed2(p.luminosityOpacity));
    if (tintOpacitySlider) tintOpacitySlider.Value(p.tintOpacity);
    if (tintOpacityValue) tintOpacityValue.Text(FormatFixed2(p.tintOpacity));

    RebuildColorSwatches();

    if (headerGradientSwitch) headerGradientSwitch.IsOn(p.headerGradientEnabled);
    if (headerTopSlider) headerTopSlider.Value(static_cast<double>(p.headerTopOpacityPct));
    if (headerTopValue) headerTopValue.Text(FormatPercent(p.headerTopOpacityPct));
    if (headerBottomSlider) headerBottomSlider.Value(static_cast<double>(p.headerBottomOpacityPct));
    if (headerBottomValue) headerBottomValue.Text(FormatPercent(p.headerBottomOpacityPct));
    if (headerDividerCheck) headerDividerCheck.IsChecked(p.headerBottomDivider);
    if (headerHighlightCheck) headerHighlightCheck.IsChecked(p.headerTopHighlight);

    if (canvasOverlaySwitch) canvasOverlaySwitch.IsOn(p.canvasOverlayEnabled);
    if (canvasTopSlider) canvasTopSlider.Value(static_cast<double>(p.canvasTopOpacityPct));
    if (canvasTopValue) canvasTopValue.Text(FormatPercent(p.canvasTopOpacityPct));
    if (canvasBottomSlider) canvasBottomSlider.Value(static_cast<double>(p.canvasBottomOpacityPct));
    if (canvasBottomValue) canvasBottomValue.Text(FormatPercent(p.canvasBottomOpacityPct));

    if (cardOpacitySlider) cardOpacitySlider.Value(static_cast<double>(p.cardOpacityPct));
    if (cardOpacityValue) cardOpacityValue.Text(FormatPercent(p.cardOpacityPct, true));
}

void AcrylicTunerWindow::ApplyCurrentProfile() {
    if (callbacks.onApplyProfile) {
        callbacks.onApplyProfile(activeDark, ActiveProfile());
    }
}

void AcrylicTunerWindow::SwitchTheme(bool dark) {
    if (activeDark == dark) {
        UpdateThemeHighlights();
        return;
    }
    activeDark = dark;
    UpdateWindowTheme();
    if (callbacks.onSwitchTheme) {
        callbacks.onSwitchTheme(activeDark);
    }
    SyncControlsFromProfile();
    ApplyCurrentProfile();
    SetStatusMessage(activeDark ? L"已切换至深色主题并加载深色独立参数" : L"已切换至浅色主题并加载浅色独立参数");
}

void AcrylicTunerWindow::SyncExternalTheme(bool dark) {
    if (activeDark == dark) return;
    activeDark = dark;
    UpdateWindowTheme();
    SyncControlsFromProfile();
}

void AcrylicTunerWindow::SyncUnoverriddenThemeProfile(bool dark, TunerProfile const &profile) {
    if (HasOverrideFor(dark)) return;
    (dark ? darkProfile : lightProfile) = profile;
    if (activeDark == dark) {
        SyncControlsFromProfile();
    }
}

void AcrylicTunerWindow::LoadPreset(int presetIndex) {
    auto &target = activeDark ? darkProfile : lightProfile;
    const bool clearOverride = presetIndex == 0;
    (activeDark ? darkOverridden : lightOverridden) = !clearOverride;
    target = (clearOverride && callbacks.fallbackProfile)
        ? callbacks.fallbackProfile(activeDark)
        : MakeTunerPreset(presetIndex, activeDark);
    (activeDark ? activeDarkPreset : activeLightPreset) = presetIndex;
    SyncControlsFromProfile();
    ApplyCurrentProfile();
    if (presetIndex >= 0 && presetIndex < static_cast<int>(kPresetLabels.size())) {
        SetStatusMessage(std::wstring(L"已载入预设：") + kPresetLabels[static_cast<std::size_t>(presetIndex)]);
    }
}

void AcrylicTunerWindow::ApplyPresetForTest(int presetIndex) {
    LoadPreset(presetIndex);
}

void AcrylicTunerWindow::ResetCurrentTheme() {
    LoadPreset(0);
    SetStatusMessage(activeDark ? L"已重置深色主题并回落设置页通透度配方" : L"已重置浅色主题并回落设置页通透度配方");
}

void AcrylicTunerWindow::SaveToTempJson() {
    // 写入 %TEMP%\vpaste-winui-material-preset.json，绝不修改系统剪贴板。
    const std::wstring path = TempPresetFilePath();
    const std::string json = SerializeTunerProfilesJson(lightProfile, darkProfile, activeDark);
    std::ofstream out(path.c_str(), std::ios::binary | std::ios::trunc);
    if (!out) {
        SetStatusMessage(L"保存失败：无法写入 " + path);
        return;
    }
    out.write(json.data(), static_cast<std::streamsize>(json.size()));
    out.flush();
    if (!out.good()) {
        SetStatusMessage(L"保存失败：写入 " + path + L" 时发生 I/O 错误");
        return;
    }
    SetStatusMessage(L"已保存至 " + path + L"（" + CurrentTimeHms() + L"，未改动剪贴板）");
}

void AcrylicTunerWindow::CopyJsonToClipboard() {
    const std::string jsonUtf8 = SerializeTunerProfilesJson(lightProfile, darkProfile, activeDark);
    const int wideLen = MultiByteToWideChar(
        CP_UTF8, 0, jsonUtf8.data(), static_cast<int>(jsonUtf8.size()), nullptr, 0);
    if (wideLen <= 0) {
        SetStatusMessage(L"复制失败：编码转换错误");
        return;
    }
    HGLOBAL mem = GlobalAlloc(GMEM_MOVEABLE, static_cast<std::size_t>(wideLen + 1) * sizeof(wchar_t));
    if (!mem) {
        SetStatusMessage(L"复制失败：内存分配失败");
        return;
    }
    auto *dest = static_cast<wchar_t *>(GlobalLock(mem));
    if (!dest) {
        GlobalFree(mem);
        SetStatusMessage(L"复制失败：内存锁定失败");
        return;
    }
    MultiByteToWideChar(CP_UTF8, 0, jsonUtf8.data(), static_cast<int>(jsonUtf8.size()), dest, wideLen);
    dest[wideLen] = L'\0';
    GlobalUnlock(mem);

    if (!OpenClipboard(window)) {
        GlobalFree(mem);
        SetStatusMessage(L"复制失败：系统剪贴板被占用");
        return;
    }
    EmptyClipboard();
    if (!SetClipboardData(CF_UNICODETEXT, mem)) {
        GlobalFree(mem);
        CloseClipboard();
        SetStatusMessage(L"复制失败：写入剪贴板失败");
        return;
    }
    CloseClipboard();
    SetStatusMessage(L"已复制完整 Light + Dark JSON 到剪贴板（" + CurrentTimeHms() + L"）");
}

void AcrylicTunerWindow::SetStatusMessage(std::wstring const &text) {
    if (statusText) statusText.Text(text);
}

void AcrylicTunerWindow::Resize() {
    if (!source || !window) return;
    RECT client{};
    if (!GetClientRect(window, &client)) return;
    source.SiteBridge().MoveAndResize({0, 0, client.right, client.bottom});
}

void AcrylicTunerWindow::PositionWithinWorkArea() {
    if (!window) return;
    HMONITOR monitor = mainWindow && IsWindow(mainWindow)
        ? MonitorFromWindow(mainWindow, MONITOR_DEFAULTTONEAREST)
        : MonitorFromPoint({0, 0}, MONITOR_DEFAULTTOPRIMARY);
    MONITORINFO info{sizeof(MONITORINFO)};
    if (!GetMonitorInfoW(monitor, &info)) return;

    const UINT dpiRaw = mainWindow && IsWindow(mainWindow)
        ? GetDpiForWindow(mainWindow)
        : GetDpiForWindow(window);
    const double dpi = (dpiRaw > 0 ? dpiRaw : 96U) / 96.0;

    const LONG workW = info.rcWork.right - info.rcWork.left;
    const LONG workH = info.rcWork.bottom - info.rcWork.top;

    // 尽量读取主面板实时高度；尚未显示时采用默认 302 DIP 高度。
    LONG panelHeightPx = static_cast<LONG>(std::lround(kEstimatedMainPanelHeightDip * dpi));
    if (mainWindow && IsWindow(mainWindow)) {
        RECT panelRect{};
        if (GetWindowRect(mainWindow, &panelRect)) {
            const LONG h = panelRect.bottom - panelRect.top;
            if (h > 120 && h < workH / 2) panelHeightPx = h;
        }
    }

    const LONG marginRight = static_cast<LONG>(std::lround(24.0 * dpi));
    const LONG marginGap = static_cast<LONG>(std::lround(14.0 * dpi));
    const LONG marginTop = static_cast<LONG>(std::lround(12.0 * dpi));

    const LONG targetW = std::max<LONG>(
        1,
        std::min(workW - marginTop * 2, static_cast<LONG>(std::lround(kTunerDefaultWidthDip * dpi))));
    const LONG maxAboveH = std::max(
        static_cast<LONG>(std::lround(kTunerMinHeightDip * dpi)),
        workH - panelHeightPx - marginGap - marginTop);
    const LONG targetH = std::max<LONG>(
        1,
        std::min({
            workH - marginTop * 2,
            maxAboveH,
            static_cast<LONG>(std::lround(kTunerDefaultHeightDip * dpi)),
        }));

    LONG left = info.rcWork.right - targetW - marginRight;
    LONG top = info.rcWork.bottom - panelHeightPx - targetH - marginGap;
    left = std::clamp(left, info.rcWork.left, info.rcWork.right - targetW);
    top = std::clamp(top, info.rcWork.top, info.rcWork.bottom - targetH);

    const RECT fitted = FitToMonitorWorkArea({left, top, left + targetW, top + targetH});
    const bool prev = std::exchange(placing, true);
    SetWindowPos(
        window,
        HWND_TOPMOST,
        fitted.left,
        fitted.top,
        fitted.right - fitted.left,
        fitted.bottom - fitted.top,
        SWP_NOACTIVATE);
    placing = prev;
    positioned = true;
}

void AcrylicTunerWindow::Show() {
    if (!window) return;
    if (!positioned) {
        PositionWithinWorkArea();
    } else {
        RECT current{};
        if (GetWindowRect(window, &current)) {
            const RECT fitted = FitToMonitorWorkArea(current);
            if (!EqualRect(&current, &fitted)) {
                const bool prev = std::exchange(placing, true);
                SetWindowPos(
                    window,
                    HWND_TOPMOST,
                    fitted.left,
                    fitted.top,
                    fitted.right - fitted.left,
                    fitted.bottom - fitted.top,
                    SWP_NOACTIVATE);
                placing = prev;
            }
        }
    }
    // 每次打开调参浮窗默认恢复勾选锁定，确保拖动滑块或切壁纸时主面板不失焦隐藏。
    if (!lockEnabled) {
        lockEnabled = true;
        if (lockCheck) {
            ScopedFlag guard(updatingUi);
            lockCheck.IsChecked(true);
        }
    }
    if (callbacks.onLockChanged) callbacks.onLockChanged(true);

    Resize();
    ShowWindow(window, SW_SHOWNORMAL);
    SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
    if (callbacks.onVisibilityChanged) callbacks.onVisibilityChanged(true);
}

void AcrylicTunerWindow::Hide() {
    if (!window) return;
    const bool wasVisible = IsVisible();
    // 隐藏或关闭浮窗时自动解除主面板失焦锁定，绝不影响日常正常失焦隐藏。
    if (lockEnabled) {
        lockEnabled = false;
        if (lockCheck) {
            ScopedFlag guard(updatingUi);
            lockCheck.IsChecked(false);
        }
    }
    if (callbacks.onLockChanged) callbacks.onLockChanged(false);
    ShowWindow(window, SW_HIDE);
    if (wasVisible && callbacks.onVisibilityChanged) {
        callbacks.onVisibilityChanged(false);
    }
}

LRESULT CALLBACK AcrylicTunerWindow::WindowProc(HWND handle, UINT message, WPARAM wparam, LPARAM lparam) {
    auto *self = reinterpret_cast<AcrylicTunerWindow *>(GetWindowLongPtrW(handle, GWLP_USERDATA));
    if (message == WM_NCCREATE) {
        self = static_cast<AcrylicTunerWindow *>(reinterpret_cast<CREATESTRUCTW *>(lparam)->lpCreateParams);
        SetWindowLongPtrW(handle, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
    }
    if (!self) return DefWindowProcW(handle, message, wparam, lparam);

    try {
        switch (message) {
        case WM_ERASEBKGND:
            return 1;
        case WM_SIZE:
            self->Resize();
            return 0;
        case WM_DPICHANGED: {
            if (!self->placing && lparam) {
                auto const *suggested = reinterpret_cast<RECT const *>(lparam);
                const RECT fitted = FitToMonitorWorkArea(*suggested);
                const bool prev = std::exchange(self->placing, true);
                SetWindowPos(
                    handle,
                    nullptr,
                    fitted.left,
                    fitted.top,
                    fitted.right - fitted.left,
                    fitted.bottom - fitted.top,
                    SWP_NOZORDER | SWP_NOACTIVATE);
                self->placing = prev;
            }
            self->Resize();
            return 0;
        }
        case WM_GETMINMAXINFO: {
            const UINT dpiRaw = GetDpiForWindow(handle);
            const double dpi = (dpiRaw > 0 ? dpiRaw : 96U) / 96.0;
            auto *limits = reinterpret_cast<MINMAXINFO *>(lparam);
            limits->ptMinTrackSize = {
                static_cast<LONG>(std::lround(kTunerMinWidthDip * dpi)),
                static_cast<LONG>(std::lround(kTunerMinHeightDip * dpi)),
            };
            return 0;
        }
        case WM_CLOSE:
            // 拦截关闭按钮转为 Hide()，自动解除失焦锁定并同步取消主面板 DEV 按钮高亮。
            self->Hide();
            return 0;
        default:
            break;
        }
    } catch (winrt::hresult_error const &error) {
        std::fprintf(stderr, "WinUI acrylic tuner window failed: 0x%08X\n",
            static_cast<unsigned>(error.code()));
    }
    return DefWindowProcW(handle, message, wparam, lparam);
}

} // namespace vpaste::winui

#endif // _DEBUG
