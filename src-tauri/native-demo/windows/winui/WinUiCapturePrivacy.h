#pragma once
#include <windows.h>
#undef GetCurrentTime
#include <array>
#include <iterator>
#include <string_view>
#include <winrt/Windows.Foundation.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>

namespace vpaste::winui {
// Spelled out because older Windows SDKs do not define the last value.
inline constexpr DWORD kWdaNone = 0x00000000;
inline constexpr DWORD kWdaMonitor = 0x00000001;
inline constexpr DWORD kWdaExcludeFromCapture = 0x00000011;

// The windows that show clipboard content. The tray menu and the guide stay
// visible, like settings, so that they can be captured for help requests.
inline constexpr std::array<std::wstring_view, 4> CaptureContentWindowClasses{
    L"VPasteWinUiExperimentWindow",
    L"VPasteWinUiReader",
    L"VPasteWinUiQueueWindow",
    // XAML opens tooltips and larger flyouts in system popups of this class.
    L"Microsoft.UI.Content.PopupWindowSiteBridge",
};

constexpr bool ShowsClipboardContent(std::wstring_view windowClass) {
    for (const auto known : CaptureContentWindowClasses) {
        if (known == windowClass) return true;
    }
    return false;
}

// Only the panel STA reads or changes it. A plain value, never a WinRT object.
inline bool g_captureHidden = false;

// Best effort: Windows gives no guarantee that every capture honours it. Before
// Windows 10 2004 the window is black in a capture instead of missing from it.
inline bool ApplyCapturePrivacyToHwnd(HWND window, bool hidden) noexcept {
    if (!hidden) return SetWindowDisplayAffinity(window, kWdaNone) != FALSE;
    return SetWindowDisplayAffinity(window, kWdaExcludeFromCapture) != FALSE ||
        SetWindowDisplayAffinity(window, kWdaMonitor) != FALSE;
}

// Covers every open content window of this STA. New windows apply the setting
// themselves right after creation, before they are first shown.
inline bool ApplyCapturePrivacyToOpenWindows() noexcept {
    bool applied = true;
    EnumThreadWindows(GetCurrentThreadId(), [](HWND window, LPARAM result) -> BOOL {
        wchar_t name[64]{};
        const auto length = GetClassNameW(window, name, static_cast<int>(std::size(name)));
        if (length > 0 && ShowsClipboardContent({name, static_cast<std::size_t>(length)}) &&
            !ApplyCapturePrivacyToHwnd(window, g_captureHidden)) *reinterpret_cast<bool *>(result) = false;
        return TRUE;
    }, reinterpret_cast<LPARAM>(&applied));
    return applied;
}

inline bool SetCaptureHidden(bool hidden) noexcept {
    g_captureHidden = hidden;
    return ApplyCapturePrivacyToOpenWindows();
}

// These windows are hidden and shown again rather than recreated.
inline void KeepCapturePrivacyWhenShown(HWND window, bool shown) noexcept {
    if (shown && g_captureHidden) (void)ApplyCapturePrivacyToHwnd(window, true);
}

// A tooltip has a window of its own, which exists only once it is open.
inline void SetContentToolTip(winrt::Microsoft::UI::Xaml::DependencyObject const &target,
    winrt::hstring const &text) {
    winrt::Microsoft::UI::Xaml::Controls::ToolTip tip;
    tip.Content(winrt::box_value(text));
    tip.Opened([](auto const &, auto const &) { (void)ApplyCapturePrivacyToOpenWindows(); });
    winrt::Microsoft::UI::Xaml::Controls::ToolTipService::SetToolTip(target, tip);
}
}
