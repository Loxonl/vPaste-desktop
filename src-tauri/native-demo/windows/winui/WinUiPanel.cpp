#ifndef UNICODE
#define UNICODE
#endif
#ifndef _UNICODE
#define _UNICODE
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif

#include <windows.h>
#ifdef _DEBUG
#include <crtdbg.h>
#endif
#include <objbase.h>
#include <bcrypt.h>
#ifdef _DEBUG
#include <dxgi1_4.h>
#endif
#include <shobjidl.h>
#include <shlobj.h>
#include <shellapi.h>
#include <dwmapi.h>

// Avoid the Win32 macro colliding with WinUI Storyboard.GetCurrentTime.
#undef GetCurrentTime

#include <winrt/Microsoft.UI.h>
#include <winrt/Microsoft.UI.Content.h>
#include <winrt/Microsoft.UI.Composition.SystemBackdrops.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.UI.Input.h>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Microsoft.UI.Xaml.Markup.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.Media.Animation.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <winrt/Microsoft.UI.Xaml.XamlTypeInfo.h>
#include <winrt/Microsoft.UI.Text.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.ApplicationModel.DataTransfer.h>
#include <winrt/Windows.Graphics.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.h>
#include <winrt/Windows.UI.Xaml.Interop.h>
#ifdef _DEBUG
#include <winrt/Microsoft.UI.Xaml.Documents.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Provider.h>
winrt::Windows::Foundation::IAsyncAction NextNativeFrame() {
    const winrt::apartment_context ui;
    winrt::handle ready{CreateEventW(nullptr, false, false, nullptr)};
    winrt::check_bool(static_cast<bool>(ready));
    const auto token = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(
        [signal = ready.get()](auto const &, auto const &) { SetEvent(signal); });
    const bool rendered = co_await winrt::resume_on_signal(ready.get(), std::chrono::seconds(5));
    co_await ui;
    winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(token);
    winrt::check_hresult(rendered ? S_OK : HRESULT_FROM_WIN32(ERROR_TIMEOUT));
}

#include <winrt/Windows.Graphics.Imaging.h>
#include <winrt/Windows.Storage.h>
#endif

#include "WinUiLanguage.h"
#include "WinUiQueueView.h"
#include "WinUiQueueWindow.h"
#include "WinUiTrayWindow.h"
#include "WinUiTagManager.h"
#include "WinUiFilterEditor.h"
#include "WinUiNameEmoji.h"
#include "WinUiAppearance.h"
#include "WinUiBackdrop.h"
#include "WinUiMenuFocus.h"
#include "WinUiRichContent.h"
#include "WinUiDrag.h"
#include "WinUiCardActions.h"
#include "WinUiCardArtwork.h"
#include "WinUiKeyboard.h"
#include "WinUiHistoryViewport.h"
#include "WinUiRecordTagEditor.h"
#include "WinUiCardContent.h"
#include "WinUiAppActions.h"
#include "WinUiHeaderArtwork.h"
#include "WinUiCardPreview.h"
#include "WinUiHoverPreview.h"
#include "WinUiReader.h"
#include "WinUiOnboarding.h"
#include "WinUiMotion.h"
#include "WinUiIconMotion.h"
#include "WinUiDockMotion.h"
#include "WinUiGeometry.h"
#include "WinUiTabIndicator.h"
#include "WinUiBridge.h"
#include "WinUiCapturePrivacy.h"
#include "WinUiDiagnostics.h"
#include "WinUiResourceProbe.h"
#include "WinUiMaterialRecipe.h"
#ifdef _DEBUG
#include "WinUiAcrylicTuner.h"
#endif

#include <chrono>
#include <cmath>
#include <algorithm>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <future>
#include <iterator>
#include <memory>
#include <mutex>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>
#include <deque>

namespace {

using VisibilityChanged = void(__cdecl *)(bool);
using PanelRequest = void(__cdecl *)(const std::uint8_t *, std::size_t);

// Supply WinUI's standard control templates and XAML metadata to the island.
struct XamlApplication : winrt::Microsoft::UI::Xaml::ApplicationT<
                             XamlApplication,
                             winrt::Microsoft::UI::Xaml::Markup::IXamlMetadataProvider> {
    winrt::Microsoft::UI::Xaml::Markup::IXamlType GetXamlType(
        winrt::Windows::UI::Xaml::Interop::TypeName const &type) {
        return metadata.GetXamlType(type);
    }

    winrt::Microsoft::UI::Xaml::Markup::IXamlType GetXamlType(
        winrt::hstring const &name) {
        return metadata.GetXamlType(name);
    }

    winrt::com_array<winrt::Microsoft::UI::Xaml::Markup::XmlnsDefinition>
    GetXmlnsDefinitions() {
        return metadata.GetXmlnsDefinitions();
    }

private:
    winrt::Microsoft::UI::Xaml::XamlTypeInfo::XamlControlsXamlMetaDataProvider metadata;
};

constexpr wchar_t kWindowClass[] = L"VPasteWinUiExperimentWindow";
static_assert(vpaste::winui::ShowsClipboardContent(kWindowClass));
constexpr int kWindowWidth = 980;
constexpr double kPanelHeight = 302;
constexpr double kHeaderHeight = 48;
constexpr double kHeaderInset = 28;
constexpr double kCardWidth = 220;
constexpr double kCardHeight = 230;
constexpr double kCardRadius = 14;
constexpr double kCardHeaderHeight = 48;
constexpr DWORD kDockedWindowStyle = WS_POPUP | WS_THICKFRAME | WS_SYSMENU;
constexpr UINT kShowWindow = WM_APP + 1;
constexpr UINT kHideWindow = WM_APP + 2;
constexpr UINT kToggleWindow = WM_APP + 3;
constexpr UINT kStopWindow = WM_APP + 4;
constexpr UINT kPanelResponse = WM_APP + 5;
constexpr UINT kRefreshHistory = WM_APP + 6;
constexpr UINT kSetTheme = WM_APP + 7;
constexpr UINT kSetLanguage = WM_APP + 8;
constexpr WPARAM kKeepTranslations = 2;
constexpr UINT kSetClickMode = WM_APP + 9;
constexpr UINT kRefreshTags = WM_APP + 10;
constexpr UINT kSetQueueView = WM_APP + 11;
constexpr UINT kShowQueueNoActivate = WM_APP + 12;
constexpr UINT kHideForQueuePaste = WM_APP + 13;
constexpr UINT kFocusHistory = WM_APP + 14;
constexpr LPARAM kPreviewFocusReturn = 1;
constexpr UINT kSetLayout = WM_APP + 15;
constexpr UINT kSetBehavior = WM_APP + 16;
constexpr UINT kSyncHistoryViewport = WM_APP + 17;
constexpr UINT kGetLayout = WM_APP + 18;
constexpr UINT kSetPreviewLayout = WM_APP + 19;
constexpr UINT kSetSizePreview = WM_APP + 20;
constexpr UINT kDockRevealReady = WM_APP + 21;
constexpr UINT kSyncVisibleLinkPreviews = WM_APP + 22;
constexpr UINT kSetTransparency = WM_APP + 23;
constexpr UINT kSetTransparencyPreview = WM_APP + 24;
constexpr UINT kGetTransparencyCapabilities = WM_APP + 25;
constexpr UINT kSetCaptureHidden = WM_APP + 26;
// 高位定时器 ID，避免与自增的 g_panel.dockRevealGeneration（1, 2, 3...）发生碰撞。
constexpr UINT_PTR kInactiveOutsideClickTimer = 0x56500101ULL;
constexpr UINT kInactiveOutsideClickIntervalMs = 16;

struct TransparencyPreviewArgs {
    bool active;
    int transparencyPct;
    bool forceInputActive;
};

struct TransparencyCapabilities {
    bool highContrast;
    bool transparencySupported;
};

struct PanelLayout {
    std::int32_t x, y, width, height;
    double screenScale, panelScale;
};
static_assert(sizeof(PanelLayout) == 32);

enum class CardDetailState { Idle, Loading, Ready, Limited, Failed };
struct HistoryRowVisual {
    winrt::Microsoft::UI::Xaml::Controls::Border surface{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border header{nullptr};
    winrt::hstring itemType;
    winrt::Microsoft::UI::Xaml::Controls::Image image{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock type{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock preview{nullptr};
    winrt::hstring sourceName;
    winrt::Microsoft::UI::Xaml::Controls::TextBlock tags{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock dimensions{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button pinButton{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button favoriteButton{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border mediaFrame{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border colorSwatch{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::FontIcon contentIcon{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid body{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock time{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::StackPanel actions{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Image sourceIcon{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border sourceFrame{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock subtitle{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock format{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border richFrame{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock richBadge{nullptr};
    std::optional<winrt::Windows::UI::Color> accent;
    std::vector<std::int64_t> tagIds;
    vpaste::winui::CardMenuExtras menu;
    winrt::Microsoft::UI::Xaml::Controls::Border shortcutHint{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid detailFeedback{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock detailStatus{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button retryDetails{nullptr};
    winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage pendingBitmap{nullptr};
    std::uint64_t cardRequestId = 0;
    std::uint64_t linkPreviewSyncSession = 0;
    std::uint64_t linkPreviewSyncView = 0;
    std::uint64_t linkPreviewSyncRequest = 0;
    std::uint64_t cardLinkSession = 0;
    std::uint64_t cardLinkView = 0;
    CardDetailState detailState = CardDetailState::Idle;
    double imageWidth = 0, imageHeight = 0;
    std::uint64_t recordId = 0;
    winrt::Microsoft::UI::Xaml::Controls::Border outline{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border hoverBorder{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border tagChip{nullptr};
    bool pointerOver = false;
    winrt::Microsoft::UI::Xaml::Controls::TextBlock gifBadge{nullptr};
    winrt::hstring summary;
    winrt::Microsoft::UI::Xaml::FrameworkElement frame{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border richBadgeFrame{nullptr}, gifBadgeFrame{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border imageMatte{nullptr};
    bool linkIcon = false;
    winrt::Microsoft::UI::Xaml::Controls::Border filePresentation{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border dimensionsFrame{nullptr};
    winrt::Windows::Data::Json::JsonObject fileData{nullptr};
    std::optional<bool> filePresentationDark;
    winrt::Microsoft::UI::Xaml::Controls::Border fileInvalidBadge{nullptr};
    winrt::hstring visualType;
    std::shared_ptr<vpaste::winui::AutoScrollCardPreview> autoPreview, richAutoPreview;
    std::shared_ptr<vpaste::winui::CardRecordTags> recordTags;
    bool isRichText = false;
    bool pinned = false;
    bool favorite = false;
    winrt::Microsoft::UI::Xaml::Controls::MenuFlyout contextMenu{nullptr};
    winrt::Windows::Data::Json::JsonObject pendingMenuActions{nullptr};
    winrt::event_token pendingBitmapOpenedToken{};
    winrt::event_token pendingBitmapFailedToken{};
    winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer bitmapLoadTimer{nullptr};
    winrt::hstring mediaNote;
    // 上层按需流式动图承载控件（默认 Collapsed + Source(nullptr)，与底层静态 row.image 双层叠放）。
    winrt::Microsoft::UI::Xaml::Controls::Image animatedImage{nullptr};
    // 严格只降不升消费后端 previewTier 契约（仅 "autoPlayOnFocus" 允许焦点播放）。
    winrt::hstring previewTier;
    bool isAnimatedGif = false;
    // 记录当前静态底图对应的资产路径，用于 cardAnimated 复核发现同路径换源时强制刷新底图避免残留旧 A。
    std::wstring committedAssetPath;
};

constexpr std::int64_t kDefaultCardBitmapLoadTimeoutMs = 2500;
constexpr std::int64_t kDefaultGifFocusDebounceMs = 140;
constexpr std::int64_t kDefaultGifLoadTimeoutMs = 2500;
constexpr std::uint64_t kMaxAnimatedGifSourceBytes = 10ull * 1024ull * 1024ull;
#ifdef _DEBUG
std::int64_t g_cardBitmapLoadTimeoutMs = kDefaultCardBitmapLoadTimeoutMs;
std::uint32_t g_cardBitmapTimeoutCount = 0;
std::int64_t g_gifFocusDebounceMs = kDefaultGifFocusDebounceMs;
std::int64_t g_gifLoadTimeoutMs = kDefaultGifLoadTimeoutMs;
std::int64_t g_testGifBackgroundReadDelayMs = 0;
bool g_forceReducedMotionForGifTest = false;
bool g_allowInactiveForegroundForGifTest = false;
#endif

// 精确 140ms 焦点防抖纯判定边界：elapsedMs < thresholdMs（如 139ms）绝不触发，>= 140ms 才允许触发。
inline bool ShouldTriggerGifDebounce(std::int64_t elapsedMs, std::int64_t thresholdMs = kDefaultGifFocusDebounceMs) noexcept {
    return elapsedMs >= thresholdMs;
}

// 全主面板唯一的单活跃 GIF 焦点播放控制器（任意时刻至多 1 张卡片处于防抖/请求/解码/播放态）。
enum class ActiveGifPhase {
    Idle,
    PendingDebounce,
    Requesting,
    Decoding,
    Playing,
};

struct ActiveGifController {
    std::uint64_t sessionId = 0;
    std::uint64_t viewEpoch = 1;
    std::uint64_t loadSeq = 0;
    std::wstring targetHash;
    std::uint64_t requestId = 0;
    ActiveGifPhase phase = ActiveGifPhase::Idle;
    std::chrono::steady_clock::time_point debounceStartedAt{};
    // 输入仲裁状态：独立保存键盘选中与真实鼠标悬停目标，改权前先滤抖，移出卡片后回落键选卡。
    std::wstring keyboardSelectedHash;
    std::wstring pointerHash;
    std::optional<winrt::Windows::Foundation::Point> lastPointerPoint;
    bool keyboardSuppressesPointer = false;
    // 阻断标志位（含菜单打开深度计数与全部共享/原生预览窗全生命周期阻断）。
    bool windowActive = true;
    bool historyScrolling = false;
    int menuOpenDepth = 0;
    bool readerOpen = false;
    bool sharedPreviewOpen = false;
    // 定时器与在途流式动图资源（严格可撤销订阅 + 显式关流）。
    winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer debounceTimer{nullptr};
    winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer loadTimeoutTimer{nullptr};
    winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage activeBitmap{nullptr};
    winrt::Windows::Storage::Streams::InMemoryRandomAccessStream activeStream{nullptr};
    winrt::event_token openedToken{};
    winrt::event_token failedToken{};
    bool openedReceived = false;
    bool committedPlay = false;
};

ActiveGifController g_activeGif;

struct Panel {
    HWND window = nullptr;
    std::unique_ptr<vpaste::winui::DockMotion> dockMotion;
    winrt::Microsoft::UI::Xaml::Controls::Grid root{nullptr};
    std::shared_ptr<vpaste::winui::MenuOpeningInput> menuInput;
    winrt::Microsoft::UI::Xaml::Controls::Grid header{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid shadowReceiver{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid dockHost{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border topBorder{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Viewbox viewport{nullptr};
    winrt::Microsoft::UI::Xaml::Hosting::WindowsXamlManager xamlManager{nullptr};
    winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource xamlSource{nullptr};
    winrt::Microsoft::UI::Xaml::Media::SolidColorBrush windowCanvas{nullptr};
    winrt::com_ptr<vpaste::winui::ActiveAcrylicBackdrop> acrylicBackdrop;
    UINT_PTR dockRevealTimer = 0;
    winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendered_revoker dockRendered;
    std::uint64_t dockRevealGeneration = 0;
    bool dockFramePresented = false;
    bool dockRevealAnimate = false;
    bool refreshHistoryOnReveal = false, refreshTagsOnReveal = false;
    winrt::Microsoft::UI::Xaml::Controls::TextBox search{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid searchField{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBox::TextChanging_revoker searchChanging;
    winrt::Microsoft::UI::Xaml::Controls::TextBox::TextCompositionStarted_revoker searchCompositionStarted;
    winrt::Microsoft::UI::Xaml::Controls::TextBox::TextCompositionEnded_revoker searchCompositionEnded;
    winrt::Microsoft::UI::Xaml::Controls::Button searchButton{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button searchLead{nullptr};
    bool searchPointerOver = false;
    winrt::Microsoft::UI::Xaml::Controls::StackPanel commands{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid tabArea{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::SelectorBar filter{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border tabDivider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Grid filterScrollHost{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::ScrollViewer filterScroll{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::StackPanel filterStrip{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border filterFadeLeft{nullptr}, filterFadeRight{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border tabIndicatorHost{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border tabDropMarker{nullptr};
    std::unique_ptr<vpaste::winui::TabIndicator> tabIndicator;
    winrt::weak_ref<winrt::Microsoft::UI::Xaml::Controls::SelectorBarItem> indicatorSelection;
    bool indicatorInScroll = false;
    bool indicatorCrossingToScroll = false;
    winrt::Microsoft::UI::Xaml::Controls::SelectorBar customTabs{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button addTag{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::ComboBox tagFilter{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::ListView history{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::ScrollViewer historyScroll{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::ScrollViewer::ViewChanged_revoker historyScrollChanged;
    winrt::Microsoft::UI::Xaml::Controls::ScrollViewer::DirectManipulationStarted_revoker historyManipulation;
    winrt::Microsoft::UI::Xaml::Controls::TextBlock status{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::ProgressBar loading{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::StackPanel emptyState{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::FontIcon emptyIcon{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button resetFilters{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button retry{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button cancelSelection{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border selectionBar{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock selectionTitle{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::TextBlock selectionCount{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::ContentDialog deletionDialog{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::InfoBar feedback{nullptr}, staleHistory{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button queueAdd{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button undoDelete{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border historyRemovalNotice{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button queueOpen{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button settings{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Button more{nullptr};
    std::unique_ptr<vpaste::winui::QueueView> queueView;
    std::unique_ptr<vpaste::winui::QueueWindow> queueWindow;
    std::unique_ptr<vpaste::winui::TrayWindow> trayWindow;
    std::unique_ptr<vpaste::winui::Reader> reader;
    std::unique_ptr<vpaste::winui::Reader> textEditor;
    std::unique_ptr<vpaste::winui::OnboardingView> onboarding;
    std::unique_ptr<vpaste::winui::TagManager> tagManager;
    std::unique_ptr<vpaste::winui::CardDragSource> cardDrag;
    std::unique_ptr<vpaste::winui::FilterEditor> filterEditor;
    std::unique_ptr<vpaste::winui::RecordTagEditor> recordTagEditor;
    std::unique_ptr<vpaste::winui::ImageExport> imageExport;
    std::unique_ptr<vpaste::winui::AppActions> appActions;
    std::unique_ptr<vpaste::winui::HoverPreview> hoverPreview;
    winrt::Microsoft::UI::Xaml::Controls::Border headerDivider{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border headerHighlight{nullptr};
    winrt::Microsoft::UI::Xaml::Controls::Border canvasOverlay{nullptr};
#ifdef _DEBUG
    std::unique_ptr<vpaste::winui::AcrylicTunerWindow> acrylicTuner;
#endif
    bool tagManagerViewActive = false;
    std::vector<HistoryRowVisual> rows;
    std::vector<bool> cardRequested;
};

Panel g_panel;
bool PanelVisible() {
    return g_panel.dockMotion && g_panel.dockMotion->Visible() && IsWindowVisible(g_panel.window);
}
void SyncTabIndicator();
bool NativeEditorOpen() {
    return (g_panel.filterEditor && g_panel.filterEditor->IsOpen()) ||
        (g_panel.recordTagEditor && g_panel.recordTagEditor->IsOpen()) ||
        (g_panel.appActions && g_panel.appActions->ModalOpen());
}
std::uint64_t g_searchSubmitRequestId = 0;
winrt::hstring g_searchText;
bool g_searchComposing = false;
void ScheduleHistoryFocus(WPARAM wparam = 0);
winrt::Microsoft::UI::Xaml::ElementTheme EffectivePanelTheme(
    winrt::Microsoft::UI::Xaml::ElementTheme requested) noexcept;
std::uint64_t g_latestHoverRequestId = 0;
int g_searchSubmitIndex = 0;
std::wstring g_submitSelectedHash;
bool g_searchSubmitPlain = false, g_searchSubmitQuick = false;
vpaste::winui::PanelBehavior g_behavior;
bool g_altHints = false;
bool g_linkPreviewVisible = false;
std::uint64_t g_visibleLinkPreviewSession = 1;
std::uint64_t g_linkPreviewView = 1;
std::uint64_t g_postedLinkPreviewSession = 0;
struct HistoryViewState {
    struct Restore { double offset; std::uint64_t request; bool applied = false; };
    vpaste::winui::HistoryQuery visibleQuery, requestedQuery;
    winrt::hstring renderedItems;
    std::optional<Restore> restore;
    std::optional<vpaste::winui::HistoryQuery> removedTabFallback;
    std::optional<std::tuple<bool, std::uint64_t, std::uint64_t, std::uint64_t>> lastAutoCursor;
    // Text changes retire in-flight requests before the next debounce dispatches.
    std::uint64_t visibleQueryId = 0, discardThrough = 0;
    double parkedOffset = 0;
    bool resetOnShow = false, pageFailed = false, reconciling = false, projectionDirty = false;
} g_historyView;
std::optional<winrt::event_token> g_historyVerifyToken;
winrt::Microsoft::UI::Xaml::Application::UnhandledException_revoker g_unhandledExceptionRevoker;
vpaste::winui::DiagnosticsLogger g_diagnostics;
vpaste::winui::PowerLifecycleTracker g_powerLifecycle;

void LogWinUiDiagnostic(std::string_view eventName, std::string_view details) noexcept {
    (void)g_diagnostics.WriteLine(eventName, details);
}

void LogWinUiError(
    const char *context,
    HRESULT code,
    std::string_view rawMessage = {}) noexcept {
    try {
        const auto snapshot = g_powerLifecycle.Snapshot(GetTickCount64());
        const auto cleanMessage = vpaste::winui::SanitizeDiagnosticText(rawMessage);
        char buffer[512]{};
        const int len = std::snprintf(
            buffer, sizeof(buffer),
            "context=%s hr=0x%08X visible=%d tagManager=%d acrylic=%d suspendCount=%llu resumeCount=%llu pendingResumeShow=%d sinceResumeMs=%llu msg=\"%s\"",
            context ? context : "unknown",
            static_cast<unsigned>(code),
            PanelVisible() ? 1 : 0,
            g_panel.tagManagerViewActive ? 1 : 0,
            g_panel.acrylicBackdrop ? 1 : 0,
            static_cast<unsigned long long>(snapshot.suspendCount),
            static_cast<unsigned long long>(snapshot.resumeCount),
            snapshot.pendingFirstShow ? 1 : 0,
            static_cast<unsigned long long>(snapshot.elapsedSinceResumeMs),
            cleanMessage.c_str());
        if (len > 0) {
            LogWinUiDiagnostic("winui_error", std::string_view(buffer, static_cast<std::size_t>(len)));
        }
    } catch (...) {}
}

// 高频 XAML 事件回调顶层异常隔离辅助：记录脱敏诊断日志并阻断异常传播到 RoFailFastWithErrorContext。
template <typename Func>
void RunSafeXamlCallback(const char *context, Func &&fn) noexcept {
    try {
        fn();
    } catch (winrt::hresult_error const &error) {
        LogWinUiError(context, error.code(), winrt::to_string(error.message()));
    } catch (...) {
        LogWinUiError(context, winrt::to_hresult());
    }
}

// RunUiThread 清理段分步隔离辅助：任一资源释放抛异常时仅记日志，不触发 std::terminate 且不跳过后续清理。
template <typename Func>
void SafeCleanup(const char *step, Func &&fn) noexcept {
    try {
        fn();
    } catch (winrt::hresult_error const &error) {
        LogWinUiError(step, error.code(), winrt::to_string(error.message()));
    } catch (...) {
        LogWinUiError(step, winrt::to_hresult());
    }
}

void LogPowerResumeFirstShow(vpaste::winui::PowerResumeContext const &context, bool freshShow) noexcept {
    try {
        char buffer[384]{};
        const int len = std::snprintf(
            buffer, sizeof(buffer),
            "suspendCount=%llu resumeCount=%llu sleepMs=%llu sinceResumeMs=%llu resumeKind=%s freshShow=%d tagManager=%d acrylic=%d",
            static_cast<unsigned long long>(context.suspendCount),
            static_cast<unsigned long long>(context.resumeCount),
            static_cast<unsigned long long>(context.sleepDurationMs),
            static_cast<unsigned long long>(context.elapsedSinceResumeMs),
            context.userResume ? "user" : "automatic",
            freshShow ? 1 : 0,
            g_panel.tagManagerViewActive ? 1 : 0,
            g_panel.acrylicBackdrop ? 1 : 0);
        if (len > 0) {
            LogWinUiDiagnostic("power_resume_first_show", std::string_view(buffer, static_cast<std::size_t>(len)));
        }
    } catch (...) {}
}

void SyncHistoryViewport();
void MaybeLoadMoreHistory();
winrt::Microsoft::UI::Dispatching::DispatcherQueueController g_dispatcher{nullptr};
std::mutex g_stateMutex;
std::condition_variable g_stateChanged;
std::thread g_uiThread;
HRESULT g_startResult = E_PENDING;
bool g_startFinished = false;
bool g_startTimedOut = false;
bool g_shutdownRequested = false;
bool g_uiThreadExited = false;
std::atomic<bool> g_uiThreadDetached{false};
constexpr DWORD kUiShutdownTimeoutMs = 3000;
VisibilityChanged g_visibilityChanged = nullptr;
PanelRequest g_request = nullptr;

VisibilityChanged SnapshotVisibilityCallback() noexcept {
    std::lock_guard lock(g_stateMutex);
    return g_visibilityChanged;
}

PanelRequest SnapshotRequestCallback() noexcept {
    std::lock_guard lock(g_stateMutex);
    return g_request;
}
bool g_singleClickPaste = true;
bool g_updatingLanguage = false;
bool g_updatingTagFilter = false;
bool g_updatingHistorySelection = false;
bool g_queueSelectionMode = false;
std::wstring g_queueReturnHash;
struct CardTarget {
    std::wstring hash;
    std::uint64_t recordId;
    bool operator==(const CardTarget &) const = default;
};
HistoryRowVisual *FindCard(const std::wstring &hash);
std::uint64_t g_textEditorOpenRequest = 0;
std::optional<CardTarget> g_textEditorRequestedCard, g_textEditorOrigin;
bool g_textEditorRefreshAfterSave = false;
struct TextEditorReturn {
    CardTarget target;
    vpaste::winui::HistoryQuery query;
    std::wstring selection;
};
std::optional<TextEditorReturn> g_textEditorReturnAfterQuery;
struct QueuePreviewFocus {
    CardTarget target;
    std::uint64_t request, generation = 0;
    bool ready = false, closed = false;
};
std::optional<QueuePreviewFocus> g_queuePreviewFocus;
std::optional<CardTarget> g_recordTagAssignmentTarget;
bool g_queueViewActive = false;
bool g_deleteConfirmationOpen = false;
bool g_applyingLayout = false;
bool g_layoutPending = false;
bool g_sizePreviewActive = false;
bool g_sizePreviewRestoreHitTestVisible = true;
int g_configuredTransparencyPct = 50;
std::optional<int> g_previewTransparencyPct;
bool g_transparencyPreviewActive = false;
winrt::Windows::UI::ViewManagement::UISettings g_panelUiSettings{nullptr};
winrt::Windows::UI::ViewManagement::UISettings::AdvancedEffectsEnabledChanged_revoker g_advancedEffectsChanged;
winrt::Windows::UI::ViewManagement::UISettings::AnimationsEnabledChanged_revoker g_animationsEnabledChanged;
bool g_historyRefreshAfterDrag = false;
bool g_hiddenForCardDrag = false;
bool g_suppressDragTap = false;
bool g_inactiveOutsideClickTimerActive = false;
vpaste::winui::InactiveOutsideClickDetector g_inactiveOutsideClickDetector;
#ifdef _DEBUG
std::optional<POINT> g_testDragCursorOverride;
// Private test desktops have no foreground HWND. Scope the simulated
// active state to tests of foreground keyboard navigation.
struct ActiveHistoryForTest {
    static inline bool active = false;
    const bool previous = std::exchange(active, true);
    ~ActiveHistoryForTest() { active = previous; }
};
#endif
PanelLayout g_dockedLayout{0, 0, kWindowWidth, static_cast<int>(kPanelHeight), 1, 1};
std::uint32_t g_themeMode = 0;
std::uint64_t g_requestId = 0;
std::uint64_t g_historyRemovalRequest = 0, g_removalUndo = 0, g_removalStateAfter = 0;
std::uint64_t g_historyRemovalRefreshId = 0;
std::deque<CardTarget> g_historyRemovalQueue;
std::vector<CardTarget> g_committedHistoryRemovals;
std::uint64_t g_latestQueryId = 0;
std::uint64_t g_latestHistoryRequestId = 0;
std::uint64_t g_latestTagsRequestId = 0;
bool g_recordTagsLoaded = false;
bool g_recordTagsFailed = false;
std::set<std::uint64_t> g_cardTagRequests;
std::uint64_t g_latestFiltersRequestId = 0;
std::vector<winrt::Windows::Data::Json::JsonObject> g_customFilters;
std::optional<std::vector<winrt::Windows::Data::Json::JsonObject>> g_tutorialPreviewFilters;
std::vector<std::wstring> g_tabOrder, g_dynamicIds;
std::uint64_t g_tabOrderLoadRequest = 0;
std::uint64_t g_tabOrderSaveRequest = 0, g_editorGeneration = 0;
std::uint64_t g_tabDeleteRequest = 0;
std::wstring g_tabDeleteOperation;
winrt::hstring g_renderedDynamicTabs;
struct TabDropPreview {
    std::wstring source, target;
    bool before = false;
    std::vector<winrt::Windows::Foundation::Rect> bounds;
} g_tabDrop;
std::wstring g_selectedFilterId;
std::uint64_t g_latestTagManagerRequestId = 0;
std::uint64_t g_latestPreviewRequestId = 0;
std::vector<std::wstring> g_hashes;
std::wstring g_selectedHash;
std::vector<std::wstring> g_queueSelectedHashes;
std::uint64_t g_queueSelectionAddRequest = 0;
bool g_queueSelectionAdding = false;
std::vector<std::wstring> g_queueSubmittedHashes;
std::vector<bool> g_favorites;
std::optional<std::pair<std::wstring, bool>> g_pendingFavoriteBounce;
std::vector<bool> g_pinned;
std::optional<std::pair<std::wstring, bool>> g_pendingPinBounce;
std::optional<std::wstring> g_pendingPinSelection;
std::vector<std::int64_t> g_tagIds;
std::vector<std::wstring> g_tagNames;
vpaste::winui::SearchTerms g_highlightTerms;
std::int64_t g_selectedTagId = 0;
std::wstring g_selectedTagName;
bool g_nextPinned = false;
std::uint64_t g_nextPinnedAt = 0;
std::uint64_t g_nextId = 0;
std::uint64_t g_nextTime = 0;
bool g_hasMore = false;
bool g_historyLoading = false;
bool g_historyFailed = false;
#ifdef _DEBUG
std::chrono::steady_clock::time_point g_queryStarted;
#endif
constexpr std::chrono::milliseconds kLoadingIndicatorDelay{250};
winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer g_searchTimer{nullptr};
winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer g_feedbackTimer{nullptr};
winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer g_loadingTimer{nullptr};
winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer g_historyRemovalTimer{nullptr};
winrt::Microsoft::UI::Dispatching::DispatcherQueueTimer g_indicatorClipTimer{nullptr};

bool IsHistorySearching();
void SetLoadingIndicatorVisible(bool visible);
void HideLoadingIndicator();
winrt::Microsoft::UI::Xaml::Controls::MenuFlyout EnsureCardContextMenu(
    HistoryRowVisual &row, std::wstring const &hash);

using vpaste::winui::Text;

const wchar_t *FilterValue(int index) {
    switch (index) {
    case 1: return L"favorite";
    case 2: return L"File";
    case 3: return L"Link";
    case 4: return L"Image";
    case 5: return L"Color";
    case 6: return L"Text";
    default: return L"all";
    }
}

int FilterIndex() {
    std::uint32_t index = 0;
    return g_panel.filter && g_panel.filter.SelectedItem() &&
        g_panel.filter.Items().IndexOf(g_panel.filter.SelectedItem(), index)
        ? static_cast<int>(index) : 0;
}

void UpdateCategoryShortcutHints(bool visible);

void PrepareTabTemplate(winrt::Microsoft::UI::Xaml::Controls::SelectorBarItem const &tab) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (!tab) return;
    tab.ApplyTemplate();
    if (Media::VisualTreeHelper::GetChildrenCount(tab) == 0) return;
    const auto root = Media::VisualTreeHelper::GetChild(tab, 0).try_as<Grid>();
    if (!root) return;
    // Transparent space is interactive too, including the native template's
    // padding above/below its text and icon.
    root.Background(Media::SolidColorBrush{winrt::Windows::UI::Color{0, 0, 0, 0}});
    root.HorizontalAlignment(HorizontalAlignment::Stretch);
    root.VerticalAlignment(VerticalAlignment::Stretch);
    // The pinned native template uses two Auto rows. Centering its content
    // alone leaves the first row at the top of our shipping-height header.
    const auto rows = root.RowDefinitions();
    if (rows.Size() >= 2) {
        rows.GetAt(0).Height({1, GridUnitType::Star});
        rows.GetAt(1).Height({0, GridUnitType::Pixel});
    }
    const auto columns = root.ColumnDefinitions();
    if (columns.Size() >= 2) {
        columns.GetAt(1).Width({1, GridUnitType::Star});
    }
    if (const auto label = root.FindName(L"PART_TextVisual").try_as<TextBlock>()) {
        label.VerticalAlignment(VerticalAlignment::Center);
        label.TextWrapping(TextWrapping::NoWrap);
        label.TextTrimming(TextTrimming::CharacterEllipsis);
        label.MaxWidth(vpaste::winui::TabMaxWidth - 20);
    }
    if (const auto icon = root.FindName(L"PART_IconVisual").try_as<ContentPresenter>()) {
        icon.HorizontalAlignment(HorizontalAlignment::Center);
        icon.VerticalAlignment(VerticalAlignment::Center);
    }
    // A single shared underline owns selection across both native bars.
    if (const auto selectionVisual = root.FindName(L"PART_SelectionVisual").try_as<UIElement>()) {
        selectionVisual.Visibility(Visibility::Collapsed);
    }
    UpdateCategoryShortcutHints(g_altHints);
}

void PositionCategoryShortcutHint(
    winrt::Microsoft::UI::Xaml::Controls::Grid const &root,
    winrt::Microsoft::UI::Xaml::FrameworkElement const &icon,
    winrt::Microsoft::UI::Xaml::Controls::Border const &hint) {
    using namespace winrt::Microsoft::UI::Xaml::Media;
    if (!root || !icon || !hint || !root.IsLoaded() || !icon.IsLoaded()) return;
    const double iconW = icon.ActualWidth();
    const double iconH = icon.ActualHeight();
    if (iconW <= 0 || iconH <= 0) return;
    const auto iconBounds = icon.TransformToVisual(root).TransformBounds(
        {0, 0, static_cast<float>(iconW), static_cast<float>(iconH)});
    // 使用 RenderTransform（TranslateTransform）而非 Margin 定位，确保对 Grid 的 Measure/Arrange 产生绝对 0 布局影响，
    // 彻底避免按住 Alt 时挤压或上移 PART_TextVisual。
    const auto rootPad = root.Padding();
    const double tx = iconBounds.X - rootPad.Left + (iconBounds.Width - 16.0) / 2.0;
    const double ty = iconBounds.Y - rootPad.Top + (iconBounds.Height - 16.0) / 2.0;
    auto translate = hint.RenderTransform().try_as<TranslateTransform>();
    if (!translate) {
        translate = TranslateTransform();
        hint.RenderTransform(translate);
    }
    if (std::abs(translate.X() - tx) > 0.25) translate.X(tx);
    if (std::abs(translate.Y() - ty) > 0.25) translate.Y(ty);
}

void UpdateCategoryShortcutHints(bool visible) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (!g_panel.filter) return;
    for (std::uint32_t index = 0; index < std::min(2u, g_panel.filter.Items().Size()); ++index) {
        const auto tab = g_panel.filter.Items().GetAt(index);
        if (!tab.IsLoaded() || Media::VisualTreeHelper::GetChildrenCount(tab) == 0) continue;
        const auto root = Media::VisualTreeHelper::GetChild(tab, 0).try_as<Grid>();
        if (!root) continue;
        const auto icon = root.FindName(L"PART_IconVisual").try_as<FrameworkElement>();
        Border hint{nullptr};
        for (auto const &child : root.Children())
            if (Automation::AutomationProperties::GetAutomationId(child) == L"category-shortcut-hint") hint = child.try_as<Border>();
        if (!hint) {
            hint = Border();
            vpaste::winui::ApplyStyle(hint, L"VPaste.CategoryShortcutHint");
            hint.HorizontalAlignment(HorizontalAlignment::Left);
            hint.VerticalAlignment(VerticalAlignment::Top);
            hint.Margin(Thickness{0});
            hint.RenderTransform(Media::TranslateTransform{});
            hint.IsHitTestVisible(false);
            TextBlock label;
            label.Text(index == 0 ? L"A" : L"F");
            vpaste::winui::ApplyStyle(label, L"VPaste.CategoryShortcutHintText");
            hint.Child(label);
            Grid::SetRow(hint, 0);
            Grid::SetColumn(hint, 0);
            Grid::SetRowSpan(hint, 1);
            Grid::SetColumnSpan(hint, std::max<std::int32_t>(1, static_cast<std::int32_t>(root.ColumnDefinitions().Size())));
            Automation::AutomationProperties::SetAutomationId(hint, L"category-shortcut-hint");
            Automation::AutomationProperties::SetAccessibilityView(hint, Automation::Peers::AccessibilityView::Raw);
            root.Children().Append(hint);
            if (icon) {
                auto weakRoot = winrt::make_weak(root);
                auto weakIcon = winrt::make_weak(icon);
                auto weakHint = winrt::make_weak(hint);
                root.LayoutUpdated([weakRoot, weakIcon, weakHint](auto const &, auto const &) {
                    RunSafeXamlCallback("category_shortcut_hint_reposition", [&] {
                        const auto liveHint = weakHint.get();
                        if (!liveHint || liveHint.Visibility() != Visibility::Visible) return;
                        PositionCategoryShortcutHint(weakRoot.get(), weakIcon.get(), liveHint);
                    });
                });
            }
        }
        // M1 原地替换：按住 Alt 时图标淡隐占位、弱徽章通过零布局影响的 TranslateTransform 精确重合于 PART_IconVisual 中心。
        hint.Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
        if (icon) {
            icon.Opacity(visible ? 0.0 : 1.0);
            if (visible) PositionCategoryShortcutHint(root, icon, hint);
        }
    }
}

void UpdateFilterLabels() {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Microsoft::UI::Xaml;
    const bool populate = g_panel.filter.Items().Size() == 0;
    std::uint32_t index = 0;
    for (const auto &label : {
             Text(L"All"), Text(L"Favorites"),
             Text(L"Files"), Text(L"Links"),
             Text(L"Images"), Text(L"Colors"),
             Text(L"Text")}) {
        if (populate) {
            SelectorBarItem tab;
            const auto glyph = index == 0 ? L"\uE71D" : index == 1 ? L"\uE734" :
                vpaste::winui::TypeGlyph(FilterValue(static_cast<int>(index)));
            tab.Icon(vpaste::winui::Glyph(glyph));
            tab.FontSize(vpaste::winui::TabFontSize);
            tab.MinWidth(58);
            tab.MinHeight(kHeaderHeight);
            tab.MaxWidth(vpaste::winui::TabMaxWidth);
            tab.Padding(winrt::Microsoft::UI::Xaml::Thickness{10, 0, 10, 0});
            tab.Background(winrt::Microsoft::UI::Xaml::Media::SolidColorBrush{winrt::Windows::UI::Color{0, 0, 0, 0}});
            tab.HorizontalContentAlignment(HorizontalAlignment::Center);
            tab.VerticalContentAlignment(VerticalAlignment::Center);
            tab.Loaded([](auto const &sender, auto const &) {
                RunSafeXamlCallback("filter_tab_loaded", [&] {
                    if (const auto item = sender.try_as<SelectorBarItem>()) {
                        PrepareTabTemplate(item);
                    }
                });
            });
            g_panel.filter.Items().Append(tab);
        }
        const auto item = g_panel.filter.Items().GetAt(index);
        item.Text(label);
        item.Visibility(index < 2 ? Visibility::Visible : Visibility::Collapsed);
        ++index;
    }
    if (populate) g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
    winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
        g_panel.filter, Text(L"Clipboard categories"));
}

bool RebuildTagFilter();
void RequestHistory(bool preserveSearchSubmit = false, bool removalRefresh = false);
void RefreshFilters();
void SetTagManagerActive(bool active);
void SetQueueViewActive(bool active);
void ApplyActiveLayout();
void ResizeIsland() noexcept;
void UpdateHistoryState();
void UpdateSingleHistorySelection(int index);
void BindHistoryScroll();
void SetVisible(bool visible, bool freshShow, bool animate = true) noexcept;
void StopActiveGif(bool bumpEpoch = false) noexcept;
void SyncActiveGifPlayback() noexcept;
void BeginGifMenuBlock() noexcept;
void EndGifMenuBlock() noexcept;
void NotifyGifKeyboardNavigation() noexcept;
bool AcceptGifPointerHover(std::wstring const &hash, winrt::Windows::Foundation::Point point) noexcept;
void NotifyGifPointerExited(std::wstring const &hash = {}) noexcept;
void SetTutorialInteraction(bool active);
void RemoveTutorial();
std::optional<winrt::Windows::Foundation::Point> g_hoverPosition;
std::wstring g_hoverHash;
void CancelHoverPreview() {
    g_hoverPosition.reset(); g_hoverHash.clear();
    if (g_panel.hoverPreview) g_panel.hoverPreview->Cancel();
}
template<typename T> T FindHistoryChild(winrt::Microsoft::UI::Xaml::DependencyObject const &element);
winrt::hstring SearchText() { return g_searchText; }
vpaste::winui::HistoryQuery CurrentHistoryQuery() {
    return {std::wstring{SearchText()},
        g_selectedFilterId.empty() ? FilterValue(FilterIndex()) : L"custom:" + g_selectedFilterId, g_selectedTagName};
}

bool HistoryRowsMatchSearch() {
    return !g_searchComposing && !g_historyFailed &&
        g_historyView.visibleQueryId > g_historyView.discardThrough &&
        g_historyView.visibleQuery == CurrentHistoryQuery();
}

bool HistoryQueryBlocksActions() {
    return g_historyLoading && g_latestHistoryRequestId == g_latestQueryId &&
        (!g_historyRemovalRefreshId || g_latestQueryId != g_historyRemovalRefreshId);
}

bool HistoryRowsCurrent() {
    // 脏投影态下模型向量与控件树可能已半途失配，禁止直接执行行交互直到全量重建完成。
    return HistoryRowsMatchSearch() && !HistoryQueryBlocksActions() && !g_historyView.projectionDirty;
}

bool HistoryRemovalRefreshPending() {
    return g_historyRemovalRequest || !g_historyRemovalQueue.empty() ||
        (g_historyRemovalTimer && g_historyRemovalTimer.IsRunning());
}

bool HistoryHasFocus() {
    if (!g_panel.root || !g_panel.root.XamlRoot() || !PanelVisible()) return false;
    using namespace winrt::Microsoft::UI::Xaml;
    const auto focused = Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
    for (auto element = focused.try_as<DependencyObject>(); element; element = Media::VisualTreeHelper::GetParent(element))
        if (element == g_panel.history) return true;
    return false;
}

void RetireHistoryQuery() {
    g_historyView.discardThrough = g_latestHistoryRequestId;
    g_historyLoading = false;
    g_searchSubmitRequestId = 0;
    if (!IsHistorySearching()) HideLoadingIndicator();
}

void ScheduleSearch() {
    if (!g_searchTimer) return;
    g_searchTimer.Stop();
    if (g_searchComposing) { UpdateHistoryState(); return; }
    const bool empty = std::wstring_view{g_searchText}.find_first_not_of(L" \t\r\n") == std::wstring_view::npos;
    // Query debounce, matching clipboardSearch.ts; these are not motion timings.
    g_searchTimer.Interval(std::chrono::milliseconds(empty ? 40 : 120));
    g_searchTimer.Start();
    UpdateHistoryState();
}

void SearchCompositionChanged(bool composing, winrt::hstring const &text) {
    g_searchComposing = composing;
    g_searchText = text;
    RetireHistoryQuery();
    g_historyFailed = false;
    CancelHoverPreview();
    ScheduleSearch();
}

void SearchChanged(winrt::hstring const &text) {
    if (g_searchText == text) return;
    g_searchText = text;
    RetireHistoryQuery();
    g_historyFailed = false;
    CancelHoverPreview();
    ScheduleSearch();
}

void SetSearchText(winrt::hstring const &text) {
    g_panel.search.Text(text);
}
void ApplyCardPresenterChrome(winrt::Microsoft::UI::Xaml::DependencyObject const &container,
                              bool contrast);
void UpdateSearchWidth() {
    if (g_panel.searchField && g_panel.root) {
        const double width = g_panel.root.Width();
        const bool narrow = width < 900;
        const bool ultraNarrow = width > 0 && width < 560;
        g_panel.searchField.Width(narrow ? 120 : 276);
        if (g_panel.status) g_panel.status.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
        if (g_panel.tagFilter) g_panel.tagFilter.Width(narrow ? 112 : 144);
        // 窄屏下同步收敛开发者工具胶囊与极端窄窗边距，保护标签栏与右上角主操作按钮不被裁剪挤压。
        if (g_panel.appActions) g_panel.appActions->SetCompact(width > 0 && width < 860);
        if (g_panel.header) {
            const double inset = ultraNarrow ? 16.0 : kHeaderInset;
            const auto currentPadding = g_panel.header.Padding();
            if (currentPadding.Left != inset || currentPadding.Right != inset) {
                g_panel.header.Padding(winrt::Microsoft::UI::Xaml::Thickness{inset, 0, inset, 0});
            }
            const double nextColumnSpacing = ultraNarrow ? 6.0 : 10.0;
            if (g_panel.header.ColumnSpacing() != nextColumnSpacing) {
                g_panel.header.ColumnSpacing(nextColumnSpacing);
            }
        }
        if (g_panel.commands) {
            const double nextCommandSpacing = ultraNarrow ? 6.0 : 8.0;
            if (g_panel.commands.Spacing() != nextCommandSpacing) {
                g_panel.commands.Spacing(nextCommandSpacing);
            }
        }
    }
}

void ShowSearch() {
    using namespace winrt::Microsoft::UI::Xaml;
    vpaste::winui::ResetSearchMotion(g_panel.searchButton);
    UpdateSearchWidth();
    g_panel.search.Visibility(Visibility::Visible);
    g_panel.searchButton.Visibility(Visibility::Collapsed);
    g_panel.search.Focus(FocusState::Programmatic);
    // 左锚点横向平滑展开 + 淡入，零布局重排且保持 TextBox/IME 焦点稳定。
    vpaste::winui::AnimateSearchExpand(g_panel.searchField);
}

winrt::Windows::UI::Color Rgb(std::uint8_t red, std::uint8_t green, std::uint8_t blue) {
    winrt::Windows::UI::Color color{};
    color.A = 255;
    color.R = red;
    color.G = green;
    color.B = blue;
    return color;
}

winrt::Microsoft::UI::Xaml::Media::Brush Brush(std::uint8_t red, std::uint8_t green,
                                               std::uint8_t blue) {
    return winrt::Microsoft::UI::Xaml::Media::SolidColorBrush{Rgb(red, green, blue)};
}

winrt::Microsoft::UI::Xaml::Media::Brush TypeBrush(const winrt::hstring &type) {
    if (type == L"Image") return Brush(255, 152, 0);
    if (type == L"File") return Brush(0, 188, 212);
    if (type == L"Link") return Brush(47, 111, 237);
    if (type == L"Color") return Brush(33, 150, 243);
    return Brush(76, 175, 80);
}

bool HistoryWindowForeground() noexcept {
#ifdef _DEBUG
    if (ActiveHistoryForTest::active) return true;
#endif
    return GetForegroundWindow() == g_panel.window;
}

bool IsDarkTheme() {
    return g_themeMode == 2 ||
           (g_themeMode == 0 && g_panel.root &&
            g_panel.root.ActualTheme() == winrt::Microsoft::UI::Xaml::ElementTheme::Dark);
}

void ScheduleHistoryFocus(WPARAM wparam) {
    if (g_panel.window) PostMessageW(g_panel.window, kFocusHistory, wparam, 0);
}

winrt::Microsoft::UI::Xaml::ElementTheme EffectivePanelTheme(
    winrt::Microsoft::UI::Xaml::ElementTheme requested) noexcept {
    try {
        const auto actual = g_panel.root
            ? g_panel.root.ActualTheme()
            : winrt::Microsoft::UI::Xaml::ElementTheme::Default;
        return vpaste::winui::ResolveDarkTheme(requested, actual)
            ? winrt::Microsoft::UI::Xaml::ElementTheme::Dark
            : winrt::Microsoft::UI::Xaml::ElementTheme::Light;
    } catch (winrt::hresult_error const &error) {
        LogWinUiError("effective_panel_theme", error.code(), winrt::to_string(error.message()));
    } catch (...) {
        LogWinUiError("effective_panel_theme", winrt::to_hresult());
    }
    return requested == winrt::Microsoft::UI::Xaml::ElementTheme::Dark
        ? winrt::Microsoft::UI::Xaml::ElementTheme::Dark
        : winrt::Microsoft::UI::Xaml::ElementTheme::Light;
}

winrt::Microsoft::UI::Xaml::Media::Brush CardHeaderBrush(HistoryRowVisual const &row) {
    using namespace winrt::Microsoft::UI::Xaml::Media;
    if (row.accent) return SolidColorBrush{*row.accent};
    // ClipboardCard.tsx uses this neutral fallback when source artwork has no
    // dominant color. A generic clipboard icon must not inherit the green Text identity.
    if (row.sourceIcon.Source()) {
        LinearGradientBrush brush; brush.StartPoint({0, 0}); brush.EndPoint({1, 1});
        GradientStop start; start.Offset(0); start.Color(Rgb(116, 124, 135));
        GradientStop end; end.Offset(1); end.Color(Rgb(86, 94, 104));
        brush.GradientStops().Append(start); brush.GradientStops().Append(end);
        return brush;
    }
    return TypeBrush(row.visualType.empty() ? row.itemType : row.visualType);
}

void ApplyWindowBorderPolicy(bool contrast = vpaste::winui::HighContrastEnabled()) {
    const bool systemBorder = g_panel.tagManagerViewActive || contrast;
    if (g_panel.window) {
        // 停靠常规态关闭 Win11 DWM 四边默认灰线并保留系统投影，
        // 标签管理标准窗口态与高对比度态恢复系统默认窗框；Win10 自动忽略该属性。
        const COLORREF border = systemBorder ? DWMWA_COLOR_DEFAULT : DWMWA_COLOR_NONE;
        (void)DwmSetWindowAttribute(g_panel.window, DWMWA_BORDER_COLOR, &border, sizeof(border));
    }
    if (g_panel.topBorder) {
        g_panel.topBorder.Visibility(systemBorder
            ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
            : winrt::Microsoft::UI::Xaml::Visibility::Visible);
    }
}

void ApplyWindowTheme(bool contrast = vpaste::winui::HighContrastEnabled()) {
    if (!g_panel.windowCanvas) return;
    const bool dark = IsDarkTheme();
    g_panel.windowCanvas.Color(contrast
        ? winrt::Windows::UI::ViewManagement::UISettings().GetColorValue(winrt::Windows::UI::ViewManagement::UIColorType::Background)
        : g_panel.acrylicBackdrop
        ? winrt::Windows::UI::Color{0, 0, 0, 0}
        : dark ? Rgb(23, 27, 34) : Rgb(246, 247, 249));
    if (g_panel.window) {
        const BOOL darkCaption = dark;
        // Unsupported older Windows builds simply keep their native caption.
        (void)DwmSetWindowAttribute(g_panel.window, DWMWA_USE_IMMERSIVE_DARK_MODE,
                                    &darkCaption, sizeof(darkCaption));
    }
    ApplyWindowBorderPolicy(contrast);
}

bool ConfigureAcrylicBackdrop(bool enabled) {
    const bool material = vpaste::winui::ConfigureIslandAcrylic(
        g_panel.xamlSource, g_panel.window, enabled, g_panel.acrylicBackdrop);
    ApplyWindowTheme();
    return material;
}

vpaste::winui::PanelMaterialProfile ActivePanelMaterialProfile(bool dark) noexcept {
#ifdef _DEBUG
    if (g_panel.acrylicTuner && g_panel.acrylicTuner->HasOverrideFor(dark)) {
        return g_panel.acrylicTuner->ProfileFor(dark);
    }
#endif
    const int pct = g_previewTransparencyPct.value_or(g_configuredTransparencyPct);
    return vpaste::winui::MaterialProfileForTransparency(pct, dark);
}

void ApplyPanelCardSurface(
    winrt::Microsoft::UI::Xaml::Controls::Border const &surface,
    bool dark,
    bool contrast) {
    if (!surface || contrast) return;
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Media;
    if (!surface.Style()) {
        vpaste::winui::ApplyStyle(surface, L"VPaste.Surface");
    }
    const auto profile = ActivePanelMaterialProfile(dark);
    if (profile.cardOpacityPct < 100) {
        const std::uint8_t alpha = vpaste::winui::MaterialPercentToAlpha(profile.cardOpacityPct);
        const winrt::Windows::UI::Color fill = dark
            ? winrt::Windows::UI::Color{alpha, 34, 37, 43}
            : winrt::Windows::UI::Color{alpha, 255, 255, 255};
        surface.Background(SolidColorBrush{fill});
    } else {
        // 切回 100% 实心时清除本地 Background，恢复 VPaste.Surface 原生底色
        surface.ClearValue(Controls::Border::BackgroundProperty());
    }
    if (profile.cardBorderStyle == vpaste::winui::CardBorderStyle::SoftGlass) {
        const winrt::Windows::UI::Color stroke = dark
            ? winrt::Windows::UI::Color{46, 255, 255, 255}
            : winrt::Windows::UI::Color{180, 255, 255, 255};
        surface.BorderBrush(SolidColorBrush{stroke});
    } else {
        // SystemDefault：清除本地 BorderBrush 覆盖，干净恢复 VPaste.Surface 的原生 ControlStrokeColorDefaultBrush
        surface.ClearValue(Controls::Border::BorderBrushProperty());
    }
}

void ApplyPanelMaterial(
    bool dark,
    vpaste::winui::PanelMaterialProfile const &profile,
    bool contrast,
    bool updateCards) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Media;

    if (contrast) {
        if (g_panel.acrylicBackdrop) {
            (void)g_panel.acrylicBackdrop->ResetToSystemDefault();
        }
        if (g_panel.header) {
            g_panel.header.ClearValue(Controls::Panel::BackgroundProperty());
            vpaste::winui::ApplyStyle(g_panel.header, L"VPaste.ClipboardHeader");
        }
        if (g_panel.headerDivider) g_panel.headerDivider.Visibility(Visibility::Collapsed);
        if (g_panel.headerHighlight) g_panel.headerHighlight.Visibility(Visibility::Collapsed);
        if (g_panel.canvasOverlay) {
            g_panel.canvasOverlay.Visibility(Visibility::Collapsed);
            g_panel.canvasOverlay.Background(nullptr);
        }
        if (updateCards) {
            for (auto &row : g_panel.rows) {
                if (!row.surface) continue;
                row.surface.ClearValue(Controls::Border::BackgroundProperty());
                row.surface.ClearValue(Controls::Border::BorderBrushProperty());
                vpaste::winui::ApplyStyle(row.surface, L"VPaste.Surface");
            }
        }
        return;
    }

    // 1. 底层亚克力（DesktopAcrylicController 真实属性，切回 Default 时会 ResetProperties 防属性残留）
    if (g_panel.acrylicBackdrop) {
        (void)g_panel.acrylicBackdrop->ApplyRecipe(vpaste::winui::ToAcrylicRecipe(profile, dark));
    }

    // 2. 标题栏 / 顶栏（g_panel.header）竖向玻璃渐变 + 1 DIP 底部分隔发丝线 + 1 DIP 顶部玻璃高光边
    if (g_panel.header) {
        if (!profile.headerGradientEnabled) {
            g_panel.header.Background(SolidColorBrush{winrt::Windows::UI::Color{0, 0, 0, 0}});
        } else {
            LinearGradientBrush grad;
            grad.StartPoint({0.0f, 0.0f});
            grad.EndPoint({0.0f, 1.0f});
            const std::uint8_t topA = vpaste::winui::MaterialPercentToAlpha(profile.headerTopOpacityPct);
            const std::uint8_t botA = vpaste::winui::MaterialPercentToAlpha(profile.headerBottomOpacityPct);
            GradientStop s0;
            s0.Offset(0.0);
            s0.Color(dark ? winrt::Windows::UI::Color{topA, 20, 25, 34}
                          : winrt::Windows::UI::Color{topA, 252, 252, 250});
            GradientStop s1;
            s1.Offset(1.0);
            s1.Color(dark ? winrt::Windows::UI::Color{botA, 20, 25, 34}
                          : winrt::Windows::UI::Color{botA, 252, 252, 250});
            grad.GradientStops().Append(s0);
            grad.GradientStops().Append(s1);
            g_panel.header.Background(grad);
        }
    }
    if (g_panel.headerDivider) {
        g_panel.headerDivider.Visibility(profile.headerBottomDivider ? Visibility::Visible : Visibility::Collapsed);
        if (profile.headerBottomDivider) {
            g_panel.headerDivider.Background(SolidColorBrush{
                dark ? winrt::Windows::UI::Color{32, 255, 255, 255}
                     : winrt::Windows::UI::Color{28, 28, 35, 33}});
        }
    }
    if (g_panel.headerHighlight) {
        g_panel.headerHighlight.Visibility(profile.headerTopHighlight ? Visibility::Visible : Visibility::Collapsed);
        if (profile.headerTopHighlight) {
            g_panel.headerHighlight.Background(SolidColorBrush{
                dark ? winrt::Windows::UI::Color{46, 255, 255, 255}
                     : winrt::Windows::UI::Color{168, 255, 255, 255}});
        }
    }

    // 3. 卡片背面区域（主画布叠层；默认关闭以全透明裸露底层亚克力）
    if (g_panel.canvasOverlay) {
        if (!profile.canvasOverlayEnabled) {
            g_panel.canvasOverlay.Visibility(Visibility::Collapsed);
            g_panel.canvasOverlay.Background(nullptr);
        } else {
            LinearGradientBrush grad;
            grad.StartPoint({0.0f, 0.0f});
            grad.EndPoint({0.0f, 1.0f});
            const std::uint8_t topA = vpaste::winui::MaterialPercentToAlpha(profile.canvasTopOpacityPct);
            const std::uint8_t botA = vpaste::winui::MaterialPercentToAlpha(profile.canvasBottomOpacityPct);
            GradientStop s0;
            s0.Offset(0.0);
            s0.Color(dark ? winrt::Windows::UI::Color{topA, 12, 16, 22}
                          : winrt::Windows::UI::Color{topA, 248, 249, 246});
            GradientStop s1;
            s1.Offset(1.0);
            s1.Color(dark ? winrt::Windows::UI::Color{botA, 12, 16, 22}
                          : winrt::Windows::UI::Color{botA, 248, 249, 246});
            grad.GradientStops().Append(s0);
            grad.GradientStops().Append(s1);
            g_panel.canvasOverlay.Background(grad);
            g_panel.canvasOverlay.Visibility(Visibility::Visible);
        }
    }

    // 4. 卡片本体（row.surface）
    if (updateCards) {
        for (auto &row : g_panel.rows) {
            if (!row.surface) continue;
            row.surface.ClearValue(Controls::Border::BackgroundProperty());
            row.surface.ClearValue(Controls::Border::BorderBrushProperty());
            vpaste::winui::ApplyStyle(row.surface, L"VPaste.Surface");
            ApplyPanelCardSurface(row.surface, dark, contrast);
        }
    }
}

void RefreshPanelMaterialVisuals() {
    if (!g_panel.root) return;
    const bool dark = IsDarkTheme();
    const bool contrast = vpaste::winui::HighContrastEnabled();
    ApplyPanelMaterial(dark, ActivePanelMaterialProfile(dark), contrast, true);
#ifdef _DEBUG
    if (g_panel.acrylicTuner && !g_panel.acrylicTuner->HasOverrideFor(dark)) {
        g_panel.acrylicTuner->SyncUnoverriddenThemeProfile(
            dark,
            vpaste::winui::MaterialProfileForTransparency(
                g_previewTransparencyPct.value_or(g_configuredTransparencyPct), dark));
    }
#endif
}

#ifdef _DEBUG
bool AcrylicTunerLockActive() noexcept {
    return g_panel.acrylicTuner && g_panel.acrylicTuner->IsVisible() && g_panel.acrylicTuner->LockEnabled();
}

void ToggleMaterialTunerWindow();
#endif

void SetFormatBadge(winrt::Microsoft::UI::Xaml::Controls::Border const &frame, bool visible) {
    using winrt::Microsoft::UI::Xaml::Visibility;
    // The chip surface owns visibility, including its label and padding.
    frame.Visibility(visible ? Visibility::Visible : Visibility::Collapsed);
}

void ApplyCardHeaderText(winrt::Microsoft::UI::Xaml::Controls::TextBlock const &title,
                         winrt::Microsoft::UI::Xaml::Controls::TextBlock const &time, bool contrast) {
    using winrt::Microsoft::UI::Xaml::Controls::TextBlock;
    vpaste::winui::ApplyStyle(title, contrast ? L"VPaste.ContrastCardTitle" : L"VPaste.CardTitle");
    vpaste::winui::ApplyStyle(time, contrast ? L"VPaste.ContrastCardTime" : L"VPaste.CardTime");
    // ListViewItemPresenter 选中态可能向子内容传播前景色，非高对比度下显式固定白色本地前景色。
    if (contrast) {
        title.ClearValue(TextBlock::ForegroundProperty());
        time.ClearValue(TextBlock::ForegroundProperty());
    } else {
        const auto ink = Brush(255, 255, 255);
        title.Foreground(ink);
        time.Foreground(ink);
    }
}

void ApplyFormatBadgeColors(HistoryRowVisual const &row, bool contrast) {
    using namespace winrt::Microsoft::UI::Xaml;
    for (auto const &[badge, frame] : {std::pair{row.richBadge, row.richBadgeFrame}, std::pair{row.gifBadge, row.gifBadgeFrame}}) {
        if (contrast) {
            frame.ClearValue(Controls::Border::BackgroundProperty());
            vpaste::winui::ApplyStyle(frame, L"VPaste.Surface");
            badge.ClearValue(Controls::TextBlock::ForegroundProperty());
            vpaste::winui::ApplyStyle(badge, L"VPaste.Caption");
        } else {
            frame.Background(Media::SolidColorBrush{winrt::Windows::UI::Color{230, 255, 255, 255}});
            badge.Foreground(row.accent ? Media::SolidColorBrush{*row.accent} : Brush(99, 112, 131));
        }
        badge.FontSize(10);
    }
}

void UpdateCardPreviewMotion(bool visible = true) {
    const bool shown = visible && PanelVisible() && !g_queueViewActive && !g_panel.onboarding;
    const bool animations = shown && vpaste::winui::NativeAnimationsEnabled();
    for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
        auto &row = g_panel.rows[index];
        const bool active = row.pointerOver || (index < g_hashes.size() && g_hashes[index] == g_selectedHash);
        if (row.autoPreview) row.autoPreview->SetActive(active,
            shown && row.richFrame.Visibility() != winrt::Microsoft::UI::Xaml::Visibility::Visible, animations);
        if (row.richAutoPreview) row.richAutoPreview->SetActive(active, shown, animations);
        if (row.recordTags) row.recordTags->SetVisible(shown, animations);
    }
}

void SetCardRichContent(HistoryRowVisual &row, winrt::Microsoft::UI::Xaml::Controls::ScrollViewer rendered) {
    const auto content = rendered.Content().as<winrt::Microsoft::UI::Xaml::FrameworkElement>();
    const auto background = rendered.Background();
    rendered.Content(nullptr);
    row.richAutoPreview = vpaste::winui::AutoScrollCardPreview::Create(content);
    row.richAutoPreview->viewport.Background(background);
    row.richFrame.Child(row.richAutoPreview->viewport);
}

void UpdateCardOutline(std::size_t index) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (!g_panel.history || g_historyView.projectionDirty || index >= g_panel.rows.size() ||
        index >= g_hashes.size() || index >= g_panel.history.Items().Size()) return;
    const auto container = g_panel.history.ContainerFromIndex(static_cast<std::uint32_t>(index)).try_as<ListViewItem>();
    const bool systemFocus = container ? container.UseSystemFocusVisuals() : vpaste::winui::HighContrastEnabled();
    const bool selected = g_queueSelectionMode
        ? std::find(g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(), g_hashes[index]) != g_queueSelectedHashes.end()
        : g_selectedHash == g_hashes[index];
    const bool keyboardFocused = container && container.FocusState() == FocusState::Keyboard;
    g_panel.rows[index].outline.Visibility(!systemFocus && (selected || keyboardFocused) ? Visibility::Visible : Visibility::Collapsed);
}

#ifdef _DEBUG
std::uint64_t g_filePresentationBuilds = 0;
#endif
void UpdateFilePresentation(HistoryRowVisual &row, bool refresh = false) {
    if (!row.fileData) return;
    const bool dark = IsDarkTheme();
    if (refresh || !row.filePresentation.Child() || row.filePresentationDark != dark) {
#ifdef _DEBUG
        ++g_filePresentationBuilds;
#endif
        row.filePresentation.Child(vpaste::winui::FileTypePresentation(row.fileData, dark));
        row.filePresentationDark = dark;
    }
    vpaste::winui::ApplyFileStage(row.mediaFrame, dark, !row.fileData.GetNamedBoolean(L"exists"),
        row.fileData.GetNamedBoolean(L"imageFile", false));
}

// 根据标签栏横向滚动位置实时更新左右边缘渐隐遮罩；高对比度模式自动隐藏且绝不拦截点击。
void UpdateFilterEdgeFades(bool contrast = vpaste::winui::HighContrastEnabled()) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Media;
    if (!g_panel.filterScroll || !g_panel.filterFadeLeft || !g_panel.filterFadeRight) return;
    if (contrast) {
        g_panel.filterFadeLeft.Visibility(Visibility::Collapsed);
        g_panel.filterFadeRight.Visibility(Visibility::Collapsed);
        return;
    }
    const bool dark = IsDarkTheme();
    const auto makeFadeBrush = [dark](bool left) {
        LinearGradientBrush brush;
        brush.StartPoint(left ? winrt::Windows::Foundation::Point{0.0f, 0.5f}
                              : winrt::Windows::Foundation::Point{1.0f, 0.5f});
        brush.EndPoint(left ? winrt::Windows::Foundation::Point{1.0f, 0.5f}
                            : winrt::Windows::Foundation::Point{0.0f, 0.5f});
        const auto edgeColor = dark ? winrt::Windows::UI::Color{196, 26, 30, 36}
                                    : winrt::Windows::UI::Color{196, 246, 247, 249};
        const auto clearColor = dark ? winrt::Windows::UI::Color{0, 26, 30, 36}
                                     : winrt::Windows::UI::Color{0, 246, 247, 249};
        GradientStop start; start.Offset(0.0); start.Color(edgeColor);
        GradientStop mid; mid.Offset(0.45); mid.Color(winrt::Windows::UI::Color{92, edgeColor.R, edgeColor.G, edgeColor.B});
        GradientStop end; end.Offset(1.0); end.Color(clearColor);
        brush.GradientStops().Append(start);
        brush.GradientStops().Append(mid);
        brush.GradientStops().Append(end);
        return brush;
    };
    g_panel.filterFadeLeft.Background(makeFadeBrush(true));
    g_panel.filterFadeRight.Background(makeFadeBrush(false));

    const double scrollable = g_panel.filterScroll.ScrollableWidth();
    const double offset = g_panel.filterScroll.HorizontalOffset();
    const double remaining = std::max(0.0, scrollable - offset);
    const bool showLeft = scrollable > 1.0 && offset > 1.0;
    const bool showRight = scrollable > 1.0 && remaining > 1.0;
    g_panel.filterFadeLeft.Visibility(showLeft ? Visibility::Visible : Visibility::Collapsed);
    g_panel.filterFadeRight.Visibility(showRight ? Visibility::Visible : Visibility::Collapsed);
    if (showLeft) g_panel.filterFadeLeft.Opacity(std::clamp(offset / 24.0, 0.0, 1.0));
    if (showRight) g_panel.filterFadeRight.Opacity(std::clamp(remaining / 24.0, 0.0, 1.0));
}

// 统一更新卡片收藏星标图标与色彩：收藏态呈清晰金色实心星，悬停未收藏呈柔和空心星，高对比度回退系统色。
void StyleFavoriteGlyph(HistoryRowVisual const &row, bool contrast) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (!row.favoriteButton) return;
    const auto favoriteGlyph = row.favoriteButton.Content().try_as<FontIcon>();
    if (!favoriteGlyph) return;
    favoriteGlyph.Glyph(row.favorite ? L"\uE735" : L"\uE734");
    if (contrast) {
        favoriteGlyph.ClearValue(IconElement::ForegroundProperty());
        vpaste::winui::ApplyStyle(favoriteGlyph, L"VPaste.Glyph");
    } else if (row.favorite) {
        favoriteGlyph.Foreground(Application::Current().Resources()
            .Lookup(winrt::box_value(L"VPaste.FavoriteStarFillBrush")).as<Media::Brush>());
    } else {
        favoriteGlyph.Foreground(Media::SolidColorBrush{winrt::Windows::UI::Color{217, 255, 255, 255}});
    }
    favoriteGlyph.FontSize(13);
}

void UpdateFavoriteButtonVisibility(HistoryRowVisual const &row) {
    using winrt::Microsoft::UI::Xaml::Visibility;
    if (!row.favoriteButton) return;
    row.favoriteButton.Visibility((row.favorite || row.pointerOver) ? Visibility::Visible : Visibility::Collapsed);
}

// 统一更新卡片图钉图标与底盘胶囊：已置顶使用主题强调色配半透明圆底，悬停未置顶呈柔和图钉轮廓，高对比度回退系统色。
void StylePinGlyph(HistoryRowVisual const &row, bool contrast) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (!row.pinButton) return;
    const auto pinGlyph = row.pinButton.Content().try_as<FontIcon>();
    if (!pinGlyph) return;
    pinGlyph.Glyph(row.pinned ? L"\uE842" : L"\uE718");
    row.pinButton.CornerRadius(vpaste::winui::UniformRadius(12));
    if (contrast) {
        row.pinButton.ClearValue(Control::BackgroundProperty());
        pinGlyph.ClearValue(IconElement::ForegroundProperty());
        vpaste::winui::ApplyStyle(pinGlyph, L"VPaste.Glyph");
    } else if (row.pinned) {
        const auto resources = Application::Current().Resources();
        row.pinButton.Background(resources.Lookup(winrt::box_value(L"VPaste.PinBadgeBackgroundBrush")).as<Media::Brush>());
        pinGlyph.Foreground(resources.Lookup(winrt::box_value(L"VPaste.PinBadgeForegroundBrush")).as<Media::Brush>());
    } else {
        row.pinButton.ClearValue(Control::BackgroundProperty());
        pinGlyph.Foreground(Media::SolidColorBrush{winrt::Windows::UI::Color{217, 255, 255, 255}});
    }
    pinGlyph.FontSize(12);
}

void UpdatePinButtonVisibility(HistoryRowVisual const &row) {
    using winrt::Microsoft::UI::Xaml::Visibility;
    if (!row.pinButton) return;
    row.pinButton.Visibility((row.pinned || row.pointerOver) ? Visibility::Visible : Visibility::Collapsed);
}

// 深/浅色卡片悬停 1px 高亮边框平滑过渡：仅作用于无 ThemeShadow 的独立覆盖边框，严禁触碰 surface 的 GetElementVisual。
void UpdateCardHoverVisual(HistoryRowVisual const &row, bool contrast, bool animate) {
    using winrt::Microsoft::UI::Xaml::Visibility;
    if (!row.hoverBorder) return;
    if (contrast) {
        row.hoverBorder.Visibility(Visibility::Collapsed);
        row.hoverBorder.Opacity(0.0);
        return;
    }
    row.hoverBorder.Visibility(Visibility::Visible);
    vpaste::winui::AnimateOpacityTo(row.hoverBorder, row.pointerOver ? 1.0f : 0.0f, 0.14,
        vpaste::winui::HoverBorderOpacityResource, animate && vpaste::winui::NativeAnimationsEnabled());
}

void ApplyRowTheme(bool contrast = vpaste::winui::HighContrastEnabled()) {
    ApplyWindowTheme(contrast);
    SyncTabIndicator();
    UpdateFilterEdgeFades(contrast);
    vpaste::winui::ApplyElevation(g_panel.header, vpaste::winui::HeaderElevation, contrast, g_panel.shadowReceiver);
    vpaste::winui::ApplyElevation(g_panel.selectionBar, vpaste::winui::HoveredCardElevation, contrast, g_panel.shadowReceiver);
    if (g_panel.deletionDialog) g_panel.deletionDialog.RequestedTheme(EffectivePanelTheme(g_panel.root.RequestedTheme()));
    if (g_panel.history) g_panel.history.Background(nullptr);
    if (g_panel.status) vpaste::winui::ApplyStyle(g_panel.status, L"VPaste.Secondary");
    const auto rowLimit = std::min(g_panel.rows.size(), g_hashes.size());
    for (std::size_t index = 0; index < rowLimit; ++index) {
        auto &row = g_panel.rows[index];
        if (g_panel.history) {
            if (const auto container = g_panel.history.ContainerFromIndex(static_cast<std::uint32_t>(index)).try_as<winrt::Microsoft::UI::Xaml::Controls::ListViewItem>()) {
                ApplyCardPresenterChrome(container, contrast);
            }
        }
        row.surface.CanDrag(!g_queueSelectionMode);
        row.surface.ClearValue(winrt::Microsoft::UI::Xaml::Controls::Border::BackgroundProperty());
        row.surface.ClearValue(winrt::Microsoft::UI::Xaml::Controls::Border::BorderBrushProperty());
        vpaste::winui::ApplyStyle(row.surface, L"VPaste.Surface");
        ApplyPanelCardSurface(row.surface, IsDarkTheme(), contrast);
        UpdateCardOutline(index);
        UpdateCardHoverVisual(row, contrast, false);
        vpaste::winui::ApplyElevation(row.surface, row.pointerOver
            ? vpaste::winui::HoveredCardElevation : vpaste::winui::CardElevation, contrast, g_panel.shadowReceiver);
        if (contrast) {
            row.header.ClearValue(winrt::Microsoft::UI::Xaml::Controls::Border::BackgroundProperty());
            vpaste::winui::ApplyStyle(row.header, L"VPaste.ContrastCardHeader");
        } else row.header.Background(CardHeaderBrush(row));
        ApplyCardHeaderText(row.type, row.time, contrast);
        vpaste::winui::ApplyStyle(row.preview, L"VPaste.Body");
        row.preview.FontSize(13);
        if (row.imageMatte && row.itemType == L"Image") row.imageMatte.Background(contrast
            ? nullptr : vpaste::winui::TransparencyBrush(EffectivePanelTheme(g_panel.root.RequestedTheme()) == winrt::Microsoft::UI::Xaml::ElementTheme::Dark));
        row.preview.ClearValue(winrt::Microsoft::UI::Xaml::Controls::TextBlock::ForegroundProperty());
        if (!contrast && row.itemType == L"Color") row.preview.Foreground(Brush(40, 40, 40));
        StylePinGlyph(row, contrast);
        UpdatePinButtonVisibility(row);
        StyleFavoriteGlyph(row, contrast);
        UpdateFavoriteButtonVisibility(row);
        ApplyFormatBadgeColors(row, contrast);
        vpaste::winui::ApplyStyle(row.tags, L"VPaste.CardTag");
        vpaste::winui::ApplyStyle(row.dimensions, L"VPaste.Caption");
        vpaste::winui::ApplyStyle(row.subtitle, L"VPaste.Secondary");
        if (row.itemType == L"Link") row.subtitle.FontSize(11);
        row.preview.FontWeight(row.itemType == L"Link"
            ? winrt::Microsoft::UI::Text::FontWeights::SemiBold()
            : winrt::Microsoft::UI::Text::FontWeights::Normal());
        if (row.itemType == L"File") {
            row.preview.FontSize(11); row.preview.FontWeight(winrt::Microsoft::UI::Text::FontWeights::Medium());
            row.subtitle.FontSize(11);
            UpdateFilePresentation(row);
        }
        if (row.detailStatus) vpaste::winui::ApplyStyle(row.detailStatus, L"VPaste.Secondary");
        row.actions.Visibility(g_queueSelectionMode
            ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
            : winrt::Microsoft::UI::Xaml::Visibility::Visible);
    }
    {
        const bool dark = IsDarkTheme();
        ApplyPanelMaterial(dark, ActivePanelMaterialProfile(dark), contrast, false);
    }
}

winrt::Microsoft::UI::Xaml::Controls::TextBlock MakeText(const winrt::hstring &text,
                                                          double size) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    TextBlock block;
    block.Text(text);
    block.FontSize(size);
    block.TextWrapping(TextWrapping::Wrap);
    return block;
}

winrt::hstring FormatCardTime(std::uint64_t milliseconds, std::uint64_t now) {
    if (milliseconds == 0) return L"";
    // Keep all thresholds and compact English labels in sync with
    // src/lang/index.ts::formatRelativeTime; old items never become dates.
    const auto seconds = (now > milliseconds ? now - milliseconds : 0) / 1000;
    if (seconds < 10) return Text(L"Just now");
    const auto minutes = seconds / 60, hours = minutes / 60, days = hours / 24, months = days / 30;
    const auto amount = seconds < 60 ? seconds : minutes < 60 ? minutes : hours < 24 ? hours
        : days < 30 ? days : months < 12 ? months : days / 365;
    // Matches src/lang/index.ts::translateWithPack singular month/year labels.
    if (amount == 1 && days >= 30) return months < 12 ? Text(L"1mo ago") : Text(L"1y ago");
    const auto format = seconds < 60 ? L"{count}s ago" : minutes < 60 ? L"{count}m ago"
        : hours < 24 ? L"{count}h ago" : days < 30 ? L"{count}d ago"
        : months < 12 ? L"{count}mo ago" : L"{count}y ago";
    return winrt::hstring{vpaste::winui::FormatLabel(format, L"{count}", std::to_wstring(amount))};
}

std::optional<winrt::Windows::UI::Color> ParseColor(const winrt::hstring &text) {
    std::wstring_view value{text};
    if (value.empty() || value.front() != L'#' ||
        (value.size() != 4 && value.size() != 7 && value.size() != 9)) return std::nullopt;
    std::uint32_t hex = 0;
    for (const auto ch : value.substr(1)) {
        const auto digit = ch >= L'0' && ch <= L'9' ? ch - L'0'
            : ch >= L'a' && ch <= L'f' ? ch - L'a' + 10
            : ch >= L'A' && ch <= L'F' ? ch - L'A' + 10 : -1;
        if (digit < 0) return std::nullopt;
        hex = (hex << 4) | static_cast<std::uint32_t>(digit);
    }
    if (value.size() == 4) return Rgb(static_cast<std::uint8_t>(((hex >> 8) & 15) * 17),
        static_cast<std::uint8_t>(((hex >> 4) & 15) * 17), static_cast<std::uint8_t>((hex & 15) * 17));
    const auto alpha = value.size() == 9 ? static_cast<std::uint8_t>(hex & 255) : std::uint8_t{255};
    if (value.size() == 9) hex >>= 8;
    return winrt::Windows::UI::Color{alpha, static_cast<std::uint8_t>(hex >> 16),
        static_cast<std::uint8_t>(hex >> 8), static_cast<std::uint8_t>(hex)};
}

void UpdateCardContent(HistoryRowVisual &row, const winrt::hstring &text) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    const bool showLinkMedia = row.itemType == L"Link" && g_behavior.linkAutoPreview;
    const bool compactLink = row.itemType == L"Link" && !g_behavior.linkAutoPreview;
    const bool media = row.itemType == L"Image" || row.itemType == L"File" ||
        showLinkMedia || row.itemType == L"Color";
    row.mediaFrame.Visibility(media ? Visibility::Visible : Visibility::Collapsed);
    row.body.RowDefinitions().GetAt(0).Height(GridLength{1, media ? GridUnitType::Star : GridUnitType::Auto});
    row.body.RowDefinitions().GetAt(1).Height(GridLength{1, (media || compactLink) ? GridUnitType::Auto : GridUnitType::Star});
    row.body.RowDefinitions().GetAt(2).Height(GridLength{1, compactLink ? GridUnitType::Star : GridUnitType::Auto});
    row.preview.MaxLines(media ? (row.itemType == L"File" ? 3 : 2) : 0);
    if (row.itemType == L"Image") row.preview.Visibility(Visibility::Collapsed);
    if (row.itemType == L"Image" || row.itemType == L"Link") {
        const bool link = row.itemType == L"Link";
        row.body.RowSpacing(0);
        row.preview.Margin(Thickness{0, showLinkMedia ? 8.0 : (compactLink ? 2.0 : 0.0), 0, 0});
        row.subtitle.Margin(Thickness{0, compactLink ? 4.0 : 0.0, 0, 0});
        row.mediaFrame.CornerRadius(vpaste::winui::UniformRadius(8));
        row.mediaFrame.Child().as<Grid>().Padding(Thickness{0});
        if (!link) row.mediaFrame.Background(nullptr);
        row.preview.MaxLines(compactLink ? 2 : 1);
        row.preview.TextWrapping(compactLink ? TextWrapping::Wrap : TextWrapping::NoWrap);
        row.preview.FontWeight(winrt::Microsoft::UI::Text::FontWeights::SemiBold());
        row.preview.LineHeight(18);
        row.subtitle.FontSize(11);
        row.subtitle.MaxLines(compactLink ? 6 : 1);
        row.subtitle.LineHeight(16);
        row.subtitle.TextWrapping(compactLink ? TextWrapping::Wrap : TextWrapping::NoWrap);
        row.contentIcon.FontSize(42);
    }
    if (row.itemType == L"File") {
        row.body.RowSpacing(0); row.mediaFrame.Margin(Thickness{0, 0, 0, 6});
        row.mediaFrame.CornerRadius(vpaste::winui::UniformRadius(8));
        row.mediaFrame.Child().as<Grid>().Padding(Thickness{0});
        row.preview.MaxLines(1); row.preview.FontSize(11); row.preview.LineHeight(14);
        row.preview.TextWrapping(TextWrapping::NoWrap); row.preview.TextAlignment(TextAlignment::Center);
        row.preview.FontWeight(winrt::Microsoft::UI::Text::FontWeights::Medium());
        row.subtitle.FontSize(11); row.subtitle.LineHeight(14); row.subtitle.MaxLines(1);
        row.subtitle.TextWrapping(TextWrapping::NoWrap); row.subtitle.TextAlignment(TextAlignment::Center);
        row.contentIcon.Visibility(Visibility::Collapsed);
    }
    if (!text.empty()) row.preview.Text(text);
    if (row.itemType == L"Color") {
        const auto color = ParseColor(text);
        row.colorSwatch.Visibility(color ? Visibility::Visible : Visibility::Collapsed);
        row.contentIcon.Visibility(color ? Visibility::Collapsed : Visibility::Visible);
        if (color) row.colorSwatch.Background(winrt::Microsoft::UI::Xaml::Media::SolidColorBrush{*color});
    }
}

bool IsHistorySearching() {
    return g_searchComposing || (g_searchTimer && g_searchTimer.IsRunning()) ||
        HistoryQueryBlocksActions();
}

void SetLoadingIndicatorVisible(bool visible) {
    using winrt::Microsoft::UI::Xaml::Visibility;
    if (!g_panel.loading) return;
    // 隐藏态同步关闭 IsIndeterminate，避免不可见时继续运行合成动画并消除左端蓝条瞬间闪现。
    if (visible) {
        g_panel.loading.IsIndeterminate(true);
        g_panel.loading.Visibility(Visibility::Visible);
    } else {
        g_panel.loading.IsIndeterminate(false);
        g_panel.loading.Visibility(Visibility::Collapsed);
    }
}

void HideLoadingIndicator() {
    if (g_loadingTimer && g_loadingTimer.IsRunning()) g_loadingTimer.Stop();
    SetLoadingIndicatorVisible(false);
}

void UpdateHistoryState() {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (!g_panel.emptyState) return;
    const bool hasSearch = std::wstring_view{SearchText()}.find_first_not_of(L" \t\r\n") != std::wstring_view::npos;
    const bool hasCategoryFilter = FilterIndex() != 0 || g_selectedTagId != 0 || !g_selectedFilterId.empty();
    const bool filtered = hasSearch || hasCategoryFilter;
    const bool searching = IsHistorySearching();
    const bool empty = g_hashes.empty() && !searching;
    const bool enteringEmpty = empty && g_panel.emptyState.Visibility() != Visibility::Visible;
    // Existing rows stay in place while the new query is loading.
    // 仅在查询耗时超过 250ms 仍未返回时才显示顶部进度条，彻底消除常规标签切换的蓝条闪烁。
    if (searching && !g_hashes.empty()) {
        if (g_panel.loading && g_panel.loading.Visibility() != Visibility::Visible) {
            if (g_loadingTimer) {
                if (!g_loadingTimer.IsRunning()) g_loadingTimer.Start();
            } else {
                SetLoadingIndicatorVisible(true);
            }
        }
    } else {
        HideLoadingIndicator();
    }
    g_panel.staleHistory.Title(Text(L"Search failed: showing previous results"));
    g_panel.staleHistory.IsOpen(g_historyFailed && !g_hashes.empty());
    g_panel.emptyState.Visibility(empty ? Visibility::Visible : Visibility::Collapsed);
    const auto heading = g_panel.emptyState.Children().GetAt(1).as<TextBlock>();
    const auto detail = g_panel.emptyState.Children().GetAt(2).as<TextBlock>();
    const bool favoriteEmpty = !g_historyFailed && !hasSearch && FilterIndex() == 1 &&
        g_selectedTagId == 0 && g_selectedFilterId.empty();
    const bool tabEmpty = !g_historyFailed && !hasSearch && hasCategoryFilter && !favoriteEmpty;
    if (g_panel.emptyIcon) {
        g_panel.emptyIcon.Glyph(g_historyFailed ? L"\uE783"
            : hasSearch ? L"\uE721"
            : favoriteEmpty ? L"\uE734"
            : g_selectedTagId != 0 ? L"\uE8EC"
            : tabEmpty ? L"\uE71C"
            : L"\uE77F");
    }
    heading.Text(g_historyFailed ? Text(L"History is unavailable")
        : hasSearch ? Text(L"No matching items")
        : favoriteEmpty ? Text(L"No favorites yet")
        : tabEmpty ? Text(L"No items in this tab")
        : Text(L"Your clipboard shelf is empty"));
    detail.Text(g_historyFailed ? g_panel.staleHistory.Message()
        : hasSearch ? Text(L"Try another keyword or clear your search.")
        : favoriteEmpty ? Text(L"Star a card or favorite it from the menu to keep it handy.")
        : tabEmpty ? Text(L"Switch to another tab or reset the current filter.")
        : Text(L"Copy text, images or files in another app to see them here."));
    g_panel.resetFilters.Content(winrt::box_value(hasSearch && !hasCategoryFilter
        ? Text(L"Clear search")
        : favoriteEmpty ? Text(L"Show all")
        : Text(L"Reset filters")));
    g_panel.retry.Visibility(g_historyFailed ? Visibility::Visible : Visibility::Collapsed);
    g_panel.resetFilters.Visibility(!g_historyFailed && filtered ? Visibility::Visible : Visibility::Collapsed);
    if (enteringEmpty && PanelVisible()) vpaste::winui::FadeFeedback(g_panel.emptyState);
    // 分页加载中途异常留下脏投影时，旧行交互继续由 HistoryRowsCurrent() 禁用，
    // 但只要仍匹配当前查询且未在加载中，必须保留“加载更多”按钮可见可点，供用户点击触发全量重建自愈。
    const bool dirtyPageRetryAvailable = g_historyView.projectionDirty && g_historyView.pageFailed &&
        !g_historyLoading && HistoryRowsMatchSearch() && !HistoryQueryBlocksActions();
    const bool showMoreButton = (g_hasMore && HistoryRowsCurrent()) || dirtyPageRetryAvailable;
    g_panel.more.Visibility(showMoreButton ? Visibility::Visible : Visibility::Collapsed);
    if (dirtyPageRetryAvailable) {
        g_panel.more.IsEnabled(true);
    }
}

void UpdateHistoryCount() {
    g_panel.status.Text(g_queueSelectionMode
        ? std::to_wstring(g_queueSelectedHashes.size()) + L" " + Text(L"selected")
        : std::to_wstring(g_hashes.size()) + (g_hasMore ? L"+ " : L" ") + Text(L"clipboard items"));
}

bool IsCardAction(winrt::Windows::Foundation::IInspectable const &source) {
    auto element = source.try_as<winrt::Microsoft::UI::Xaml::DependencyObject>();
    while (element && element != g_panel.history) {
        if (element.try_as<winrt::Microsoft::UI::Xaml::Controls::Primitives::ButtonBase>()) return true;
        element = winrt::Microsoft::UI::Xaml::Media::VisualTreeHelper::GetParent(element);
    }
    return false;
}

bool IsCardScrollControl(winrt::Windows::Foundation::IInspectable const &source) {
    using namespace winrt::Microsoft::UI::Xaml;
    for (auto node = source.try_as<DependencyObject>(); node && node != g_panel.history;
         node = Media::VisualTreeHelper::GetParent(node)) {
        if (node.try_as<Controls::Primitives::ScrollBar>() || node.try_as<Controls::Primitives::Thumb>()) return true;
    }
    return false;
}

void ShowAltHints(bool visible) {
    g_altHints = visible && g_behavior.quickInput && !g_panel.tagManagerViewActive;
    UpdateCategoryShortcutHints(g_altHints);
    for (std::size_t i = 0; i < g_panel.rows.size(); ++i) {
        if (g_panel.rows[i].shortcutHint) g_panel.rows[i].shortcutHint.Visibility(
            g_altHints && i < 9 ? winrt::Microsoft::UI::Xaml::Visibility::Visible : winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
    }
}

void UpdateShortcutLabels() {
    const auto label = g_behavior.plainBinding.key ? vpaste::winui::ShortcutLabel(g_behavior.plainShortcut) : L"";
    for (auto const &row : g_panel.rows) {
        if (const auto button = row.menu.pastePlain)
            vpaste::winui::SetCardShortcutLabel(button,
                winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::GetName(button), winrt::hstring{label});
    }
    if (g_panel.filter && g_panel.filter.Items().Size() >= 2) {
        for (std::uint32_t i = 0; i < 2; ++i) winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetHelpText(
            g_panel.filter.Items().GetAt(i), g_behavior.quickInput ? (i == 0 ? L"Alt+A" : L"Alt+F") : L"");
    }
}

void SetCardDetailState(HistoryRowVisual &row, CardDetailState state, const winrt::hstring &message = L"");
void CancelCardBitmapLoad(HistoryRowVisual &row, bool invalidateRequest = false) noexcept;
void ClearCardImageVisual(HistoryRowVisual &row, bool restoreIcon) noexcept;
void RequestCardDetails(const std::wstring &hash, bool refresh = false, bool force = false);
bool CanSyncLinkPreviews();
void ScheduleVisibleLinkPreviewSync() noexcept;

void ApplyBehavior(std::string const &bytes) {
    const auto data = winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(bytes));
    if (data.HasKey(L"dockMotion") && g_panel.dockMotion)
        g_panel.dockMotion->Configure(data.GetNamedObject(L"dockMotion"));
    vpaste::winui::PanelBehavior next;
    next.retainSearch = data.GetNamedBoolean(L"retainSearch", false);
    next.retainCategory = data.GetNamedBoolean(L"retainCategory", false);
    next.retainPosition = data.GetNamedBoolean(L"retainPosition", false);
    next.quickInput = data.GetNamedBoolean(L"quickInput", true);
    next.tabSelection = data.GetNamedBoolean(L"tabSelection", true);
    next.hoverPreview = data.GetNamedBoolean(L"hoverPreview", false);
    next.linkAutoPreview = data.GetNamedBoolean(L"linkAutoPreview", true);
    next.plainShortcut = std::wstring{data.GetNamedString(L"plainShortcut", L"Shift+Enter")};
    next.plainBinding = vpaste::winui::ParseKeyBinding(next.plainShortcut);
    const bool linkAutoPreviewChanged = g_behavior.linkAutoPreview != next.linkAutoPreview;
    CancelHoverPreview();
    g_behavior = std::move(next);
    if (linkAutoPreviewChanged) {
        ++g_visibleLinkPreviewSession;
        for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
            auto &row = g_panel.rows[index];
            if (row.itemType != L"Link") continue;
            UpdateCardContent(row, L"");
            if (!g_behavior.linkAutoPreview) {
                const bool hadPendingBitmap = static_cast<bool>(row.pendingBitmap) || static_cast<bool>(row.bitmapLoadTimer);
                CancelCardBitmapLoad(row);
                ClearCardImageVisual(row, false);
                row.contentIcon.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                // 关闭自动预览时清除解码中或失败的媒体状态；首次元数据加载仍继续等待返回标题与菜单。
                if (hadPendingBitmap || row.detailState == CardDetailState::Failed ||
                    row.detailState == CardDetailState::Limited) {
                    SetCardDetailState(row, CardDetailState::Ready);
                }
            } else {
                CancelCardBitmapLoad(row);
                ClearCardImageVisual(row, true);
                const bool requested = (index < g_panel.cardRequested.size() && g_panel.cardRequested[index]) ||
                    row.cardRequestId != 0;
                if (requested && index < g_hashes.size() && SnapshotRequestCallback() != nullptr) {
                    // 强制覆盖可能仍在途的关闭态请求，避免旧回包丢弃缩略图。
                    RequestCardDetails(g_hashes[index], true, true);
                }
            }
        }
    }
    g_searchSubmitRequestId = 0;
    ShowAltHints(false);
    UpdateShortcutLabels();
}

void DismissFeedback() {
    if (g_feedbackTimer && g_feedbackTimer.IsRunning()) g_feedbackTimer.Stop();
    vpaste::winui::ResetFeedbackOpacity(g_panel.feedback);
    if (g_panel.feedback) g_panel.feedback.IsOpen(false);
    if (g_panel.historyRemovalNotice)
        g_panel.historyRemovalNotice.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
}

void ShowFeedback(const winrt::hstring &message, winrt::Microsoft::UI::Xaml::Controls::InfoBarSeverity severity) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (!g_panel.feedback || g_panel.tagManagerViewActive || !PanelVisible()) return;
    DismissFeedback();
    g_panel.feedback.Message(message);
    g_panel.feedback.Severity(severity);
    g_panel.feedback.IsClosable(severity != InfoBarSeverity::Success);
    g_panel.feedback.IsOpen(true);
    // 反馈条使用上浮渐入（TranslationY 10 -> 0 + Opacity 0 -> 1）入场动效。
    vpaste::winui::SlideUpFadeFeedback(g_panel.feedback, 10.0f);
    // This is notification dwell time, not an app-authored animation duration.
    if (severity == InfoBarSeverity::Success && g_feedbackTimer) {
        g_feedbackTimer.Interval(std::chrono::seconds(3));
        g_feedbackTimer.Start();
    }
}

void ShowFeedback(const winrt::hstring &message, bool error = false) {
    using winrt::Microsoft::UI::Xaml::Controls::InfoBarSeverity;
    ShowFeedback(message, error ? InfoBarSeverity::Error : InfoBarSeverity::Success);
}

void ShowHistoryRemovalNotice(const winrt::hstring &message) {
    using namespace winrt::Microsoft::UI::Xaml;
    if (!g_panel.historyRemovalNotice || g_panel.tagManagerViewActive || !PanelVisible()) return;
    DismissFeedback();
    const auto label = g_panel.historyRemovalNotice.Child().as<Controls::TextBlock>();
    label.Text(message);
    g_panel.historyRemovalNotice.Visibility(Visibility::Visible);
    using namespace Automation::Peers;
    if (AutomationPeer::ListenerExists(AutomationEvents::LiveRegionChanged)) {
        if (const auto peer = FrameworkElementAutomationPeer::CreatePeerForElement(label))
            peer.RaiseAutomationEvent(AutomationEvents::LiveRegionChanged);
    }
    if (g_feedbackTimer) {
        g_feedbackTimer.Interval(std::chrono::milliseconds(1500));
        g_feedbackTimer.Start();
    }
}

std::uint64_t SendRequest(const wchar_t *operation, const std::wstring &hash = {},
                          bool favorite = false, std::int64_t tagId = 0,
                          const std::vector<std::wstring> &hashes = {},
                          const std::wstring &name = {}, int navigationDirection = 0,
                          const std::wstring &argument = {}) {
    const auto callback = SnapshotRequestCallback();
    if (callback == nullptr) return 0;
    const std::wstring_view op{operation};
    if (g_panel.reader && (op == L"panelBlur" || op == L"dismiss" || op == L"previewToggle" ||
                           op == L"imageText") && g_panel.reader->HasOcrDraft()) {
        if (op == L"dismiss" || op == L"previewToggle") {
            g_searchSubmitRequestId = 0;
            g_panel.reader->CloseOcrDraft();
        } else if (op == L"imageText") {
            ShowFeedback(Text(L"Close the current image text draft before opening another."), true);
        }
        return 0;
    }
    if (op == L"edit" && g_textEditorOpenRequest) return 0;
    if ((op == L"paste" || op == L"pastePlain" || op == L"quickPaste" || op == L"delete") &&
        (!HistoryRowsCurrent() || std::find(g_hashes.begin(), g_hashes.end(), hash) == g_hashes.end())) return 0;
    if (wcscmp(operation, L"query") == 0 || wcscmp(operation, L"queryMore") == 0 ||
        wcscmp(operation, L"paste") == 0 || wcscmp(operation, L"quickPaste") == 0 ||
        wcscmp(operation, L"edit") == 0 || wcscmp(operation, L"delete") == 0 ||
        wcscmp(operation, L"imageText") == 0 || wcscmp(operation, L"nativeReaderImageText") == 0 ||
        wcscmp(operation, L"previewToggle") == 0 || wcscmp(operation, L"previewSelect") == 0 ||
        wcscmp(operation, L"previewClose") == 0 || wcscmp(operation, L"previewDismiss") == 0) CancelHoverPreview();
    if (wcscmp(operation, L"paste") == 0 || wcscmp(operation, L"copy") == 0 || wcscmp(operation, L"quickPaste") == 0 ||
        wcscmp(operation, L"edit") == 0 || wcscmp(operation, L"delete") == 0 ||
        wcscmp(operation, L"imageText") == 0 || wcscmp(operation, L"nativeReaderImageText") == 0 ||
        wcscmp(operation, L"previewToggle") == 0 || wcscmp(operation, L"modalBegin") == 0 ||
        op == L"pastePlain" || op == L"dismiss") g_searchSubmitRequestId = 0;
    using namespace winrt::Windows::Data::Json;
    JsonObject request;
    const auto id = ++g_requestId;
    request.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
    request.Insert(L"op", JsonValue::CreateStringValue(operation));
    if (wcscmp(operation, L"hoverPreview") == 0) {
        g_latestHoverRequestId = id;
        StopActiveGif(false);
    }
    if (wcscmp(operation, L"hoverDismiss") == 0 || wcscmp(operation, L"previewToggle") == 0 ||
        wcscmp(operation, L"imageText") == 0 || wcscmp(operation, L"nativeReaderImageText") == 0 ||
        wcscmp(operation, L"previewClose") == 0 || wcscmp(operation, L"previewDismiss") == 0 ||
        wcscmp(operation, L"dismiss") == 0) g_latestHoverRequestId = 0;
    if (wcscmp(operation, L"previewToggle") == 0) {
        StopActiveGif(false);
    }
    if (wcscmp(operation, L"previewToggle") == 0 || wcscmp(operation, L"previewSelect") == 0) {
        request.Insert(L"navigationDirection", JsonValue::CreateNumberValue(navigationDirection));
        g_latestPreviewRequestId = id;
    }
    if (wcscmp(operation, L"previewDismiss") == 0 || wcscmp(operation, L"previewClose") == 0 || wcscmp(operation, L"dismiss") == 0)
        g_latestPreviewRequestId = 0;
    const auto linkCard = op == L"card" && CanSyncLinkPreviews() ? FindCard(hash) : nullptr;
    if (op == L"syncLinkPreviews" || (linkCard && linkCard->itemType == L"Link")) {
        request.Insert(L"linkViewId", JsonValue::CreateNumberValue(static_cast<double>(g_historyView.visibleQueryId)));
    }
    if (op == L"query" || op == L"queryMore") {
        const auto &query = g_historyView.requestedQuery;
        request.Insert(L"query", JsonValue::CreateStringValue(query.search));
        request.Insert(L"filter", JsonValue::CreateStringValue(query.category));
        request.Insert(L"tagName", JsonValue::CreateStringValue(query.tag));
    }
    if (op == L"query") {
        const bool sameRange = !g_historyView.resetOnShow && g_historyView.requestedQuery == g_historyView.visibleQuery;
        request.Insert(L"limit", JsonValue::CreateNumberValue(static_cast<double>(std::max<std::size_t>(36, sameRange ? g_hashes.size() : 0))));
    } else if (op == L"queryMore") {
        request.Insert(L"lastPinned", JsonValue::CreateBooleanValue(g_nextPinned));
        request.Insert(L"lastPinnedAt", JsonValue::CreateNumberValue(static_cast<double>(g_nextPinnedAt)));
        request.Insert(L"lastId", JsonValue::CreateNumberValue(static_cast<double>(g_nextId)));
        request.Insert(L"lastTime", JsonValue::CreateNumberValue(static_cast<double>(g_nextTime)));
    }
    if (!hash.empty()) {
        request.Insert(L"hash", JsonValue::CreateStringValue(hash));
    }
    if (!argument.empty()) request.Insert(L"argument", JsonValue::CreateStringValue(argument));
    if (wcscmp(operation, L"favorite") == 0) {
        request.Insert(L"favorite", JsonValue::CreateBooleanValue(favorite));
    } else if (wcscmp(operation, L"pin") == 0) {
        request.Insert(L"pinned", JsonValue::CreateBooleanValue(favorite));
    }
    if (wcscmp(operation, L"card") == 0 || wcscmp(operation, L"cardAnimated") == 0 ||
        wcscmp(operation, L"syncLinkPreviews") == 0) {
        request.Insert(L"cardScale", JsonValue::CreateNumberValue(g_dockedLayout.screenScale * g_dockedLayout.panelScale));
    }
    if (wcscmp(operation, L"assignTag") == 0 || wcscmp(operation, L"removeTag") == 0) {
        request.Insert(L"tagId", JsonValue::CreateNumberValue(static_cast<double>(tagId)));
    }
    if (wcscmp(operation, L"tagsCreate") == 0 || wcscmp(operation, L"tagsRename") == 0) {
        request.Insert(L"name", JsonValue::CreateStringValue(name));
    }
    if (wcscmp(operation, L"tagsRename") == 0 || wcscmp(operation, L"tagsDelete") == 0) {
        request.Insert(L"tagId", JsonValue::CreateNumberValue(static_cast<double>(tagId)));
    }
    if (wcscmp(operation, L"queueAdd") == 0 ||
        wcscmp(operation, L"queueReorder") == 0 ||
        wcscmp(operation, L"syncLinkPreviews") == 0) {
        JsonArray selectedHashes;
        for (const auto &selectedHash : hashes) {
            selectedHashes.Append(JsonValue::CreateStringValue(selectedHash));
        }
        request.Insert(L"hashes", selectedHashes);
    }
    const auto bytes = winrt::to_string(request.Stringify());
    if (bytes.size() > vpaste::winui::MaxRequestBytes) return 0;
    if (op == L"assignTag" || op == L"removeTag" || op == L"clearTags") g_cardTagRequests.insert(id);
    if (op == L"edit") {
        g_textEditorOpenRequest = id;
        if (const auto card = FindCard(hash)) g_textEditorRequestedCard = CardTarget{hash, card->recordId};
    }
    callback(reinterpret_cast<const std::uint8_t *>(bytes.data()), bytes.size());
    // Escape lets Rust close a preview before deciding whether to hide the dock.
    // Cancelling hover first would make that preview appear already closed.
    if (wcscmp(operation, L"dismiss") == 0) CancelHoverPreview();
    return id;
}

std::uint64_t SendDocumentRequest(const wchar_t *operation, std::uint64_t generation, winrt::hstring const &document) {
    const auto callback = SnapshotRequestCallback();
    if (!callback) return 0;
    if (wcscmp(operation, L"nativeEditorSave") != 0 && wcscmp(operation, L"nativeOcrCopy") != 0)
        return SendRequest(operation, {}, false, 0, {}, {}, 0, std::to_wstring(generation));
    if (document.size() > vpaste::winui::TextDocumentBytes || winrt::to_string(document).size() > vpaste::winui::TextDocumentBytes)
        return 0;
    using namespace winrt::Windows::Data::Json;
    JsonObject request;
    const auto id = ++g_requestId;
    request.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
    request.Insert(L"op", JsonValue::CreateStringValue(operation));
    request.Insert(L"argument", JsonValue::CreateStringValue(std::to_wstring(generation)));
    request.Insert(L"documentText", JsonValue::CreateStringValue(document));
    const auto bytes = winrt::to_string(request.Stringify());
    if (bytes.size() > vpaste::winui::MaxDocumentBytes) return 0;
    callback(reinterpret_cast<const std::uint8_t *>(bytes.data()), bytes.size());
    return id;
}

HistoryRowVisual *FindCard(const std::wstring &hash) {
    const auto found = std::find(g_hashes.begin(), g_hashes.end(), hash);
    if (found == g_hashes.end()) return nullptr;
    const auto index = static_cast<std::size_t>(std::distance(g_hashes.begin(), found));
    return index < g_panel.rows.size() ? &g_panel.rows[index] : nullptr;
}

HistoryRowVisual *FindCard(const CardTarget &target) {
    const auto card = FindCard(target.hash);
    return card && card->recordId == target.recordId ? card : nullptr;
}

bool SelectEditorOrigin(const CardTarget &target) {
    const auto card = FindCard(target);
    if (!card) return false;
    const auto index = static_cast<int>(card - g_panel.rows.data());
    const bool updating = std::exchange(g_updatingHistorySelection, true);
    g_panel.history.SelectedIndex(index);
    g_selectedHash = target.hash;
    g_updatingHistorySelection = updating;
    if (!g_panel.history.ContainerFromIndex(index))
        g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(index));
    return true;
}

void ScheduleEditorReturnFocus(const CardTarget &target, std::uint64_t id) {
    // The query can replace or realize the selected container. Leave a newer
    // selection or the search field in control if the user moves on.
    g_panel.root.DispatcherQueue().TryEnqueue(winrt::Microsoft::UI::Dispatching::DispatcherQueuePriority::Low,
        [id, target] {
            if (g_historyView.visibleQueryId == id && HistoryRowsCurrent() && !g_panel.textEditor &&
                !g_queueSelectionMode && g_selectedHash == target.hash && FindCard(target)) ScheduleHistoryFocus();
        });
}

void CancelCardBitmapLoad(HistoryRowVisual &row, bool invalidateRequest) noexcept {
    try {
        if (row.bitmapLoadTimer) {
            row.bitmapLoadTimer.Stop();
            row.bitmapLoadTimer = nullptr;
        }
    } catch (...) {
        row.bitmapLoadTimer = nullptr;
    }
    try {
        if (row.pendingBitmap) {
            if (row.pendingBitmapOpenedToken.value != 0) {
                row.pendingBitmap.ImageOpened(row.pendingBitmapOpenedToken);
            }
            if (row.pendingBitmapFailedToken.value != 0) {
                row.pendingBitmap.ImageFailed(row.pendingBitmapFailedToken);
            }
        }
    } catch (...) {}
    row.pendingBitmapOpenedToken = {};
    row.pendingBitmapFailedToken = {};
    row.pendingBitmap = nullptr;
    if (invalidateRequest) {
        row.cardRequestId = 0;
        row.detailState = CardDetailState::Idle;
    }
}

void ClearCardImageVisual(HistoryRowVisual &row, bool restoreIcon) noexcept {
    using namespace winrt::Microsoft::UI::Xaml;
    try {
        // 清空静态底图前，若该行存在上层动图，立即停播并卸除动图源，杜绝悬空动画继续运行。
        if (row.animatedImage) {
            if (g_activeGif.activeBitmap && row.animatedImage.Source() == g_activeGif.activeBitmap) {
                StopActiveGif(false);
            }
            row.animatedImage.Visibility(Visibility::Collapsed);
            row.animatedImage.Source(nullptr);
        }
        if (row.image) {
            row.image.Source(nullptr);
            row.image.Opacity(1.0);
            row.image.Visibility(Visibility::Collapsed);
        }
        row.committedAssetPath.clear();
        if (row.imageMatte) {
            row.imageMatte.Visibility(Visibility::Collapsed);
        }
        if (restoreIcon) {
            if (row.itemType == L"File" && row.fileData) {
                if (row.filePresentation) row.filePresentation.Visibility(Visibility::Visible);
                if (row.contentIcon) row.contentIcon.Visibility(Visibility::Collapsed);
            } else if (row.itemType != L"Link" || g_behavior.linkAutoPreview) {
                if (row.contentIcon) row.contentIcon.Visibility(Visibility::Visible);
            } else if (row.contentIcon) {
                row.contentIcon.Visibility(Visibility::Collapsed);
            }
        }
    } catch (...) {}
}

bool IsRetainedCardDetailComplete(HistoryRowVisual const &row) {
    if (row.cardRequestId == 0 || row.pendingBitmap || row.bitmapLoadTimer) return false;
    if (row.detailState == CardDetailState::Limited) return true;
    if (row.detailState != CardDetailState::Ready) return false;
    // 图片卡片处于 Ready 且正在播放上层动图（底层静态图按防透印铁律临时 Collapsed）同样属于完整就绪态。
    if (row.itemType == L"Image") {
        const bool staticVisible = row.image && row.image.Source() &&
            row.image.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Visible;
        const bool animatedVisible = row.animatedImage && row.animatedImage.Source() &&
            row.animatedImage.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Visible &&
            row.image && row.image.Source();
        return staticVisible || animatedVisible;
    }
    return true;
}

void ResetIncompleteRetainedCardDetail(HistoryRowVisual &row) noexcept {
    const auto stalePending = row.pendingBitmap;
    CancelCardBitmapLoad(row);
    row.cardRequestId = 0;
    // 仅当无已绘制参考位图或位图正指向被取消的在途 pendingBitmap 时才清空视觉，
    // 保留已在屏幕上绘出的旧参考图避免刷新瞬间闪白。
    const bool hasCommittedBitmap = row.image && row.image.Source() &&
        (!stalePending || row.image.Source() != stalePending);
    if (!hasCommittedBitmap) {
        ClearCardImageVisual(row, true);
    }
    try {
        SetCardDetailState(row, CardDetailState::Idle);
    } catch (...) {
        row.detailState = CardDetailState::Idle;
    }
}

void ResetIncompleteBitmapLoadAt(std::size_t index) noexcept {
    if (index >= g_panel.rows.size()) return;
    auto &row = g_panel.rows[index];
    // 面板隐藏或容器回收时，即使尚未进入挂图阶段（尚无 bitmap/timer），只要仍在 Loading 等待 card 回包，
    // 一律作废其 cardRequestId 并复位 cardRequested=false，阻断迟到旧回包挂图启表并确保重显后自动补查。
    if (row.detailState != CardDetailState::Loading && !row.pendingBitmap && !row.bitmapLoadTimer) return;
    ResetIncompleteRetainedCardDetail(row);
    if (index < g_panel.cardRequested.size()) g_panel.cardRequested[index] = false;
}

void CancelPendingCardBitmapLoadsOnHide() noexcept {
    for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
        ResetIncompleteBitmapLoadAt(index);
    }
}

void CancelAllCardBitmapLoads() noexcept {
    for (auto &row : g_panel.rows) {
        CancelCardBitmapLoad(row);
    }
}

void SetCardDetailState(HistoryRowVisual &row, CardDetailState state, const winrt::hstring &message) {
    using namespace winrt::Microsoft::UI::Xaml;
    row.detailState = state;
    if (!row.detailFeedback) return;
    const bool showReadyNote = state == CardDetailState::Ready && !row.mediaNote.empty();
    const winrt::hstring statusText =
        state == CardDetailState::Loading ? Text(L"Loading preview…")
        : state == CardDetailState::Failed ? Text(L"Preview unavailable")
        : state == CardDetailState::Limited ? (message.empty() ? Text(L"Reduced preview") : message)
        : showReadyNote ? row.mediaNote
        : L"";
    const winrt::hstring tooltipText =
        state == CardDetailState::Limited || showReadyNote ? statusText : message;
    row.detailStatus.Text(statusText);
    winrt::Microsoft::UI::Xaml::Controls::ToolTipService::SetToolTip(row.detailStatus, winrt::box_value(tooltipText));
    row.retryDetails.Visibility(state == CardDetailState::Failed ? Visibility::Visible : Visibility::Collapsed);
    row.retryDetails.IsEnabled(state == CardDetailState::Failed);
    row.detailFeedback.Visibility(
        state == CardDetailState::Loading || state == CardDetailState::Failed ||
        state == CardDetailState::Limited || showReadyNote
            ? Visibility::Visible : Visibility::Collapsed);
}

void ApplyNaturalImageBounds(HistoryRowVisual &row) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Media;
    if (row.itemType == L"Link") {
        const bool icon = row.linkIcon || (row.imageWidth > 0 && row.imageHeight > 0 &&
            std::max(row.imageWidth, row.imageHeight) <= 96);
        row.image.Stretch(icon ? Stretch::Uniform : Stretch::UniformToFill);
        row.image.MaxWidth(INFINITY); row.image.MaxHeight(INFINITY);
        const auto size = std::min(52.0, row.mediaFrame.ActualWidth() * 0.44);
        row.image.Width(icon ? std::max(1.0, size) : NAN); row.image.Height(icon ? std::max(1.0, size) : NAN);
        row.image.HorizontalAlignment(icon ? HorizontalAlignment::Center : HorizontalAlignment::Stretch);
        row.image.VerticalAlignment(icon ? VerticalAlignment::Center : VerticalAlignment::Stretch);
        return;
    }
    if (row.itemType == L"Image" && row.imageMatte && row.imageWidth > 0 && row.imageHeight > 0 &&
        row.mediaFrame.ActualWidth() > 0 && row.mediaFrame.ActualHeight() > 0) {
        const auto scale = std::min({1.0, row.mediaFrame.ActualWidth() / row.imageWidth,
            row.mediaFrame.ActualHeight() / row.imageHeight});
        row.image.MaxWidth(row.imageWidth * scale); row.image.MaxHeight(row.imageHeight * scale);
        if (row.animatedImage) {
            row.animatedImage.MaxWidth(row.imageWidth * scale);
            row.animatedImage.MaxHeight(row.imageHeight * scale);
        }
        row.imageMatte.Width(row.imageWidth * scale); row.imageMatte.Height(row.imageHeight * scale);
        return;
    }
    const auto bounds = vpaste::winui::NaturalImageBounds(row.imageWidth, row.imageHeight,
        row.mediaFrame.ActualWidth() - 8, row.mediaFrame.ActualHeight() - 8);
    row.image.MaxWidth(bounds.Width); row.image.MaxHeight(bounds.Height);
    if (row.animatedImage) {
        row.animatedImage.MaxWidth(bounds.Width);
        row.animatedImage.MaxHeight(bounds.Height);
    }
}

void RequestCardDetails(const std::wstring &hash, bool refresh, bool force) {
    auto *row = FindCard(hash);
    if (!row || (!force && row->detailState == CardDetailState::Loading)) return;
    if (row->itemType == L"Link") {
        row->linkPreviewSyncSession = 0;
        row->linkPreviewSyncRequest = 0;
        row->cardLinkSession = CanSyncLinkPreviews() ? g_visibleLinkPreviewSession : 0;
        row->cardLinkView = g_linkPreviewView;
    }
    row->cardRequestId = SendRequest(L"card", hash, false, 0, {}, {}, 0, refresh ? L"refresh" : L"");
    CancelCardBitmapLoad(*row);
    SetCardDetailState(*row, row->cardRequestId ? CardDetailState::Loading : CardDetailState::Failed,
        Text(L"Could not request this preview; retry"));
}

bool CanSyncLinkPreviews() {
    return SnapshotRequestCallback() != nullptr && g_linkPreviewVisible && PanelVisible() && g_behavior.linkAutoPreview &&
        !g_historyLoading && !g_panel.dockRevealTimer && !g_panel.tagManagerViewActive && !g_panel.onboarding &&
        g_historyView.requestedQuery == g_historyView.visibleQuery && HistoryRowsMatchSearch();
}

bool LinkRowMatchesPreviewScope(HistoryRowVisual const &row) {
    return row.linkPreviewSyncSession == g_visibleLinkPreviewSession && row.linkPreviewSyncView == g_linkPreviewView;
}

bool LinkRowNeedsVisiblePreviewSync(std::size_t index, HistoryRowVisual const &row) {
    if (row.itemType != L"Link" || row.pendingBitmap || row.detailState == CardDetailState::Loading) return false;
    if (row.image && row.image.Source() &&
        row.image.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Visible) return false;
    const bool requested = (index < g_panel.cardRequested.size() && g_panel.cardRequested[index]) || row.cardRequestId != 0;
    return requested && !LinkRowMatchesPreviewScope(row);
}

void RequestRealizedCardDetails(int itemIndex, winrt::Windows::Foundation::IInspectable const &item) {
    // 列表投影 reconcile 期间或投影处于脏态时拦截容器重入回调，待提交成功复位后再补触发检查。
    if (g_historyView.reconciling || g_historyView.projectionDirty) return;
    if (itemIndex < 0) return;
    const auto index = static_cast<std::size_t>(itemIndex);
    if (index >= g_hashes.size() || index >= g_panel.rows.size() || index >= g_panel.cardRequested.size() ||
        g_panel.rows[index].frame != item) return;
    if (g_panel.cardRequested[index]) {
        if (CanSyncLinkPreviews() && LinkRowNeedsVisiblePreviewSync(index, g_panel.rows[index]))
            ScheduleVisibleLinkPreviewSync();
        return;
    }
    g_panel.cardRequested[index] = true;
    RequestCardDetails(g_hashes[index]);
}

void SyncRealizedCardDetails() {
    if (g_historyView.reconciling || g_historyView.projectionDirty || !g_panel.history || g_panel.rows.size() != g_hashes.size()) return;
    for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
        const auto container = g_panel.history.ContainerFromIndex(static_cast<int>(index));
        if (!container && !g_panel.rows[index].frame.IsLoaded()) continue;
        RequestRealizedCardDetails(static_cast<int>(index), g_panel.rows[index].frame);
    }
}

// 基于最长递增子序列（LIS）规划可复用旧卡片：
// 复用集合的旧索引严格递增，保证零同帧 RemoveAt+InsertAt 重挂（免疫 0x80070057），
// 同时将旧卡置顶时仅重建 1 张卡，其余卡片 100% 原位复用。
std::vector<int> ComputeReusableCardPlan(std::vector<int> const &matchedOldIndices) {
    const std::size_t n = matchedOldIndices.size();
    std::vector<int> plan(n, -1);
    std::vector<int> tailsOld;
    std::vector<std::size_t> tailsPos;
    std::vector<int> prevPos(n, -1);
    for (std::size_t i = 0; i < n; ++i) {
        const int oldIdx = matchedOldIndices[i];
        if (oldIdx < 0) continue;
        const auto it = std::lower_bound(tailsOld.begin(), tailsOld.end(), oldIdx);
        const auto len = static_cast<std::size_t>(std::distance(tailsOld.begin(), it));
        if (len > 0) prevPos[i] = static_cast<int>(tailsPos[len - 1]);
        if (it == tailsOld.end()) {
            tailsOld.push_back(oldIdx);
            tailsPos.push_back(i);
        } else {
            *it = oldIdx;
            tailsPos[len] = i;
        }
    }
    if (!tailsPos.empty()) {
        for (int cur = static_cast<int>(tailsPos.back()); cur >= 0;
             cur = prevPos[static_cast<std::size_t>(cur)]) {
            const auto pos = static_cast<std::size_t>(cur);
            plan[pos] = matchedOldIndices[pos];
        }
    }
    return plan;
}

void SyncVisibleLinkPreviews() {
    if (!CanSyncLinkPreviews() || g_panel.rows.size() != g_hashes.size()) return;
    constexpr std::size_t limit = 36;
    std::vector<std::wstring> hashes;
    std::vector<std::size_t> indexes;
    // Prioritize realized containers over rows retained from older pages.
    for (const bool realized : {true, false}) {
        for (std::size_t index = 0; index < g_panel.rows.size() && hashes.size() < limit; ++index) {
            if (!LinkRowNeedsVisiblePreviewSync(index, g_panel.rows[index])) continue;
            if (static_cast<bool>(g_panel.history.ContainerFromIndex(static_cast<int>(index))) != realized) continue;
            hashes.push_back(g_hashes[index]);
            indexes.push_back(index);
        }
    }
    if (hashes.empty()) return;
    if (const auto id = SendRequest(L"syncLinkPreviews", {}, false, 0, hashes)) {
        for (const auto index : indexes) {
            auto &row = g_panel.rows[index];
            row.linkPreviewSyncSession = g_visibleLinkPreviewSession;
            row.linkPreviewSyncView = g_linkPreviewView;
            row.linkPreviewSyncRequest = id;
        }
    }
}

void ScheduleVisibleLinkPreviewSync() noexcept {
    if (!g_panel.window || !g_linkPreviewVisible || !g_behavior.linkAutoPreview ||
        g_postedLinkPreviewSession == g_visibleLinkPreviewSession) return;
    if (PostMessageW(g_panel.window, kSyncVisibleLinkPreviews, static_cast<WPARAM>(g_visibleLinkPreviewSession), 0))
        g_postedLinkPreviewSession = g_visibleLinkPreviewSession;
}

void CompleteCardBitmap(const std::wstring &hash, std::uint64_t request,
    winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage bitmap, bool loaded, const winrt::hstring &error = L"") {
    using namespace winrt::Microsoft::UI::Xaml;
    auto *row = FindCard(hash);
    if (!row || row->cardRequestId != request ||
        (row->pendingBitmap != bitmap && row->image.Source() != bitmap)) return;
#ifdef _DEBUG
    if (vpaste::winui::TraceCardMedia()) std::fprintf(stderr, "WinUI media probe: card bitmap ready=%d\n", loaded);
#endif
    CancelCardBitmapLoad(*row);
    if (row->itemType == L"Link" && !g_behavior.linkAutoPreview) {
        // 关闭链接自动预览后，迟到的成功或失败解码回调均直接丢弃，避免污染关闭态。
        ClearCardImageVisual(*row, false);
        row->contentIcon.Visibility(Visibility::Collapsed);
        SetCardDetailState(*row, CardDetailState::Ready);
        return;
    }
    if (loaded) {
        if ((row->imageWidth <= 0 || row->imageHeight <= 0) &&
            bitmap.PixelWidth() > 0 && bitmap.PixelHeight() > 0) {
            row->imageWidth = bitmap.PixelWidth();
            row->imageHeight = bitmap.PixelHeight();
        }
        row->image.Source(bitmap);
        row->image.Opacity(1.0);
        row->image.Visibility(Visibility::Visible);
        // 仅在 ImageOpened 真实成功后显示透明棋盘格底衬，杜绝空图/加载中遮盖类型图标。
        if (row->imageMatte) row->imageMatte.Visibility(Visibility::Visible);
        row->contentIcon.Visibility(Visibility::Collapsed);
        if (row->filePresentation) row->filePresentation.Visibility(Visibility::Collapsed);
        ApplyNaturalImageBounds(*row);
        SetCardDetailState(*row, CardDetailState::Ready);
        // 静态首帧就绪后立即重新评估当前单活跃焦点是否应启动 140ms 动图防抖。
        SyncActiveGifPlayback();
    } else {
        ClearCardImageVisual(*row, true);
        SetCardDetailState(*row, CardDetailState::Failed, error);
        if (row->itemType == L"Link" && !LinkRowMatchesPreviewScope(*row)) ScheduleVisibleLinkPreviewSync();
    }
}

void HandleCardBitmapTimeout(const std::wstring &hash, std::uint64_t requestId,
    winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage bitmap) {
    auto *row = FindCard(hash);
    if (!row || row->cardRequestId != requestId || row->detailState != CardDetailState::Loading) return;
    if (bitmap && row->pendingBitmap && row->pendingBitmap != bitmap && row->image.Source() != bitmap) return;
#ifdef _DEBUG
    ++g_cardBitmapTimeoutCount;
#endif
    // 挂图超时后自动撤销旧订阅、清理空位图与棋盘格，恢复类型图标并置为可重试失败态。
    CancelCardBitmapLoad(*row);
    ClearCardImageVisual(*row, true);
    SetCardDetailState(*row, CardDetailState::Failed, Text(L"Preview unavailable"));
    if (row->itemType == L"Link" && !LinkRowMatchesPreviewScope(*row)) ScheduleVisibleLinkPreviewSync();
}

void AttachCardBitmap(HistoryRowVisual &row, const std::wstring &hash, std::uint64_t requestId,
                      const winrt::hstring &assetPath, int decodePixelWidth) {
    using namespace winrt::Microsoft::UI::Xaml;
    try {
        CancelCardBitmapLoad(row);
        winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage bitmap;
        bitmap.DecodePixelWidth(decodePixelWidth);
        row.cardRequestId = requestId;
        row.committedAssetPath = std::wstring{assetPath};
        row.pendingBitmap = bitmap;
        SetCardDetailState(row, CardDetailState::Loading);
        row.pendingBitmapOpenedToken = bitmap.ImageOpened([hash, requestId](auto const &sender, auto const &) {
            RunSafeXamlCallback("card_bitmap_opened", [&] {
                if (const auto img = sender.try_as<winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage>()) {
                    CompleteCardBitmap(hash, requestId, img, true);
                }
            });
        });
        row.pendingBitmapFailedToken = bitmap.ImageFailed([hash, requestId](auto const &sender, auto const &args) {
            RunSafeXamlCallback("card_bitmap_failed", [&] {
                if (const auto img = sender.try_as<winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage>()) {
                    CompleteCardBitmap(hash, requestId, img, false, args.ErrorMessage());
                }
            });
        });
        if (g_panel.root) {
            auto timer = g_panel.root.DispatcherQueue().CreateTimer();
#ifdef _DEBUG
            const auto timeoutMs = g_cardBitmapLoadTimeoutMs;
#else
            constexpr auto timeoutMs = kDefaultCardBitmapLoadTimeoutMs;
#endif
            timer.Interval(std::chrono::milliseconds(timeoutMs));
            timer.IsRepeating(false);
            timer.Tick([hash, requestId, weakBitmap = winrt::make_weak(bitmap)](auto const &, auto const &) {
                RunSafeXamlCallback("card_bitmap_timeout", [&] {
                    HandleCardBitmapTimeout(hash, requestId, weakBitmap.get());
                });
            });
            row.bitmapLoadTimer = timer;
            timer.Start();
        }
        // WinUI URI 解码为按需驱动：挂载可见位图触发解码，但保持 Opacity=0 且隐藏 imageMatte，
        // 直至 ImageOpened 成功才真正显图并亮出透明棋盘格，防止加载期间遮盖类型图标。
        if (row.imageMatte) row.imageMatte.Visibility(Visibility::Collapsed);
        row.image.Source(bitmap);
        row.image.Opacity(0.0);
        row.image.Visibility(Visibility::Visible);
        bitmap.UriSource(vpaste::winui::LocalAssetUri(assetPath));
    } catch (const winrt::hresult_error &error) {
        CancelCardBitmapLoad(row);
        ClearCardImageVisual(row, true);
        SetCardDetailState(row, CardDetailState::Failed, error.message());
    } catch (...) {
        CancelCardBitmapLoad(row);
        ClearCardImageVisual(row, true);
        try {
            SetCardDetailState(row, CardDetailState::Failed, L"");
        } catch (...) {}
    }
}

// ============================================================================
// Phase 3：WinUI 3 全局单活跃 GIF 焦点流式播放控制器（裁决 ③ & ⑥ & 红线 05~08）
// ============================================================================

bool IsAnyReaderWindowVisible() noexcept {
    if (g_activeGif.readerOpen || g_activeGif.sharedPreviewOpen) return true;
    const auto readerHwnd = reinterpret_cast<HWND>(vpaste::winui::ReaderWindowHandle());
    return readerHwnd != nullptr && IsWindow(readerHwnd) && IsWindowVisible(readerHwnd);
}

void BeginGifMenuBlock() noexcept {
    ++g_activeGif.menuOpenDepth;
    StopActiveGif(false);
}

void EndGifMenuBlock() noexcept {
    if (g_activeGif.menuOpenDepth > 0) --g_activeGif.menuOpenDepth;
    SyncActiveGifPlayback();
}

bool GifAnimationsEnabled() noexcept {
#ifdef _DEBUG
    if (g_forceReducedMotionForGifTest) return false;
#endif
    return vpaste::winui::NativeAnimationsEnabled();
}

bool GifWindowForegroundEligible() noexcept {
    if (!g_activeGif.windowActive) return false;
#ifdef _DEBUG
    if (g_allowInactiveForegroundForGifTest) return true;
#endif
    if (!g_panel.window || !IsWindow(g_panel.window)) return false;
    const HWND foreground = GetForegroundWindow();
    return foreground == g_panel.window || IsChild(g_panel.window, foreground);
}

// 全阻断条件检查：任一不满足时必须 0ms 停播且绝不发起请求/解码。
bool CanPlayGifNow() noexcept {
    if (!g_panel.root || !g_panel.root.IsLoaded() || !g_panel.history || !g_panel.history.IsLoaded()) return false;
    if (!PanelVisible() || g_hiddenForCardDrag || (g_panel.window && IsIconic(g_panel.window))) return false;
    if (!GifWindowForegroundEligible()) return false;
    if (!GifAnimationsEnabled()) return false;
    if (g_queueSelectionMode || g_queueViewActive) return false;
    if (g_panel.tagManagerViewActive || g_panel.onboarding || g_deleteConfirmationOpen ||
        NativeEditorOpen() || g_sizePreviewActive) return false;
    if ((g_panel.cardDrag && g_panel.cardDrag->Active()) ||
        (g_panel.imageExport && g_panel.imageExport->Active())) return false;
    if (g_activeGif.historyScrolling || g_activeGif.menuOpenDepth > 0 || IsAnyReaderWindowVisible()) return false;
    if (g_historyLoading || !HistoryRowsCurrent() || (g_searchTimer && g_searchTimer.IsRunning())) return false;
    return true;
}

// 真实可视区校验：仅允许卡片真实边界与 ScrollViewer 当前视口相交，排除虚拟化预取缓冲区外卡片。
bool IsCardInActualViewport(HistoryRowVisual const &row) noexcept {
    try {
        if (!row.frame || !row.frame.IsLoaded()) return false;
        const auto width = row.frame.ActualWidth();
        const auto height = row.frame.ActualHeight();
        if (width <= 0.0 || height <= 0.0) return false;
        if (!g_panel.historyScroll) BindHistoryScroll();
        if (!g_panel.historyScroll) return false;
        const auto viewportWidth = g_panel.historyScroll.ViewportWidth();
        if (viewportWidth <= 0.0) return false;
        const auto origin = row.frame.TransformToVisual(g_panel.historyScroll).TransformPoint({0, 0});
        const double left = origin.X;
        const double right = origin.X + width;
        return right > 0.5 && left < viewportWidth - 0.5;
    } catch (...) {
        return false;
    }
}

bool RowEligibleForGifAutoplay(HistoryRowVisual const &row) noexcept {
    if (row.detailState != CardDetailState::Ready) return false;
    if (row.previewTier != L"autoPlayOnFocus" || !row.isAnimatedGif) return false;
    if (!row.image || !row.image.Source() || !row.animatedImage) return false;
    return IsCardInActualViewport(row);
}

std::wstring ResolveActiveGifCandidateHash() noexcept {
    if (!CanPlayGifNow()) return {};
    std::wstring candidate;
    if (!g_activeGif.keyboardSuppressesPointer && !g_activeGif.pointerHash.empty()) {
        candidate = g_activeGif.pointerHash;
    } else if (!g_activeGif.keyboardSelectedHash.empty() && FindCard(g_activeGif.keyboardSelectedHash)) {
        candidate = g_activeGif.keyboardSelectedHash;
    } else if (!g_selectedHash.empty()) {
        candidate = g_selectedHash;
    }
    if (candidate.empty()) return {};
    const auto *row = FindCard(candidate);
    if (!row || !RowEligibleForGifAutoplay(*row)) return {};
    return candidate;
}

// 0ms 同步停播并恢复底层静态首帧海报，递增 loadSeq（可选 viewEpoch）彻底作废所有在途回调。
void StopActiveGif(bool bumpEpoch) noexcept {
    using namespace winrt::Microsoft::UI::Xaml;
    ++g_activeGif.loadSeq;
    if (bumpEpoch) {
        ++g_activeGif.viewEpoch;
        ++g_activeGif.sessionId;
    }
    try {
        if (g_activeGif.debounceTimer) {
            g_activeGif.debounceTimer.Stop();
            g_activeGif.debounceTimer = nullptr;
        }
    } catch (...) {
        g_activeGif.debounceTimer = nullptr;
    }
    try {
        if (g_activeGif.loadTimeoutTimer) {
            g_activeGif.loadTimeoutTimer.Stop();
            g_activeGif.loadTimeoutTimer = nullptr;
        }
    } catch (...) {
        g_activeGif.loadTimeoutTimer = nullptr;
    }

    const auto oldHash = std::move(g_activeGif.targetHash);
    g_activeGif.targetHash.clear();
    g_activeGif.requestId = 0;
    g_activeGif.phase = ActiveGifPhase::Idle;
    g_activeGif.openedReceived = false;
    g_activeGif.committedPlay = false;

    try {
        if (g_activeGif.activeBitmap) {
            try { g_activeGif.activeBitmap.Stop(); } catch (...) {}
            if (g_activeGif.openedToken.value != 0) {
                g_activeGif.activeBitmap.ImageOpened(g_activeGif.openedToken);
            }
            if (g_activeGif.failedToken.value != 0) {
                g_activeGif.activeBitmap.ImageFailed(g_activeGif.failedToken);
            }
        }
    } catch (...) {}
    g_activeGif.openedToken = {};
    g_activeGif.failedToken = {};
    g_activeGif.activeBitmap = nullptr;

    try {
        if (g_activeGif.activeStream) {
            g_activeGif.activeStream.Close();
        }
    } catch (...) {}
    g_activeGif.activeStream = nullptr;

    // 同步卸除全部上层动图源，并为已就绪卡片立即恢复底层静态首帧 Visibility::Visible。
    auto restoreRow = [](HistoryRowVisual &row) noexcept {
        try {
            if (row.animatedImage) {
                const bool hadAnimated = row.animatedImage.Source() != nullptr ||
                    row.animatedImage.Visibility() == Visibility::Visible;
                row.animatedImage.Visibility(Visibility::Collapsed);
                row.animatedImage.Source(nullptr);
                if (hadAnimated && row.detailState == CardDetailState::Ready && row.image && row.image.Source()) {
                    row.image.Opacity(1.0);
                    row.image.Visibility(Visibility::Visible);
                }
            }
        } catch (...) {}
    };
    if (!oldHash.empty()) {
        if (auto *oldRow = FindCard(oldHash)) {
            restoreRow(*oldRow);
        }
    }
    for (auto &row : g_panel.rows) {
        if (row.animatedImage &&
            (row.animatedImage.Source() != nullptr ||
             row.animatedImage.Visibility() == Visibility::Visible)) {
            restoreRow(row);
        }
    }
}

// 使用 Windows CNG（BCrypt SHA-256）对后台读入内存的受控副本字节做逐字节摘要校验（红线 04）。
std::wstring ComputeSha256Hex(std::vector<std::uint8_t> const &bytes) noexcept {
    BCRYPT_ALG_HANDLE alg = nullptr;
    BCRYPT_HASH_HANDLE hash = nullptr;
    std::wstring hexOut;
    auto cleanup = [&]() noexcept {
        if (hash) { BCryptDestroyHash(hash); hash = nullptr; }
        if (alg) { BCryptCloseAlgorithmProvider(alg, 0); alg = nullptr; }
    };
    if (BCryptOpenAlgorithmProvider(&alg, BCRYPT_SHA256_ALGORITHM, nullptr, 0) < 0) {
        cleanup();
        return {};
    }
    DWORD objLen = 0, dataLen = 0, hashLen = 0;
    if (BCryptGetProperty(alg, BCRYPT_OBJECT_LENGTH, reinterpret_cast<PUCHAR>(&objLen), sizeof(objLen), &dataLen, 0) < 0 ||
        BCryptGetProperty(alg, BCRYPT_HASH_LENGTH, reinterpret_cast<PUCHAR>(&hashLen), sizeof(hashLen), &dataLen, 0) < 0 ||
        hashLen != 32) {
        cleanup();
        return {};
    }
    std::vector<UCHAR> hashObj;
    std::array<UCHAR, 32> digest{};
    try {
        hashObj.resize(objLen);
    } catch (...) {
        cleanup();
        return {};
    }
    if (BCryptCreateHash(alg, &hash, hashObj.data(), objLen, nullptr, 0, 0) < 0) {
        cleanup();
        return {};
    }
    if (!bytes.empty()) {
        if (BCryptHashData(hash, const_cast<PUCHAR>(bytes.data()), static_cast<ULONG>(bytes.size()), 0) < 0) {
            cleanup();
            return {};
        }
    }
    if (BCryptFinishHash(hash, digest.data(), static_cast<ULONG>(digest.size()), 0) < 0) {
        cleanup();
        return {};
    }
    cleanup();
    static constexpr wchar_t kHex[] = L"0123456789abcdef";
    try {
        hexOut.reserve(64);
        for (const UCHAR b : digest) {
            hexOut.push_back(kHex[(b >> 4) & 0x0F]);
            hexOut.push_back(kHex[b & 0x0F]);
        }
    } catch (...) {
        return {};
    }
    return hexOut;
}

struct BackgroundAnimatedGifRead {
    std::vector<std::uint8_t> bytes;
    bool ok = false;
    bool digestMismatch = false;
};

// 后台线程以 FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE 读入 <= 10 MiB 动图并立刻 CloseHandle（零文件锁），
// 随后强制以 Windows CNG SHA-256 校验字节内容严格等于 Rust 下发的 expectedSha256。
BackgroundAnimatedGifRead ReadAnimatedGifBytesOnBackground(
    std::wstring const &path,
    std::wstring const &expectedSha256) noexcept {
    BackgroundAnimatedGifRead out{};
    if (expectedSha256.size() != 64) {
        out.digestMismatch = true;
        return out;
    }
#ifdef _DEBUG
    if (g_testGifBackgroundReadDelayMs > 0) {
        Sleep(static_cast<DWORD>(g_testGifBackgroundReadDelayMs));
    }
#endif
    HANDLE file = CreateFileW(
        path.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN,
        nullptr);
    if (file == INVALID_HANDLE_VALUE) {
        return out;
    }
    auto closeHandleNow = [&]() noexcept {
        if (file != INVALID_HANDLE_VALUE) {
            CloseHandle(file);
            file = INVALID_HANDLE_VALUE;
        }
    };
    LARGE_INTEGER fileSize{};
    if (!GetFileSizeEx(file, &fileSize) || fileSize.QuadPart <= 0 ||
        static_cast<std::uint64_t>(fileSize.QuadPart) > kMaxAnimatedGifSourceBytes) {
        closeHandleNow();
        return out;
    }
    const auto totalBytes = static_cast<std::size_t>(fileSize.QuadPart);
    try {
        out.bytes.resize(totalBytes);
    } catch (...) {
        closeHandleNow();
        return out;
    }
    std::size_t offset = 0;
    while (offset < totalBytes) {
        const auto chunk = static_cast<DWORD>(std::min<std::size_t>(totalBytes - offset, 1024u * 1024u));
        DWORD readNow = 0;
        if (!ReadFile(file, out.bytes.data() + offset, chunk, &readNow, nullptr) || readNow == 0) {
            out.bytes.clear();
            closeHandleNow();
            return out;
        }
        offset += readNow;
    }
    // 读入内存后立刻关闭内核文件句柄，播放期间删除源文件或清理历史库绝不触发共享冲突。
    closeHandleNow();
    const auto actualSha256 = ComputeSha256Hex(out.bytes);
    if (actualSha256.size() != 64 || actualSha256 != expectedSha256) {
        // 受控副本被篡改或替换：立刻丢弃内存缓冲并拒播。
        out.bytes.clear();
        out.digestMismatch = true;
        return out;
    }
    out.ok = true;
    return out;
}

// 统一在进入 Requesting 瞬间武装 2500ms 全程超时守卫（红线 08）：
// 全程覆盖 cardAnimated RPC 往返 + 后台读盘/SHA-256 + StoreAsync + SetSourceAsync + ImageOpened。
void ArmActiveGifLoadTimeout(std::uint64_t epoch, std::uint64_t seq) noexcept {
    try {
        if (g_activeGif.loadTimeoutTimer) {
            g_activeGif.loadTimeoutTimer.Stop();
            g_activeGif.loadTimeoutTimer = nullptr;
        }
        if (!g_panel.root) return;
        auto timer = g_panel.root.DispatcherQueue().CreateTimer();
#ifdef _DEBUG
        const auto timeoutMs = g_gifLoadTimeoutMs;
#else
        constexpr auto timeoutMs = kDefaultGifLoadTimeoutMs;
#endif
        timer.Interval(std::chrono::milliseconds(timeoutMs));
        timer.IsRepeating(false);
        timer.Tick([epoch, seq](auto const &, auto const &) {
            RunSafeXamlCallback("active_gif_timeout", [epoch, seq] {
                if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq) return;
                if (!g_activeGif.committedPlay) {
                    // 超时 0ms 递增 loadSeq 并复位至 Idle（清空 targetHash 解除同目标锁死），还原静帧。
                    StopActiveGif(false);
                }
            });
        });
        g_activeGif.loadTimeoutTimer = timer;
        timer.Start();
    } catch (...) {
        StopActiveGif(false);
    }
}

// 按 (viewEpoch, loadSeq) 幂等的单次播放提交守卫，彻底免疫 SetSourceAsync 与 ImageOpened 任意先后次序。
void TryCommitActiveGifPlayback(std::uint64_t epoch, std::uint64_t seq) noexcept {
    using namespace winrt::Microsoft::UI::Xaml;
    if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq) return;
    if (g_activeGif.phase != ActiveGifPhase::Decoding || g_activeGif.committedPlay) return;
    if (!g_activeGif.openedReceived) return;
    if (!CanPlayGifNow()) {
        StopActiveGif(false);
        return;
    }
    auto *row = FindCard(g_activeGif.targetHash);
    if (!row || !RowEligibleForGifAutoplay(*row) || !g_activeGif.activeBitmap) {
        StopActiveGif(false);
        return;
    }
    try {
        if (!g_activeGif.activeBitmap.IsAnimatedBitmap()) {
            StopActiveGif(false);
            return;
        }
        if (g_activeGif.loadTimeoutTimer) {
            g_activeGif.loadTimeoutTimer.Stop();
            g_activeGif.loadTimeoutTimer = nullptr;
        }
        g_activeGif.committedPlay = true;
        g_activeGif.phase = ActiveGifPhase::Playing;
        // 严格防透明动图透印铁律（裁决 ③.4）：先显上层动图并 Play()，再立即隐藏底层静态首帧。
        row->animatedImage.Visibility(Visibility::Visible);
        g_activeGif.activeBitmap.Play();
        row->image.Visibility(Visibility::Collapsed);
    } catch (...) {
        StopActiveGif(false);
    }
}

winrt::fire_and_forget StartStreamingGifLoad(
    std::wstring hash,
    std::wstring animationPath,
    std::wstring expectedSha256,
    std::uint64_t epoch,
    std::uint64_t seq) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Media::Imaging;
    using namespace winrt::Windows::Storage::Streams;

    const winrt::apartment_context ui;
    try {
        // 1. 后台线程限时读盘、立刻 CloseHandle 并执行 CNG SHA-256 校验。
        co_await winrt::resume_background();
        auto readResult = ReadAnimatedGifBytesOnBackground(animationPath, expectedSha256);
        co_await ui;

        if (!readResult.ok || g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq ||
            g_activeGif.targetHash != hash || g_activeGif.phase != ActiveGifPhase::Decoding ||
            !CanPlayGifNow()) {
            if (g_activeGif.viewEpoch == epoch && g_activeGif.loadSeq == seq) StopActiveGif(false);
            co_return;
        }

        // 2. STA 线程写入 InMemoryRandomAccessStream（DataWriter -> StoreAsync -> DetachStream -> Close -> Seek(0)）。
        InMemoryRandomAccessStream stream;
        {
            DataWriter writer{stream};
            writer.WriteBytes(readResult.bytes);
            co_await writer.StoreAsync();
            writer.DetachStream();
            writer.Close();
        }
        stream.Seek(0);

        if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq ||
            g_activeGif.targetHash != hash || g_activeGif.phase != ActiveGifPhase::Decoding ||
            !CanPlayGifNow()) {
            try { stream.Close(); } catch (...) {}
            if (g_activeGif.viewEpoch == epoch && g_activeGif.loadSeq == seq) StopActiveGif(false);
            co_return;
        }

        auto *row = FindCard(hash);
        if (!row || !RowEligibleForGifAutoplay(*row)) {
            try { stream.Close(); } catch (...) {}
            StopActiveGif(false);
            co_return;
        }

        // 3. 配置 BitmapImage：AutoPlay(false)、IgnoreImageCache、绝不设 DecodePixelWidth/DecodePixelHeight。
        BitmapImage bitmap;
        bitmap.AutoPlay(false);
        bitmap.CreateOptions(BitmapCreateOptions::IgnoreImageCache);

        g_activeGif.activeStream = stream;
        g_activeGif.activeBitmap = bitmap;
        g_activeGif.openedReceived = false;
        g_activeGif.committedPlay = false;

        // 4. 先保存可撤销事件订阅，再挂上层 animatedImage.Source(bitmap)（保持 Collapsed 零闪烁）。
        g_activeGif.openedToken = bitmap.ImageOpened([epoch, seq](auto const &, auto const &) {
            RunSafeXamlCallback("active_gif_opened", [epoch, seq] {
                if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq) return;
                g_activeGif.openedReceived = true;
                TryCommitActiveGifPlayback(epoch, seq);
            });
        });
        g_activeGif.failedToken = bitmap.ImageFailed([epoch, seq](auto const &, auto const &) {
            RunSafeXamlCallback("active_gif_failed", [epoch, seq] {
                if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq) return;
                StopActiveGif(false);
            });
        });

        // 5. 若全程超时守卫尚未武装（防御性兜底）则立即补武装；正常路径已在 Requesting 瞬间武装。
        if (!g_activeGif.loadTimeoutTimer) {
            ArmActiveGifLoadTimeout(epoch, seq);
        }

        row->animatedImage.Visibility(Visibility::Collapsed);
        row->animatedImage.Source(bitmap);

        // 6. 执行异步内存流解码，完成后复核令牌并通过幂等守卫提交播放。
        co_await bitmap.SetSourceAsync(stream);
        if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq) {
            co_return;
        }
        TryCommitActiveGifPlayback(epoch, seq);
    } catch (...) {
        if (g_activeGif.viewEpoch == epoch && g_activeGif.loadSeq == seq) {
            StopActiveGif(false);
        }
    }
}

// 统一同步当前单活跃焦点 GIF 状态：不合条件 0ms 停播；新焦点启动 140ms 防抖后再按需发 cardAnimated。
void SyncActiveGifPlayback() noexcept {
    try {
        const auto nextHash = ResolveActiveGifCandidateHash();
        if (nextHash.empty()) {
            if (g_activeGif.phase != ActiveGifPhase::Idle || !g_activeGif.targetHash.empty()) {
                StopActiveGif(false);
            }
            return;
        }
        // 目标卡片不变且已处于防抖/请求/解码/播放状态时直接保活，不重复发请求。
        if (g_activeGif.targetHash == nextHash && g_activeGif.phase != ActiveGifPhase::Idle) {
            return;
        }
        // 切换到新焦点：先 0ms 停播旧卡并释放资源。
        StopActiveGif(false);
        if (!g_panel.root) return;

        const auto epoch = g_activeGif.viewEpoch;
        const auto seq = g_activeGif.loadSeq;
        g_activeGif.targetHash = nextHash;
        g_activeGif.phase = ActiveGifPhase::PendingDebounce;
        g_activeGif.debounceStartedAt = std::chrono::steady_clock::now();

        auto timer = g_panel.root.DispatcherQueue().CreateTimer();
#ifdef _DEBUG
        const auto debounceMs = g_gifFocusDebounceMs;
#else
        constexpr auto debounceMs = kDefaultGifFocusDebounceMs;
#endif
        timer.Interval(std::chrono::milliseconds(std::max<std::int64_t>(1, debounceMs)));
        timer.IsRepeating(false);
        timer.Tick([epoch, seq, nextHash](auto const &, auto const &) {
            RunSafeXamlCallback("active_gif_debounce_tick", [epoch, seq, nextHash] {
                if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq ||
                    g_activeGif.targetHash != nextHash || g_activeGif.phase != ActiveGifPhase::PendingDebounce) {
                    return;
                }
                g_activeGif.debounceTimer = nullptr;
                if (!CanPlayGifNow()) {
                    StopActiveGif(false);
                    return;
                }
#ifdef _DEBUG
                const auto thresholdMs = g_gifFocusDebounceMs;
#else
                constexpr auto thresholdMs = kDefaultGifFocusDebounceMs;
#endif
                const auto elapsedMs = std::chrono::duration_cast<std::chrono::milliseconds>(
                    std::chrono::steady_clock::now() - g_activeGif.debounceStartedAt).count();
                if (!ShouldTriggerGifDebounce(elapsedMs, thresholdMs)) {
                    // 系统时钟抖动导致提前唤醒时补齐剩余毫秒，严格保证 < 140ms 绝不发请求。
                    const auto remainMs = std::max<std::int64_t>(1, thresholdMs - elapsedMs);
                    auto retryTimer = g_panel.root.DispatcherQueue().CreateTimer();
                    retryTimer.Interval(std::chrono::milliseconds(remainMs));
                    retryTimer.IsRepeating(false);
                    retryTimer.Tick([epoch, seq, nextHash](auto const &, auto const &) {
                        RunSafeXamlCallback("active_gif_debounce_retry", [epoch, seq, nextHash] {
                            if (g_activeGif.viewEpoch != epoch || g_activeGif.loadSeq != seq ||
                                g_activeGif.targetHash != nextHash || g_activeGif.phase != ActiveGifPhase::PendingDebounce) {
                                return;
                            }
                            g_activeGif.debounceTimer = nullptr;
                            if (!CanPlayGifNow()) { StopActiveGif(false); return; }
                            const auto *row = FindCard(nextHash);
                            if (!row || !RowEligibleForGifAutoplay(*row)) { StopActiveGif(false); return; }
                            const auto reqId = SendRequest(L"cardAnimated", nextHash);
                            if (!reqId) { StopActiveGif(false); return; }
                            g_activeGif.requestId = reqId;
                            g_activeGif.phase = ActiveGifPhase::Requesting;
                            ArmActiveGifLoadTimeout(epoch, seq);
                        });
                    });
                    g_activeGif.debounceTimer = retryTimer;
                    retryTimer.Start();
                    return;
                }
                const auto *row = FindCard(nextHash);
                if (!row || !RowEligibleForGifAutoplay(*row)) {
                    StopActiveGif(false);
                    return;
                }
                const auto reqId = SendRequest(L"cardAnimated", nextHash);
                if (!reqId) {
                    StopActiveGif(false);
                    return;
                }
                g_activeGif.requestId = reqId;
                g_activeGif.phase = ActiveGifPhase::Requesting;
                // 进入 Requesting 态瞬间即武装 2500ms 全程超时守卫（覆盖 RPC + 读盘/SHA-256 + 解码 + ImageOpened）。
                ArmActiveGifLoadTimeout(epoch, seq);
            });
        });
        g_activeGif.debounceTimer = timer;
        timer.Start();
    } catch (...) {
        StopActiveGif(false);
    }
}

void NotifyGifKeyboardNavigation() noexcept {
    // 键盘方向键导航独立记录 keyboardSelectedHash 并开启指针静止抑制态，静止光标或布局重挂绝不抢焦。
    g_activeGif.keyboardSelectedHash = g_selectedHash;
    g_activeGif.keyboardSuppressesPointer = true;
    g_activeGif.pointerHash.clear();
    SyncActiveGifPlayback();
}

// 改权前严格先滤抖：仅当发生 >= 2 DIP 真实位移时解除键盘抑制并更新 pointerHash（绝不覆盖 keyboardSelectedHash）。
bool AcceptGifPointerHover(std::wstring const &hash, winrt::Windows::Foundation::Point point) noexcept {
    if (hash.empty()) return false;
    if (g_activeGif.lastPointerPoint) {
        const double dx = static_cast<double>(point.X) - static_cast<double>(g_activeGif.lastPointerPoint->X);
        const double dy = static_cast<double>(point.Y) - static_cast<double>(g_activeGif.lastPointerPoint->Y);
        const bool movedEnough = (dx * dx + dy * dy) >= 4.0;
        if (!movedEnough) {
            return false;
        }
        g_activeGif.keyboardSuppressesPointer = false;
    } else if (g_activeGif.keyboardSuppressesPointer) {
        // 键盘抑制态下首次事件仅记录坐标基线，绝不抢回焦点或覆盖键盘选中。
        g_activeGif.lastPointerPoint = point;
        return false;
    }
    g_activeGif.lastPointerPoint = point;
    g_activeGif.pointerHash = hash;
    return true;
}

void NotifyGifPointerExited(std::wstring const &hash) noexcept {
    if (hash.empty() || g_activeGif.pointerHash == hash) {
        const bool hadPointer = !g_activeGif.pointerHash.empty();
        g_activeGif.pointerHash.clear();
        // 指针离开全部卡片后，将 ListView 控件 SelectedIndex、逻辑选中与 GIF 播放目标准确回落到独立保存的 keyboardSelectedHash。
        if (hadPointer && !g_activeGif.keyboardSelectedHash.empty() &&
            g_selectedHash != g_activeGif.keyboardSelectedHash &&
            FindCard(g_activeGif.keyboardSelectedHash)) {
            const auto found = std::find(g_hashes.begin(), g_hashes.end(), g_activeGif.keyboardSelectedHash);
            if (found != g_hashes.end()) {
                const auto index = static_cast<int>(std::distance(g_hashes.begin(), found));
                if (g_panel.history && g_panel.history.SelectedIndex() != index) {
                    if (g_panel.historyScroll) g_panel.historyScroll.BringIntoViewOnFocusChange(false);
                    const bool prevUpdating = std::exchange(g_updatingHistorySelection, true);
                    g_panel.history.SelectedIndex(index);
                    g_updatingHistorySelection = prevUpdating;
                }
                UpdateSingleHistorySelection(index);
                for (std::size_t row = 0; row < g_panel.rows.size(); ++row) UpdateCardOutline(row);
                UpdateCardPreviewMotion();
                SyncActiveGifPlayback();
                return;
            }
        }
        SyncActiveGifPlayback();
    }
}

void HighlightCard(HistoryRowVisual &row, vpaste::winui::SearchTerms const &terms) {
    for (const auto &block : {row.preview, row.subtitle, row.format}) vpaste::winui::HighlightText(block, terms);
}

void HighlightCard(HistoryRowVisual &row) {
    HighlightCard(row, g_highlightTerms);
}

std::uint64_t SendCardAction(const std::wstring &operation, const std::wstring &hash,
                            const std::wstring &argument) {
    if (g_queueSelectionMode || !HistoryRowsCurrent() || !FindCard(hash)) return 0;
    g_searchSubmitRequestId = 0;
    if (operation == L"exportPrepare") {
        if (g_panel.imageExport) g_panel.imageExport->Start(hash);
        return 0;
    }
    return SendRequest(operation.c_str(), hash, false, 0, {}, {}, 0, argument);
}

vpaste::winui::CardActionRequest GuardedCardAction(CardTarget target) {
    return [target = std::move(target)](auto const &operation, auto const &hash, auto const &argument) {
        return FindCard(target) ? SendCardAction(operation, hash, argument) : 0;
    };
}

bool IsQueueOperation(const winrt::hstring &operation) {
    return operation == L"queueState" || operation == L"queueStateUpdate" ||
           operation == L"queueAdd" || operation == L"queueRemove" ||
           operation == L"queueReorder" || operation == L"queueReverse" ||
           operation == L"queueClear" || operation == L"queuePaste" ||
           operation == L"queueUndo" || operation == L"queueUndoRemove" || operation == L"queueOpen" ||
           operation == L"queueClose";
}

bool IsTagManagerOperation(const winrt::hstring &operation) {
    return operation == L"tagsList" || operation == L"tagsCreate" ||
           operation == L"tagsRename" || operation == L"tagsDelete";
}

std::uint64_t SendTagManagerRequest(const std::wstring &operation, std::int64_t tagId,
                                   const std::wstring &name) {
    g_latestTagManagerRequestId = SendRequest(operation.c_str(), {}, false, tagId, {}, name);
    return g_latestTagManagerRequestId;
}

void RefreshTags() {
    // SWR 缓存保留：首次尚未加载过标签时保持未加载态；已加载过则保留现有标签列表直至新响应覆盖，
    // 消除每次呼出主面板瞬间右键卡片闪现“正在读取标签…”的空窗期。
    g_latestTagsRequestId = SendRequest(L"tags");
    if (!g_recordTagsLoaded) g_recordTagsFailed = !g_latestTagsRequestId;
    RefreshFilters();
    g_tabOrderLoadRequest = SendRequest(L"tabOrderLoad");
}

std::uint64_t SendEditorRequest(const std::wstring &operation, winrt::Windows::Data::Json::JsonObject payload) {
    using namespace winrt::Windows::Data::Json;
    const auto callback = SnapshotRequestCallback();
    if (!callback) return 0;
    if (operation == L"recordTagAssign" && (!g_recordTagAssignmentTarget ||
        payload.GetNamedString(L"hash") != g_recordTagAssignmentTarget->hash || !FindCard(*g_recordTagAssignmentTarget))) {
        throw winrt::hresult_error(E_FAIL, Text(L"The original clipboard item is no longer available."));
    }
    const auto id = ++g_requestId;
    payload.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
    payload.Insert(L"op", JsonValue::CreateStringValue(operation));
    const auto bytes = winrt::to_string(payload.Stringify());
    if (bytes.size() > 16 * 1024) throw winrt::hresult_invalid_argument(Text(L"Request too large"));
    if (operation == L"recordTagAssign") g_cardTagRequests.insert(id);
    callback(reinterpret_cast<const std::uint8_t *>(bytes.data()), bytes.size());
    return id;
}

void RefreshFilters() { g_latestFiltersRequestId = SendRequest(L"filtersList"); }

std::wstring RecordTabId(std::int64_t id) { return L"record:" + std::to_wstring(id); }

winrt::Microsoft::UI::Xaml::Controls::SelectorBarItem DynamicTab(std::wstring const &id) {
    const auto found = std::find(g_dynamicIds.begin(), g_dynamicIds.end(), id);
    return found == g_dynamicIds.end() ? nullptr :
        g_panel.customTabs.Items().GetAt(static_cast<std::uint32_t>(std::distance(g_dynamicIds.begin(), found)));
}

winrt::Microsoft::UI::Xaml::Controls::MenuFlyout DynamicTabMenu(
    winrt::Microsoft::UI::Xaml::Controls::SelectorBarItem const &tab) {
    if (!tab) return nullptr;
    if (const auto menu = tab.Resources().TryLookup(winrt::box_value(L"VPaste.TabContextMenu")))
        return menu.try_as<winrt::Microsoft::UI::Xaml::Controls::MenuFlyout>();
    return nullptr;
}

winrt::Microsoft::UI::Xaml::FrameworkElement EditorAnchor(std::wstring const &id, std::wstring const &hash = {}) {
    if (const auto tab = DynamicTab(id); tab && tab.IsLoaded()) return tab;
    const auto item = std::find(g_hashes.begin(), g_hashes.end(), hash);
    if (!hash.empty() && item != g_hashes.end()) {
        const auto container = g_panel.history.ContainerFromIndex(static_cast<int>(std::distance(g_hashes.begin(), item)))
            .try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>();
        if (container) return container;
    }
    return g_panel.addTag;
}

std::function<void()> EditorFocusReturn(std::wstring id, std::wstring hash = {}) {
    const auto generation = ++g_editorGeneration;
    return [generation, id = std::move(id), hash = std::move(hash)] {
        if (!g_panel.root) return;
        g_panel.root.DispatcherQueue().TryEnqueue(winrt::Microsoft::UI::Dispatching::DispatcherQueuePriority::Low,
            [generation, id, hash] {
                if (generation != g_editorGeneration || NativeEditorOpen() || !g_panel.root ||
                    !PanelVisible()) return;
                // The popup can still own native focus while XAML is returning
                // to the dock. Restore its logical target without activating the HWND.
                if (const auto control = EditorAnchor(id, hash).try_as<winrt::Microsoft::UI::Xaml::Controls::Control>())
                    control.Focus(winrt::Microsoft::UI::Xaml::FocusState::Programmatic);
            });
    };
}

winrt::fire_and_forget ConfirmDeleteTab(std::wstring id);

void ShowFilterEditor(winrt::Windows::Data::Json::JsonObject draft) {
    if (!g_panel.filterEditor || g_panel.tagManagerViewActive || g_deleteConfirmationOpen) return;
    if (g_panel.recordTagEditor && g_panel.recordTagEditor->IsOpen()) return;
    if (g_panel.cardDrag && g_panel.cardDrag->Active()) return;
    const auto id = draft.GetNamedString(L"id", L"");
    if (!id.empty()) {
        const auto current = std::find_if(g_customFilters.begin(), g_customFilters.end(),
            [&](auto const &filter) { return filter.GetNamedString(L"id", L"") == id; });
        if (current == g_customFilters.end()) {
            ShowFeedback(Text(L"Filter no longer exists"), true); return;
        }
        draft = winrt::Windows::Data::Json::JsonObject::Parse(current->Stringify());
    }
    g_searchSubmitRequestId = 0;
    (void)SendRequest(L"previewDismiss");
    g_panel.filterEditor->Show(EditorAnchor(std::wstring{id}), draft, g_panel.root.RequestedTheme(),
        g_panel.root, EditorFocusReturn(std::wstring{id}));
}

void ShowRecordTagEditor(std::int64_t id = 0, const std::wstring &hash = {}) {
    if (!g_panel.recordTagEditor || g_panel.recordTagEditor->IsOpen() || g_panel.tagManagerViewActive || g_deleteConfirmationOpen ||
        (g_panel.cardDrag && g_panel.cardDrag->Active()) || (g_panel.filterEditor && g_panel.filterEditor->IsOpen())) return;
    std::wstring name;
    if (id) {
        const auto found = std::find(g_tagIds.begin(), g_tagIds.end(), id);
        if (found == g_tagIds.end()) return;
        name = g_tagNames[static_cast<std::size_t>(std::distance(g_tagIds.begin(), found))];
    }
    const auto card = hash.empty() ? nullptr : FindCard(hash);
    if (!hash.empty() && !card) return;
    const auto target = card ? std::optional{CardTarget{hash, card->recordId}} : std::nullopt;
    g_searchSubmitRequestId = 0;
    ShowAltHints(false);
    (void)SendRequest(L"previewDismiss");
    // Position from the trigger but own the flyout on a root that survives refresh.
    const auto tabId = id ? RecordTabId(id) : L"";
    const auto returnFocus = EditorFocusReturn(tabId, hash);
    const auto generation = g_editorGeneration;
    g_panel.recordTagEditor->Show(EditorAnchor(tabId, hash), id, name, hash,
        g_panel.root.RequestedTheme(), g_panel.root, [returnFocus, generation] {
            if (generation == g_editorGeneration) g_recordTagAssignmentTarget.reset();
            returnFocus();
        });
    g_recordTagAssignmentTarget = target;
}

void PopulateCardTagMenu(const winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutSubItem &tagsItem,
    const CardTarget &target, const std::vector<std::int64_t> &tagIds,
    const std::shared_ptr<bool> &createRequested, const std::function<void()> &dismiss) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    tagsItem.Items().Clear();
    const auto hint = [&](winrt::hstring const &text) {
        MenuFlyoutItem item; item.Text(text); item.IsEnabled(false); tagsItem.Items().Append(item);
    };
    if (!g_recordTagsLoaded) {
        hint(g_recordTagsFailed ? Text(L"Could not load tags") : Text(L"Loading tags…"));
        if (g_recordTagsFailed) {
            MenuFlyoutItem retry; retry.Text(Text(L"Try again"));
            retry.Click([dismiss](auto const &, auto const &) { dismiss(); RefreshTags(); });
            tagsItem.Items().Append(retry);
        }
        return;
    }
    if (g_tagIds.empty()) hint(Text(L"No tags yet"));
    std::size_t assignedCount = 0;
    for (std::size_t index = 0; index < g_tagIds.size(); ++index) {
        const auto tagId = g_tagIds[index];
        const bool assigned = std::find(tagIds.begin(), tagIds.end(), tagId) != tagIds.end();
        if (assigned) ++assignedCount;
        ToggleMenuFlyoutItem tagOption;
        tagOption.Text(winrt::hstring{g_tagNames[index]});
        tagOption.IsChecked(assigned);
        tagOption.Click([dismiss](auto const &, auto const &) { dismiss(); });
        tagOption.RegisterPropertyChangedCallback(ToggleMenuFlyoutItem::IsCheckedProperty(),
            [target, tagId, assigned](auto const &sender, auto const &) {
            const auto toggle = sender.template as<ToggleMenuFlyoutItem>();
            if (toggle.IsChecked() == assigned) return;
            // Pointer, keyboard and automation change the same checked property.
            toggle.IsChecked(assigned);
            if (!g_queueSelectionMode && HistoryRowsCurrent() && FindCard(target) &&
                !SendRequest(assigned ? L"removeTag" : L"assignTag", target.hash, false, tagId))
                ShowFeedback(Text(L"Could not send the tag change. Try again."), true);
        });
        tagsItem.Items().Append(tagOption);
    }
    if (assignedCount && assignedCount == g_tagIds.size())
        hint(Text(L"All tags are assigned"));
    MenuFlyoutItem createTag;
    createTag.Text(Text(L"Create and assign tag…"));
    vpaste::winui::SetCardMenuItemIcon(createTag, vpaste::winui::CardArtwork::Add);
    createTag.Click([createRequested, dismiss](auto const &, auto const &) {
        *createRequested = true;
        dismiss();
    });
    tagsItem.Items().Append(createTag);
    if (assignedCount) {
        tagsItem.Items().Append(MenuFlyoutSeparator{});
        MenuFlyoutItem clearTags;
        clearTags.Text(Text(L"Remove all assigned tags"));
        clearTags.Click([target, dismiss](auto const &, auto const &) {
            dismiss();
            if (!g_queueSelectionMode && HistoryRowsCurrent() && FindCard(target) && !SendRequest(L"clearTags", target.hash))
                ShowFeedback(Text(L"Could not send the tag change. Try again."), true);
        });
        tagsItem.Items().Append(clearTags);
    }
}

// Only the short tab strip is eager. History keeps its virtualized layout.
// An outer ScrollViewer owns the mixed strip, including the trailing +; an
// estimated StackLayout extent inside SelectorBar cannot position it reliably.
struct TabStripLayout : winrt::Microsoft::UI::Xaml::Controls::NonVirtualizingLayoutT<TabStripLayout> {
    winrt::Windows::Foundation::Size MeasureOverride(
        winrt::Microsoft::UI::Xaml::Controls::NonVirtualizingLayoutContext const &context,
        winrt::Windows::Foundation::Size const &available) {
        winrt::Windows::Foundation::Size desired{};
        for (auto const &child : context.Children()) {
            if (child.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Collapsed) continue;
            child.Measure({INFINITY, available.Height});
            if (desired.Width > 0) desired.Width += 8;
            desired.Width += child.DesiredSize().Width;
            desired.Height = std::max(desired.Height, child.DesiredSize().Height);
        }
        return desired;
    }
    winrt::Windows::Foundation::Size ArrangeOverride(
        winrt::Microsoft::UI::Xaml::Controls::NonVirtualizingLayoutContext const &context,
        winrt::Windows::Foundation::Size const &finalSize) {
        float x = 0;
        for (auto const &child : context.Children()) {
            if (child.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Collapsed) continue;
            const auto width = child.DesiredSize().Width;
            if (x > 0) x += 8;
            child.Arrange({x, 0, width, finalSize.Height}); x += width;
        }
        return finalSize;
    }
};

void UpdateTabDividerVisibility() {
    using namespace winrt::Microsoft::UI::Xaml;
    const bool hasDynamic = !g_dynamicIds.empty();
    if (g_panel.tabDivider) {
        g_panel.tabDivider.Visibility(hasDynamic ? Visibility::Visible : Visibility::Collapsed);
    }
    if (g_panel.filterScrollHost) {
        // 无自定义标签时折叠竖线，通过 8 DIP 左间距保持「收藏」与「+」按钮的常规节奏。
        g_panel.filterScrollHost.Margin(Thickness{hasDynamic ? 0.0 : 8.0, 0, 0, 0});
    }
}

void UpdateTabIndicatorClip(bool restrictToScrollViewport) {
    using namespace winrt::Microsoft::UI::Xaml;
    if (!g_panel.tabIndicatorHost || !g_panel.tabIndicatorHost.IsLoaded()) return;
    const float hostWidth = static_cast<float>(g_panel.tabIndicatorHost.ActualWidth());
    if (hostWidth <= 0) return;
    Media::RectangleGeometry clip;
    if (restrictToScrollViewport && g_panel.filterScrollHost && g_panel.filterScrollHost.IsLoaded()) {
        const auto scrollBounds = g_panel.filterScrollHost.TransformToVisual(g_panel.tabIndicatorHost).TransformBounds(
            {0, 0, static_cast<float>(g_panel.filterScrollHost.ActualWidth()), static_cast<float>(kHeaderHeight)});
        const float left = std::clamp(scrollBounds.X, 0.0f, hostWidth);
        const float width = std::max(0.0f, std::min(hostWidth - left, scrollBounds.Width));
        clip.Rect({left, 0, width, static_cast<float>(kHeaderHeight)});
    } else {
        clip.Rect({0, 0, hostWidth, static_cast<float>(kHeaderHeight)});
    }
    g_panel.tabIndicatorHost.Clip(clip);
}

void BringSelectedTabIntoView(winrt::Microsoft::UI::Xaml::Controls::SelectorBar const &bar) {
    if (!bar || !bar.SelectedItem() || bar.SelectedItem().Visibility() != winrt::Microsoft::UI::Xaml::Visibility::Visible) return;
    // Feedback must not wait behind an already-queued history response/layout.
    SyncTabIndicator();
    if (bar == g_panel.filter) return;
    bar.DispatcherQueue().TryEnqueue([weakBar = winrt::make_weak(bar), weakTab = winrt::make_weak(bar.SelectedItem())] {
        const auto currentBar = weakBar.get(); const auto tab = weakTab.get();
        if (!currentBar || !tab || !currentBar.IsLoaded() || currentBar.SelectedItem() != tab) return;
        try {
            currentBar.UpdateLayout();
            if (tab.IsLoaded() && tab.ActualWidth() > 0 && g_panel.filterScroll) {
                const auto bounds = tab.TransformToVisual(g_panel.filterScroll).TransformBounds(
                    {0, 0, static_cast<float>(tab.ActualWidth()), static_cast<float>(tab.ActualHeight())});
                const auto width = g_panel.filterScroll.ViewportWidth();
                const auto delta = bounds.X < 0 ? bounds.X : std::max(0.0, bounds.X + bounds.Width - width);
                if (std::abs(delta) > 0.5) g_panel.filterScroll.ChangeView(
                    winrt::box_value(std::clamp(g_panel.filterScroll.HorizontalOffset() + delta, 0.0,
                        g_panel.filterScroll.ScrollableWidth())).as<winrt::Windows::Foundation::IReference<double>>(), nullptr, nullptr, true);
            }
            SyncTabIndicator();
        } catch (winrt::hresult_error const &error) {
            std::fprintf(stderr, "WinUI category positioning failed: 0x%08X %s\n", static_cast<unsigned>(error.code()), winrt::to_string(error.message()).c_str());
            ShowFeedback(Text(L"Could not locate the selected tab"), true);
        }
    });
}

void SyncTabIndicator() {
    using namespace winrt::Microsoft::UI::Xaml;
    if (!g_panel.tabIndicator || !g_panel.tabIndicatorHost.IsLoaded() || g_updatingTagFilter || g_updatingLanguage) return;
    auto selected = g_panel.customTabs.SelectedItem();
    const bool inScroll = static_cast<bool>(selected);
    if (!selected) selected = g_panel.filter.SelectedItem();
    if (!selected || !selected.IsLoaded() || selected.Visibility() != Visibility::Visible) {
        g_panel.tabIndicator->Hide(); return;
    }
    const auto bounds = selected.TransformToVisual(g_panel.tabIndicatorHost).TransformBounds(
        {0, 0, static_cast<float>(selected.ActualWidth()), static_cast<float>(selected.ActualHeight())});
    if (bounds.Width <= 0) return;
    const auto color = g_panel.tabIndicatorHost.BorderBrush().as<Media::SolidColorBrush>().Color();
    const bool selectionChanged = g_panel.indicatorSelection.get() != selected;
    const bool animate = vpaste::winui::NativeAnimationsEnabled() && !vpaste::winui::HighContrastEnabled();
    const bool crossingToScroll = selectionChanged && animate && inScroll && !g_panel.indicatorInScroll && g_panel.indicatorSelection.get();
    if (crossingToScroll) {
        g_panel.indicatorCrossingToScroll = true;
        if (g_indicatorClipTimer) {
            g_indicatorClipTimer.Stop();
            g_indicatorClipTimer.Start();
        }
    } else if (!inScroll || (selectionChanged && !crossingToScroll)) {
        g_panel.indicatorCrossingToScroll = false;
        if (g_indicatorClipTimer) g_indicatorClipTimer.Stop();
    }
    UpdateTabIndicatorClip(inScroll && !g_panel.indicatorCrossingToScroll);
    const float scrollOffset = inScroll && g_panel.filterScroll
        ? static_cast<float>(g_panel.filterScroll.HorizontalOffset()) : 0.0f;
    g_panel.tabIndicator->Move(bounds, color, selectionChanged, animate, scrollOffset);
    g_panel.indicatorSelection = winrt::make_weak(selected);
    g_panel.indicatorInScroll = inScroll;
}

void StyleDynamicTab(winrt::Microsoft::UI::Xaml::Controls::SelectorBarItem const &tab, winrt::hstring const &name) {
    tab.Text(name); tab.FontSize(vpaste::winui::TabFontSize); tab.MinHeight(kHeaderHeight);
    tab.MinWidth(58); tab.MaxWidth(vpaste::winui::TabMaxWidth);
    tab.Padding(winrt::Microsoft::UI::Xaml::Thickness{10, 0, 10, 0});
    tab.Background(winrt::Microsoft::UI::Xaml::Media::SolidColorBrush{winrt::Windows::UI::Color{0, 0, 0, 0}});
    tab.HorizontalContentAlignment(winrt::Microsoft::UI::Xaml::HorizontalAlignment::Center);
    tab.VerticalContentAlignment(winrt::Microsoft::UI::Xaml::VerticalAlignment::Center);
    winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(tab, name);
    tab.Loaded([](auto const &sender, auto const &) {
        RunSafeXamlCallback("dynamic_tab_loaded", [&] {
            if (const auto item = sender.try_as<winrt::Microsoft::UI::Xaml::Controls::SelectorBarItem>()) {
                PrepareTabTemplate(item);
                if (g_panel.customTabs && item == g_panel.customTabs.SelectedItem()) {
                    BringSelectedTabIntoView(g_panel.customTabs);
                }
            }
        });
    });
}

void ResetTabDropOffsets() {
    for (auto const &tab : g_panel.customTabs.Items()) {
        const auto key = winrt::box_value(L"VPaste.TabDropAnimation");
        if (const auto animation = tab.Resources().TryLookup(key)) {
            tab.StopAnimation(animation.as<winrt::Microsoft::UI::Composition::ICompositionAnimationBase>());
            tab.Resources().Remove(key);
        }
        tab.TranslationTransition(nullptr);
        tab.Translation({0, 0, 0}); tab.Opacity(1);
    }
    if (g_panel.tabDropMarker) g_panel.tabDropMarker.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
}
void ClearTabDropPreview() {
    ResetTabDropOffsets();
    g_tabDrop = {};
}

void BeginTabDropPreview(std::wstring const &source) {
    ClearTabDropPreview(); g_tabDrop.source = source;
    for (auto const &tab : g_panel.customTabs.Items()) {
        g_tabDrop.bounds.push_back(tab.TransformToVisual(g_panel.customTabs).TransformBounds(
            {0, 0, static_cast<float>(tab.ActualWidth()), static_cast<float>(tab.ActualHeight())}));
        if (tab == DynamicTab(source)) tab.Opacity(0.35);
    }
}

bool PreviewTabDrop(std::wstring const &source, double x) {
    if (g_tabOrderSaveRequest || source != g_tabDrop.source || g_tabDrop.bounds.size() != g_dynamicIds.size()) return false;
    const auto found = std::find(g_dynamicIds.begin(), g_dynamicIds.end(), source);
    if (found == g_dynamicIds.end()) return false;
    const auto from = static_cast<std::size_t>(std::distance(g_dynamicIds.begin(), found));
    std::size_t to = 0;
    g_tabDrop.target.clear();
    for (std::size_t index = 0; index < g_dynamicIds.size(); ++index) {
        if (index == from) continue;
        const auto &rect = g_tabDrop.bounds[index];
        g_tabDrop.target = g_dynamicIds[index];
        g_tabDrop.before = x < rect.X + rect.Width / 2;
        if (g_tabDrop.before) break;
        ++to;
    }
    const auto width = g_tabDrop.bounds[from].Width + 8; // TabStripLayout spacing
    const bool animate = vpaste::winui::NativeAnimationsEnabled();
    for (std::size_t index = 0; index < g_dynamicIds.size(); ++index) {
        const auto tab = g_panel.customTabs.Items().GetAt(static_cast<std::uint32_t>(index));
        if (index == from) tab.Opacity(0.35);
        const auto shift = from < to && index > from && index <= to ? -width
            : from > to && index >= to && index < from ? width : 0;
        if (tab.Translation().x == shift) continue;
        const auto start = tab.Translation();
        const auto key = winrt::box_value(L"VPaste.TabDropAnimation");
        if (const auto previous = tab.Resources().TryLookup(key)) {
            tab.StopAnimation(previous.as<winrt::Microsoft::UI::Composition::ICompositionAnimationBase>());
            tab.Resources().Remove(key);
        }
        tab.Translation({shift, 0, 0});
        if (animate) {
            const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
            const auto animation = compositor.CreateVector3KeyFrameAnimation();
            animation.Target(L"Translation"); animation.InsertKeyFrame(0, start); animation.InsertKeyFrame(1, {shift, 0, 0});
            animation.Duration(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
                std::chrono::duration<double>{vpaste::winui::CachedMotionTiming().durationFast}));
            tab.StartAnimation(animation); tab.Resources().Insert(key, animation);
        }
    }
    const auto &rect = g_tabDrop.bounds[to];
    const auto start = rect.X + (to > from ? rect.Width - g_tabDrop.bounds[from].Width : 0);
    const auto point = g_panel.customTabs.TransformToVisual(g_panel.filterScroll).TransformPoint({start, 0});
    g_panel.tabDropMarker.Translation({point.X, 0, 0});
    g_panel.tabDropMarker.Visibility(to != from && point.X >= 0 && point.X < g_panel.filterScroll.ActualWidth()
        ? winrt::Microsoft::UI::Xaml::Visibility::Visible : winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
    if (to == from) g_tabDrop.target.clear();
    return true;
}

void SaveTabDrop(std::wstring const &source, std::wstring const &target, std::optional<bool> before = std::nullopt) {
    using namespace winrt::Windows::Data::Json;
    if (g_tabOrderSaveRequest || source == target || !DynamicTab(source) || !DynamicTab(target)) return;
    const auto sourceIndex = std::find(g_dynamicIds.begin(), g_dynamicIds.end(), source);
    const auto targetIndex = std::find(g_dynamicIds.begin(), g_dynamicIds.end(), target);
    if (sourceIndex == g_dynamicIds.end() || targetIndex == g_dynamicIds.end()) return;
    JsonObject payload;
    payload.Insert(L"sourceId", JsonValue::CreateStringValue(source));
    payload.Insert(L"targetId", JsonValue::CreateStringValue(target));
    payload.Insert(L"before", JsonValue::CreateBooleanValue(before.value_or(sourceIndex > targetIndex)));
    try { g_tabOrderSaveRequest = SendEditorRequest(L"tabOrderSave", payload); }
    catch (winrt::hresult_error const &error) { ShowFeedback(error.message(), true); }
}

void RebuildDynamicTabs() {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Windows::Data::Json;
    if (!g_panel.customTabs) return;
    const auto &filters = g_tutorialPreviewFilters ? *g_tutorialPreviewFilters : g_customFilters;
    const auto updating = std::exchange(g_updatingTagFilter, true);
    std::vector<std::pair<std::wstring, SelectorBarItem>> existing;
    for (std::uint32_t i = 0; i < std::min<std::size_t>(g_dynamicIds.size(), g_panel.customTabs.Items().Size()); ++i)
        existing.emplace_back(g_dynamicIds[i], g_panel.customTabs.Items().GetAt(i));
    std::vector<std::wstring> available;
    for (auto const &filter : filters) available.push_back(std::wstring{filter.GetNamedString(L"id")});
    for (auto id : g_tagIds) available.push_back(RecordTabId(id));
    g_dynamicIds.clear();
    for (auto const &id : g_tabOrder) if (std::find(available.begin(), available.end(), id) != available.end() &&
        std::find(g_dynamicIds.begin(), g_dynamicIds.end(), id) == g_dynamicIds.end()) g_dynamicIds.push_back(id);
    for (auto const &id : available) if (std::find(g_dynamicIds.begin(), g_dynamicIds.end(), id) == g_dynamicIds.end()) g_dynamicIds.push_back(id);
    JsonArray signature;
    signature.Append(JsonValue::CreateNumberValue(vpaste::winui::languageRevision));
    for (auto const &id : g_dynamicIds) {
        signature.Append(JsonValue::CreateStringValue(id));
        const auto filter = std::find_if(filters.begin(), filters.end(),
            [&](auto const &draft) { return std::wstring{draft.GetNamedString(L"id")} == id; });
        if (filter != filters.end()) signature.Append(*filter);
        else {
            const auto index = std::find_if(g_tagIds.begin(), g_tagIds.end(), [&](auto value) { return RecordTabId(value) == id; }) - g_tagIds.begin();
            signature.Append(JsonValue::CreateStringValue(g_tagNames[index]));
        }
    }
    if (g_renderedDynamicTabs == signature.Stringify()) {
        g_panel.customTabs.SelectedItem(DynamicTab(!g_selectedFilterId.empty() ? g_selectedFilterId : RecordTabId(g_selectedTagId)));
        g_updatingTagFilter = updating;
        BringSelectedTabIntoView(g_panel.customTabs);
        return;
    }
    ClearTabDropPreview();
    g_renderedDynamicTabs = signature.Stringify();
    std::uint32_t destination = 0;
    for (auto const &id : g_dynamicIds) {
        SelectorBarItem tab;
        MenuFlyout menu;
        // 与卡片右键菜单统一 MenuFlyoutPresenter 样式规范，并保留内嵌向下展开防光标转圈保护。
        menu.MenuFlyoutPresenterStyle(Application::Current().Resources().Lookup(
            winrt::box_value(L"VPaste.CompactMenuPresenter")).as<Style>());
        // 标签菜单仅有 2 项（~84 DIP），主面板内嵌向下展开可彻底避免创建独立 PopupWindowSiteBridge 顶层弹窗，
        // 消除 WinUI 3 #12516/#8829 静止光标持续转圈并对齐 React WebView 展开方向。
        menu.ShouldConstrainToRootBounds(true);
        menu.Placement(Controls::Primitives::FlyoutPlacementMode::BottomEdgeAlignedLeft);
        menu.Opening([](auto const &, auto const &) { BeginGifMenuBlock(); });
        menu.Opened([](auto const &, auto const &) { g_searchSubmitRequestId = 0; CancelHoverPreview(); });
        menu.Closed([](auto const &, auto const &) { EndGifMenuBlock(); });
        vpaste::winui::BindContentFlyoutPrivacy(menu);
        MenuFlyoutItem edit, remove;
        vpaste::winui::SetCardMenuItemIcon(edit, vpaste::winui::CardArtwork::Edit);
        vpaste::winui::SetCardMenuItemIcon(remove, vpaste::winui::CardArtwork::Delete);
        const auto filter = std::find_if(filters.begin(), filters.end(),
            [&](auto const &draft) { return std::wstring{draft.GetNamedString(L"id")} == id; });
        const auto contentKey = winrt::to_hstring(vpaste::winui::languageRevision) + L":" + (filter != filters.end()
            ? filter->Stringify() : winrt::hstring{g_tagNames[std::find_if(g_tagIds.begin(), g_tagIds.end(),
                [&](auto tagId) { return RecordTabId(tagId) == id; }) - g_tagIds.begin()]});
        const auto old = std::find_if(existing.begin(), existing.end(), [&](auto const &entry) { return entry.first == id; });
        if (old != existing.end() && winrt::unbox_value_or<winrt::hstring>(old->second.Tag(), L"") == contentKey) {
            tab = old->second;
            std::uint32_t position = 0;
            if (g_panel.customTabs.Items().IndexOf(tab, position) && position != destination) {
                g_panel.customTabs.Items().RemoveAt(position);
                g_panel.customTabs.Items().InsertAt(destination, tab);
            }
            ++destination;
            continue;
        }
        tab.Tag(winrt::box_value(contentKey));
        if (filter != filters.end()) {
            const auto draft = *filter;
            StyleDynamicTab(tab, draft.GetNamedString(L"name"));
            edit.Text(Text(L"Edit filter")); remove.Text(Text(L"Delete filter"));
            edit.Click([draft](auto const &, auto const &) { ShowFilterEditor(draft); });
            remove.Click([draft](auto const &, auto const &) { (void)ConfirmDeleteTab(std::wstring{draft.GetNamedString(L"id")}); });
            tab.DoubleTapped([draft](auto const &, auto const &args) { ShowFilterEditor(draft); args.Handled(true); });
        } else {
            const auto index = std::find_if(g_tagIds.begin(), g_tagIds.end(), [&](auto tagId) { return RecordTabId(tagId) == id; }) - g_tagIds.begin();
            const auto tagId = g_tagIds[index];
            StyleDynamicTab(tab, winrt::hstring{g_tagNames[index]});
            edit.Text(Text(L"Edit tag")); remove.Text(Text(L"Delete tag…"));
            edit.Click([tagId](auto const &, auto const &) { ShowRecordTagEditor(tagId); });
            remove.Click([tagId](auto const &, auto const &) { (void)ConfirmDeleteTab(RecordTabId(tagId)); });
            tab.DoubleTapped([tagId](auto const &, auto const &args) { ShowRecordTagEditor(tagId); args.Handled(true); });
        }
        MenuFlyoutSeparator tabDivider;
        vpaste::winui::ApplyStyle(tabDivider, L"VPaste.CardMenuSeparator");
        menu.Items().Append(edit); menu.Items().Append(tabDivider); menu.Items().Append(remove);
        vpaste::winui::BindMenuOpeningFocus(menu, g_panel.menuInput);
        // 菜单归属 tab.Resources()，统一走 ContextRequested + FlyoutShowOptions，不与 ContextFlyout 混用。
        tab.Resources().Insert(winrt::box_value(L"VPaste.TabContextMenu"), menu);
        tab.ContextRequested([weakMenu = winrt::make_weak(menu)](auto const &sender,
            winrt::Microsoft::UI::Xaml::Input::ContextRequestedEventArgs const &args) {
            const auto target = sender.template try_as<FrameworkElement>();
            const auto popup = weakMenu.get();
            if (!target || !popup) return;
            Controls::Primitives::FlyoutShowOptions options;
            options.Placement(Controls::Primitives::FlyoutPlacementMode::BottomEdgeAlignedLeft);
            options.ShowMode(Controls::Primitives::FlyoutShowMode::Standard);
            winrt::Windows::Foundation::Point point{};
            if (args.TryGetPosition(target, point)) {
                options.Position(winrt::box_value(point)
                    .as<winrt::Windows::Foundation::IReference<winrt::Windows::Foundation::Point>>());
                options.ExclusionRect(winrt::box_value(
                    winrt::Windows::Foundation::Rect{point.X - 6.0f, point.Y - 6.0f, 12.0f, 12.0f})
                    .as<winrt::Windows::Foundation::IReference<winrt::Windows::Foundation::Rect>>());
            }
            popup.ShowAt(target, options);
            args.Handled(true);
        });
        tab.CanDrag(true);
        tab.DragStarting([id](auto const &, auto const &args) {
            if (g_tabOrderSaveRequest || NativeEditorOpen()) { args.Cancel(true); return; }
            args.Data().Properties().Insert(L"com.vpaste.native-tab", winrt::box_value(id));
            args.Data().RequestedOperation(winrt::Windows::ApplicationModel::DataTransfer::DataPackageOperation::Move);
            CancelHoverPreview(); BeginTabDropPreview(id); (void)SendRequest(L"dragBegin");
        });
        tab.DropCompleted([](auto const &, auto const &) {
            ClearTabDropPreview(); (void)SendRequest(L"dragEnd");
        });
        g_panel.customTabs.Items().InsertAt(destination++, tab);
    }
    while (g_panel.customTabs.Items().Size() > destination) g_panel.customTabs.Items().RemoveAtEnd();
    g_panel.customTabs.SelectedItem(DynamicTab(!g_selectedFilterId.empty() ? g_selectedFilterId : RecordTabId(g_selectedTagId)));
    g_panel.customTabs.Visibility(g_dynamicIds.empty() ? Visibility::Collapsed : Visibility::Visible);
    UpdateTabDividerVisibility();
    g_updatingTagFilter = updating;
    BringSelectedTabIntoView(g_panel.customTabs);
    UpdateFilterEdgeFades();
}

std::vector<winrt::Windows::Data::Json::JsonObject> FilterObjects(
    winrt::Windows::Data::Json::JsonArray const &items) {
    using namespace winrt::Windows::Data::Json;
    std::vector<JsonObject> filters;
    for (auto const &value : items) {
        if (value.ValueType() != JsonValueType::Object) continue;
        auto draft = value.GetObject();
        const auto id = draft.GetNamedValue(L"id", nullptr), name = draft.GetNamedValue(L"name", nullptr);
        if (id && id.ValueType() == JsonValueType::String && !id.GetString().empty() &&
            name && name.ValueType() == JsonValueType::String) filters.push_back(draft);
    }
    return filters;
}

void ApplyFilters(const winrt::Windows::Data::Json::JsonArray &items) {
    winrt::hstring previousActiveFilter;
    if (!g_selectedFilterId.empty()) {
        const auto oldFound = std::find_if(g_customFilters.begin(), g_customFilters.end(),
            [](auto const &draft) { return std::wstring{draft.GetNamedString(L"id")} == g_selectedFilterId; });
        if (oldFound != g_customFilters.end()) {
            const auto filterObj = oldFound->GetNamedValue(L"filter", nullptr);
            previousActiveFilter = filterObj ? filterObj.Stringify() : L"";
        }
    }
    g_customFilters = FilterObjects(items);
    bool selectionImpacted = false;
    if (!g_selectedFilterId.empty()) {
        const auto newFound = std::find_if(g_customFilters.begin(), g_customFilters.end(),
            [](auto const &draft) { return std::wstring{draft.GetNamedString(L"id")} == g_selectedFilterId; });
        if (newFound == g_customFilters.end()) {
            g_selectedFilterId.clear();
            selectionImpacted = true;
            if (!g_selectedTagId) {
                const auto updatingLanguage = g_updatingLanguage; g_updatingLanguage = true;
                g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
                g_updatingLanguage = updatingLanguage;
            }
        } else {
            const auto filterObj = newFound->GetNamedValue(L"filter", nullptr);
            const auto nextActiveFilter = filterObj ? filterObj.Stringify() : winrt::hstring{};
            selectionImpacted = nextActiveFilter != previousActiveFilter;
        }
    }
    RebuildDynamicTabs();
    // 仅当当前激活筛选条件变更/被删除，或尚未拉取首次历史数据时才请求查询，避免启动连发重复 query。
    if (selectionImpacted && g_selectedFilterId.empty()) g_historyView.removedTabFallback = CurrentHistoryQuery();
    if (selectionImpacted || g_latestQueryId == 0) RequestHistory();
}

bool RebuildTagFilter() {
    if (!g_panel.tagFilter) return false;
    g_updatingTagFilter = true;
    g_panel.tagFilter.Items().Clear();
    g_panel.tagFilter.Items().Append(winrt::box_value(Text(L"All tags")));
    int selectedIndex = 0;
    std::wstring selectedName;
    for (std::size_t index = 0; index < g_tagNames.size(); ++index) {
        g_panel.tagFilter.Items().Append(winrt::box_value(g_tagNames[index]));
        if (g_tagIds[index] == g_selectedTagId) {
            selectedIndex = static_cast<int>(index + 1);
            selectedName = g_tagNames[index];
        }
    }
    const bool selectedTagRemoved = g_selectedTagId != 0 && selectedIndex == 0;
    const bool selectedTagRenamed = !selectedName.empty() && selectedName != g_selectedTagName;
    if (selectedTagRemoved) {
        g_selectedTagId = 0;
        g_selectedTagName.clear();
        if (!g_panel.filter.SelectedItem() && g_selectedFilterId.empty()) {
            const auto wasUpdating = g_updatingLanguage;
            g_updatingLanguage = true;
            g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
            g_updatingLanguage = wasUpdating;
        }
    } else if (!selectedName.empty()) {
        g_selectedTagName = std::move(selectedName);
    }
    g_panel.tagFilter.SelectedIndex(selectedIndex);
    RebuildDynamicTabs();
    g_updatingTagFilter = false;
    const bool selectionChanged = selectedTagRemoved || selectedTagRenamed;
    if (selectedTagRemoved) g_historyView.removedTabFallback = CurrentHistoryQuery();
    if (selectionChanged) RequestHistory();
    return selectionChanged;
}

void FailHistoryQuery(winrt::hstring const &message) {
    RetireHistoryQuery();
    g_historyFailed = true;
    g_hasMore = false;
    g_panel.more.IsEnabled(false);
    g_panel.staleHistory.Message(message);
    UpdateHistoryState();
}

void RequestHistory(bool preserveSearchSubmit, bool removalRefresh) {
    StopActiveGif(true);
    if (!preserveSearchSubmit) g_searchSubmitRequestId = 0;
    if (g_searchComposing) return;
    if (g_panel.cardDrag && g_panel.cardDrag->Active()) {
        g_historyRefreshAfterDrag = true;
        return;
    }
    // This request already includes the current text, even when a tab click
    // arrives before its search debounce. Do not query the same view twice.
    if (g_searchTimer && g_searchTimer.IsRunning()) g_searchTimer.Stop();
    auto query = CurrentHistoryQuery();
    if (g_historyView.removedTabFallback && *g_historyView.removedTabFallback != query)
        g_historyView.removedTabFallback.reset();
    if (query != g_historyView.requestedQuery) {
        ++g_linkPreviewView;
        RetireHistoryQuery();
    }
    g_historyView.requestedQuery = std::move(query);
#ifdef _DEBUG
    g_queryStarted = std::chrono::steady_clock::now();
#endif
    const auto sent = SendRequest(L"query");
    if (!sent) {
        // 严禁写入搜索关键词，仅记录发送失败事件用于排障。
        LogWinUiError("send_history_query", E_FAIL, "SendRequest(query) returned 0");
        // A failed dispatch has no reply to retire the pending Enter.
        FailHistoryQuery(Text(L"Could not send the query. Shorten the search text or try again."));
        return;
    }
    g_historyLoading = true;
    g_historyFailed = false;
    g_historyView.pageFailed = false;
    g_historyView.lastAutoCursor.reset();
    g_latestQueryId = sent;
    g_historyRemovalRefreshId = removalRefresh && !g_historyView.resetOnShow && HistoryRowsMatchSearch() ? sent : 0;
    if (preserveSearchSubmit && g_searchSubmitRequestId != 0)
        g_searchSubmitRequestId = g_latestQueryId;
#ifdef _DEBUG
    std::fprintf(stderr, "WinUI query dispatch: id=%llu callbackMs=%.2f\n", static_cast<unsigned long long>(g_latestQueryId),
        std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - g_queryStarted).count());
#endif
    g_latestHistoryRequestId = g_latestQueryId;
    g_nextPinned = false;
    g_nextPinnedAt = 0;
    g_nextId = 0;
    g_nextTime = 0;
    g_hasMore = false;
    g_panel.more.IsEnabled(false);
    UpdateHistoryState();
}

void AnimateResultBatch(winrt::Microsoft::UI::Xaml::FrameworkElement const &frame,
                        std::size_t index) {
    const auto pending = winrt::box_value(L"VPaste.ResultBatchIndex");
    const auto hooked = winrt::box_value(L"VPaste.ResultBatchHooked");
    if (frame.IsLoaded()) { vpaste::winui::AnimateResultItem(frame, index); return; }
    frame.Resources().Insert(pending, winrt::box_value(static_cast<std::uint32_t>(index)));
    if (frame.Resources().HasKey(hooked)) return;
    frame.Resources().Insert(hooked, winrt::box_value(true));
    frame.Loaded([pending](auto const &sender, auto const &) {
        const auto item = sender.template as<winrt::Microsoft::UI::Xaml::FrameworkElement>();
        if (!item.Resources().HasKey(pending)) return;
        const auto index = winrt::unbox_value<std::uint32_t>(item.Resources().Lookup(pending));
        item.Resources().Remove(pending);
        vpaste::winui::AnimateResultItem(item, index);
    });
}
void RequestMoreHistory(bool automatic = false) {
    if (g_panel.cardDrag && g_panel.cardDrag->Active()) {
        g_historyRefreshAfterDrag = true;
        return;
    }
    if (g_historyView.projectionDirty) {
        // 控件树处于脏投影态：严禁按旧游标继续追加 queryMore 造成重复卡片，强制转为全量重建。
        if (!automatic && !g_historyLoading && !HistoryRemovalRefreshPending()) {
            g_historyView.pageFailed = false;
            g_historyView.lastAutoCursor.reset();
            RequestHistory();
        }
        return;
    }
    if (g_hasMore && !g_historyLoading && !HistoryRemovalRefreshPending() && HistoryRowsCurrent()) {
        const auto cursor = std::tuple{g_nextPinned, g_nextPinnedAt, g_nextTime, g_nextId};
        if (automatic && cursor == std::tuple<bool, std::uint64_t, std::uint64_t, std::uint64_t>{false, 0, 0, 0}) return;
        if (automatic && (g_historyView.pageFailed || g_historyView.lastAutoCursor == cursor)) return;
        if (automatic) g_historyView.lastAutoCursor = cursor;
        else { g_historyView.pageFailed = false; g_historyView.lastAutoCursor.reset(); }
        const auto sent = SendRequest(L"queryMore");
        if (!sent) {
            g_historyLoading = false;
            g_historyView.pageFailed = true;
            g_historyView.lastAutoCursor.reset();
            g_panel.more.IsEnabled(g_hasMore);
            UpdateHistoryState();
            ShowFeedback(Text(L"Could not load more items; try again"), true);
            return;
        }
        g_historyLoading = true;
        g_panel.more.IsEnabled(false);
        g_latestHistoryRequestId = sent;
        UpdateHistoryState();
    }
}

double HistoryOffset() {
    return g_historyView.restore ? g_historyView.restore->offset : g_panel.historyScroll && g_panel.history.IsLoaded() &&
        PanelVisible() && !g_panel.tagManagerViewActive
        ? g_panel.historyScroll.HorizontalOffset() : g_historyView.parkedOffset;
}

void QueueHistoryOffset(double offset, std::uint64_t request) {
    g_historyView.restore = HistoryViewState::Restore{offset, request};
    if (g_panel.historyScroll) g_panel.historyScroll.BringIntoViewOnFocusChange(false);
    PostMessageW(g_panel.window, kSyncHistoryViewport, 0, 0);
}

void HistoryViewportInput() {
    g_historyView.restore.reset();
    if (g_panel.historyScroll) g_panel.historyScroll.BringIntoViewOnFocusChange(true);
}

void VerifyHistoryViewportAfterRender() {
    if (g_historyVerifyToken) return;
    g_historyVerifyToken = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering([](auto const &, auto const &) noexcept {
        try {
            if (g_historyVerifyToken) {
                winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(*g_historyVerifyToken);
                g_historyVerifyToken.reset();
            }
            if (!g_historyView.restore || !g_historyView.restore->applied || !g_panel.historyScroll ||
                g_historyLoading || g_panel.tagManagerViewActive || !PanelVisible()) return;
            const auto target = vpaste::winui::ClampHistoryOffset(g_historyView.restore->offset, g_panel.historyScroll.ScrollableWidth());
            if (std::abs(g_panel.historyScroll.HorizontalOffset() - target) <= 0.5) {
                g_historyView.parkedOffset = target;
                g_historyView.restore.reset();
                MaybeLoadMoreHistory();
            } else {
                g_historyView.restore->applied = false;
                PostMessageW(g_panel.window, kSyncHistoryViewport, 0, 0);
            }
        } catch (winrt::hresult_error const &error) {
            LogWinUiError("composition_target_rendering", error.code(), winrt::to_string(error.message()));
        } catch (...) {
            LogWinUiError("composition_target_rendering", winrt::to_hresult());
        }
    });
}

template<typename T> T FindHistoryChild(winrt::Microsoft::UI::Xaml::DependencyObject const &element) {
    if (auto match = element.try_as<T>()) return match;
    const auto count = winrt::Microsoft::UI::Xaml::Media::VisualTreeHelper::GetChildrenCount(element);
    for (int i = 0; i < count; ++i) {
        if (auto match = FindHistoryChild<T>(winrt::Microsoft::UI::Xaml::Media::VisualTreeHelper::GetChild(element, i))) return match;
    }
    return nullptr;
}

void ApplyCardPresenterChrome(winrt::Microsoft::UI::Xaml::DependencyObject const &container,
                              bool contrast) {
    using namespace winrt::Microsoft::UI::Xaml::Controls::Primitives;
    using namespace winrt::Microsoft::UI::Xaml::Media;
    if (const auto item = container.try_as<winrt::Microsoft::UI::Xaml::Controls::ListViewItem>())
        item.UseSystemFocusVisuals(contrast);
    const auto presenter = FindHistoryChild<ListViewItemPresenter>(container);
    if (!presenter) return;
    if (contrast) {
        presenter.ClearValue(winrt::Microsoft::UI::Xaml::Controls::ContentPresenter::BackgroundProperty());
        presenter.ClearValue(winrt::Microsoft::UI::Xaml::Controls::ContentPresenter::BorderBrushProperty());
        presenter.ClearValue(ListViewItemPresenter::PointerOverBackgroundProperty());
        presenter.ClearValue(ListViewItemPresenter::PointerOverBorderBrushProperty());
        presenter.ClearValue(ListViewItemPresenter::PressedBackgroundProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedBackgroundProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedBorderBrushProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedPointerOverBackgroundProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedPointerOverBorderBrushProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedPressedBackgroundProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedPressedBorderBrushProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedDisabledBackgroundProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedDisabledBorderBrushProperty());
        presenter.ClearValue(ListViewItemPresenter::SelectedInnerBorderBrushProperty());
        presenter.SelectionIndicatorVisualEnabled(contrast);
        presenter.SelectionCheckMarkVisualEnabled(true);
        return;
    }
    const SolidColorBrush transparent{winrt::Windows::UI::Color{0, 0, 0, 0}};
    presenter.Background(transparent);
    presenter.BorderBrush(transparent);
    presenter.PointerOverBackground(transparent);
    presenter.PointerOverBorderBrush(transparent);
    presenter.PressedBackground(transparent);
    presenter.SelectedBackground(transparent);
    presenter.SelectedBorderBrush(transparent);
    presenter.SelectedPointerOverBackground(transparent);
    presenter.SelectedPointerOverBorderBrush(transparent);
    presenter.SelectedPressedBackground(transparent);
    presenter.SelectedPressedBorderBrush(transparent);
    presenter.SelectedDisabledBackground(transparent);
    presenter.SelectedDisabledBorderBrush(transparent);
    presenter.SelectedInnerBorderBrush(transparent);
    presenter.SelectionIndicatorVisualEnabled(contrast);
    presenter.SelectionCheckMarkVisualEnabled(true);
}

void BindHistoryScroll() {
    if (!g_panel.history || !g_panel.history.IsLoaded()) return;
    const auto scroll = FindHistoryChild<winrt::Microsoft::UI::Xaml::Controls::ScrollViewer>(g_panel.history);
    if (!scroll || scroll == g_panel.historyScroll) return;
    g_panel.historyScrollChanged.revoke();
    g_panel.historyManipulation.revoke();
    g_panel.historyScroll = scroll;
    if (g_historyView.restore) scroll.BringIntoViewOnFocusChange(false);
    g_panel.historyManipulation = scroll.DirectManipulationStarted(winrt::auto_revoke, [](auto const &, auto const &) {
        RunSafeXamlCallback("history_scroll_manipulation_started", [] {
            g_activeGif.historyScrolling = true;
            StopActiveGif(false);
            CancelHoverPreview();
            HistoryViewportInput();
        });
    });
    g_panel.historyScrollChanged = scroll.ViewChanged(winrt::auto_revoke, [](auto const &sender, auto const &args) {
        RunSafeXamlCallback("history_scroll_view_changed", [&] {
            if (g_updatingHistorySelection || !g_panel.history.IsLoaded() || !PanelVisible() ||
                g_panel.tagManagerViewActive) return;
            const auto scroller = sender.as<winrt::Microsoft::UI::Xaml::Controls::ScrollViewer>();
            const bool scrolling = args.IsIntermediate();
            g_activeGif.historyScrolling = scrolling;
            if (scrolling) {
                StopActiveGif(false);
            }
            CancelHoverPreview();
            UpdateCardPreviewMotion(!scrolling);
            if (!scrolling) {
                // 滚动停稳后重新评估当前活跃卡是否仍在真实可视区内。
                SyncActiveGifPlayback();
            }
            if (g_historyView.restore) return;
            g_historyView.parkedOffset = scroller.HorizontalOffset();
            if (!scrolling) MaybeLoadMoreHistory();
        });
    });
}

void MaybeLoadMoreHistory() {
    if (!g_panel.historyScroll || !g_panel.history.IsLoaded() || !PanelVisible() || IsIconic(g_panel.window) ||
        g_panel.tagManagerViewActive || g_deleteConfirmationOpen || g_historyView.restore ||
        (g_panel.cardDrag && g_panel.cardDrag->Active()) || NativeEditorOpen() ||
        (g_panel.imageExport && g_panel.imageExport->Active())) return;
    if (vpaste::winui::NearHistoryEnd(g_panel.historyScroll.HorizontalOffset(), g_panel.historyScroll.ScrollableWidth(),
        g_panel.historyScroll.ViewportWidth())) RequestMoreHistory(true);
}

void SyncHistoryViewport() {
    if (!g_panel.history || !g_panel.history.IsLoaded() || !PanelVisible() ||
        g_historyLoading || g_panel.tagManagerViewActive ||
        (g_panel.cardDrag && g_panel.cardDrag->Active())) return;
    BindHistoryScroll();
    if (!g_panel.historyScroll) return;
    if (g_historyView.restore) {
        if (g_historyView.restore->request != g_latestHistoryRequestId) return;
        g_panel.history.UpdateLayout();
        if (!g_historyView.restore || g_historyLoading || g_historyView.restore->request != g_latestHistoryRequestId) return;
        const auto request = g_historyView.restore->request;
        const auto offset = vpaste::winui::ClampHistoryOffset(g_historyView.restore->offset, g_panel.historyScroll.ScrollableWidth());
        g_historyView.restore->offset = offset;
        if (std::abs(g_panel.historyScroll.HorizontalOffset() - offset) <= 0.5) {
            g_historyView.restore->applied = true;
            VerifyHistoryViewportAfterRender();
            return;
        }
        g_historyView.restore->applied = true;
        g_panel.historyScroll.ChangeView(winrt::box_value(offset).as<winrt::Windows::Foundation::IReference<double>>(), nullptr, nullptr, true);
        // ChangeView can synchronously deliver ViewChanged; do not retain a
        // reference into the optional across that callback.
        if (g_historyView.restore && g_historyView.restore->request == request) VerifyHistoryViewportAfterRender();
    }
    MaybeLoadMoreHistory();
}

void RequestSelectedAction(const wchar_t *operation) {
    if (NativeEditorOpen()) return;
    if (g_panel.cardDrag && g_panel.cardDrag->Active()) return;
    const auto found = std::find(g_hashes.begin(), g_hashes.end(), g_selectedHash);
    if (g_queueSelectionMode) {
        if (g_panel.status) {
            g_panel.status.Text(Text(L"Exit queue selection mode first"));
        }
        return;
    }
    if (g_selectedHash.empty() || found == g_hashes.end()) {
        if (g_panel.status) {
            g_panel.status.Text(Text(L"Select a clipboard item first"));
        }
        return;
    }
    const auto selected = static_cast<std::size_t>(std::distance(g_hashes.begin(), found));
    if (wcscmp(operation, L"favorite") == 0) {
        if (selected < g_favorites.size()) {
            SendRequest(operation, g_hashes[selected], !g_favorites[selected]);
        }
        return;
    }
    if (wcscmp(operation, L"pin") == 0) {
        if (selected < g_pinned.size()) {
            SendRequest(operation, g_hashes[selected], !g_pinned[selected]);
        }
        return;
    }
    SendRequest(operation, g_hashes[selected]);
}

void ActivateHistoryIndex(int index, bool plainText, bool quick) {
    if (NativeEditorOpen() || !HistoryRowsCurrent()) return;
    ShowAltHints(false);
    g_searchSubmitRequestId = 0;
    if (index < 0 || static_cast<std::size_t>(index) >= g_hashes.size()) return;
    const auto item = g_panel.history.Items().GetAt(static_cast<std::uint32_t>(index));
    if (g_queueSelectionMode) {
        std::uint32_t selected = 0;
        if (g_panel.history.SelectedItems().IndexOf(item, selected)) g_panel.history.SelectedItems().RemoveAt(selected);
        else g_panel.history.SelectedItems().Append(item);
        return;
    }
    g_panel.history.SelectedIndex(index);
    if (quick) (void)SendRequest(L"quickPaste", g_hashes[index], false, 0, {}, {}, 0, std::to_wstring(index + 1));
    else (void)SendRequest(plainText ? L"pastePlain" : L"paste", g_hashes[index]);
}

void SubmitSearch(bool plainText = false, int index = 0, bool quick = false) {
    if (g_searchComposing) return;
    if (g_searchTimer.IsRunning()) RequestHistory();
    if (g_historyFailed || g_historyView.requestedQuery != CurrentHistoryQuery()) return;
    if (g_historyLoading && g_latestHistoryRequestId == g_latestQueryId) {
        g_searchSubmitRequestId = g_latestQueryId;
        g_submitSelectedHash.clear();
        g_searchSubmitIndex = index; g_searchSubmitPlain = plainText; g_searchSubmitQuick = quick;
    } else ActivateHistoryIndex(index, plainText, quick);
}

void CompletePendingSubmit(std::uint64_t id) {
    if (!id || id != g_searchSubmitRequestId) return;
    g_searchSubmitRequestId = 0;
    if (!g_submitSelectedHash.empty()) {
        const auto selected = std::find(g_hashes.begin(), g_hashes.end(), g_submitSelectedHash);
        g_submitSelectedHash.clear();
        if (selected == g_hashes.end()) return;
        g_searchSubmitIndex = static_cast<int>(std::distance(g_hashes.begin(), selected));
    }
    ActivateHistoryIndex(g_searchSubmitIndex, g_searchSubmitPlain, g_searchSubmitQuick);
}

int HistoryIndexFromSource(winrt::Windows::Foundation::IInspectable const &source) {
    using namespace winrt::Microsoft::UI::Xaml;
    auto element = source.try_as<DependencyObject>();
    while (element && element != g_panel.history) {
        if (const auto container = element.try_as<Controls::ListViewItem>())
            return g_panel.history.IndexFromContainer(container);
        element = Media::VisualTreeHelper::GetParent(element);
    }
    return -1;
}

void ToggleQueueCardPreview(std::wstring const &hash) {
    const auto card = FindCard(hash);
    if (!g_queueSelectionMode || !card || !HistoryRowsCurrent() || NativeEditorOpen() ||
        g_deleteConfirmationOpen || g_panel.tagManagerViewActive) return;
    if (const auto request = SendRequest(L"previewToggle", hash)) {
        // While a preview is open, a second toggle closes it. Keep its origin.
        if (!g_queuePreviewFocus || g_queuePreviewFocus->closed)
            g_queuePreviewFocus = QueuePreviewFocus{{hash, card->recordId}, request};
    } else if (!g_panel.reader || !g_panel.reader->HasOcrDraft()) {
        ShowFeedback(Text(L"Could not request the preview. Try again."), true);
    }
}

void ShowCardContextMenu(winrt::Microsoft::UI::Xaml::Controls::MenuFlyout const &flyout,
    winrt::Microsoft::UI::Xaml::FrameworkElement const &origin,
    std::optional<winrt::Windows::Foundation::Point> point = std::nullopt) {
    using namespace winrt::Microsoft::UI::Xaml::Controls::Primitives;
    using namespace winrt::Windows::Foundation;
    FlyoutShowOptions options;
    options.Placement(FlyoutPlacementMode::TopEdgeAlignedLeft);
    options.ShowMode(FlyoutShowMode::Standard);
    if (point) {
        options.Position(winrt::box_value(*point).as<IReference<Point>>());
        options.ExclusionRect(winrt::box_value(Rect{point->X - 8.0f, point->Y - 8.0f, 16.0f, 16.0f})
            .as<IReference<Rect>>());
    }
    flyout.ShowAt(origin, options);
}

bool OpenSelectedCardMenu(winrt::Windows::Foundation::IInspectable const &source = nullptr) {
    if (g_panel.tagManagerViewActive || g_deleteConfirmationOpen ||
        NativeEditorOpen() ||
        (g_panel.cardDrag && g_panel.cardDrag->Active())) return false;
    const auto index = g_queueSelectionMode ? HistoryIndexFromSource(source)
        : static_cast<int>(std::find(g_hashes.begin(), g_hashes.end(), g_selectedHash) - g_hashes.begin());
    if (index < 0 || static_cast<std::size_t>(index) >= g_panel.rows.size() || !HistoryRowsCurrent()) return false;
    g_searchSubmitRequestId = 0;
    auto &row = g_panel.rows[index];
    const auto flyout = EnsureCardContextMenu(row, g_hashes[index]);
    if (!flyout) return false;
    g_panel.menuInput->keyboardGesture = true;
    ShowCardContextMenu(flyout, row.surface);
    return true;
}

void RequestSelectedPreview(const wchar_t *operation, int direction = 0) {
    if (NativeEditorOpen()) return;
    if (g_queueSelectionMode || g_panel.tagManagerViewActive ||
        g_deleteConfirmationOpen || g_selectedHash.empty() ||
        std::find(g_hashes.begin(), g_hashes.end(), g_selectedHash) == g_hashes.end()) return;
    (void)SendRequest(operation, g_selectedHash, false, 0, {}, {}, direction);
}

int SelectedHistoryIndex() {
    const auto selected = std::find(g_hashes.begin(), g_hashes.end(), g_selectedHash);
    return selected == g_hashes.end() ? -1 : static_cast<int>(std::distance(g_hashes.begin(), selected));
}

void UpdateSingleHistorySelection(int index) {
    const auto previous = SelectedHistoryIndex();
    g_searchSubmitRequestId = 0;
    g_selectedHash = index >= 0 && static_cast<std::size_t>(index) < g_hashes.size()
        ? g_hashes[static_cast<std::size_t>(index)] : std::wstring{};
    const auto direction = previous < 0 ? 0 : (index > previous ? 1 : -1);
    RequestSelectedPreview(L"previewSelect", direction);
    SyncActiveGifPlayback();
}

void NavigatePreview(int direction, bool category = false) {
    if (NativeEditorOpen()) return;
    if (!g_panel.history || (g_queueSelectionMode && !category) ||
        g_panel.tagManagerViewActive || g_deleteConfirmationOpen) return;
    if (category) {
        const auto builtins = 2;
        const auto custom = static_cast<int>(g_panel.customTabs.Items().Size());
        const auto count = builtins + custom;
        if (!count) return;
        int current = std::min(FilterIndex(), builtins - 1);
        std::uint32_t index = 0;
        if (g_panel.customTabs.SelectedItem() && g_panel.customTabs.Items().IndexOf(g_panel.customTabs.SelectedItem(), index))
            current = builtins + static_cast<int>(index);
        const auto next = (current + direction + count) % count;
        if (next < builtins) g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(next));
        else g_panel.customTabs.SelectedItem(g_panel.customTabs.Items().GetAt(next - builtins));
        return;
    }
    if (g_hashes.empty()) return;
    HistoryViewportInput();
    const auto active = SelectedHistoryIndex();
    const auto current = active >= 0 ? active : g_panel.history.SelectedIndex();
    const auto next = std::clamp(current < 0 ? 0 : current + direction, 0,
                                  static_cast<int>(g_hashes.size()) - 1);
    const bool indexChanged = g_panel.history.SelectedIndex() != next;
    g_panel.history.SelectedIndex(next);
    g_panel.history.ScrollIntoView(g_panel.history.Items().GetAt(static_cast<std::uint32_t>(next)));
    if (!indexChanged || SelectedHistoryIndex() != next) {
        // 即使控件 SelectedIndex 碰巧等于 next 未触发 SelectionChanged，也强制同步逻辑选择与轮廓，防止锁死旧卡。
        UpdateSingleHistorySelection(next);
        for (std::size_t row = 0; row < g_panel.rows.size(); ++row) UpdateCardOutline(row);
        UpdateCardPreviewMotion();
    }
    NotifyGifKeyboardNavigation();
}

bool HandlePreviewKey(winrt::Windows::System::VirtualKey key, bool repeated,
                      bool control, bool shift, bool alt) {
    using winrt::Windows::System::VirtualKey;
    if (NativeEditorOpen() || g_searchComposing) return false;
    if (g_panel.cardDrag && g_panel.cardDrag->Active()) return false;
    if (g_queueSelectionMode || g_panel.tagManagerViewActive || g_deleteConfirmationOpen) return false;
    if (!control && !shift && !alt && (key == VirtualKey::Space || key == VirtualKey::Escape)) {
        if (!repeated) {
            if (key == VirtualKey::Space) RequestSelectedPreview(L"previewToggle");
            else (void)SendRequest(L"dismiss");
        }
        return true;
    }
    if (!control && !shift && !alt && (key == VirtualKey::Left || key == VirtualKey::Right)) {
        NavigatePreview(key == VirtualKey::Left ? -1 : 1);
        return true;
    }
    if (control && !alt && key == VirtualKey::Tab) {
        NavigatePreview(shift ? -1 : 1, true);
        return true;
    }
    return false;
}

void SelectBuiltinCategory(std::uint32_t index, bool refresh = true) {
    const auto languageGuard = std::exchange(g_updatingLanguage, true);
    const auto tagGuard = std::exchange(g_updatingTagFilter, true);
    g_selectedFilterId.clear(); g_selectedTagId = 0; g_selectedTagName.clear();
    g_panel.customTabs.SelectedItem(nullptr);
    g_panel.tagFilter.SelectedIndex(0);
    g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(index));
    g_updatingLanguage = languageGuard; g_updatingTagFilter = tagGuard;
    if (refresh) {
        RequestHistory();
        ScheduleHistoryFocus();
    }
}

void DeleteSelectedHistoryCard();
void UndoHistoryRemoval();
void TriggerPinChange(CardTarget const &target, bool nextPinned);

bool HandleMainKey(vpaste::winui::MainKeyInput input,
                   winrt::Windows::Foundation::IInspectable const &source = nullptr) {
    using namespace vpaste::winui;
    input.composing = input.composing || g_searchComposing;
    input.blocked = input.blocked || g_panel.tagManagerViewActive || g_deleteConfirmationOpen ||
        NativeEditorOpen() || (g_panel.cardDrag && g_panel.cardDrag->Active()) ||
        (g_panel.imageExport && g_panel.imageExport->Active());
    if (!input.blocked && !input.composing) {
        if (input.area != InputArea::Search && IsUndoShortcut(input) && g_removalUndo) {
            if (!input.repeated) UndoHistoryRemoval();
            return true;
        }
        if (!g_queueSelectionMode && input.area == InputArea::History && input.key == VK_DELETE &&
            !input.control && !input.shift && !input.alt && !input.meta) {
            if (!input.repeated) DeleteSelectedHistoryCard();
            return true;
        }
    }
    // Search dismissal has priority even after focus moves back to cards or
    // ordinary toolbar buttons. Native modal/menu ownership still wins.
    if (input.key == VK_ESCAPE && !input.control && !input.shift && !input.alt && !input.meta &&
        g_panel.search && g_panel.search.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Visible)
        input.area = InputArea::Search;
    auto result = ResolveMainKey(g_behavior, input);
    if (!input.blocked && !input.composing && input.area == InputArea::History && !g_queueSelectionMode &&
        !input.control && !input.shift && !input.alt && !input.meta && (input.key == VK_LEFT || input.key == VK_RIGHT) &&
        HistoryRowsCurrent()) {
        const auto active = SelectedHistoryIndex();
        // 从悬停选中的半露卡片继续导航，原生焦点在主动操作时才跟上。
        if (active >= 0 && active != g_panel.history.SelectedIndex())
            result.action = input.key == VK_LEFT ? MainKeyAction::PreviousCard : MainKeyAction::NextCard;
    }
    switch (result.action) {
    case MainKeyAction::None: return false;
    case MainKeyAction::Ignore: return true;
    case MainKeyAction::Dismiss: (void)SendRequest(L"dismiss"); break;
    case MainKeyAction::OpenCardMenu: return OpenSelectedCardMenu(source);
    case MainKeyAction::ShowHints: ShowAltHints(true); break;
    case MainKeyAction::FocusSearch:
        ShowSearch(); break;
    case MainKeyAction::NextCategory: NavigatePreview(1, true); break;
    case MainKeyAction::PreviousCategory: NavigatePreview(-1, true); break;
    case MainKeyAction::NextCard:
    case MainKeyAction::PreviousCard:
        if (g_queueSelectionMode) return false;
        NavigatePreview(result.action == MainKeyAction::NextCard ? 1 : -1);
        g_panel.history.UpdateLayout();
        SendMessageW(g_panel.window, kFocusHistory, 1, 0); break;
    case MainKeyAction::FirstCard:
    case MainKeyAction::LastCard:
    case MainKeyAction::NextPage:
    case MainKeyAction::PreviousPage: {
        if (g_queueSelectionMode) return false;
        BindHistoryScroll();
        const auto page = HistoryPageStep(g_panel.historyScroll ? g_panel.historyScroll.ViewportWidth() : kCardWidth, kCardWidth + 16);
        const auto distance = result.action == MainKeyAction::FirstCard ? -static_cast<int>(g_hashes.size())
            : result.action == MainKeyAction::LastCard ? static_cast<int>(g_hashes.size())
            : result.action == MainKeyAction::NextPage ? page : -page;
        NavigatePreview(distance);
        g_panel.history.UpdateLayout();
        SendMessageW(g_panel.window, kFocusHistory, 1, 0); break;
    }
    case MainKeyAction::PasteCard:
    case MainKeyAction::PastePlain: {
        const bool plainText = result.action == MainKeyAction::PastePlain;
        if (g_queueSelectionMode) {
            const auto index = HistoryIndexFromSource(source);
            if (index >= 0) ActivateHistoryIndex(index, plainText, false);
        } else if (HistoryRowsMatchSearch()) {
            const auto selected = std::find(g_hashes.begin(), g_hashes.end(), g_selectedHash);
            if (selected != g_hashes.end()) {
                SubmitSearch(plainText, static_cast<int>(std::distance(g_hashes.begin(), selected)));
                if (g_searchSubmitRequestId) g_submitSelectedHash = *selected;
            }
        }
        break;
    }
    case MainKeyAction::SearchPaste: SubmitSearch(); break;
    case MainKeyAction::SearchPastePlain: SubmitSearch(true); break;
    case MainKeyAction::QuickItem: SubmitSearch(false, result.index, true); break;
    case MainKeyAction::QuickAll: SelectBuiltinCategory(0); break;
    case MainKeyAction::QuickFavorite: SelectBuiltinCategory(1); break;
    case MainKeyAction::TogglePin:
        if (g_queueSelectionMode || !HistoryRowsCurrent() || g_selectedHash.empty()) return false;
        if (const auto *card = FindCard(g_selectedHash)) {
            TriggerPinChange(CardTarget{g_selectedHash, card->recordId}, !card->pinned);
        }
        break;
    case MainKeyAction::ClearSearch: SetSearchText(L""); break;
    case MainKeyAction::CloseSearch:
        g_panel.search.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
        PostMessageW(g_panel.window, kFocusHistory, 1, 0); break;
    }
    return true;
}

vpaste::winui::InputArea MainInputArea(winrt::Windows::Foundation::IInspectable const &source) {
    auto element = source.try_as<winrt::Microsoft::UI::Xaml::DependencyObject>();
    bool button = false;
    while (element) {
        if (element == g_panel.search) return vpaste::winui::InputArea::Search;
        if (element == g_panel.history) return button ? vpaste::winui::InputArea::Other : vpaste::winui::InputArea::History;
        if (element.try_as<winrt::Microsoft::UI::Xaml::Controls::Primitives::ButtonBase>()) button = true;
        element = winrt::Microsoft::UI::Xaml::Media::VisualTreeHelper::GetParent(element);
    }
    return vpaste::winui::InputArea::Other;
}

bool IsSearchFocus(winrt::Windows::Foundation::IInspectable const &focused) {
    return (g_panel.searchLead && focused == g_panel.searchLead) ||
        MainInputArea(focused) == vpaste::winui::InputArea::Search;
}

void UpdateSearchSurface(bool focused) {
    if (!g_panel.searchField) return;
    vpaste::winui::ApplyStyle(g_panel.searchField, focused ? L"VPaste.SearchFieldFocused"
        : g_panel.searchPointerOver ? L"VPaste.SearchFieldPointerOver" : L"VPaste.SearchField");
}

void SetSearchPointerOver(bool over) {
    g_panel.searchPointerOver = over;
    if (!g_panel.searchField || g_panel.searchField.Visibility() != winrt::Microsoft::UI::Xaml::Visibility::Visible) return;
    const auto focused = winrt::Microsoft::UI::Xaml::Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
    if (!IsSearchFocus(focused)) UpdateSearchSurface(false);
}

bool NativeControlOwnsKeys(winrt::Windows::Foundation::IInspectable const &source) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    auto element = source.try_as<winrt::Microsoft::UI::Xaml::DependencyObject>();
    bool textEditor = false, button = false;
    while (element) {
        // Route typing shortcuts through the search editor, but let its
        // built-in clear button keep native Enter/Space behavior.
        if (element == g_panel.search) return button;
        if (element.try_as<MenuFlyoutItemBase>() || element.try_as<MenuFlyoutPresenter>() ||
            element.try_as<FlyoutPresenter>() || element.try_as<ComboBox>()) return true;
        textEditor = textEditor || static_cast<bool>(element.try_as<TextBox>());
        button = button || static_cast<bool>(element.try_as<Primitives::ButtonBase>());
        element = winrt::Microsoft::UI::Xaml::Media::VisualTreeHelper::GetParent(element);
    }
    return textEditor;
}

bool PointerHistoryAllowed() {
    if (!g_panel.root || !g_panel.root.IsLoaded() || !g_panel.history || !g_panel.history.IsLoaded() ||
        !PanelVisible() || IsIconic(g_panel.window) || g_historyLoading || !HistoryRowsCurrent() ||
        (g_searchTimer && g_searchTimer.IsRunning()) || g_queueSelectionMode ||
        g_panel.tagManagerViewActive || g_deleteConfirmationOpen || NativeEditorOpen() ||
        g_activeGif.menuOpenDepth > 0 ||
        (g_panel.cardDrag && g_panel.cardDrag->Active()) ||
        (g_panel.imageExport && g_panel.imageExport->Active())) return false;
#ifdef _DEBUG
    const bool foregroundAllowed = g_allowInactiveForegroundForGifTest ||
        GetForegroundWindow() == g_panel.window || IsChild(g_panel.window, GetForegroundWindow());
#else
    const auto foreground = GetForegroundWindow();
    const bool foregroundAllowed = foreground == g_panel.window || IsChild(g_panel.window, foreground);
#endif
    return foregroundAllowed &&
        !NativeControlOwnsKeys(winrt::Microsoft::UI::Xaml::Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot()));
}

void SelectHoveredHistoryCard(std::wstring const &hash, winrt::hstring const &type, bool interactive) {
    const auto found = std::find(g_hashes.begin(), g_hashes.end(), hash);
    if (found == g_hashes.end()) return;
    const auto index = static_cast<int>(std::distance(g_hashes.begin(), found));
    using namespace winrt::Microsoft::UI::Xaml;
    const auto &frame = g_panel.rows[static_cast<std::size_t>(index)].frame;
    const auto scroll = g_panel.historyScroll;
    const auto x = scroll && frame.IsLoaded() ? frame.TransformToVisual(scroll).TransformPoint({0, 0}).X : -1;
    const bool fullyVisible = scroll && x >= -0.5 && x + frame.ActualWidth() <= scroll.ViewportWidth() + 0.5;
    if (g_selectedHash != hash) CancelHoverPreview();
    if (fullyVisible) {
        scroll.BringIntoViewOnFocusChange(false);
        if (g_panel.history.SelectedIndex() != index) g_panel.history.SelectedIndex(index);
        if (!interactive) g_panel.history.Focus(FocusState::Programmatic);
    }
    // 半露卡片只更新应用的选中态。修改 ListView 的选中项会触发其内部滚动。
    if (g_selectedHash != hash) {
        UpdateSingleHistorySelection(index);
        for (std::size_t row = 0; row < g_panel.rows.size(); ++row) UpdateCardOutline(row);
        UpdateCardPreviewMotion();
    }
    if (interactive) g_panel.hoverPreview->Leave();
    else g_panel.hoverPreview->Enter(hash, std::wstring{type});
}

void HoverHistoryCard(std::wstring const &hash, winrt::hstring const &type,
    winrt::Windows::Foundation::Point point, bool interactive, bool contact) {
    if (contact || !PointerHistoryAllowed()) {
        g_hoverPosition.reset(); g_hoverHash.clear(); CancelHoverPreview();
        NotifyGifPointerExited();
        return;
    }
    if (g_hoverPosition && g_hoverHash == hash && g_hoverPosition->X == point.X && g_hoverPosition->Y == point.Y) return;
    // 必须先验真实位移超抖动阈值（>= 2 DIP），滤抖未通过绝不提前调用 SelectHoveredHistoryCard 覆盖键盘选中。
    if (!AcceptGifPointerHover(hash, point)) return;
    g_hoverPosition = point;
    g_hoverHash = hash;
    SelectHoveredHistoryCard(hash, type, interactive);
    SyncActiveGifPlayback();
}

bool IsEditableTextItem(const winrt::hstring &type) {
    return type == L"Text" || type == L"TextFile" || type == L"Link" ||
           type == L"Color";
}

void UpdateQueueSelectionControls() {
    if (!g_panel.history || !g_panel.queueAdd || !g_panel.selectionBar) return;
    g_panel.queueAdd.Visibility(g_queueSelectionMode
        ? winrt::Microsoft::UI::Xaml::Visibility::Visible
        : winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
    g_panel.queueAdd.IsEnabled(g_queueSelectionMode && !g_queueSelectedHashes.empty() && !g_queueSelectionAdding);
    const bool enteringSelection = g_queueSelectionMode &&
        g_panel.selectionBar.Visibility() != winrt::Microsoft::UI::Xaml::Visibility::Visible;
    if (!g_queueSelectionMode) vpaste::winui::ResetFeedbackOpacity(g_panel.selectionBar);
    g_panel.selectionBar.Visibility(g_queueSelectionMode
        ? winrt::Microsoft::UI::Xaml::Visibility::Visible
        : winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
    g_panel.selectionTitle.Text(Text(L"Select items to add to the queue"));
    winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
        g_panel.selectionBar, g_panel.selectionTitle.Text());
    const auto countText = winrt::hstring{std::to_wstring(g_queueSelectedHashes.size())};
    const bool countChanged = g_panel.selectionCount.Text() != countText;
    g_panel.selectionCount.Text(countText);
    using namespace winrt::Microsoft::UI::Xaml::Automation;
    AutomationProperties::SetName(g_panel.selectionCount, countText);
    AutomationProperties::SetLiveSetting(g_panel.selectionCount, Peers::AutomationLiveSetting::Polite);
    if (g_queueSelectionMode && PanelVisible()) {
        // 多选底栏采用上浮渐入（TranslationY 12 -> 0 + Opacity 0 -> 1），且保留 ThemeShadow 的 Z 轴抬升。
        if (enteringSelection) vpaste::winui::SlideUpFadeFeedback(g_panel.selectionBar, 12.0f);
        if (countChanged) if (const auto peer = Peers::FrameworkElementAutomationPeer::FromElement(g_panel.selectionCount))
            peer.RaiseAutomationEvent(Peers::AutomationEvents::LiveRegionChanged);
    }
    g_panel.queueAdd.Content(winrt::box_value(
        winrt::hstring{vpaste::winui::FormatLabel(L"Add {count} items", L"{count}", countText)}));
    g_panel.cancelSelection.Visibility(g_queueSelectionMode
        ? winrt::Microsoft::UI::Xaml::Visibility::Visible
        : winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
    if (g_panel.queueOpen) {
        const auto targetStyleKey = g_queueViewActive ? L"AccentButtonStyle" : L"VPaste.HeaderButton";
        vpaste::winui::NameIconButton(g_panel.queueOpen, g_queueViewActive
            ? Text(L"Exit Paste Queue") : Text(L"Paste Queue"));
        const auto expected = winrt::Microsoft::UI::Xaml::Application::Current().Resources()
            .Lookup(winrt::box_value(targetStyleKey)).as<winrt::Microsoft::UI::Xaml::Style>();
        if (g_panel.queueOpen.Style() != expected) {
            g_panel.queueOpen.Style(expected);
            // Style 切换会重建 Button 的 ControlTemplate；重挂 Content 使内部 PathIcon 立即重新继承新前景色，防止退出队列后残留激活态色调。
            if (const auto content = g_panel.queueOpen.Content()) {
                g_panel.queueOpen.Content(nullptr);
                g_panel.queueOpen.Content(content);
            }
        }
    }
}

void ToggleQueueSelectionMode(bool updateStatus = true) {
    if (!g_panel.history) return;
    // 进入或切换粘贴队列多选模式时一律 0ms 立即停播全部主卡动图。
    StopActiveGif(true);
    g_searchSubmitRequestId = 0;
    g_textEditorReturnAfterQuery.reset();
    if (!g_queueSelectionMode) {
        g_queueReturnHash = g_selectedHash;
        (void)SendRequest(L"previewDismiss");
    }
    // SelectedItems is mutable only in a multi-selection mode. Clear the old
    // mode first so synchronous SelectionChanged also observes that old mode.
    if (g_panel.history.SelectionMode() ==
        winrt::Microsoft::UI::Xaml::Controls::ListViewSelectionMode::Single) {
        g_panel.history.SelectedIndex(-1);
    } else {
        g_panel.history.SelectedItems().Clear();
    }
    if (g_queuePreviewFocus && !g_queuePreviewFocus->closed) (void)SendRequest(L"previewDismiss");
    g_queuePreviewFocus.reset();
    g_queueSelectionMode = !g_queueSelectionMode;
    g_queueSelectedHashes.clear();
    g_selectedHash.clear();
    g_panel.history.SelectionMode(g_queueSelectionMode
        ? winrt::Microsoft::UI::Xaml::Controls::ListViewSelectionMode::Multiple
        : winrt::Microsoft::UI::Xaml::Controls::ListViewSelectionMode::Single);
    if (!g_queueSelectionMode) {
        // A committed Rust write may still finish, but its reply no longer
        // owns a canceled selection draft or a later selection session.
        g_queueSelectionAddRequest = 0;
        g_queueSelectionAdding = false;
        g_queueSubmittedHashes.clear();
        const auto previous = std::find(g_hashes.begin(), g_hashes.end(), g_queueReturnHash);
        const bool updating = std::exchange(g_updatingHistorySelection, true);
        g_panel.history.SelectedIndex(previous == g_hashes.end() ? -1 : static_cast<int>(std::distance(g_hashes.begin(), previous)));
        g_selectedHash = previous == g_hashes.end() ? std::wstring{} : *previous;
        g_updatingHistorySelection = updating;
        g_queueReturnHash.clear();
    }
    if (updateStatus && g_panel.status) {
        if (g_queueSelectionMode) {
            g_panel.status.Text(std::to_wstring(g_queueSelectedHashes.size()) + L" " +
                Text(L"selected"));
        } else {
            const auto suffix = g_hasMore ? L"+" : L"";
            g_panel.status.Text(std::to_wstring(g_hashes.size()) + suffix + L" " +
                Text(L"clipboard items"));
        }
    }
    UpdateQueueSelectionControls();
    ApplyRowTheme();
    SyncActiveGifPlayback();
}

void AddSelectedItemsToQueue() {
    if (!g_queueSelectionMode || g_queueSelectedHashes.empty() || g_queueSelectionAdding) return;
    g_queueSubmittedHashes = g_queueSelectedHashes;
    g_queueSelectionAddRequest = SendRequest(L"queueAdd", {}, false, 0, g_queueSubmittedHashes);
    g_queueSelectionAdding = g_queueSelectionAddRequest != 0;
    if (!g_queueSelectionAdding) {
        g_queueSubmittedHashes.clear();
        ShowFeedback(Text(L"Could not send the queue add request. Try again."), true);
    }
    UpdateQueueSelectionControls();
}

winrt::fire_and_forget ConfirmDeleteTab(std::wstring id) {
    if (g_deleteConfirmationOpen || g_tabDeleteRequest || !g_panel.root || NativeEditorOpen() ||
        (g_panel.cardDrag && g_panel.cardDrag->Active())) co_return;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace winrt::Windows::Data::Json;
    const auto filter = std::find_if(g_customFilters.begin(), g_customFilters.end(),
        [&](auto const &draft) { return draft.GetNamedString(L"id") == id; });
    const auto tag = std::find_if(g_tagIds.begin(), g_tagIds.end(),
        [&](auto tagId) { return RecordTabId(tagId) == id; });
    if (filter == g_customFilters.end() && tag == g_tagIds.end()) co_return;
    const bool record = filter == g_customFilters.end();
    const auto tagId = record ? *tag : 0;
    const std::wstring name = record ? g_tagNames[tag - g_tagIds.begin()]
        : std::wstring{filter->GetNamedString(L"name")};
    const auto focusReturn = EditorFocusReturn(id);
    g_searchSubmitRequestId = 0;
    g_deleteConfirmationOpen = true;
    ContentDialog dialog{nullptr};
    bool completed = false;
    try {
        const auto description = record
            ? vpaste::winui::FormatLabel(L"Remove tag “{name}” from all records? History records will be kept.", L"{name}", name)
            : vpaste::winui::FormatLabel(L"Delete “{name}”? History records will be kept.", L"{name}", name);
        dialog = vpaste::winui::MakeConfirmationDialog(g_panel.root,
            Text(L"Delete Tab"), winrt::hstring{description},
            Text(L"Delete"), Text(L"Cancel"));
        g_panel.deletionDialog = dialog;
        const auto result = co_await dialog.ShowAsync();
        if (g_panel.deletionDialog != dialog) co_return;
        g_panel.deletionDialog = nullptr;
        g_deleteConfirmationOpen = false;
        completed = true;
        if (result == ContentDialogResult::Primary && g_panel.root.IsLoaded()) {
            JsonObject payload;
            if (record) payload.Insert(L"tagId", JsonValue::CreateNumberValue(static_cast<double>(tagId)));
            else payload.Insert(L"tabId", JsonValue::CreateStringValue(id));
            g_tabDeleteOperation = record ? L"recordTagDelete" : L"filtersDelete";
            g_tabDeleteRequest = SendEditorRequest(g_tabDeleteOperation, payload);
            if (!g_tabDeleteRequest) ShowFeedback(Text(L"Could not delete; try again"), true);
        }
        focusReturn();
    } catch (winrt::hresult_error const &error) {
        if (!completed && g_panel.deletionDialog != dialog) co_return;
        g_panel.deletionDialog = nullptr;
        g_deleteConfirmationOpen = false;
        ShowFeedback(error.message(), true);
        focusReturn();
    }
}

bool HistoryRemovalAllowed() {
    return PanelVisible() &&
        !g_panel.tagManagerViewActive && !g_panel.onboarding && !g_deleteConfirmationOpen &&
        !NativeEditorOpen() && !g_panel.textEditor &&
        !(g_panel.reader && g_panel.reader->HasOcrDraft()) &&
        !(g_panel.cardDrag && g_panel.cardDrag->Active()) &&
        !(g_panel.imageExport && g_panel.imageExport->Active());
}

void UpdateHistoryRemovalUndo() {
    using winrt::Microsoft::UI::Xaml::Visibility;
    if (!g_panel.undoDelete) return;
    g_panel.undoDelete.Visibility(g_removalUndo ? Visibility::Visible : Visibility::Collapsed);
    g_panel.undoDelete.IsEnabled(g_removalUndo && !g_historyRemovalRequest && g_historyRemovalQueue.empty());
}

void ResetHistoryRemovalUndo() {
    if (g_historyRemovalTimer) g_historyRemovalTimer.Stop();
    g_historyRemovalRequest = g_removalUndo = 0;
    g_removalStateAfter = g_requestId;
    g_historyRemovalQueue.clear();
    g_committedHistoryRemovals.clear();
    if (g_panel.historyRemovalNotice &&
        g_panel.historyRemovalNotice.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Visible) DismissFeedback();
    UpdateHistoryRemovalUndo();
}

void ScheduleHistoryRemovalRefresh() {
    if (!g_historyRemovalRequest && g_historyRemovalQueue.empty()) {
        g_historyRemovalTimer.Stop();
        g_historyRemovalTimer.Start();
    }
}

void SendNextHistoryRemoval() {
    using namespace winrt::Windows::Data::Json;
    // 按输入顺序提交，保证撤销始终指向最后一笔成功的删除。
    while (!g_historyRemovalRequest && !g_historyRemovalQueue.empty()) {
        const auto &target = g_historyRemovalQueue.front();
        JsonObject payload;
        payload.Insert(L"hash", JsonValue::CreateStringValue(target.hash));
        payload.Insert(L"recordId", JsonValue::CreateNumberValue(static_cast<double>(target.recordId)));
        g_historyRemovalRequest = SendEditorRequest(L"delete", payload);
        if (g_historyRemovalRequest) break;
        g_historyRemovalQueue.pop_front();
        ShowFeedback(Text(L"Could not delete. Try again."), true);
    }
    UpdateHistoryRemovalUndo();
    ScheduleHistoryRemovalRefresh();
}

bool CanDeleteHistoryCards() {
    return !g_queueSelectionMode && HistoryRemovalAllowed() && HistoryRowsCurrent();
}

void RemoveHistoryRow(std::uint32_t index) {
    using namespace winrt::Microsoft::UI::Xaml;
    // 删卡前必须先停止单活跃 GIF（若指向被删行）与该行挂图计时器、撤销订阅并清零请求状态。
    if (index < g_hashes.size()) {
        const auto &removedHash = g_hashes[index];
        if (g_activeGif.targetHash == removedHash) {
            StopActiveGif(true);
        }
        if (g_activeGif.pointerHash == removedHash) g_activeGif.pointerHash.clear();
        if (g_activeGif.keyboardSelectedHash == removedHash) g_activeGif.keyboardSelectedHash.clear();
    }
    if (index < g_panel.rows.size()) {
        CancelCardBitmapLoad(g_panel.rows[index], true);
    }
    const bool selectionRemoved = g_selectedHash == g_hashes[index];
    const bool hadHistoryFocus = HistoryHasFocus();
    if (g_panel.historyScroll) g_panel.historyScroll.BringIntoViewOnFocusChange(false);
    g_updatingHistorySelection = true;
    g_hashes.erase(g_hashes.begin() + index);
    g_favorites.erase(g_favorites.begin() + index);
    g_pinned.erase(g_pinned.begin() + index);
    g_panel.cardRequested.erase(g_panel.cardRequested.begin() + index);
    g_panel.rows.erase(g_panel.rows.begin() + index);
    g_panel.history.Items().RemoveAt(index);
    if (selectionRemoved) {
        const auto next = g_hashes.empty() ? -1 : static_cast<int>(std::min<std::size_t>(index, g_hashes.size() - 1));
        g_selectedHash = next < 0 ? std::wstring{} : g_hashes[next];
        g_panel.history.SelectedIndex(next);
    }
    g_updatingHistorySelection = false;
    g_historyView.renderedItems.clear();
    for (std::size_t i = index; i < std::min<std::size_t>(9, g_panel.rows.size()); ++i) {
        const auto hint = g_panel.rows[i].shortcutHint;
        hint.Child().as<Controls::TextBlock>().Text(L"Alt+" + std::to_wstring(i + 1));
        hint.Visibility(g_altHints ? Visibility::Visible : Visibility::Collapsed);
    }
    for (std::size_t i = 0; i < g_panel.rows.size(); ++i) UpdateCardOutline(i);
    UpdateCardPreviewMotion();
    UpdateHistoryCount();
    UpdateHistoryState();
    if (hadHistoryFocus && HistoryWindowForeground() && (selectionRemoved || !HistoryHasFocus())) {
        g_panel.history.Focus(FocusState::Programmatic);
        if (!g_hashes.empty()) ScheduleHistoryFocus();
    }
    (void)SendRequest(L"previewDismiss");
}

bool QueueHistoryRemoval(std::wstring const &hash) {
    const auto card = FindCard(hash);
    if (!card) return false;
    const CardTarget target{hash, card->recordId};
    if (std::find(g_historyRemovalQueue.begin(), g_historyRemovalQueue.end(), target) != g_historyRemovalQueue.end() ||
        std::find(g_committedHistoryRemovals.begin(), g_committedHistoryRemovals.end(), target) != g_committedHistoryRemovals.end())
        return false;
    g_historyRemovalTimer.Stop();
    g_searchSubmitRequestId = 0;
    g_historyRemovalQueue.push_back(target);
    RemoveHistoryRow(static_cast<std::uint32_t>(card - g_panel.rows.data()));
    SendNextHistoryRemoval();
    return true;
}

void DeleteCard(std::wstring const &hash) {
    if (CanDeleteHistoryCards()) (void)QueueHistoryRemoval(hash);
}

void DeleteSelectedHistoryCard() {
    if (CanDeleteHistoryCards() && !g_selectedHash.empty()) (void)QueueHistoryRemoval(g_selectedHash);
}

void UndoHistoryRemoval() {
    using namespace winrt::Windows::Data::Json;
    if (!g_removalUndo || g_historyRemovalRequest || !g_historyRemovalQueue.empty() || !HistoryRemovalAllowed()) return;
    g_searchSubmitRequestId = 0;
    JsonObject payload;
    payload.Insert(L"removalUndo", JsonValue::CreateNumberValue(static_cast<double>(g_removalUndo)));
    g_historyRemovalRequest = SendEditorRequest(L"undoDelete", payload);
    if (g_historyRemovalRequest) g_historyRemovalTimer.Stop();
    else
        ShowFeedback(Text(L"Could not undo deletion. Try again."), true);
    UpdateHistoryRemovalUndo();
}

void EditSelectedItem() {
    if (g_queueSelectionMode || !HistoryRowsCurrent() || g_selectedHash.empty()) return;
    const auto found = std::find(g_hashes.begin(), g_hashes.end(), g_selectedHash);
    if (found == g_hashes.end()) return;
    const auto index = static_cast<std::size_t>(std::distance(g_hashes.begin(), found));
    if (index < g_panel.rows.size() && IsEditableTextItem(g_panel.rows[index].itemType)) {
        (void)SendRequest(L"edit", g_selectedHash);
    }
}

// 统一处理卡片星标与右键菜单的收藏切换：即时更新星标色态并播放 180ms 弹性微弹（1.0 -> 1.22 -> 1.0）。
void TriggerFavoriteChange(CardTarget const &target, bool nextFavorite) {
    if (g_queueSelectionMode || !HistoryRowsCurrent()) return;
    auto *card = FindCard(target);
    if (!card) return;
    if (!SendRequest(L"favorite", target.hash, nextFavorite)) {
        ShowFeedback(Text(L"Could not send the favorite change. Try again."), true);
        return;
    }
    card->favorite = nextFavorite;
    const auto index = static_cast<std::size_t>(card - g_panel.rows.data());
    if (index < g_favorites.size()) g_favorites[index] = nextFavorite;
    StyleFavoriteGlyph(*card, vpaste::winui::HighContrastEnabled());
    UpdateFavoriteButtonVisibility(*card);
    if (card->favoriteButton) {
        vpaste::winui::NameIconButton(card->favoriteButton,
            nextFavorite ? Text(L"Remove favorite") : Text(L"Add favorite"));
        if (const auto glyph = card->favoriteButton.Content().try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>()) {
            vpaste::winui::AnimatePulseScale(glyph, 1.22f, 0.18, vpaste::winui::FavoriteBounceResource);
        }
    }
    g_pendingFavoriteBounce = {target.hash, nextFavorite};
}

// 统一处理卡片图钉与右键/快捷键置顶切换：即时更新视觉强调与微弹动效，并在置顶后保留该卡片选中跟随。
void TriggerPinChange(CardTarget const &target, bool nextPinned) {
    if (g_queueSelectionMode || !HistoryRowsCurrent()) return;
    auto *card = FindCard(target);
    if (!card) return;
    if (!SendRequest(L"pin", target.hash, nextPinned)) {
        ShowFeedback(Text(L"Could not update pin state. Try again."), true);
        return;
    }
    card->pinned = nextPinned;
    const auto index = static_cast<std::size_t>(card - g_panel.rows.data());
    if (index < g_pinned.size()) g_pinned[index] = nextPinned;
    StylePinGlyph(*card, vpaste::winui::HighContrastEnabled());
    UpdatePinButtonVisibility(*card);
    if (card->pinButton) {
        vpaste::winui::NameIconButton(card->pinButton,
            nextPinned ? Text(L"Unpin") : Text(L"Pin"));
        if (const auto glyph = card->pinButton.Content().try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>()) {
            vpaste::winui::AnimatePulseScale(glyph, 1.22f, 0.18, vpaste::winui::PinBounceResource);
        }
    }
    g_pendingPinBounce = {target.hash, nextPinned};
    g_pendingPinSelection = target.hash;
}

winrt::Microsoft::UI::Xaml::Controls::MenuFlyout EnsureCardContextMenu(
    HistoryRowVisual &row, std::wstring const &rowHash) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using namespace vpaste::winui;
    const CardTarget target{rowHash, row.recordId};
    const auto requestCardAction = GuardedCardAction(target);
    if (row.contextMenu) {
        if (!row.contextMenu.IsOpen() && row.pendingMenuActions) {
            UpdateCardActions(row.contextMenu, row.menu,
                std::exchange(row.pendingMenuActions, nullptr), rowHash, requestCardAction);
        }
        return row.contextMenu;
    }
    const auto &type = row.itemType;
    // Build only when a card requests its menu.
    MenuFlyout flyout;
    flyout.MenuFlyoutPresenterStyle(Application::Current().Resources().Lookup(
        winrt::box_value(L"VPaste.CardMenuPresenter")).as<Style>());
    flyout.AreOpenCloseAnimationsEnabled(false);
    flyout.ShouldConstrainToRootBounds(false);
    flyout.Placement(Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft);
    vpaste::winui::BindContentFlyoutPrivacy(flyout);
    Grid shortcuts;
    const auto items = flyout.Items();
    const auto pasteItem = MakeCardShortcut(flyout, Text(L"Copy and paste"),
        CardArtwork::Paste, L"Enter", [rowHash, requestCardAction] {
            (void)requestCardAction(L"paste", rowHash, {});
        });
    shortcuts.Children().Append(pasteItem);
    const auto plainShortcut = []() -> winrt::hstring {
        if (!g_behavior.plainBinding.key) return {};
        return winrt::hstring{ShortcutLabel(g_behavior.plainShortcut)};
    };
    const auto menuExtras = AppendCardActions(flyout, shortcuts, rowHash, type, requestCardAction, plainShortcut());
    const auto pinIntent = std::make_shared<bool>(row.pinned);
    const auto pinLabel = [](bool pinned) {
        return pinned ? Text(L"Unpin") : Text(L"Pin");
    };
    const auto pinArtwork = [](bool pinned) -> CardArtwork::DualLayerGlyph const & {
        return pinned ? CardArtwork::PinOff : CardArtwork::Pin;
    };
    const auto pinItem = MakeCardShortcut(flyout, pinLabel(row.pinned), pinArtwork(row.pinned), L"P",
        [target, pinIntent] {
            TriggerPinChange(target, !*pinIntent);
        });
    shortcuts.Children().Append(pinItem);
    const auto favoriteIntent = std::make_shared<bool>(row.favorite);
    const auto favoriteLabel = [](bool favorite) {
        return favorite ? Text(L"Remove favorite") : Text(L"Add favorite");
    };
    const auto favoriteArtwork = [](bool favorite) -> CardArtwork::DualLayerGlyph const & {
        return favorite ? CardArtwork::RemoveFavorite : CardArtwork::Favorite;
    };
    const auto favoriteItem = MakeCardShortcut(flyout, favoriteLabel(row.favorite), favoriteArtwork(row.favorite), {},
        [target, favoriteIntent] {
            TriggerFavoriteChange(target, !*favoriteIntent);
        });
    shortcuts.Children().Append(favoriteItem);
    const auto deleteItem = MakeCardShortcut(flyout, Text(L"Delete record"),
        CardArtwork::Delete, L"Delete", [rowHash, target] {
            if (FindCard(target)) DeleteCard(rowHash);
        });
    shortcuts.Children().Append(deleteItem);

    MenuFlyoutSubItem tagSlot;
    tagSlot.Text(Text(L"Tags"));
    SetCardMenuSubItemIcon(tagSlot, CardArtwork::Tag);
    items.Append(tagSlot);
    if (IsEditableTextItem(type)) {
        items.Append(MakeCardMenuItem(flyout, Text(L"Edit text"),
            CardArtwork::Edit, L"F2", [rowHash, requestCardAction] {
                (void)requestCardAction(L"edit", rowHash, {});
            }));
    } else if (type == L"Image") {
        items.Append(MakeImageTextAction(flyout, rowHash, requestCardAction));
    }
    const auto previewItem = MakeCardMenuItem(flyout, Text(L"Preview"), CardArtwork::Preview, L"Space", [target] {
        if (!HistoryRowsCurrent() || !FindCard(target)) return;
        if (g_queueSelectionMode) ToggleQueueCardPreview(target.hash);
        else (void)SendCardAction(L"previewToggle", target.hash, {});
    });
    items.Append(previewItem);
    MenuFlyoutSeparator shortcutSeparator;
    ApplyStyle(shortcutSeparator, L"VPaste.CardMenuSeparator");
    items.Append(shortcutSeparator);
    items.Append(MakeCardShortcutRow(shortcuts, previewItem));

    const auto createTagRequested = std::make_shared<bool>(false);
    const auto dismissTags = [owner = winrt::make_weak(flyout)] {
        if (const auto menu = owner.get()) menu.Hide();
    };
    const auto refreshTags = [target, createTagRequested, dismissTags](MenuFlyoutSubItem const &slot) {
        if (const auto card = FindCard(target))
            PopulateCardTagMenu(slot, target, card->tagIds, createTagRequested, dismissTags);
    };
    tagSlot.PointerEntered([refreshTags](auto const &sender, auto const &) {
        refreshTags(sender.template as<MenuFlyoutSubItem>());
    });
    tagSlot.GettingFocus([refreshTags](auto const &sender, Input::GettingFocusEventArgs const &args) {
        if (args.NewFocusedElement() == sender) refreshTags(sender.template as<MenuFlyoutSubItem>());
    });
    tagSlot.PreviewKeyDown([refreshTags](auto const &sender, Input::KeyRoutedEventArgs const &args) {
        using winrt::Windows::System::VirtualKey;
        if (args.Key() == VirtualKey::Right || args.Key() == VirtualKey::Enter || args.Key() == VirtualKey::Space)
            refreshTags(sender.template as<MenuFlyoutSubItem>());
    });
    const auto keyboardMenu = std::make_shared<bool>(false);
    const auto hidden = std::make_shared<std::vector<MenuFlyoutItemBase>>();
    flyout.Opening([target, tagSlot, refreshTags, keyboardMenu, hidden, plainShortcut,
                    pinLabel, pinArtwork, pinIntent, pin = winrt::make_weak(pinItem),
                    favoriteLabel, favoriteArtwork, favoriteIntent, favorite = winrt::make_weak(favoriteItem),
                    preview = winrt::make_weak(previewItem)](auto const &sender, auto const &) {
        BeginGifMenuBlock();
        *keyboardMenu = g_panel.menuInput->keyboardGesture;
        if (auto *card = FindCard(target)) {
            const auto menu = sender.as<MenuFlyout>();
            refreshTags(tagSlot);
            if (card->pendingMenuActions)
                UpdateCardActions(menu, card->menu, std::exchange(card->pendingMenuActions, nullptr),
                    target.hash, GuardedCardAction(target));
            if (const auto button = pin.get(); button && *pinIntent != card->pinned) {
                *pinIntent = card->pinned;
                SetCardShortcutLabel(button, pinLabel(*pinIntent), L"P");
                SetCardShortcutIcon(button, pinArtwork(*pinIntent));
            }
            if (const auto button = favorite.get(); button && *favoriteIntent != card->favorite) {
                *favoriteIntent = card->favorite;
                SetCardShortcutLabel(button, favoriteLabel(*favoriteIntent));
                SetCardShortcutIcon(button, favoriteArtwork(*favoriteIntent));
            }
            if (const auto plain = card->menu.pastePlain)
                SetCardShortcutLabel(plain, Automation::AutomationProperties::GetName(plain), plainShortcut());
            if (g_queueSelectionMode) {
                const auto previewItem = preview.get();
                for (const auto &command : menu.Items()) {
                    if (command == previewItem || command.Visibility() == Visibility::Collapsed) continue;
                    hidden->push_back(command);
                    command.Visibility(Visibility::Collapsed);
                }
            } else if (HistoryRowsCurrent()) {
                const auto index = static_cast<int>(card - g_panel.rows.data());
                if (g_panel.history.SelectedIndex() != index) g_panel.history.SelectedIndex(index);
            }
        }
    });
    flyout.Opened([keyboardMenu, primary = winrt::make_weak(pasteItem.as<Control>()),
                   preview = winrt::make_weak(previewItem.as<Control>())]
                  (auto const &sender, auto const &) {
        g_searchSubmitRequestId = 0;
        CancelHoverPreview();
        if (!*keyboardMenu) return;
        const auto command = g_queueSelectionMode ? preview : primary;
        const auto popup = winrt::make_weak(sender.as<MenuFlyout>());
        g_panel.root.DispatcherQueue().TryEnqueue([command, popup] {
            const auto menu = popup.get();
            if (!menu || !menu.IsOpen()) return;
            if (const auto item = command.get(); item && item.IsLoaded()) item.Focus(FocusState::Keyboard);
        });
    });
    flyout.Closed([target, createTagRequested, keyboardMenu, hidden](auto const &, auto const &) {
        EndGifMenuBlock();
        for (const auto &command : *hidden) command.Visibility(Visibility::Visible);
        hidden->clear();
        const bool create = std::exchange(*createTagRequested, false);
        const bool keyboard = std::exchange(*keyboardMenu, false);
        if (!g_panel.root || (!create && !keyboard)) return;
        g_panel.root.DispatcherQueue().TryEnqueue([target, create] {
            const auto card = FindCard(target);
            if (!card || !PanelVisible() || NativeEditorOpen() || g_deleteConfirmationOpen ||
                (g_panel.reader && g_panel.reader->IsOcrActive())) return;
            if (create && !g_queueSelectionMode && HistoryRowsCurrent()) {
                ShowRecordTagEditor(0, target.hash);
            } else if (!create && GetForegroundWindow() == g_panel.window) {
                const auto focused = Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
                if (NativeControlOwnsKeys(focused) || MainInputArea(focused) == vpaste::winui::InputArea::Search) return;
                const auto index = static_cast<int>(card - g_panel.rows.data());
                if (const auto container = g_panel.history.ContainerFromIndex(index).try_as<Control>())
                    container.Focus(FocusState::Keyboard);
            }
        });
    });
    BindMenuOpeningFocus(flyout, g_panel.menuInput);
    row.menu = menuExtras;
    row.contextMenu = flyout;
    if (row.pendingMenuActions) {
        UpdateCardActions(flyout, row.menu, std::exchange(row.pendingMenuActions, nullptr), rowHash, requestCardAction);
    }
    return flyout;
}


winrt::hstring ItemTypeLabel(const winrt::hstring &type) {
    if (type == L"TextFile") return Text(L"Text");
    return vpaste::winui::TypeLabel(type);
}

void ReadHistoryRemovalState(winrt::Windows::Data::Json::JsonObject const &data) {
    using winrt::Windows::Data::Json::JsonValueType;
    const auto token = data.GetNamedValue(L"removalUndo", nullptr);
    g_removalUndo = token && token.ValueType() == JsonValueType::Number
        ? static_cast<std::uint64_t>(token.GetNumber()) : 0;
    UpdateHistoryRemovalUndo();
}

void ApplyResponse(const std::string &bytes) {
    bool applyingQuery = false;
    bool applyingQueryMore = false;
    const char *queryStage = "query_decode";
    try {
        using namespace winrt::Windows::Data::Json;
        const auto response = JsonObject::Parse(winrt::to_hstring(bytes));
        const auto id = static_cast<std::uint64_t>(response.GetNamedNumber(L"id", 0));
        const auto operation = response.GetNamedString(L"op", L"");
        if (operation == L"languageLabels") {
            const auto data = response.GetNamedObject(L"data");
            vpaste::winui::Translations labels;
            if (data.HasKey(L"labels") && data.GetNamedValue(L"labels").ValueType() == JsonValueType::Object) {
                for (const auto &entry : data.GetNamedObject(L"labels")) {
                    labels.emplace(entry.Key().c_str(), entry.Value().GetString().c_str());
                }
            }
            if (vpaste::winui::SetTranslations(std::move(labels)))
                SendMessageW(g_panel.window, kSetLanguage, kKeepTranslations, 0);
            return;
        }
        // Backend errors are English keys. Unlisted diagnostics pass through unchanged.
        if (response.HasKey(L"error") && response.GetNamedValue(L"error").ValueType() == JsonValueType::String)
            response.SetNamedValue(L"error", JsonValue::CreateStringValue(Text(response.GetNamedString(L"error").c_str())));
        if (operation == L"historyRemovalDiscarded") {
            const bool refresh = HistoryRemovalRefreshPending();
            ResetHistoryRemovalUndo();
            if (refresh) ScheduleHistoryRemovalRefresh();
            return;
        }
        if (operation == L"delete" || operation == L"undoDelete") {
            if (!id || id != g_historyRemovalRequest) return;
            g_historyRemovalRequest = 0;
            std::optional<CardTarget> removed;
            if (operation == L"delete" && !g_historyRemovalQueue.empty()) {
                removed = std::move(g_historyRemovalQueue.front());
                g_historyRemovalQueue.pop_front();
            }
            if (response.HasKey(L"error")) {
                ShowFeedback(response.GetNamedString(L"error"), true);
                SendNextHistoryRemoval();
                return;
            }
            const auto data = response.GetNamedObject(L"data");
            g_removalStateAfter = g_requestId;
            ReadHistoryRemovalState(data);
            if (operation == L"delete") {
                const std::wstring hash{data.GetNamedString(L"removedHash", L"")};
                if (removed) g_committedHistoryRemovals.push_back(std::move(*removed));
                if (g_queueSelectionMode) {
                    std::erase(g_queueSelectedHashes, hash);
                    UpdateQueueSelectionControls();
                }
                ShowHistoryRemovalNotice(Text(L"Record deleted"));
            } else if (data.GetNamedBoolean(L"restored", false)) {
                ShowHistoryRemovalNotice(Text(L"Record restored"));
            }
            SendNextHistoryRemoval();
            return;
        }
        if (operation == L"nativeTrayShow") {
            const auto data = response.GetNamedObject(L"data");
            if (g_panel.trayWindow) {
                g_panel.trayWindow->Show(data);
            } else {
                auto tray = std::make_unique<vpaste::winui::TrayWindow>([](vpaste::winui::TrayWindow::Action const &action) {
                    JsonObject payload;
                    payload.Insert(L"argument", JsonValue::CreateStringValue(action.name));
                    payload.Insert(L"x", JsonValue::CreateNumberValue(action.point.x));
                    payload.Insert(L"y", JsonValue::CreateNumberValue(action.point.y));
                    payload.Insert(L"paused", JsonValue::CreateBooleanValue(action.shownPaused));
                    if (action.minutes > 0) payload.Insert(L"minutes", JsonValue::CreateNumberValue(action.minutes));
                    return SendEditorRequest(L"nativeTrayAction", payload);
                });
                tray->Show(data);
                g_panel.trayWindow = std::move(tray);
            }
            return;
        }
        if (operation == L"nativeTrayState" || operation == L"nativeTrayAction") {
            if (!g_panel.trayWindow) return;
            if (operation == L"nativeTrayState") g_panel.trayWindow->Update(response.GetNamedObject(L"data"));
            else {
                const auto error = response.GetNamedString(L"error", L"");
                if (!error.empty()) std::fprintf(stderr, "WinUI tray action failed: %s\n", winrt::to_string(error).c_str());
                g_panel.trayWindow->Complete(id, error.empty());
            }
            return;
        }
        if (operation == L"nativeTutorialOpen" || operation == L"nativeTutorialState" || operation == L"nativeTutorialClose") {
            const auto data = response.GetNamedObject(L"data");
            const auto session = static_cast<std::uint64_t>(data.GetNamedNumber(L"session"));
            if (operation == L"nativeTutorialOpen") {
                SetTagManagerActive(false);
                if (g_queueViewActive) SetQueueViewActive(false);
                if (g_queueSelectionMode) ToggleQueueSelectionMode();
                if (g_panel.filterEditor) g_panel.filterEditor->Hide();
                if (g_panel.recordTagEditor) g_panel.recordTagEditor->Hide();
                g_deleteConfirmationOpen = false;
                if (const auto dialog = std::exchange(g_panel.deletionDialog, nullptr)) dialog.Hide();
                (void)SendRequest(L"previewDismiss");
                auto view = std::make_unique<vpaste::winui::OnboardingView>(data,
                    [](auto operation, auto const &payload) { return SendEditorRequest(operation, payload); });
                RemoveTutorial();
                CancelHoverPreview(); DismissFeedback(); ShowAltHints(false);
                winrt::Microsoft::UI::Xaml::Controls::Grid::SetRow(view->Root(), 1);
                g_panel.root.Children().Append(view->Root());
                g_panel.onboarding = std::move(view);
                SetTutorialInteraction(true);
            } else if (!g_panel.onboarding || session != g_panel.onboarding->Session()) {
                return;
            }
            if (operation == L"nativeTutorialClose") {
                RemoveTutorial();
                SetVisible(true, false);
                PostMessageW(g_panel.window, kFocusHistory, 0, 0);
                RefreshTags(); RequestHistory();
                return;
            }
            const auto items = data.GetNamedArray(L"items");
            if (g_panel.onboarding->Preview()) {
                g_tutorialPreviewFilters = FilterObjects(items);
                RebuildDynamicTabs();
            } else if (data.GetNamedBoolean(L"ready")) ApplyFilters(items);
            if (operation == L"nativeTutorialOpen") SetVisible(true, false);
            else g_panel.onboarding->Update(data, id);
            return;
        }
        if (operation == L"historyReset") {
            ResetHistoryRemovalUndo();
            RetireHistoryQuery();
            CancelHoverPreview();
            if (g_panel.imageExport) g_panel.imageExport->Cancel();
            for (auto const &row : g_panel.rows)
                if (const auto menu = row.contextMenu) menu.Hide();
            for (auto const &tab : g_panel.customTabs.Items())
                if (const auto menu = DynamicTabMenu(tab)) menu.Hide();
            g_searchSubmitRequestId = 0;
            ++g_editorGeneration;
            if (g_panel.filterEditor) g_panel.filterEditor->Hide();
            if (g_panel.recordTagEditor) g_panel.recordTagEditor->Hide();
            // A confirmation belongs to the dataset it was opened against,
            // even if its Primary result is already queued for continuation.
            g_deleteConfirmationOpen = false;
            if (const auto dialog = std::exchange(g_panel.deletionDialog, nullptr)) dialog.Hide();
            g_queueSelectionAddRequest = 0;
            g_queueSelectionAdding = false;
            g_queueSubmittedHashes.clear();
            g_queueSelectedHashes.clear();
            g_queueReturnHash.clear();
            g_queuePreviewFocus.reset();
            g_cardTagRequests.clear();
            g_recordTagAssignmentTarget.reset();
            g_textEditorRequestedCard.reset();
            g_textEditorOrigin.reset();
            g_textEditorRefreshAfterSave = false;
            g_textEditorReturnAfterQuery.reset();
            g_historyView.removedTabFallback.reset();
            if (g_queueSelectionMode) g_panel.history.SelectedItems().Clear();
            UpdateQueueSelectionControls();
            g_historyView.resetOnShow = true;
            if (g_panel.tagManagerViewActive && g_panel.tagManager) g_panel.tagManager->Refresh(true);
            RefreshTags();
            RefreshFilters();
            RequestHistory();
            return;
        }
        if (operation == L"clipboardItemEdited") {
            const auto data = response.GetNamedObject(L"data");
            const auto prevHash = std::wstring(data.GetNamedString(L"previousHash", L""));
            const auto newHash = std::wstring(data.GetNamedString(L"hash", L""));
            if (!prevHash.empty()) {
                if (g_textEditorOrigin && g_textEditorOrigin->hash == prevHash && !newHash.empty()) {
                    g_textEditorOrigin->hash = newHash;
                    g_textEditorRefreshAfterSave = true;
                }
                if (g_selectedHash == prevHash && !newHash.empty()) g_selectedHash = newHash;
                if (g_queueReturnHash == prevHash && !newHash.empty()) g_queueReturnHash = newHash;
                for (auto &itemHash : g_hashes) {
                    if (itemHash == prevHash && !newHash.empty()) itemHash = newHash;
                }
                bool touched = false;
                for (auto it = g_queueSelectedHashes.begin(); it != g_queueSelectedHashes.end();) {
                    if (*it == prevHash) {
                        touched = true;
                        if (newHash.empty() || std::find(g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(), newHash) != g_queueSelectedHashes.end()) {
                            it = g_queueSelectedHashes.erase(it);
                        } else {
                            *it = newHash;
                            ++it;
                        }
                    } else {
                        ++it;
                    }
                }
                if (touched) {
                    if (g_queueSelectionMode) {
                        g_panel.status.Text(std::to_wstring(g_queueSelectedHashes.size()) + L" " + Text(L"selected"));
                    }
                    UpdateQueueSelectionControls();
                    ApplyRowTheme();
                }
            }
            return;
        }
        if (operation == L"imageOcrUpdated") {
            if (!g_searchComposing &&
                std::wstring_view{SearchText()}.find_first_not_of(L" \t\r\n") != std::wstring_view::npos)
                RequestHistory(true);
            return;
        }
        if (operation == L"filtersChanged") {
            RefreshFilters();
            return;
        }
        if (operation == L"sharedPreviewVisibility") {
            const auto visible = response.GetNamedObject(L"data").GetNamedBoolean(L"visible", false);
            g_activeGif.sharedPreviewOpen = visible;
            if (visible) {
                StopActiveGif(true);
            } else {
                SyncActiveGifPlayback();
            }
            return;
        }
        if (operation == L"nativeReaderBegin" || operation == L"nativeReader" ||
            operation == L"nativeReaderHide" || operation == L"nativeReaderFocus" ||
            operation == L"nativeOcrState" || operation == L"nativeOcrImage" || operation == L"nativeOcrCopy" ||
            operation == L"nativeOcrModelProgress" || operation == L"nativeOcrEngineChanged" ||
            operation == L"nativeOcrHintDismissed" || operation == L"nativeOcrSwitchLocal" ||
            operation == L"nativeOcrCancelDownload" || operation == L"nativeOcrDismissHint") {
            if (g_queuePreviewFocus && (operation == L"nativeReaderBegin" || operation == L"nativeReaderHide")) {
                const auto generation = static_cast<std::uint64_t>(response.GetNamedObject(L"data").GetNamedNumber(L"generation"));
                if (operation == L"nativeReaderBegin" && !g_queuePreviewFocus->ready) {
                    g_queuePreviewFocus->generation = generation;
                    g_queuePreviewFocus->closed = false;
                }
                // A WebView handoff retires the native reader at the same generation.
                else if (operation == L"nativeReaderHide" && g_queuePreviewFocus->generation &&
                         generation > g_queuePreviewFocus->generation)
                    g_queuePreviewFocus->closed = true;
            }
            if (operation == L"nativeReaderBegin") {
                g_activeGif.readerOpen = true;
                StopActiveGif(true);
            } else if (operation == L"nativeReaderHide") {
                g_activeGif.readerOpen = false;
                SyncActiveGifPlayback();
            }
            if (g_panel.reader) g_panel.reader->Receive(response);
            return;
        }
        if (operation == L"nativeEditorOpen") {
            if (!g_panel.textEditor) {
                const auto failure = Text(L"Could not open the text editor. Try again.");
                if (response.HasKey(L"error")) {
                    ShowFeedback(failure, true);
                    return;
                }
                const auto data = response.GetNamedObject(L"data");
                const auto generation = static_cast<std::uint64_t>(data.GetNamedNumber(L"generation"));
                const auto error = data.GetNamedString(L"error", L"");
                if (!error.empty()) {
                    // 按具体错误码映射准确反馈，避免把超限或不支持编辑的原因吞成泛化重试提示。
                    winrt::hstring message = failure;
                    if (error == L"editor.missing") {
                        message = Text(L"The original clipboard record is no longer available.");
                    } else if (error == L"editor.tooLarge") {
                        message = Text(L"The content exceeds the supported size.");
                    } else if (error == L"editor.unsupported") {
                        message = Text(L"This item does not support text editing.");
                    } else if (error == L"editor.richUnavailable") {
                        message = Text(L"Rich text could not be fully loaded for editing. The original record is unchanged.");
                    } else {
                        message = error;
                    }
                    ShowFeedback(message, true);
                    (void)SendDocumentRequest(L"nativeEditorClose", generation, {});
                    return;
                }
                auto editor = std::make_unique<vpaste::winui::Reader>(
                    [](auto const &op, auto generation, auto const &document) {
                        return SendDocumentRequest(op.c_str(), generation, document);
                    }, g_panel.window, true);
                editor->SetAppearance(g_panel.root.RequestedTheme());
                try {
                    editor->Receive(response);
                    g_panel.textEditor = std::move(editor);
                    g_textEditorOrigin = std::exchange(g_textEditorRequestedCard, std::nullopt);
                    g_textEditorReturnAfterQuery.reset();
                } catch (...) {
                    ShowFeedback(failure, true);
                    (void)SendDocumentRequest(L"nativeEditorClose", generation, {});
                    throw;
                }
            }
            return;
        }
        if (operation == L"nativeEditorSave" || operation == L"nativeEditorRaise") {
            if (g_panel.textEditor) g_panel.textEditor->Receive(response);
            return;
        }
        if (operation == L"edit") {
            if (id != g_textEditorOpenRequest) return;
            g_textEditorOpenRequest = 0;
            // 原生编辑器会先于 edit 响应消费 g_textEditorRequestedCard；
            // 若此处仍保留请求目标且 edit 成功，说明后端打开了富文本 WebView 编辑器，需保留归位记录。
            auto requested = std::exchange(g_textEditorRequestedCard, std::nullopt);
            if (!response.HasKey(L"error") && !g_panel.textEditor && requested) {
                g_textEditorOrigin = std::move(requested);
                g_textEditorRefreshAfterSave = false;
                g_textEditorReturnAfterQuery.reset();
            }
        }
        if (operation == L"nativeEditorClosed") {
            const auto generation = static_cast<std::uint64_t>(response.GetNamedObject(L"data").GetNamedNumber(L"generation"));
            if (!g_panel.textEditor || g_panel.textEditor->Generation() != generation) return;
            g_panel.textEditor.reset();
            const auto origin = std::exchange(g_textEditorOrigin, std::nullopt);
            const bool refreshAfterSave = std::exchange(g_textEditorRefreshAfterSave, false);
            SetVisible(true, false);
            if (origin && !g_queueSelectionMode) {
                if (SelectEditorOrigin(*origin)) ApplyRowTheme();
                if (refreshAfterSave || !HistoryRowsCurrent())
                    g_textEditorReturnAfterQuery = TextEditorReturn{*origin, CurrentHistoryQuery(), g_selectedHash};
            }
            PostMessageW(g_panel.window, kFocusHistory, 0, 0);
            return;
        }
        if (operation == L"previewHover") {
            if (g_panel.hoverPreview) g_panel.hoverPreview->PreviewPointer(response.GetNamedObject(L"data").GetNamedBoolean(L"inside"));
            return;
        }
        if (operation == L"hoverPreview" || operation == L"hoverDismiss") return;
        if (g_panel.appActions && g_panel.appActions->Receive(response)) return;
        if (operation == L"captureRejected") {
            ShowFeedback(Text(L"Copied content is too large to save in history"),
                winrt::Microsoft::UI::Xaml::Controls::InfoBarSeverity::Warning);
            return;
        }
        if (operation == L"tabOrderLoad" || operation == L"tabOrderChanged" || operation == L"tabOrderSave") {
            if (operation == L"tabOrderSave") {
                if (id != g_tabOrderSaveRequest) return;
                g_tabOrderSaveRequest = 0;
                if (response.HasKey(L"error")) {
                    ShowFeedback(response.GetNamedString(L"error"), true);
                    g_tabOrderLoadRequest = SendRequest(L"tabOrderLoad");
                }
                // Successful moves publish tab-order-changed from the shared store.
                return;
            }
            if (operation == L"tabOrderLoad" && (!id || id != g_tabOrderLoadRequest)) return;
            // An event supersedes any read already in flight.
            g_tabOrderLoadRequest = 0;
            if (response.HasKey(L"error")) {
                ShowFeedback(response.GetNamedString(L"error"), true);
            } else {
                const auto data = response.GetNamedObject(L"data");
                g_tabOrder.clear();
                for (auto const &value : data.GetNamedArray(L"order")) g_tabOrder.push_back(std::wstring{value.GetString()});
                RebuildDynamicTabs();
            }
            return;
        }
        if (operation == L"editorClosed") {
            // 富文本 WebView 编辑器关闭后，与原生纯文本编辑器保持一致：恢复可见并精确定位回原记录或保存后的新 hash。
            auto origin = std::exchange(g_textEditorOrigin, std::nullopt);
            const bool refreshAfterSave = std::exchange(g_textEditorRefreshAfterSave, false);
            std::wstring returnedHash;
            if (response.HasKey(L"data") && response.GetNamedValue(L"data").ValueType() == JsonValueType::Object) {
                returnedHash = std::wstring(response.GetNamedObject(L"data").GetNamedString(L"hash", L""));
            }
            if (!returnedHash.empty()) {
                if (origin) origin->hash = returnedHash;
                else if (const auto card = FindCard(returnedHash)) origin = CardTarget{returnedHash, card->recordId};
            }
            SetVisible(true, false);
            if (origin && !g_queueSelectionMode) {
                if (SelectEditorOrigin(*origin)) ApplyRowTheme();
                if (refreshAfterSave || !HistoryRowsCurrent())
                    g_textEditorReturnAfterQuery = TextEditorReturn{*origin, CurrentHistoryQuery(), g_selectedHash};
            }
            PostMessageW(g_panel.window, kFocusHistory, 0, 0);
            return;
        }
        if (operation == L"exportPrepare" || operation == L"exportImage") {
            if (g_panel.imageExport) g_panel.imageExport->Receive(response);
            return;
        }
        if (operation == L"dragPrepare") {
            if (g_panel.cardDrag) g_panel.cardDrag->Receive(response);
            return;
        }
        if (g_tabDeleteRequest && id == g_tabDeleteRequest && operation == g_tabDeleteOperation) {
            g_tabDeleteRequest = 0;
            g_tabDeleteOperation.clear();
            if (response.HasKey(L"error")) ShowFeedback(response.GetNamedString(L"error"), true);
            else {
                if (operation == L"filtersDelete") RefreshFilters();
                else RefreshTags();
                ShowFeedback(Text(L"Tag deleted; clipboard items kept"));
            }
            return;
        }
        if (operation == L"filterSources" || operation == L"filtersSave" || operation == L"filtersDelete") {
            if (g_panel.filterEditor) g_panel.filterEditor->Receive(response);
            // Closing a flyout cannot cancel an already committed Rust write.
            // Query the authoritative list even when that editor session ended.
            if (operation != L"filterSources" && !response.HasKey(L"error")) RefreshFilters();
            return;
        }
        if (operation == L"recordTagCreate" || operation == L"recordTagRename" ||
            operation == L"recordTagDelete" || operation == L"recordTagAssign") {
            if (operation == L"recordTagAssign" && !g_cardTagRequests.erase(id)) return;
            if (g_panel.recordTagEditor) g_panel.recordTagEditor->Receive(response);
            if (operation == L"recordTagAssign" && !response.HasKey(L"error")) RequestHistory(true);
            return;
        }
        if (operation == L"filtersList") {
            if (id < g_latestFiltersRequestId) return;
            if (response.HasKey(L"error")) ShowFeedback(response.GetNamedString(L"error"), true);
            else ApplyFilters(response.GetNamedObject(L"data").GetNamedArray(L"items"));
            return;
        }
        if ((operation == L"query" || operation == L"queryMore") &&
            g_panel.cardDrag && g_panel.cardDrag->Active()) {
            g_historyRefreshAfterDrag = true;
            return;
        }
        if (operation == L"previewNavigation") {
            if (g_queueSelectionMode) return;
            const auto data = response.GetNamedObject(L"data");
            const auto source = static_cast<std::uint64_t>(data.GetNamedNumber(L"sourceRequest", 0));
            if (!source || (source != g_latestPreviewRequestId && source != g_latestHoverRequestId) || !PanelVisible()) return;
            const auto key = data.GetNamedString(L"key", L"");
            NavigatePreview(data.GetNamedNumber(L"direction", 1) < 0 ? -1 : 1,
                key == L"Tab" && data.GetNamedBoolean(L"ctrlKey", false));
            return;
        }
        if (operation == L"dismiss" || operation == L"previewToggle" || operation == L"previewSelect" ||
            operation == L"previewClose" || operation == L"previewDismiss") {
            if (operation == L"previewToggle" && g_queuePreviewFocus && id == g_queuePreviewFocus->request) {
                if (response.HasKey(L"error") || !g_queuePreviewFocus->generation) g_queuePreviewFocus.reset();
                else g_queuePreviewFocus->ready = true;
            }
            if ((operation == L"dismiss" || id == g_latestPreviewRequestId) && response.HasKey(L"error")) {
                g_panel.status.Text(response.GetNamedString(L"error"));
                ShowFeedback(g_panel.status.Text(), true);
            }
            return;
        }
        if (operation == L"query" || operation == L"queryMore") {
            if (id < g_latestHistoryRequestId || id <= g_historyView.discardThrough || g_searchComposing) return;
            if (id == g_latestHistoryRequestId && g_historyView.requestedQuery != CurrentHistoryQuery()) return;
            applyingQuery = operation == L"query";
            applyingQueryMore = operation == L"queryMore";
        }
#ifdef _DEBUG
        const auto responseStarted = std::chrono::steady_clock::now();
        if (operation == L"query" && id == g_latestQueryId)
            std::fprintf(stderr, "WinUI query response: id=%llu waitMs=%.2f\n", static_cast<unsigned long long>(id),
                std::chrono::duration<double, std::milli>(responseStarted - g_queryStarted).count());
#endif
        if (operation == L"tags" && id < g_latestTagsRequestId) return;
        if (IsTagManagerOperation(operation)) {
            if (id < g_latestTagManagerRequestId || !g_panel.tagManager) return;
            if (response.HasKey(L"error")) {
                g_panel.tagManager->SetError(
                    std::wstring{response.GetNamedString(L"error")});
            } else {
                const auto data = response.GetNamedObject(L"data");
                g_panel.tagManager->SetTags(data.GetNamedArray(L"items"));
            }
            return;
        }
        if (IsQueueOperation(operation)) {
            const bool queueHandled = g_panel.queueView && g_panel.queueView->Receive(response);
            const bool selectionAdd = operation == L"queueAdd" && id == g_queueSelectionAddRequest && g_queueSelectionAdding;
            if (operation == L"queueAdd" && !selectionAdd && !queueHandled) {
                if (!response.HasKey(L"error") && g_panel.queueView)
                    g_panel.queueView->SetState(response.GetNamedObject(L"data"), /*preserveFeedback=*/true);
                return;
            }
            if (selectionAdd) g_queueSelectionAdding = false;
            if (response.HasKey(L"error")) {
                const auto message = response.GetNamedString(L"error");
                if (!queueHandled && (selectionAdd || operation == L"queueClose") && g_panel.queueView) {
                    g_panel.queueView->SetError(std::wstring(message));
                }
                if (g_panel.status) g_panel.status.Text(message);
                if (operation == L"queueAdd" && g_panel.queueAdd) {
                    UpdateQueueSelectionControls();
                }
                if (selectionAdd) ShowFeedback(message, true);
                return;
            }
            if (!queueHandled && g_panel.queueView && operation != L"queueOpen" && operation != L"queueClose") {
                g_panel.queueView->SetState(response.GetNamedObject(L"data"));
            }
            if (operation == L"queueStateUpdate") {
                const auto stateData = response.GetNamedObject(L"data");
                if (stateData.HasKey(L"active") && !stateData.GetNamedBoolean(L"active") && g_queueViewActive) {
                    SetQueueViewActive(false);
                    return;
                }
            }
            if (operation == L"queueAdd") {
                g_panel.status.Text(Text(L"Added to paste queue"));
                if (selectionAdd && g_queueSelectionMode) {
                    for (const auto &hash : g_queueSubmittedHashes)
                        g_queueSelectedHashes.erase(std::remove(g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(), hash), g_queueSelectedHashes.end());
                    g_updatingHistorySelection = true;
                    g_panel.history.SelectedItems().Clear();
                    for (std::size_t index = 0; index < g_hashes.size(); ++index)
                        if (std::find(g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(), g_hashes[index]) != g_queueSelectedHashes.end())
                            g_panel.history.SelectedItems().Append(g_panel.history.Items().GetAt(static_cast<std::uint32_t>(index)));
                    g_updatingHistorySelection = false;
                    UpdateQueueSelectionControls(); ApplyRowTheme();
                    g_panel.status.Text(std::to_wstring(g_queueSelectedHashes.size()) + L" " + Text(L"selected"));
                }
            }
            return;
        }
        if (operation == L"assignTag" || operation == L"removeTag" || operation == L"clearTags") {
            if (!g_cardTagRequests.erase(id)) return;
            const bool failed = response.HasKey(L"error");
            ShowFeedback(failed ? response.GetNamedString(L"error") : Text(L"Tags updated"), failed);
            RequestHistory(true);
            return;
        }
        if (response.HasKey(L"error")) {
            if (operation == L"tags") {
                g_recordTagsLoaded = false;
                g_recordTagsFailed = true;
            }
            if (operation == L"syncLinkPreviews") {
                for (auto &row : g_panel.rows) if (row.linkPreviewSyncRequest == id) {
                    row.linkPreviewSyncRequest = 0;
                    row.linkPreviewSyncSession = 0;
                }
                return;
            }
            if (operation == L"cardAnimated") {
                if (id && id == g_activeGif.requestId && g_activeGif.phase == ActiveGifPhase::Requesting) {
                    StopActiveGif(false);
                }
                return;
            }
            if (operation == L"card") {
                for (auto &row : g_panel.rows) if (row.cardRequestId == id) {
                    CancelCardBitmapLoad(row);
                    row.mediaNote = L"";
                    ClearCardImageVisual(row, true);
                    SetCardDetailState(row, CardDetailState::Failed, response.GetNamedString(L"error"));
                    if (row.itemType == L"Link") ScheduleVisibleLinkPreviewSync();
                    break;
                }
                return;
            }
            g_panel.status.Text(response.GetNamedString(L"error"));
            if (operation == L"pin") {
                g_pendingPinBounce.reset();
                g_pendingPinSelection.reset();
                g_historyView.renderedItems.clear();
                ShowFeedback(g_panel.status.Text(), true);
                RequestHistory();
                return;
            }
            if (operation == L"copy" || operation == L"paste" || operation == L"favorite" ||
                operation == L"delete" || operation == L"edit" ||
                operation == L"copyPlain" || operation == L"pastePlain" || operation == L"quickPaste" || operation == L"openFolder" ||
                operation == L"copyFolder" || operation == L"copyColor" || operation == L"imageText") {
                ShowFeedback(g_panel.status.Text(), true);
            }
            if (operation == L"query") {
                LogWinUiError("query_response_error", E_FAIL, winrt::to_string(g_panel.status.Text()));
                FailHistoryQuery(g_panel.status.Text());
            } else if (operation == L"queryMore") {
                LogWinUiError("query_more_response_error", E_FAIL, winrt::to_string(g_panel.status.Text()));
                g_historyView.pageFailed = true;
                g_historyLoading = false;
                g_panel.more.IsEnabled(g_hasMore);
                UpdateHistoryState();
                ShowFeedback(g_panel.status.Text(), true);
            }
            return;
        }
        const auto data = response.GetNamedObject(L"data");
        if (operation == L"tags") {
            g_tagNames.clear();
            g_tagIds.clear();
            const auto items = data.GetNamedArray(L"items");
            for (std::uint32_t index = 0; index < items.Size(); ++index) {
                const auto tag = items.GetObjectAt(index);
                const auto name = tag.GetNamedString(L"name", L"");
                const auto id = static_cast<std::int64_t>(tag.GetNamedNumber(L"id", 0));
                if (!name.empty() && id > 0) {
                    g_tagIds.push_back(id);
                    g_tagNames.emplace_back(name);
                }
            }
            g_recordTagsLoaded = true;
            g_recordTagsFailed = false;
            const bool selectionChanged = RebuildTagFilter();
            if (!selectionChanged && g_latestQueryId == 0) RequestHistory();
            return;
        }
        if (operation == L"cardAnimated") {
            const auto hash = std::wstring(data.GetNamedString(L"hash", L""));
            if (!id || id != g_activeGif.requestId || hash != g_activeGif.targetHash ||
                g_activeGif.phase != ActiveGifPhase::Requesting) {
                return;
            }
            auto *row = FindCard(hash);
            if (!row) {
                StopActiveGif(false);
                return;
            }
            const auto mediaValue = data.GetNamedValue(L"media", nullptr);
            const auto media = mediaValue && mediaValue.ValueType() == JsonValueType::Object ? mediaValue.GetObject() : JsonObject{};
            if (mediaValue && mediaValue.ValueType() == JsonValueType::Object) {
                row->previewTier = media.GetNamedString(L"previewTier", L"");
                row->isAnimatedGif = media.GetNamedBoolean(L"isAnimatedGif", false);
                SetFormatBadge(row->gifBadgeFrame, row->isAnimatedGif);
            }
            const auto latestAssetPath = data.GetNamedString(L"assetPath", L"");
            const auto decodeWidth = static_cast<int>(data.GetNamedNumber(L"cardPixelWidth", 480));
            const auto animPath = std::wstring(data.GetNamedString(L"animationPath", L""));
            const auto animSha256 = std::wstring(data.GetNamedString(L"animationSha256", L""));
            if (animPath.empty() || animSha256.size() != 64 ||
                row->previewTier != L"autoPlayOnFocus" || !row->isAnimatedGif || !CanPlayGifNow()) {
                // 若后端二次复核发现源文件已降级为 Level 2，停播清空静态底图并切换轻量占位。
                if (row->previewTier == L"metadataPlaceholderOnly" || media.GetNamedBoolean(L"previewLimited", false)) {
                    StopActiveGif(false);
                    ClearCardImageVisual(*row, true);
                    const auto limitedCaption = winrt::hstring{vpaste::winui::MediaCaption(
                        media, data.GetNamedString(L"dimensions", L""), true)};
                    SetCardDetailState(*row, CardDetailState::Limited, limitedCaption);
                    return;
                }
                const bool downgradedL1 = row->previewTier == L"staticPosterOnly" || media.GetNamedBoolean(L"animationLimited", false);
                if (downgradedL1) {
                    auto stillNote = vpaste::winui::MediaCaption(media, L"", false);
                    if (stillNote.empty()) stillNote = std::wstring{Text(L"Still preview")};
                    row->mediaNote = winrt::hstring{stillNote};
                }
                StopActiveGif(false);
                // 若同路径原位换源导致最新静态海报路径与当前已显示底图不同（例如 A -> 201 帧 L1 B），
                // 必须强制重新加载最新 assetPath 刷新 row.image，绝不残留旧 A 海报。
                if (!latestAssetPath.empty() && std::wstring{latestAssetPath} != row->committedAssetPath) {
                    AttachCardBitmap(*row, hash, ++row->cardRequestId, latestAssetPath, decodeWidth > 0 ? decodeWidth : 480);
                } else if (downgradedL1) {
                    SetCardDetailState(*row, CardDetailState::Ready);
                }
                return;
            }
            if (!latestAssetPath.empty() && std::wstring{latestAssetPath} != row->committedAssetPath) {
                // 若同路径原位换源为可播新 B，同步刷新底层静态海报以保持停播还原帧与新源一致。
                AttachCardBitmap(*row, hash, ++row->cardRequestId, latestAssetPath, decodeWidth > 0 ? decodeWidth : 480);
                StopActiveGif(false);
                return;
            }
            g_activeGif.phase = ActiveGifPhase::Decoding;
            StartStreamingGifLoad(hash, animPath, animSha256, g_activeGif.viewEpoch, g_activeGif.loadSeq);
            return;
        }
        if (operation == L"card") {
            const auto hash = std::wstring(data.GetNamedString(L"hash", L""));
            const auto found = std::find(g_hashes.begin(), g_hashes.end(), hash);
            if (found == g_hashes.end()) return;
            const auto index = static_cast<std::size_t>(std::distance(g_hashes.begin(), found));
            if (index >= g_panel.rows.size()) return;
            auto &row = g_panel.rows[index];
            // A retained row can still be awaiting a detail request made before
            // the latest history refresh. Validate its own request, not the list's.
            if (!id || id != row.cardRequestId) return;
            row.cardRequestId = id;
            // 行级异常兜底：避免单卡组装或挂图期间抛错落入外层 catch，导致卡片停留在无图无重试的空白 Ready 态。
            try {
                CancelCardBitmapLoad(row);
                row.mediaNote = L"";
                if (row.itemType == L"Link" && data.GetNamedBoolean(L"linkScheduled", false) &&
                    row.cardLinkSession == g_visibleLinkPreviewSession && row.cardLinkView == g_linkPreviewView) {
                    row.linkPreviewSyncSession = row.cardLinkSession;
                    row.linkPreviewSyncView = row.cardLinkView;
                }
                const auto actions = data.GetNamedValue(L"actions", nullptr);
                if (actions && actions.ValueType() == JsonValueType::Object) {
                    if (!row.contextMenu || row.contextMenu.IsOpen()) row.pendingMenuActions = actions.GetObject();
                    else vpaste::winui::UpdateCardActions(row.contextMenu, row.menu, actions.GetObject(), hash, GuardedCardAction({hash, row.recordId}));
                }
                row.accent = ParseColor(data.GetNamedString(L"titleColor", L""));
                const auto headerValue = data.GetNamedValue(L"headerColor", nullptr);
                if (headerValue && headerValue.ValueType() == JsonValueType::Object) {
                    const auto color = headerValue.GetObject();
                    row.accent = Rgb(static_cast<std::uint8_t>(color.GetNamedNumber(L"r", 0)),
                        static_cast<std::uint8_t>(color.GetNamedNumber(L"g", 0)),
                        static_cast<std::uint8_t>(color.GetNamedNumber(L"b", 0)));
                }
                row.visualType = data.GetNamedString(L"visualType", row.itemType);
                row.type.Text(ItemTypeLabel(row.visualType));
                const auto sourcePath = data.GetNamedString(L"appIconPath", L"");
                row.sourceIcon.Source(nullptr);
                row.sourceFrame.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                if (!sourcePath.empty()) {
                    try {
                        winrt::Microsoft::UI::Xaml::Media::Imaging::BitmapImage icon;
                        icon.DecodePixelWidth(128);
                        icon.UriSource(vpaste::winui::LocalAssetUri(sourcePath));
                        row.sourceIcon.Source(icon);
                        row.sourceFrame.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
                    } catch (const winrt::hresult_error &) {
                        row.sourceFrame.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                    }
                }
                const bool contrast = vpaste::winui::HighContrastEnabled();
                if (!contrast) row.header.Background(CardHeaderBrush(row));
                ApplyFormatBadgeColors(row, contrast);
                const auto detail = data.GetNamedString(L"displayText", L"");
                // A successful replacement is authoritative. Retain reference
                // content during requests/failures, not stale decoded/rich surfaces.
                ClearCardImageVisual(row, false);
                row.contentIcon.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
                row.richAutoPreview.reset();
                row.richFrame.Child(nullptr);
                row.richFrame.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                const bool richText = data.GetNamedBoolean(L"isRichText", false);
                row.isRichText = richText;
                SetFormatBadge(row.richBadgeFrame, richText);
                row.preview.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
                UpdateCardContent(row, detail.empty() ? row.preview.Text() : detail);
                if (row.itemType == L"File" || row.itemType == L"Link") {
                    const auto fileCount = static_cast<int>(data.GetNamedNumber(L"fileCount", 0));
                    const auto title = fileCount > 1
                        ? winrt::hstring{std::to_wstring(fileCount)} + Text(L" files")
                        : data.GetNamedString(L"displayTitle", L"");
                    if (!title.empty()) row.preview.Text(title);
                    const auto subtitle = data.GetNamedString(L"displaySubtitle", L"");
                    row.subtitle.Text(subtitle);
                    row.subtitle.Visibility(subtitle.empty() ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
                        : winrt::Microsoft::UI::Xaml::Visibility::Visible);
                    row.preview.MaxLines(row.itemType == L"Link" ? (g_behavior.linkAutoPreview ? 1 : 2) : 2);
                    row.format.Text(data.GetNamedString(L"fileFormat", L""));
                    row.format.Visibility(row.format.Text().empty() ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
                        : winrt::Microsoft::UI::Xaml::Visibility::Visible);
                    if (row.itemType == L"File") row.contentIcon.Glyph(fileCount > 1 ? L"\uE8C8"
                        : data.GetNamedString(L"fileKind", L"") == L"single-folder" ? L"\uE8B7" : L"\uE8A5");
                }
                if (row.itemType == L"File") {
                    const auto file = data.GetNamedValue(L"filePresentation", nullptr);
                    if (file && file.ValueType() == JsonValueType::Object) {
                        row.fileData = file.GetObject();
                        UpdateFilePresentation(row, true);
                        row.fileInvalidBadge.Visibility(row.fileData.GetNamedBoolean(L"exists")
                            ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed : winrt::Microsoft::UI::Xaml::Visibility::Visible);
                        row.filePresentation.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
                        row.preview.Text(row.fileData.GetNamedString(L"path"));
                        row.subtitle.Text(row.fileData.GetNamedString(L"secondary"));
                        row.subtitle.Visibility(row.subtitle.Text().empty() ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
                            : winrt::Microsoft::UI::Xaml::Visibility::Visible);
                        vpaste::winui::SetContentToolTip(row.preview, row.fileData.GetNamedString(L"fullPath"));
                    }
                    row.preview.MaxLines(1); row.format.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                    row.contentIcon.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                }
                const auto swatchValue = data.GetNamedValue(L"swatchColor", nullptr);
                if (row.itemType == L"Color" && swatchValue && swatchValue.ValueType() == JsonValueType::Object) {
                    const auto swatch = swatchValue.GetObject();
                    const winrt::Windows::UI::Color color{
                        static_cast<std::uint8_t>(swatch.GetNamedNumber(L"a", 255)),
                        static_cast<std::uint8_t>(swatch.GetNamedNumber(L"r", 0)),
                        static_cast<std::uint8_t>(swatch.GetNamedNumber(L"g", 0)),
                        static_cast<std::uint8_t>(swatch.GetNamedNumber(L"b", 0))};
                    row.colorSwatch.Background(winrt::Microsoft::UI::Xaml::Media::SolidColorBrush{color});
                    row.colorSwatch.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
                    row.contentIcon.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                }
                const auto mediaValue = data.GetNamedValue(L"media", nullptr);
                const auto media = mediaValue && mediaValue.ValueType() == JsonValueType::Object ? mediaValue.GetObject() : JsonObject{};
                SetFormatBadge(row.gifBadgeFrame, data.GetNamedBoolean(L"isGif", false) ||
                    ((row.itemType == L"Image" || data.GetNamedString(L"fileKind", L"") == L"single-preview") && media.GetNamedBoolean(L"isGif", false)));
                row.imageWidth = media.GetNamedNumber(L"width", 0); row.imageHeight = media.GetNamedNumber(L"height", 0);
                row.linkIcon = data.GetNamedString(L"imageKind", L"") == L"icon";
                ApplyNaturalImageBounds(row);
                const auto dimensions = row.itemType == L"Image" || row.itemType == L"File" ? data.GetNamedString(L"dimensions", L"")
                    : row.itemType == L"Link" ? winrt::hstring{}
                    : winrt::hstring{vpaste::winui::MediaCaption(media, data.GetNamedString(L"dimensions", L""), false)};
                row.dimensions.Text(dimensions);
                row.dimensions.Visibility(dimensions.empty()
                                              ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
                                              : winrt::Microsoft::UI::Xaml::Visibility::Visible);
                if (row.itemType == L"Image" || row.itemType == L"File") {
                    // Detail replies can arrive before the first XAML layout;
                    // the visual parent is not available yet. Retain its owner.
                    row.dimensionsFrame.Visibility(row.dimensions.Visibility());
                }
                if (row.itemType == L"Image") {
                    row.subtitle.Text(detail.empty() ? L"" : Text(L"Text included"));
                    row.subtitle.Visibility(detail.empty() ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
                        : winrt::Microsoft::UI::Xaml::Visibility::Visible);
                }
                const bool allowMedia = row.itemType != L"Link" || g_behavior.linkAutoPreview;
                if (!allowMedia) {
                    row.contentIcon.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                }
                const auto assetPath = data.GetNamedString(L"assetPath", L"");
                const auto mediaError = data.GetNamedString(L"mediaError", L"");
                const auto previewTier = media.GetNamedString(L"previewTier", L"");
                row.previewTier = previewTier;
                row.isAnimatedGif = media.GetNamedBoolean(L"isAnimatedGif", false);
                if (g_activeGif.targetHash == hash) {
                    StopActiveGif(false);
                }
                // 严格只降不升消费后端 previewTier 契约：Level 2 强制元数据占位，Level 1 恒定静态并展示轻量提示。
                const bool previewLimited = allowMedia &&
                    (previewTier == L"metadataPlaceholderOnly" || media.GetNamedBoolean(L"previewLimited", false));
                const bool staticPosterOnly = allowMedia && !previewLimited && !assetPath.empty() &&
                    (previewTier == L"staticPosterOnly" || media.GetNamedBoolean(L"animationLimited", false));
                if (staticPosterOnly) {
                    // 打通 MediaCaption，对 Level 1 静态预览的动图在底部信息区展示轻量静态预览提示。
                    auto stillNote = vpaste::winui::MediaCaption(media, L"", false);
                    if (stillNote.empty()) stillNote = std::wstring{Text(L"Still preview")};
                    row.mediaNote = winrt::hstring{stillNote};
                }
                if (allowMedia && !mediaError.empty()) {
                    ClearCardImageVisual(row, true);
                    SetCardDetailState(row, CardDetailState::Failed, mediaError);
                } else if (previewLimited) {
                    // Level 2 元数据占位：展示图标 + 文件基名/通用标题 + 13 字节头宽高 + 格式/大小 + 降级原因，零路径泄漏且禁 Retry。
                    ClearCardImageVisual(row, true);
                    if (row.itemType == L"Image" && detail.empty()) {
                        row.preview.Text(Text(L"Image"));
                    }
                    const auto limitedCaption = winrt::hstring{vpaste::winui::MediaCaption(
                        media, data.GetNamedString(L"dimensions", L""), true)};
                    SetCardDetailState(row, CardDetailState::Limited, limitedCaption);
                } else if (!assetPath.empty() && allowMedia) {
                    // 有图路径绝不提前置 Ready，保持 Loading 直至 CompleteCardBitmap 收到 ImageOpened。
                    AttachCardBitmap(row, hash, id, assetPath, static_cast<int>(data.GetNamedNumber(L"cardPixelWidth", 480)));
                } else if (row.itemType == L"Image" && allowMedia) {
                    // Image 行收到空 assetPath 且既非 previewLimited 也无 mediaError，不得误置 Ready 留下无反馈空白卡。
                    ClearCardImageVisual(row, true);
                    SetCardDetailState(row, CardDetailState::Failed, Text(L"Preview unavailable"));
                } else {
                    SetCardDetailState(row, CardDetailState::Ready);
                }
                const auto richValue = data.GetNamedValue(L"rich", nullptr);
                if (richValue && richValue.ValueType() == JsonValueType::Object) {
                    const auto rich = richValue.GetObject();
                    const auto blocks = rich.GetNamedArray(L"blocks");
                    if (blocks.Size()) {
                        SetCardRichContent(row, vpaste::winui::RenderRichContent(blocks, rich.GetNamedBoolean(L"darkCanvas", false), g_highlightTerms));
                        row.richFrame.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Visible);
                        row.preview.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                        row.mediaFrame.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                        row.dimensions.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                    }
                }
                HighlightCard(row);
                if (row.autoPreview) row.autoPreview->ContentChanged();
                UpdateCardPreviewMotion();
                if (row.itemType == L"Link" && !LinkRowMatchesPreviewScope(row)) ScheduleVisibleLinkPreviewSync();
            } catch (const winrt::hresult_error &error) {
                CancelCardBitmapLoad(row);
                row.mediaNote = L"";
                ClearCardImageVisual(row, true);
                SetCardDetailState(row, CardDetailState::Failed, error.message());
                LogWinUiError("apply_card_response", error.code(), winrt::to_string(error.message()));
            } catch (...) {
                CancelCardBitmapLoad(row);
                row.mediaNote = L"";
                ClearCardImageVisual(row, true);
                SetCardDetailState(row, CardDetailState::Failed, Text(L"Preview unavailable"));
                LogWinUiError("apply_card_response", winrt::to_hresult(), "unknown exception");
            }
            return;
        }
        if (operation == L"syncLinkPreviews") {
            const auto items = data.GetNamedArray(L"items", JsonArray{});
            for (std::uint32_t index = 0; index < items.Size(); ++index) {
                const auto item = items.GetObjectAt(index);
                const auto hash = std::wstring(item.GetNamedString(L"hash", L""));
                auto *row = FindCard(hash);
                if (!row || row->itemType != L"Link" || row->linkPreviewSyncRequest != id ||
                    !LinkRowMatchesPreviewScope(*row) || !g_linkPreviewVisible || !g_behavior.linkAutoPreview ||
                    !HistoryRowsMatchSearch()) continue;
                row->linkPreviewSyncRequest = 0;
                const auto detail = item.GetNamedString(L"displayText", L"");
                if (!detail.empty()) UpdateCardContent(*row, detail);
                const auto title = item.GetNamedString(L"displayTitle", L"");
                if (!title.empty()) row->preview.Text(title);
                const auto subtitle = item.GetNamedString(L"displaySubtitle", L"");
                row->subtitle.Text(subtitle);
                row->subtitle.Visibility(subtitle.empty()
                    ? winrt::Microsoft::UI::Xaml::Visibility::Collapsed
                    : winrt::Microsoft::UI::Xaml::Visibility::Visible);
                row->preview.MaxLines(g_behavior.linkAutoPreview ? 1 : 2);
                row->linkIcon = item.GetNamedString(L"imageKind", L"") == L"icon";
                const auto mediaValue = item.GetNamedValue(L"media", nullptr);
                const auto media = mediaValue && mediaValue.ValueType() == JsonValueType::Object ? mediaValue.GetObject() : JsonObject{};
                if (media.HasKey(L"width") || media.HasKey(L"height")) {
                    row->imageWidth = media.GetNamedNumber(L"width", 0);
                    row->imageHeight = media.GetNamedNumber(L"height", 0);
                }
                ApplyNaturalImageBounds(*row);
                HighlightCard(*row);
                if (row->autoPreview) row->autoPreview->ContentChanged();
                const bool hasVisibleImage = row->image && row->image.Source() &&
                    row->image.Visibility() == winrt::Microsoft::UI::Xaml::Visibility::Visible;
                const auto assetPath = item.GetNamedString(L"assetPath", L"");
                if (!hasVisibleImage && !assetPath.empty() && g_behavior.linkAutoPreview) {
                    AttachCardBitmap(*row, hash, id, assetPath,
                        static_cast<int>(item.GetNamedNumber(L"cardPixelWidth", 480)));
                }
            }
            for (auto &row : g_panel.rows) if (row.linkPreviewSyncRequest == id) {
                row.linkPreviewSyncRequest = 0;
                row.linkPreviewSyncSession = 0;
            }
            UpdateCardPreviewMotion();
            return;
        }
        if (operation != L"query" && operation != L"queryMore") {
            if (operation == L"copy" || operation == L"copyPlain" || operation == L"copyFolder" || operation == L"copyColor") {
                g_panel.status.Text(Text(L"Copied"));
                RequestHistory();
            } else if (operation == L"paste" || operation == L"pastePlain" || operation == L"quickPaste") {
                g_panel.status.Text(Text(L"Pasted"));
            } else if (operation == L"favorite") {
                g_panel.status.Text(Text(L"Favorite updated"));
                RequestHistory();
            } else if (operation == L"pin") {
                g_panel.status.Text(data.GetNamedBoolean(L"pinned", false)
                    ? Text(L"Pinned")
                    : Text(L"Unpinned"));
                RequestHistory();
            } else {
                g_panel.status.Text(Text(data.GetNamedString(L"message", L"Action completed").c_str()));
            }
            if (operation == L"copy" || operation == L"favorite" || operation == L"pin" ||
                operation == L"copyPlain" || operation == L"copyFolder" || operation == L"copyColor" ||
                operation == L"openFolder") ShowFeedback(g_panel.status.Text());
            return;
        }

        const auto items = data.GetNamedArray(L"items");
        if (operation == L"queryMore" && g_historyView.projectionDirty) {
            // 脏投影态下严禁接受增量分页响应（避免重复追加已落树卡片或误洗白 projectionDirty），
            // 保持 projectionDirty = true 并强制触发全量重建。
            g_historyLoading = false;
            g_historyView.pageFailed = true;
            g_historyView.lastAutoCursor.reset();
            UpdateHistoryState();
            LogWinUiDiagnostic("query_more_rejected_dirty_projection", "action=full_rebuild");
            RequestHistory();
            return;
        }
        if (id > g_removalStateAfter) {
            g_committedHistoryRemovals.clear();
            if (operation == L"query" && data.HasKey(L"removalUndo")) ReadHistoryRemovalState(data);
        }
        // A query already in flight (including a different filter) may still
        // contain rows removed locally. Once it starts after the ack, SQLite owns the result.
        if (!g_historyRemovalQueue.empty() || !g_committedHistoryRemovals.empty()) {
            for (auto i = items.Size(); i > 0; --i) {
                const auto item = items.GetObjectAt(i - 1);
                const CardTarget target{std::wstring{item.GetNamedString(L"hash", L"")},
                    static_cast<std::uint64_t>(item.GetNamedNumber(L"id", 0))};
                if (std::find(g_historyRemovalQueue.begin(), g_historyRemovalQueue.end(), target) != g_historyRemovalQueue.end() ||
                    std::find(g_committedHistoryRemovals.begin(), g_committedHistoryRemovals.end(), target) != g_committedHistoryRemovals.end())
                    items.RemoveAt(i - 1);
            }
        }
        // 将高亮词与分页游标先解析到局部变量，待卡片构建及控件提交全部成功后再原子提交，
        // 杜绝构建期异常提前污染全局高亮词或错误推进分页游标。
        vpaste::winui::SearchTerms nextHighlightTerms = g_highlightTerms;
        if (data.HasKey(L"highlightTerms") || operation == L"query") {
            nextHighlightTerms.clear();
            for (const auto &term : data.GetNamedArray(L"highlightTerms", JsonArray{})) {
                if (term.ValueType() == JsonValueType::String && !term.GetString().empty()) nextHighlightTerms.emplace_back(term.GetString());
                if (nextHighlightTerms.size() == 8) break;
            }
        }
        const bool highlightTermsChanged = nextHighlightTerms != g_highlightTerms;
        const bool wasDirty = g_historyView.projectionDirty;
        const auto viewportOffset = HistoryOffset();
        const bool removedTabFallback = operation == L"query" && std::exchange(g_historyView.removedTabFallback, {}).has_value();
        const bool sameQuery = g_historyView.requestedQuery == g_historyView.visibleQuery;
        const bool preserveRenderedHistory = operation == L"query" &&
            !wasDirty && sameQuery && !highlightTermsChanged &&
            !g_panel.rows.empty() && g_panel.rows.size() == items.Size() &&
            g_historyView.renderedItems == items.Stringify();
        const bool animateResults = operation == L"query" && !g_historyView.resetOnShow &&
            g_historyView.requestedQuery != g_historyView.visibleQuery && !g_hashes.empty() && PanelVisible();
        const bool resetSelection = operation == L"query" && g_historyView.resetOnShow;
        const bool resetViewport = operation == L"query" && (g_historyView.resetOnShow || g_historyView.requestedQuery != g_historyView.visibleQuery);
        QueueHistoryOffset(resetViewport ? 0 : viewportOffset, id);
        std::optional<TextEditorReturn> editorReturn;
        if (operation == L"query") {
            g_textEditorRefreshAfterSave = false;
            editorReturn = std::exchange(g_textEditorReturnAfterQuery, std::nullopt);
            g_historyView.visibleQuery = g_historyView.requestedQuery;
            g_historyView.visibleQueryId = id;
            g_historyView.resetOnShow = false;
        }
        const auto editorTarget = editorReturn && !g_panel.textEditor && !g_queueSelectionMode &&
            editorReturn->query == g_historyView.visibleQuery && editorReturn->selection == g_selectedHash
            ? &editorReturn->target : nullptr;
        std::wstring selectionToRestore;
        std::uint64_t recordToRestore = 0;
        int previousSelectedIndex = -1;
        const bool nextPinned = data.GetNamedBoolean(L"nextPinned", false);
        const auto nextPinnedAt = static_cast<std::uint64_t>(data.GetNamedNumber(L"nextPinnedAt", 0));
        const auto nextId = static_cast<std::uint64_t>(data.GetNamedNumber(L"nextId", 0));
        const auto nextTime = static_cast<std::uint64_t>(data.GetNamedNumber(L"nextTime", 0));
        const bool nextHasMore = data.GetNamedBoolean(L"hasMore", false);
        // Reopening or a no-op refresh must not discard decoded images, native
        // controls and their realized containers only to reconstruct them.
        if (preserveRenderedHistory) {
            g_highlightTerms = std::move(nextHighlightTerms);
            g_historyLoading = false;
            g_historyFailed = false;
            g_nextPinned = nextPinned;
            g_nextPinnedAt = nextPinnedAt;
            g_nextId = nextId;
            g_nextTime = nextTime;
            g_hasMore = nextHasMore;
            g_pendingPinSelection.reset();
            const auto now = static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::system_clock::now().time_since_epoch()).count());
            for (std::uint32_t index = 0; index < items.Size(); ++index)
                g_panel.rows[index].time.Text(FormatCardTime(
                    static_cast<std::uint64_t>(items.GetObjectAt(index).GetNamedNumber(L"time", 0)), now));
            bool needSyncIncompleteDetails = false;
            for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
                auto &row = g_panel.rows[index];
                // 仅当保留行已真实处于 Ready/Limited 且详情完整就绪时才保留请求状态；
                // 对仍停在 Loading/未回包/异常空图的行重置 cardRequestId 与 cardRequested，确保补查恢复。
                if (!IsRetainedCardDetailComplete(row)) {
                    ResetIncompleteRetainedCardDetail(row);
                    if (index < g_panel.cardRequested.size()) g_panel.cardRequested[index] = false;
                    needSyncIncompleteDetails = true;
                }
            }
            const bool selectionChanged = resetSelection && !g_queueSelectionMode && !g_hashes.empty() && g_selectedHash != g_hashes.front();
            if (resetSelection && !g_queueSelectionMode && !g_hashes.empty()) {
                g_updatingHistorySelection = true;
                g_panel.history.SelectedIndex(0); g_selectedHash = g_hashes.front();
                g_updatingHistorySelection = false;
                for (std::size_t index = 0; index < g_panel.rows.size(); ++index) UpdateCardOutline(index);
            }
            const bool editorRestored = editorTarget && SelectEditorOrigin(*editorTarget);
            if (editorRestored) {
                ApplyRowTheme();
                ScheduleEditorReturnFocus(*editorTarget, id);
            }
            g_panel.more.IsEnabled(g_hasMore);
            UpdateHistoryCount();
            UpdateHistoryState(); UpdateQueueSelectionControls();
            CompletePendingSubmit(id);
            if (!removedTabFallback && PanelVisible() && (selectionChanged || resetViewport || editorRestored))
                RequestSelectedPreview(L"previewSelect");
            if (needSyncIncompleteDetails) SyncRealizedCardDetails();
            SyncVisibleLinkPreviews();
            return;
        }
        queryStage = "query_build_cards";
        std::vector<HistoryRowVisual> newRows;
        std::vector<std::wstring> newHashes;
        std::vector<bool> newFavorites, newPins, newCardRequests;
        struct ReusedRowRefresh {
            std::size_t newIndex;
            std::uint64_t timeMs;
            bool resetIncompleteDetail;
        };
        std::vector<ReusedRowRefresh> reusedRowsToRefresh;
        g_updatingHistorySelection = true;
        if (operation == L"query") {
            if (!g_queueSelectionMode && !resetSelection) {
                selectionToRestore = g_selectedHash;
                if (!selectionToRestore.empty()) {
                    const auto prevIt = std::find(g_hashes.begin(), g_hashes.end(), selectionToRestore);
                    if (prevIt != g_hashes.end()) previousSelectedIndex = static_cast<int>(std::distance(g_hashes.begin(), prevIt));
                }
                if (const auto selected = FindCard(selectionToRestore)) recordToRestore = selected->recordId;
            }
        }
        // 在查询刷新时先做全量候选匹配再执行 LIS 规划；
        // 若上一次投影因中途异常残留为脏态（wasDirty），必须跳过复用强制全量重建。
        bool forceFullRebuild = wasDirty;
        std::vector<int> reusablePlan(items.Size(), -1);
        if (operation == L"query" && !forceFullRebuild && !g_panel.rows.empty()) {
            std::vector<int> matchedOld(items.Size(), -1);
            std::vector<bool> oldClaimed(g_panel.rows.size(), false);
            for (std::uint32_t index = 0; index < items.Size(); ++index) {
                const auto item = items.GetObjectAt(index);
                const auto itemSummary = item.Stringify();
                const bool pinned = item.GetNamedBoolean(L"pinned", false);
                for (std::size_t oldIdx = 0; oldIdx < g_panel.rows.size(); ++oldIdx) {
                    if (oldClaimed[oldIdx]) continue;
                    auto const &row = g_panel.rows[oldIdx];
                    if (row.frame && row.pinned == pinned && row.summary == itemSummary &&
                        !(highlightTermsChanged && row.richFrame.Child())) {
                        matchedOld[index] = static_cast<int>(oldIdx);
                        oldClaimed[oldIdx] = true;
                        break;
                    }
                }
            }
            reusablePlan = ComputeReusableCardPlan(matchedOld);
            std::size_t reusedCount = 0;
            for (int oldIdx : reusablePlan) {
                if (oldIdx >= 0) ++reusedCount;
            }
            const bool hasRemovals = reusedCount < g_panel.rows.size();
            const bool hasInsertions = reusedCount < items.Size();
            // WinUI 3 ItemsStackPanel 直接承载 UIElement（Grid）时，同帧混合执行 RemoveAt 与 InsertAt
            // 会导致内部虚拟化容器映射失步，引发 SelectedIndex 抛 0x80070057 及下一帧 Layout 阶段
            // UnhandledException (0x80070057) 闪退。因此仅在纯新增、纯删除或纯原位保持时增量复用；
            // 凡同时存在删除与新增的重排/替换刷新，统一走全量重建（Clear + Append 全新控件）彻底根治。
            if (hasRemovals && hasInsertions) {
                forceFullRebuild = true;
                std::fill(reusablePlan.begin(), reusablePlan.end(), -1);
            }
        }
        for (std::uint32_t index = 0; index < items.Size(); ++index) {
            const auto item = items.GetObjectAt(index);
            const auto itemSummary = item.Stringify();
            const auto hash = item.GetNamedString(L"hash", L"");
            const auto type = item.GetNamedString(L"itemType", L"Text");
            const auto preview = item.GetNamedString(L"previewText", L"");
            const auto source = item.GetNamedString(L"appSource", L"");
            const bool pinned = item.GetNamedBoolean(L"pinned", false);
            const bool favorite = item.GetNamedBoolean(L"favorite", false);
            newHashes.emplace_back(hash); newFavorites.push_back(favorite); newPins.push_back(pinned);
            if (reusablePlan[index] >= 0) {
                auto const &retained = g_panel.rows[static_cast<std::size_t>(reusablePlan[index])];
                // 仅当保留行已真实处于 Ready/Limited 且图片就绪时才继承 cardRequested=true；
                // 延迟对旧活控件的原地属性重置至原子提交之后，确保构建期异常强原子性。
                const bool detailComplete = IsRetainedCardDetailComplete(retained);
                newCardRequests.push_back(detailComplete);
                newRows.push_back(retained);
                reusedRowsToRefresh.push_back(ReusedRowRefresh{
                    static_cast<std::size_t>(index),
                    static_cast<std::uint64_t>(item.GetNamedNumber(L"time", 0)),
                    !detailComplete,
                });
                continue;
            }
            const auto tagsArray = item.GetNamedArray(L"tags", winrt::Windows::Data::Json::JsonArray{});
            std::vector<winrt::hstring> tagNames;
            std::vector<std::int64_t> tagIds;
            for (std::uint32_t tagIndex = 0; tagIndex < tagsArray.Size(); ++tagIndex) {
                const auto tag = tagsArray.GetObjectAt(tagIndex);
                const auto tagId = static_cast<std::int64_t>(tag.GetNamedNumber(L"id", 0));
                if (tagId > 0) tagIds.push_back(tagId);
                tagNames.push_back(tag.GetNamedString(L"name", L""));
            }
            const auto typeLabel = ItemTypeLabel(type);

            using namespace winrt::Microsoft::UI::Xaml;
            using namespace winrt::Microsoft::UI::Xaml::Controls;
            Grid row;
            for (int rowIndex = 0; rowIndex < 3; ++rowIndex) {
                row.RowDefinitions().Append(RowDefinition{});
            }
            row.RowDefinitions().GetAt(0).Height(GridLength{kCardHeaderHeight, GridUnitType::Pixel});
            row.RowDefinitions().GetAt(1).Height(GridLength{1, GridUnitType::Star});
            row.RowDefinitions().GetAt(2).Height(GridLength{0, GridUnitType::Pixel});

            Border header;
            header.CornerRadius(CornerRadius{kCardRadius - 1, kCardRadius - 1, 0, 0});
            header.Padding(Thickness{12, 0, 0, 0});
            Grid headerContent;
            headerContent.ColumnDefinitions().Append(ColumnDefinition{});
            headerContent.ColumnDefinitions().Append(ColumnDefinition{});
            headerContent.ColumnDefinitions().Append(ColumnDefinition{});
            headerContent.ColumnDefinitions().GetAt(0).Width(GridLength{1, GridUnitType::Star});
            headerContent.ColumnDefinitions().GetAt(1).Width(GridLength{1, GridUnitType::Auto});
            headerContent.ColumnDefinitions().GetAt(2).Width(GridLength{1, GridUnitType::Auto});
            TextBlock typeText = MakeText(typeLabel, 13);
            typeText.FontWeight(winrt::Microsoft::UI::Text::FontWeights::Bold());
            typeText.TextWrapping(TextWrapping::NoWrap);
            typeText.TextTrimming(TextTrimming::CharacterEllipsis);
            typeText.VerticalAlignment(VerticalAlignment::Center);
            StackPanel titleBlock;
            titleBlock.VerticalAlignment(VerticalAlignment::Center);
            StackPanel titleLine;
            titleLine.Orientation(Orientation::Horizontal);
            titleLine.Spacing(4);
            titleLine.Children().Append(typeText);
            const auto formatBadge = [&](winrt::hstring const &label) {
                auto text = MakeText(label, 10);
                text.FontWeight(winrt::Microsoft::UI::Text::FontWeights::SemiBold());
                text.VerticalAlignment(VerticalAlignment::Center);
                text.TextWrapping(TextWrapping::NoWrap);
                Border frame; frame.Height(16); frame.Padding(Thickness{7, 0, 7, 0});
                frame.Visibility(Visibility::Collapsed);
                frame.CornerRadius(vpaste::winui::UniformRadius(8)); frame.Child(text);
                titleLine.Children().Append(frame);
                return std::pair{text, frame};
            };
            const auto [richBadge, richBadgeFrame] = formatBadge(Text(L"Rich"));
            const auto [gifBadge, gifBadgeFrame] = formatBadge(L"GIF");
            titleBlock.Children().Append(titleLine);
            const auto now = static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::system_clock::now().time_since_epoch()).count());
            TextBlock timeText = MakeText(FormatCardTime(static_cast<std::uint64_t>(item.GetNamedNumber(L"time", 0)), now), 11);
            ApplyCardHeaderText(typeText, timeText, vpaste::winui::HighContrastEnabled());
            timeText.TextWrapping(TextWrapping::NoWrap);
            titleBlock.Children().Append(timeText);
            headerContent.Children().Append(titleBlock);
            StackPanel cardActions;
            cardActions.Orientation(Orientation::Horizontal);
            const auto pinIcon = vpaste::winui::Glyph(pinned ? L"\uE842" : L"\uE718");
            Button pinButton = vpaste::winui::NamedIconButton(pinIcon,
                pinned ? Text(L"Unpin") : Text(L"Pin"));
            vpaste::winui::BindIconMotion(pinButton);
            pinButton.Width(24);
            pinButton.Height(24);
            pinButton.Margin(Thickness{0, 0, 2, 0});
            pinButton.Visibility(pinned ? Visibility::Visible : Visibility::Collapsed);
            pinIcon.FontSize(12);
            cardActions.Children().Append(pinButton);
            const auto favoriteIcon = vpaste::winui::Glyph(favorite ? L"\uE735" : L"\uE734");
            Button favoriteButton = vpaste::winui::NamedIconButton(favoriteIcon,
                favorite ? Text(L"Remove favorite") : Text(L"Add favorite"));
            vpaste::winui::BindIconMotion(favoriteButton);
            favoriteButton.Width(24);
            favoriteButton.Height(24);
            favoriteButton.Visibility(favorite ? Visibility::Visible : Visibility::Collapsed);
            favoriteIcon.Foreground(Brush(255, 255, 255));
            favoriteIcon.FontSize(12);
            cardActions.Children().Append(favoriteButton);
            Grid::SetColumn(cardActions, 1);
            headerContent.Children().Append(cardActions);
            Image sourceIcon;
            sourceIcon.Width(54);
            sourceIcon.Height(54);
            sourceIcon.Opacity(0.92);
            sourceIcon.Stretch(Media::Stretch::Uniform);
            Media::CompositeTransform sourceScale;
            sourceScale.ScaleX(1.14);
            sourceScale.ScaleY(1.14);
            sourceScale.TranslateX(3);
            sourceIcon.RenderTransform(sourceScale);
            sourceIcon.RenderTransformOrigin({0.5f, 0.5f});
            Border sourceFrame;
            sourceFrame.Width(56);
            sourceFrame.Height(kCardHeaderHeight);
            sourceFrame.Child(sourceIcon);
            sourceFrame.Visibility(Visibility::Collapsed);
            Media::RectangleGeometry crop;
            crop.Rect({0, 0, 56, static_cast<float>(kCardHeaderHeight)});
            sourceFrame.Clip(crop);
            sourceIcon.ImageFailed([](auto const &sender, auto const &) {
                if (const auto frame = sender.as<Image>().Parent().try_as<Border>()) frame.Visibility(Visibility::Collapsed);
            });
            Grid::SetColumn(sourceFrame, 2);
            headerContent.Children().Append(sourceFrame);
            header.Child(headerContent);
            Grid::SetRow(header, 0);
            row.Children().Append(header);

            Grid body;
            body.Margin(Thickness{8, tagNames.empty() ? 8.0 : 16.0, 8, 8});
            body.RowSpacing(4);
            for (int bodyRow = 0; bodyRow < 5; ++bodyRow) {
                RowDefinition definition;
                definition.Height(GridLength{1, bodyRow == 1 ? GridUnitType::Star : GridUnitType::Auto});
                body.RowDefinitions().Append(definition);
            }
            Border mediaFrame;
            vpaste::winui::ApplyStyle(mediaFrame, L"VPaste.Inset");
            Grid mediaArea;
            mediaArea.Padding(vpaste::winui::UniformThickness(4));
            auto contentIcon = vpaste::winui::Glyph(vpaste::winui::TypeGlyph(type));
            contentIcon.FontSize(32);
            mediaArea.Children().Append(contentIcon);
            Border filePresentation;
            filePresentation.Visibility(type == L"File" ? Visibility::Visible : Visibility::Collapsed);
            mediaArea.Children().Append(filePresentation);
            Border colorSwatch;
            colorSwatch.CornerRadius(vpaste::winui::UniformRadius(4));
            colorSwatch.Visibility(Visibility::Collapsed);
            mediaArea.Children().Append(colorSwatch);
            Border imageMatte;
            // 默认隐藏透明棋盘格底衬，仅在 CompleteCardBitmap 确认 ImageOpened 成功后才显示，杜绝遮盖类型图标。
            imageMatte.Visibility(Visibility::Collapsed);
            imageMatte.IsHitTestVisible(false);
            if (type == L"Image") {
                imageMatte.HorizontalAlignment(HorizontalAlignment::Center);
                imageMatte.VerticalAlignment(VerticalAlignment::Center);
            }
            mediaArea.Children().Append(imageMatte);
            Image mediaImage;
            mediaImage.Stretch(winrt::Microsoft::UI::Xaml::Media::Stretch::Uniform);
            mediaImage.Visibility(Visibility::Collapsed);
            if (type == L"Image") {
                mediaImage.HorizontalAlignment(HorizontalAlignment::Center);
                mediaImage.VerticalAlignment(VerticalAlignment::Center);
            }
            mediaArea.Children().Append(mediaImage);
            // 同尺寸上层按需动图承载控件：默认 Collapsed + Source(nullptr)，就绪后与底层静态图互斥显隐防透印。
            Image animatedImage;
            animatedImage.Stretch(winrt::Microsoft::UI::Xaml::Media::Stretch::Uniform);
            animatedImage.Visibility(Visibility::Collapsed);
            animatedImage.IsHitTestVisible(false);
            if (type == L"Image") {
                animatedImage.HorizontalAlignment(HorizontalAlignment::Center);
                animatedImage.VerticalAlignment(VerticalAlignment::Center);
            }
            mediaArea.Children().Append(animatedImage);
            TextBlock fileFormat = MakeText(L"", 11);
            fileFormat.HorizontalAlignment(HorizontalAlignment::Right);
            fileFormat.VerticalAlignment(VerticalAlignment::Bottom);
            fileFormat.Visibility(Visibility::Collapsed);
            mediaArea.Children().Append(fileFormat);
            Border fileInvalidBadge;
            vpaste::winui::ApplyStyle(fileInvalidBadge, L"VPaste.Surface");
            fileInvalidBadge.Width(24); fileInvalidBadge.Height(24);
            fileInvalidBadge.CornerRadius(vpaste::winui::UniformRadius(12));
            fileInvalidBadge.HorizontalAlignment(HorizontalAlignment::Right);
            fileInvalidBadge.VerticalAlignment(VerticalAlignment::Top); fileInvalidBadge.Margin(Thickness{0, 6, 6, 0});
            fileInvalidBadge.Padding(vpaste::winui::UniformThickness(3));
            const auto warning = vpaste::winui::Glyph(L"\uE7BA"); warning.FontSize(vpaste::winui::CompactIconSize);
            fileInvalidBadge.Child(warning); fileInvalidBadge.Visibility(Visibility::Collapsed);
            mediaArea.Children().Append(fileInvalidBadge);
            mediaFrame.Child(mediaArea);
            body.Children().Append(mediaFrame);

            TextBlock previewText = MakeText(preview.empty() ? typeLabel : preview, 13);
            previewText.LineHeight(19.5);
            previewText.MaxLines(8);
            previewText.VerticalAlignment(VerticalAlignment::Top);
            previewText.TextTrimming(TextTrimming::CharacterEllipsis);
            Grid::SetRow(previewText, 1);
            if (type == L"Color") {
                Border colorLabel;
                colorLabel.Background(Media::SolidColorBrush{winrt::Windows::UI::Color{205, 255, 255, 255}});
                colorLabel.CornerRadius(vpaste::winui::UniformRadius(12));
                colorLabel.Padding(Thickness{8, 4, 8, 4});
                colorLabel.HorizontalAlignment(HorizontalAlignment::Center);
                colorLabel.VerticalAlignment(VerticalAlignment::Center);
                previewText.FontWeight(winrt::Microsoft::UI::Text::FontWeights::SemiBold());
                colorLabel.Child(previewText);
                mediaArea.Children().Append(colorLabel);
            }
            std::shared_ptr<vpaste::winui::AutoScrollCardPreview> autoPreview;
            if (type == L"Text" || type == L"TextFile") {
                previewText.MaxLines(0); previewText.TextTrimming(TextTrimming::None);
                previewText.IsTextSelectionEnabled(false);
                autoPreview = vpaste::winui::AutoScrollCardPreview::Create(previewText);
                Grid::SetRow(autoPreview->viewport, 1); body.Children().Append(autoPreview->viewport);
            } else if (type != L"Color") body.Children().Append(previewText);
            TextBlock subtitleText = MakeText(L"", 12);
            subtitleText.MaxLines(2);
            subtitleText.TextTrimming(TextTrimming::CharacterEllipsis);
            subtitleText.Visibility(Visibility::Collapsed);
            Grid::SetRow(subtitleText, 2);
            body.Children().Append(subtitleText);
            Border richFrame;
            richFrame.CornerRadius(vpaste::winui::UniformRadius(4));
            richFrame.Visibility(Visibility::Collapsed);
            Grid::SetRowSpan(richFrame, 4);
            body.Children().Append(richFrame);

            const auto recordTags = vpaste::winui::CardRecordTags::Create(tagNames);
            const auto tagsText = recordTags->FirstLabel();
            Border tagChip = recordTags->surface;
            tagChip.Margin(Thickness{10, 38, 10, 0});
            tagChip.MaxWidth(kCardWidth - 20);
            tagChip.HorizontalAlignment(HorizontalAlignment::Stretch);
            tagChip.VerticalAlignment(VerticalAlignment::Top);
            tagChip.Visibility(tagNames.empty() ? Visibility::Collapsed : Visibility::Visible);
            Grid::SetRowSpan(tagChip, 2);
            TextBlock dimensionsText = MakeText(L"", 12);
            dimensionsText.Visibility(Visibility::Collapsed);
            Border dimensionsFrame{nullptr};
            if (type == L"Image" || type == L"File") {
                Border metadata;
                vpaste::winui::ApplyStyle(metadata, L"VPaste.Surface");
                metadata.CornerRadius(vpaste::winui::UniformRadius(4));
                metadata.Padding(Thickness{6, 2, 6, 2}); metadata.Margin(Thickness{10, 0, 10, 8});
                metadata.HorizontalAlignment(HorizontalAlignment::Center);
                metadata.VerticalAlignment(VerticalAlignment::Bottom); metadata.IsHitTestVisible(false);
                metadata.Visibility(Visibility::Collapsed);
                metadata.Child(dimensionsText); mediaArea.Children().Append(metadata);
                dimensionsFrame = metadata;
            } else {
                Grid::SetRow(dimensionsText, 3); body.Children().Append(dimensionsText);
            }
            Grid detailFeedback; detailFeedback.ColumnSpacing(4); detailFeedback.Margin(Thickness{0, 4, 0, 0});
            detailFeedback.ColumnDefinitions().Append(ColumnDefinition{});
            ColumnDefinition retryColumn; retryColumn.Width(GridLength{1, GridUnitType::Auto}); detailFeedback.ColumnDefinitions().Append(retryColumn);
            auto detailStatus = MakeText(L"", 11); detailStatus.MaxLines(1); detailStatus.TextTrimming(TextTrimming::CharacterEllipsis);
            detailStatus.VerticalAlignment(VerticalAlignment::Center); vpaste::winui::ApplyStyle(detailStatus, L"VPaste.Secondary");
            detailFeedback.Children().Append(detailStatus);
            auto retryDetails = vpaste::winui::NamedIconButton(vpaste::winui::Glyph(L"\uE72C"), Text(L"Retry preview"));
            vpaste::winui::BindIconMotion(retryDetails);
            retryDetails.Width(24); retryDetails.Height(24); retryDetails.MinWidth(24); retryDetails.MinHeight(24);
            Grid::SetColumn(retryDetails, 1); detailFeedback.Children().Append(retryDetails);
            detailFeedback.Visibility(Visibility::Collapsed); Grid::SetRow(detailFeedback, 4); body.Children().Append(detailFeedback);
            Grid::SetRow(body, 1);
            row.Children().Append(body);
            row.Children().Append(tagChip);
            Border shortcutHint;
            vpaste::winui::ApplyStyle(shortcutHint, L"VPaste.Surface");
            shortcutHint.CornerRadius(vpaste::winui::UniformRadius(4));
            shortcutHint.Padding(Thickness{6, 2, 6, 2});
            shortcutHint.Margin(Thickness{0, 0, 10, 10});
            shortcutHint.HorizontalAlignment(HorizontalAlignment::Right);
            shortcutHint.VerticalAlignment(VerticalAlignment::Bottom);
            shortcutHint.IsHitTestVisible(false);
            const auto rowIndex = (operation == L"query" ? 0 : g_hashes.size()) + index;
            shortcutHint.Visibility(g_altHints && rowIndex < 9 ? Visibility::Visible : Visibility::Collapsed);
            auto hintLabel = MakeText(winrt::hstring{L"Alt+" + std::to_wstring(rowIndex + 1)}, 11);
            vpaste::winui::ApplyStyle(hintLabel, L"VPaste.Secondary"); hintLabel.FontSize(11);
            shortcutHint.Child(hintLabel);
            Automation::AutomationProperties::SetAccessibilityView(shortcutHint, Automation::Peers::AccessibilityView::Raw);
            Grid::SetRowSpan(shortcutHint, 2);
            row.Children().Append(shortcutHint);
            Border outline;
            vpaste::winui::ApplyStyle(outline, L"VPaste.CardOutline");
            outline.CornerRadius(vpaste::winui::UniformRadius(kCardRadius + 4));
            // Keep the outside selection ring beside the rounded surface, not
            // inside its clipped content. The frame reserves a 4-DIP gutter.
            outline.Margin(Thickness{4, 0, 4, 0});
            outline.Visibility(Visibility::Collapsed);

            Border hoverBorder;
            vpaste::winui::ApplyStyle(hoverBorder, L"VPaste.CardHoverOutline");
            hoverBorder.CornerRadius(vpaste::winui::UniformRadius(kCardRadius));
            hoverBorder.Margin(Thickness{8, 4, 8, 4});
            hoverBorder.Opacity(0.0);
            Border surface;
            surface.Width(kCardWidth);
            surface.Height(kCardHeight);
            surface.CornerRadius(vpaste::winui::UniformRadius(kCardRadius));
            surface.Margin(Thickness{8, 4, 8, 4});
            surface.Child(row);
            Grid cardFrame;
            // Virtualization and refresh must use the same fixed slot even
            // while rich/media details and the outside outline change.
            cardFrame.Width(kCardWidth + 16);
            cardFrame.Height(kCardHeight + 8);
            cardFrame.Children().Append(surface);
            cardFrame.Children().Append(hoverBorder);
            cardFrame.Children().Append(outline);
            cardFrame.Loaded([](auto const &sender, auto const &) {
                RunSafeXamlCallback("history_card_loaded", [&] {
                    RequestRealizedCardDetails(HistoryIndexFromSource(sender), sender);
                });
            });
            const auto rowHash = std::wstring(hash);
            const CardTarget target{rowHash, static_cast<std::uint64_t>(item.GetNamedNumber(L"id", 0))};
            const auto requestCardAction = GuardedCardAction(target);
            surface.PointerEntered([rowHash](auto const &, auto const &) {
                if (auto *current = FindCard(rowHash)) {
                    current->pointerOver = true;
                    UpdateCardPreviewMotion();
                    const bool contrast = vpaste::winui::HighContrastEnabled();
                    UpdateCardHoverVisual(*current, contrast, true);
                    UpdatePinButtonVisibility(*current);
                    UpdateFavoriteButtonVisibility(*current);
                    vpaste::winui::ApplyElevation(current->surface, vpaste::winui::HoveredCardElevation,
                        contrast, g_panel.shadowReceiver);
                }
            });
            surface.PointerExited([rowHash](auto const &, auto const &) {
                if (auto *current = FindCard(rowHash)) {
                    current->pointerOver = false;
                    UpdateCardPreviewMotion();
                    const bool contrast = vpaste::winui::HighContrastEnabled();
                    UpdateCardHoverVisual(*current, contrast, true);
                    UpdatePinButtonVisibility(*current);
                    UpdateFavoriteButtonVisibility(*current);
                    vpaste::winui::ApplyElevation(current->surface, vpaste::winui::CardElevation,
                        contrast, g_panel.shadowReceiver);
                }
            });
            Automation::AutomationProperties::SetHelpText(surface, source);
            surface.PointerMoved([rowHash, type](auto const &, auto const &args) {
                const auto point = args.GetCurrentPoint(g_panel.root);
                HoverHistoryCard(rowHash, type, point.Position(), IsCardAction(args.OriginalSource()), point.IsInContact());
            });
            surface.PointerExited([rowHash](auto const &, auto const &) {
                g_hoverPosition.reset(); g_hoverHash.clear();
                if (g_panel.hoverPreview) g_panel.hoverPreview->Leave();
                NotifyGifPointerExited(rowHash);
            });
            retryDetails.Click([rowHash, mediaImage](auto const &, auto const &) {
                if (const auto current = FindCard(rowHash); current && current->image == mediaImage) RequestCardDetails(rowHash, true);
            });
            retryDetails.Tapped([](auto const &, auto const &args) { args.Handled(true); });
            retryDetails.DoubleTapped([](auto const &, auto const &args) { args.Handled(true); });
            mediaFrame.SizeChanged([rowHash](auto const &sender, auto const &) {
                if (auto *current = FindCard(rowHash); current && current->mediaFrame == sender) ApplyNaturalImageBounds(*current);
            });
            surface.DragStarting([rowHash](auto const &sender, auto const &args) {
                if (!HistoryRowsCurrent() || g_queueSelectionMode || IsCardAction(args.OriginalSource()) || !g_panel.cardDrag) {
                    args.Cancel(true);
                    return;
                }
                for (auto node = args.OriginalSource().try_as<DependencyObject>();
                     node && node != sender.as<DependencyObject>(); node = Media::VisualTreeHelper::GetParent(node)) {
                    if (node.try_as<Primitives::ScrollBar>() || node.try_as<Primitives::Thumb>()) {
                        args.Cancel(true);
                        return;
                    }
                }
                g_suppressDragTap = true;
                StopActiveGif(true);
                (void)SendRequest(L"previewDismiss");
                const auto current = FindCard(rowHash);
                if (!current) { args.Cancel(true); return; }
                g_panel.cardDrag->Start(sender.as<UIElement>(), args, rowHash, std::wstring{current->itemType},
                    current->isRichText || current->richBadgeFrame.Visibility() == Visibility::Visible);
            });
            surface.DropCompleted([](auto const &sender, auto const &args) {
                if (g_panel.cardDrag) g_panel.cardDrag->Finish(sender.as<UIElement>(), args.DropResult());
            });
            surface.AddHandler(UIElement::PointerPressedEvent(), winrt::box_value(Input::PointerEventHandler{
                [](auto const &, auto const &) { g_suppressDragTap = false; }}), true);
            pinButton.Click([target](auto const &, auto const &) {
                if (const auto *current = FindCard(target)) {
                    TriggerPinChange(target, !current->pinned);
                }
            });
            favoriteButton.Click([target](auto const &, auto const &) {
                if (const auto *current = FindCard(target)) {
                    TriggerFavoriteChange(target, !current->favorite);
                }
            });
            // 右键或 Shift+F10/菜单键触发上下文菜单时才按需构建，避免切标签同步构造 36 套菜单；
            // 统一使用 FlyoutShowOptions 与指针避让 ExclusionRect，避免独立弹窗直接落在静止光标下方触发 WinUI #12516/#8829。
            surface.ContextRequested([rowHash](auto const &,
                winrt::Microsoft::UI::Xaml::Input::ContextRequestedEventArgs const &args) {
                if (auto *current = FindCard(rowHash)) {
                    const auto flyout = EnsureCardContextMenu(*current, rowHash);
                    if (!flyout) return;
                    winrt::Windows::Foundation::Point point{};
                    if (args.TryGetPosition(current->surface, point)) {
                        ShowCardContextMenu(flyout, current->surface, point);
                    } else {
                        g_panel.menuInput->keyboardGesture = true;
                        ShowCardContextMenu(flyout, current->surface);
                    }
                    args.Handled(true);
                }
            });
            // Child actions must not bubble into the configured card paste gesture.
            pinButton.Tapped([](auto const &, auto const &args) { args.Handled(true); });
            pinButton.DoubleTapped([](auto const &, auto const &args) { args.Handled(true); });
            favoriteButton.Tapped([](auto const &, auto const &args) { args.Handled(true); });
            favoriteButton.DoubleTapped([](auto const &, auto const &args) { args.Handled(true); });
            const auto tapCard = [target](auto const &sender, auto const &args, bool doubleTap) {
                RunSafeXamlCallback("history_card_tap", [&] {
                    const auto source = args.OriginalSource();
                    if (g_suppressDragTap || IsCardAction(source) || IsCardScrollControl(source)) return;
                    const auto current = FindCard(target);
                    if (!current || current->surface != sender) return;
                    if (!HistoryRowsCurrent()) {
                        LogWinUiDiagnostic("history_tap_blocked", "reason=stale_results");
                        return;
                    }
                    if (!g_queueSelectionMode && doubleTap != g_singleClickPaste) {
                        if (SendRequest(L"paste", target.hash)) args.Handled(true);
                    } else if (!doubleTap) {
                        if (!g_queueSelectionMode) g_panel.history.SelectedIndex(static_cast<int>(current - g_panel.rows.data()));
                        g_panel.history.ScrollIntoView(current->frame);
                    }
                });
            };
            // 富文本/纯文本内部 ScrollViewer 可能先拦截冒泡点击事件；使用 handledEventsToo 并显式避开操作按钮与滚动条。
            surface.AddHandler(UIElement::TappedEvent(), winrt::box_value(Input::TappedEventHandler{
                [tapCard](auto const &sender, auto const &args) { tapCard(sender, args, false); }}), true);
            surface.AddHandler(UIElement::DoubleTappedEvent(), winrt::box_value(Input::DoubleTappedEventHandler{
                [tapCard](auto const &sender, auto const &args) { tapCard(sender, args, true); }}), true);
            winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
                surface, preview.empty() ? typeLabel : preview);

            newCardRequests.push_back(false);
            newRows.push_back(HistoryRowVisual{
                surface, header, type, mediaImage, typeText, previewText, source, tagsText,
                dimensionsText, pinButton, favoriteButton, mediaFrame, colorSwatch,
                contentIcon, body, timeText, cardActions, sourceIcon, sourceFrame,
                subtitleText, fileFormat, richFrame, richBadge, std::nullopt, std::move(tagIds), vpaste::winui::CardMenuExtras{}, shortcutHint});
            auto &visual = newRows.back();
            UpdateCardContent(visual, preview);
            visual.gifBadge = gifBadge;
            visual.richBadgeFrame = richBadgeFrame; visual.gifBadgeFrame = gifBadgeFrame;
            visual.frame = cardFrame; visual.summary = itemSummary;
            visual.pinned = pinned;
            visual.favorite = favorite;
            visual.imageMatte = imageMatte;
            visual.animatedImage = animatedImage;
            visual.filePresentation = filePresentation;
            visual.dimensionsFrame = dimensionsFrame;
            visual.fileInvalidBadge = fileInvalidBadge;
            visual.outline = outline; visual.hoverBorder = hoverBorder; visual.tagChip = tagChip;
            visual.autoPreview = std::move(autoPreview); visual.recordTags = recordTags;
            visual.isRichText = item.GetNamedBoolean(L"isRichText", false);
            visual.recordId = target.recordId;
            visual.detailFeedback = detailFeedback; visual.detailStatus = detailStatus; visual.retryDetails = retryDetails;
            HighlightCard(visual, nextHighlightTerms);
        }
        const bool hadHistoryFocus = operation == L"query" && HistoryHasFocus();
        queryStage = "query_reconcile_controls";
        // 重入保护 reconciling 使用 RAII 守卫在作用域退出时自动复位；
        // projectionDirty 专职标记控件树是否发生过半途失配，仅在完整提交后置 false，catch 绝不洗白。
        struct ScopedReconciling {
            bool &flag;
            explicit ScopedReconciling(bool &target) noexcept : flag(target) { flag = true; }
            ~ScopedReconciling() noexcept { flag = false; }
        };
        {
            ScopedReconciling reconcileGuard{g_historyView.reconciling};
            g_historyView.projectionDirty = true;
            if (operation == L"query") {
                // 列表重置前立即 0ms 停播旧单活跃动图并递增 viewEpoch，避免被淘汰行残留回调复活。
                StopActiveGif(true);
                // 替换旧行集合前，显式停止所有未被复用旧行的挂图超时计时器并撤销事件订阅。
                std::vector<bool> oldReused(g_panel.rows.size(), false);
                for (int oldIdx : reusablePlan) {
                    if (oldIdx >= 0 && static_cast<std::size_t>(oldIdx) < oldReused.size()) {
                        oldReused[static_cast<std::size_t>(oldIdx)] = true;
                    }
                }
                for (std::size_t oldIdx = 0; oldIdx < g_panel.rows.size(); ++oldIdx) {
                    if (!oldReused[oldIdx]) CancelCardBitmapLoad(g_panel.rows[oldIdx]);
                }
                // 先原子提交新行数据与高亮词，再 reconcile 控件并延迟刷新复用行的活控件属性。
                g_highlightTerms = std::move(nextHighlightTerms);
                g_panel.rows = std::move(newRows);
                g_hashes = std::move(newHashes);
                g_favorites = std::move(newFavorites);
                g_pinned = std::move(newPins);
                g_panel.cardRequested = std::move(newCardRequests);
                g_selectedHash.clear();
                const auto controls = g_panel.history.Items();
                // 修改 ListView.Items()（特别是 RemoveAt 删掉原选中卡片）之前，必须先清空单选 SelectedIndex，
                // 避免 WinUI 3 Selector 在删除活动选中 UIElement 后失步并在后续恢复 SelectedIndex 时抛 0x80070057。
                if (!g_queueSelectionMode && g_panel.history.SelectedIndex() != -1) {
                    g_panel.history.SelectedIndex(-1);
                }
                if (forceFullRebuild) {
                    // 脏投影自愈或同时存在增删的重排场景：清空后按顺序追加全新未挂载控件，彻底免疫 ItemsStackPanel 容器失步。
                    controls.Clear();
                    for (auto const &row : g_panel.rows) controls.Append(row.frame);
                } else {
                    for (auto index = controls.Size(); index > 0; --index) {
                        const auto frame = controls.GetAt(index - 1).as<winrt::Microsoft::UI::Xaml::FrameworkElement>();
                        if (std::none_of(g_panel.rows.begin(), g_panel.rows.end(),
                                [&](auto const &row) { return row.frame == frame; })) controls.RemoveAt(index - 1);
                    }
                    for (std::uint32_t index = 0; index < g_panel.rows.size(); ++index) {
                        const auto frame = g_panel.rows[index].frame;
                        if (index < controls.Size() && controls.GetAt(index) == frame) continue;
                        controls.InsertAt(index, frame);
                    }
                }
                const auto refreshNow = static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                    std::chrono::system_clock::now().time_since_epoch()).count());
                for (auto const &ref : reusedRowsToRefresh) {
                    auto &visual = g_panel.rows[ref.newIndex];
                    if (ref.resetIncompleteDetail) {
                        ResetIncompleteRetainedCardDetail(visual);
                        if (ref.newIndex < g_panel.cardRequested.size()) g_panel.cardRequested[ref.newIndex] = false;
                    }
                    HighlightCard(visual);
                    visual.shortcutHint.Child().as<winrt::Microsoft::UI::Xaml::Controls::TextBlock>().Text(
                        L"Alt+" + std::to_wstring(ref.newIndex + 1));
                    visual.shortcutHint.Visibility(g_altHints && ref.newIndex < 9
                        ? winrt::Microsoft::UI::Xaml::Visibility::Visible : winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
                    visual.time.Text(FormatCardTime(ref.timeMs, refreshNow));
                }
                if (animateResults) for (std::size_t index = 0; index < g_panel.rows.size(); ++index)
                    AnimateResultBatch(g_panel.rows[index].frame, index);
            } else {
                // queryMore 先追加控件成功再写入模型向量，杜绝 Items 与 rows 静默长度错位。
                const auto controls = g_panel.history.Items();
                for (std::size_t i = 0; i < newRows.size(); ++i) {
                    const auto frame = newRows[i].frame;
                    controls.Append(frame);
                    g_hashes.push_back(std::move(newHashes[i]));
                    g_favorites.push_back(newFavorites[i]);
                    g_pinned.push_back(newPins[i]);
                    g_panel.cardRequested.push_back(newCardRequests[i]);
                    g_panel.rows.push_back(std::move(newRows[i]));
                    if (g_queueSelectionMode && std::find(g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(),
                        g_hashes.back()) != g_queueSelectedHashes.end()) g_panel.history.SelectedItems().Append(frame);
                }
                g_highlightTerms = std::move(nextHighlightTerms);
            }
            // 所有卡片构建与控件树提交均成功后，统一原子提交分页游标；
            // 若原为脏态则只有全量 query 重建完整成功才允许清除 projectionDirty。
            g_nextPinned = nextPinned;
            g_nextPinnedAt = nextPinnedAt;
            g_nextId = nextId;
            g_nextTime = nextTime;
            g_hasMore = nextHasMore;
            g_historyLoading = false;
            g_historyFailed = false;
            if (operation == L"query" || !wasDirty) {
                g_historyView.projectionDirty = false;
            }
        }
        SyncRealizedCardDetails();
        // 先在内存中确定目标逻辑选区，并优先完成卡片着色与状态刷新，确保任何原生选区/滚动异常
        // 绝不会跳过 ApplyRowTheme 留下透明空白卡片，也不会将已提交的最新列表误标为查询失败。
        std::optional<int> targetSelectedIndex;
        std::optional<std::wstring> pendingPinTarget;
        bool shouldScrollPendingPin = false;
        if (operation == L"query" && !g_queueSelectionMode) {
            if (!g_hashes.empty()) {
                const auto pendingPin = std::exchange(g_pendingPinSelection, std::nullopt);
                const auto preferredHash = pendingPin ? *pendingPin : selectionToRestore;
                const auto found = std::find(g_hashes.begin(), g_hashes.end(), preferredHash);
                int selectedIndex = 0;
                if (found != g_hashes.end()) {
                    selectedIndex = static_cast<int>(std::distance(g_hashes.begin(), found));
                } else if (recordToRestore) {
                    const auto record = std::find_if(g_panel.rows.begin(), g_panel.rows.end(),
                        [&](auto const &row) { return row.recordId == recordToRestore; });
                    if (record != g_panel.rows.end()) selectedIndex = static_cast<int>(std::distance(g_panel.rows.begin(), record));
                    else if (sameQuery && previousSelectedIndex >= 0)
                        selectedIndex = std::min(previousSelectedIndex, static_cast<int>(g_hashes.size()) - 1);
                } else if (sameQuery && previousSelectedIndex >= 0) {
                    // 当前选中的记录被删除且同条件刷新后，将焦点回落到相邻下标而非无条件跳回首条。
                    selectedIndex = std::min(previousSelectedIndex, static_cast<int>(g_hashes.size()) - 1);
                }
                g_selectedHash = g_hashes[static_cast<std::size_t>(selectedIndex)];
                targetSelectedIndex = selectedIndex;
                if (pendingPin && found != g_hashes.end() && g_panel.rows[static_cast<std::size_t>(selectedIndex)].frame) {
                    pendingPinTarget = *pendingPin;
                    shouldScrollPendingPin = selectedIndex != 0;
                }
            } else {
                g_pendingPinSelection.reset();
            }
        }
        queryStage = "query_style_cards";
        UpdateHistoryCount();
        g_panel.more.IsEnabled(g_hasMore);
        UpdateQueueSelectionControls();
        UpdateHistoryState();
        ApplyRowTheme();
        g_historyView.renderedItems = operation == L"query" ? items.Stringify() : L"";
        UpdateCardPreviewMotion();

        queryStage = "query_restore_selection";
        // 原生 ListView 在同一 UI 帧执行 RemoveAt + InsertAt 后，虚拟化容器映射可能尚未经历布局更新；
        // 选区与滚动属于辅助视图状态，若同步调用抛出 E_INVALIDARG (0x80070057) 等 WinUI 瞬态错误，
        // 必须退化为下一帧布局后补偿对齐，绝不可将已完整提交的最新历史列表污染为查询失败态。
        auto scheduleDeferredSelectionSync = [queryId = id](std::wstring targetHash, bool scrollIntoView) {
            if (!g_panel.root) return;
            g_panel.root.DispatcherQueue().TryEnqueue(
                winrt::Microsoft::UI::Dispatching::DispatcherQueuePriority::Normal,
                [queryId, targetHash = std::move(targetHash), scrollIntoView]() noexcept {
                    RunSafeXamlCallback("history_deferred_selection_sync", [&] {
                        if (g_historyView.visibleQueryId != queryId || g_queueSelectionMode ||
                            !HistoryRowsCurrent() || g_selectedHash != targetHash) return;
                        const auto it = std::find(g_hashes.begin(), g_hashes.end(), targetHash);
                        if (it == g_hashes.end()) return;
                        const auto idx = static_cast<std::size_t>(std::distance(g_hashes.begin(), it));
                        if (idx >= g_panel.rows.size() || idx >= g_panel.history.Items().Size()) return;
                        const bool prevUpdating = std::exchange(g_updatingHistorySelection, true);
                        try {
                            g_panel.history.SelectedIndex(static_cast<int>(idx));
                        } catch (const winrt::hresult_error &err) {
                            LogWinUiError("query_deferred_selection_index", err.code(), winrt::to_string(err.message()));
                            try {
                                g_panel.history.SelectedItem(g_panel.rows[idx].frame);
                            } catch (const winrt::hresult_error &) {}
                        }
                        g_updatingHistorySelection = prevUpdating;
                        if (scrollIntoView && g_panel.rows[idx].frame) {
                            try {
                                HistoryViewportInput();
                                g_panel.history.ScrollIntoView(g_panel.rows[idx].frame);
                            } catch (const winrt::hresult_error &err) {
                                LogWinUiError("query_deferred_selection_scroll", err.code(), winrt::to_string(err.message()));
                            }
                        }
                        for (std::size_t i = 0; i < g_panel.rows.size(); ++i) UpdateCardOutline(i);
                    });
                });
        };
        if (operation == L"query") {
            if (g_queueSelectionMode) {
                queryStage = "query_restore_selection_queue";
                try {
                    for (std::size_t index = 0; index < g_hashes.size(); ++index) {
                        if (std::find(g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(),
                                      g_hashes[index]) != g_queueSelectedHashes.end()) {
                            const auto item = g_panel.history.Items().GetAt(static_cast<std::uint32_t>(index));
                            std::uint32_t selectedIndex = 0;
                            if (!g_panel.history.SelectedItems().IndexOf(item, selectedIndex))
                                g_panel.history.SelectedItems().Append(item);
                        }
                    }
                } catch (const winrt::hresult_error &err) {
                    LogWinUiError("query_restore_selection_queue", err.code(), winrt::to_string(err.message()));
                }
            } else if (targetSelectedIndex.has_value()) {
                const int selectedIndex = *targetSelectedIndex;
                bool selectionSynced = false;
                queryStage = "query_restore_selection_index";
                try {
                    g_panel.history.SelectedIndex(selectedIndex);
                    selectionSynced = true;
                } catch (const winrt::hresult_error &err) {
                    // WinUI 3 ItemsStackPanel 同帧增删 UIElement 后同步设 SelectedIndex 可能抛出 0x80070057；
                    // 严禁同帧强行重试污染容器状态，交由下一帧布局完成后补偿对齐，避免触发 FailHistoryQuery 锁死面板。
                    char diag[160]{};
                    std::snprintf(diag, sizeof(diag), "hr=0x%08X index=%d rows=%zu deferred=1",
                        static_cast<unsigned>(err.code()), selectedIndex, g_panel.rows.size());
#ifdef _DEBUG
                    std::fprintf(stderr, "WinUI selection deferred: %s\n", diag);
#endif
                    LogWinUiDiagnostic("history_selection_deferred", diag);
                    scheduleDeferredSelectionSync(g_selectedHash, shouldScrollPendingPin);
                }
                if (pendingPinTarget.has_value()) {
                    queryStage = "query_restore_selection_scroll";
                    if (selectedIndex == 0) {
                        QueueHistoryOffset(0, id);
                    } else if (selectionSynced && g_panel.rows[static_cast<std::size_t>(selectedIndex)].frame) {
                        try {
                            HistoryViewportInput();
                            g_panel.history.ScrollIntoView(g_panel.rows[static_cast<std::size_t>(selectedIndex)].frame);
                        } catch (const winrt::hresult_error &err) {
                            LogWinUiError("query_restore_selection_scroll", err.code(), winrt::to_string(err.message()));
                            scheduleDeferredSelectionSync(g_selectedHash, true);
                        }
                    }
                }
            }
        }
        queryStage = "query_restore_selection_editor";
        if (editorTarget) {
            try {
                if (SelectEditorOrigin(*editorTarget)) ScheduleEditorReturnFocus(*editorTarget, id);
            } catch (const winrt::hresult_error &err) {
                LogWinUiError("query_restore_selection_editor", err.code(), winrt::to_string(err.message()));
            }
        }
        g_updatingHistorySelection = false;
        for (std::size_t i = 0; i < g_panel.rows.size(); ++i) UpdateCardOutline(i);
        if (g_pendingFavoriteBounce) {
            const auto pending = std::exchange(g_pendingFavoriteBounce, std::nullopt);
            if (const auto *card = FindCard(pending->first); card && card->favorite == pending->second && card->favoriteButton) {
                if (const auto glyph = card->favoriteButton.Content().try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>()) {
                    vpaste::winui::AnimatePulseScale(glyph, 1.22f, 0.18, vpaste::winui::FavoriteBounceResource);
                }
            }
        }
        if (g_pendingPinBounce) {
            const auto pending = std::exchange(g_pendingPinBounce, std::nullopt);
            if (const auto *card = FindCard(pending->first); card && card->pinned == pending->second && card->pinButton) {
                if (const auto glyph = card->pinButton.Content().try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>()) {
                    vpaste::winui::AnimatePulseScale(glyph, 1.22f, 0.18, vpaste::winui::PinBounceResource);
                }
            }
        }
        if (hadHistoryFocus && HistoryWindowForeground() && PanelVisible() && g_panel.history && g_panel.history.IsLoaded()) {
            // 旧卡片容器刚被 RemoveAt 从树中移除时，WinUI 会把焦点回落到顶栏首控件；
            // 立即将焦点锚定回历史列表并在下一帧精确定位新选中卡片。
            if (g_panel.historyScroll) g_panel.historyScroll.BringIntoViewOnFocusChange(false);
            g_panel.history.Focus(winrt::Microsoft::UI::Xaml::FocusState::Programmatic);
            if (!g_hashes.empty()) ScheduleHistoryFocus();
        }
#ifdef _DEBUG
        if (operation == L"query") std::fprintf(stderr, "WinUI query render: id=%llu rows=%zu applyMs=%.2f\n",
            static_cast<unsigned long long>(id), g_panel.rows.size(),
            std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - responseStarted).count());
#endif
        if (removedTabFallback && !g_queueSelectionMode) {
            if (g_selectedHash.empty() || (!selectionToRestore.empty() && !FindCard(CardTarget{selectionToRestore, recordToRestore})))
                (void)SendRequest(L"previewDismiss");
        } else if (!g_queueSelectionMode && g_selectedHash.empty()) (void)SendRequest(L"previewDismiss");
        else if (operation == L"query" && PanelVisible() &&
                 (resetSelection || resetViewport || g_selectedHash != selectionToRestore)) {
            RequestSelectedPreview(L"previewSelect");
        }
        if (operation == L"query") CompletePendingSubmit(id);
        if (operation == L"query" || operation == L"queryMore") SyncVisibleLinkPreviews();
    } catch (const winrt::hresult_error &error) {
        g_updatingHistorySelection = false;
        const auto messageText = winrt::to_string(error.message());
        std::fprintf(stderr, "WinUI response failed: stage=%s hr=0x%08X %s\n", queryStage, static_cast<unsigned>(error.code()), messageText.c_str());
        LogWinUiError(
            applyingQuery ? "receive_query_response" : (applyingQueryMore ? "receive_query_more_response" : "receive_response"),
            error.code(),
            messageText);
        if (g_panel.status) {
            g_panel.status.Text(error.message());
            if (applyingQuery) {
                g_historyView.renderedItems = L"";
                LogWinUiError(queryStage, error.code());
                FailHistoryQuery(error.message());
            } else if (applyingQueryMore) {
                g_historyLoading = false;
                g_historyView.pageFailed = true;
                g_historyView.lastAutoCursor.reset();
                g_panel.more.IsEnabled(g_hasMore);
                UpdateHistoryState();
                ShowFeedback(g_panel.status.Text(), true);
                LogWinUiError(queryStage, error.code());
            }
        }
    } catch (...) {
        g_updatingHistorySelection = false;
        LogWinUiError(
            applyingQuery ? "receive_query_response" : (applyingQueryMore ? "receive_query_more_response" : "receive_response"),
            winrt::to_hresult(),
            "unknown exception");
        if (g_panel.status) {
            g_panel.status.Text(Text(L"Could not display clipboard history"));
            if (applyingQuery) {
                g_historyView.renderedItems = L"";
                LogWinUiError(queryStage, winrt::to_hresult());
                FailHistoryQuery(g_panel.status.Text());
            } else if (applyingQueryMore) {
                g_historyLoading = false;
                g_historyView.pageFailed = true;
                g_historyView.lastAutoCursor.reset();
                g_panel.more.IsEnabled(g_hasMore);
                UpdateHistoryState();
                ShowFeedback(g_panel.status.Text(), true);
                LogWinUiError(queryStage, winrt::to_hresult());
            }
        }
    }
}

void PrepareMainShow() {
    g_searchComposing = false;
    if (!g_behavior.retainPosition) {
        g_historyView.resetOnShow = true;
        QueueHistoryOffset(0, g_latestHistoryRequestId);
        if (!g_queueSelectionMode) { g_selectedHash.clear(); g_panel.history.SelectedIndex(-1); }
    } else QueueHistoryOffset(HistoryOffset(), g_latestHistoryRequestId);
    if (!g_behavior.retainSearch) {
        SetSearchText(L"");
        g_panel.search.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
    }
    if (g_searchTimer && g_searchTimer.IsRunning()) g_searchTimer.Stop();
    if (!g_behavior.retainCategory) SelectBuiltinCategory(0, false);
}

void SetTutorialInteraction(bool active) {
    g_panel.history.Opacity(active ? 0 : 1);
    g_panel.emptyState.Opacity(active ? 0 : 1);
    g_panel.selectionBar.Opacity(active ? 0 : 1);
    g_panel.loading.Opacity(active ? 0 : 1);
    g_panel.staleHistory.Opacity(active ? 0 : 1);
    g_panel.staleHistory.IsHitTestVisible(!active);
    g_panel.history.IsHitTestVisible(!active);
    g_panel.emptyState.IsHitTestVisible(!active);
    g_panel.selectionBar.IsHitTestVisible(!active);
    g_panel.header.IsHitTestVisible(!active);
}

void RemoveTutorial() {
    if (g_panel.onboarding) {
        std::uint32_t index = 0;
        if (g_panel.root.Children().IndexOf(g_panel.onboarding->Root(), index)) g_panel.root.Children().RemoveAt(index);
        g_panel.onboarding.reset();
        SetTutorialInteraction(false);
    }
    if (g_tutorialPreviewFilters) {
        g_tutorialPreviewFilters.reset();
        RebuildDynamicTabs();
    }
}

void StopInactiveOutsideClickMonitor() noexcept {
    if (g_inactiveOutsideClickTimerActive && g_panel.window && IsWindow(g_panel.window)) {
        KillTimer(g_panel.window, kInactiveOutsideClickTimer);
    }
    g_inactiveOutsideClickTimerActive = false;
    g_inactiveOutsideClickDetector.Reset(false);
}

void StartInactiveOutsideClickMonitor() noexcept {
    if (!g_panel.window || !IsWindow(g_panel.window) ||
        g_panel.tagManagerViewActive || g_sizePreviewActive || g_hiddenForCardDrag) {
        StopInactiveOutsideClickMonitor();
        return;
    }
    const auto input = vpaste::winui::SampleInactivePanelInput();
    g_inactiveOutsideClickDetector.Reset(input.down, input.foreground);
    if (!g_inactiveOutsideClickTimerActive) {
        g_inactiveOutsideClickTimerActive =
            SetTimer(g_panel.window, kInactiveOutsideClickTimer, kInactiveOutsideClickIntervalMs, nullptr) != 0;
    }
}

bool HandleInactiveOutsideClickObservation(
    vpaste::winui::InactivePanelInput input, POINT cursor) noexcept {
    if (!g_panel.window || !IsWindow(g_panel.window)) {
        StopInactiveOutsideClickMonitor();
        return false;
    }
    const bool foreground = input.foreground == g_panel.window;
    if (foreground || !PanelVisible() || g_hiddenForCardDrag) {
        StopInactiveOutsideClickMonitor();
        return false;
    }
    RECT bounds{};
    if (!GetWindowRect(g_panel.window, &bounds)) return false;
    const vpaste::winui::InactiveOutsideClickGuard guard{
        .visible = PanelVisible(),
        .foreground = foreground,
        .tagManagerViewActive = g_panel.tagManagerViewActive,
        .hiddenForCardDrag = g_hiddenForCardDrag,
        .sizePreviewActive = g_sizePreviewActive,
        .deleteConfirmationOpen = g_deleteConfirmationOpen,
        .nativeEditorOpen = NativeEditorOpen(),
    };
    if (!g_inactiveOutsideClickDetector.Observe(input, cursor, bounds, guard)) return false;
#ifdef _DEBUG
    if (AcrylicTunerLockActive()) return false;
#endif
    (void)SendRequest(L"panelBlur");
    return true;
}

void HandleInactiveOutsideClickPoll() noexcept {
    if (!g_inactiveOutsideClickTimerActive) return;
    auto input = vpaste::winui::SampleInactivePanelInput();
    POINT cursor{};
    if (!GetCursorPos(&cursor)) input.down = input.pressedSinceLastPoll = false;
    (void)HandleInactiveOutsideClickObservation(input, cursor);
}

void ApplyDockVisibility(bool visible, bool entering, bool animate) {
    try { g_panel.dockMotion->SetVisible(visible, animate && !g_panel.tagManagerViewActive); }
    catch (winrt::hresult_error const &error) {
        std::fprintf(stderr, "WinUI visibility failed: 0x%08X\n", static_cast<unsigned>(error.code()));
        LogWinUiError("dock_motion_set_visible", error.code(), winrt::to_string(error.message()));
        ShowWindow(g_panel.window, visible ? SW_SHOW : SW_HIDE);
    }
    if (visible) {
        const bool activated = vpaste::winui::ActivateWindowFromBackground(g_panel.window);
        const bool isForeground = activated && GetForegroundWindow() == g_panel.window;
        if (g_panel.acrylicBackdrop) g_panel.acrylicBackdrop->SetInputActive(isForeground);
        if (isForeground) {
            StopInactiveOutsideClickMonitor();
        } else if (!g_panel.tagManagerViewActive && !g_sizePreviewActive) {
            StartInactiveOutsideClickMonitor();
        }
        if (g_panel.onboarding) g_panel.onboarding->Shown();
        if (entering && !g_panel.tagManagerViewActive)
            ShowAltHints((GetAsyncKeyState(VK_MENU) & 0x8000) != 0 &&
                ((GetAsyncKeyState(VK_CONTROL) | GetAsyncKeyState(VK_LWIN) | GetAsyncKeyState(VK_RWIN)) & 0x8000) == 0);
        if (entering && !g_panel.onboarding) ScheduleHistoryFocus();
        UpdateCardPreviewMotion();
    } else {
        StopInactiveOutsideClickMonitor();
    }
}

void CancelDockReveal() {
    g_panel.dockRendered.revoke();
    if (const auto timer = std::exchange(g_panel.dockRevealTimer, 0)) KillTimer(g_panel.window, timer);
    StopInactiveOutsideClickMonitor();
    g_panel.refreshHistoryOnReveal = false;
    g_panel.refreshTagsOnReveal = false;
}

void FinishDockReveal(std::uint64_t generation, [[maybe_unused]] bool rendered) noexcept {
    if (!g_panel.dockRevealTimer || g_panel.dockRevealGeneration != generation) return;
    const bool refreshHistory = g_panel.refreshHistoryOnReveal;
    const bool refreshTags = g_panel.refreshTagsOnReveal;
    try {
        CancelDockReveal();
        g_panel.dockFramePresented = true;
#ifdef _DEBUG
        std::fprintf(stderr, "WinUI first dock frame: rendered=%d\n", rendered);
#endif
        ApplyDockVisibility(true, true, g_panel.dockRevealAnimate);
    } catch (...) {
        LogWinUiError("dock_first_frame_reveal", winrt::to_hresult());
        ShowWindow(g_panel.window, SW_SHOW);
    }
    if (refreshHistory) PostMessageW(g_panel.window, kRefreshHistory, 0, 0);
    if (refreshTags) PostMessageW(g_panel.window, kRefreshTags, 0, 0);
    ScheduleVisibleLinkPreviewSync();
}

constexpr std::chrono::milliseconds kDockRevealTimeout{80};

bool PrepareDockReveal(bool animate) {
    using winrt::Microsoft::UI::Xaml::Media::CompositionTarget;
    using winrt::Windows::Foundation::AsyncStatus;
    if (g_panel.acrylicBackdrop) g_panel.acrylicBackdrop->SetInputActive(true);
    try {
        const auto compositor = CompositionTarget::GetCompositorForCurrentThread();
        if (!compositor) return false;
        const auto commit = compositor.RequestCommitAsync();
        // Established windows already retain a rendered frame. Commit updated
        // state without adding a render wait to the usual show/reversal path.
        if (g_panel.dockFramePresented || IsWindowVisible(g_panel.window) || g_sizePreviewActive) return false;
        const auto generation = ++g_panel.dockRevealGeneration;
        const auto window = g_panel.window;
        g_panel.dockRendered = CompositionTarget::Rendered(winrt::auto_revoke,
            [commit, window, generation](auto const &, auto const &) noexcept {
                try {
                    const auto content = g_panel.xamlSource.Content().try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>();
                    if (commit.Status() == AsyncStatus::Completed && content && content.IsLoaded()) {
                        // Leave the render callback before mapping/activating the HWND.
                        PostMessageW(window, kDockRevealReady, generation, 0);
                    }
                } catch (...) { LogWinUiError("dock_first_frame_render", winrt::to_hresult()); }
            });
        g_panel.dockRevealAnimate = animate;
        g_panel.dockRevealTimer = SetTimer(window, generation, static_cast<UINT>(kDockRevealTimeout.count()), nullptr);
        winrt::check_bool(g_panel.dockRevealTimer != 0);
        return true;
    } catch (...) {
        CancelDockReveal();
        LogWinUiError("dock_first_frame_prepare", winrt::to_hresult());
        return false;
    }
}

void SetVisible(bool visible, bool freshShow = true, bool animate) noexcept {
    if (g_hiddenForCardDrag) {
        // 拖拽自动隐藏期间禁止任意路径重显窗口或误杀进行中的卡片拖拽会话。
        return;
    }
    // 将整个可见性切换路径纳入 try/catch，避免 noexcept 函数内任意 WinRT 异常触发 std::terminate()。
    try {
        if (g_panel.dockRevealTimer) {
            if (visible) return;
            CancelDockReveal();
            if (g_panel.acrylicBackdrop) g_panel.acrylicBackdrop->SetInputActive(false);
        }
        if (!visible) {
            StopInactiveOutsideClickMonitor();
            StopActiveGif(true);
            g_activeGif.pointerHash.clear();
            g_activeGif.lastPointerPoint.reset();
            g_activeGif.historyScrolling = false;
            g_activeGif.menuOpenDepth = 0;
            g_activeGif.sharedPreviewOpen = false;
            UpdateCardPreviewMotion(false);
            CancelPendingCardBitmapLoadsOnHide();
        }
        if (g_panel.root) g_panel.root.IsHitTestVisible(visible);
        if (!visible) CancelHoverPreview();
        if (!visible && !g_panel.tagManagerViewActive) g_historyView.parkedOffset = HistoryOffset();
        if (!visible) ShowAltHints(false);
        if (!visible) g_searchSubmitRequestId = 0;
        if (!visible) {
            g_latestPreviewRequestId = 0;
            g_queuePreviewFocus.reset();
            g_textEditorReturnAfterQuery.reset();
            g_historyView.removedTabFallback.reset();
        }
        if (!visible && g_panel.imageExport) g_panel.imageExport->Cancel();
        if (!visible && g_panel.appActions) g_panel.appActions->Deactivate();
        if (!visible && g_panel.deletionDialog) g_panel.deletionDialog.Hide();
        if (!visible && g_panel.filterEditor) g_panel.filterEditor->Hide();
        if (!visible && g_panel.recordTagEditor) g_panel.recordTagEditor->Hide();
        if (!visible) {
            if (g_panel.addTag) {
                if (const auto menu = g_panel.addTag.Flyout()) menu.Hide();
            }
            for (auto const &row : g_panel.rows)
                if (const auto menu = row.contextMenu) menu.Hide();
            if (g_panel.customTabs) {
                for (auto const &tab : g_panel.customTabs.Items())
                    if (const auto menu = DynamicTabMenu(tab)) menu.Hide();
            }
        }
        if (!visible && g_panel.cardDrag && !g_hiddenForCardDrag) {
            g_historyRefreshAfterDrag = false;
            g_panel.cardDrag->Cancel();
        }
        if (!visible) DismissFeedback();
        if (!visible) HideLoadingIndicator();
        if (g_panel.window != nullptr) {
            const bool entering = visible && (!g_panel.dockMotion->Visible() || IsIconic(g_panel.window));
            // 仅在休眠唤醒后的首次显示路径落盘脱敏诊断上下文，不改变原有显示与动画逻辑。
            if (entering) {
                if (const auto resumeContext = g_powerLifecycle.ConsumeFirstShowAfterResume(GetTickCount64())) {
                    LogPowerResumeFirstShow(*resumeContext, freshShow);
                }
            }
            if (entering && freshShow && !g_panel.tagManagerViewActive && !g_panel.onboarding) PrepareMainShow();
            if (entering) g_panel.root.UpdateLayout();
            // Publish logical visibility immediately, as during the dock slide.
            // The cold render callback owns only physical reveal and activation.
            if (!entering || !PrepareDockReveal(animate)) {
                if (visible) g_panel.dockFramePresented = true;
                ApplyDockVisibility(visible, entering, animate);
            }
        }
    } catch (winrt::hresult_error const &error) {
        std::fprintf(stderr, "WinUI SetVisible(%d) failed: 0x%08X %s\n",
            visible ? 1 : 0, static_cast<unsigned>(error.code()), winrt::to_string(error.message()).c_str());
        LogWinUiError(visible ? "set_visible_show" : "set_visible_hide", error.code(), winrt::to_string(error.message()));
        if (g_panel.window != nullptr) {
            ShowWindow(g_panel.window, visible ? SW_SHOW : SW_HIDE);
        }
    } catch (...) {
        const auto hr = winrt::to_hresult();
        std::fprintf(stderr, "WinUI SetVisible(%d) failed: 0x%08X\n",
            visible ? 1 : 0, static_cast<unsigned>(hr.value));
        LogWinUiError(visible ? "set_visible_show" : "set_visible_hide", hr);
        if (g_panel.window != nullptr) {
            ShowWindow(g_panel.window, visible ? SW_SHOW : SW_HIDE);
        }
    }
    if (g_linkPreviewVisible != visible) {
        g_linkPreviewVisible = visible;
        ++g_visibleLinkPreviewSession;
    }
    if (const auto visibilityCb = SnapshotVisibilityCallback()) visibilityCb(visible);
    if (visible) SyncRealizedCardDetails();
    if (visible) ScheduleVisibleLinkPreviewSync();
    if (visible) SyncActiveGifPlayback();
}

bool CanHidePanelForCardDrag() noexcept {
    return g_panel.cardDrag && g_panel.cardDrag->Active() && g_panel.cardDrag->Ready() &&
        !g_hiddenForCardDrag && PanelVisible() && !g_panel.tagManagerViewActive && !g_sizePreviewActive;
}

void HidePanelForCardDrag() noexcept {
    if (g_hiddenForCardDrag) return;
    g_hiddenForCardDrag = true;
    if (g_panel.cardDrag) g_panel.cardDrag->StopBoundaryPolling();
    try {
        StopInactiveOutsideClickMonitor();
        StopActiveGif(true);
        if (g_panel.dockRevealTimer) CancelDockReveal();
        UpdateCardPreviewMotion(false);
        CancelPendingCardBitmapLoadsOnHide();
        if (g_panel.root) g_panel.root.IsHitTestVisible(false);
        CancelHoverPreview();
        if (!g_panel.tagManagerViewActive) g_historyView.parkedOffset = HistoryOffset();
        ShowAltHints(false);
        g_searchSubmitRequestId = 0;
        DismissFeedback();
        HideLoadingIndicator();
        // 严禁调用 g_panel.cardDrag->Cancel() 或卸载 xamlSource.Content()，确保 OLE 拖拽会话及数据存活。
        // 隐藏动作集中封装在此处（animate = false 直接 SW_HIDE 并停回 dock.top），
        // 若后续物理桌面需切换虚拟桌面外停靠兜底方案，仅修改此处即可。
        if (g_panel.dockMotion) {
            g_panel.dockMotion->SetVisible(false, false);
        } else if (g_panel.window != nullptr) {
            ShowWindow(g_panel.window, SW_HIDE);
        }
    } catch (winrt::hresult_error const &error) {
        std::fprintf(stderr, "WinUI HidePanelForCardDrag failed: 0x%08X %s\n",
            static_cast<unsigned>(error.code()), winrt::to_string(error.message()).c_str());
        LogWinUiError("hide_panel_for_card_drag", error.code(), winrt::to_string(error.message()));
        if (g_panel.window != nullptr) ShowWindow(g_panel.window, SW_HIDE);
    } catch (...) {
        const auto hr = winrt::to_hresult();
        std::fprintf(stderr, "WinUI HidePanelForCardDrag failed: 0x%08X\n",
            static_cast<unsigned>(hr.value));
        LogWinUiError("hide_panel_for_card_drag", hr);
        if (g_panel.window != nullptr) ShowWindow(g_panel.window, SW_HIDE);
    }
    g_linkPreviewVisible = false;
    ++g_visibleLinkPreviewSession;
    if (const auto visibilityCb = SnapshotVisibilityCallback()) {
        visibilityCb(false);
    }
}

bool MaybeHidePanelForCardDrag() noexcept {
    if (g_hiddenForCardDrag) return true;
    if (!g_panel.cardDrag || !g_panel.cardDrag->Active()) return true;
    if (!CanHidePanelForCardDrag() || !g_panel.window) return false;
    RECT panelRect{};
    if (!GetWindowRect(g_panel.window, &panelRect)) return false;
    POINT cursorPt{};
#ifdef _DEBUG
    if (g_testDragCursorOverride) {
        cursorPt = *g_testDragCursorOverride;
    } else if (!GetCursorPos(&cursorPt)) {
        return false;
    }
#else
    if (!GetCursorPos(&cursorPt)) return false;
#endif
    if (!vpaste::winui::IsCursorOutsidePanelRect(panelRect, cursorPt)) return false;
    HidePanelForCardDrag();
    return true;
}

int32_t SetSizePreviewWindow(bool visible, bool restoreVisible) noexcept {
    if (g_hiddenForCardDrag) return S_OK;
    if (!g_panel.window || !g_panel.root || !IsWindow(g_panel.window)) return E_UNEXPECTED;
    try {
        // Apply the accepted show before the size preview takes HWND ownership.
        FinishDockReveal(g_panel.dockRevealGeneration, false);
        if (visible) {
            StopInactiveOutsideClickMonitor();
            if (!g_sizePreviewActive) {
                g_sizePreviewRestoreHitTestVisible = g_panel.root.IsHitTestVisible();
                // The non-interactive preview takes position ownership from
                // any unfinished dock slide before it becomes visible.
                g_panel.dockMotion->Suspend();
                ApplyActiveLayout();
            }
            if (!SetWindowPos(g_panel.window, HWND_TOPMOST, 0, 0, 0, 0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)) {
                return HRESULT_FROM_WIN32(GetLastError());
            }
            g_panel.root.IsHitTestVisible(false);
            g_sizePreviewActive = true;
            ShowWindow(g_panel.window, SW_SHOWNOACTIVATE);
        } else {
            g_sizePreviewActive = false;
            g_panel.root.IsHitTestVisible(g_sizePreviewRestoreHitTestVisible);
            if (restoreVisible && !SetWindowPos(g_panel.window, HWND_TOPMOST, 0, 0, 0, 0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE)) {
                const auto error = HRESULT_FROM_WIN32(GetLastError());
                ShowWindow(g_panel.window, SW_SHOWNOACTIVATE);
                return error;
            }
            ShowWindow(g_panel.window, restoreVisible ? SW_SHOWNOACTIVATE : SW_HIDE);
            g_sizePreviewRestoreHitTestVisible = true;
        }
        return S_OK;
    } catch (...) {
        g_sizePreviewActive = false;
        try {
            if (g_panel.root) g_panel.root.IsHitTestVisible(g_sizePreviewRestoreHitTestVisible);
        } catch (...) {}
        ShowWindow(g_panel.window, restoreVisible ? SW_SHOWNOACTIVATE : SW_HIDE);
        return winrt::to_hresult();
    }
}

void ShowQueueWithoutActivation() noexcept {
    if (!g_queueViewActive || !g_panel.queueWindow) return;
    try {
        g_panel.queueWindow->Show(g_dockedLayout.panelScale);
    } catch (winrt::hresult_error const &error) {
        LogWinUiError("show_queue_without_activation", error.code(), winrt::to_string(error.message()));
        try {
            if (g_panel.queueView) g_panel.queueView->SetError(vpaste::winui::Localized(L"Could not show queue"));
        } catch (...) {
            LogWinUiError("show_queue_set_error", winrt::to_hresult());
        }
    } catch (...) {
        LogWinUiError("show_queue_without_activation", winrt::to_hresult());
        try {
            if (g_panel.queueView) g_panel.queueView->SetError(vpaste::winui::Localized(L"Could not show queue"));
        } catch (...) {
            LogWinUiError("show_queue_set_error", winrt::to_hresult());
        }
    }
}

void SetTagManagerActive(bool active) {
    if (active && g_hiddenForCardDrag) return;
    if (active) StopActiveGif(true);
    if (active && !g_panel.tagManagerViewActive) QueueHistoryOffset(HistoryOffset(), g_latestHistoryRequestId);
    if (active) ShowAltHints(false);
    if (active) g_searchSubmitRequestId = 0;
    if (active && g_panel.imageExport) g_panel.imageExport->Cancel();
    if (active && g_panel.filterEditor) g_panel.filterEditor->Hide();
    if (active && g_panel.recordTagEditor) g_panel.recordTagEditor->Hide();
    if (active && g_panel.cardDrag) g_panel.cardDrag->Cancel();
    if (!g_panel.window || !g_panel.xamlSource || !g_panel.tagManager) return;
    if (active) {
        (void)SendRequest(L"previewDismiss");
        g_panel.tagManagerViewActive = true;
        const auto theme = g_panel.root.RequestedTheme();
        g_panel.tagManager->RefreshLanguage();
        g_panel.tagManager->SetTheme(theme);
        g_panel.xamlSource.Content(g_panel.tagManager->Root());
        ApplyActiveLayout();
        g_panel.tagManager->Refresh();
    } else {
        if (!g_panel.tagManagerViewActive) return;
        g_panel.xamlSource.Content(g_panel.dockHost);
        g_panel.tagManagerViewActive = false;
        ApplyActiveLayout();
        if (PanelVisible()) PostMessageW(g_panel.window, kFocusHistory, 0, 0);
        RequestHistory();
    }
}

void SetQueueViewActive(bool active) {
    if (active) StopActiveGif(true);
    if (!active && g_panel.queueView) g_panel.queueView->Deactivate();
    if (!g_panel.window || !g_panel.queueView) return;
    if (active) {
        if (!g_panel.queueWindow) g_panel.queueWindow = std::make_unique<vpaste::winui::QueueWindow>(
            g_panel.window, *g_panel.queueView, [] { (void)SendRequest(L"queueClose"); });
        const auto theme = g_panel.root.RequestedTheme();
        g_panel.queueView->RefreshLanguage();
        g_panel.queueView->SetTheme(theme);
        g_panel.queueWindow->SetAppearance(theme);
        g_panel.queueWindow->Show(g_dockedLayout.panelScale, !g_queueViewActive);
        g_panel.queueView->Activate();
        const bool entering = !g_queueViewActive;
        g_queueViewActive = true;
        if (entering && !g_queueSelectionMode) ToggleQueueSelectionMode(false);
        (void)SendRequest(L"queueState");
    } else {
        if (!g_queueViewActive) return;
        if (g_panel.queueWindow) g_panel.queueWindow->Hide();
        g_queueViewActive = false;
        if (g_queueSelectionMode) ToggleQueueSelectionMode();
    }
    UpdateHistoryState();
    UpdateQueueSelectionControls();
}

void ResizeIsland() noexcept {
    if (g_panel.window == nullptr || g_panel.xamlSource == nullptr) {
        return;
    }
    try {
        RECT bounds{};
        if (!GetClientRect(g_panel.window, &bounds)) {
            return;
        }
        const LONG width = bounds.right - bounds.left;
        const LONG height = bounds.bottom - bounds.top;
        // 最小化或窗口销毁竞态下客户区可能为 0x0 或负值，提前跳过以避免 SiteBridge/XAML 抛异常。
        if (width <= 0 || height <= 0) {
            return;
        }
        g_panel.xamlSource.SiteBridge().MoveAndResize(
            winrt::Windows::Graphics::RectInt32{0, 0, width, height});
        if (g_panel.tagManagerViewActive) {
            // A content swap can retain the previous dock's layout slot even
            // though the HWND/island has resized. Size this root from the live
            // client bounds, in DIPs; the main Viewbox keeps its separate scale.
            const auto content = g_panel.xamlSource.Content().try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>();
            const UINT rawDpi = GetDpiForWindow(g_panel.window);
            const auto scale = (rawDpi > 0 ? rawDpi : 96U) / 96.0;
            if (content && scale > 0) {
                content.Width(width / scale);
                content.Height(height / scale);
            }
        }
    } catch (winrt::hresult_error const &error) {
        LogWinUiError("resize_island", error.code(), winrt::to_string(error.message()));
    } catch (...) {
        LogWinUiError("resize_island", winrt::to_hresult());
    }
}

void ApplyActiveLayout() {
    if (!g_panel.window || !g_panel.root) return;
    const bool management = g_panel.tagManagerViewActive;
    SetWindowTextW(g_panel.window, g_panel.tagManagerViewActive ? Text(L"vPaste — Manage tags").c_str()
        : Text(L"vPaste — Clipboard history").c_str());
    const auto currentStyle = GetWindowLongPtrW(g_panel.window, GWL_STYLE);
    const auto frameBits = static_cast<LONG_PTR>(WS_OVERLAPPEDWINDOW | WS_POPUP);
    const auto style = (currentStyle & ~frameBits) |
        static_cast<LONG_PTR>(management ? WS_OVERLAPPEDWINDOW : kDockedWindowStyle);
    const bool frameChanged = currentStyle != style;
    if (frameChanged) SetWindowLongPtrW(g_panel.window, GWL_STYLE, style);
    RECT target{g_dockedLayout.x, g_dockedLayout.y,
        g_dockedLayout.x + g_dockedLayout.width, g_dockedLayout.y + g_dockedLayout.height};
    if (management) {
        MONITORINFO info{sizeof(MONITORINFO)};
        winrt::check_bool(GetMonitorInfoW(MonitorFromRect(&target, MONITOR_DEFAULTTONEAREST), &info));
        const auto &work = info.rcWork;
        const auto scale = g_dockedLayout.screenScale;
        RECT frame{0, 0, static_cast<LONG>(std::lround(vpaste::winui::QueueContentWidth * scale)),
            static_cast<LONG>(std::lround(vpaste::winui::TagContentHeight * scale))};
        winrt::check_bool(AdjustWindowRectExForDpi(&frame, static_cast<DWORD>(style), false,
            static_cast<DWORD>(GetWindowLongPtrW(g_panel.window, GWL_EXSTYLE)),
            static_cast<UINT>(std::lround(96 * scale))));
        const auto width = std::min(work.right - work.left,
            frame.right - frame.left);
        const auto height = std::min(work.bottom - work.top,
            frame.bottom - frame.top);
        target.left = work.left + (work.right - work.left - width) / 2;
        target.top = work.top + (work.bottom - work.top - height) / 2;
        target.right = target.left + width;
        target.bottom = target.top + height;
    }
    const auto placement = g_panel.dockMotion->Layout(target, !management);
    g_applyingLayout = true;
    const auto moved = SetWindowPos(g_panel.window, HWND_TOPMOST, placement.left, placement.top,
        placement.right - placement.left, placement.bottom - placement.top,
        SWP_NOACTIVATE | (frameChanged ? SWP_FRAMECHANGED : 0));
    g_applyingLayout = false;
    winrt::check_bool(moved);
    if (!management) {
        const auto scale = g_dockedLayout.screenScale * g_dockedLayout.panelScale;
        g_panel.root.Width(g_dockedLayout.width / scale);
        g_panel.root.Height(g_dockedLayout.height / scale);
        UpdateSearchWidth();
    }
    const DWM_WINDOW_CORNER_PREFERENCE corners = management ? DWMWCP_DEFAULT : DWMWCP_DONOTROUND;
    (void)DwmSetWindowAttribute(g_panel.window, DWMWA_WINDOW_CORNER_PREFERENCE, &corners, sizeof(corners));
    // Windows' own show/restore transition must not animate on top of the
    // Rust-policy dock slide. Management windows retain their system effect.
    const BOOL disableTransitions = !management;
    (void)DwmSetWindowAttribute(g_panel.window, DWMWA_TRANSITIONS_FORCEDISABLED,
        &disableTransitions, sizeof(disableTransitions));
    // Keep the non-client frame for DWM's system shadow, while the dock's
    // NCCALCSIZE handler preserves its original full client bounds.
    const MARGINS shadow = management ? MARGINS{} : MARGINS{1, 1, 1, 1};
    (void)DwmExtendFrameIntoClientArea(g_panel.window, &shadow);
    ApplyWindowBorderPolicy();
    ResizeIsland();
    // A display-layout reply may suspend the dock's hidden visibility state.
    // Keep the settings preview mapped without activating it.
    if (g_sizePreviewActive) ShowWindow(g_panel.window, SW_SHOWNOACTIVATE);
}

LRESULT CALLBACK WindowProc(HWND window, UINT message, WPARAM wparam, LPARAM lparam) try {
    switch (message) {
    case kDockRevealReady:
        FinishDockReveal(wparam, true);
        return 0;
    case kSyncVisibleLinkPreviews:
        if (wparam == g_postedLinkPreviewSession) g_postedLinkPreviewSession = 0;
        if (wparam == static_cast<WPARAM>(g_visibleLinkPreviewSession)) {
            try { SyncVisibleLinkPreviews(); }
            catch (...) { LogWinUiError("sync_visible_link_previews", winrt::to_hresult()); }
        }
        return 0;
    case WM_TIMER:
        if (wparam == kInactiveOutsideClickTimer) {
            HandleInactiveOutsideClickPoll();
            return 0;
        }
        if (g_panel.dockRevealTimer && wparam == g_panel.dockRevealTimer) {
            FinishDockReveal(wparam, false);
            return 0;
        }
        return DefWindowProcW(window, message, wparam, lparam);
    case vpaste::winui::DockFrameMessage:
        if (g_panel.dockMotion) g_panel.dockMotion->Frame();
        return 0;
    case WM_MOUSEACTIVATE:
        if (g_sizePreviewActive) return MA_NOACTIVATE;
        break;
    case kGetLayout: {
        auto snapshot = g_dockedLayout;
        if (g_panel.tagManagerViewActive || g_layoutPending) {
            RECT current{}; if (!GetWindowRect(window, &current)) return E_FAIL;
            snapshot.x = current.left; snapshot.y = current.top;
            snapshot.width = current.right - current.left; snapshot.height = current.bottom - current.top;
        }
        // Animation frames may temporarily overlap a vertically adjacent
        // monitor. Only external DPI changes establish a new target scale.
        if (!g_panel.dockMotion->Running()) snapshot.screenScale = GetDpiForWindow(window) / 96.0;
        *reinterpret_cast<PanelLayout *>(lparam) = snapshot;
        return S_OK;
    }
    case kSetLayout:
        try {
            g_dockedLayout = *reinterpret_cast<const PanelLayout *>(lparam);
            ApplyActiveLayout();
            g_layoutPending = false;
            if (g_queueViewActive && g_panel.queueWindow) g_panel.queueWindow->Show(g_dockedLayout.panelScale);
            RequestSelectedPreview(L"previewSelect");
            return S_OK;
        } catch (...) {
            return winrt::to_hresult();
        }
    case kSetPreviewLayout:
        if (!lparam) return E_INVALIDARG;
        try {
            g_dockedLayout = *reinterpret_cast<const PanelLayout *>(lparam);
            ApplyActiveLayout();
            g_layoutPending = false;
            if (g_queueViewActive && g_panel.queueWindow) {
                g_panel.queueWindow->Show(g_dockedLayout.panelScale);
            }
            return S_OK;
        } catch (...) {
            return winrt::to_hresult();
        }
    case kSetSizePreview:
        return SetSizePreviewWindow(wparam != 0, lparam != 0);
    case kSetTransparency: {
        g_configuredTransparencyPct = std::clamp(static_cast<int>(wparam), 0, 100);
        if (!g_previewTransparencyPct.has_value()) {
            RefreshPanelMaterialVisuals();
        }
        return S_OK;
    }
    case kSetTransparencyPreview: {
        if (!lparam) return E_INVALIDARG;
        const auto *args = reinterpret_cast<const TransparencyPreviewArgs *>(lparam);
        if (args->active) {
            if (!g_transparencyPreviewActive && g_latestQueryId == 0 && !g_historyLoading && g_hashes.empty() && SnapshotRequestCallback() != nullptr) {
                RequestHistory(true);
            }
            g_transparencyPreviewActive = true;
            g_previewTransparencyPct = std::clamp(args->transparencyPct, 0, 100);
            const bool contrast = vpaste::winui::HighContrastEnabled();
            if (g_panel.acrylicBackdrop) {
                g_panel.acrylicBackdrop->SetForceInputActive(!contrast && args->forceInputActive);
            }
            RefreshPanelMaterialVisuals();
        } else {
            g_transparencyPreviewActive = false;
            g_previewTransparencyPct.reset();
#ifdef _DEBUG
            const bool keepForced = AcrylicTunerLockActive();
#else
            constexpr bool keepForced = false;
#endif
            if (g_panel.acrylicBackdrop) {
                g_panel.acrylicBackdrop->SetForceInputActive(keepForced);
            }
            RefreshPanelMaterialVisuals();
        }
        return S_OK;
    }
    case kGetTransparencyCapabilities: {
        if (!lparam) return E_INVALIDARG;
        auto *caps = reinterpret_cast<TransparencyCapabilities *>(lparam);
        caps->highContrast = vpaste::winui::HighContrastEnabled();
        caps->transparencySupported = vpaste::winui::SystemTransparencyEffectsEnabled();
        return S_OK;
    }
    case kSetCaptureHidden: {
        // The size and transparency previews show real records in this same
        // window, so they stay hidden from capture as well.
        DWORD firstError = 0;
        if (!vpaste::winui::SetCaptureHidden(wparam != 0, &firstError)) {
            LogWinUiDiagnostic("capture_privacy", wparam ? "hidden=1 incomplete=1" : "hidden=0 incomplete=1");
            return HRESULT_FROM_WIN32(firstError ? firstError : ERROR_GEN_FAILURE);
        }
        return S_OK;
    }
    case WM_SHOWWINDOW:
        vpaste::winui::KeepCapturePrivacyWhenShown(window, wparam != 0);
        return DefWindowProcW(window, message, wparam, lparam);
    case kShowWindow:
        if (g_hiddenForCardDrag) return S_OK;
        SetVisible(true);
        return S_OK;
    case kHideWindow:
        if (g_hiddenForCardDrag) return S_OK;
        SetVisible(false);
        return S_OK;
    case kHideForQueuePaste:
        if (g_hiddenForCardDrag) return S_OK;
        SetVisible(false, true, false);
        return S_OK;
    case kToggleWindow:
        if (g_hiddenForCardDrag) return S_OK;
        try {
            const bool show = (!g_panel.dockMotion->Visible() && !g_panel.dockRevealTimer) || IsIconic(window);
            if (!show && g_panel.reader && g_panel.reader->HasOcrDraft()) {
                g_searchSubmitRequestId = 0;
                g_panel.reader->CloseOcrDraft([] { SetVisible(false); });
            } else SetVisible(show);
            return S_OK;
        } catch (...) {
            return winrt::to_hresult();
        }
    case kStopWindow:
        g_hiddenForCardDrag = false;
        g_transparencyPreviewActive = false;
        g_previewTransparencyPct.reset();
        g_advancedEffectsChanged.revoke();
        g_animationsEnabledChanged.revoke();
        g_panelUiSettings = nullptr;
        if (g_panel.cardDrag) g_panel.cardDrag->Cancel();
        StopInactiveOutsideClickMonitor();
        CancelDockReveal();
        HideLoadingIndicator();
        if (g_panel.dockMotion) g_panel.dockMotion->Suspend();
        g_panel.tabIndicator.reset();
        if (g_panel.imageExport) g_panel.imageExport->Cancel();
        g_panel.trayWindow.reset();
        g_panel.queueWindow.reset();
#ifdef _DEBUG
        g_panel.acrylicTuner.reset();
#endif
        // Detach while the island and its HWND are still alive.
        if (g_panel.xamlSource) g_panel.xamlSource.SystemBackdrop(nullptr);
        DestroyWindow(window);
        return S_OK;
    case kPanelResponse: {
        std::unique_ptr<std::string> response(reinterpret_cast<std::string *>(lparam));
        if (response) {
            ApplyResponse(*response);
        }
        return 0;
    }
    case kRefreshHistory:
        if (HistoryRemovalRefreshPending()) return S_OK;
        // Keep the first-page work after physical show, as on a warm summon.
        if (g_panel.dockRevealTimer) g_panel.refreshHistoryOnReveal = true;
        else RequestHistory(true);
        return 0;
    case kSyncHistoryViewport:
        SyncHistoryViewport(); return S_OK;
    case kRefreshTags:
        if (g_panel.dockRevealTimer) g_panel.refreshTagsOnReveal = true;
        else RefreshTags();
        return 0;
    case kSetQueueView:
        try { SetQueueViewActive(wparam != 0); return S_OK; }
        catch (...) { return winrt::to_hresult(); }
    case kShowQueueNoActivate:
        ShowQueueWithoutActivation();
        return S_OK;
    case kFocusHistory: {
        if (g_hiddenForCardDrag) return S_OK;
        // 识别图片文字窗口打开期间，忽略来自预览/光标跟随的异步归还焦点消息，避免抢回主面板焦点导致识别窗误关。
        if (lparam == kPreviewFocusReturn && g_panel.reader && g_panel.reader->IsOcrActive()) return S_OK;
        if (PanelVisible() && !g_panel.onboarding && !g_panel.textEditor && !IsIconic(window) &&
            !g_panel.tagManagerViewActive && !g_deleteConfirmationOpen &&
            !NativeEditorOpen() && g_panel.history && g_panel.history.IsLoaded() &&
            g_panel.root && g_panel.root.IsLoaded()) {
            const auto island = winrt::Microsoft::UI::GetWindowFromWindowId(g_panel.xamlSource.SiteBridge().WindowId());
            const auto focusedWindow = GetFocus();
            // A late preview cleanup (e.g. from an empty result) may return
            // focus while this island already owns the user's search editing.
            // Only an explicit keyboard handoff may take that focus away.
            if (!wparam && island && (focusedWindow == island || IsChild(island, focusedWindow))) {
                const auto focused = winrt::Microsoft::UI::Xaml::Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
                if (IsSearchFocus(focused)) return S_OK;
            }
            // A queued focus request must not reclaim focus after the user has
            // switched to another application.
            if (!HistoryWindowForeground()) {
                if (lparam != kPreviewFocusReturn) return S_OK;
                const bool activated = vpaste::winui::ActivateWindowFromBackground(window);
                if (!activated || !HistoryWindowForeground()) return S_OK;
                if (g_panel.acrylicBackdrop) g_panel.acrylicBackdrop->SetInputActive(true);
            }
            StopInactiveOutsideClickMonitor();
            if (island) SetFocus(island);
            auto selected = g_panel.history.SelectedIndex();
            if (lparam == kPreviewFocusReturn && g_queueSelectionMode && g_queuePreviewFocus && g_queuePreviewFocus->ready) {
                if (const auto card = FindCard(g_queuePreviewFocus->target))
                    selected = static_cast<int>(card - g_panel.rows.data());
                if (g_queuePreviewFocus->closed) g_queuePreviewFocus.reset();
            }
            const auto container = selected >= 0
                ? g_panel.history.ContainerFromIndex(selected).try_as<winrt::Microsoft::UI::Xaml::Controls::Control>()
                : winrt::Microsoft::UI::Xaml::Controls::Control{nullptr};
            const auto state = wparam ? winrt::Microsoft::UI::Xaml::FocusState::Keyboard : winrt::Microsoft::UI::Xaml::FocusState::Programmatic;
            if (g_panel.historyScroll) g_panel.historyScroll.BringIntoViewOnFocusChange(wparam != 0);
            if (container && container.IsLoaded()) {
                container.Focus(state);
            } else {
                using namespace winrt::Microsoft::UI::Xaml;
                const bool focused = g_panel.history.Focus(state);
                if (g_panel.rows.empty() && (!focused || !Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot())) &&
                    HistoryWindowForeground()) {
                    g_panel.xamlSource.NavigateFocus(Hosting::XamlSourceFocusNavigationRequest{
                        Hosting::XamlSourceFocusNavigationReason::Programmatic});
                }
            }
            // Let XAML schedule layout. Forcing it here after a preview focus
            // handoff throws E_INVALIDARG while containers are being arranged.
            // Keep focus-driven scrolling disabled after programmatic focus:
            // WinUI can queue its bring-into-view after this call returns.
            // Real input re-enables it before native key/pointer handling.
            // Show/query restoration owns offsets. Enqueuing another restore
            // from a late focus callback could overwrite a newer user scroll.
        }
        return S_OK;
    }
    case kSetTheme: {
        if (g_panel.xamlSource != nullptr && g_panel.xamlSource.Content() != nullptr) {
            const auto theme = wparam == 1
                                   ? winrt::Microsoft::UI::Xaml::ElementTheme::Light
                               : wparam == 2
                                   ? winrt::Microsoft::UI::Xaml::ElementTheme::Dark
                                   : winrt::Microsoft::UI::Xaml::ElementTheme::Default;
            // Summon applies preferences on every show. An unchanged theme
            // must not rebuild every card, file artwork and auxiliary surface.
            if (g_themeMode == static_cast<std::uint32_t>(wparam) && g_panel.root.RequestedTheme() == theme) return S_OK;
            g_themeMode = static_cast<std::uint32_t>(wparam);
            if (g_panel.dockHost) g_panel.dockHost.RequestedTheme(theme);
            g_panel.root.RequestedTheme(theme);
            g_panel.viewport.RequestedTheme(theme);
            const auto effectiveTheme = EffectivePanelTheme(theme);
            if (g_panel.appActions) g_panel.appActions->SetTheme(effectiveTheme);
            ApplyRowTheme();
            if (g_panel.queueView) g_panel.queueView->SetTheme(theme);
            if (g_panel.queueWindow) g_panel.queueWindow->SetAppearance(theme);
            if (g_panel.tagManager) g_panel.tagManager->SetTheme(theme);
            if (g_panel.filterEditor) g_panel.filterEditor->SetTheme(theme);
            if (g_panel.recordTagEditor) g_panel.recordTagEditor->SetTheme(theme);
            if (g_panel.reader) g_panel.reader->SetAppearance(theme);
            if (g_panel.textEditor) g_panel.textEditor->SetAppearance(theme);
#ifdef _DEBUG
            if (g_panel.acrylicTuner) {
                const bool dark = IsDarkTheme();
                g_panel.acrylicTuner->SyncExternalTheme(dark);
                g_panel.acrylicTuner->SyncUnoverriddenThemeProfile(
                    dark,
                    vpaste::winui::MaterialProfileForTransparency(
                        g_previewTransparencyPct.value_or(g_configuredTransparencyPct), dark));
                ApplyPanelMaterial(dark, ActivePanelMaterialProfile(dark),
                    vpaste::winui::HighContrastEnabled(), true);
            }
#endif
        }
        return 0;
    }
    case kSetBehavior:
        try {
            ApplyBehavior(*reinterpret_cast<std::string const *>(lparam));
            return S_OK;
        } catch (...) { return winrt::to_hresult(); }
    case WM_INPUTLANGCHANGE:
        g_behavior.plainBinding = vpaste::winui::ParseKeyBinding(g_behavior.plainShortcut);
        return DefWindowProcW(window, message, wparam, lparam);
    case WM_NCCALCSIZE:
        if (wparam && !g_panel.tagManagerViewActive) return 0;
        return DefWindowProcW(window, message, wparam, lparam);
    case WM_ERASEBKGND: {
        // 停靠态与同仓库其余 WinUI 窗口保持一致，跳过 GDI 白色擦除以消除 XAML 首帧前的白框闪烁；
        // 标签管理标准窗口态按当前有效主题/高对比度画布色填充，避免拖拽缩放边缘出现黑边残影。
        if (!g_panel.tagManagerViewActive) return 1;
        if (const auto dc = reinterpret_cast<HDC>(wparam)) {
            RECT client{};
            if (GetClientRect(window, &client)) {
                const COLORREF fill = vpaste::winui::HighContrastEnabled()
                    ? GetSysColor(COLOR_WINDOW)
                    : (IsDarkTheme() ? RGB(23, 27, 34) : RGB(246, 247, 249));
                if (const auto brush = CreateSolidBrush(fill)) {
                    FillRect(dc, &client, brush);
                    DeleteObject(brush);
                }
            }
        }
        return 1;
    }
    case WM_POWERBROADCAST:
        // 严格遵守系统挂起 2 秒红线：仅更新纯内存原子状态与时间戳，绝不调用 WinRT/XAML/DWM 或文件 I/O。
        if (wparam == PBT_APMSUSPEND) {
            g_powerLifecycle.OnSuspend(GetTickCount64());
            return TRUE;
        }
        if (wparam == PBT_APMRESUMEAUTOMATIC || wparam == PBT_APMRESUMESUSPEND) {
            g_powerLifecycle.OnResume(GetTickCount64(), wparam == PBT_APMRESUMESUSPEND);
            return TRUE;
        }
        return DefWindowProcW(window, message, wparam, lparam);
    case WM_NCHITTEST:
        if (g_sizePreviewActive) return HTTRANSPARENT;
        if (!g_panel.tagManagerViewActive) return HTCLIENT;
        return DefWindowProcW(window, message, wparam, lparam);
    case WM_ACTIVATE:
        if (g_panel.acrylicBackdrop) g_panel.acrylicBackdrop->OnWindowActivation(wparam);
        if (LOWORD(wparam) != WA_INACTIVE) {
            g_activeGif.windowActive = true;
            StopInactiveOutsideClickMonitor();
            SyncActiveGifPlayback();
        } else {
            g_activeGif.windowActive = false;
            StopActiveGif(true);
#ifdef _DEBUG
            const HWND tunerHwnd = g_panel.acrylicTuner ? g_panel.acrylicTuner->Handle() : nullptr;
            const bool focusToTuner = tunerHwnd != nullptr &&
                (reinterpret_cast<HWND>(lparam) == tunerHwnd || GetForegroundWindow() == tunerHwnd);
            const bool suppressBlurForTuner = AcrylicTunerLockActive() || focusToTuner;
#else
            constexpr bool suppressBlurForTuner = false;
#endif
            g_searchSubmitRequestId = 0;
            if (g_panel.hoverPreview) g_panel.hoverPreview->Leave();
            ShowAltHints(false);
            if (g_panel.appActions) g_panel.appActions->Deactivate();
            if (!g_panel.tagManagerViewActive && !g_hiddenForCardDrag && !suppressBlurForTuner) {
                (void)SendRequest(L"panelBlur");
            }
        }
        return DefWindowProcW(window, message, wparam, lparam);
    case WM_SYSKEYUP:
        if (wparam == VK_MENU) ShowAltHints(false);
        return DefWindowProcW(window, message, wparam, lparam);
    case kSetLanguage: {
        if (wparam != kKeepTranslations) vpaste::winui::UseLanguage(wparam != 0);
        g_updatingLanguage = true;
        SetWindowTextW(window, Text(L"vPaste — Clipboard history").c_str());
        g_panel.search.PlaceholderText(Text(L"Search clipboard history"));
        winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            g_panel.searchButton, Text(L"Search"));
        winrt::Microsoft::UI::Xaml::Controls::ToolTipService::SetToolTip(g_panel.searchButton,
            winrt::box_value(Text(L"Search (Ctrl+F)")));
        vpaste::winui::NameIconButton(g_panel.searchLead, Text(L"Focus search field"));
        winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            g_panel.search, Text(L"Search clipboard history"));
        winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            g_panel.tagFilter, Text(L"Filter by tag"));
        g_panel.tagFilter.Header(winrt::box_value(Text(L"Filter by tag")));
        UpdateFilterLabels();
        vpaste::winui::NameIconButton(g_panel.addTag, Text(L"Add tab"));
        if (const auto menu = g_panel.addTag.Flyout().try_as<winrt::Microsoft::UI::Xaml::Controls::MenuFlyout>(); menu && menu.Items().Size() == 2) {
            menu.Items().GetAt(0).as<winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutItem>().Text(Text(L"Filter Tag"));
            menu.Items().GetAt(1).as<winrt::Microsoft::UI::Xaml::Controls::MenuFlyoutItem>().Text(Text(L"Record Tag"));
        }
        if (g_panel.recordTagEditor) g_panel.recordTagEditor->RefreshLanguage();
        if (g_panel.filterEditor) g_panel.filterEditor->RefreshLanguage();
        if (g_panel.customTabs) winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            g_panel.customTabs, Text(L"Custom filter tabs"));
        UpdateShortcutLabels();
        g_panel.more.Content(winrt::box_value(Text(L"Load more")));
        g_panel.resetFilters.Content(winrt::box_value(Text(L"Clear filters")));
        g_panel.retry.Content(winrt::box_value(Text(L"Try again")));
        g_panel.staleHistory.ActionButton().as<winrt::Microsoft::UI::Xaml::Controls::Button>()
            .Content(winrt::box_value(Text(L"Try again")));
        vpaste::winui::NameIconButton(g_panel.cancelSelection,
            Text(L"Cancel queue selection"));
        winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            g_panel.loading, Text(L"Loading history"));
        g_panel.queueAdd.Content(winrt::box_value(Text(L"Add to queue")));
        vpaste::winui::NameIconButton(g_panel.undoDelete, Text(L"Undo deletion"));
        vpaste::winui::NameIconButton(g_panel.queueOpen, g_queueViewActive
            ? Text(L"Exit Paste Queue") : Text(L"Paste Queue"));
        vpaste::winui::NameIconButton(g_panel.settings, Text(L"Settings"));
        if (g_panel.appActions) g_panel.appActions->RefreshLanguage();
        if (g_panel.queueView) g_panel.queueView->RefreshLanguage();
        if (g_panel.queueWindow) g_panel.queueWindow->SetAppearance(g_panel.root.RequestedTheme());
        if (g_panel.tagManager) g_panel.tagManager->RefreshLanguage();
        if (g_panel.reader) g_panel.reader->SetAppearance(g_panel.root.RequestedTheme());
        if (g_panel.textEditor) g_panel.textEditor->SetAppearance(g_panel.root.RequestedTheme());
        if (g_panel.customTabs) {
            winrt::Windows::Data::Json::JsonArray filters;
            for (const auto &draft : g_customFilters) filters.Append(draft);
            ApplyFilters(filters);
        }
        RebuildTagFilter();
        g_panel.status.Text(Text(L"Loading clipboard history…"));
        g_updatingLanguage = false;
        g_historyView.renderedItems.clear();
        for (std::size_t index = 0; index < g_panel.rows.size(); ++index) {
            auto &row = g_panel.rows[index];
            row.summary = L"";
            if (row.contextMenu) {
                row.contextMenu.Hide();
                row.contextMenu = nullptr;
                row.menu = {};
            }
            if (row.type) row.type.Text(ItemTypeLabel(row.visualType.empty() ? row.itemType : row.visualType));
            if (row.richBadge) row.richBadge.Text(Text(L"Rich"));
            const bool pinned = index < g_pinned.size() && g_pinned[index];
            if (row.pinButton) {
                vpaste::winui::NameIconButton(row.pinButton,
                    pinned ? Text(L"Unpin") : Text(L"Pin"));
            }
            const bool favorite = index < g_favorites.size() && g_favorites[index];
            if (row.favoriteButton) {
                vpaste::winui::NameIconButton(row.favoriteButton,
                    favorite ? Text(L"Remove favorite") : Text(L"Add favorite"));
            }
        }
        RequestHistory();
        UpdateHistoryState();
        UpdateQueueSelectionControls();
        return 0;
    }
    case kSetClickMode:
        g_singleClickPaste = wparam != 0;
        return 0;
    case WM_GETMINMAXINFO: {
        if (!g_panel.tagManagerViewActive) {
            const auto result = DefWindowProcW(window, message, wparam, lparam);
            // The shadow frame enables system tracking limits. The dock is
            // sized by Rust for its target monitor, which may be wider than
            // the monitor Windows used to calculate those default limits.
            auto limits = reinterpret_cast<MINMAXINFO *>(lparam);
            limits->ptMaxTrackSize.x = std::max<LONG>(limits->ptMaxTrackSize.x, g_dockedLayout.width);
            limits->ptMaxTrackSize.y = std::max<LONG>(limits->ptMaxTrackSize.y, g_dockedLayout.height);
            return result;
        }
        const auto dpi = GetDpiForWindow(window);
        RECT minimum{0, 0, MulDiv(static_cast<int>(vpaste::winui::QueueContentWidth), dpi, 96),
            MulDiv(static_cast<int>(vpaste::winui::ManagementMinHeight), dpi, 96)};
        if (AdjustWindowRectExForDpi(&minimum, static_cast<DWORD>(GetWindowLongPtrW(window, GWL_STYLE)), false,
            static_cast<DWORD>(GetWindowLongPtrW(window, GWL_EXSTYLE)), dpi)) {
            auto limits = reinterpret_cast<MINMAXINFO *>(lparam);
            limits->ptMinTrackSize.x = std::max(limits->ptMinTrackSize.x, minimum.right - minimum.left);
            limits->ptMinTrackSize.y = std::max(limits->ptMinTrackSize.y, minimum.bottom - minimum.top);
        }
        return 0;
    }
    case WM_SIZE:
        ResizeIsland();
        if (wparam == SIZE_MINIMIZED) (void)SendRequest(L"previewDismiss");
        return 0;
    case WM_SETFOCUS:
        if (g_panel.xamlSource && g_panel.history &&
            !g_panel.tagManagerViewActive && !g_deleteConfirmationOpen) {
            return WindowProc(window, kFocusHistory, 0, 0);
        }
        return 0;
    case WM_DPICHANGED: {
        if (!g_applyingLayout) {
            if (g_panel.dockMotion && !g_sizePreviewActive) g_panel.dockMotion->Suspend();
            g_layoutPending = true;
            const auto rect = reinterpret_cast<const RECT *>(lparam);
            SetWindowPos(window, nullptr, rect->left, rect->top, rect->right - rect->left,
                         rect->bottom - rect->top, SWP_NOZORDER | SWP_NOACTIVATE);
            (void)SendRequest(L"layout");
            RequestSelectedPreview(L"previewSelect");
        }
        ResizeIsland();
        return 0;
    }
    case WM_DISPLAYCHANGE:
        if (g_panel.dockMotion && !g_sizePreviewActive) g_panel.dockMotion->Finish();
        g_layoutPending = true;
        (void)SendRequest(L"layout");
        return 0;
    case WM_SETTINGCHANGE:
        if (wparam == SPI_SETWORKAREA) {
            if (g_panel.dockMotion && !g_sizePreviewActive) g_panel.dockMotion->Finish();
            g_layoutPending = true;
            (void)SendRequest(L"layout");
        }
        if (wparam == SPI_SETHIGHCONTRAST && g_panel.root) {
            ApplyRowTheme();
            (void)SendRequest(L"transparencyCapabilitiesChanged");
        }
        // 运行期系统“减弱动画”变更（SPI_SETCLIENTAREAANIMATION / VisualEffects）：0ms 立即停播并重评。
        if (g_panel.root &&
            (wparam == SPI_SETCLIENTAREAANIMATION ||
             (lparam != 0 && _wcsicmp(reinterpret_cast<const wchar_t *>(lparam), L"VisualEffects") == 0))) {
            if (!GifAnimationsEnabled()) {
                StopActiveGif(true);
            }
            SyncActiveGifPlayback();
        }
        return DefWindowProcW(window, message, wparam, lparam);
    case WM_THEMECHANGED:
        if (g_panel.root) {
            ApplyRowTheme();
            (void)SendRequest(L"transparencyCapabilitiesChanged");
        }
        return DefWindowProcW(window, message, wparam, lparam);
    case WM_EXITSIZEMOVE:
        RequestSelectedPreview(L"previewSelect");
        return 0;
    case WM_CLOSE:
        if (g_panel.tagManagerViewActive) SetTagManagerActive(false);
        SetVisible(false);
        return 0;
    case WM_DESTROY:
        StopInactiveOutsideClickMonitor();
        StopActiveGif(true);
        CancelDockReveal();
        CancelAllCardBitmapLoads();
        {
            std::lock_guard lock(g_stateMutex);
            if (window == g_panel.window) {
                g_panel.window = nullptr;
            }
        }
        PostQuitMessage(0);
        return 0;
    default:
        return DefWindowProcW(window, message, wparam, lparam);
    }
} catch (winrt::hresult_error const &error) {
    // Never unwind a WinRT exception through the Win32 callback ABI. Keep the
    // failing message and HRESULT visible for subsequent lifecycle diagnosis.
    const auto messageText = winrt::to_string(error.message());
    std::fprintf(stderr, "WinUI window message=%u failed: HRESULT=0x%08X %s\n", message,
        static_cast<unsigned>(error.code().value), messageText.c_str());
    char ctx[48]{};
    std::snprintf(ctx, sizeof(ctx), "window_proc_msg_%u", message);
    LogWinUiError(ctx, error.code(), messageText);
    return message >= WM_APP ? error.code().value : DefWindowProcW(window, message, wparam, lparam);
} catch (...) {
    const auto error = winrt::to_hresult();
    std::fprintf(stderr, "WinUI window message=%u failed: HRESULT=0x%08X\n", message, static_cast<unsigned>(error.value));
    char ctx[48]{};
    std::snprintf(ctx, sizeof(ctx), "window_proc_msg_%u", message);
    LogWinUiError(ctx, error);
    return message >= WM_APP ? error.value : DefWindowProcW(window, message, wparam, lparam);
}

#ifdef _DEBUG
void ToggleMaterialTunerWindow() {
    if (!g_panel.window || !g_panel.root) return;
    if (g_panel.acrylicTuner && g_panel.acrylicTuner->IsVisible()) {
        g_panel.acrylicTuner->Hide();
        return;
    }

    try {
        if (!g_panel.acrylicTuner) {
            vpaste::winui::TunerCallbacks cb;
            cb.onApplyProfile = [](bool dark, vpaste::winui::TunerProfile const &profile) {
                ApplyPanelMaterial(dark, profile, vpaste::winui::HighContrastEnabled(), true);
            };
            cb.onSwitchTheme = [](bool dark) {
                if (g_panel.window && IsWindow(g_panel.window)) {
                    SendMessageW(g_panel.window, kSetTheme, dark ? 2 : 1, 0);
                }
                if (g_panel.appActions) {
                    g_panel.appActions->SetDarkPreview(dark);
                }
                (void)SendRequest(L"tunerSetTheme", {}, false, 0, {}, {}, 0, dark ? L"dark" : L"light");
            };
            cb.onLockChanged = [](bool locked) {
                if (g_panel.acrylicBackdrop) g_panel.acrylicBackdrop->SetForceInputActive(locked || g_transparencyPreviewActive);
                (void)SendRequest(locked ? L"tunerLock" : L"tunerUnlock");
            };
            cb.onShowMainPanel = []() {
                (void)SendRequest(L"tunerShowPanel");
            };
            cb.onVisibilityChanged = [](bool visible) {
                if (g_panel.appActions) g_panel.appActions->SetMaterialTunerActive(visible);
            };
            cb.fallbackProfile = [](bool dark) {
                return vpaste::winui::MaterialProfileForTransparency(
                    g_previewTransparencyPct.value_or(g_configuredTransparencyPct), dark);
            };

            g_panel.acrylicTuner = std::make_unique<vpaste::winui::AcrylicTunerWindow>(
                g_panel.window, IsDarkTheme(), std::move(cb));
        }

        const bool dark = IsDarkTheme();
        g_panel.acrylicTuner->SyncExternalTheme(dark);
        g_panel.acrylicTuner->SyncUnoverriddenThemeProfile(
            dark,
            vpaste::winui::MaterialProfileForTransparency(
                g_previewTransparencyPct.value_or(g_configuredTransparencyPct), dark));
        ApplyPanelMaterial(dark, ActivePanelMaterialProfile(dark),
            vpaste::winui::HighContrastEnabled(), true);
        g_panel.acrylicTuner->Show();
    } catch (winrt::hresult_error const &error) {
        const auto msg = winrt::to_string(error.message());
        std::fprintf(stderr, "WinUI material tuner toggle failed: 0x%08X %s\n",
            static_cast<unsigned>(error.code()), msg.c_str());
        LogWinUiError("material_tuner_toggle", error.code(), msg);
        ShowFeedback(Text(L"Could not open the material tuner") + L": " + error.message(), true);
        if (g_panel.appActions) g_panel.appActions->SetMaterialTunerActive(false);
    } catch (...) {
        const auto hr = winrt::to_hresult();
        std::fprintf(stderr, "WinUI material tuner toggle failed: 0x%08X\n",
            static_cast<unsigned>(hr.value));
        LogWinUiError("material_tuner_toggle", hr);
        ShowFeedback(Text(L"Could not open the material tuner"), true);
        if (g_panel.appActions) g_panel.appActions->SetMaterialTunerActive(false);
    }
}
#endif

HRESULT CreatePanel() noexcept {
    const char *phase = "create native window";
    try {
        WNDCLASSEXW windowClass{};
        windowClass.cbSize = sizeof(windowClass);
        windowClass.lpfnWndProc = WindowProc;
        windowClass.hInstance = GetModuleHandleW(nullptr);
        windowClass.hCursor = LoadCursorW(nullptr, IDC_ARROW);
        // 与 WinUiTrayWindow / WinUiReader / WinUiQueueWindow 对齐，移除白色背景画刷以消除白框闪烁。
        windowClass.hbrBackground = nullptr;
        windowClass.lpszClassName = kWindowClass;
        if (RegisterClassExW(&windowClass) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
            return HRESULT_FROM_WIN32(GetLastError());
        }

        HWND createdWindow = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST, kWindowClass,
            Text(L"vPaste — Clipboard history").c_str(), kDockedWindowStyle,
            0, 0, kWindowWidth, static_cast<int>(kPanelHeight), nullptr,
            nullptr, GetModuleHandleW(nullptr), nullptr);
        if (createdWindow == nullptr) {
            return HRESULT_FROM_WIN32(GetLastError());
        }
        {
            // 统一受 g_stateMutex 保护，消除与 SendPanelMessage / vpaste_winui_shutdown 并发读写 g_panel.window 的数据竞争。
            std::lock_guard lock(g_stateMutex);
            g_panel.window = createdWindow;
        }
        phase = "initialize XAML";
        g_panel.dockMotion = std::make_unique<vpaste::winui::DockMotion>(g_panel.window, g_applyingLayout);
        g_panel.xamlManager =
            winrt::Microsoft::UI::Xaml::Hosting::WindowsXamlManager::InitializeForCurrentThread();
        auto application = winrt::Microsoft::UI::Xaml::Application::Current();
        // 注册只读未处理异常观测钩子：仅落盘精确 HRESULT 与休眠上下文，严禁设 Handled(true) 强行续命。
        g_unhandledExceptionRevoker = application.UnhandledException(
            winrt::auto_revoke,
            [](auto const &, winrt::Microsoft::UI::Xaml::UnhandledExceptionEventArgs const &args) noexcept {
                try {
                    const auto snapshot = g_powerLifecycle.Snapshot(GetTickCount64());
                    const auto cleanMessage = vpaste::winui::SanitizeDiagnosticText(
                        winrt::to_string(args.Message()));
                    char buffer[512]{};
                    const int len = std::snprintf(
                        buffer, sizeof(buffer),
                        "hr=0x%08X visible=%d tagManager=%d acrylic=%d suspended=%d suspendCount=%llu resumeCount=%llu pendingResumeShow=%d sleepMs=%llu sinceResumeMs=%llu msg=\"%s\"",
                        static_cast<unsigned>(args.Exception().value),
                        PanelVisible() ? 1 : 0,
                        g_panel.tagManagerViewActive ? 1 : 0,
                        g_panel.acrylicBackdrop ? 1 : 0,
                        snapshot.suspended ? 1 : 0,
                        static_cast<unsigned long long>(snapshot.suspendCount),
                        static_cast<unsigned long long>(snapshot.resumeCount),
                        snapshot.pendingFirstShow ? 1 : 0,
                        static_cast<unsigned long long>(snapshot.sleepDurationMs),
                        static_cast<unsigned long long>(snapshot.elapsedSinceResumeMs),
                        cleanMessage.c_str());
                    if (len > 0) {
#ifdef _DEBUG
                        std::fprintf(stderr, "WinUI unhandled_exception: %s\n", buffer);
#endif
                        LogWinUiDiagnostic("unhandled_exception", std::string_view(buffer, static_cast<std::size_t>(len)));
                    }
                } catch (...) {}
            });
        application.Resources().MergedDictionaries().Append(
            winrt::Microsoft::UI::Xaml::Controls::XamlControlsResources());
        phase = "install appearance resources";
        vpaste::winui::InstallAppearanceResources();
        phase = "initialize XAML island";
        g_panel.xamlSource = winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource();
        g_panel.xamlSource.Initialize(
            winrt::Microsoft::UI::GetWindowIdFromWindow(g_panel.window));
        g_panel.windowCanvas = winrt::Microsoft::UI::Xaml::Media::SolidColorBrush{Rgb(246, 247, 249)};
        winrt::Microsoft::UI::Xaml::Application::Current().Resources().Insert(
            winrt::box_value(vpaste::winui::WindowCanvasResource), g_panel.windowCanvas);

        using namespace winrt::Microsoft::UI::Xaml;
        using namespace winrt::Microsoft::UI::Xaml::Controls;
        using namespace winrt::Microsoft::UI::Xaml::Media;
        using namespace winrt::Microsoft::UI::Xaml;
        using namespace winrt::Microsoft::UI::Xaml::Controls;
        Grid root;
        for (int row = 0; row < 2; ++row) {
            root.RowDefinitions().Append(RowDefinition{});
        }
        root.RowDefinitions().GetAt(0).Height(GridLength{kHeaderHeight, GridUnitType::Pixel});
        root.RowDefinitions().GetAt(1).Height(GridLength{1, GridUnitType::Star});
        root.Background(vpaste::winui::WindowCanvasBackground());
        g_panel.root = root;
        g_panel.menuInput = vpaste::winui::TrackMenuOpeningInput(root);
        // A sibling background receives inline shadows on Windows 10; it must
        // not be an ancestor of any caster. Keep existing child indices stable.
        g_panel.shadowReceiver = Grid();
        g_panel.shadowReceiver.Background(vpaste::winui::WindowCanvasBackground());
        g_panel.shadowReceiver.IsHitTestVisible(false);
        Grid::SetRowSpan(g_panel.shadowReceiver, 2);
        Canvas::SetZIndex(g_panel.shadowReceiver, -1);
        g_panel.viewport = Viewbox();
        g_panel.viewport.Stretch(Stretch::Uniform);
        g_panel.viewport.Child(root);
        // 顶边 1 DIP 主题分隔线放在未缩放外层宿主中，避免随面板缩放发虚，且不改变 root 子索引与 header 高度。
        g_panel.topBorder = Markup::XamlReader::Load(LR"(<Border
            xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
            Height="1"
            VerticalAlignment="Top"
            HorizontalAlignment="Stretch"
            Background="{ThemeResource SurfaceStrokeColorDefaultBrush}"
            IsHitTestVisible="False"/>)").as<Border>();
        g_panel.dockHost = Grid();
        g_panel.dockHost.Children().Append(g_panel.viewport);
        g_panel.dockHost.Children().Append(g_panel.topBorder);
        root.Loaded([](auto const &, auto const &) noexcept {
            try {
                // Switching a management view unloads history. Focus is valid only
                // after it is attached again, not immediately after Content changes.
                if (GetForegroundWindow() == g_panel.window) PostMessageW(g_panel.window, kFocusHistory, 0, 0);
                BindHistoryScroll(); PostMessageW(g_panel.window, kSyncHistoryViewport, 0, 0);
            } catch (winrt::hresult_error const &error) {
                LogWinUiError("root_loaded", error.code(), winrt::to_string(error.message()));
            } catch (...) {
                LogWinUiError("root_loaded", winrt::to_hresult());
            }
        });
        root.Unloaded([](auto const &, auto const &) noexcept {
            try {
                CancelHoverPreview();
                if (g_panel.appActions) g_panel.appActions->Deactivate();
                if (g_panel.deletionDialog) g_panel.deletionDialog.Hide();
                if (g_panel.filterEditor) g_panel.filterEditor->Hide();
                if (g_panel.recordTagEditor) g_panel.recordTagEditor->Hide();
                DismissFeedback();
            } catch (winrt::hresult_error const &error) {
                LogWinUiError("root_unloaded", error.code(), winrt::to_string(error.message()));
            } catch (...) {
                LogWinUiError("root_unloaded", winrt::to_hresult());
            }
        });
        root.ActualThemeChanged([](auto const &, auto const &) noexcept {
            try {
                // 销毁流程清空 g_panel.root 后，XAML 关闭期间仍可能派发挂起的主题变更回调。
                if (!g_panel.root) return;
                ApplyRowTheme();
                const auto requested = g_panel.root.RequestedTheme();
                const auto effective = EffectivePanelTheme(requested);
                if (g_panel.appActions) g_panel.appActions->SetTheme(effective);
                if (g_panel.queueView) g_panel.queueView->SetTheme(requested);
                if (g_panel.queueWindow) g_panel.queueWindow->SetAppearance(requested);
                if (g_panel.tagManager) g_panel.tagManager->SetTheme(requested);
                if (g_panel.filterEditor) g_panel.filterEditor->SetTheme(requested);
                if (g_panel.recordTagEditor) g_panel.recordTagEditor->SetTheme(requested);
                if (g_panel.reader) g_panel.reader->SetAppearance(requested);
                if (g_panel.textEditor) g_panel.textEditor->SetAppearance(requested);
            } catch (winrt::hresult_error const &error) {
                LogWinUiError("root_actual_theme_changed", error.code(), winrt::to_string(error.message()));
            } catch (...) {
                LogWinUiError("root_actual_theme_changed", winrt::to_hresult());
            }
        });
        phase = "create panel controls";
        Grid header;
        g_panel.header = header;
        vpaste::winui::ApplyStyle(header, L"VPaste.ClipboardHeader");
        header.Height(kHeaderHeight);
        header.Padding(Thickness{kHeaderInset, 0, kHeaderInset, 0});
        header.ColumnSpacing(10);
        for (int column = 0; column < 3; ++column) {
            ColumnDefinition definition;
            definition.Width(GridLength{1, column == 1 ? GridUnitType::Star : GridUnitType::Auto});
            header.ColumnDefinitions().Append(definition);
        }
        root.Children().Append(header);
        g_panel.commands = StackPanel();
        g_panel.commands.Orientation(Orientation::Horizontal);
        g_panel.commands.Spacing(8);
        g_panel.commands.HorizontalAlignment(HorizontalAlignment::Right);
        g_panel.commands.VerticalAlignment(VerticalAlignment::Center);
        Grid::SetColumn(g_panel.commands, 2);
        const auto searchGroup = Markup::XamlReader::Load(LR"(
          <Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml" VerticalAlignment="Center">
            <Button x:Name="SearchTrigger" Style="{StaticResource VPaste.SearchTrigger}"/>
            <Grid x:Name="SearchField" Style="{StaticResource VPaste.SearchField}" Width="276" Visibility="Collapsed">
              <Grid.ColumnDefinitions>
                <ColumnDefinition Width="Auto"/>
                <ColumnDefinition Width="*"/>
              </Grid.ColumnDefinitions>
              <Button x:Name="SearchLead" Style="{StaticResource AccentButtonStyle}"
                      Width="28" Height="24" CornerRadius="12" Padding="0"
                      VerticalAlignment="Center" HorizontalContentAlignment="Center" VerticalContentAlignment="Center"
                      IsTabStop="False" AllowFocusOnInteraction="False"/>
              <TextBox x:Name="SearchEditor" Grid.Column="1" FontSize="13" MinHeight="0" Padding="6,5,0,5"
                       CornerRadius="12" BorderThickness="0" UseSystemFocusVisuals="False" Visibility="Collapsed"
                       Background="{ThemeResource SystemControlTransparentBrush}"
                       BorderBrush="{ThemeResource SystemControlTransparentBrush}">
                <TextBox.Resources>
                  <StaticResource x:Key="TextControlBackgroundPointerOver" ResourceKey="SystemControlTransparentBrush"/>
                  <StaticResource x:Key="TextControlBackgroundFocused" ResourceKey="SystemControlTransparentBrush"/>
                  <StaticResource x:Key="TextControlBackgroundDisabled" ResourceKey="SystemControlTransparentBrush"/>
                  <StaticResource x:Key="TextControlBorderBrushPointerOver" ResourceKey="SystemControlTransparentBrush"/>
                  <StaticResource x:Key="TextControlBorderBrushFocused" ResourceKey="SystemControlTransparentBrush"/>
                  <StaticResource x:Key="TextControlBorderBrushDisabled" ResourceKey="SystemControlTransparentBrush"/>
                  <Thickness x:Key="TextControlBorderThemeThicknessFocused">0</Thickness>
                </TextBox.Resources>
              </TextBox>
            </Grid>
          </Grid>)").as<Grid>();
        g_panel.searchButton = searchGroup.FindName(L"SearchTrigger").as<Button>();
        g_panel.searchLead = searchGroup.FindName(L"SearchLead").as<Button>();
        g_panel.searchField = searchGroup.FindName(L"SearchField").as<Grid>();
        g_panel.search = searchGroup.FindName(L"SearchEditor").as<TextBox>();
        for (const auto &button : {g_panel.searchButton, g_panel.searchLead}) {
            button.Content(vpaste::winui::MakeAnimatedIcon(AnimatedVisuals::AnimatedFindVisualSource{}, Symbol::Find));
            vpaste::winui::BindAnimatedIcon(button);
        }
        Automation::AutomationProperties::SetName(g_panel.searchButton, Text(L"Search"));
        ToolTipService::SetToolTip(g_panel.searchButton, winrt::box_value(Text(L"Search (Ctrl+F)")));
        g_panel.searchButton.Click([](auto const &, auto const &) { ShowSearch(); });
        vpaste::winui::NameIconButton(g_panel.searchLead, Text(L"Focus search field"));
        g_panel.searchLead.Click([](auto const &, auto const &) { g_panel.search.Focus(FocusState::Programmatic); });
        g_panel.search.PlaceholderText(Text(L"Search clipboard history"));
        g_panel.search.RegisterPropertyChangedCallback(UIElement::VisibilityProperty(),
            [](auto const &sender, auto const &) {
                if (sender != g_panel.search) return;
                const auto visibility = g_panel.search.Visibility();
                g_panel.searchField.Visibility(visibility);
                g_panel.searchButton.Visibility(visibility == Visibility::Visible
                    ? Visibility::Collapsed : Visibility::Visible);
                if (visibility == Visibility::Collapsed) {
                    g_panel.searchPointerOver = false;
                    UpdateSearchSurface(false);
                    g_searchSubmitRequestId = 0;
                    g_searchComposing = false;
                    vpaste::winui::ResetSearchMotion(g_panel.searchField);
                    vpaste::winui::ResetFeedbackOpacity(g_panel.search);
                    if (PanelVisible()) vpaste::winui::AnimateSearchCollapseTrigger(g_panel.searchButton);
                }
            });
        winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            g_panel.search, Text(L"Search clipboard history"));
        header.Children().Append(searchGroup);
        root.SizeChanged([](auto const &, auto const &) { UpdateSearchWidth(); });
        g_panel.searchField.PointerEntered([](auto const &, auto const &) { SetSearchPointerOver(true); });
        g_panel.searchField.PointerExited([](auto const &, auto const &) { SetSearchPointerOver(false); });
        g_panel.searchField.GotFocus([](auto const &, auto const &) { UpdateSearchSurface(true); });
        g_panel.searchField.LostFocus([](auto const &, auto const &) {
            if (!g_panel.root || !g_panel.search || !g_panel.search.IsLoaded()) return;
            const auto focused = Input::FocusManager::GetFocusedElement(g_panel.root.XamlRoot());
            if (!IsSearchFocus(focused)) {
                UpdateSearchSurface(false);
                g_searchSubmitRequestId = 0;
                if (SearchText().empty()) g_panel.search.Visibility(Visibility::Collapsed);
            }
        });
        g_panel.searchChanging = g_panel.search.TextChanging(winrt::auto_revoke,
            [](auto const &sender, auto const &) { SearchChanged(sender.Text()); });
        g_panel.searchCompositionStarted = g_panel.search.TextCompositionStarted(winrt::auto_revoke,
            [](auto const &sender, auto const &) { SearchCompositionChanged(true, sender.Text()); });
        g_panel.searchCompositionEnded = g_panel.search.TextCompositionEnded(winrt::auto_revoke,
            [](auto const &sender, auto const &) { SearchCompositionChanged(false, sender.Text()); });
        root.PreviewKeyDown([](auto const &, auto const &args) {
            if (g_panel.onboarding) {
                if (args.Key() == winrt::Windows::System::VirtualKey::Escape && g_panel.onboarding->CancelPreview())
                    args.Handled(true);
                return;
            }
            if (!PanelVisible()) { args.Handled(true); return; }
            if (args.Key() != winrt::Windows::System::VirtualKey::Escape) CancelHoverPreview();
            vpaste::winui::MainKeyInput input;
            input.key = static_cast<std::uint32_t>(args.Key());
            input.control = (GetKeyState(VK_CONTROL) & 0x8000) != 0;
            input.shift = (GetKeyState(VK_SHIFT) & 0x8000) != 0;
            input.alt = (GetKeyState(VK_MENU) & 0x8000) != 0;
            input.meta = ((GetKeyState(VK_LWIN) | GetKeyState(VK_RWIN)) & 0x8000) != 0;
            input.repeated = args.KeyStatus().WasKeyDown;
            input.composing = g_searchComposing || input.key == VK_PROCESSKEY || static_cast<std::uint32_t>(args.OriginalKey()) == VK_PROCESSKEY;
            input.area = MainInputArea(args.OriginalSource());
            input.blocked = NativeControlOwnsKeys(args.OriginalSource()) &&
                !(input.key == VK_ESCAPE && input.area == vpaste::winui::InputArea::Search);
            if (!input.blocked && !input.composing &&
                (input.area == vpaste::winui::InputArea::History || input.key == VK_TAB) &&
                (input.key == VK_LEFT || input.key == VK_RIGHT || input.key == VK_TAB || input.key == VK_HOME ||
                 input.key == VK_END || input.key == VK_NEXT || input.key == VK_PRIOR)) HistoryViewportInput();
            input.searchHasText = !SearchText().empty();
            if (input.control || input.meta) ShowAltHints(false);
            if (HandleMainKey(input, args.OriginalSource())) args.Handled(true);
        });
        root.PreviewKeyUp([](auto const &, auto const &args) {
            if (args.Key() == winrt::Windows::System::VirtualKey::Menu || (GetKeyState(VK_MENU) & 0x8000) == 0) ShowAltHints(false);
        });
        g_panel.filter = SelectorBar();
        UpdateFilterLabels();
        g_panel.filter.Height(kHeaderHeight);
        g_panel.filter.Padding(Thickness{0});
        g_panel.filter.Loaded([](auto const &, auto const &) {
            g_panel.filter.ApplyTemplate();
            if (const auto view = FindHistoryChild<ItemsView>(g_panel.filter)) {
                view.Layout(winrt::make<TabStripLayout>());
                view.ItemTransitionProvider(nullptr);
            }
            BringSelectedTabIntoView(g_panel.filter);
        });
        g_panel.filter.Resources().Insert(winrt::box_value(L"SelectorBarItemIconScale"), winrt::box_value(1.0));
        g_panel.filter.Resources().Insert(winrt::box_value(L"SelectorBarItemSpacing"), winrt::box_value(5.0));
        g_panel.filter.Resources().Insert(winrt::box_value(L"SelectorBarItemPillFill"), SolidColorBrush{winrt::Windows::UI::Color{0, 0, 0, 0}});
        // 方案 1b：左侧固定「所有 / 收藏」，中间 1×16 细竖分割线（无自定义标签自动折叠），右侧自定义标签独立横向滚动。
        g_panel.tabArea = Grid();
        g_panel.tabArea.Height(kHeaderHeight);
        for (int column = 0; column < 3; ++column) {
            ColumnDefinition definition;
            definition.Width(GridLength{1, column == 2 ? GridUnitType::Star : GridUnitType::Auto});
            g_panel.tabArea.ColumnDefinitions().Append(definition);
        }
        Grid::SetColumn(g_panel.filter, 0);
        g_panel.tabArea.Children().Append(g_panel.filter);
        g_panel.tabDivider = Border();
        vpaste::winui::ApplyStyle(g_panel.tabDivider, L"VPaste.TabDivider");
        g_panel.tabDivider.Margin(Thickness{8, 0, 8, 0});
        g_panel.tabDivider.Visibility(Visibility::Collapsed);
        Automation::AutomationProperties::SetAutomationId(g_panel.tabDivider, L"filter-tab-divider");
        Automation::AutomationProperties::SetAccessibilityView(g_panel.tabDivider, Automation::Peers::AccessibilityView::Raw);
        Grid::SetColumn(g_panel.tabDivider, 1);
        g_panel.tabArea.Children().Append(g_panel.tabDivider);
        g_panel.filterStrip = StackPanel();
        g_panel.filterStrip.Orientation(Orientation::Horizontal);
        g_panel.filterStrip.Spacing(8);
        g_panel.customTabs = SelectorBar();
        g_panel.customTabs.Height(kHeaderHeight);
        g_panel.customTabs.Padding(Thickness{0});
        g_panel.customTabs.Background(SolidColorBrush{winrt::Windows::UI::Color{0, 0, 0, 0}});
        g_panel.customTabs.AllowDrop(true);
        const auto previewTabDrag = [](auto const &, auto const &args) {
            if (!args.DataView().Properties().HasKey(L"com.vpaste.native-tab")) return;
            const auto id = std::wstring{winrt::unbox_value<winrt::hstring>(args.DataView().Properties().Lookup(L"com.vpaste.native-tab"))};
            if (!PreviewTabDrop(id, args.GetPosition(g_panel.customTabs).X)) return;
            args.AcceptedOperation(winrt::Windows::ApplicationModel::DataTransfer::DataPackageOperation::Move);
            args.DragUIOverride().IsCaptionVisible(false); args.Handled(true);
        };
        const auto dropTab = [previewTabDrag](auto const &sender, auto const &args) {
            previewTabDrag(sender, args);
            if (!args.Handled()) return;
            if (!g_tabDrop.target.empty()) SaveTabDrop(g_tabDrop.source, g_tabDrop.target, g_tabDrop.before);
            ClearTabDropPreview();
        };
        g_panel.customTabs.DragOver(previewTabDrag);
        g_panel.customTabs.Drop(dropTab);
        g_panel.customTabs.DragLeave([](auto const &, auto const &args) {
            const auto position = args.GetPosition(g_panel.filterScroll);
            if (position.X < 0 || position.X > g_panel.filterScroll.ActualWidth() || position.Y < 0 || position.Y > kHeaderHeight)
                ResetTabDropOffsets();
        });
        g_panel.customTabs.Resources().Insert(winrt::box_value(L"SelectorBarItemSpacing"), winrt::box_value(5.0));
        g_panel.customTabs.Resources().Insert(winrt::box_value(L"SelectorBarItemPillFill"), SolidColorBrush{winrt::Windows::UI::Color{0, 0, 0, 0}});
        g_panel.customTabs.Loaded([](auto const &, auto const &) {
            g_panel.customTabs.ApplyTemplate();
            if (const auto view = FindHistoryChild<ItemsView>(g_panel.customTabs)) {
                view.Layout(winrt::make<TabStripLayout>());
                // The drag preview owns movement. SDK removal/move transitions
                // must not retain the retired labels at their old positions.
                view.ItemTransitionProvider(nullptr);
            }
            BringSelectedTabIntoView(g_panel.customTabs);
        });
        Automation::AutomationProperties::SetName(g_panel.customTabs, Text(L"Custom filter tabs"));
        g_panel.customTabs.SelectionChanged([](auto const &sender, auto const &) {
            if (!g_panel.customTabs || sender != g_panel.customTabs ||
                g_updatingTagFilter || !g_panel.customTabs.SelectedItem()) return;
            std::uint32_t index = 0;
            if (!g_panel.customTabs.Items().IndexOf(g_panel.customTabs.SelectedItem(), index) || index >= g_dynamicIds.size()) return;
            const auto &id = g_dynamicIds[index];
            const auto tag = std::find_if(g_tagIds.begin(), g_tagIds.end(), [&](auto tagId) { return RecordTabId(tagId) == id; });
            g_updatingTagFilter = true; g_updatingLanguage = true;
            g_panel.filter.SelectedItem(nullptr);
            if (tag != g_tagIds.end()) {
                const auto tagIndex = std::distance(g_tagIds.begin(), tag);
                g_selectedFilterId.clear(); g_selectedTagId = *tag; g_selectedTagName = g_tagNames[tagIndex];
                g_panel.tagFilter.SelectedIndex(static_cast<int>(tagIndex + 1));
            } else {
                g_selectedFilterId = id;
                g_panel.tagFilter.SelectedIndex(0);
                g_selectedTagId = 0; g_selectedTagName.clear();
            }
            g_updatingLanguage = false; g_updatingTagFilter = false;
            BringSelectedTabIntoView(g_panel.customTabs);
            RequestHistory();
            PostMessageW(g_panel.window, kFocusHistory, 0, 0);
        });
        g_panel.filterStrip.Children().Append(g_panel.customTabs);
        g_panel.addTag = vpaste::winui::NamedIconButton(SymbolIcon{Symbol::Add}, Text(L"Add tab"));
        vpaste::winui::ApplyHeaderButton(g_panel.addTag);
        vpaste::winui::BindIconMotion(g_panel.addTag);
        MenuFlyout addMenu;
        // 与卡片右键、标签右键菜单统一 MenuFlyoutPresenter 样式与双层 Fluent 24 Regular 图标规范。
        addMenu.MenuFlyoutPresenterStyle(Application::Current().Resources().Lookup(
            winrt::box_value(L"VPaste.CompactMenuPresenter")).as<Style>());
        addMenu.Opening([](auto const &, auto const &) { BeginGifMenuBlock(); });
        addMenu.Opened([](auto const &, auto const &) { g_searchSubmitRequestId = 0; CancelHoverPreview(); });
        addMenu.Closed([](auto const &, auto const &) { EndGifMenuBlock(); });
        addMenu.Placement(Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft);
        addMenu.ShouldConstrainToRootBounds(false);
        vpaste::winui::BindContentFlyoutPrivacy(addMenu);
        MenuFlyoutItem addFilter;
        addFilter.Text(Text(L"Filter Tag"));
        vpaste::winui::SetCardMenuItemIcon(addFilter, vpaste::winui::CardArtwork::Filter);
        addFilter.Click([](auto const &, auto const &) {
            winrt::Windows::Data::Json::JsonObject draft;
            draft.Insert(L"filter", winrt::Windows::Data::Json::JsonObject{});
            ShowFilterEditor(draft);
        });
        addMenu.Items().Append(addFilter);
        MenuFlyoutItem addRecordTag;
        addRecordTag.Text(Text(L"Record Tag"));
        vpaste::winui::SetCardMenuItemIcon(addRecordTag, vpaste::winui::CardArtwork::Tag);
        addRecordTag.Click([](auto const &, auto const &) { ShowRecordTagEditor(); });
        addMenu.Items().Append(addRecordTag);
        vpaste::winui::BindMenuOpeningFocus(addMenu, g_panel.menuInput);
        g_panel.addTag.Flyout(addMenu);
        g_panel.filterStrip.Children().Append(g_panel.addTag);
        g_panel.filterScroll = ScrollViewer();
        g_panel.filterScroll.HorizontalScrollMode(ScrollMode::Enabled);
        g_panel.filterScroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Hidden);
        g_panel.filterScroll.VerticalScrollMode(ScrollMode::Disabled);
        g_panel.filterScroll.VerticalScrollBarVisibility(ScrollBarVisibility::Disabled);
        g_panel.filterScroll.Content(g_panel.filterStrip);
        g_panel.filterScroll.AllowDrop(true);
        g_panel.filterScroll.DragOver(previewTabDrag);
        g_panel.filterScroll.Drop(dropTab);
        g_panel.filterScrollHost = Grid();
        g_panel.filterScrollHost.Height(kHeaderHeight);
        g_panel.filterScrollHost.Children().Append(g_panel.filterScroll);
        // 左右边缘渐隐遮罩：叠加于自定义标签滚动容器边缘，不覆盖左侧固定区，高对比度模式自动隐藏。
        g_panel.filterFadeLeft = Border();
        g_panel.filterFadeLeft.Width(20);
        g_panel.filterFadeLeft.Height(kHeaderHeight);
        g_panel.filterFadeLeft.HorizontalAlignment(HorizontalAlignment::Left);
        g_panel.filterFadeLeft.VerticalAlignment(VerticalAlignment::Stretch);
        g_panel.filterFadeLeft.IsHitTestVisible(false);
        g_panel.filterFadeLeft.Visibility(Visibility::Collapsed);
        Automation::AutomationProperties::SetAutomationId(g_panel.filterFadeLeft, L"filter-edge-fade-left");
        Automation::AutomationProperties::SetAccessibilityView(g_panel.filterFadeLeft, Automation::Peers::AccessibilityView::Raw);
        g_panel.filterScrollHost.Children().Append(g_panel.filterFadeLeft);
        g_panel.filterFadeRight = Border();
        g_panel.filterFadeRight.Width(20);
        g_panel.filterFadeRight.Height(kHeaderHeight);
        g_panel.filterFadeRight.HorizontalAlignment(HorizontalAlignment::Right);
        g_panel.filterFadeRight.VerticalAlignment(VerticalAlignment::Stretch);
        g_panel.filterFadeRight.IsHitTestVisible(false);
        g_panel.filterFadeRight.Visibility(Visibility::Collapsed);
        Automation::AutomationProperties::SetAutomationId(g_panel.filterFadeRight, L"filter-edge-fade-right");
        Automation::AutomationProperties::SetAccessibilityView(g_panel.filterFadeRight, Automation::Peers::AccessibilityView::Raw);
        g_panel.filterScrollHost.Children().Append(g_panel.filterFadeRight);
        Grid::SetColumn(g_panel.filterScrollHost, 2);
        g_panel.tabArea.Children().Append(g_panel.filterScrollHost);
        g_panel.tabIndicatorHost = Markup::XamlReader::Load(LR"(<Border
            xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
            BorderBrush="{ThemeResource AccentFillColorDefaultBrush}" IsHitTestVisible="False"/>)").as<Border>();
        Grid::SetColumnSpan(g_panel.tabIndicatorHost, 3);
        g_panel.tabArea.Children().Append(g_panel.tabIndicatorHost);
        g_panel.tabIndicator = std::make_unique<vpaste::winui::TabIndicator>(g_panel.tabIndicatorHost);
        g_panel.tabDropMarker = Border();
        g_panel.tabDropMarker.Width(2); g_panel.tabDropMarker.Height(24);
        g_panel.tabDropMarker.HorizontalAlignment(HorizontalAlignment::Left);
        g_panel.tabDropMarker.VerticalAlignment(VerticalAlignment::Center);
        g_panel.tabDropMarker.Background(g_panel.tabIndicatorHost.BorderBrush());
        g_panel.tabDropMarker.IsHitTestVisible(false); g_panel.tabDropMarker.Visibility(Visibility::Collapsed);
        g_panel.filterScrollHost.Children().Append(g_panel.tabDropMarker);
        Grid::SetColumn(g_panel.tabArea, 1);
        header.Children().Append(g_panel.tabArea);
        UpdateTabDividerVisibility();
        // 按左到右视觉列序追加命令区，避免失焦回落优先击中右上角工具栏按钮。
        header.Children().Append(g_panel.commands);
        g_panel.tabIndicatorHost.SizeChanged([](auto const &, auto const &) {
            RunSafeXamlCallback("tab_indicator_host_size_changed", [] {
                if (!g_panel.tabIndicatorHost) return;
                UpdateTabIndicatorClip(g_panel.indicatorInScroll && !g_panel.indicatorCrossingToScroll);
                SyncTabIndicator();
            });
        });
        g_panel.tabIndicatorHost.LayoutUpdated([](auto const &, auto const &) {
            RunSafeXamlCallback("tab_indicator_host_layout_updated", [] {
                SyncTabIndicator();
            });
        });
        g_panel.filterScroll.ViewChanged([](auto const &, auto const &) {
            RunSafeXamlCallback("filter_scroll_view_changed", [] {
                if (g_panel.indicatorCrossingToScroll) {
                    g_panel.indicatorCrossingToScroll = false;
                    if (g_indicatorClipTimer) g_indicatorClipTimer.Stop();
                }
                SyncTabIndicator();
                UpdateFilterEdgeFades();
            });
        });
        g_panel.filterScroll.SizeChanged([](auto const &, auto const &) {
            RunSafeXamlCallback("filter_scroll_size_changed", [] {
                UpdateFilterEdgeFades();
            });
        });
        g_panel.filterStrip.SizeChanged([](auto const &, auto const &) {
            RunSafeXamlCallback("filter_strip_size_changed", [] {
                UpdateFilterEdgeFades();
            });
        });
        g_panel.tagFilter = ComboBox();
        // 使用最小宽度而非固定宽，避免西语/葡语等较长标签名在下拉按钮内过度截断。
        g_panel.tagFilter.MinWidth(128);
        g_panel.tagFilter.MinHeight(32);
        g_panel.tagFilter.VerticalAlignment(VerticalAlignment::Center);
        winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(
            g_panel.tagFilter, Text(L"Filter by tag"));
        g_panel.tagFilter.Items().Append(winrt::box_value(Text(L"All tags")));
        g_panel.tagFilter.SelectedIndex(0);
        g_panel.tagFilter.SelectionChanged([](auto const &, auto const &) {
            if (g_updatingTagFilter) return;
            const auto index = g_panel.tagFilter.SelectedIndex();
            if (index > 0 && static_cast<std::size_t>(index - 1) < g_tagNames.size()) {
                const auto tagIndex = static_cast<std::size_t>(index - 1);
                g_selectedTagId = g_tagIds[tagIndex];
                g_selectedTagName = g_tagNames[tagIndex];
            } else {
                g_selectedTagId = 0;
                g_selectedTagName.clear();
            }
            g_updatingTagFilter = true;
            g_panel.customTabs.SelectedItem(DynamicTab(!g_selectedFilterId.empty() ? g_selectedFilterId : RecordTabId(g_selectedTagId)));
            g_updatingTagFilter = false;
            const auto wasUpdating = g_updatingLanguage;
            g_updatingLanguage = true;
            if (index > 0 && FilterIndex() == 0) g_panel.filter.SelectedItem(nullptr);
            else if (index == 0 && !g_panel.filter.SelectedItem() && g_selectedFilterId.empty()) g_panel.filter.SelectedItem(g_panel.filter.Items().GetAt(0));
            g_updatingLanguage = wasUpdating;
            RequestHistory();
            ScheduleHistoryFocus();
        });

        g_panel.history = ListView();
        // A complete query is committed in one UI turn. Default ListView
        // entrance/reposition transitions replay on every recreated card.
        g_panel.history.ItemContainerTransitions(Media::Animation::TransitionCollection{});
        g_panel.history.AddHandler(UIElement::PointerPressedEvent(), winrt::box_value(
            winrt::Microsoft::UI::Xaml::Input::PointerEventHandler{[](auto const &, auto const &) {
                HistoryViewportInput();
            }}), true);
        g_panel.history.BringIntoViewRequested([](auto const &, auto const &args) {
            if (g_historyView.restore || g_updatingHistorySelection) args.Handled(true);
        });
        g_panel.history.AddHandler(UIElement::PointerWheelChangedEvent(), winrt::box_value(
            winrt::Microsoft::UI::Xaml::Input::PointerEventHandler{[](auto const &, auto const &) {
                CancelHoverPreview();
                HistoryViewportInput();
                PostMessageW(g_panel.window, kSyncHistoryViewport, 0, 0);
            }}), true);
        g_panel.history.Loaded([](auto const &, auto const &) {
            BindHistoryScroll(); PostMessageW(g_panel.window, kSyncHistoryViewport, 0, 0);
        });
        g_panel.history.IsTabStop(true);
        g_panel.history.Padding(Thickness{16, 8, 16, 8});
        g_panel.history.SelectionMode(ListViewSelectionMode::Single);
        // Cards already own the selection outline; the SDK checkbox gutter
        // would shift and crop the same card when queue selection is enabled.
        g_panel.history.IsMultiSelectCheckBoxEnabled(false);
        g_panel.history.HorizontalContentAlignment(HorizontalAlignment::Stretch);
        Style cardContainer{winrt::xaml_typename<ListViewItem>()};
        cardContainer.BasedOn(Application::Current().Resources().Lookup(winrt::box_value(L"VPaste.ClipboardItem")).as<Style>());
        cardContainer.Setters().Append(Setter{Control::PaddingProperty(), winrt::box_value(Thickness{0})});
        cardContainer.Setters().Append(Setter{FrameworkElement::WidthProperty(), winrt::box_value(kCardWidth + 16)});
        cardContainer.Setters().Append(Setter{Control::CornerRadiusProperty(), winrt::box_value(vpaste::winui::UniformRadius(kCardRadius))});
        cardContainer.Setters().Append(Setter{UIElement::UseSystemFocusVisualsProperty(), winrt::box_value(false)});
        // The card has horizontal spacing inside its ListViewItem. Align the
        // native focus visual to the card, not to the outside of that gap.
        cardContainer.Setters().Append(Setter{FrameworkElement::FocusVisualMarginProperty(),
            winrt::box_value(Thickness{8, 4, 8, 4})});
        g_panel.history.ItemContainerStyle(cardContainer);
        // Focus events update only the outline. Reapplying control styles or
        // system-focus settings from them can recursively change focus.
        const auto updateFocus = [](auto const &, auto const &) {
            RunSafeXamlCallback("history_focus_changed", [] {
                for (std::size_t index = 0; index < g_panel.rows.size(); ++index) UpdateCardOutline(index);
            });
        };
        g_panel.history.GotFocus(updateFocus);
        g_panel.history.LostFocus(updateFocus);
        // A realized container requests full card details (and a native image
        // source). Keep a short scroll buffer instead of the SDK's four
        // off-screen viewports of decoded resources.
        const auto itemsPanel = winrt::Microsoft::UI::Xaml::Markup::XamlReader::Load(
                                    LR"(<ItemsPanelTemplate xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"><ItemsStackPanel Orientation="Horizontal" CacheLength="0.5" ItemsUpdatingScrollMode="KeepScrollOffset"/></ItemsPanelTemplate>)")
                                    .as<ItemsPanelTemplate>();
        g_panel.history.ItemsPanel(itemsPanel);
        ScrollViewer::SetHorizontalScrollMode(g_panel.history, ScrollMode::Enabled);
        ScrollViewer::SetHorizontalScrollBarVisibility(g_panel.history, ScrollBarVisibility::Hidden);
        ScrollViewer::SetVerticalScrollMode(g_panel.history, ScrollMode::Disabled);
        ScrollViewer::SetVerticalScrollBarVisibility(g_panel.history, ScrollBarVisibility::Disabled);
        g_panel.history.VerticalContentAlignment(VerticalAlignment::Top);
        g_panel.history.ContainerContentChanging([](auto const &, auto const &args) {
            RunSafeXamlCallback("history_container_content_changing", [&] {
                if (args.InRecycleQueue()) {
                    const auto recycledIndex = args.ItemIndex();
                    if (recycledIndex >= 0 && static_cast<std::size_t>(recycledIndex) < g_panel.rows.size() &&
                        g_panel.rows[static_cast<std::size_t>(recycledIndex)].frame == args.Item()) {
                        const auto idx = static_cast<std::size_t>(recycledIndex);
                        if (idx < g_hashes.size() && g_activeGif.targetHash == g_hashes[idx]) {
                            StopActiveGif(false);
                        }
                        ResetIncompleteBitmapLoadAt(idx);
                    }
                    return;
                }
                if (const auto container = args.ItemContainer())
                    ApplyCardPresenterChrome(container, vpaste::winui::HighContrastEnabled());
                RequestRealizedCardDetails(args.ItemIndex(), args.Item());
            });
        });
        // Tunnel before ListViewItem consumes Space for its own selection.
        g_panel.history.PreviewKeyDown([](auto const &,
                                   winrt::Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const &args) {
            RunSafeXamlCallback("history_preview_key_down", [&] {
                if (IsCardAction(args.OriginalSource())) return;
                if (!g_queueSelectionMode && args.Key() == winrt::Windows::System::VirtualKey::Down &&
                    (GetKeyState(VK_CONTROL) & 0x8000) == 0 && (GetKeyState(VK_MENU) & 0x8000) == 0 &&
                    (GetKeyState(VK_SHIFT) & 0x8000) == 0 && !args.KeyStatus().WasKeyDown && OpenSelectedCardMenu()) {
                    args.Handled(true);
                    return;
                }
                if (g_queueSelectionMode && args.Key() == winrt::Windows::System::VirtualKey::Space &&
                    (GetKeyState(VK_CONTROL) & 0x8000) == 0 && (GetKeyState(VK_MENU) & 0x8000) == 0 &&
                    (GetKeyState(VK_SHIFT) & 0x8000) == 0) {
                    const auto index = HistoryIndexFromSource(args.OriginalSource());
                    if (!args.KeyStatus().WasKeyDown && index >= 0 && static_cast<std::size_t>(index) < g_hashes.size())
                        ToggleQueueCardPreview(g_hashes[index]);
                    args.Handled(true);
                    return;
                }
                if (g_queueSelectionMode && args.Key() == winrt::Windows::System::VirtualKey::Escape &&
                    (GetKeyState(VK_CONTROL) & 0x8000) == 0 && (GetKeyState(VK_MENU) & 0x8000) == 0 &&
                    (GetKeyState(VK_SHIFT) & 0x8000) == 0) {
                    if (!args.KeyStatus().WasKeyDown) {
                        if (g_queuePreviewFocus && !g_queuePreviewFocus->closed) (void)SendRequest(L"previewClose");
                        else ToggleQueueSelectionMode();
                    }
                    args.Handled(true);
                    return;
                }
                if (args.Key() != winrt::Windows::System::VirtualKey::Space &&
                    args.Key() != winrt::Windows::System::VirtualKey::Escape) return;
                if (HandlePreviewKey(args.Key(), args.KeyStatus().WasKeyDown,
                                     (GetKeyState(VK_CONTROL) & 0x8000) != 0,
                                     (GetKeyState(VK_SHIFT) & 0x8000) != 0,
                                     (GetKeyState(VK_MENU) & 0x8000) != 0)) {
                    args.Handled(true);
                    return;
                }
            });
        });
        g_panel.history.KeyDown([](auto const &,
                                   winrt::Microsoft::UI::Xaml::Input::KeyRoutedEventArgs const &args) {
            RunSafeXamlCallback("history_key_down", [&] {
                if (NativeEditorOpen() || g_deleteConfirmationOpen || (g_panel.cardDrag && g_panel.cardDrag->Active())) return;
                if (IsCardAction(args.OriginalSource())) return;
                if (HandlePreviewKey(args.Key(), args.KeyStatus().WasKeyDown,
                                     (GetKeyState(VK_CONTROL) & 0x8000) != 0,
                                     (GetKeyState(VK_SHIFT) & 0x8000) != 0,
                                     (GetKeyState(VK_MENU) & 0x8000) != 0)) {
                    args.Handled(true);
                    return;
                }
                if (args.Key() == winrt::Windows::System::VirtualKey::F2 &&
                           !args.KeyStatus().WasKeyDown &&
                           (GetKeyState(VK_CONTROL) & 0x8000) == 0 &&
                           (GetKeyState(VK_SHIFT) & 0x8000) == 0 &&
                           (GetKeyState(VK_MENU) & 0x8000) == 0) {
                    EditSelectedItem();
                    args.Handled(true);
                } else if (args.Key() == winrt::Windows::System::VirtualKey::C &&
                           (GetKeyState(VK_CONTROL) & 0x8000) != 0 &&
                           (GetKeyState(VK_SHIFT) & 0x8000) == 0 &&
                           (GetKeyState(VK_MENU) & 0x8000) == 0) {
                    RequestSelectedAction(L"copy");
                    args.Handled(true);
                }
            });
        });
        g_panel.history.SelectionChanged([](auto const &, auto const &) {
            RunSafeXamlCallback("history_selection_changed", [] {
                if (g_updatingHistorySelection) return;
                g_searchSubmitRequestId = 0;
                if (g_queueSelectionMode) {
                    // The logical selection spans filters/pages; SelectedItems is
                    // only the currently rendered projection, not the whole set.
                    std::vector<std::wstring> visibleSelectedHashes;
                    const auto selectedItems = g_panel.history.SelectedItems();
                    for (std::uint32_t selectedIndex = 0; selectedIndex < selectedItems.Size(); ++selectedIndex) {
                        std::uint32_t index = 0;
                        if (g_panel.history.Items().IndexOf(selectedItems.GetAt(selectedIndex), index) && index < g_hashes.size())
                            visibleSelectedHashes.push_back(g_hashes[index]);
                    }
                    g_queueSelectedHashes.erase(std::remove_if(
                        g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(),
                        [&visibleSelectedHashes](const std::wstring &hash) {
                            return std::find(g_hashes.begin(), g_hashes.end(), hash) != g_hashes.end() &&
                                std::find(visibleSelectedHashes.begin(), visibleSelectedHashes.end(), hash) ==
                                    visibleSelectedHashes.end();
                        }), g_queueSelectedHashes.end());
                    for (const auto &hash : visibleSelectedHashes) {
                        if (std::find(g_queueSelectedHashes.begin(), g_queueSelectedHashes.end(), hash) ==
                            g_queueSelectedHashes.end()) g_queueSelectedHashes.push_back(hash);
                    }
                    if (g_panel.queueAdd) {
                        g_panel.queueAdd.IsEnabled(!g_queueSelectedHashes.empty() && !g_queueSelectionAdding);
                    }
                    if (g_panel.status) {
                        g_panel.status.Text(std::to_wstring(g_queueSelectedHashes.size()) + L" " +
                            Text(L"selected"));
                    }
                } else {
                    UpdateSingleHistorySelection(g_panel.history.SelectedIndex());
                }
                UpdateQueueSelectionControls();
                // Selection owns outlines only, not the cards' content or theme.
                for (std::size_t index = 0; index < g_panel.rows.size(); ++index) UpdateCardOutline(index);
                UpdateCardPreviewMotion();
            });
        });
        Grid::SetRow(g_panel.history, 1);
        root.Children().Append(g_panel.history);

        g_panel.emptyState = vpaste::winui::EmptyState(L"\uE77F", L"", L"");
        if (const auto badge = g_panel.emptyState.Children().GetAt(0).try_as<Border>()) {
            g_panel.emptyIcon = badge.Child().try_as<FontIcon>();
        }
        Grid::SetRow(g_panel.emptyState, 1);
        StackPanel recovery;
        recovery.Orientation(Orientation::Horizontal);
        recovery.HorizontalAlignment(HorizontalAlignment::Center);
        recovery.Margin(Thickness{0, 6, 0, 0});
        recovery.Spacing(8);
        g_panel.resetFilters = Button();
        vpaste::winui::ApplyStyle(g_panel.resetFilters, L"VPaste.CompactButton");
        g_panel.resetFilters.Content(winrt::box_value(Text(L"Reset filters")));
        g_panel.resetFilters.Click([](auto const &, auto const &) {
            if (g_searchTimer) g_searchTimer.Stop();
            SetSearchText(L"");
            if (g_searchTimer) g_searchTimer.Stop();
            SelectBuiltinCategory(0, false);
            RequestHistory();
        });
        recovery.Children().Append(g_panel.resetFilters);
        g_panel.retry = Button();
        vpaste::winui::ApplyStyle(g_panel.retry, L"VPaste.CompactButton");
        g_panel.retry.Content(winrt::box_value(Text(L"Try again")));
        g_panel.retry.Click([](auto const &, auto const &) { RequestHistory(); });
        recovery.Children().Append(g_panel.retry);
        g_panel.emptyState.Children().Append(recovery);
        root.Children().Append(g_panel.emptyState);
        g_panel.loading = ProgressBar();
        g_panel.loading.IsIndeterminate(false);
        g_panel.loading.Height(2);
        g_panel.loading.VerticalAlignment(VerticalAlignment::Top);
        g_panel.loading.Visibility(Visibility::Collapsed);
        Automation::AutomationProperties::SetName(g_panel.loading, Text(L"Loading history"));
        Grid::SetRow(g_panel.loading, 1);
        root.Children().Append(g_panel.loading);
        g_panel.staleHistory = InfoBar();
        g_panel.staleHistory.Severity(InfoBarSeverity::Error);
        g_panel.staleHistory.IsClosable(false);
        g_panel.staleHistory.VerticalAlignment(VerticalAlignment::Top);
        g_panel.staleHistory.HorizontalAlignment(HorizontalAlignment::Center);
        Button retryStale;
        retryStale.Content(winrt::box_value(Text(L"Try again")));
        retryStale.Click([](auto const &, auto const &) { RequestHistory(); });
        g_panel.staleHistory.ActionButton(retryStale);
        Grid::SetRow(g_panel.staleHistory, 1);
        root.Children().Append(g_panel.staleHistory);
        g_panel.feedback = InfoBar();
        g_panel.feedback.IsOpen(false);
        g_panel.feedback.MaxWidth(420);
        g_panel.feedback.HorizontalAlignment(HorizontalAlignment::Right);
        g_panel.feedback.VerticalAlignment(VerticalAlignment::Top);
        g_panel.feedback.Margin(Thickness{24, 8, 24, 0});
        Grid::SetRow(g_panel.feedback, 1);
        root.Children().Append(g_panel.feedback);

        g_panel.historyRemovalNotice = Border();
        vpaste::winui::ApplyStyle(g_panel.historyRemovalNotice, L"VPaste.Surface");
        g_panel.historyRemovalNotice.CornerRadius(vpaste::winui::UniformRadius(6));
        g_panel.historyRemovalNotice.Padding(Thickness{8, 3, 8, 3});
        g_panel.historyRemovalNotice.Margin(Thickness{0, 8, 0, 0});
        g_panel.historyRemovalNotice.HorizontalAlignment(HorizontalAlignment::Center);
        g_panel.historyRemovalNotice.VerticalAlignment(VerticalAlignment::Top);
        g_panel.historyRemovalNotice.IsHitTestVisible(false);
        g_panel.historyRemovalNotice.Visibility(Visibility::Collapsed);
        const auto removalLabel = MakeText(L"", 12);
        Automation::AutomationProperties::SetLiveSetting(removalLabel, Automation::Peers::AutomationLiveSetting::Polite);
        g_panel.historyRemovalNotice.Child(removalLabel);
        Grid::SetRow(g_panel.historyRemovalNotice, 1);
        root.Children().Append(g_panel.historyRemovalNotice);

        g_panel.queueAdd = Button();
        g_panel.queueAdd.Content(winrt::box_value(Text(L"Add to queue")));
        g_panel.queueAdd.Style(Application::Current().Resources().Lookup(winrt::box_value(L"AccentButtonStyle")).as<Style>());
        g_panel.queueAdd.Height(vpaste::winui::CompactActionSize);
        g_panel.queueAdd.FontSize(13);
        g_panel.queueAdd.IsEnabled(false);
        g_panel.queueAdd.Visibility(winrt::Microsoft::UI::Xaml::Visibility::Collapsed);
        g_panel.queueAdd.Click([](auto const &, auto const &) { AddSelectedItemsToQueue(); });
        g_panel.cancelSelection = vpaste::winui::NamedIconButton(SymbolIcon{Symbol::Cancel},
            Text(L"Cancel queue selection"));
        vpaste::winui::BindIconMotion(g_panel.cancelSelection);
        g_panel.cancelSelection.Visibility(Visibility::Collapsed);
        g_panel.cancelSelection.VerticalAlignment(VerticalAlignment::Center);
        g_panel.cancelSelection.Click([](auto const &, auto const &) {
            if (g_queueSelectionMode) ToggleQueueSelectionMode();
        });
        g_panel.selectionTitle = MakeText(L"", 13);
        g_panel.selectionCount = MakeText(L"0", 12);
        g_panel.selectionTitle.VerticalAlignment(VerticalAlignment::Center);
        g_panel.selectionCount.VerticalAlignment(VerticalAlignment::Center);
        Automation::AutomationProperties::SetLiveSetting(g_panel.selectionCount, Automation::Peers::AutomationLiveSetting::Polite);
        StackPanel selectionActions;
        selectionActions.Orientation(Orientation::Horizontal);
        selectionActions.Spacing(12);
        selectionActions.Children().Append(g_panel.selectionTitle);
        selectionActions.Children().Append(g_panel.selectionCount);
        selectionActions.Children().Append(g_panel.queueAdd);
        selectionActions.Children().Append(g_panel.cancelSelection);
        g_panel.selectionBar = Border();
        vpaste::winui::ApplyStyle(g_panel.selectionBar, L"VPaste.SelectionBar");
        g_panel.selectionBar.Child(selectionActions);
        g_panel.selectionBar.HorizontalAlignment(HorizontalAlignment::Center);
        g_panel.selectionBar.VerticalAlignment(VerticalAlignment::Bottom);
        g_panel.selectionBar.Margin(Thickness{16, 0, 16, 12});
        g_panel.selectionBar.Visibility(Visibility::Collapsed);
        Grid::SetRow(g_panel.selectionBar, 1);
        root.Children().Append(g_panel.selectionBar);
        g_panel.undoDelete = vpaste::winui::NamedIconButton(SymbolIcon{Symbol::Undo}, Text(L"Undo deletion"));
        vpaste::winui::BindIconMotion(g_panel.undoDelete);
        Automation::AutomationProperties::SetAutomationId(g_panel.undoDelete, L"history-undo-delete");
        g_panel.undoDelete.Click([](auto const &, auto const &) { UndoHistoryRemoval(); });
        UpdateHistoryRemovalUndo();
        FontIcon queueIcon;
        queueIcon.FontFamily(Media::FontFamily{L"Segoe Fluent Icons, Segoe MDL2 Assets"});
        queueIcon.Glyph(L"\uF0E3"); // ClipboardList
        queueIcon.FontSize(vpaste::winui::CompactIconSize);
        queueIcon.Width(vpaste::winui::CompactIconSize);
        queueIcon.Height(vpaste::winui::CompactIconSize);
        g_panel.queueOpen = vpaste::winui::NamedIconButton(queueIcon, Text(L"Paste Queue"));
        vpaste::winui::BindIconMotion(g_panel.queueOpen);
        g_panel.queueOpen.Click([](auto const &, auto const &) {
            (void)SendRequest(g_queueViewActive ? L"queueClose" : L"queueOpen");
        });
        g_panel.appActions = std::make_unique<vpaste::winui::AppActions>(root,
            [](const std::wstring &operation, const std::wstring &argument) {
                if (operation == L"appTool") { g_searchSubmitRequestId = 0; CancelHoverPreview(); }
                return SendRequest(operation.c_str(), {}, false, 0, {}, {}, 0, argument);
            }, [](const winrt::hstring &message, bool error) { ShowFeedback(message, error); }, [] {
                if (g_panel.window) PostMessageW(g_panel.window, kFocusHistory, 0, 0);
            });
#ifdef _DEBUG
        g_panel.appActions->SetMaterialTunerCallback([] { ToggleMaterialTunerWindow(); });
#endif
        g_panel.appActions->RefreshLanguage();
        root.AllowDrop(true);
        const auto internalCardDrag = [](auto const &, auto const &args) {
            vpaste::winui::SuppressInternalCardDrag(args, g_panel.cardDrag && g_panel.cardDrag->Active());
        };
        root.DragEnter(internalCardDrag);
        root.DragOver(internalCardDrag);
        root.Drop(internalCardDrag);
        root.DragLeave([](auto const &, auto const &) {
            // 仅对活跃的历史卡片拖拽生效，内部以物理屏幕坐标复核防止子控件边界抖动误触隐藏。
            if (g_panel.cardDrag && g_panel.cardDrag->Active()) {
                (void)MaybeHidePanelForCardDrag();
            }
        });
        g_panel.hoverPreview = std::make_unique<vpaste::winui::HoverPreview>(
            [](const std::wstring &op, const std::wstring &hash) { (void)SendRequest(op.c_str(), hash); },
            [] { return g_behavior.hoverPreview && PointerHistoryAllowed(); });
        root.AddHandler(UIElement::PointerPressedEvent(), winrt::box_value(
            winrt::Microsoft::UI::Xaml::Input::PointerEventHandler{[](auto const &, auto const &) { CancelHoverPreview(); }}), true);
        g_panel.commands.Children().Append(g_panel.appActions->DeveloperGroup());
        g_panel.commands.Children().Append(g_panel.appActions->ToolsButton());
        g_panel.commands.Children().Append(g_panel.undoDelete);
        g_panel.commands.Children().Append(g_panel.queueOpen);
        g_panel.settings = vpaste::winui::NamedIconButton(
            vpaste::winui::MakeAnimatedIcon(AnimatedVisuals::AnimatedSettingsVisualSource{}, Symbol::Setting),
            Text(L"Settings"));
        vpaste::winui::BindAnimatedIcon(g_panel.settings, vpaste::winui::AnimatedIconHover::Scale);
        g_panel.settings.Click([](auto const &, auto const &) { (void)SendRequest(L"settings"); });
        g_panel.commands.Children().Append(g_panel.settings);
        g_panel.commands.Children().Append(g_panel.appActions->UpdateButton());
        for (const auto &action : {g_panel.undoDelete, g_panel.queueOpen, g_panel.settings}) {
            vpaste::winui::ApplyHeaderButton(action);
        }
        g_panel.more = Button();
        g_panel.more.Content(winrt::box_value(Text(L"Load more")));
        g_panel.more.MinHeight(32);
        g_panel.more.IsEnabled(false);
        g_panel.more.Click([](auto const &, auto const &) { RequestMoreHistory(); });
        g_panel.more.VerticalAlignment(VerticalAlignment::Center);
        g_panel.history.Footer(g_panel.more);
        g_panel.status = MakeText(Text(L"Loading clipboard history…"), 13);
        g_panel.status.VerticalAlignment(VerticalAlignment::Center);
        // 放宽状态提示最大宽度，减少西语/葡语加载提示过早省略。
        g_panel.status.MaxWidth(180);
        g_panel.status.MaxLines(1);
        g_panel.status.TextTrimming(TextTrimming::CharacterEllipsis);
        g_panel.status.Margin(Thickness{0, 0, 8, 0});
        g_panel.status.RegisterPropertyChangedCallback(TextBlock::TextProperty(), [](auto const &, auto const &) {
            ToolTipService::SetToolTip(g_panel.status, winrt::box_value(g_panel.status.Text()));
        });
        g_panel.status.Visibility(Visibility::Collapsed);
        g_panel.commands.Children().Append(g_panel.status);

        g_panel.filter.SelectionChanged([](auto const &sender, auto const &) {
            if (!g_panel.filter || sender != g_panel.filter) return;
            BringSelectedTabIntoView(g_panel.filter);
            if (!g_updatingLanguage) {
                g_updatingTagFilter = true;
                g_panel.customTabs.SelectedItem(nullptr);
                g_selectedFilterId.clear();
                g_panel.tagFilter.SelectedIndex(0);
                g_selectedTagId = 0;
                g_selectedTagName.clear();
                g_updatingTagFilter = false;
                RequestHistory();
                PostMessageW(g_panel.window, kFocusHistory, 0, 0);
            }
        });
        g_searchTimer = g_dispatcher.DispatcherQueue().CreateTimer();
        g_searchTimer.Interval(std::chrono::milliseconds(120));
        g_searchTimer.IsRepeating(false);
        g_searchTimer.Tick([](auto const &timer, auto const &) {
            timer.Stop();
            if (!g_searchComposing) RequestHistory();
        });
        g_feedbackTimer = g_dispatcher.DispatcherQueue().CreateTimer();
        g_feedbackTimer.Interval(std::chrono::seconds(3));
        g_feedbackTimer.IsRepeating(false);
        g_feedbackTimer.Tick([](auto const &, auto const &) { DismissFeedback(); });
        g_loadingTimer = g_dispatcher.DispatcherQueue().CreateTimer();
        g_loadingTimer.Interval(kLoadingIndicatorDelay);
        g_loadingTimer.IsRepeating(false);
        g_loadingTimer.Tick([](auto const &, auto const &) {
            if (IsHistorySearching() && !g_hashes.empty()) SetLoadingIndicatorVisible(true);
            else SetLoadingIndicatorVisible(false);
        });
        g_historyRemovalTimer = g_dispatcher.DispatcherQueue().CreateTimer();
        g_historyRemovalTimer.IsRepeating(false);
        g_historyRemovalTimer.Interval(std::chrono::milliseconds(150));
        g_historyRemovalTimer.Tick([](auto const &, auto const &) {
            RequestHistory(true, true);
        });
        g_indicatorClipTimer = g_dispatcher.DispatcherQueue().CreateTimer();
        g_indicatorClipTimer.IsRepeating(false);
        g_indicatorClipTimer.Interval(std::chrono::milliseconds(460));
        g_indicatorClipTimer.Tick([](auto const &, auto const &) {
            g_panel.indicatorCrossingToScroll = false;
            UpdateTabIndicatorClip(g_panel.indicatorInScroll);
        });

        g_panel.queueView = std::make_unique<vpaste::winui::QueueView>(
            [](const std::wstring &operation, const std::wstring &hash,
               const std::vector<std::wstring> &hashes, std::uint64_t removalUndo) {
                if (removalUndo) {
                    using namespace winrt::Windows::Data::Json;
                    JsonObject payload;
                    payload.Insert(L"removalUndo", JsonValue::CreateNumberValue(static_cast<double>(removalUndo)));
                    return SendEditorRequest(operation, payload);
                }
                return SendRequest(operation.c_str(), hash, false, 0, hashes);
            },
            [] { (void)SendRequest(L"queueClose"); });
        g_panel.queueView->RefreshLanguage();
        g_panel.queueView->SetTheme(root.RequestedTheme());
        g_panel.cardDrag = std::make_unique<vpaste::winui::CardDragSource>(
            [](const std::wstring &operation, const std::wstring &hash) { return SendRequest(operation.c_str(), hash); },
            [](bool accepted, const winrt::hstring &error) {
                const bool wasHiddenForDrag = std::exchange(g_hiddenForCardDrag, false);
                if (wasHiddenForDrag) {
                    // 拖出自动隐藏后的结束或 Esc 取消：不在隐藏态强刷历史或弹出反馈，
                    // 确保主面板彻底保持隐藏，待下次正常呼出时由 Rust show/toggle 自动刷新。
                    g_historyRefreshAfterDrag = false;
                    if (g_panel.dockMotion && (g_panel.dockMotion->Visible() || IsWindowVisible(g_panel.window))) {
                        g_panel.dockMotion->SetVisible(false, false);
                        if (const auto visibilityCb = SnapshotVisibilityCallback()) visibilityCb(false);
                    }
                    return;
                }
                if (!error.empty()) ShowFeedback(error, true);
                else if (accepted) ShowFeedback(Text(L"Sent to target application"));
                if (std::exchange(g_historyRefreshAfterDrag, false)) RequestHistory();
                PostMessageW(g_panel.window, kSyncHistoryViewport, 0, 0);
            },
            [] { return MaybeHidePanelForCardDrag(); });
        g_panel.imageExport = std::make_unique<vpaste::winui::ImageExport>(g_panel.window,
            [](const std::wstring &operation, const std::wstring &hash, const std::wstring &argument) {
                return SendRequest(operation.c_str(), hash, false, 0, {}, {}, 0, argument);
            }, [](const std::wstring &message, bool error) { ShowFeedback(winrt::hstring{message}, error); });

        g_panel.tagManager = std::make_unique<vpaste::winui::TagManager>(
            [](const std::wstring &operation, std::int64_t tagId,
               const std::wstring &name) {
                return SendTagManagerRequest(operation, tagId, name);
            },
            [] { SetTagManagerActive(false); });
        g_panel.tagManager->RefreshLanguage();
        g_panel.tagManager->SetTheme(root.RequestedTheme());
        g_panel.filterEditor = std::make_unique<vpaste::winui::FilterEditor>(
            SendEditorRequest,
            [](const winrt::Windows::Data::Json::JsonArray &items) {
                ApplyFilters(items);
            });
        g_panel.recordTagEditor = std::make_unique<vpaste::winui::RecordTagEditor>(SendEditorRequest,
            [](const std::wstring &operation, std::int64_t id, const std::wstring &name) {
                if (operation == L"recordTagCreate") {
                    SelectBuiltinCategory(0, false);
                    g_selectedTagId = id; g_selectedTagName = name;
                    const auto languageGuard = std::exchange(g_updatingLanguage, true);
                    g_panel.filter.SelectedItem(nullptr);
                    g_updatingLanguage = languageGuard;
                }
                RefreshTags();
                ShowFeedback(operation == L"recordTagDelete" ? Text(L"Tag deleted; clipboard items kept")
                    : operation == L"recordTagAssign" ? Text(L"Tag assigned to item") : Text(L"Tag saved"));
            });

        phase = "create native reader";
        g_panel.reader = std::make_unique<vpaste::winui::Reader>([](auto const &operation, auto generation, auto const &document) -> std::uint64_t {
            if (operation == L"nativeReaderClose") {
                // The shared command cancels hover first, then reserves the
                // explicit close so its focus return cannot be superseded.
                return SendRequest(L"previewClose");
            }
            if (operation == L"readerNext" || operation == L"readerPrevious" ||
                operation == L"readerNextCategory" || operation == L"readerPreviousCategory") {
                if (g_queueSelectionMode) return 0;
                NavigatePreview(operation == L"readerPrevious" || operation == L"readerPreviousCategory" ? -1 : 1,
                    operation == L"readerNextCategory" || operation == L"readerPreviousCategory");
                return 0;
            }
            return SendDocumentRequest(operation.c_str(), generation, document);
        }, g_panel.window);
        g_panel.reader->SetAppearance(root.RequestedTheme());
        phase = "attach panel controls";
        root.Children().Append(g_panel.shadowReceiver);
        // 正式主面板无命中拦截装饰层：主画布叠层 + 顶栏 1 DIP 底部分隔发丝线 + 1 DIP 顶部玻璃高光边，
        // 追加于 root.Children() 末尾以保持既有子索引不变。
        g_panel.canvasOverlay = Border();
        g_panel.canvasOverlay.IsHitTestVisible(false);
        g_panel.canvasOverlay.Visibility(Visibility::Collapsed);
        Grid::SetRow(g_panel.canvasOverlay, 1);
        Canvas::SetZIndex(g_panel.canvasOverlay, -1);
        root.Children().Append(g_panel.canvasOverlay);

        g_panel.headerDivider = Border();
        g_panel.headerDivider.Height(1);
        g_panel.headerDivider.HorizontalAlignment(HorizontalAlignment::Stretch);
        g_panel.headerDivider.VerticalAlignment(VerticalAlignment::Bottom);
        g_panel.headerDivider.IsHitTestVisible(false);
        g_panel.headerDivider.Visibility(Visibility::Collapsed);
        Grid::SetRow(g_panel.headerDivider, 0);
        Canvas::SetZIndex(g_panel.headerDivider, 10);
        root.Children().Append(g_panel.headerDivider);

        g_panel.headerHighlight = Border();
        g_panel.headerHighlight.Height(1);
        g_panel.headerHighlight.Margin(Thickness{0, 1, 0, 0});
        g_panel.headerHighlight.HorizontalAlignment(HorizontalAlignment::Stretch);
        g_panel.headerHighlight.VerticalAlignment(VerticalAlignment::Top);
        g_panel.headerHighlight.IsHitTestVisible(false);
        g_panel.headerHighlight.Visibility(Visibility::Collapsed);
        Grid::SetRow(g_panel.headerHighlight, 0);
        Canvas::SetZIndex(g_panel.headerHighlight, 11);
        root.Children().Append(g_panel.headerHighlight);

        g_panel.xamlSource.Content(g_panel.dockHost);
        const auto initialScale = GetDpiForWindow(g_panel.window) / 96.0;
        g_dockedLayout = {0, 0, static_cast<int>(std::lround(kWindowWidth * initialScale)),
            static_cast<int>(std::lround(kPanelHeight * initialScale)), initialScale, 1};
        ApplyActiveLayout();
        phase = "apply panel appearance";
        ConfigureAcrylicBackdrop(true);
        ApplyRowTheme();
        try {
            g_panelUiSettings = winrt::Windows::UI::ViewManagement::UISettings();
            g_advancedEffectsChanged = g_panelUiSettings.AdvancedEffectsEnabledChanged(
                winrt::auto_revoke,
                [](auto const &, auto const &) {
                    if (g_dispatcher) {
                        g_dispatcher.DispatcherQueue().TryEnqueue([] {
                            if (g_panel.root) {
                                ApplyRowTheme();
                            }
                            (void)SendRequest(L"transparencyCapabilitiesChanged");
                        });
                    }
                });
            g_animationsEnabledChanged = g_panelUiSettings.AnimationsEnabledChanged(
                winrt::auto_revoke,
                [](auto const &, auto const &) {
                    if (g_dispatcher) {
                        g_dispatcher.DispatcherQueue().TryEnqueue([] {
                            if (!GifAnimationsEnabled()) {
                                StopActiveGif(true);
                            }
                            SyncActiveGifPlayback();
                        });
                    }
                });
        } catch (...) {}
        UpdateHistoryState();
        ResizeIsland();
        g_panel.xamlSource.SiteBridge().Show();
        // 在本 STA 线程安装 EVENT_OBJECT_SHOW 钩子，兜底保护二级子菜单与动态控件创建的独立浮层。
        if (!vpaste::winui::InstallPopupPrivacyEventHook()) {
            LogWinUiDiagnostic("popup_privacy_hook_install_failed", "SetWinEventHook returned null");
        }
        (void)SendRequest(L"appState");
        return S_OK;
    } catch (const winrt::hresult_error &error) {
        const auto messageText = winrt::to_string(error.message());
        std::fprintf(stderr, "WinUI startup failed during %s: 0x%08X %s\n",
            phase, static_cast<unsigned>(error.code()), messageText.c_str());
        LogWinUiError(phase, error.code(), messageText);
        HWND windowToDestroy = nullptr;
        {
            std::lock_guard lock(g_stateMutex);
            windowToDestroy = g_panel.window;
        }
        if (windowToDestroy != nullptr) {
            DestroyWindow(windowToDestroy);
        }
        return error.code();
    } catch (...) {
        LogWinUiError(phase, E_FAIL);
        HWND windowToDestroy = nullptr;
        {
            std::lock_guard lock(g_stateMutex);
            windowToDestroy = g_panel.window;
        }
        if (windowToDestroy != nullptr) {
            DestroyWindow(windowToDestroy);
        }
        return E_FAIL;
    }
}

void RunUiThread(bool english) noexcept {
    // 无论正常退出还是启动失败提前返回，均在退出前更新 g_uiThreadExited 并通知等待方。
    struct UiThreadExitSignal {
        ~UiThreadExitSignal() noexcept {
            std::lock_guard lock(g_stateMutex);
            g_uiThreadExited = true;
            g_startFinished = true;
            g_stateChanged.notify_all();
        }
    } exitSignal;

    const HRESULT apartment = CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
    if (FAILED(apartment)) {
        std::lock_guard lock(g_stateMutex);
        g_startResult = apartment;
        g_startFinished = true;
        g_stateChanged.notify_all();
        return;
    }

    HRESULT result = S_OK;
    winrt::Microsoft::UI::Xaml::Application xamlApplication{nullptr};
    try {
        vpaste::winui::UseLanguage(english);
        g_dispatcher = winrt::Microsoft::UI::Dispatching::DispatcherQueueController::
            CreateOnCurrentThread();
        xamlApplication = winrt::make<XamlApplication>().as<
            winrt::Microsoft::UI::Xaml::Application>();
        result = CreatePanel();
    } catch (const winrt::hresult_error &error) {
        result = error.code();
    } catch (...) {
        result = E_FAIL;
    }

    bool shouldRunEventLoop = false;
    {
        std::lock_guard lock(g_stateMutex);
        g_startResult = result;
        g_startFinished = true;
        shouldRunEventLoop = SUCCEEDED(result) && !g_shutdownRequested;
        g_stateChanged.notify_all();
    }
    if (shouldRunEventLoop) {
        // The Windows App SDK event loop also pretranslates WinUI input messages.
        SafeCleanup("run_event_loop", [] {
            g_dispatcher.DispatcherQueue().RunEventLoop();
        });
    } else if (SUCCEEDED(result)) {
        // 启动超时后主线程已发起 shutdown，跳过消息循环直接销毁窗口并走标准清理段。
        HWND windowToDestroy = nullptr;
        {
            std::lock_guard lock(g_stateMutex);
            windowToDestroy = g_panel.window;
        }
        if (windowToDestroy != nullptr && IsWindow(windowToDestroy)) {
            SafeCleanup("destroy_abandoned_window", [windowToDestroy] {
                DestroyWindow(windowToDestroy);
            });
        }
    }

    // Release UI objects on their STA even when startup failed, before COM ends.
    // 每步清理独立隔离异常，确保半初始化失败后能完整卸载并让 Rust 主线程安全回退到 WebView。
    SafeCleanup("cleanup_popup_privacy_hook", [] { vpaste::winui::UninstallPopupPrivacyEventHook(); });
    SafeCleanup("cleanup_dock_motion", [] { g_panel.dockMotion.reset(); });
    SafeCleanup("cleanup_tab_indicator", [] { g_panel.tabIndicator.reset(); });
    g_panel.indicatorSelection = {};
    g_hiddenForCardDrag = false;
    g_historyRefreshAfterDrag = false;
    SafeCleanup("cleanup_card_drag", [] { g_panel.cardDrag.reset(); });
    SafeCleanup("cleanup_history_scroll_events", [] {
        g_panel.historyScrollChanged.revoke();
        g_panel.historyManipulation.revoke();
    });
    SafeCleanup("cleanup_history_verify_rendering", [] {
        if (g_historyVerifyToken) {
            winrt::Microsoft::UI::Xaml::Media::CompositionTarget::Rendering(*g_historyVerifyToken);
            g_historyVerifyToken.reset();
        }
    });
    g_panel.historyScroll = nullptr;
    g_historyView = {};
    SafeCleanup("cleanup_history_removal_timer", [] {
        if (g_historyRemovalTimer) g_historyRemovalTimer.Stop();
        g_historyRemovalTimer = nullptr;
    });
    g_historyRemovalRequest = g_removalUndo = g_removalStateAfter = g_historyRemovalRefreshId = 0;
    g_historyRemovalQueue.clear();
    g_committedHistoryRemovals.clear();
    SafeCleanup("cleanup_image_export", [] { g_panel.imageExport.reset(); });
    SafeCleanup("cleanup_reader", [] { g_panel.reader.reset(); });
    SafeCleanup("cleanup_text_editor", [] { g_panel.textEditor.reset(); });
    g_textEditorOpenRequest = 0;
    g_textEditorRequestedCard.reset();
    g_textEditorOrigin.reset();
    g_textEditorRefreshAfterSave = false;
    g_textEditorReturnAfterQuery.reset();
    SafeCleanup("cleanup_onboarding", [] { g_panel.onboarding.reset(); });
    SafeCleanup("cleanup_filter_editor", [] { g_panel.filterEditor.reset(); });
    SafeCleanup("cleanup_record_tag_editor", [] { g_panel.recordTagEditor.reset(); });
    g_customFilters.clear();
    g_tutorialPreviewFilters.reset();
    g_selectedFilterId.clear();
    SafeCleanup("cleanup_search_timer", [] {
        if (g_searchTimer != nullptr) {
            if (g_searchTimer.IsRunning()) {
                g_searchTimer.Stop();
            }
            g_searchTimer = nullptr;
        }
    });
    SafeCleanup("cleanup_feedback", [] {
        DismissFeedback();
        g_panel.historyRemovalNotice = nullptr;
        g_feedbackTimer = nullptr;
    });
    SafeCleanup("cleanup_loading_indicator", [] {
        HideLoadingIndicator();
        g_loadingTimer = nullptr;
    });
    SafeCleanup("cleanup_hover_preview", [] { g_panel.hoverPreview.reset(); });
    g_hoverPosition.reset();
    g_latestHoverRequestId = 0;
    SafeCleanup("cleanup_app_actions", [] { g_panel.appActions.reset(); });
    SafeCleanup("cleanup_xaml_source", [] {
        if (g_panel.xamlSource != nullptr) {
            // DestroyWindow has disconnected the island; do not set its properties.
            g_panel.xamlSource.Close();
            g_panel.xamlSource = nullptr;
        }
    });
    SafeCleanup("cleanup_search_events", [] {
        g_panel.searchChanging.revoke();
        g_panel.searchCompositionStarted.revoke();
        g_panel.searchCompositionEnded.revoke();
    });
    g_panel.search = nullptr;
    g_panel.searchField = nullptr;
    g_panel.searchLead = nullptr;
    g_panel.searchPointerOver = false;
    g_searchText = L"";
    g_searchComposing = false;
    g_panel.searchButton = nullptr;
    g_panel.commands = nullptr;
    g_panel.tabArea = nullptr;
    g_panel.filter = nullptr;
    g_panel.tabDivider = nullptr;
    g_panel.filterScrollHost = nullptr;
    g_panel.filterScroll = nullptr;
    g_panel.filterStrip = nullptr;
    g_panel.filterFadeLeft = nullptr;
    g_panel.filterFadeRight = nullptr;
    g_panel.tabIndicatorHost = nullptr;
    g_panel.tabDropMarker = nullptr; g_tabDrop = {}; g_renderedDynamicTabs = L"";
    g_panel.indicatorInScroll = false;
    g_panel.indicatorCrossingToScroll = false;
    if (g_indicatorClipTimer) { g_indicatorClipTimer.Stop(); g_indicatorClipTimer = nullptr; }
    g_panel.customTabs = nullptr;
    g_panel.addTag = nullptr;
    g_panel.tagFilter = nullptr;
    g_panel.history = nullptr;
    g_panel.status = nullptr;
    g_panel.loading = nullptr;
    g_panel.emptyState = nullptr;
    g_panel.emptyIcon = nullptr;
    g_panel.resetFilters = nullptr;
    g_panel.retry = nullptr;
    g_panel.cancelSelection = nullptr;
    g_panel.selectionBar = nullptr;
    g_panel.selectionTitle = nullptr;
    g_panel.selectionCount = nullptr;
    g_panel.deletionDialog = nullptr;
    g_tabDeleteRequest = 0;
    g_tabDeleteOperation.clear();
    g_panel.feedback = nullptr;
    g_panel.staleHistory = nullptr;
    g_panel.queueAdd = nullptr;
    g_panel.queueOpen = nullptr;
    g_panel.undoDelete = nullptr;
    g_panel.settings = nullptr;
    g_panel.more = nullptr;
    g_panel.topBorder = nullptr;
    g_panel.dockHost = nullptr;
    g_panel.viewport = nullptr;
    g_panel.header = nullptr;
    g_panel.shadowReceiver = nullptr;
    g_panel.root = nullptr;
    SafeCleanup("cleanup_menu_input", [] { g_panel.menuInput.reset(); });
    SafeCleanup("cleanup_tray_window", [] { g_panel.trayWindow.reset(); });
    SafeCleanup("cleanup_queue_window", [] { g_panel.queueWindow.reset(); });
    g_panel.headerDivider = nullptr;
    g_panel.headerHighlight = nullptr;
    g_panel.canvasOverlay = nullptr;
#ifdef _DEBUG
    SafeCleanup("cleanup_acrylic_tuner", [] { g_panel.acrylicTuner.reset(); });
#endif
    SafeCleanup("cleanup_queue_view", [] { g_panel.queueView.reset(); });
    g_queueViewActive = false;
    SafeCleanup("cleanup_tag_manager", [] { g_panel.tagManager.reset(); });
    g_panel.tagManagerViewActive = false;
    SafeCleanup("cleanup_window_canvas_resource", [] {
        if (g_panel.windowCanvas) {
            if (const auto app = winrt::Microsoft::UI::Xaml::Application::Current()) {
                app.Resources().Remove(winrt::box_value(vpaste::winui::WindowCanvasResource));
            }
            g_panel.windowCanvas = nullptr;
        }
    });
    g_panel.acrylicBackdrop = nullptr;
    SafeCleanup("cleanup_advanced_effects_event", [] {
        g_advancedEffectsChanged.revoke();
        g_animationsEnabledChanged.revoke();
        g_panelUiSettings = nullptr;
    });
    g_transparencyPreviewActive = false;
    g_previewTransparencyPct.reset();
    g_configuredTransparencyPct = 50;
    g_panel.dockFramePresented = false;
    g_hashes.clear();
    g_favorites.clear();
    g_pendingFavoriteBounce.reset();
    g_pinned.clear();
    g_pendingPinBounce.reset();
    g_pendingPinSelection.reset();
    g_nextPinned = false;
    g_nextPinnedAt = 0;
    g_queueSelectionAddRequest = 0;
    g_queueSelectionAdding = false;
    g_queueSubmittedHashes.clear();
    SafeCleanup("cleanup_history_rows", [] {
        StopActiveGif(true);
        CancelAllCardBitmapLoads();
        g_panel.rows.clear();
    });
    // 在 XAML 宿主和 COM 卸载之前显式释放文件图标弱引用缓存，杜绝线程退出时 TLS 晚于 CoUninitialize 释放触发 AV。
    SafeCleanup("cleanup_shared_file_icons", [] { vpaste::winui::ClearSharedFileIcons(); });
    g_linkPreviewVisible = false;
    g_visibleLinkPreviewSession = 1;
    g_linkPreviewView = 1;
    g_postedLinkPreviewSession = 0;
    g_tagNames.clear();
    g_highlightTerms.clear();
    g_tagIds.clear();
    g_recordTagsLoaded = false;
    g_cardTagRequests.clear();
    g_recordTagAssignmentTarget.reset();
    g_dynamicIds.clear(); g_tabOrder.clear(); g_tabOrderLoadRequest = 0; g_tabOrderSaveRequest = 0;
    g_selectedTagId = 0;
    g_selectedTagName.clear();
    SafeCleanup("cleanup_unhandled_exception_revoker", [] { g_unhandledExceptionRevoker.revoke(); });
    SafeCleanup("cleanup_xaml_manager", [] {
        if (g_panel.xamlManager != nullptr) {
            g_panel.xamlManager.Close();
            g_panel.xamlManager = nullptr;
        }
    });
    SafeCleanup("cleanup_dispatcher_shutdown", [] {
        if (g_dispatcher != nullptr) {
            g_dispatcher.ShutdownQueue();
        }
    });
    SafeCleanup("cleanup_xaml_application", [&] { xamlApplication = nullptr; });
    SafeCleanup("cleanup_dispatcher_release", [] { g_dispatcher = nullptr; });
    CoUninitialize();
}

LRESULT SendPanelMessage(UINT message, WPARAM wparam = 0, LPARAM lparam = 0) noexcept {
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (window == nullptr || !IsWindow(window)) {
        return E_UNEXPECTED;
    }
    return SendMessageW(window, message, wparam, lparam);
}

} // namespace

extern "C" __declspec(dllexport) std::uint32_t vpaste_winui_protocol_version() noexcept {
    return vpaste::winui::BridgeVersion;
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_diagnostics_log_path(
    const wchar_t *path) noexcept {
    if (path == nullptr || path[0] == L'\0') {
        g_diagnostics.SetPath({});
        return S_OK;
    }
    g_diagnostics.SetPath(std::wstring(path));
    return S_OK;
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_initialize(
    VisibilityChanged visibilityChanged, PanelRequest request, bool english,
    bool singleClickPaste) noexcept {
    std::unique_lock lock(g_stateMutex);
    if (g_uiThreadDetached.load(std::memory_order_acquire)) {
        return E_FAIL;
    }
    if (g_uiThread.joinable()) {
        if (!g_stateChanged.wait_for(lock, std::chrono::seconds(30),
                                     [] { return g_startFinished; })) {
            g_startTimedOut = true;
            return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
        }
        return g_startResult;
    }
    g_visibilityChanged = visibilityChanged;
    g_request = request;
    g_singleClickPaste = singleClickPaste;
    g_startFinished = false;
    g_startTimedOut = false;
    g_shutdownRequested = false;
    g_uiThreadExited = false;
    g_startResult = E_PENDING;
    try {
        g_uiThread = std::thread(RunUiThread, english);
    } catch (...) {
        return E_FAIL;
    }
    if (!g_stateChanged.wait_for(lock, std::chrono::seconds(30),
                                 [] { return g_startFinished; })) {
        g_startTimedOut = true;
        LogWinUiDiagnostic("startup_timeout", "timeoutMs=30000");
        return HRESULT_FROM_WIN32(ERROR_TIMEOUT);
    }
    return g_startResult;
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_show() noexcept {
    return static_cast<int32_t>(SendPanelMessage(kShowWindow));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_layout(const PanelLayout *layout) noexcept {
    if (!layout || layout->width <= 0 || layout->height <= 0 ||
        !std::isfinite(layout->screenScale) || layout->screenScale <= 0 ||
        !std::isfinite(layout->panelScale) || layout->panelScale <= 0) return E_INVALIDARG;
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (!window || !IsWindow(window)) return E_UNEXPECTED;
    // The synchronous send keeps this caller-owned copy alive until consumed.
    const auto copied = *layout;
    return static_cast<int32_t>(SendMessageW(window, kSetLayout, 0, reinterpret_cast<LPARAM>(&copied)));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_get_layout(PanelLayout *layout) noexcept {
    if (!layout) return E_INVALIDARG;
    HWND window = nullptr;
    { std::lock_guard lock(g_stateMutex); window = g_panel.window; }
    if (!window || !IsWindow(window)) return E_UNEXPECTED;
    // The caller owns this output until the synchronous STA message returns.
    return static_cast<int32_t>(SendMessageW(window, kGetLayout, 0, reinterpret_cast<LPARAM>(layout)));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_preview_layout(const PanelLayout *layout) noexcept {
    if (!layout || layout->width <= 0 || layout->height <= 0 ||
        !std::isfinite(layout->screenScale) || layout->screenScale <= 0 ||
        !std::isfinite(layout->panelScale) || layout->panelScale <= 0) return E_INVALIDARG;
    const auto copied = *layout;
    return static_cast<int32_t>(SendPanelMessage(
        kSetPreviewLayout, 0, reinterpret_cast<LPARAM>(&copied)));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_size_preview(
    bool visible, bool restoreVisible) noexcept {
    return static_cast<int32_t>(SendPanelMessage(kSetSizePreview, visible, restoreVisible));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_transparency(
    std::uint32_t transparencyPct) noexcept {
    const std::uint32_t clamped = std::min<std::uint32_t>(transparencyPct, 100U);
    return static_cast<int32_t>(SendPanelMessage(kSetTransparency, static_cast<WPARAM>(clamped)));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_transparency_preview(
    bool active, std::uint32_t transparencyPct, bool forceInputActive) noexcept {
    TransparencyPreviewArgs args{
        active,
        static_cast<int>(std::min<std::uint32_t>(transparencyPct, 100U)),
        forceInputActive,
    };
    return static_cast<int32_t>(SendPanelMessage(
        kSetTransparencyPreview, 0, reinterpret_cast<LPARAM>(&args)));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_get_transparency_capabilities(
    bool *highContrast, bool *transparencySupported) noexcept {
    if (!highContrast || !transparencySupported) return E_INVALIDARG;
    TransparencyCapabilities caps{false, false};
    const auto hr = static_cast<int32_t>(SendPanelMessage(
        kGetTransparencyCapabilities, 0, reinterpret_cast<LPARAM>(&caps)));
    if (SUCCEEDED(hr)) {
        *highContrast = caps.highContrast;
        *transparencySupported = caps.transparencySupported;
    }
    return hr;
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_capture_hidden(bool hidden) noexcept {
    return static_cast<int32_t>(SendPanelMessage(kSetCaptureHidden, hidden ? 1 : 0));
}

extern "C" __declspec(dllexport) std::uintptr_t vpaste_winui_window_handle() noexcept {
    std::lock_guard lock(g_stateMutex);
    return reinterpret_cast<std::uintptr_t>(g_panel.window);
}

extern "C" __declspec(dllexport) std::uintptr_t vpaste_winui_reader_handle() noexcept {
    return vpaste::winui::ReaderWindowHandle();
}

extern "C" __declspec(dllexport) std::uintptr_t vpaste_winui_queue_handle() noexcept {
    return vpaste::winui::QueueWindow::PublishedHandle();
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_focus_history() noexcept {
    std::lock_guard lock(g_stateMutex);
    if (!g_panel.window || !IsWindow(g_panel.window)) return S_FALSE;
    return PostMessageW(g_panel.window, kFocusHistory, 0, kPreviewFocusReturn) ? S_OK : HRESULT_FROM_WIN32(GetLastError());
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_hide() noexcept {
    return static_cast<int32_t>(SendPanelMessage(kHideWindow));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_behavior(
    const std::uint8_t *bytes, std::size_t length) noexcept {
    if (!bytes || length == 0 || length > vpaste::winui::MaxRequestBytes) return E_INVALIDARG;
    try {
        HWND window = nullptr;
        { std::lock_guard lock(g_stateMutex); window = g_panel.window; }
        if (!window || !IsWindow(window)) return E_UNEXPECTED;
        const std::string copied{reinterpret_cast<const char *>(bytes), length};
        // SendMessage consumes the caller-owned string before returning.
        return static_cast<int32_t>(SendMessageW(window, kSetBehavior, 0, reinterpret_cast<LPARAM>(&copied)));
    } catch (...) { return winrt::to_hresult(); }
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_hide_for_queue_paste() noexcept {
    return static_cast<int32_t>(SendPanelMessage(kHideForQueuePaste));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_toggle() noexcept {
    return static_cast<int32_t>(SendPanelMessage(kToggleWindow));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_refresh() noexcept {
    return static_cast<int32_t>(SendPanelMessage(kRefreshHistory));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_refresh_tags() noexcept {
    return static_cast<int32_t>(SendPanelMessage(kRefreshTags));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_theme(std::uint32_t theme) noexcept {
    if (theme > 2) {
        return E_INVALIDARG;
    }
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (window == nullptr || !IsWindow(window)) {
        return E_UNEXPECTED;
    }
    return static_cast<int32_t>(SendMessageW(window, kSetTheme, theme, 0));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_language(bool english) noexcept {
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (window == nullptr || !IsWindow(window)) {
        return E_UNEXPECTED;
    }
    return static_cast<int32_t>(SendMessageW(window, kSetLanguage, english ? 1 : 0, 0));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_click_mode(
    bool singleClickPaste) noexcept {
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (window == nullptr || !IsWindow(window)) {
        return E_UNEXPECTED;
    }
    return static_cast<int32_t>(SendMessageW(window, kSetClickMode, singleClickPaste ? 1 : 0, 0));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_set_queue_view(bool active) noexcept {
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (window == nullptr || !IsWindow(window)) {
        return E_UNEXPECTED;
    }
    return static_cast<int32_t>(SendMessageW(window, kSetQueueView, active ? 1 : 0, 0));
}

extern "C" __declspec(dllexport) int32_t vpaste_winui_show_queue_no_activate() noexcept {
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (window == nullptr || !IsWindow(window)) {
        return E_UNEXPECTED;
    }
    return static_cast<int32_t>(SendMessageW(window, kShowQueueNoActivate, 0, 0));
}

extern "C" __declspec(dllexport) void vpaste_winui_receive(
    const std::uint8_t *bytes, std::size_t length) noexcept {
    if (bytes == nullptr || length == 0 || length > vpaste::winui::MaxDocumentBytes) {
        return;
    }
    HWND window = nullptr;
    {
        std::lock_guard lock(g_stateMutex);
        window = g_panel.window;
    }
    if (window == nullptr || !IsWindow(window)) {
        return;
    }
    auto response = std::make_unique<std::string>(
        reinterpret_cast<const char *>(bytes), length);
    if (PostMessageW(window, kPanelResponse, 0,
                     reinterpret_cast<LPARAM>(response.get()))) {
        response.release();
    }
}

extern "C" __declspec(dllexport) bool vpaste_winui_ui_thread_detached() noexcept {
    return g_uiThreadDetached.load(std::memory_order_acquire);
}

extern "C" __declspec(dllexport) void vpaste_winui_shutdown() noexcept {
    HWND window = nullptr;
    HANDLE threadHandle = nullptr;
    bool timedOut = false;
    bool joinable = false;
    {
        std::lock_guard lock(g_stateMutex);
        g_shutdownRequested = true;
        g_visibilityChanged = nullptr;
        g_request = nullptr;
        joinable = g_uiThread.joinable();
        if (joinable) {
            window = g_panel.window;
            timedOut = g_startTimedOut || !g_startFinished;
            threadHandle = reinterpret_cast<HANDLE>(g_uiThread.native_handle());
        }
    }

    if (!joinable) {
        return;
    }

    if (window != nullptr && IsWindow(window)) {
        if (timedOut) {
            // 启动已超时卡死时仅异步投递停止消息，严禁同步 SendMessageW 卡死主线程。
            (void)PostMessageW(window, kStopWindow, 0, 0);
        } else {
            DWORD_PTR ignored = 0;
            if (!SendMessageTimeoutW(window, kStopWindow, 0, 0,
                                     SMTO_ABORTIFHUNG | SMTO_NORMAL,
                                     kUiShutdownTimeoutMs, &ignored)) {
                (void)PostMessageW(window, kStopWindow, 0, 0);
            }
        }
    }

    const DWORD waitResult = threadHandle != nullptr
        ? WaitForSingleObject(threadHandle, kUiShutdownTimeoutMs)
        : WAIT_OBJECT_0;

    std::unique_lock lock(g_stateMutex);
    if (!g_uiThread.joinable()) {
        return;
    }
    if (waitResult == WAIT_OBJECT_0 || g_uiThreadExited) {
        // 正常退出路径：UI 线程已在超时内结束，走干净同步 join()。
        std::thread toJoin = std::move(g_uiThread);
        lock.unlock();
        toJoin.join();
    } else {
        // UI 线程在限定超时内仍未退出：记录诊断日志并安全 detach，严禁无限 join 卡死主线程阻断 WebView 回退。
        g_uiThreadDetached.store(true, std::memory_order_release);
        std::thread toDetach = std::move(g_uiThread);
        const bool wasTimedOut = g_startTimedOut;
        lock.unlock();
        char details[160]{};
        std::snprintf(details, sizeof(details),
                      "waitResult=%lu timeoutMs=%lu startTimedOut=%d hasWindow=%d",
                      static_cast<unsigned long>(waitResult),
                      static_cast<unsigned long>(kUiShutdownTimeoutMs),
                      wasTimedOut ? 1 : 0,
                      window != nullptr ? 1 : 0);
        LogWinUiDiagnostic("shutdown_ui_thread_timeout", details);
        std::fprintf(stderr, "WinUI UI thread did not exit within %lums (%s); detaching to unblock shutdown/fallback.\n",
                     static_cast<unsigned long>(kUiShutdownTimeoutMs), details);
        toDetach.detach();
    }
}

#ifdef _DEBUG
#include "WinUiPanelSelfTests.inc"
#endif
