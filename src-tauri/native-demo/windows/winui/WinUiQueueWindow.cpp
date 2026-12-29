#include "WinUiLanguage.h"
#include "WinUiQueueWindow.h"
#include "WinUiQueueView.h"
#include "WinUiAppearance.h"
#include "WinUiCapturePrivacy.h"
#include "WinUiGeometry.h"
#include "WinUiKeyboard.h"
#include <dwmapi.h>
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <utility>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Content.h>
#include <winrt/Microsoft.UI.Input.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Windows.Graphics.h>

namespace vpaste::winui {
namespace {
constexpr wchar_t QueueClass[] = L"VPasteWinUiQueueWindow";
static_assert(ShowsClipboardContent(QueueClass));
// 仅保存原生 HWND 原子快照，绝不持有任何静态 WinRT 对象。
std::atomic<HWND> g_publishedQueueWindow{nullptr};

void UpdateQueueFrame(HWND window) {
    // Keep the rounded DWM shadow; the system frame would otherwise paint an
    // additional active/inactive outline around this nonactivating popup.
    const COLORREF border = HighContrastEnabled() ? DWMWA_COLOR_DEFAULT : DWMWA_COLOR_NONE;
    (void)DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR, &border, sizeof(border));
}
}

QueueWindow::QueueWindow(HWND referenceWindow, QueueView &queueView, std::function<void()> onClose)
    : reference(referenceWindow), view(queueView), close(std::move(onClose)) {
    const auto content = view.Root();
    WNDCLASSEXW type{sizeof(WNDCLASSEXW)};
    type.lpfnWndProc = WindowProc; type.hInstance = GetModuleHandleW(nullptr);
    type.hCursor = LoadCursorW(nullptr, IDC_ARROW); type.lpszClassName = QueueClass;
    if (!RegisterClassExW(&type) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) winrt::throw_last_error();
    window = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE, QueueClass,
        L"vPaste", WS_POPUP | WS_THICKFRAME | WS_SYSMENU, 0, 0, 360, 448,
        nullptr, nullptr, GetModuleHandleW(nullptr), this);
    winrt::check_bool(window != nullptr);
    (void)ApplyCapturePrivacyToHwnd(window, g_captureHidden);
    g_publishedQueueWindow.store(window, std::memory_order_release);
    try {
        source = winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource();
        source.Initialize(winrt::Microsoft::UI::GetWindowIdFromWindow(window));
        viewport = winrt::Microsoft::UI::Xaml::Controls::Viewbox();
        viewport.Stretch(winrt::Microsoft::UI::Xaml::Media::Stretch::Fill);
        viewport.ActualThemeChanged([handle = window](auto const &sender, auto const &) {
            const BOOL dark = sender.template as<winrt::Microsoft::UI::Xaml::FrameworkElement>().ActualTheme()
                == winrt::Microsoft::UI::Xaml::ElementTheme::Dark;
            (void)DwmSetWindowAttribute(handle, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
            UpdateQueueFrame(handle);
        });
        content.Width(QueueContentWidth); content.Height(QueueContentHeight);
        viewport.Child(content); source.Content(viewport);
        source.SiteBridge().Show();
        undoKey = content.PreviewKeyDown(winrt::auto_revoke, [this](auto const &, auto const &args) {
            // A routed key can reach this island only while it owns input.
            // Keep the foreground guard independent of its retained XAML focus.
            if (GetForegroundWindow() != window || args.KeyStatus().WasKeyDown) return;
            MainKeyInput input;
            input.key = static_cast<std::uint32_t>(args.Key());
            input.control = (GetKeyState(VK_CONTROL) & 0x8000) != 0;
            input.shift = (GetKeyState(VK_SHIFT) & 0x8000) != 0;
            input.alt = (GetKeyState(VK_MENU) & 0x8000) != 0;
            input.meta = ((GetKeyState(VK_LWIN) | GetKeyState(VK_RWIN)) & 0x8000) != 0;
            if (IsUndoShortcut(input) && view.UndoRemoval()) args.Handled(true);
        });
        const auto corners = DWMWCP_ROUND;
        (void)DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, &corners, sizeof(corners));
        const MARGINS shadow{1, 1, 1, 1}; (void)DwmExtendFrameIntoClientArea(window, &shadow);
        UpdateQueueFrame(window);
        // Only the heading is a move surface; queue buttons and rows keep their input.
        const auto header = content.as<winrt::Microsoft::UI::Xaml::Controls::Grid>().Children().GetAt(0)
            .as<winrt::Microsoft::UI::Xaml::Controls::Grid>();
        header.Children().GetAt(0).PointerPressed([handle = window](auto const &, auto const &args) {
            if (!args.GetCurrentPoint(nullptr).Properties().IsLeftButtonPressed()) return;
            args.Handled(true); ReleaseCapture(); SendMessageW(handle, WM_NCLBUTTONDOWN, HTCAPTION, 0);
        });
    } catch (...) {
        undoKey.revoke();
        g_publishedQueueWindow.store(nullptr, std::memory_order_release);
        if (source) { source.Close(); source = nullptr; }
        DestroyWindow(window); window = nullptr; throw;
    }
}

