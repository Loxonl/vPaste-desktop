#pragma once

#include <cstdint>
#include <functional>
#include <algorithm>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Windows.Data.Json.h>

namespace vpaste::winui {

inline std::vector<std::wstring> QueueDropOrder(const std::vector<std::wstring> &current,
    const std::wstring &source, const std::wstring &target, bool after) {
    if (source == target || std::find(current.begin(), current.end(), source) == current.end() ||
        std::find(current.begin(), current.end(), target) == current.end()) return current;
    auto result = current;
    result.erase(std::find(result.begin(), result.end(), source));
    auto position = std::find(result.begin(), result.end(), target);
    if (after) ++position;
    result.insert(position, source);
    return result;
}

struct QueueRowMetric { double top, height; };

inline std::size_t QueuePointerSlot(const std::vector<QueueRowMetric> &metrics, std::size_t from, double offset) {
    const auto center = metrics[from].top + metrics[from].height / 2 + offset;
    std::size_t to = 0;
    for (std::size_t index = 0; index < metrics.size(); ++index) {
        if (index != from && center >= metrics[index].top + metrics[index].height / 2) ++to;
    }
    return to;
}

inline std::vector<std::wstring> QueuePointerOrder(const std::vector<std::wstring> &current,
    const std::vector<QueueRowMetric> &metrics, const std::wstring &source, double offset) {
    const auto found = std::find(current.begin(), current.end(), source);
    if (found == current.end() || current.size() != metrics.size()) return current;
    const auto from = static_cast<std::size_t>(found - current.begin());
    auto order = current;
    order.erase(order.begin() + from);
    order.insert(order.begin() + QueuePointerSlot(metrics, from, offset), source);
    return order;
}

class QueueView {
public:
    using RequestCallback = std::function<std::uint64_t(
        const std::wstring &operation, const std::wstring &hash,
        const std::vector<std::wstring> &hashes)>;
    using CloseCallback = std::function<void(std::optional<std::uint64_t> confirmedRevision)>;
    using ExitFocusCallback = std::function<bool(bool)>;

    QueueView(RequestCallback request, CloseCallback close, ExitFocusCallback exitFocus = {});
    ~QueueView();

    QueueView(const QueueView &) = delete;
    QueueView &operator=(const QueueView &) = delete;
    QueueView(QueueView &&) noexcept;
    QueueView &operator=(QueueView &&) noexcept;

    winrt::Microsoft::UI::Xaml::FrameworkElement Root() const;
    void SetState(winrt::Windows::Data::Json::JsonObject const &state, bool preserveFeedback = false);
    bool Receive(winrt::Windows::Data::Json::JsonObject const &response);
    void SetError(const std::wstring &message);
    void SetLanguage(bool english);
    void SetTheme(winrt::Microsoft::UI::Xaml::ElementTheme theme);
    void AddItems(const std::vector<std::wstring> &hashes);
    void ConfirmExit(winrt::Windows::Data::Json::JsonObject const &state);
    void DismissExitConfirmation();
    bool HandleExitKey(unsigned key, bool repeated);
    void CancelDrag();
    void Activate();
    void Deactivate();
#ifdef _DEBUG
    bool TestBeginReorder(const std::wstring &hash);
    void TestDropReorder(const std::wstring &target, bool after);
    void TestDragScroll(int direction);
    void TestMoveByKeyboard(const std::wstring &hash, int direction);
    bool TestStartPointerReorder(const std::wstring &hash, double y);
    void TestMovePointerReorder(double y);
    void TestEndPointerReorder(bool commit);
#endif

private:
#ifdef _DEBUG
    friend winrt::Windows::Foundation::IAsyncAction TestQueueRowContinuityControls(
        winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
    friend winrt::Windows::Foundation::IAsyncAction TestQueuePointerReorderControls(
        winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
    friend winrt::Windows::Foundation::IAsyncAction TestBatch2QueueControls(
        winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::vector<std::string> &failures);
#endif
    struct Impl;
    std::shared_ptr<Impl> m_impl;
};

#ifdef _DEBUG
winrt::Windows::Foundation::IAsyncAction TestQueueUndoExpiryControls(
    winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
winrt::Windows::Foundation::IAsyncAction TestQueueFocusContinuityControls(
    winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
winrt::Windows::Foundation::IAsyncAction TestQueueConsolidationControls(
    winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
winrt::Windows::Foundation::IAsyncAction TestQueueFailureRecoveryControls(
    winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
winrt::Windows::Foundation::IAsyncAction TestQueueRowContinuityControls(
    winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
winrt::Windows::Foundation::IAsyncAction TestQueuePointerReorderControls(
    winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::uint32_t &stage);
winrt::Windows::Foundation::IAsyncAction TestBatch2QueueControls(
    winrt::Microsoft::UI::Xaml::FrameworkElement fixture, std::vector<std::string> &failures);
#endif

} // namespace vpaste::winui
