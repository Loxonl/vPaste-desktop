#pragma once
#include <windows.h>
#undef GetCurrentTime
#include <cstdint>
#include <functional>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>

namespace vpaste::winui {
class QueueView;

// An auxiliary island on the panel's existing STA; never owns the message loop.
class QueueWindow {
public:
    QueueWindow(HWND reference, QueueView &view,
        std::function<void()> close);
    ~QueueWindow();
    QueueWindow(const QueueWindow &) = delete;
    QueueWindow &operator=(const QueueWindow &) = delete;
    void Show(double textScale, bool reposition = false);
    void Hide();
    void SetAppearance(bool english, winrt::Microsoft::UI::Xaml::ElementTheme theme);
    HWND Handle() const { return window; }
    // 跨线程只读快照，供 Rust 侧判断光标是否落在可见粘贴队列窗口内。
    static std::uintptr_t PublishedHandle() noexcept;
private:
    static LRESULT CALLBACK WindowProc(HWND, UINT, WPARAM, LPARAM);
    void Place(RECT const &rect);
    void Resize();
    void Constrain(RECT const *suggested = nullptr);
    HWND window = nullptr, reference = nullptr;
    HWND previousForeground = nullptr;
    QueueView &view;
    std::function<void()> close;
    winrt::Microsoft::UI::Xaml::UIElement::PreviewKeyDown_revoker undoKey;
    winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource source{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Viewbox viewport{nullptr};
    double textScale = 1;
    bool positioned = false;
    bool placing = false;
};
}