QueueWindow::~QueueWindow() {
    try { undoKey.revoke(); } catch (...) {}
    g_publishedQueueWindow.store(nullptr, std::memory_order_release);
    if (source) {
        try { source.Content(nullptr); } catch (...) {}
        try { source.Close(); } catch (...) {}
        source = nullptr;
    }
    if (window) {
        SetWindowLongPtrW(window, GWLP_USERDATA, 0);
        DestroyWindow(window);
        window = nullptr;
    }
}

std::uintptr_t QueueWindow::PublishedHandle() noexcept {
    return reinterpret_cast<std::uintptr_t>(g_publishedQueueWindow.load(std::memory_order_acquire));
}

void QueueWindow::Resize() {
    if (!source) return;
    RECT bounds{}; winrt::check_bool(GetClientRect(window, &bounds));
    // Keep the user's density uniform when the work area constrains one axis;
    // the Grid's scroll row absorbs the lost space instead of squashing controls.
    const auto scale = GetDpiForWindow(window) / 96.0 * textScale;
    const auto content = viewport.Child().as<winrt::Microsoft::UI::Xaml::FrameworkElement>();
    content.Width(bounds.right / scale); content.Height(bounds.bottom / scale);
    source.SiteBridge().MoveAndResize({0, 0, bounds.right, bounds.bottom});
}

void QueueWindow::Place(RECT const &rect) {
    // 跨不同 DPI 屏幕重定位时，Windows 会在 SetWindowPos 内同步派发 WM_DPICHANGED；
    // 用 placing 守卫拦截同步建议矩形，防止对已按目标屏 DPI 计算好的尺寸做二次缩放或位置漂移。
    const auto previous = std::exchange(placing, true);
    const auto moved = SetWindowPos(window, HWND_TOPMOST,
        rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top,
        SWP_NOACTIVATE);
    placing = previous;
    winrt::check_bool(moved);
}

void QueueWindow::Constrain(RECT const *suggested) {
    if (!window || !positioned) return;
    RECT current{}; winrt::check_bool(GetWindowRect(window, &current));
    const auto fitted = FitToMonitorWorkArea(suggested ? *suggested : current);
    if (!EqualRect(&current, &fitted)) {
        const auto previous = std::exchange(placing, true);
        const auto moved = SetWindowPos(window, nullptr,
            fitted.left, fitted.top, fitted.right - fitted.left, fitted.bottom - fitted.top,
            SWP_NOZORDER | SWP_NOACTIVATE);
        placing = previous;
        winrt::check_bool(moved);
    }
    Resize();
}

void QueueWindow::Show(double scale, bool reposition) {
    const bool sizeChanged = textScale != scale; textScale = scale;
    if (!positioned || reposition || sizeChanged) {
        MONITORINFO info{sizeof(MONITORINFO)};
        winrt::check_bool(GetMonitorInfoW(MonitorFromWindow(reference, MONITOR_DEFAULTTONEAREST), &info));
        const auto dpi = GetDpiForWindow(reference) / 96.0;
        const auto width = std::min(info.rcWork.right - info.rcWork.left,
            static_cast<LONG>(std::lround(QueueContentWidth * dpi * scale)));
        const auto height = std::min(info.rcWork.bottom - info.rcWork.top,
            static_cast<LONG>(std::lround(QueueContentHeight * dpi * scale)));
        const auto left = std::max(info.rcWork.left,
            info.rcWork.right - width - static_cast<LONG>(std::lround(24 * dpi)));
        const auto top = info.rcWork.top + (info.rcWork.bottom - info.rcWork.top - height) / 2;
        Place({left, top, left + width, top + height});
        positioned = true;
    }
    Constrain(); Resize(); ShowWindow(window, SW_SHOWNOACTIVATE);
}

