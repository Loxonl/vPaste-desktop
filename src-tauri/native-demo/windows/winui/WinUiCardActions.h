#pragma once
#include <windows.h>
#include <shobjidl.h>
#undef GetCurrentTime
#include <winrt/Windows.Data.Json.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <cstdint>
#include <functional>
#include <optional>
#include <string>
#include <utility>

namespace vpaste::winui {
using CardActionRequest = std::function<std::uint64_t(
    const std::wstring &, const std::wstring &, const std::wstring &)>;

struct CardMenuExtras {
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutItem exportImage{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutSeparator exportDivider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutSubItem colors{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button pastePlain{nullptr};
};

void SetCardShortcutLabel(winrt::Microsoft::UI::Xaml::Controls::Button const &button,
    winrt::hstring const &label, winrt::hstring const &shortcut = {});
winrt::Microsoft::UI::Xaml::Controls::Button MakeCardShortcut(
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &flyout,
    winrt::hstring const &label, const wchar_t *artwork, winrt::hstring const &shortcut, std::function<void()> action);
winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutItem MakeCardShortcutRow(
    winrt::Microsoft::UI::Xaml::Controls::Grid const &shortcuts,
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutItem const &preview);
winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutItem MakeCardMenuItem(
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &flyout,
    winrt::hstring const &label, const wchar_t *artwork,
    winrt::hstring const &shortcut = {}, std::function<void()> action = {});
winrt::Microsoft::UI::Xaml::Controls::PathIcon CardMenuIcon(const wchar_t *artwork, bool shortcut = false);
winrt::Microsoft::UI::Xaml::Controls::PathIcon MakeImageTextIcon();
winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutItem MakeImageTextAction(
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &flyout,
    std::wstring const &hash, bool english, CardActionRequest const &request);
CardMenuExtras AppendCardActions(
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &menu,
    winrt::Microsoft::UI::Xaml::Controls::Grid const &shortcuts,
    std::wstring const &hash, winrt::hstring const &type, bool english, CardActionRequest request,
    winrt::hstring const &plainShortcut);
void UpdateCardActions(winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &flyout, CardMenuExtras const &menu,
    winrt::Windows::Data::Json::JsonObject const &metadata,
    std::wstring const &hash, CardActionRequest request);

// One HWND-owned native picker. All methods run on the island's STA.
class ImageExport {
public:
    using Report = std::function<void(const std::wstring &, bool)>;
    ImageExport(HWND owner, CardActionRequest request, Report report);
    ~ImageExport();
    void Start(std::wstring const &hash);
    void Receive(winrt::Windows::Data::Json::JsonObject const &response);
    void Cancel() noexcept;
    bool Active() const noexcept { return busy_; }
#ifdef _DEBUG
    using Chooser = std::function<std::optional<std::wstring>(std::wstring const &)>;
    void SetTestChooser(Chooser chooser) { testChooser_ = std::move(chooser); }
#endif
private:
    std::optional<std::wstring> Choose(std::wstring const &name);
    HWND owner_;
    CardActionRequest request_;
    Report report_;
    bool busy_ = false;
    std::uint64_t pending_ = 0, generation_ = 0;
    std::wstring hash_, operation_;
    winrt::com_ptr<IFileSaveDialog> dialog_;
#ifdef _DEBUG
    Chooser testChooser_;
#endif
};
}
