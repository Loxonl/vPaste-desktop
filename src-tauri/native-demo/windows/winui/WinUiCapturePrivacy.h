#pragma once
#include <windows.h>
#undef GetCurrentTime
#include <array>
#include <cstdio>
#include <iterator>
#include <string_view>
#include <winrt/Windows.Foundation.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>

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

inline constexpr std::wstring_view kPopupWindowSiteBridgeClass = L"Microsoft.UI.Content.PopupWindowSiteBridge";

constexpr bool ShowsClipboardContent(std::wstring_view windowClass) {
    for (const auto known : CaptureContentWindowClasses) {
        if (known == windowClass) return true;
    }
    return false;
}

// 仅匹配展示剪贴板内容的核心宿主顶层窗口类，不含托盘窗与调试工具窗。
constexpr bool IsClipboardContentHostClass(std::wstring_view windowClass) {
    return windowClass == L"VPasteWinUiExperimentWindow" ||
        windowClass == L"VPasteWinUiReader" ||
        windowClass == L"VPasteWinUiQueueWindow";
}

// 明确归属非剪贴板内容的同线程窗口类，绝不可施加非 WDA_NONE 亲和性。
constexpr bool IsNonContentHostClass(std::wstring_view windowClass) {
    return windowClass == L"VPasteWinUiTrayWindow" ||
        windowClass == L"VPasteWinUiAcrylicTunerWindow";
}

enum class PopupOwnership {
    ClipboardContent,
    NonContent,
    Unknown,
};

// 沿 GW_OWNER 与父窗口/根宿主链向上回溯独立 XAML 浮层的真正宿主，
// 兼容 DesktopChildSiteBridge 作为直接 Owner 的场景，并防止误伤托盘或调试窗浮层。
inline PopupOwnership ClassifyPopupOwnership(HWND popup) noexcept {
    auto classifyHwnd = [](HWND candidate) noexcept -> PopupOwnership {
        if (!candidate) return PopupOwnership::Unknown;
        wchar_t ownerClass[64]{};
        const auto length = GetClassNameW(candidate, ownerClass, static_cast<int>(std::size(ownerClass)));
        if (length > 0) {
            const std::wstring_view name{ownerClass, static_cast<std::size_t>(length)};
            if (IsClipboardContentHostClass(name)) return PopupOwnership::ClipboardContent;
            if (IsNonContentHostClass(name)) return PopupOwnership::NonContent;
        }
        return PopupOwnership::Unknown;
    };
    HWND current = GetWindow(popup, GW_OWNER);
    if (!current) current = GetParent(popup);
    for (int depth = 0; depth < 8 && current != nullptr; ++depth) {
        if (const auto direct = classifyHwnd(current); direct != PopupOwnership::Unknown) {
            return direct;
        }
        const HWND root = GetAncestor(current, GA_ROOT);
        if (root && root != current) {
            if (const auto rootKind = classifyHwnd(root); rootKind != PopupOwnership::Unknown) {
                return rootKind;
            }
            current = root;
        }
        HWND next = GetWindow(current, GW_OWNER);
        if (!next) next = GetParent(current);
        if (next == current) break;
        current = next;
    }
    return PopupOwnership::Unknown;
}

// Only the panel STA reads or changes it. A plain value, never a WinRT object.
inline bool g_captureHidden = false;
// 同进程同 STA 线程的 EVENT_OBJECT_SHOW 钩子句柄，用于兜底捕获二级子菜单与动态控件创建的 PopupWindowSiteBridge。
inline HWINEVENTHOOK g_popupShowEventHook = nullptr;

// Best effort: Windows gives no guarantee that every capture honours it. Before
// Windows 10 2004 the window is black in a capture instead of missing from it.
inline bool ApplyCapturePrivacyToHwnd(HWND window, bool hidden, DWORD *lastError = nullptr) noexcept {
    if (!hidden) {
        if (SetWindowDisplayAffinity(window, kWdaNone) != FALSE) return true;
        if (lastError && *lastError == 0) *lastError = GetLastError();
        return false;
    }
    if (SetWindowDisplayAffinity(window, kWdaExcludeFromCapture) != FALSE) return true;
    const DWORD excludeError = GetLastError();
    if (SetWindowDisplayAffinity(window, kWdaMonitor) != FALSE) {
        // 与 WebView 路径对齐：降级为黑框保护时输出清晰诊断日志（不含任何剪贴板明文）。
        std::fprintf(stderr,
            "WinUI capture privacy degraded to WDA_MONITOR (hwnd=0x%p, excludeErr=%lu)\n",
            static_cast<void *>(window), static_cast<unsigned long>(excludeError));
        return true;
    }
    if (lastError && *lastError == 0) {
        const DWORD monitorError = GetLastError();
        *lastError = monitorError ? monitorError : excludeError;
    }
    return false;
}

// 统一按归属校验同步单个 PopupWindowSiteBridge 浮层的防截屏亲和性，绝不误伤托盘或调试窗。
inline bool SyncPopupWindowCapturePrivacy(HWND window, DWORD *firstError = nullptr) noexcept {
    if (!window) return true;
    wchar_t name[64]{};
    const auto length = GetClassNameW(window, name, static_cast<int>(std::size(name)));
    if (length <= 0) return true;
    if (std::wstring_view{name, static_cast<std::size_t>(length)} != kPopupWindowSiteBridgeClass) {
        return true;
    }
    const auto ownership = ClassifyPopupOwnership(window);
    if (ownership == PopupOwnership::ClipboardContent) {
        return ApplyCapturePrivacyToHwnd(window, g_captureHidden, firstError);
    }
    if (ownership == PopupOwnership::NonContent || !g_captureHidden) {
        // 若框架复用池曾给该浮层施加过隐藏亲和性，切归非内容窗或关闭保护时必须还原为 WDA_NONE。
        DWORD currentAffinity = kWdaNone;
        if (GetWindowDisplayAffinity(window, &currentAffinity) != FALSE && currentAffinity != kWdaNone) {
            return ApplyCapturePrivacyToHwnd(window, false, firstError);
        }
    }
    return true;
}