void QueueWindow::Hide() {
    // 队列悬浮窗平时保持 WS_EX_NOACTIVATE；若 Clear 确认条等交互曾使其获得焦点，退出时安全归还焦点。
    const bool hadForeground = window && GetForegroundWindow() == window;
    const auto previous = std::exchange(previousForeground, nullptr);
    ShowWindow(window, SW_HIDE);
    if (!hadForeground) return;
    if (reference && IsWindow(reference) && IsWindowVisible(reference)) {
        (void)SetForegroundWindow(reference);
    } else if (previous && previous != window && IsWindow(previous) && IsWindowVisible(previous)) {
        (void)SetForegroundWindow(previous);
    }
}

void QueueWindow::SetAppearance(winrt::Microsoft::UI::Xaml::ElementTheme theme) {
    SetWindowTextW(window, Localized(L"vPaste — Paste queue"));
    viewport.RequestedTheme(theme);
    const BOOL dark = ResolveDarkTheme(theme, viewport.ActualTheme());
    (void)DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
}

LRESULT CALLBACK QueueWindow::WindowProc(HWND handle, UINT message, WPARAM wparam, LPARAM lparam) {
    auto self = reinterpret_cast<QueueWindow *>(GetWindowLongPtrW(handle, GWLP_USERDATA));
    if (message == WM_NCCREATE) {
        self = static_cast<QueueWindow *>(reinterpret_cast<CREATESTRUCTW *>(lparam)->lpCreateParams);
        SetWindowLongPtrW(handle, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
    }
    if (!self) return DefWindowProcW(handle, message, wparam, lparam);
    try {
        switch (message) {
        case WM_NCCALCSIZE: if (wparam) return 0; break;
        // Keep the frame for DWM shadow, but preserve the fixed-size queue.
        case WM_NCHITTEST: return HTCLIENT;
        case WM_MOUSEACTIVATE: return MA_NOACTIVATE;
        case WM_ACTIVATE:
            if (LOWORD(wparam) != WA_INACTIVE) {
                const auto prior = reinterpret_cast<HWND>(lparam);
                if (prior && prior != handle && IsWindowVisible(prior)) self->previousForeground = prior;
            }
            break;
        case WM_ERASEBKGND: return 1;
        case WM_SHOWWINDOW: KeepCapturePrivacyWhenShown(handle, wparam != 0); break;
        case WM_SIZE: if (self->window) self->Resize(); return 0;
        case WM_DPICHANGED: {
            if (self->placing) { self->Resize(); return 0; }
            self->Constrain(reinterpret_cast<RECT *>(lparam)); return 0;
        }
        case WM_DISPLAYCHANGE: self->Constrain(); return 0;
        case WM_SETTINGCHANGE:
            if (wparam == SPI_SETWORKAREA) self->Constrain();
            self->view.RefreshAppearance();
            UpdateQueueFrame(handle);
            break;
        case WM_THEMECHANGED:
            self->view.RefreshAppearance();
            UpdateQueueFrame(handle);
            break;
        case WM_EXITSIZEMOVE: self->Constrain(); return 0;
        case WM_CLOSE: if (self->close) self->close(); return 0;
        case WM_GETMINMAXINFO: {
            const auto scale = GetDpiForWindow(handle) / 96.0 * self->textScale;
            auto limits = reinterpret_cast<MINMAXINFO *>(lparam);
            limits->ptMinTrackSize = {static_cast<LONG>(std::lround(QueueContentWidth * scale)),
                static_cast<LONG>(std::lround(ManagementMinHeight * scale))};
            return 0;
        }
        }
    } catch (winrt::hresult_error const &error) {
        std::fprintf(stderr, "WinUI queue window failed: 0x%08X\n", static_cast<unsigned>(error.code()));
    }
    return DefWindowProcW(handle, message, wparam, lparam);
}
}
