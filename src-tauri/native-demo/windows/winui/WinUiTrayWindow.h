#pragma once
#include <windows.h>
#undef GetCurrentTime
#include <cstdint>
#include <functional>
#include <memory>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Windows.Data.Json.h>

namespace vpaste::winui {
// A lazy popup on the main WinUI STA, independent of dock visibility.
class TrayWindow {
public:
    struct Action {
        wchar_t const *name;
        POINT point;
        // Zero unless a timed pause was chosen.
        int minutes;
        // What the menu showed at the click. A timed pause can end in between,
        // and the click must still do what its row said.
        bool shownPaused;
    };
    using Request = std::function<std::uint64_t(Action const &)>;
    explicit TrayWindow(Request request);
    ~TrayWindow();
    TrayWindow(const TrayWindow &) = delete;
    TrayWindow &operator=(const TrayWindow &) = delete;
    void Show(winrt::Windows::Data::Json::JsonObject const &data);
    void Update(winrt::Windows::Data::Json::JsonObject const &data);
    void Complete(std::uint64_t request, bool succeeded);
#ifdef _DEBUG
    HWND Handle() const;
    void TestOpenTimedPause();
    winrt::Microsoft::UI::Xaml::FrameworkElement TestRoot() const;
    friend winrt::Windows::Foundation::IAsyncAction TestTrayWindow(TrayWindow &tray, std::uint32_t &stage);
#endif
private:
    struct Impl;
    std::shared_ptr<Impl> impl_;
};

#ifdef _DEBUG
winrt::Windows::Foundation::IAsyncAction TestTrayWindow(TrayWindow &tray, std::uint32_t &stage);
#endif
}
