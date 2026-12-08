#pragma once

#include <windows.h>
#undef GetCurrentTime
#include <atomic>
#include <cstdint>
#include <functional>
#include <memory>
#include <string>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Windows.ApplicationModel.DataTransfer.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.h>

namespace vpaste::winui {

struct DragRequestState {
    std::uint64_t id = 0;
    std::atomic_bool ended = false;
    bool Accepts(std::uint64_t request) const { return !ended.load() && id != 0 && id == request; }
    bool End() { return !ended.exchange(true); }
};

// 判断指针物理屏幕坐标是否已越出主面板物理矩形（Per-Monitor V2 下天然免 DPI 换算）。
bool IsCursorOutsidePanelRect(RECT const &panelRect, POINT const &cursorPt) noexcept;

// Separate from gesture ownership so native tests can inspect the real package.
winrt::Windows::Foundation::IAsyncAction PopulateDragPackage(
    winrt::Windows::ApplicationModel::DataTransfer::DataPackage package,
    winrt::Windows::Data::Json::JsonObject data);
void DeclareDragFormats(winrt::Windows::ApplicationModel::DataTransfer::DataPackage const &package,
    std::wstring const &type, bool rich,
    winrt::Windows::ApplicationModel::DataTransfer::DataProviderHandler const &provider);
bool SuppressInternalCardDrag(winrt::Microsoft::UI::Xaml::DragEventArgs const &args, bool ownCardDrag);

class CardDragSource {
public:
    using Request = std::function<std::uint64_t(const std::wstring &, const std::wstring &)>;
    using Completed = std::function<void(bool, const winrt::hstring &)>;
    // 拖拽就绪后每 ~33ms 轮询是否首次越界；返回 true 表示已隐藏或无需继续轮询。
    using PollBoundary = std::function<bool()>;
    CardDragSource(Request request, Completed completed, PollBoundary pollBoundary = {});
    ~CardDragSource();
    CardDragSource(const CardDragSource &) = delete;
    CardDragSource &operator=(const CardDragSource &) = delete;
    CardDragSource(CardDragSource &&) = delete;
    CardDragSource &operator=(CardDragSource &&) = delete;
    void Start(const winrt::Microsoft::UI::Xaml::UIElement &source,
               const winrt::Microsoft::UI::Xaml::DragStartingEventArgs &args,
               const std::wstring &hash, const std::wstring &type, bool rich);
    void Receive(const winrt::Windows::Data::Json::JsonObject &response);
    void Finish(const winrt::Microsoft::UI::Xaml::UIElement &source,
                winrt::Windows::ApplicationModel::DataTransfer::DataPackageOperation result);
    void Cancel();
    void StopBoundaryPolling();
    bool Active() const;
    bool Ready() const;
#ifdef _DEBUG
    void StartForTest(const winrt::Microsoft::UI::Xaml::UIElement &source,
                      const std::wstring &hash, bool withDeferral = true);
    void CompletePreparedForTest(winrt::Windows::ApplicationModel::DataTransfer::DataPackage prepared);
    bool PollingBoundaryForTest() const;
    winrt::Windows::ApplicationModel::DataTransfer::DataPackage PreparedPackageForTest() const;
    static winrt::Windows::Foundation::IAsyncAction TestDataProviders(
        winrt::Windows::ApplicationModel::DataTransfer::DataPackage prepared,
        std::wstring type, bool rich);
#endif
private:
    struct Impl;
    std::shared_ptr<Impl> m_impl;
};

} // namespace vpaste::winui