// STA 线程内 EVENT_OBJECT_SHOW 回调：兜底覆盖二级子菜单（颜色值/标签列表）及任意动态 XAML 浮层。
inline void CALLBACK HandlePopupWindowShowEvent(
    HWINEVENTHOOK, DWORD event, HWND hwnd, LONG idObject, LONG idChild, DWORD, DWORD) noexcept {
    if (event != EVENT_OBJECT_SHOW || idObject != OBJID_WINDOW || idChild != CHILDID_SELF || hwnd == nullptr) {
        return;
    }
    (void)SyncPopupWindowCapturePrivacy(hwnd);
}

// 安装严格限定本进程本 STA 线程的 EVENT_OBJECT_SHOW 钩子（WINEVENT_OUTOFCONTEXT）。
inline bool InstallPopupPrivacyEventHook() noexcept {
    if (g_popupShowEventHook != nullptr) return true;
    g_popupShowEventHook = SetWinEventHook(
        EVENT_OBJECT_SHOW,
        EVENT_OBJECT_SHOW,
        nullptr,
        HandlePopupWindowShowEvent,
        GetCurrentProcessId(),
        GetCurrentThreadId(),
        WINEVENT_OUTOFCONTEXT);
    return g_popupShowEventHook != nullptr;
}

// 在 STA 线程退出清理前卸载钩子，确保零句柄泄漏。
inline void UninstallPopupPrivacyEventHook() noexcept {
    if (g_popupShowEventHook != nullptr) {
        (void)UnhookWinEvent(g_popupShowEventHook);
        g_popupShowEventHook = nullptr;
    }
}

inline bool IsPopupPrivacyEventHookInstalled() noexcept {
    return g_popupShowEventHook != nullptr;
}

// Covers every open content window of this STA. New windows apply the setting
// themselves right after creation, before they are first shown.
inline bool ApplyCapturePrivacyToOpenWindows(DWORD *firstError = nullptr) noexcept {
    struct EnumState {
        bool applied = true;
        DWORD firstError = 0;
    } state{};
    EnumThreadWindows(GetCurrentThreadId(), [](HWND window, LPARAM param) -> BOOL {
        auto *enumState = reinterpret_cast<EnumState *>(param);
        wchar_t name[64]{};
        const auto length = GetClassNameW(window, name, static_cast<int>(std::size(name)));
        if (length <= 0) return TRUE;
        const std::wstring_view windowClass{name, static_cast<std::size_t>(length)};
        if (IsClipboardContentHostClass(windowClass)) {
            if (!ApplyCapturePrivacyToHwnd(window, g_captureHidden, &enumState->firstError)) {
                enumState->applied = false;
            }
            return TRUE;
        }
        if (windowClass == kPopupWindowSiteBridgeClass) {
            if (!SyncPopupWindowCapturePrivacy(window, &enumState->firstError)) {
                enumState->applied = false;
            }
        }
        return TRUE;
    }, reinterpret_cast<LPARAM>(&state));
    if (firstError && *firstError == 0) *firstError = state.firstError;
    return state.applied;
}

inline bool SetCaptureHidden(bool hidden, DWORD *firstError = nullptr) noexcept {
    g_captureHidden = hidden;
    return ApplyCapturePrivacyToOpenWindows(firstError);
}

// These windows are hidden and shown again rather than recreated.
inline void KeepCapturePrivacyWhenShown(HWND window, bool shown) noexcept {
    if (shown && g_captureHidden) (void)ApplyCapturePrivacyToHwnd(window, true);
}

// 为剪贴板内容宿主的独立 Flyout / MenuFlyout 绑定打开前与打开后亲和性同步。
inline void BindContentFlyoutPrivacy(winrt::Microsoft::UI::Xaml::Controls::Primitives::FlyoutBase const &flyout) {
    flyout.Opening([](auto const &, auto const &) {
        (void)ApplyCapturePrivacyToOpenWindows();
    });
    flyout.Opened([](auto const &, auto const &) {
        (void)ApplyCapturePrivacyToOpenWindows();
        if (const auto queue = winrt::Microsoft::UI::Dispatching::DispatcherQueue::GetForCurrentThread()) {
            // 部分 XAML 弹窗在 Opened 当帧末才完成顶层 PopupWindowSiteBridge 挂接，补一拍异步复核。
            (void)queue.TryEnqueue([] { (void)ApplyCapturePrivacyToOpenWindows(); });
        }
    });
}

// A tooltip has a window of its own, which exists only once it is open.
inline void SetContentToolTip(winrt::Microsoft::UI::Xaml::DependencyObject const &target,
    winrt::hstring const &text) {
    winrt::Microsoft::UI::Xaml::Controls::ToolTip tip;
    tip.Content(winrt::box_value(text));
    tip.Opened([](auto const &, auto const &) {
        (void)ApplyCapturePrivacyToOpenWindows();
        if (const auto queue = winrt::Microsoft::UI::Dispatching::DispatcherQueue::GetForCurrentThread()) {
            (void)queue.TryEnqueue([] { (void)ApplyCapturePrivacyToOpenWindows(); });
        }
    });
    winrt::Microsoft::UI::Xaml::Controls::ToolTipService::SetToolTip(target, tip);
}
}
