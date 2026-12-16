#pragma once

#ifdef _DEBUG

#include "WinUiBackdrop.h"
#include "WinUiMaterialRecipe.h"
#include <windows.h>
#undef GetCurrentTime
#include <cstdint>
#include <functional>
#include <string>
#include <vector>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Windows.UI.h>

namespace vpaste::winui {

using TunerProfile = PanelMaterialProfile;

struct TunerCallbacks {
    std::function<void(bool dark, TunerProfile const &profile)> onApplyProfile;
    std::function<void(bool dark)> onSwitchTheme;
    std::function<void(bool locked)> onLockChanged;
    std::function<void()> onShowMainPanel;
    std::function<void(bool visible)> onVisibilityChanged;
    std::function<TunerProfile(bool dark)> fallbackProfile;
};

// 6 档预设索引：0=正式默认(2.0), 1=旧版默认(Base), 2=方案1 官方Thin, 3=方案2 平衡通透, 4=方案3 致敬1.7, 5=方案4 透底实卡。
TunerProfile MakeTunerPreset(int presetIndex, bool dark) noexcept;
std::string FormatRgbHex(std::uint8_t r, std::uint8_t g, std::uint8_t b);
std::string SerializeTunerProfilesJson(
    TunerProfile const &light,
    TunerProfile const &dark,
    bool activeDark);

class AcrylicTunerWindow {
public:
    AcrylicTunerWindow(HWND mainPanelWindow, bool initialDark, TunerCallbacks callbacks);
    ~AcrylicTunerWindow();

    AcrylicTunerWindow(AcrylicTunerWindow const &) = delete;
    AcrylicTunerWindow &operator=(AcrylicTunerWindow const &) = delete;

    HWND Handle() const noexcept { return window; }
    bool IsVisible() const noexcept { return window != nullptr && IsWindowVisible(window) != FALSE; }
    bool LockEnabled() const noexcept { return lockEnabled; }
    bool ActiveDark() const noexcept { return activeDark; }
    bool HasOverrideFor(bool dark) const noexcept { return dark ? darkOverridden : lightOverridden; }
    TunerProfile const &ActiveProfile() const noexcept { return activeDark ? darkProfile : lightProfile; }
    TunerProfile const &ProfileFor(bool dark) const noexcept { return dark ? darkProfile : lightProfile; }
    winrt::Microsoft::UI::Xaml::FrameworkElement RootElement() const noexcept { return root; }

    void Show();
    void Hide();
    void SyncExternalTheme(bool dark);
    void SyncUnoverriddenThemeProfile(bool dark, TunerProfile const &profile);
    void ApplyPresetForTest(int presetIndex);

private:
    static LRESULT CALLBACK WindowProc(HWND handle, UINT message, WPARAM wparam, LPARAM lparam);
    void BuildUi();
    void Resize();
    void PositionWithinWorkArea();
    void UpdateWindowTheme();
    void SyncControlsFromProfile();
    void RebuildColorSwatches();
    void ApplyCurrentProfile();
    void SwitchTheme(bool dark);
    void LoadPreset(int presetIndex);
    void ResetCurrentTheme();
    void SaveToTempJson();
    void CopyJsonToClipboard();
    void SetStatusMessage(std::wstring const &text);
    void UpdatePresetHighlights();
    void UpdateModeHighlights();
    void UpdateBorderStyleHighlights();
    void UpdateThemeHighlights();
    void UpdateSwatchHighlights();

    HWND mainWindow = nullptr;
    HWND window = nullptr;
    TunerCallbacks callbacks;
    winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource source{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid root{nullptr};

    TunerProfile lightProfile;
    TunerProfile darkProfile;
    bool lightOverridden = false;
    bool darkOverridden = false;
    bool activeDark = false;
    bool lockEnabled = true;
    bool updatingUi = false;
    bool positioned = false;
    bool placing = false;
    int activeLightPreset = 0;
    int activeDarkPreset = 0;

    // 顶部控制区
    winrt::Microsoft::UI::Xaml::Controls::CheckBox lockCheck{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button lightThemeBtn{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button darkThemeBtn{nullptr};
    std::vector<winrt::Microsoft::UI::Xaml::Controls::Button> presetButtons;

    // 分组 1 · 底层亚克力
    winrt::Microsoft::UI::Xaml::Controls::Button modeDefaultBtn{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button modeThinBtn{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button modeCustomBtn{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Slider luminositySlider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock luminosityValue{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Slider tintOpacitySlider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock tintOpacityValue{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border currentTintPreview{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock currentTintHex{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid swatchGrid{nullptr};
    std::vector<winrt::Microsoft::UI::Xaml::Controls::Button> swatchButtons;

    // 分组 2 · 顶栏
    winrt::Microsoft::UI::Xaml::Controls::ToggleSwitch headerGradientSwitch{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Slider headerTopSlider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock headerTopValue{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Slider headerBottomSlider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock headerBottomValue{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::CheckBox headerDividerCheck{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::CheckBox headerHighlightCheck{nullptr};

    // 分组 3 · 卡片背面叠层
    winrt::Microsoft::UI::Xaml::Controls::ToggleSwitch canvasOverlaySwitch{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Slider canvasTopSlider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock canvasTopValue{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Slider canvasBottomSlider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock canvasBottomValue{nullptr};

    // 分组 4 · 卡片本体
    winrt::Microsoft::UI::Xaml::Controls::Slider cardOpacitySlider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock cardOpacityValue{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button borderDefaultBtn{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button borderSoftGlassBtn{nullptr};

    // 底部状态栏
    winrt::Microsoft::UI::Xaml::Controls::TextBlock statusText{nullptr};
};

} // namespace vpaste::winui

#endif // _DEBUG
