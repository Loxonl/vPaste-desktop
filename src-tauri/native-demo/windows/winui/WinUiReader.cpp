#include "WinUiLanguage.h"
#include "WinUiReader.h"
#include "WinUiResourceProbe.h"
#include "WinUiAppearance.h"
#include "WinUiCapturePrivacy.h"
#include "WinUiHeaderArtwork.h"
#include "WinUiIconMotion.h"
#include "WinUiMotion.h"
#include "WinUiGeometry.h"
#include "WinUiRichContent.h"
#include "WinUiCardContent.h"
#include "WinUiCardActions.h"
#include <dwmapi.h>
#include <objbase.h>
#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <optional>
#include <utility>
#include <thread>
#ifdef _DEBUG
#include <cstdio>
#include <vector>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Provider.h>
#include <winrt/Windows.Storage.h>
winrt::Windows::Foundation::IAsyncAction NextNativeFrame();
winrt::Windows::Foundation::IAsyncAction CaptureNativeView(
    winrt::Microsoft::UI::Xaml::FrameworkElement view,
    winrt::Windows::Storage::StorageFolder folder, winrt::hstring name);
#endif
#include <winrt/Microsoft.UI.Content.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include "WinUiBackdrop.h"
#include <winrt/Microsoft.UI.Input.h>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.Storage.Streams.h>
#include <winrt/Windows.UI.h>
#include <winrt/Windows.UI.Text.h>
#include <winrt/Windows.UI.ViewManagement.h>

namespace vpaste::winui {
namespace {
using namespace winrt::Microsoft::UI::Xaml;
using namespace winrt::Microsoft::UI::Xaml::Controls;
using namespace winrt::Microsoft::UI::Xaml::Media;
using namespace winrt::Windows::Data::Json;
using winrt::Windows::UI::Color;
constexpr wchar_t ReaderClass[] = L"VPasteWinUiReader";
static_assert(ShowsClipboardContent(ReaderClass));
constexpr UINT ReaderFrameMessage = WM_APP + 0x3F1;
constexpr double FormHeadingInset = 12;
constexpr auto CopyFeedbackDuration = std::chrono::milliseconds(1200);
constexpr double ImageToolsRestOpacity = 0.58;
// DWMWA_SYSTEMBACKDROP_TYPE was added after our minimum SDK. Use it as a
// capability check: below it the browser fallback can only use a solid fill.
constexpr DWORD ReaderBackdropAttribute = 38;
std::atomic<HWND> publishedWindow{nullptr};

TextBlock ReaderText(winrt::hstring const &text, double size = 14) {
    TextBlock block;
    block.Text(text); block.FontSize(size);
    block.TextWrapping(TextWrapping::Wrap);
    ApplyStyle(block, L"VPaste.Body"); block.FontSize(size);
    return block;
}

FontIcon ReaderGlyph(wchar_t const *glyph) {
    FontIcon icon;
    icon.FontFamily(FontFamily{L"Segoe Fluent Icons, Segoe MDL2 Assets"});
    icon.FontSize(CompactIconSize);
    icon.Glyph(glyph);
    return icon;
}

void BindReaderPinMotion(Primitives::ToggleButton const &button, FontIcon const &icon) {
    icon.IsHitTestVisible(false);
    const auto update = [weak = winrt::make_weak(icon)](IconInteraction interaction) {
        if (const auto glyph = weak.get()) SetGlyphInteraction(glyph, interaction);
    };
    const auto pointer = [&](RoutedEvent const &event, Input::PointerEventHandler const &handler) {
        button.AddHandler(event, winrt::box_value(handler), true);
    };
    pointer(UIElement::PointerEnteredEvent(), [update](auto const &, auto const &args) {
        if (args.Pointer().PointerDeviceType() != winrt::Microsoft::UI::Input::PointerDeviceType::Touch)
            update(IconInteraction::PointerOver);
    });
    pointer(UIElement::PointerPressedEvent(), [update](auto const &sender, auto const &args) {
        if (args.GetCurrentPoint(sender.template as<UIElement>()).Properties().IsLeftButtonPressed())
            update(IconInteraction::Pressed);
    });
    const Input::PointerEventHandler reset{[update](auto const &, auto const &) { update(IconInteraction::Normal); }};
    pointer(UIElement::PointerReleasedEvent(), reset);
    pointer(UIElement::PointerExitedEvent(), reset);
    pointer(UIElement::PointerCanceledEvent(), reset);
    pointer(UIElement::PointerCaptureLostEvent(), reset);
    const auto key = [](Input::KeyRoutedEventArgs const &args) {
        using winrt::Windows::System::VirtualKey;
        return args.Key() == VirtualKey::Space || args.Key() == VirtualKey::Enter;
    };
    button.AddHandler(UIElement::KeyDownEvent(), winrt::box_value(Input::KeyEventHandler{
        [update, key](auto const &, auto const &args) {
            if (key(args) && !args.KeyStatus().WasKeyDown) update(IconInteraction::Pressed);
        }}), true);
    button.AddHandler(UIElement::KeyUpEvent(), winrt::box_value(Input::KeyEventHandler{
        [update, key](auto const &, auto const &args) { if (key(args)) update(IconInteraction::Normal); }}), true);
    button.LostFocus([update](auto const &, auto const &) { update(IconInteraction::Reset); });
    button.Unloaded([update](auto const &, auto const &) { update(IconInteraction::Reset); });
    button.RegisterPropertyChangedCallback(Control::IsEnabledProperty(), [update](auto const &sender, auto const &) {
        if (!sender.template as<Control>().IsEnabled()) update(IconInteraction::Reset);
    });
}

struct ReaderCopyButton {
    FontIcon icon{nullptr};
    TextBlock label{nullptr};

    void Attach(Button const &button) {
        icon = ReaderGlyph(L"\uE8C8");
        label = ReaderText(L"", 13);
        label.VerticalAlignment(VerticalAlignment::Center);
        label.ClearValue(FrameworkElement::StyleProperty());
        StackPanel content;
        content.Orientation(Orientation::Horizontal); content.Spacing(5);
        content.Children().Append(icon); content.Children().Append(label);
        button.Content(content);
        BindIconMotion(button, icon);
    }

    void Set(Button const &button, winrt::hstring const &text, bool copied) const {
        icon.Glyph(copied ? L"\uE73E" : L"\uE8C8");
        label.Text(text);
        Automation::AutomationProperties::SetName(button, text);
    }
};

Color ReaderSystemColor(int index) {
    const auto color = GetSysColor(index);
    return {255, GetRValue(color), GetGValue(color), GetBValue(color)};
}

Canvas ReaderTransparencyMatte() {
    Canvas matte; matte.IsHitTestVisible(false);
    // Tile the shared 256-DIP source rather than stretching its 8-DIP cells or
    // allocating another decoded image at every preview/window size.
    const auto paint = [](Canvas const &canvas) {
        RectangleGeometry clip; clip.Rect({0, 0, static_cast<float>(canvas.ActualWidth()), static_cast<float>(canvas.ActualHeight())});
        canvas.Clip(clip);
        const bool contrast = HighContrastEnabled(), dark = canvas.ActualTheme() == ElementTheme::Dark;
        const auto columns = static_cast<int>(std::ceil(canvas.ActualWidth() / 256));
        const auto rows = static_cast<int>(std::ceil(canvas.ActualHeight() / 256));
        const auto key = winrt::to_hstring(columns) + L":" + winrt::to_hstring(rows) + (contrast ? L":contrast" : dark ? L":dark" : L":light");
        if (canvas.Tag() && winrt::unbox_value<winrt::hstring>(canvas.Tag()) == key) return;
        canvas.Tag(winrt::box_value(key)); canvas.Children().Clear();
        if (contrast) return;
        for (int y = 0; y < rows; ++y) for (int x = 0; x < columns; ++x) {
            Border tile; tile.Width(256); tile.Height(256); tile.Background(TransparencyBrush(dark));
            Canvas::SetLeft(tile, x * 256); Canvas::SetTop(tile, y * 256); canvas.Children().Append(tile);
        }
    };
    matte.SizeChanged([paint](auto const &sender, auto const &) { paint(sender.as<Canvas>()); });
    matte.ActualThemeChanged([paint](auto const &sender, auto const &) { paint(sender.as<Canvas>()); });
    return matte;
}

struct ReaderImagePane {
    Grid root, viewport, frame;
    ScrollViewer scroll;
    Image image;
    Canvas matte{nullptr};
    Border tools;
    Button zoomOut{nullptr}, zoomReset, zoomIn{nullptr}, copy{nullptr}, ocr{nullptr};
    InfoBar error{nullptr};
    ReaderCopyButton copyContent;
    TextBlock zoomLabel;
    double naturalWidth = 0, naturalHeight = 0;
    std::optional<double> zoom;
    bool pointerInside = false, focusInside = false, contrast = false;
    XamlRoot::Changed_revoker rootChanged;

    double PixelScale() const { return root.XamlRoot() ? root.XamlRoot().RasterizationScale() : 1.0; }

    double FitZoom() const {
        if (naturalWidth <= 0 || naturalHeight <= 0) return 1;
        const auto raster = PixelScale();
        return std::min({raster, scroll.ActualWidth() * raster / naturalWidth, scroll.ActualHeight() * raster / naturalHeight});
    }

    void SizeImage() const {
        const auto fit = FitZoom();
        if (fit <= 0 || naturalWidth <= 0 || naturalHeight <= 0) return;
        const auto scale = zoom.value_or(fit) / PixelScale();
        const auto width = scale * naturalWidth, height = scale * naturalHeight;
        frame.Width(width); frame.Height(height);
        if (matte) {
            matte.Width(std::min(width, scroll.ActualWidth()));
            matte.Height(std::min(height, scroll.ActualHeight()));
        }
    }

    void Localize() {
        NameIconButton(zoomOut, Text(L"Zoom out"));
        NameIconButton(zoomIn, Text(L"Zoom in"));
        if (ocr) NameIconButton(ocr, Text(L"Recognize text"));
        if (error) error.Message(Text(L"Copy failed. Try again."));
        UpdateZoomLabel();
    }

    void UpdateZoomLabel() const {
        const auto label = zoom ? winrt::to_hstring(static_cast<int>(std::lround(*zoom * 100))) + L"%"
            : Text(L"Fit");
        zoomLabel.Text(label);
        NameIconButton(zoomReset, zoom ? Text(L"Fit to window")
            : Text(L"Actual size (100%)"));
    }

    void SetZoom(std::optional<double> next) {
        if (FitZoom() <= 0 || naturalWidth <= 0 || naturalHeight <= 0) return;
        const auto center = [](double offset, double extent, double viewport) {
            return extent > viewport ? (offset + viewport / 2) / extent : 0.5;
        };
        const auto x = center(scroll.HorizontalOffset(), frame.ActualWidth(), scroll.ViewportWidth());
        const auto y = center(scroll.VerticalOffset(), frame.ActualHeight(), scroll.ViewportHeight());
        zoom = next;
        SizeImage(); UpdateZoomLabel();
        // 仅在用户放大时提高解码分辨率，初次显示仍保留窗口尺寸的解码预算。
        if (const auto bitmap = image.Source().try_as<Imaging::BitmapImage>(); bitmap && bitmap.DecodePixelWidth() > 0) {
            const auto decodeScale = std::min({1.0, zoom.value_or(FitZoom()), 4096.0 / std::max(naturalWidth, naturalHeight)});
            const auto desired = ComputeBoundedDecodePixelWidth(static_cast<LONG>(naturalWidth),
                static_cast<LONG>(naturalHeight), static_cast<LONG>(std::ceil(naturalWidth * decodeScale)));
            if (desired > bitmap.DecodePixelWidth()) bitmap.DecodePixelWidth(desired);
        }
        scroll.UpdateLayout();
        const auto offset = [](double center, double extent, double viewport, double limit) {
            return winrt::box_value(std::clamp(center * extent - viewport / 2, 0.0, limit))
                .as<winrt::Windows::Foundation::IReference<double>>();
        };
        scroll.ChangeView(offset(x, frame.ActualWidth(), scroll.ViewportWidth(), scroll.ScrollableWidth()),
            offset(y, frame.ActualHeight(), scroll.ViewportHeight(), scroll.ScrollableHeight()), nullptr, true);
    }

    void StepZoom(double factor) {
        SetZoom(std::clamp(zoom.value_or(FitZoom()) * factor, std::min(0.1, FitZoom()), 4.0));
    }

    void ToggleZoom() { SetZoom(zoom ? std::nullopt : std::optional<double>{1}); }

    void SetToolsOpacity(bool animate) const {
        if (animate && !contrast) {
            if (!tools.OpacityTransition()) {
                ScalarTransition fade;
                fade.Duration(std::chrono::milliseconds(150));
                tools.OpacityTransition(fade);
            }
        } else if (tools.OpacityTransition()) tools.OpacityTransition(nullptr);
        tools.Opacity(contrast || pointerInside || focusInside ? 1 : ImageToolsRestOpacity);
    }

    void SetTheme(bool dark, bool highContrast, bool animate) {
        contrast = highContrast;
        if (contrast) {
            tools.Background(SolidColorBrush{ReaderSystemColor(COLOR_WINDOW)});
            tools.BorderBrush(SolidColorBrush{ReaderSystemColor(COLOR_WINDOWTEXT)});
        } else {
            AcrylicBrush acrylic;
            acrylic.TintColor(dark ? Color{255, 44, 47, 53} : Color{255, 247, 248, 252});
            acrylic.TintOpacity(0.76);
            acrylic.FallbackColor(dark ? Color{255, 47, 50, 56} : Color{255, 248, 249, 252});
            tools.Background(acrylic);
            tools.BorderBrush(SolidColorBrush{dark ? Color{255, 84, 89, 99} : Color{255, 214, 219, 229}});
        }
        SetToolsOpacity(animate);
    }
};

winrt::hstring NormalizedLines(winrt::hstring const &input) {
    // TextBox uses CR in some editing operations; textarea.value uses LF.
    if (std::wstring_view{input}.find(L'\r') == std::wstring_view::npos) return input;
    std::wstring result;
    result.reserve(input.size());
    for (std::uint32_t i = 0; i < input.size(); ++i) {
        if (input[i] == L'\r') {
            result += L'\n';
            if (i + 1 < input.size() && input[i + 1] == L'\n') ++i;
        } else result += input[i];
    }
    return winrt::hstring{result};
}

}

struct Reader::Impl : std::enable_shared_from_this<Reader::Impl> {
    explicit Impl(Request callback, HWND reference, bool editor)
        : request(std::move(callback)), owner(reference), editorWindow(editor) {}
    Request request;
    HWND owner;
    bool const editorWindow;
    HWND window = nullptr, handoffWindow = nullptr;
    Hosting::DesktopWindowXamlSource source{nullptr};
    winrt::com_ptr<ActiveAcrylicBackdrop> acrylicBackdrop;
    Grid root{nullptr}, body{nullptr};
    ContentControl contentFocus{nullptr};
    FrameworkElement pending{nullptr}, displayed{nullptr}, outgoing{nullptr};
    winrt::Microsoft::UI::Composition::ScalarKeyFrameAnimation contentEnter{nullptr}, contentExit{nullptr};
    winrt::Microsoft::UI::Composition::Vector3KeyFrameAnimation contentEnterOffset{nullptr}, contentExitOffset{nullptr};
    std::shared_ptr<ReaderImagePane> pendingImage, displayedImage;
    Controls::Primitives::ToggleButton pin{nullptr};
    Button windowClose{nullptr};
    Grid captionBar{nullptr};
    TextBlock formTitle{nullptr};
    IconElement captionIcon{nullptr};
    std::optional<std::uint32_t> captionPointer;
    winrt::Windows::Foundation::Point captionGrab{};
    bool systemCorners = false, captionMoved = false;
    struct Form {
        TextBox field;
        Button primary, cancel, retry{nullptr};
        InfoBar status, copyError;
        Image image{nullptr};
        ProgressRing imageProgress{nullptr}, work{nullptr};
        TextBlock imageTitle{nullptr}, resultTitle{nullptr}, imageMessage{nullptr}, workLabel{nullptr};
        Border engineBadge{nullptr};
        TextBlock engineLabel{nullptr};
        Border upgradeBanner{nullptr};
        StackPanel upgradeStack{nullptr}, upgradeControls{nullptr};
        Grid upgradeRow{nullptr};
        TextBlock upgradeText{nullptr};
        Button upgradeAction{nullptr}, upgradeDismiss{nullptr};
        ProgressBar downloadProgress{nullptr};
        StackPanel workStatus{nullptr};
        ContentDialog discard{nullptr};
        ReaderCopyButton copyContent;
        winrt::hstring original, statusKey;
        winrt::hstring engine = L"system", modelStage = L"missing", modelError, recordStatus;
        double downloadedBytes = 0, totalBytes = 0;
        std::uint64_t action = 0, copyAll = 0;
        bool edited = false, initializing = false, composing = false, imageMissing = false, hasRecord = false;
        bool localSupported = true, hintDismissed = false, sawDownloading = false, draftKeptNotice = false, switching = false;
    };
    // 记录静态预览正文中的本地化文本节点，切换语言时由 ApplyAppearance 同步刷新。
    struct PreviewLabels {
        TextBlock fileFallbackName{nullptr};
        TextBlock batchNote{nullptr};
        unsigned batchCount = 0;
        TextBlock missingWarning{nullptr};
        TextBlock emptyText{nullptr};
        TextBlock truncatedNote{nullptr};

        void Reset() {
            fileFallbackName = nullptr;
            batchNote = nullptr;
            batchCount = 0;
            missingWarning = nullptr;
            emptyText = nullptr;
            truncatedNote = nullptr;
        }

        void Refresh() const {
            if (fileFallbackName) fileFallbackName.Text(Text(L"File"));
            if (batchNote) {
                batchNote.Text(winrt::hstring{FormatLabel(
                    L"{count} files. Batch preview is not supported yet",
                    L"{count}",
                    std::to_wstring(batchCount))});
            }
            if (missingWarning) missingWarning.Text(Text(L"Source file is missing or moved"));
            if (emptyText) emptyText.Text(Text(L"No text to preview"));
            if (truncatedNote) truncatedNote.Text(Text(L"Partial preview; copy and paste keep the full text."));
        }
    };
    PreviewLabels previewLabels;
    std::optional<Form> form;
    DispatcherTimer loadTimeout{nullptr}, copyFeedbackTimer{nullptr};
    Button::Click_revoker windowCloseClick{};
    UIElement::PointerPressed_revoker captionPressed{};
    UIElement::PointerMoved_revoker captionMovedRevoker{};
    UIElement::PointerReleased_revoker captionReleased{};
    UIElement::PointerCanceled_revoker captionCanceled{};
    UIElement::PointerCaptureLost_revoker captionCaptureLost{};
    Controls::Primitives::ButtonBase::Click_revoker pinClick{};
    UIElement::PointerEntered_revoker rootPointerEntered{};
    UIElement::PointerExited_revoker rootPointerExited{};
    UIElement::PreviewKeyDown_revoker rootPreviewKeyDown{};
    FrameworkElement::ActualThemeChanged_revoker rootActualThemeChanged{};
    DispatcherTimer::Tick_revoker loadTimeoutTick{};
    DispatcherTimer::Tick_revoker copyFeedbackTick{};
    std::uint64_t previewCopyRequest = 0;
    bool copyConfirmed = false;
    std::jthread movement;
    std::atomic<bool> framePosted{false};
    std::uint64_t latest = 0, committed = 0;
    bool takesFocus = false, retired = false, hover = false, placing = false, activating = false;
    ElementTheme theme = ElementTheme::Default;
    RECT target{}, from{}, pendingTarget{};
    std::array<double, 4> easing{}, pendingEasing{};
    double durationMs = 0, pendingDurationMs = 0;
    std::chrono::steady_clock::time_point started;
#ifdef _DEBUG
    std::vector<std::chrono::steady_clock::time_point> movementFrames;
    std::optional<bool> testAnimations;
#endif

    void CleanupBuiltWindow() noexcept {
        // 强异常安全清理：撤销事件与定时器、解绑并关闭 XAML Source、清空半初始化控件，再销毁并置空 HWND。
        try { windowCloseClick.revoke(); } catch (...) {}
        try { captionPressed.revoke(); } catch (...) {}
        try { captionMovedRevoker.revoke(); } catch (...) {}
        try { captionReleased.revoke(); } catch (...) {}
        try { captionCanceled.revoke(); } catch (...) {}
        try { captionCaptureLost.revoke(); } catch (...) {}
        try { pinClick.revoke(); } catch (...) {}
        try { rootPointerEntered.revoke(); } catch (...) {}
        try { rootPointerExited.revoke(); } catch (...) {}
        try { rootPreviewKeyDown.revoke(); } catch (...) {}
        try { rootActualThemeChanged.revoke(); } catch (...) {}
        try { loadTimeoutTick.revoke(); } catch (...) {}
        try { copyFeedbackTick.revoke(); } catch (...) {}
        if (loadTimeout) {
            try { loadTimeout.Stop(); } catch (...) {}
            loadTimeout = nullptr;
        }
        if (copyFeedbackTimer) {
            try { copyFeedbackTimer.Stop(); } catch (...) {}
            copyFeedbackTimer = nullptr;
        }
        if (!editorWindow) publishedWindow.store(nullptr, std::memory_order_release);
        if (source) {
            try { source.SystemBackdrop(nullptr); } catch (...) {}
            try { source.Content(nullptr); } catch (...) {}
            try { source.Close(); } catch (...) {}
            source = nullptr;
        }
        acrylicBackdrop = nullptr;
        previewLabels.Reset();
        root = nullptr;
        body = nullptr;
        contentFocus = nullptr;
        pin = nullptr;
        windowClose = nullptr;
        captionBar = nullptr;
        formTitle = nullptr;
        captionIcon = nullptr;
        captionPointer.reset();
        captionMoved = false;
        systemCorners = false;
        if (window) {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            DestroyWindow(std::exchange(window, nullptr));
        }
    }

    ~Impl() {
        if (form && form->discard) {
            try { form->discard.Hide(); }
            catch (winrt::hresult_error const &error) { OutputDebugStringW(error.message().c_str()); }
            catch (...) {}
        }
        try { FinishContentTransition(); } catch (...) {}
        try { StopMovement(); } catch (...) {}
        CleanupBuiltWindow();
    }

    std::uint64_t Send(wchar_t const *op, winrt::hstring const &text = {}) {
        return request ? request(op, latest, text) : 0;
    }

    bool HasOcrDraft() const {
        return !editorWindow && form && (form->composing || NormalizedLines(form->field.Text()) != form->original);
    }

    HWND ZOrder() const {
        return form && !(pin.IsChecked() && pin.IsChecked().Value())
            ? HWND_NOTOPMOST : HWND_TOPMOST;
    }

    bool AnimationsEnabled() const {
#ifdef _DEBUG
        if (testAnimations) return *testAnimations;
#endif
        return NativeAnimationsEnabled();
    }

    void RequestClose() {
        if (form) CloseForm();
        else if (!editorWindow) Send(L"nativeReaderClose");
    }

    bool HandleKey(unsigned key, bool repeated, bool control, bool shift, bool alt, bool composing,
        winrt::Windows::Foundation::IInspectable const &origin = nullptr) {
        if (composing || alt || (form && form->composing)) return false;
        if (key == VK_F6 && !control && !shift && displayedImage &&
            displayedImage->tools.Visibility() == Visibility::Visible && (!form || !form->discard)) {
            if (!repeated) displayedImage->zoomOut.Focus(FocusState::Keyboard);
            return true;
        }
        if (form) {
            if (form->discard) return false;
            if (key == VK_F2 && editorWindow) return true;
            if (key != VK_ESCAPE || control || shift) return false;
            if (!repeated) RequestClose();
            return true;
        }
        // Toolbar controls own their activation and focus-navigation keys.
        // Escape remains a reader-wide close shortcut.
        if (key != VK_ESCAPE) {
            for (auto element = origin.try_as<DependencyObject>(); element && element != root;
                 element = VisualTreeHelper::GetParent(element)) {
                if (element.try_as<Primitives::ButtonBase>()) return false;
            }
        }
        if (!control && !shift && (key == VK_SPACE || key == VK_ESCAPE)) {
            if (!repeated) RequestClose();
            return true;
        }
        if (key != VK_TAB && (control || shift || (key != VK_LEFT && key != VK_RIGHT))) return false;
        const bool previous = key == VK_LEFT || (key == VK_TAB && shift);
        Send(control ? (previous ? L"readerPreviousCategory" : L"readerNextCategory")
            : (previous ? L"readerPrevious" : L"readerNext"));
        return true;
    }

    void Resize() {
        if (!source || !window) return;
        RECT rect{}; winrt::check_bool(GetClientRect(window, &rect));
        source.SiteBridge().MoveAndResize({0, 0, rect.right, rect.bottom});
    }

    static LRESULT CALLBACK WindowProc(HWND handle, UINT message, WPARAM wparam, LPARAM lparam) {
        auto self = reinterpret_cast<Impl *>(GetWindowLongPtrW(handle, GWLP_USERDATA));
        if (message == WM_NCCREATE) {
            self = static_cast<Impl *>(reinterpret_cast<CREATESTRUCTW *>(lparam)->lpCreateParams);
            SetWindowLongPtrW(handle, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
        }
        if (!self) return DefWindowProcW(handle, message, wparam, lparam);
        try {
            switch (message) {
            case ReaderFrameMessage:
                self->framePosted = false;
                if (self->Moving()) self->Step();
                return 0;
            case WM_NCCALCSIZE:
                if (self->systemCorners) {
                    auto &client = wparam ? reinterpret_cast<NCCALCSIZE_PARAMS *>(lparam)->rgrc[0]
                        : *reinterpret_cast<RECT *>(lparam);
                    // Leave a real non-client perimeter for the Windows 11
                    // compositor. XAML must not paint into the window outline.
                    InflateRect(&client, -1, -1);
                }
                return 0;
            case WM_NCHITTEST: return HTCLIENT;
            case WM_ERASEBKGND: return 1;
            case WM_SHOWWINDOW: KeepCapturePrivacyWhenShown(handle, wparam != 0); break;
            case WM_SIZE: self->Resize(); return 0;
            case WM_CLOSE:
                self->RequestClose();
                return 0;
            case WM_ACTIVATE:
                if (self->acrylicBackdrop) self->acrylicBackdrop->OnWindowActivation(wparam);
                if (LOWORD(wparam) == WA_INACTIVE) self->EndCaptionDrag();
                if (self->editorWindow && self->committed && !self->retired)
                    self->Send(LOWORD(wparam) == WA_INACTIVE ? L"nativeEditorFocusOut" : L"nativeEditorFocusIn");
                else if (LOWORD(wparam) == WA_INACTIVE && self->committed && !self->retired &&
                         !self->activating && !self->HasOcrDraft())
                    self->Send(L"nativeReaderBlur");
                break;
            case WM_DPICHANGED: {
                // A geometry animation already has a physical destination from
                // Rust. Do not replace it with a mid-frame suggested rectangle.
                if (self->placing) { self->Resize(); return 0; }
                self->StopMovement();
                self->target = FitToMonitorWorkArea(*reinterpret_cast<RECT *>(lparam));
                self->from = self->target;
                self->Place(self->target);
                self->Resize(); return 0;
            }
            case WM_DISPLAYCHANGE:
            case WM_SETTINGCHANGE:
                if (message == WM_SETTINGCHANGE && wparam != SPI_SETWORKAREA) {
                    self->ApplyAppearance(); break;
                }
                if (self->window && IsWindowVisible(self->window)) {
                    self->StopMovement();
                    RECT current{}; winrt::check_bool(GetWindowRect(self->window, &current));
                    self->target = FitToMonitorWorkArea(current); self->from = self->target;
                    self->Place(self->target); self->Resize();
                }
                return 0;
            case WM_THEMECHANGED: self->ApplyAppearance(); break;
            }
        } catch (...) { return DefWindowProcW(handle, message, wparam, lparam); }
        return DefWindowProcW(handle, message, wparam, lparam);
    }

    void Build(bool ocr) {
        if (window) return;
        WNDCLASSEXW type{sizeof(WNDCLASSEXW)};
        type.lpfnWndProc = WindowProc; type.hInstance = GetModuleHandleW(nullptr);
        type.hCursor = LoadCursorW(nullptr, IDC_ARROW); type.lpszClassName = ReaderClass;
        if (!RegisterClassExW(&type) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) winrt::throw_last_error();
        window = CreateWindowExW(WS_EX_TOOLWINDOW | (ocr ? 0 : WS_EX_TOPMOST), ReaderClass, L"vPaste",
            WS_POPUP | WS_THICKFRAME | WS_SYSMENU, 0, 0, 760, 560,
            nullptr, nullptr, GetModuleHandleW(nullptr), this);
        winrt::check_bool(window != nullptr);
        (void)ApplyCapturePrivacyToHwnd(window, g_captureHidden);
        try {
            source = Hosting::DesktopWindowXamlSource();
            source.Initialize(winrt::Microsoft::UI::GetWindowIdFromWindow(window));
            root = Grid(); ApplyStyle(root, L"VPaste.ReaderCanvas");
            RowDefinition heading; heading.Height(GridLength{40, GridUnitType::Pixel});
            root.RowDefinitions().Append(heading); root.RowDefinitions().Append(RowDefinition{});
            pin = Controls::Primitives::ToggleButton();
            const auto pinGlyph = ReaderGlyph(L"\uE718");
            pin.Content(pinGlyph);
            pin.Width(CompactActionSize); pin.Height(CompactActionSize); pin.Padding(Thickness{0});
            pin.CornerRadius(UniformRadius(6));
            pin.HorizontalAlignment(HorizontalAlignment::Right); pin.VerticalAlignment(VerticalAlignment::Center);
            const auto transparent = SolidColorBrush{winrt::Windows::UI::Colors::Transparent()};
            pin.BorderBrush(transparent);
            Automation::AutomationProperties::SetAutomationId(pin, L"reader-pin");
            BindReaderPinMotion(pin, pinGlyph);
            formTitle = ReaderText(L"", 16);
            windowClose = AuxiliaryClose(Text(L"Close"));
            windowClose.Content(ReaderGlyph(L"\uE8BB"));
            BindIconMotion(windowClose);
            StackPanel commands; commands.Orientation(Orientation::Horizontal);
            commands.Spacing(4); commands.VerticalAlignment(VerticalAlignment::Center);
            commands.Children().Append(pin); commands.Children().Append(windowClose);
            const auto editIcon = std::wstring{CardArtwork::Edit.base} + CardArtwork::Edit.accent;
            captionIcon = editorWindow ? HeaderIcon(editIcon.c_str()).as<IconElement>() : MakeImageTextIcon().as<IconElement>();
            captionBar = AuxiliaryCaption(formTitle, commands, captionIcon);
            captionBar.Background(transparent);
            captionBar.Margin(Thickness{AuxiliaryInset, 0, editorWindow ? AuxiliaryInset : AuxiliaryGap, 0});
            // The icon alone contributes spacing, so hiding it does not move the preview title.
            captionBar.ColumnSpacing(0);
            captionIcon.Margin(Thickness{0, 0, AuxiliaryGap, 0});
            root.Children().Append(captionBar);
            body = Grid();
            contentFocus = ContentControl(); contentFocus.Content(body); contentFocus.IsTabStop(true);
            contentFocus.HorizontalContentAlignment(HorizontalAlignment::Stretch);
            contentFocus.VerticalContentAlignment(VerticalAlignment::Stretch);
            Grid::SetRow(contentFocus, 1); root.Children().Append(contentFocus);
            const auto weak = weak_from_this();
            windowCloseClick = windowClose.Click(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (auto self = weak.lock()) self->RequestClose();
            });
            captionPressed = captionBar.PointerPressed(winrt::auto_revoke, [weak](auto const &, Input::PointerRoutedEventArgs const &args) {
                auto self = weak.lock();
                if (!self || !self->form || self->form->discard || self->captionPointer ||
                    args.Pointer().PointerDeviceType() != winrt::Microsoft::UI::Input::PointerDeviceType::Mouse) return;
                for (auto hit = args.OriginalSource().try_as<DependencyObject>(); hit && hit != self->captionBar;
                    hit = VisualTreeHelper::GetParent(hit)) {
                    if (hit.try_as<Primitives::ButtonBase>()) return;
                }
                auto press = args.GetCurrentPoint(self->root);
                if (!press.Properties().IsLeftButtonPressed() || !self->captionBar.CapturePointer(args.Pointer())) return;
                self->captionPointer = args.Pointer().PointerId();
                self->captionGrab = press.Position();
                self->captionMoved = false;
                args.Handled(true);
            });
            captionMovedRevoker = captionBar.PointerMoved(winrt::auto_revoke, [weak](auto const &, Input::PointerRoutedEventArgs const &args) {
                if (auto self = weak.lock(); self && self->captionPointer == args.Pointer().PointerId()) {
                    if (!args.GetCurrentPoint(self->root).Properties().IsLeftButtonPressed()) {
                        self->EndCaptionDrag();
                        return;
                    }
                    POINT cursor{};
                    if (GetCursorPos(&cursor)) self->MoveCaption(cursor);
                    args.Handled(true);
                }
            });
            const auto releaseCaption = [weak](auto const &, Input::PointerRoutedEventArgs const &args) {
                if (auto self = weak.lock(); self && self->captionPointer == args.Pointer().PointerId())
                    self->EndCaptionDrag();
            };
            captionReleased = captionBar.PointerReleased(winrt::auto_revoke, releaseCaption);
            captionCanceled = captionBar.PointerCanceled(winrt::auto_revoke, releaseCaption);
            captionCaptureLost = captionBar.PointerCaptureLost(winrt::auto_revoke, releaseCaption);
            pinClick = pin.Click(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (auto self = weak.lock(); self && self->committed == self->latest) {
                    if (!self->editorWindow)
                        self->Send(self->pin.IsChecked() && self->pin.IsChecked().Value() ? L"nativeReaderPin" : L"nativeReaderUnpin");
                    if (self->form)
                        SetWindowPos(self->window, self->ZOrder(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    self->ApplyAppearance();
                }
            });
            rootPointerEntered = root.PointerEntered(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (auto self = weak.lock(); self && !self->editorWindow) self->Send(L"nativeReaderEnter");
            });
            rootPointerExited = root.PointerExited(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (auto self = weak.lock(); self && !self->editorWindow) self->Send(L"nativeReaderLeave");
            });
            rootPreviewKeyDown = root.PreviewKeyDown(winrt::auto_revoke, [weak](auto const &, auto const &args) {
                if (auto self = weak.lock()) args.Handled(self->HandleKey(static_cast<unsigned>(args.Key()),
                    args.KeyStatus().WasKeyDown, (GetKeyState(VK_CONTROL) & 0x8000) != 0,
                    (GetKeyState(VK_SHIFT) & 0x8000) != 0,
                    ((GetKeyState(VK_MENU) | GetKeyState(VK_LWIN) | GetKeyState(VK_RWIN)) & 0x8000) != 0,
                    static_cast<unsigned>(args.OriginalKey()) == VK_PROCESSKEY, args.OriginalSource()));
            });
            rootActualThemeChanged = root.ActualThemeChanged(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (auto self = weak.lock()) self->ApplyAppearance();
            });
            loadTimeout = DispatcherTimer(); loadTimeout.Interval(std::chrono::seconds(5));
            loadTimeoutTick = loadTimeout.Tick(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (auto self = weak.lock()) { self->loadTimeout.Stop(); self->ImageError(self->latest); }
            });
            copyFeedbackTimer = DispatcherTimer(); copyFeedbackTimer.Interval(CopyFeedbackDuration);
            copyFeedbackTick = copyFeedbackTimer.Tick(winrt::auto_revoke, [weak](auto const &, auto const &) {
                if (const auto self = weak.lock()) self->ResetCopyFeedback();
            });
            source.Content(root);
            const auto corners = DWMWCP_ROUND;
            systemCorners = SUCCEEDED(DwmSetWindowAttribute(window, DWMWA_WINDOW_CORNER_PREFERENCE, &corners, sizeof(corners)));
            if (systemCorners) SetWindowPos(window, nullptr, 0, 0, 0, 0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            const MARGINS frame{1, 1, 1, 1}; (void)DwmExtendFrameIntoClientArea(window, &frame);
            source.SiteBridge().Show(); ApplyAppearance(); Resize();
            const BOOL disableTransitions = TRUE;
            (void)DwmSetWindowAttribute(window, DWMWA_TRANSITIONS_FORCEDISABLED, &disableTransitions, sizeof(disableTransitions));
            if (!editorWindow) publishedWindow.store(window, std::memory_order_release);
        } catch (...) {
            // 初始化中途抛异常时彻底销毁半初始化窗口与控件，杜绝二次打开预览必现空指针崩溃。
            CleanupBuiltWindow();
            throw;
        }
    }

    void ApplyAppearance() {
        if (!root) return;
        root.RequestedTheme(theme);
        const BOOL dark = ResolveDarkTheme(theme, root.ActualTheme());
        const bool contrast = HighContrastEnabled();
        if (!AnimationsEnabled()) FinishContentTransition();
        (void)DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark, sizeof(dark));
        // A lifted XAML Island is not guaranteed to expose its parent's
        // backdrop. Use the supported island backdrop slot here and the
        // equivalent DWM material in the browser host, one per surface.
        DWORD systemBackdrop{};
        const bool material = !contrast &&
            SUCCEEDED(DwmGetWindowAttribute(window, ReaderBackdropAttribute, &systemBackdrop, sizeof(systemBackdrop)));
        if (ConfigureIslandAcrylic(source, window, material, acrylicBackdrop))
            root.Background(SolidColorBrush{winrt::Windows::UI::Colors::Transparent()});
        else root.ClearValue(Controls::Panel::BackgroundProperty());
        const auto title = editorWindow ? Text(L"Edit text")
            : form ? Text(L"View image text") : Text(L"Preview");
        SetWindowTextW(window, (L"vPaste — " + title).c_str());
        formTitle.Text(title);
        captionIcon.Visibility(form ? Visibility::Visible : Visibility::Collapsed);
        NameIconButton(windowClose, Text(L"Close"));
        Automation::AutomationProperties::SetName(contentFocus, form ? title : Text(L"Preview content"));
        Automation::AutomationProperties::SetHelpText(contentFocus, displayedImage
            ? Text(L"Press F6 for image tools") : winrt::hstring{});
        if (displayedImage) {
            displayedImage->Localize();
            displayedImage->SetTheme(dark != FALSE, contrast, AnimationsEnabled());
        }
        // The window owns the material. A form's fields and groups provide
        // their own boundaries; only a reader without fields needs a surface.
        const bool isForm = editorWindow || form.has_value();
        ApplyStyle(captionBar, isForm ? L"VPaste.AuxiliaryCaption" : L"VPaste.ReaderCaption");
        body.Margin(isForm ? Thickness{AuxiliaryInset, FormHeadingInset, AuxiliaryInset, AuxiliaryInset}
            : UniformThickness(AuxiliaryGap));
        if (isForm) body.Style(nullptr);
        else if (!body.Style()) ApplyStyle(body, L"VPaste.AuxiliaryReadingSurface");
        if (form) {
            const auto fieldLabel = editorWindow ? Text(L"Text content") : Text(L"Recognized text");
            form->resultTitle.Text(fieldLabel);
            Automation::AutomationProperties::SetName(form->field, fieldLabel);
            if (editorWindow) form->primary.Content(winrt::box_value(Text(L"Save")));
            if (form->retry) form->retry.Content(winrt::box_value(Text(L"Recognize again")));
            if (editorWindow) form->cancel.Content(winrt::box_value(Text(L"Cancel")));
            if (form->image) {
                form->imageTitle.Text(Text(L"Original image"));
                Automation::AutomationProperties::SetName(form->image, Text(L"Image"));
                form->imageMessage.Text(form->imageMissing ? Message(L"image_missing") : Text(L"Image"));
                form->copyError.Message(Text(L"Copy failed. Try again."));
                UpdateOcrEngineBadge(dark != FALSE, contrast);
                UpdateOcrUpgradeUi(dark != FALSE, contrast);
            }
            ApplyFormStatus();
        }
        previewLabels.Refresh();
        UpdateCopyLabel();
        const auto pinned = pin.IsChecked() && pin.IsChecked().Value();
        pin.Content().as<FontIcon>().Glyph(pinned ? L"\uE842" : L"\uE718");
        using namespace winrt::Windows::UI::ViewManagement;
        const UISettings colors;
        const auto ink = SolidColorBrush{colors.GetColorValue(dark ? UIColorType::AccentLight3 : UIColorType::AccentDark3)};
        auto tint = colors.GetColorValue(UIColorType::Accent);
        tint.A = dark ? 62 : 31;
        const auto fill = SolidColorBrush{tint};
        const auto transparent = SolidColorBrush{winrt::Windows::UI::Colors::Transparent()};
        for (const auto state : {L"Checked", L"CheckedPointerOver", L"CheckedPressed"}) {
            const auto fg = winrt::box_value(winrt::hstring{L"ToggleButtonForeground"} + state);
            const auto bg = winrt::box_value(winrt::hstring{L"ToggleButtonBackground"} + state);
            const auto border = winrt::box_value(winrt::hstring{L"ToggleButtonBorderBrush"} + state);
            if (contrast) {
                if (pin.Resources().HasKey(fg)) pin.Resources().Remove(fg);
                if (pin.Resources().HasKey(bg)) pin.Resources().Remove(bg);
                if (pin.Resources().HasKey(border)) pin.Resources().Remove(border);
            } else {
                pin.Resources().Insert(fg, ink);
                pin.Resources().Insert(bg, fill);
                // 非高对比度下将 Checked 各态边框刷置透明，消除 1px 默认下底边以与无框关闭按钮保持一致。
                pin.Resources().Insert(border, transparent);
            }
        }
        // 非高对比度下移除置顶按钮边框厚度；高对比度模式恢复系统默认边框以便清晰辨识。
        if (contrast) {
            pin.ClearValue(Control::BorderBrushProperty());
            pin.ClearValue(Control::BorderThicknessProperty());
        } else {
            pin.BorderBrush(transparent);
            pin.BorderThickness(UniformThickness(0));
        }
        if (pinned && !contrast) {
            pin.Foreground(ink); pin.Background(fill);
        } else {
            pin.ClearValue(Control::ForegroundProperty());
            pin.Background(transparent);
        }
        const auto label = editorWindow ? (pinned ? Text(L"Unpin editor") : Text(L"Pin editor"))
            : pinned ? Text(L"Unpin preview") : Text(L"Pin preview");
        Automation::AutomationProperties::SetName(pin, label);
        ToolTipService::SetToolTip(pin, winrt::box_value(label));
    }

    void MoveCaption(POINT cursor) {
        // The pointer is already captured. Move the actual window in screen
        // pixels without starting a second, modal Win32 mouse tracking loop.
        POINT origin{};
        if (!ClientToScreen(window, &origin)) return;
        const auto dpi = GetDpiForWindow(window);
        const auto dx = cursor.x - origin.x - static_cast<LONG>(std::lround(captionGrab.X * dpi / 96));
        const auto dy = cursor.y - origin.y - static_cast<LONG>(std::lround(captionGrab.Y * dpi / 96));
        if (!dx && !dy) return;
        if (!captionMoved) {
            if (std::abs(dx) < GetSystemMetricsForDpi(SM_CXDRAG, dpi) &&
                std::abs(dy) < GetSystemMetricsForDpi(SM_CYDRAG, dpi)) return;
            StopMovement();
            captionMoved = true;
        }
        RECT current{};
        if (!GetWindowRect(window, &current)) return;
        if (SetWindowPos(window, nullptr, current.left + dx, current.top + dy, 0, 0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) && GetWindowRect(window, &current)) {
            from = target = current;
        }
    }

    void EndCaptionDrag() {
        if (!captionPointer) return;
        captionPointer.reset(); captionMoved = false;
        captionBar.ReleasePointerCaptures();
    }

    void Place(RECT const &rect) {
        const auto previous = std::exchange(placing, true);
        const auto moved = SetWindowPos(window, ZOrder(), rect.left, rect.top,
            rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE);
        placing = previous;
        winrt::check_bool(moved);
    }

    void Step() {
#ifdef _DEBUG
        movementFrames.push_back(std::chrono::steady_clock::now());
#endif
        const auto elapsed = std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - started).count();
        const auto progress = std::clamp(elapsed / std::max(1.0, durationMs), 0.0, 1.0);
        if (progress >= 1 || !winrt::Windows::UI::ViewManagement::UISettings().AnimationsEnabled()) {
            StopMovement(); Place(target); return;
        }
        const auto eased = BezierProgress(progress, easing);
        const auto interpolate = [eased](LONG a, LONG b) { return static_cast<LONG>(std::lround(a + (b - a) * eased)); };
        Place({interpolate(from.left, target.left), interpolate(from.top, target.top),
            interpolate(from.right, target.right), interpolate(from.bottom, target.bottom)});
    }

    bool Moving() const { return movement.joinable(); }
    void StopMovement() {
        if (movement.joinable()) { movement.request_stop(); movement.join(); }
        framePosted = false;
    }

    void MoveToTarget(bool animationsEnabled) {
        StopMovement();
#ifdef _DEBUG
        movementFrames.clear();
#endif
        winrt::check_bool(GetWindowRect(window, &from));
        if (IsWindowVisible(window) && animationsEnabled && !EqualRect(&from, &target) && durationMs > 0) {
            started = std::chrono::steady_clock::now();
            // Match the shipping preview's DWM pacing. DispatcherTimer ticks
            // run after XAML layout and coalesce to ~3 display frames on resize.
            // The worker only posts; this STA remains the sole HWND owner.
            movement = std::jthread([this](std::stop_token stop) {
                while (!stop.stop_requested()) {
                    const auto before = std::chrono::steady_clock::now();
                    const auto composed = SUCCEEDED(DwmFlush());
                    if (!composed || std::chrono::steady_clock::now() - before < std::chrono::milliseconds(1))
                        std::this_thread::sleep_for(std::chrono::milliseconds(8));
                    if (!stop.stop_requested() && !framePosted.exchange(true))
                        if (!PostMessageW(window, ReaderFrameMessage, 0, 0)) framePosted = false;
                }
            });
        } else Place(target);
    }

    void FinishContentTransition() {
        if (displayed) {
            if (contentEnter) displayed.StopAnimation(contentEnter);
            if (contentEnterOffset) displayed.StopAnimation(contentEnterOffset);
            displayed.Opacity(1); displayed.Translation({0, 0, 0});
        }
        if (outgoing) {
            if (contentExit) outgoing.StopAnimation(contentExit);
            if (contentExitOffset) outgoing.StopAnimation(contentExitOffset);
            std::uint32_t index = 0;
            if (body.Children().IndexOf(outgoing, index)) body.Children().RemoveAt(index);
        }
        outgoing = nullptr; contentEnter = nullptr; contentExit = nullptr;
        contentEnterOffset = nullptr; contentExitOffset = nullptr;
    }

    void StartContentTransition(std::uint64_t generation, bool enabled) {
        if (generation != committed || !outgoing) return;
        displayed.Opacity(1);
        if (!enabled || !AnimationsEnabled()) { FinishContentTransition(); return; }
        const auto compositor = CompositionTarget::GetCompositorForCurrentThread();
        const auto &timing = CachedMotionTiming();
        const auto &curve = timing.easingEnter;
        const auto contentEasing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
        auto batch = compositor.CreateScopedBatch(winrt::Microsoft::UI::Composition::CompositionBatchTypes::Animation);
        const auto duration = std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
            std::chrono::duration<double>{timing.durationFast});
        contentEnter = compositor.CreateScalarKeyFrameAnimation(); contentEnter.Target(L"Opacity");
        contentEnter.InsertKeyFrame(0, 0); contentEnter.InsertKeyFrame(1, 1, contentEasing); contentEnter.Duration(duration);
        contentExit = compositor.CreateScalarKeyFrameAnimation(); contentExit.Target(L"Opacity");
        contentExit.InsertKeyFrame(0, 1); contentExit.InsertKeyFrame(1, 0, contentEasing); contentExit.Duration(duration);
        const auto offset = [&](float start, float end) {
            const auto animation = compositor.CreateVector3KeyFrameAnimation();
            animation.Target(L"Translation");
            animation.InsertKeyFrame(0, {0, start, 0});
            animation.InsertKeyFrame(1, {0, end, 0}, contentEasing);
            animation.Duration(duration);
            return animation;
        };
        contentEnterOffset = offset(5, 0); contentExitOffset = offset(0, -5);
        displayed.StartAnimation(contentEnter); outgoing.StartAnimation(contentExit);
        displayed.StartAnimation(contentEnterOffset); outgoing.StartAnimation(contentExitOffset);
        batch.Completed([weak = weak_from_this(), generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->committed == generation) self->FinishContentTransition();
        });
        batch.End();
    }

    void Commit(std::uint64_t generation) {
        if (generation != latest || committed == generation || !pending) return;
        // An image can finish decoding after the user activates another app.
        // Recheck on the owning STA without synchronously calling Tauri.
        if (hover && owner) {
            const auto foreground = GetForegroundWindow();
            if (!IsWindowVisible(owner) || (foreground != owner && foreground != window &&
                !IsChild(owner, foreground) && !IsChild(window, foreground))) {
                Send(L"nativeReaderCancelled"); Hide(generation); return;
            }
        }
        loadTimeout.Stop(); StopMovement();
        // Geometry belongs to accepted content. A pending image must not
        // retarget the previous resize before its pixels are ready.
        target = pendingTarget; durationMs = pendingDurationMs; easing = pendingEasing;
        const bool visible = IsWindowVisible(window) != FALSE;
        FinishContentTransition(); outgoing = displayed;
        displayed = pending; pending = nullptr; displayed.IsHitTestVisible(true);
        displayedImage = std::exchange(pendingImage, nullptr);
        std::uint32_t index = 0;
        if (!body.Children().IndexOf(displayed, index)) body.Children().Append(displayed);
        committed = generation; pin.IsEnabled(true);
        ApplyAppearance();
        if (outgoing) {
            outgoing.IsHitTestVisible(false);
            Automation::AutomationProperties::SetAccessibilityView(outgoing, Automation::Peers::AccessibilityView::Raw);
            const bool animate = visible && durationMs > 0 && AnimationsEnabled();
            displayed.Opacity(animate ? 0 : 1);
            if (!animate || displayed.IsLoaded()) StartContentTransition(generation, animate);
            else displayed.Loaded([weak = weak_from_this(), generation](auto const &sender, auto const &) {
                if (const auto self = weak.lock(); self && self->committed == generation && self->displayed == sender)
                    self->StartContentTransition(generation, true);
            });
        } else displayed.Opacity(1);
        {
            // 提交显示、降层与前台激活期间屏蔽重入瞬态失焦，避免刚打开的 OCR 窗口被误判关闭。
            activating = true;
            struct ClearActivating { bool &flag; ~ClearActivating() { flag = false; } } clearActivating{activating};
            if (!visible) {
                RECT inherited{}; DWORD process = 0;
                if (handoffWindow) GetWindowThreadProcessId(handoffWindow, &process);
                const bool handoff = process == GetCurrentProcessId() && IsWindowVisible(handoffWindow) &&
                    GetWindowRect(handoffWindow, &inherited);
                Place(handoff ? inherited : target);
                ShowWindow(window, SW_SHOWNOACTIVATE);
                if (form) FadeFeedback(contentFocus, NativeAnimationsEnabled() && !HighContrastEnabled());
            }
            MoveToTarget(NativeAnimationsEnabled());
            if (takesFocus) {
                (void)ActivateWindowFromBackground(window);
                FocusContent();
            }
        }
        if (takesFocus && form && !editorWindow && owner && root && root.DispatcherQueue()) {
            // 右键菜单 MenuFlyout.Hide() 会在后续 UI 帧异步归还焦点给宿主主面板；
            // 若下一帧前台被拉回宿主主面板，立即将焦点归还给当前 OCR 窗口。
            root.DispatcherQueue().TryEnqueue([weak = weak_from_this(), generation] {
                const auto self = weak.lock();
                if (!self || self->latest != generation || self->committed != generation ||
                    self->retired || !self->form || !self->window || !IsWindowVisible(self->window)) return;
                const auto foreground = GetForegroundWindow();
                if (foreground == self->owner || IsChild(self->owner, foreground)) {
                    self->activating = true;
                    struct ClearActivating { bool &flag; ~ClearActivating() { flag = false; } } clearActivating{self->activating};
                    (void)ActivateWindowFromBackground(self->window);
                    self->FocusContent();
                }
            });
        }
        if (!editorWindow) Send(L"nativeReaderReady");
    }

    void ImageError(std::uint64_t generation) {
        if (generation != latest || committed == generation) return;
        if (pending) { std::uint32_t index = 0; if (body.Children().IndexOf(pending, index)) body.Children().RemoveAt(index); }
        pendingImage.reset();
        pending = ReaderText(Text(L"This content cannot be previewed"));
        Commit(generation);
    }

    void Begin(std::uint64_t generation) {
        if (generation <= latest) return;
        EndCaptionDrag();
        latest = generation;
        retired = false;
        previewCopyRequest = 0;
        ResetCopyFeedback();
        // A slow next image must not freeze the previous accepted resize.
        FinishContentTransition();
        if (loadTimeout) loadTimeout.Stop();
        if (pending && body) { std::uint32_t index = 0; if (body.Children().IndexOf(pending, index)) body.Children().RemoveAt(index); }
        pending = nullptr;
        pendingImage.reset();
        if (pin) pin.IsEnabled(false);
    }

    void Hide(std::uint64_t generation) {
        if (generation < latest) return;
        latest = generation; committed = 0; retired = true;
        EndCaptionDrag();
        StopMovement();
        if (loadTimeout) loadTimeout.Stop();
        previewCopyRequest = 0;
        ResetCopyFeedback();
        FinishContentTransition();
        if (contentFocus) ResetFeedbackOpacity(contentFocus);
        pending = nullptr; displayed = nullptr;
        pendingImage.reset(); displayedImage.reset();
        if (form && form->discard) std::exchange(form->discard, nullptr).Hide();
        previewLabels.Reset();
        form.reset();
        if (body) body.Children().Clear();
        if (pin) { pin.IsChecked(false); pin.IsEnabled(false); }
        if (window) ShowWindow(window, SW_HIDE);
    }

    void FocusContent() const {
        if (form && GetForegroundWindow() == window) {
            const auto island = winrt::Microsoft::UI::GetWindowFromWindowId(source.SiteBridge().WindowId());
            const auto current = GetFocus();
            if (island && current != island && !IsChild(island, current)) SetFocus(island);
        }
        if (form && form->field.IsEnabled() && form->field.Visibility() == Visibility::Visible)
            form->field.Focus(FocusState::Programmatic);
        else contentFocus.Focus(FocusState::Programmatic);
    }

    winrt::hstring Message(winrt::hstring const &key) const {
        if (editorWindow) {
            if (key == L"editor.missing") return Text(L"The original record was deleted or cleaned up. Your changes have not been saved.");
            if (key == L"editor.changed") return Text(L"The original record changed while editing. Keep your draft and reopen the record.");
            if (key == L"editor.duplicate") return Text(L"Identical content already exists. Adjust your draft before saving.");
            if (key == L"editor.blank") return Text(L"Content cannot be empty.");
            if (key == L"editor.tooLarge") return Text(L"The content exceeds the supported size.");
            if (key == L"editor.unsupported") return Text(L"This item does not support text editing.");
            if (key == L"editor.richUnavailable") return Text(L"Rich text could not be fully loaded for editing. The original record is unchanged.");
            return Text(L"Operation failed: ") + key;
        }
        if (key == L"recognizing") return Text(L"Recognizing text…");
        if (key == L"empty") return Text(L"No text found");
        if (key == L"image_missing") return Text(L"This image was deleted or is unavailable");
        if (key == L"language_unavailable") return Text(L"No OCR language is installed. Add text recognition in your system language settings.");
        if (key == L"unsupported") return Text(L"Image text recognition is unavailable on this system");
        if (key == L"resource_limit") return Text(L"This image exceeds the recognition size limit");
        if (key == L"model_unavailable") return Text(L"The local model is missing or damaged. Download it again.");
        if (key == L"timeout") return Text(L"Recognition timed out");
        return Text(L"Recognition failed");
    }

    static bool IsModelBusyStage(winrt::hstring const &stage) {
        return stage == L"downloading" || stage == L"verifying" || stage == L"extracting";
    }

    void UpdateOcrEngineBadge(bool dark, bool contrast) const {
        if (!form || editorWindow || !form->engineBadge || !form->engineLabel) return;
        const bool isPpocr = form->localSupported && form->engine == L"local_ppocr_v5";
        const auto label = isPpocr ? Text(L"PP-OCRv5") : Text(L"Windows built-in");
        form->engineLabel.Text(label);
        Automation::AutomationProperties::SetName(form->engineBadge, label);
        if (contrast) {
            form->engineBadge.ClearValue(Border::BackgroundProperty());
            form->engineBadge.ClearValue(Border::BorderBrushProperty());
            form->engineLabel.ClearValue(TextBlock::ForegroundProperty());
        } else {
            form->engineBadge.Background(SolidColorBrush{dark
                ? Color{36, 255, 255, 255}
                : Color{18, 26, 35, 46}});
            form->engineBadge.BorderBrush(SolidColorBrush{dark
                ? Color{46, 255, 255, 255}
                : Color{32, 26, 35, 46}});
            form->engineLabel.Foreground(SolidColorBrush{dark
                ? Color{200, 232, 236, 240}
                : Color{210, 92, 100, 110}});
        }
    }

    void UpdateOcrUpgradeUi(bool dark, bool contrast) const {
        if (!form || editorWindow || !form->upgradeBanner) return;
        const bool busy = form->statusKey == L"recognizing";
        const bool modelBusy = form->localSupported && IsModelBusyStage(form->modelStage);
        const bool modelError = form->localSupported && !modelBusy && form->modelStage == L"error";
        const bool repair = form->localSupported && !modelBusy && !modelError && !busy && !form->imageMissing &&
            form->statusKey == L"model_unavailable";
        const bool rescue = form->localSupported && !modelBusy && !modelError && !repair && !form->draftKeptNotice &&
            !busy && !form->imageMissing && form->hasRecord && form->engine == L"system" &&
            (form->recordStatus == L"empty" || form->statusKey == L"language_unavailable");
        const bool normalHint = form->localSupported && !modelBusy && !modelError && !repair && !rescue &&
            !form->draftKeptNotice && !busy && !form->imageMissing && form->hasRecord &&
            form->engine == L"system" && form->recordStatus == L"complete" && form->statusKey.empty() &&
            !form->hintDismissed;
        const bool draftKept = form->draftKeptNotice && !modelBusy && !modelError;

        if (!modelBusy && !modelError && !draftKept && !repair && !rescue && !normalHint) {
            form->upgradeBanner.Visibility(Visibility::Collapsed);
            return;
        }

        form->upgradeBanner.Visibility(Visibility::Visible);
        if (contrast) {
            form->upgradeBanner.ClearValue(Border::BackgroundProperty());
            form->upgradeBanner.ClearValue(Border::BorderBrushProperty());
            form->upgradeText.ClearValue(TextBlock::ForegroundProperty());
        } else if (modelError) {
            form->upgradeBanner.Background(SolidColorBrush{dark
                ? Color{48, 217, 48, 37}
                : Color{26, 217, 48, 37}});
            form->upgradeBanner.BorderBrush(SolidColorBrush{dark
                ? Color{150, 242, 116, 107}
                : Color{140, 217, 48, 37}});
            form->upgradeText.Foreground(SolidColorBrush{dark
                ? Color{255, 255, 179, 174}
                : Color{255, 179, 38, 30}});
        } else {
            form->upgradeBanner.Background(SolidColorBrush{dark
                ? Color{28, 255, 255, 255}
                : Color{14, 26, 35, 46}});
            form->upgradeBanner.BorderBrush(SolidColorBrush{dark
                ? Color{42, 255, 255, 255}
                : Color{28, 26, 35, 46}});
            form->upgradeText.ClearValue(TextBlock::ForegroundProperty());
        }

        if (modelBusy) {
            const int percent = form->totalBytes > 0
                ? std::clamp(static_cast<int>(std::lround((100.0 * form->downloadedBytes) / form->totalBytes)), 0, 100)
                : 0;
            if (form->modelStage == L"verifying") form->upgradeText.Text(Text(L"Verifying"));
            else if (form->modelStage == L"extracting") form->upgradeText.Text(Text(L"Extracting"));
            else form->upgradeText.Text(winrt::hstring{FormatLabel(
                L"Downloading PP-OCRv5 ({percent}%)", L"{percent}", std::to_wstring(percent))});
            form->downloadProgress.Visibility(Visibility::Visible);
            form->downloadProgress.IsIndeterminate(form->totalBytes <= 0 && form->modelStage == L"downloading");
            form->downloadProgress.Value(form->modelStage == L"downloading" ? static_cast<double>(percent) : 100.0);
            form->upgradeAction.Visibility(Visibility::Visible);
            form->upgradeAction.IsEnabled(true);
            form->upgradeAction.Content(winrt::box_value(Text(L"Cancel")));
            form->upgradeDismiss.Visibility(Visibility::Collapsed);
            return;
        }

        form->downloadProgress.Visibility(Visibility::Collapsed);
        form->downloadProgress.IsIndeterminate(false);

        if (modelError) {
            form->upgradeText.Text(form->modelError.empty() ? Text(L"Download failed. Try again.") : form->modelError);
            form->upgradeAction.Visibility(Visibility::Visible);
            form->upgradeAction.IsEnabled(!form->switching);
            form->upgradeAction.Content(winrt::box_value(Text(L"Retry")));
            form->upgradeDismiss.Visibility(Visibility::Collapsed);
            return;
        }

        if (draftKept) {
            form->upgradeText.Text(Text(L"Switched to PP-OCRv5. Your current edits have been kept."));
            form->upgradeAction.Visibility(Visibility::Collapsed);
            form->upgradeDismiss.Visibility(Visibility::Visible);
            NameIconButton(form->upgradeDismiss, Text(L"Dismiss tip"));
            return;
        }

        const bool ready = form->modelStage == L"ready" && !repair;
        if (repair) {
            form->upgradeText.Text(Text(L"Local PP-OCRv5 model is missing or damaged. Download it again here."));
            form->upgradeAction.Content(winrt::box_value(Text(L"Download again")));
        } else if (rescue) {
            form->upgradeText.Text(Text(L"No text found or language missing? Try offline PP-OCRv5"));
            form->upgradeAction.Content(winrt::box_value(ready ? Text(L"Switch & retry") : Text(L"Use PP-OCRv5")));
        } else {
            form->upgradeText.Text(Text(L"Better accuracy? Switch to offline PP-OCRv5"));
            form->upgradeAction.Content(winrt::box_value(ready ? Text(L"Switch & retry") : Text(L"Use PP-OCRv5")));
        }
        form->upgradeAction.Visibility(Visibility::Visible);
        form->upgradeAction.IsEnabled(!form->switching);
        form->upgradeDismiss.Visibility(normalHint ? Visibility::Visible : Visibility::Collapsed);
        if (normalHint) NameIconButton(form->upgradeDismiss, Text(L"Dismiss tip"));
    }

    void RefreshOcrUpgradeAppearance() const {
        if (!root || !form || editorWindow) return;
        const bool dark = ResolveDarkTheme(theme, root.ActualTheme()) != FALSE;
        const bool contrast = HighContrastEnabled();
        UpdateOcrEngineBadge(dark, contrast);
        UpdateOcrUpgradeUi(dark, contrast);
    }

    void StartOcrDownloadNow() {
        if (!form || editorWindow) return;
        form->sawDownloading = true;
        form->switching = true;
        form->draftKeptNotice = false;
        form->modelStage = L"downloading";
        form->modelError = L"";
        form->downloadedBytes = 0;
        form->totalBytes = 0;
        RefreshOcrUpgradeAppearance();
        if (!Send(L"nativeOcrSwitchLocal")) {
            form->sawDownloading = false;
            form->switching = false;
            form->modelStage = L"error";
            form->modelError = Text(L"Download failed. Try again.");
            RefreshOcrUpgradeAppearance();
        }
    }

    void SwitchReadyOcrModelNow() {
        if (!form || editorWindow) return;
        form->switching = true;
        form->edited = false;
        form->draftKeptNotice = false;
        form->statusKey = L"recognizing";
        ApplyFormStatus();
        UpdateFormActions();
        RefreshOcrUpgradeAppearance();
        if (!Send(L"nativeOcrSwitchLocal")) {
            form->switching = false;
            form->modelStage = L"error";
            form->modelError = Text(L"Download failed. Try again.");
            RefreshOcrUpgradeAppearance();
        }
    }

    void ShowDownloadConfirmDialog() {
        if (!form || editorWindow || form->discard) return;
        form->discard = MakeConfirmationDialog(
            root,
            Text(L"Download PP-OCRv5 offline model"),
            Text(L"Downloads PP-OCRv5 Mobile and ONNX Runtime (~26–34 MB). Recognition runs locally without uploading images. Once complete, vPaste switches the default engine and recognizes this image again."),
            Text(L"Download and switch"),
            Text(L"Cancel"));
        const auto weak = weak_from_this();
        WaitForDiscard(weak, form->discard, [weak] {
            if (auto self = weak.lock(); self && self->form) self->StartOcrDownloadNow();
        });
    }

    void HandleUpgradeActionClick(std::uint64_t generation) {
        if (!form || editorWindow || latest != generation || committed != generation || form->discard) return;
        if (IsModelBusyStage(form->modelStage)) {
            Send(L"nativeOcrCancelDownload");
            return;
        }
        if (form->modelStage == L"error") {
            // 失败后点击重试不再重复弹出确认框。
            StartOcrDownloadNow();
            return;
        }
        if (form->switching) return;
        const bool ready = form->modelStage == L"ready" && form->statusKey != L"model_unavailable";
        if (HasOcrDraft()) {
            form->discard = MakeConfirmationDialog(
                root,
                Text(L"Replace edited text?"),
                Text(L"Switching to PP-OCRv5 and recognizing again will replace your unsaved edits."),
                Text(L"Replace & retry"),
                Text(L"Cancel"));
            const auto weak = weak_from_this();
            WaitForDiscard(weak, form->discard, [weak, ready] {
                const auto self = weak.lock();
                if (!self || !self->form) return;
                self->form->edited = false;
                self->form->initializing = true;
                self->form->field.Text(self->form->original);
                self->form->initializing = false;
                if (ready) {
                    self->SwitchReadyOcrModelNow();
                    return;
                }
                if (self->root && self->root.DispatcherQueue()) {
                    self->root.DispatcherQueue().TryEnqueue([weak] {
                        if (auto current = weak.lock(); current && current->form) current->ShowDownloadConfirmDialog();
                    });
                } else {
                    self->ShowDownloadConfirmDialog();
                }
            });
            return;
        }
        if (ready) {
            SwitchReadyOcrModelNow();
            return;
        }
        ShowDownloadConfirmDialog();
    }

    void ApplyFormStatus() const {
        const bool busy = form->statusKey == L"recognizing";
        form->status.IsOpen(!form->statusKey.empty() && !busy);
        if (!form->statusKey.empty()) form->status.Message(Message(form->statusKey));
        form->status.Severity(form->statusKey == L"empty" ? InfoBarSeverity::Informational : InfoBarSeverity::Error);
        if (form->work) {
            form->work.IsActive(busy);
            form->workStatus.Visibility(busy ? Visibility::Visible : Visibility::Collapsed);
            form->workLabel.Text(Message(L"recognizing"));
        }
    }

    void UpdateFormActions() {
        if (!form) return;
        const auto value = NormalizedLines(form->field.Text());
        const bool dirty = value != form->original;
        const auto firstNonSpace = std::wstring_view{value}.find_first_not_of(L" \t\r\n");
        if (form->retry) form->retry.IsEnabled(!dirty && !form->composing && form->statusKey != L"recognizing");
        form->primary.IsEnabled(editorWindow
            ? form->field.IsEnabled() && !form->composing && form->action == 0 && dirty &&
                firstNonSpace != std::wstring_view::npos
            : !value.empty() && form->copyAll == 0);
        if (editorWindow) {
            form->cancel.IsEnabled(form->action == 0);
            windowClose.IsEnabled(form->action == 0);
        }
    }

    void UpdateCopyLabel() const {
        const auto copied = Text(L"Copied");
        if (form && !editorWindow) {
            const auto label = copyConfirmed ? copied : Text(L"Copy all");
            form->copyContent.Set(form->primary, label, copyConfirmed);
        } else if (displayedImage && displayedImage->copy) {
            const auto label = copyConfirmed ? copied : Text(L"Copy");
            displayedImage->copyContent.Set(displayedImage->copy, label, copyConfirmed);
            NameIconButton(displayedImage->copy, copyConfirmed ? copied : Text(L"Copy image"));
        }
    }

    void ResetCopyFeedback() {
        if (copyFeedbackTimer) copyFeedbackTimer.Stop();
        if (!std::exchange(copyConfirmed, false)) return;
        UpdateCopyLabel();
    }

    void ShowCopyFeedback(ReaderCopyButton const &content) {
        copyConfirmed = true;
        UpdateCopyLabel();
        SetGlyphInteraction(content.icon, IconInteraction::PointerOver, AnimationsEnabled());
        if (const auto peer = Automation::Peers::FrameworkElementAutomationPeer::FromElement(content.label))
            peer.RaiseAutomationEvent(Automation::Peers::AutomationEvents::LiveRegionChanged);
        copyFeedbackTimer.Stop(); copyFeedbackTimer.Start();
    }

    void CopyPreviewImage() {
        if (latest != committed || previewCopyRequest || !displayedImage || !displayedImage->copy) return;
        ResetCopyFeedback();
        previewCopyRequest = Send(L"nativeReaderCopy");
        displayedImage->error.IsOpen(!previewCopyRequest);
    }

    void CopyOcr(winrt::hstring const &value, bool all) {
        if (value.empty() || (all && form->copyAll)) return;
        if (all) {
            ResetCopyFeedback();
            windowClose.Focus(FocusState::Programmatic);
        }
        form->copyError.IsOpen(false);
        form->action = Send(L"nativeOcrCopy", NormalizedLines(value));
        if (all) form->copyAll = form->action;
        if (!form->action) form->copyError.IsOpen(true);
        UpdateFormActions();
    }

    void SaveEditor() {
        if (!form->primary.IsEnabled()) return;
        form->statusKey = L"";
        form->action = Send(L"nativeEditorSave", NormalizedLines(form->field.Text()));
        if (!form->action) form->statusKey = L"editor.tooLarge";
        form->field.IsReadOnly(form->action != 0);
        ApplyFormStatus(); UpdateFormActions();
    }

    void FormActionResult(winrt::hstring const &operation, JsonObject const &response) {
        if (latest != committed) return;
        const auto id = static_cast<std::uint64_t>(response.GetNamedNumber(L"id", 0));
        if (!id) return;
        if (operation == L"nativeOcrCopy" && !form && displayedImage && id == previewCopyRequest) {
            previewCopyRequest = 0;
            const bool failed = response.HasKey(L"error");
            displayedImage->error.IsOpen(failed);
            if (!failed) ShowCopyFeedback(displayedImage->copyContent);
            return;
        }
        if (!form) return;
        if (operation == L"nativeOcrCopy" && !editorWindow) {
            if (id == form->copyAll) {
                form->copyAll = 0;
                if (!response.HasKey(L"error")) ShowCopyFeedback(form->copyContent);
            }
            if (id == form->action) form->copyError.IsOpen(response.HasKey(L"error"));
            UpdateFormActions();
        } else if (operation == L"nativeEditorSave" && editorWindow && id == form->action && response.HasKey(L"error")) {
            form->action = 0;
            form->field.IsReadOnly(false);
            form->statusKey = response.GetNamedString(L"error");
            ApplyFormStatus(); UpdateFormActions();
        }
    }

    static winrt::fire_and_forget WaitForDiscard(std::weak_ptr<Impl> owner, ContentDialog dialog,
                                                std::function<void()> discardAction) {
        try {
            const auto result = co_await dialog.ShowAsync();
            const auto self = owner.lock();
            if (!self || !self->form || self->form->discard != dialog) co_return;
            self->form->discard = nullptr;
            if (result == ContentDialogResult::Primary) {
                if (discardAction) discardAction();
                else self->Send(self->editorWindow ? L"nativeEditorClose" : L"nativeReaderClose");
            } else self->FocusContent();
        } catch (winrt::hresult_error const &error) {
            if (const auto self = owner.lock(); self && self->form && self->form->discard == dialog) {
                self->form->discard = nullptr;
                self->form->statusKey = error.message();
                self->ApplyFormStatus();
            }
        }
    }

    void ConfirmDiscard(std::function<void()> discardAction) {
        form->discard = MakeConfirmationDialog(root, Text(L"Discard changes?"),
            Text(L"Your unsaved changes will be lost."),
            Text(L"Discard changes"), Text(L"Keep editing"));
        WaitForDiscard(weak_from_this(), form->discard, std::move(discardAction));
    }

    void CloseForm(std::function<void()> discardAction = {}) {
        if (!form || !committed || latest != committed || form->discard || form->composing) return;
        EndCaptionDrag();
        if (editorWindow && form->action) return;
        if (NormalizedLines(form->field.Text()) != form->original) ConfirmDiscard(std::move(discardAction));
        else if (discardAction) discardAction();
        else Send(editorWindow ? L"nativeEditorClose" : L"nativeReaderClose");
    }

    std::shared_ptr<ReaderImagePane> BuildImagePane(std::uint64_t generation, bool preview, bool checkerboard, bool canOcr) {
        const auto pane = std::make_shared<ReaderImagePane>();
        const auto weakPane = std::weak_ptr{pane};
        const auto weak = weak_from_this();
        pane->root.Background(SolidColorBrush{winrt::Windows::UI::Colors::Transparent()});
        pane->root.RowDefinitions().Append(RowDefinition{});
        RowDefinition toolsRow;
        toolsRow.Height(GridLength{1, GridUnitType::Auto});
        pane->root.RowDefinitions().Append(toolsRow);
        pane->root.Children().Append(pane->viewport);
        pane->frame.HorizontalAlignment(HorizontalAlignment::Center);
        pane->frame.VerticalAlignment(VerticalAlignment::Center);
        pane->frame.CornerRadius(UniformRadius(8));
        if (checkerboard) {
            pane->matte = ReaderTransparencyMatte();
            pane->matte.HorizontalAlignment(HorizontalAlignment::Center);
            pane->matte.VerticalAlignment(VerticalAlignment::Center);
            pane->viewport.Children().Append(pane->matte);
        }
        pane->image.Stretch(Stretch::Uniform);
        pane->frame.Children().Append(pane->image);
        pane->scroll.Content(pane->frame);
        pane->scroll.HorizontalScrollMode(ScrollMode::Enabled);
        pane->scroll.VerticalScrollMode(ScrollMode::Enabled);
        pane->scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Auto);
        pane->scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        pane->scroll.HorizontalContentAlignment(HorizontalAlignment::Center);
        pane->scroll.VerticalContentAlignment(VerticalAlignment::Center);
        pane->viewport.Children().Append(pane->scroll);
        pane->scroll.SizeChanged([weakPane](auto const &, auto const &) { if (const auto p = weakPane.lock()) p->SizeImage(); });
        pane->root.Loaded([weakPane](auto const &, auto const &) {
            if (const auto p = weakPane.lock()) {
                p->rootChanged = p->root.XamlRoot().Changed(winrt::auto_revoke, [weakPane](auto const &, auto const &) {
                    if (const auto current = weakPane.lock()) current->SizeImage();
                });
            }
        });
        pane->root.Unloaded([weakPane](auto const &, auto const &) {
            if (const auto p = weakPane.lock()) p->rootChanged.revoke();
        });
        const auto wheel = [weakPane](auto const &sender, Input::PointerRoutedEventArgs const &args) {
            if (const auto p = weakPane.lock()) {
                const auto delta = args.GetCurrentPoint(sender.template as<UIElement>()).Properties().MouseWheelDelta();
                if (!delta) return;
                p->StepZoom(std::pow(1.2, delta / static_cast<double>(WHEEL_DELTA)));
                args.Handled(true);
            }
        };
        pane->frame.PointerWheelChanged(wheel);
        pane->viewport.PointerWheelChanged(wheel);
        pane->viewport.DoubleTapped([weakPane](auto const &, Input::DoubleTappedRoutedEventArgs const &args) {
            if (const auto p = weakPane.lock()) { p->ToggleZoom(); args.Handled(true); }
        });

        StackPanel commands;
        commands.Orientation(Orientation::Horizontal); commands.Spacing(2);
        const auto tool = [](IconElement const &icon, wchar_t const *id) {
            auto button = NamedIconButton(icon, L"");
            button.Width(30); button.Height(32); button.CornerRadius(UniformRadius(7));
            Automation::AutomationProperties::SetAutomationId(button, id);
            BindIconMotion(button);
            return button;
        };
        pane->zoomOut = tool(ReaderGlyph(L"\uE738"), L"reader-zoom-out");
        pane->zoomOut.Click([weakPane](auto const &, auto const &) { if (const auto p = weakPane.lock()) p->StepZoom(1.0 / 1.2); });
        pane->zoomIn = tool(ReaderGlyph(L"\uE710"), L"reader-zoom-in");
        pane->zoomIn.Click([weakPane](auto const &, auto const &) { if (const auto p = weakPane.lock()) p->StepZoom(1.2); });
        ApplyStyle(pane->zoomReset, L"VPaste.IconButton");
        pane->zoomReset.MinWidth(47); pane->zoomReset.MinHeight(32); pane->zoomReset.Padding(Thickness{5, 0, 5, 0});
        pane->zoomLabel = ReaderText(L"", 12);
        pane->zoomLabel.TextWrapping(TextWrapping::NoWrap);
        pane->zoomReset.Content(pane->zoomLabel);
        Automation::AutomationProperties::SetAutomationId(pane->zoomReset, L"reader-zoom-reset");
        pane->zoomReset.Click([weakPane](auto const &, auto const &) { if (const auto p = weakPane.lock()) p->ToggleZoom(); });
        commands.Children().Append(pane->zoomOut); commands.Children().Append(pane->zoomReset); commands.Children().Append(pane->zoomIn);
        if (preview) {
            pane->copy = Button{};
            ApplyStyle(pane->copy, L"VPaste.IconButton");
            pane->copy.MinHeight(32); pane->copy.MinWidth(76); pane->copy.Padding(Thickness{6, 0, 6, 0});
            pane->copyContent.Attach(pane->copy);
            Automation::AutomationProperties::SetAutomationId(pane->copy, L"reader-copy-image");
            Automation::AutomationProperties::SetLiveSetting(pane->copyContent.label, Automation::Peers::AutomationLiveSetting::Polite);
            pane->copy.Click([weak, generation](auto const &, auto const &) {
                if (const auto self = weak.lock(); self && self->committed == generation) self->CopyPreviewImage();
            });
            commands.Children().Append(pane->copy);
            if (canOcr) {
                pane->ocr = tool(MakeImageTextIcon(), L"reader-image-ocr");
                pane->ocr.Click([weak, generation](auto const &, auto const &) {
                    if (const auto self = weak.lock(); self && self->committed == generation && self->latest == generation)
                        self->Send(L"nativeReaderImageText");
                });
                commands.Children().Append(pane->ocr);
            }
            RowDefinition errorRow;
            errorRow.Height(GridLength{1, GridUnitType::Auto});
            pane->root.RowDefinitions().Append(errorRow);
            pane->error = InfoBar{};
            pane->error.Severity(InfoBarSeverity::Error); pane->error.IsClosable(false);
            Automation::AutomationProperties::SetLiveSetting(pane->error, Automation::Peers::AutomationLiveSetting::Assertive);
            Grid::SetRow(pane->error, 2); pane->root.Children().Append(pane->error);
        }
        pane->tools.HorizontalAlignment(HorizontalAlignment::Center);
        pane->tools.VerticalAlignment(VerticalAlignment::Center);
        pane->tools.Padding(UniformThickness(3)); pane->tools.Margin(Thickness{0, 6, 0, 7});
        pane->tools.BorderThickness(UniformThickness(1)); pane->tools.CornerRadius(UniformRadius(12));
        pane->tools.Child(commands);
        pane->tools.Opacity(ImageToolsRestOpacity);
        Automation::AutomationProperties::SetAutomationId(pane->tools, L"reader-image-tools");
        Grid::SetRow(pane->tools, 1); pane->root.Children().Append(pane->tools);
        const auto showTools = [weak, weakPane](bool inside, bool pointerInput) {
            const auto self = weak.lock(); const auto p = weakPane.lock();
            if (!self || !p) return;
            if (pointerInput) p->pointerInside = inside;
            else p->focusInside = inside;
            p->SetToolsOpacity(self->AnimationsEnabled());
        };
        pane->root.PointerEntered([showTools](auto const &, auto const &) { showTools(true, true); });
        pane->root.PointerExited([showTools](auto const &, auto const &) { showTools(false, true); });
        pane->tools.GotFocus([showTools](auto const &, auto const &) { showTools(true, false); });
        pane->tools.LosingFocus([showTools](auto const &sender, Input::LosingFocusEventArgs const &args) {
            for (auto next = args.NewFocusedElement().try_as<DependencyObject>(); next; next = VisualTreeHelper::GetParent(next)) {
                if (next == sender) return;
            }
            showTools(false, false);
        });
        return pane;
    }

    Grid BuildForm(JsonObject const &data, std::uint64_t generation) {
        form.emplace();
        Grid content, workspace;
        content.RowSpacing(12);
        content.RowDefinitions().Append(RowDefinition{});
        RowDefinition footerRow; footerRow.Height(GridLength{1, GridUnitType::Auto});
        content.RowDefinitions().Append(footerRow);
        content.Children().Append(workspace);
        RowDefinition headings, feedbackRow;
        headings.Height(GridLength{1, GridUnitType::Auto});
        feedbackRow.Height(GridLength{1, GridUnitType::Auto});
        workspace.RowDefinitions().Append(headings);
        workspace.RowSpacing(AuxiliaryGap);
        workspace.RowDefinitions().Append(RowDefinition{});
        workspace.RowDefinitions().Append(feedbackRow);
        form->resultTitle = ReaderText(L"");
        ApplyStyle(form->resultTitle, L"VPaste.CompactTitle");
        if (editorWindow) {
            workspace.Children().Append(form->resultTitle);
        } else {
            Grid resultHeader;
            resultHeader.ColumnSpacing(8);
            resultHeader.ColumnDefinitions().Append(ColumnDefinition{});
            ColumnDefinition badgeColumn;
            badgeColumn.Width(GridLength{1, GridUnitType::Auto});
            resultHeader.ColumnDefinitions().Append(badgeColumn);
            form->resultTitle.VerticalAlignment(VerticalAlignment::Center);
            resultHeader.Children().Append(form->resultTitle);
            form->engineLabel = ReaderText(L"", 11);
            form->engineLabel.TextWrapping(TextWrapping::NoWrap);
            form->engineBadge = Border();
            form->engineBadge.CornerRadius(UniformRadius(10));
            form->engineBadge.BorderThickness(UniformThickness(1));
            form->engineBadge.Padding(Thickness{8, 1, 8, 1});
            form->engineBadge.VerticalAlignment(VerticalAlignment::Center);
            form->engineBadge.Child(form->engineLabel);
            Automation::AutomationProperties::SetAutomationId(form->engineBadge, L"reader-ocr-engine");
            Grid::SetColumn(form->engineBadge, 1);
            resultHeader.Children().Append(form->engineBadge);
            Grid::SetColumn(resultHeader, 1);
            workspace.Children().Append(resultHeader);
        }
        form->field.AcceptsReturn(true); form->field.TextWrapping(TextWrapping::Wrap);
        form->field.IsSpellCheckEnabled(false); form->field.IsTextPredictionEnabled(false);
        form->field.AllowDrop(false);
        ScrollViewer::SetVerticalScrollBarVisibility(form->field, ScrollBarVisibility::Auto);
        Automation::AutomationProperties::SetAutomationId(form->field, editorWindow ? L"EditClipboardText" : L"ImageTextResult");
        Automation::AutomationProperties::SetLabeledBy(form->field, form->resultTitle);
        Grid::SetRow(form->field, 1);
        form->status.IsClosable(false); form->copyError.IsClosable(false); form->copyError.Severity(InfoBarSeverity::Error);
        Automation::AutomationProperties::SetLiveSetting(form->status, Automation::Peers::AutomationLiveSetting::Polite);
        Automation::AutomationProperties::SetLiveSetting(form->copyError, Automation::Peers::AutomationLiveSetting::Assertive);
        StackPanel feedback;
        feedback.Spacing(AuxiliaryGap);
        feedback.Children().Append(form->status);
        Grid::SetRow(feedback, 2);
        workspace.Children().Append(feedback);
        StackPanel actions;
        StyleAuxiliaryAction(form->primary, editorWindow);
        if (editorWindow) {
            StyleAuxiliaryAction(form->cancel);
            actions.Children().Append(form->cancel);
            form->statusKey = data.GetNamedString(L"error", L"");
            form->field.Text(data.GetNamedString(L"text", L""));
            form->original = NormalizedLines(form->field.Text());
            form->field.IsEnabled(form->statusKey.empty());
        } else {
            workspace.ColumnSpacing(12);
            ColumnDefinition imageColumn, textColumn;
            imageColumn.Width(GridLength{2, GridUnitType::Star});
            textColumn.Width(GridLength{3, GridUnitType::Star});
            workspace.ColumnDefinitions().Append(imageColumn); workspace.ColumnDefinitions().Append(textColumn);
            form->imageTitle = ReaderText(L"");
            ApplyStyle(form->imageTitle, L"VPaste.CompactTitle");
            workspace.Children().Append(form->imageTitle);
            pendingImage = BuildImagePane(generation, false, false, false);
            pendingImage->tools.Visibility(Visibility::Collapsed);
            const auto picture = pendingImage->root;
            auto imagePane = AuxiliaryGroup(picture);
            Grid::SetRow(imagePane, 1); workspace.Children().Append(imagePane);
            form->image = pendingImage->image;
            StackPanel imageStatus; imageStatus.Spacing(8);
            imageStatus.HorizontalAlignment(HorizontalAlignment::Center); imageStatus.VerticalAlignment(VerticalAlignment::Center);
            form->imageProgress = ProgressRing(); form->imageProgress.Width(20); form->imageProgress.Height(20);
            form->imageProgress.IsActive(true);
            form->imageMessage = ReaderText(L""); form->imageMessage.TextAlignment(TextAlignment::Center);
            imageStatus.Children().Append(form->imageProgress); imageStatus.Children().Append(form->imageMessage);
            picture.Children().Append(imageStatus);
            form->field.VerticalAlignment(VerticalAlignment::Stretch);
            Grid::SetColumn(form->field, 1);
            Grid::SetColumnSpan(feedback, 2);
            form->workStatus = StackPanel(); form->workStatus.Orientation(Orientation::Horizontal); form->workStatus.Spacing(8);
            form->work = ProgressRing(); form->work.Width(20); form->work.Height(20);
            Automation::AutomationProperties::SetAccessibilityView(form->work, Automation::Peers::AccessibilityView::Raw);
            form->workLabel = ReaderText(L"");
            form->workLabel.VerticalAlignment(VerticalAlignment::Center);
            Automation::AutomationProperties::SetLiveSetting(form->workLabel, Automation::Peers::AutomationLiveSetting::Polite);
            form->workStatus.Children().Append(form->work); form->workStatus.Children().Append(form->workLabel);
            feedback.Children().Append(form->workStatus);
            feedback.Children().Append(form->copyError);
            form->upgradeBanner = Border();
            form->upgradeBanner.CornerRadius(UniformRadius(8));
            form->upgradeBanner.BorderThickness(UniformThickness(1));
            form->upgradeBanner.Padding(Thickness{10, 8, 10, 8});
            form->upgradeBanner.Visibility(Visibility::Collapsed);
            Automation::AutomationProperties::SetAutomationId(form->upgradeBanner, L"reader-ocr-upgrade-banner");
            form->upgradeStack = StackPanel();
            form->upgradeStack.Spacing(6);
            form->upgradeRow = Grid();
            form->upgradeRow.ColumnSpacing(8);
            form->upgradeRow.ColumnDefinitions().Append(ColumnDefinition{});
            ColumnDefinition upgradeActionsColumn;
            upgradeActionsColumn.Width(GridLength{1, GridUnitType::Auto});
            form->upgradeRow.ColumnDefinitions().Append(upgradeActionsColumn);
            form->upgradeText = ReaderText(L"", 12);
            form->upgradeText.VerticalAlignment(VerticalAlignment::Center);
            Automation::AutomationProperties::SetLiveSetting(form->upgradeText, Automation::Peers::AutomationLiveSetting::Polite);
            form->upgradeRow.Children().Append(form->upgradeText);
            form->upgradeControls = StackPanel();
            form->upgradeControls.Orientation(Orientation::Horizontal);
            form->upgradeControls.Spacing(4);
            form->upgradeControls.VerticalAlignment(VerticalAlignment::Center);
            form->upgradeAction = Button();
            form->upgradeAction.MinHeight(28);
            form->upgradeAction.Padding(Thickness{10, 4, 10, 4});
            Automation::AutomationProperties::SetAutomationId(form->upgradeAction, L"reader-ocr-upgrade-action");
            form->upgradeAction.Click([weak = weak_from_this(), generation](auto const &, auto const &) {
                if (auto self = weak.lock()) self->HandleUpgradeActionClick(generation);
            });
            form->upgradeDismiss = NamedIconButton(ReaderGlyph(L"\uE8BB"), L"");
            form->upgradeDismiss.Width(28);
            form->upgradeDismiss.Height(28);
            form->upgradeDismiss.CornerRadius(UniformRadius(6));
            Automation::AutomationProperties::SetAutomationId(form->upgradeDismiss, L"reader-ocr-upgrade-dismiss");
            form->upgradeDismiss.Click([weak = weak_from_this(), generation](auto const &, auto const &) {
                if (auto self = weak.lock(); self && self->latest == generation && self->committed == generation && self->form) {
                    if (self->form->draftKeptNotice) {
                        self->form->draftKeptNotice = false;
                    } else {
                        self->form->hintDismissed = true;
                        self->Send(L"nativeOcrDismissHint");
                    }
                    self->RefreshOcrUpgradeAppearance();
                }
            });
            form->upgradeControls.Children().Append(form->upgradeAction);
            form->upgradeControls.Children().Append(form->upgradeDismiss);
            Grid::SetColumn(form->upgradeControls, 1);
            form->upgradeRow.Children().Append(form->upgradeControls);
            form->downloadProgress = ProgressBar();
            form->downloadProgress.Minimum(0);
            form->downloadProgress.Maximum(100);
            form->downloadProgress.Visibility(Visibility::Collapsed);
            Automation::AutomationProperties::SetAutomationId(form->downloadProgress, L"reader-ocr-download-progress");
            form->upgradeStack.Children().Append(form->upgradeRow);
            form->upgradeStack.Children().Append(form->downloadProgress);
            form->upgradeBanner.Child(form->upgradeStack);
            feedback.Children().Append(form->upgradeBanner);
            form->field.Visibility(Visibility::Collapsed);
            form->statusKey = L"recognizing";
            form->retry = Button();
            form->retry.Content(winrt::box_value(Text(L"Recognize again")));
            Automation::AutomationProperties::SetAutomationId(form->retry, L"reader-retry-ocr");
            form->retry.Click([weak = weak_from_this(), generation](auto const &, auto const &) {
                if (auto self = weak.lock(); self && self->latest == generation && self->committed == generation && self->form &&
                    NormalizedLines(self->form->field.Text()) == self->form->original && self->Send(L"nativeOcrRetry")) {
                    self->form->edited = false;
                    self->form->statusKey = L"recognizing";
                    self->ApplyFormStatus();
                    self->UpdateFormActions();
                }
            });
            actions.Children().Append(form->retry);
            form->copyContent.Attach(form->primary);
            Automation::AutomationProperties::SetAutomationId(form->primary, L"reader-copy-ocr");
            Automation::AutomationProperties::SetLiveSetting(form->copyContent.label, Automation::Peers::AutomationLiveSetting::Polite);
        }
        workspace.Children().Append(form->field);
        actions.Children().Append(form->primary);
        const auto footer = AuxiliaryFooter(actions);
        Grid::SetRow(footer, 1); content.Children().Append(footer);
        const auto weak = weak_from_this();
        if (editorWindow) form->field.Loaded([weak, generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->latest == generation && self->committed == generation &&
                GetForegroundWindow() == self->window) self->FocusContent();
        });
        form->field.TextChanged([weak, generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->latest == generation && self->form) {
                if (!self->form->initializing && NormalizedLines(self->form->field.Text()) != self->form->original)
                    self->form->edited = true;
                self->UpdateFormActions();
            }
        });
        form->field.TextCompositionStarted([weak, generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->latest == generation && self->form) {
                self->form->composing = true; self->UpdateFormActions();
            }
        });
        form->field.TextCompositionEnded([weak, generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->latest == generation && self->form) {
                self->form->composing = false; self->UpdateFormActions();
            }
        });
        if (!editorWindow) form->field.CopyingToClipboard([weak, generation](auto const &sender, auto const &args) {
            if (auto self = weak.lock(); self && self->latest == generation && self->committed == generation && self->form) {
                const auto value = sender.SelectedText();
                if (!value.empty()) { args.Handled(true); self->CopyOcr(value, false); }
            }
        });
        form->primary.Click([weak, generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->latest == generation && self->committed == generation && self->form) {
                if (self->editorWindow) self->SaveEditor();
                else self->CopyOcr(self->form->field.Text(), true);
            }
        });
        form->cancel.Click([weak, generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->latest == generation) self->CloseForm();
        });
        UpdateFormActions();
        return content;
    }

    void UpdateOcrModelProgress(JsonObject const &data) {
        if (!form || editorWindow) return;
        const auto stage = data.GetNamedString(L"stage", L"");
        if (stage.empty()) return;
        form->modelStage = stage;
        form->downloadedBytes = data.GetNamedNumber(L"downloadedBytes", form->downloadedBytes);
        form->totalBytes = data.GetNamedNumber(L"totalBytes", form->totalBytes);
        if (data.HasKey(L"error") && data.GetNamedValue(L"error").ValueType() == JsonValueType::String) {
            form->modelError = data.GetNamedString(L"error");
        } else if (stage != L"error") {
            form->modelError = L"";
        }
        if (IsModelBusyStage(stage)) {
            form->sawDownloading = true;
            form->draftKeptNotice = false;
        } else if (stage == L"cancelled") {
            form->sawDownloading = false;
            form->switching = false;
        } else if (stage == L"error") {
            form->sawDownloading = false;
            form->switching = false;
        } else if (stage == L"ready") {
            form->switching = false;
            if (form->sawDownloading) {
                form->sawDownloading = false;
                form->engine = L"local_ppocr_v5";
                if (HasOcrDraft()) {
                    // 下载中途用户手改了文本：保留草稿不覆盖，仅温和提示引擎已切换。
                    form->draftKeptNotice = true;
                } else {
                    form->edited = false;
                    form->statusKey = L"recognizing";
                    ApplyFormStatus();
                    UpdateFormActions();
                    Send(L"nativeOcrRetry");
                }
            }
        }
        RefreshOcrUpgradeAppearance();
    }

    void UpdateOcrEngine(JsonObject const &data) {
        if (!form || editorWindow) return;
        const auto engine = data.GetNamedString(L"engine", L"");
        if (!engine.empty()) form->engine = engine;
        if (data.HasKey(L"localSupported") && data.GetNamedValue(L"localSupported").ValueType() == JsonValueType::Boolean) {
            form->localSupported = data.GetNamedBoolean(L"localSupported");
        }
        if (data.HasKey(L"hintDismissed") && data.GetNamedValue(L"hintDismissed").ValueType() == JsonValueType::Boolean) {
            form->hintDismissed = data.GetNamedBoolean(L"hintDismissed");
        }
        RefreshOcrUpgradeAppearance();
    }

    void UpdateOcr(JsonObject const &data) {
        form->statusKey = data.GetNamedString(L"loadError", L"");
        form->switching = false;
        if (data.HasKey(L"engine") && data.GetNamedValue(L"engine").ValueType() == JsonValueType::String) {
            form->engine = data.GetNamedString(L"engine");
        }
        if (data.HasKey(L"localSupported") && data.GetNamedValue(L"localSupported").ValueType() == JsonValueType::Boolean) {
            form->localSupported = data.GetNamedBoolean(L"localSupported");
        }
        if (data.HasKey(L"hintDismissed") && data.GetNamedValue(L"hintDismissed").ValueType() == JsonValueType::Boolean) {
            form->hintDismissed = data.GetNamedBoolean(L"hintDismissed");
        }
        if (data.HasKey(L"modelStatus") && data.GetNamedValue(L"modelStatus").ValueType() == JsonValueType::Object) {
            const auto status = data.GetNamedObject(L"modelStatus");
            const auto stage = status.GetNamedString(L"stage", L"");
            if (!stage.empty()) {
                form->modelStage = stage;
                form->downloadedBytes = status.GetNamedNumber(L"downloadedBytes", 0);
                form->totalBytes = status.GetNamedNumber(L"totalBytes", 0);
                if (IsModelBusyStage(stage)) form->sawDownloading = true;
            }
        }
        if (data.HasKey(L"record")) {
            const auto record = data.GetNamedObject(L"record");
            const auto status = record.GetNamedString(L"status");
            form->recordStatus = status;
            if (record.HasKey(L"engine") && record.GetNamedValue(L"engine").ValueType() == JsonValueType::String) {
                form->engine = record.GetNamedString(L"engine");
            }
            if (status == L"pending" || status == L"running") form->statusKey = L"recognizing";
            else if (record.HasKey(L"error") && record.GetNamedValue(L"error").ValueType() == JsonValueType::String)
                form->statusKey = record.GetNamedString(L"error");
            else if (status == L"empty") form->statusKey = L"empty";
            // A poll may arrive before WinUI delivers the field's TextChanged event.
            const auto current = form->field.Text();
            if (NormalizedLines(current) != form->original) form->edited = true;
            if (!form->edited && current != record.GetNamedString(L"text")) {
                form->initializing = true;
                form->field.Text(record.GetNamedString(L"text"));
                form->original = NormalizedLines(form->field.Text());
                form->initializing = false;
            }
            if (!form->hasRecord) {
                form->hasRecord = true;
                form->field.Visibility(Visibility::Visible);
                if (GetForegroundWindow() == window) FocusContent();
            }
        }
        ApplyFormStatus(); UpdateFormActions(); RefreshOcrUpgradeAppearance();
    }

    void OcrImageReady(bool failed) {
        form->imageProgress.IsActive(false);
        form->imageProgress.Visibility(Visibility::Collapsed);
        form->imageMissing = failed;
        form->imageMessage.Text(Message(L"image_missing"));
        form->imageMessage.Visibility(failed ? Visibility::Visible : Visibility::Collapsed);
        // 防御性判空：仅当图片面板已挂载时同步切换工具条可见性。
        if (displayedImage) displayedImage->tools.Visibility(failed ? Visibility::Collapsed : Visibility::Visible);
    }

    void SetOcrImage(JsonObject const &data, std::uint64_t generation) {
        const auto path = data.GetNamedString(L"path");
        if (path.empty()) { OcrImageReady(true); return; }
        const auto weak = weak_from_this();
        // 防御性判空：避免图片面板未初始化或已清理时解引用空指针。
        if (displayedImage) {
            displayedImage->naturalWidth = data.GetNamedNumber(L"imageWidth", 0);
            displayedImage->naturalHeight = data.GetNamedNumber(L"imageHeight", 0);
        }
        form->image.ImageOpened([weak, generation](auto const &sender, auto const &) {
            if (auto self = weak.lock(); self && self->committed == generation && self->form) {
                const auto pane = self->displayedImage;
                if (pane && (pane->naturalWidth <= 0 || pane->naturalHeight <= 0)) {
                    const auto bitmap = sender.template as<Image>().Source().template as<Imaging::BitmapImage>();
                    pane->naturalWidth = bitmap.PixelWidth(); pane->naturalHeight = bitmap.PixelHeight();
                }
                self->OcrImageReady(false);
                if (pane) pane->SizeImage();
            }
        });
        form->image.ImageFailed([weak, generation](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->committed == generation && self->form) self->OcrImageReady(true);
        });
        try {
            Imaging::BitmapImage bitmap;
            bitmap.DecodePixelWidth(std::max<LONG>(1, (target.right - target.left) * 2 / 5));
            bitmap.UriSource(LocalAssetUri(path));
            form->image.Source(bitmap);
        } catch (winrt::hresult_error const &) { OcrImageReady(true); }
    }

    void Show(JsonObject const &data) {
        const auto generation = static_cast<std::uint64_t>(data.GetNamedNumber(L"generation"));
        if (generation < latest || generation == committed || (generation == latest && retired)) return;
        const auto kind = data.GetNamedString(L"kind");
        Begin(generation); Build(kind == L"ocr");
        const auto rect = data.GetNamedObject(L"rect");
        const auto number = [&](wchar_t const *key) {
            const auto value = rect.GetNamedNumber(key);
            winrt::check_hresult(std::isfinite(value) && std::abs(value) < 1000000 ? S_OK : E_INVALIDARG);
            return static_cast<LONG>(std::lround(value));
        };
        pendingTarget = {number(L"x"), number(L"y"), 0, 0};
        const auto width = number(L"width"), height = number(L"height");
        winrt::check_hresult(width > 0 && height > 0 ? S_OK : E_INVALIDARG);
        pendingTarget.right = pendingTarget.left + width; pendingTarget.bottom = pendingTarget.top + height;
        pendingDurationMs = std::clamp(data.GetNamedNumber(L"durationMs"), 0.0, 320.0);
        const auto curve = data.GetNamedArray(L"easing");
        winrt::check_hresult(curve.Size() == 4 ? S_OK : E_INVALIDARG);
        for (unsigned i = 0; i < 4; ++i) { pendingEasing[i] = curve.GetNumberAt(i); winrt::check_hresult(std::isfinite(pendingEasing[i]) ? S_OK : E_INVALIDARG); }
        takesFocus = data.GetNamedBoolean(L"takesFocus", false);
        hover = data.GetNamedBoolean(L"hover", false);
        handoffWindow = reinterpret_cast<HWND>(static_cast<std::uintptr_t>(data.GetNamedNumber(L"handoffWindow", 0)));
        Grid content;
        const auto caption = data.GetNamedString(L"caption", L"");
        if (!caption.empty() && kind != L"files") {
            RowDefinition label; label.Height(GridLength{1, GridUnitType::Auto});
            const bool imageCaption = kind == L"image";
            content.RowDefinitions().Append(imageCaption ? RowDefinition{} : label);
            content.RowDefinitions().Append(imageCaption ? label : RowDefinition{});
            StackPanel description; description.Spacing(4);
            auto title = ReaderText(caption); ApplyStyle(title, L"VPaste.CompactTitle");
            if (imageCaption) { title.FontSize(13); title.TextAlignment(TextAlignment::Center); }
            description.Children().Append(title);
            const auto detail = data.GetNamedString(L"detail", L"");
            if (!detail.empty()) {
                auto path = ReaderText(detail, 12); ApplyStyle(path, L"VPaste.Secondary");
                path.TextWrapping(TextWrapping::NoWrap); path.TextTrimming(TextTrimming::CharacterEllipsis);
                if (imageCaption) path.TextAlignment(TextAlignment::Center);
                SetContentToolTip(path, detail); description.Children().Append(path);
            }
            description.Margin(imageCaption ? Thickness{0, 12, 0, 0} : Thickness{0, 0, 0, 8});
            if (imageCaption) Grid::SetRow(description, 1);
            content.Children().Append(description);
        }
        previewLabels.Reset();
        form.reset();
        if (kind == L"ocr" || kind == L"editor") {
            pin.IsChecked(editorWindow);
            pending = BuildForm(data, generation);
            Commit(generation);
            return;
        }
        if (kind == L"image") {
            const auto pane = BuildImagePane(generation, true, data.GetNamedBoolean(L"checkerboard", true),
                data.GetNamedBoolean(L"canOcr", false));
            pendingImage = pane;
            pane->naturalWidth = data.GetNamedNumber(L"imageWidth", 0);
            pane->naturalHeight = data.GetNamedNumber(L"imageHeight", 0);
            content.Children().Append(pane->root);
            const auto image = pane->image;
            pending = content; pending.Opacity(0); pending.IsHitTestVisible(false);
            body.Children().Append(pending);
            const auto assetPath = data.GetNamedString(L"imagePath");
            const auto weak = weak_from_this();
            const auto weakPane = std::weak_ptr{pane};
            if (IsSvgImagePath(assetPath)) {
                try {
                    Imaging::SvgImageSource svg;
                    const double targetSide = std::clamp<double>(
                        static_cast<double>(std::max<LONG>(width, height)), 64.0, 2048.0);
                    svg.RasterizePixelWidth(targetSide);
                    svg.RasterizePixelHeight(targetSide);
                    svg.Opened([weak, generation, weakPane](auto const &, auto const &) {
                        if (const auto p = weakPane.lock()) {
                            if (p->naturalWidth <= 0 || p->naturalHeight <= 0) p->naturalWidth = p->naturalHeight = 256;
                            p->SizeImage();
                        }
                        if (auto self = weak.lock()) self->Commit(generation);
                    });
                    svg.OpenFailed([weak, generation](auto const &, auto const &) {
                        if (auto self = weak.lock()) self->ImageError(generation);
                    });
                    svg.UriSource(LocalAssetUri(assetPath));
                    image.Source(svg); loadTimeout.Start();
                } catch (winrt::hresult_error const &) { ImageError(generation); }
                return;
            }
            image.ImageOpened([weak, generation, weakPane](auto const &sender, auto const &) {
                if (const auto p = weakPane.lock()) {
                    if (const auto bitmap = sender.as<Image>().Source().try_as<Imaging::BitmapImage>();
                        bitmap && (p->naturalWidth <= 0 || p->naturalHeight <= 0)) {
                        p->naturalWidth = bitmap.PixelWidth(); p->naturalHeight = bitmap.PixelHeight();
                    }
                    p->SizeImage();
                }
                if (auto self = weak.lock()) self->Commit(generation);
            });
            image.ImageFailed([weak, generation](auto const &, auto const &) { if (auto self = weak.lock()) self->ImageError(generation); });
            try {
                Imaging::BitmapImage bitmap;
                bitmap.DecodePixelWidth(ComputeBoundedDecodePixelWidth(
                    static_cast<LONG>(std::lround(pane->naturalWidth)),
                    static_cast<LONG>(std::lround(pane->naturalHeight)),
                    width));
                bitmap.UriSource(LocalAssetUri(assetPath));
                image.Source(bitmap); loadTimeout.Start();
            } catch (winrt::hresult_error const &) { ImageError(generation); }
            return;
        }
        if (kind == L"color") {
            const auto color = data.GetNamedObject(L"color");
            ApplyStyle(content, L"VPaste.AuxiliaryReadingSurface");
            content.BorderThickness(UniformThickness(0));
            content.Background(SolidColorBrush{winrt::Windows::UI::Color{
                static_cast<std::uint8_t>(color.GetNamedNumber(L"a")), static_cast<std::uint8_t>(color.GetNamedNumber(L"r")),
                static_cast<std::uint8_t>(color.GetNamedNumber(L"g")), static_cast<std::uint8_t>(color.GetNamedNumber(L"b"))}});
            Border label; ApplyStyle(label, L"VPaste.Surface"); label.Padding(Thickness{12, 8, 12, 8});
            label.HorizontalAlignment(HorizontalAlignment::Center); label.VerticalAlignment(VerticalAlignment::Center);
            label.Child(ReaderText(data.GetNamedString(L"text"))); content.Children().Append(label);
        } else if (kind == L"files") {
            const auto file = data.GetNamedObject(L"file");
            StackPanel info; info.MaxWidth(460); info.Padding(UniformThickness(28));
            info.HorizontalAlignment(HorizontalAlignment::Center); info.VerticalAlignment(VerticalAlignment::Center);
            auto icon = FileTypePresentation(file, root.ActualTheme() == ElementTheme::Dark, FilePresentationVariant::Preview);
            icon.HorizontalAlignment(HorizontalAlignment::Center); icon.Margin(Thickness{0, 0, 0, 18});
            info.Children().Append(icon);
            auto name = ReaderText(caption.empty() ? Text(L"File") : caption, 18);
            if (caption.empty()) previewLabels.fileFallbackName = name;
            name.FontWeight(winrt::Windows::UI::Text::FontWeights::SemiBold()); name.LineHeight(24);
            name.TextAlignment(TextAlignment::Center); info.Children().Append(name);
            auto path = ReaderText(file.GetNamedString(L"path"), 12); ApplyStyle(path, L"VPaste.Secondary");
            path.LineHeight(18); path.TextAlignment(TextAlignment::Center); path.Margin(Thickness{0, 7, 0, 0});
            info.Children().Append(path);
            if (data.GetNamedBoolean(L"batch", false)) {
                const auto count = static_cast<unsigned>(data.GetNamedNumber(L"count", 1));
                auto note = ReaderText(winrt::hstring{FormatLabel(
                    L"{count} files. Batch preview is not supported yet", L"{count}", std::to_wstring(count))}, 13);
                previewLabels.batchNote = note;
                previewLabels.batchCount = count;
                ApplyStyle(note, L"VPaste.Secondary"); note.TextAlignment(TextAlignment::Center);
                note.Margin(Thickness{0, 14, 0, 0}); info.Children().Append(note);
            }
            if (data.GetNamedBoolean(L"missing", false)) {
                auto warning = ReaderText(Text(L"Source file is missing or moved"), 13);
                previewLabels.missingWarning = warning;
                ApplyStyle(warning, L"VPaste.WarningText"); warning.TextAlignment(TextAlignment::Center);
                warning.Margin(Thickness{0, 14, 0, 0}); info.Children().Append(warning);
            }
            ScrollViewer scroll; scroll.Content(info); scroll.HorizontalScrollMode(ScrollMode::Disabled);
            scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto); content.Children().Append(scroll);
        } else {
            StackPanel textContent; textContent.Spacing(12);
            // Match the rich WebView's document insets without changing the
            // outer window geometry or reducing the image/file canvas.
            textContent.Padding(Thickness{24, 22, 24, 22});
            const auto value = data.GetNamedString(L"text", L"");
            auto text = ReaderText(value.empty() ? Text(L"No text to preview") : value);
            if (value.empty()) previewLabels.emptyText = text;
            text.IsTextSelectionEnabled(true);
            textContent.Children().Append(text);
            if (data.GetNamedBoolean(L"truncated", false)) {
                auto truncated = ReaderText(Text(L"Partial preview; copy and paste keep the full text."), 12);
                previewLabels.truncatedNote = truncated;
                textContent.Children().Append(truncated);
            }
            ScrollViewer scroll; scroll.Content(textContent);
            scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
            scroll.HorizontalScrollMode(ScrollMode::Disabled); content.Children().Append(scroll);
            if (!caption.empty()) Grid::SetRow(scroll, 1);
        }
        pending = content; Commit(generation);
    }

    void Receive(JsonObject const &response) {
        const auto operation = response.GetNamedString(L"op", L"");
        if (operation == L"nativeOcrCopy" || operation == L"nativeEditorSave") {
            FormActionResult(operation, response);
            return;
        }
        if (operation == L"nativeOcrModelProgress") {
            if (form && !editorWindow && !retired && response.HasKey(L"data") &&
                response.GetNamedValue(L"data").ValueType() == JsonValueType::Object) {
                UpdateOcrModelProgress(response.GetNamedObject(L"data"));
            }
            return;
        }
        if (operation == L"nativeOcrEngineChanged") {
            if (form && !editorWindow && !retired && response.HasKey(L"data") &&
                response.GetNamedValue(L"data").ValueType() == JsonValueType::Object) {
                UpdateOcrEngine(response.GetNamedObject(L"data"));
            }
            return;
        }
        if (operation == L"nativeOcrHintDismissed") {
            if (form && !editorWindow && !retired) {
                form->hintDismissed = true;
                RefreshOcrUpgradeAppearance();
            }
            return;
        }
        if (operation == L"nativeOcrSwitchLocal") {
            if (form && !editorWindow && !retired && response.HasKey(L"error")) {
                form->switching = false;
                form->sawDownloading = false;
                form->modelStage = L"error";
                form->modelError = response.GetNamedString(L"error", L"");
                RefreshOcrUpgradeAppearance();
            }
            return;
        }
        if (operation == L"nativeOcrCancelDownload" || operation == L"nativeOcrDismissHint") {
            return;
        }
        if (operation == L"nativeReaderFocus" || operation == L"nativeEditorRaise") {
            if (operation == L"nativeEditorRaise" &&
                response.GetNamedObject(L"data").GetNamedNumber(L"generation") != static_cast<double>(committed)) return;
            if (window && IsWindowVisible(window)) { SetForegroundWindow(window); FocusContent(); }
            return;
        }
        const auto data = response.GetNamedObject(L"data");
        const auto generation = static_cast<std::uint64_t>(data.GetNamedNumber(L"generation"));
        if (operation == L"nativeReaderBegin") Begin(generation);
        else if (operation == L"nativeReaderHide") Hide(generation);
        else if (operation == L"nativeReader" || operation == L"nativeEditorOpen") Show(data);
        else if (generation == committed && generation == latest && form) {
            if (operation == L"nativeOcrState") UpdateOcr(data);
            else if (operation == L"nativeOcrImage") SetOcrImage(data, generation);
        }
    }
};

Reader::Reader(Request request, HWND owner, bool editor) : impl_(std::make_shared<Impl>(std::move(request), owner, editor)) {}
Reader::~Reader() = default;
void Reader::Receive(JsonObject const &response) { impl_->Receive(response); }
void Reader::SetAppearance(ElementTheme theme) {
    impl_->theme = theme; impl_->ApplyAppearance();
}
std::uint64_t Reader::Generation() const noexcept { return impl_->committed; }
bool Reader::IsOcrActive() const noexcept { return impl_ && !impl_->editorWindow && !impl_->retired && impl_->form.has_value(); }
bool Reader::HasOcrDraft() const { return impl_->HasOcrDraft(); }
void Reader::CloseOcrDraft(std::function<void()> discardAction) {
    if (!impl_->HasOcrDraft()) return;
    if (GetForegroundWindow() != impl_->window) (void)ActivateWindowFromBackground(impl_->window);
    impl_->CloseForm(std::move(discardAction));
}
std::uintptr_t ReaderWindowHandle() noexcept {
    return reinterpret_cast<std::uintptr_t>(publishedWindow.load(std::memory_order_acquire));
}
LONG ComputeBoundedDecodePixelWidth(LONG naturalWidth, LONG naturalHeight, LONG targetWidth) noexcept {
    constexpr LONG kMaxD3DTextureEdge = 16384;
    LONG desired = std::clamp<LONG>(targetWidth, 1, kMaxD3DTextureEdge);
    if (naturalWidth > 0) {
        // 小图/图标不放大，避免双线性糊化和不必要的显存开销。
        desired = std::min<LONG>(desired, naturalWidth);
    }
    if (naturalWidth > 0 && naturalHeight > 0) {
        // 细长图片若按目标宽解码会导致高度突破 Direct3D 16384 纹理上限，按高度等比限幅。
        const auto projectedHeight = (static_cast<std::int64_t>(desired) * naturalHeight) / naturalWidth;
        if (projectedHeight > kMaxD3DTextureEdge) {
            desired = static_cast<LONG>((static_cast<std::int64_t>(kMaxD3DTextureEdge) * naturalWidth) / naturalHeight);
        }
    }
    return std::max<LONG>(1, desired);
}
bool IsSvgImagePath(std::wstring_view path) noexcept {
    const auto queryPos = path.find_first_of(L"?#");
    const auto clean = queryPos == std::wstring_view::npos ? path : path.substr(0, queryPos);
    auto endsWithInsensitive = [&](std::wstring_view suffix) {
        if (clean.size() < suffix.size()) return false;
        const auto tail = clean.substr(clean.size() - suffix.size());
        return _wcsnicmp(tail.data(), suffix.data(), suffix.size()) == 0;
    };
    return endsWithInsensitive(L".svg") || endsWithInsensitive(L".svgz");
}
#ifdef _DEBUG
FrameworkElement Reader::TestRoot() const { return impl_->root; }
FrameworkElement Reader::TestDiscardDialog() const {
    return impl_->form && impl_->form->discard ? impl_->form->discard.as<FrameworkElement>() : nullptr;
}

winrt::Windows::Foundation::IAsyncAction TestBatch2ReaderControls(std::vector<std::string> &failures) {
    const LanguageScope language;
    UseLanguage(false);
    // 验证图片解码宽度的防放大与 D3D 16384px 安全限制。
    if (ComputeBoundedDecodePixelWidth(32, 32, 600) > 32) {
        failures.push_back("reader_upscaled_small_icon");
    }
    const auto longDecode = ComputeBoundedDecodePixelWidth(200, 8000, 600);
    if ((static_cast<std::int64_t>(longDecode) * 8000) / 200 > 16384) {
        failures.push_back("reader_tall_image_exceeds_texture_limit");
    }
    if (!IsSvgImagePath(L"C:\\icons\\vector.SVG?v=2") || IsSvgImagePath(L"C:\\icons\\raster.png")) {
        failures.push_back("reader_svg_path_detection");
    }

    // 写入临时合法 SVG 并通过 Reader 加载，验证不会因仅使用 BitmapImage 而触发“暂时无法预览此内容”。
    wchar_t tempDir[MAX_PATH]{};
    GetTempPathW(MAX_PATH, tempDir);
    const std::wstring svgPath = std::wstring{tempDir} + L"vpaste_batch2_reader_test.svg";
    const char svgBytes[] = R"(<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="#0078d4"/></svg>)";
    if (const auto handle = CreateFileW(svgPath.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        handle != INVALID_HANDLE_VALUE) {
        DWORD written = 0;
        WriteFile(handle, svgBytes, sizeof(svgBytes) - 1, &written, nullptr);
        CloseHandle(handle);
    }

    std::vector<std::wstring> requests;
    Reader reader([&](auto const &op, auto, auto const &) -> std::uint64_t { requests.emplace_back(op); return requests.size(); });
    auto openSvg = JsonObject::Parse(LR"({"op":"nativeReader","data":{"generation":1,"kind":"image","imageWidth":64,"imageHeight":64,"canOcr":true,"rect":{"x":120,"y":120,"width":400,"height":320},"durationMs":0,"easing":[0.22,1,0.36,1]}})");
    openSvg.GetNamedObject(L"data").Insert(L"imagePath", JsonValue::CreateStringValue(svgPath));
    reader.Receive(openSvg);
    for (int frame = 0; frame < 30 && reader.Generation() == 0; ++frame) co_await NextNativeFrame();

    const auto state = reader.impl_;
    const auto pane = state->displayedImage;
    if (!pane || !pane->image.Source().try_as<Imaging::SvgImageSource>()) {
        failures.push_back("reader_svg_preview_failed");
    } else {
        const auto invoke = [](Button const &button) {
            Automation::Peers::ButtonAutomationPeer(button).GetPattern(Automation::Peers::PatternInterface::Invoke)
                .as<Automation::Provider::IInvokeProvider>().Invoke();
        };
        UseLanguage(true); reader.SetAppearance(ElementTheme::Light);
        co_await NextNativeFrame(); state->root.UpdateLayout();
        const auto toolbar = pane->tools.TransformToVisual(pane->root).TransformPoint({0, 0});
        if (toolbar.Y < pane->viewport.ActualHeight() || pane->tools.ActualHeight() < 32 ||
            toolbar.X < 0 || toolbar.X + pane->tools.ActualWidth() > pane->root.ActualWidth() + 1 ||
            pane->zoomLabel.Text() != L"Fit") failures.push_back("reader_image_tools_layout");
        invoke(pane->zoomReset); co_await NextNativeFrame();
        if (pane->zoomLabel.Text() != L"100%" || std::abs(pane->frame.Width() * pane->PixelScale() - 64) > 0.5)
            failures.push_back("reader_image_actual_size");
        invoke(pane->zoomIn); co_await NextNativeFrame();
        if (pane->zoomLabel.Text() != L"120%") failures.push_back("reader_image_zoom_in");
        invoke(pane->zoomOut); co_await NextNativeFrame();
        invoke(pane->zoomReset); co_await NextNativeFrame();
        if (pane->zoomLabel.Text() != L"Fit" || pane->zoom) failures.push_back("reader_image_fit_reset");
        pane->focusInside = true; pane->SetToolsOpacity(true);
        if (!HighContrastEnabled() && (pane->tools.Opacity() != 1 || !pane->tools.OpacityTransition() ||
            pane->tools.OpacityTransition().Duration() != std::chrono::milliseconds(150)))
            failures.push_back("reader_image_tools_fade");
        pane->focusInside = false; pane->SetToolsOpacity(false);
        if (pane->tools.OpacityTransition()) failures.push_back("reader_image_tools_reduced_motion");
        pane->SetTheme(true, true, true);
        if (pane->tools.Opacity() != 1 || !pane->tools.Background().try_as<SolidColorBrush>())
            failures.push_back("reader_image_tools_high_contrast");
        state->ApplyAppearance();
        invoke(pane->copy); co_await NextNativeFrame();
        const auto result = JsonObject::Parse(LR"({"op":"nativeOcrCopy","data":{"generation":1}})");
        const auto id = state->previewCopyRequest;
        result.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(id)));
        reader.Receive(result);
        if (!id || requests[id - 1] != L"nativeReaderCopy" || pane->copyContent.label.Text() != L"Copied" ||
            pane->copyContent.icon.Glyph() != L"\uE73E" || pane->error.IsOpen()) failures.push_back("reader_copy_check_feedback");
        const auto expiry = std::chrono::steady_clock::now() + std::chrono::seconds(2);
        while (state->copyConfirmed && std::chrono::steady_clock::now() < expiry) co_await NextNativeFrame();
        if (pane->copyContent.label.Text() != L"Copy") failures.push_back("reader_copy_feedback_did_not_expire");
        invoke(pane->ocr); co_await NextNativeFrame();
        if (std::find(requests.begin(), requests.end(), L"nativeReaderImageText") == requests.end())
            failures.push_back("reader_image_ocr_command");
    }

    // 验证 SetAppearance(Dark <-> Light) 后无需等待下一个布局帧就能同步刷新 DWM 暗色标题栏标志。
    UseLanguage(false); reader.SetAppearance(ElementTheme::Dark);
    co_await NextNativeFrame();
    reader.SetAppearance(ElementTheme::Light);
    BOOL lightModeDarkAttr = TRUE;
    if (!state->window || FAILED(DwmGetWindowAttribute(state->window, DWMWA_USE_IMMERSIVE_DARK_MODE, &lightModeDarkAttr, sizeof(lightModeDarkAttr))) || lightModeDarkAttr) {
        failures.push_back("reader_theme_dwm_sync_stale_to_light");
    }
    reader.SetAppearance(ElementTheme::Dark);
    BOOL darkAttr = FALSE;
    if (!state->window || FAILED(DwmGetWindowAttribute(state->window, DWMWA_USE_IMMERSIVE_DARK_MODE, &darkAttr, sizeof(darkAttr))) || !darkAttr) {
        failures.push_back("reader_theme_dwm_sync_stale");
    }
    const auto toggle = Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(state->pin)
        .GetPattern(Automation::Peers::PatternInterface::Toggle).as<Automation::Provider::IToggleProvider>();
    toggle.Toggle(); co_await NextNativeFrame();
    if (!state->pin.IsChecked().Value() || state->pin.Content().as<FontIcon>().Glyph() != L"\uE842" ||
        (!HighContrastEnabled() && state->pin.Background().as<SolidColorBrush>().Color().A == 0))
        failures.push_back("reader_pin_checked_appearance");
    state->testAnimations = true;
    auto replacement = JsonObject::Parse(LR"({"op":"nativeReader","data":{"generation":2,"kind":"text","text":"Next card","rect":{"x":120,"y":120,"width":400,"height":320},"durationMs":240,"easing":[0.22,1,0.36,1]}})");
    reader.Receive(replacement);
    for (int frame = 0; frame < 12 && state->outgoing && !state->contentEnterOffset; ++frame) co_await NextNativeFrame();
    if (NativeAnimationsEnabled() && (!state->contentEnterOffset || !state->contentExitOffset ||
        !state->outgoing || state->outgoing.IsHitTestVisible())) failures.push_back("reader_crossfade_enter_exit_offset");
    state->testAnimations = false;
    replacement.GetNamedObject(L"data").Insert(L"generation", JsonValue::CreateNumberValue(3));
    reader.Receive(replacement);
    if (state->outgoing || state->contentEnterOffset || state->displayed.Opacity() != 1)
        failures.push_back("reader_reduced_motion_left_outgoing_content");

    reader.Receive(JsonObject::Parse(LR"({"op":"nativeReader","data":{"generation":4,"kind":"ocr","rect":{"x":120,"y":120,"width":640,"height":420},"durationMs":0,"easing":[0.22,1,0.36,1]}})"));
    reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":4,"record":{"status":"complete","text":"Synthetic OCR result","error":null}}})"));
    co_await NextNativeFrame();
    Automation::Peers::ButtonAutomationPeer(state->form->primary).GetPattern(Automation::Peers::PatternInterface::Invoke)
        .as<Automation::Provider::IInvokeProvider>().Invoke();
    co_await NextNativeFrame();
    const auto ocrResult = JsonObject::Parse(LR"({"op":"nativeOcrCopy","data":{"generation":4}})");
    const auto ocrRequest = state->form->copyAll;
    ocrResult.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(ocrRequest)));
    reader.Receive(ocrResult);
    if (!ocrRequest || requests[ocrRequest - 1] != L"nativeOcrCopy" || state->form->copyContent.label.Text() != L"已复制" ||
        !state->form->primary.IsEnabled() || state->form->copyError.IsOpen()) failures.push_back("reader_ocr_copy_check_feedback");
    DeleteFileW(svgPath.c_str());
}

winrt::Windows::Foundation::IAsyncAction TestReaderControls(std::uint32_t &stage) {
    const LanguageScope language;
    UseLanguage(false);
    using namespace Automation;
    std::vector<std::pair<std::wstring, std::uint64_t>> events;
    winrt::hstring sentText;
    std::size_t writeRequest = 0;
    auto request = [&](auto const &operation, auto generation, auto const &document) {
        events.emplace_back(operation, generation);
        if (operation == L"nativeEditorSave" || operation == L"nativeOcrCopy") {
            sentText = document; writeRequest = events.size();
        }
        return events.size();
    };
    Reader reader(request);
    const auto state = reader.impl_;
    auto message = [](wchar_t const *operation, std::uint64_t generation) {
        JsonObject response, data;
        response.Insert(L"op", JsonValue::CreateStringValue(operation));
        data.Insert(L"generation", JsonValue::CreateNumberValue(static_cast<double>(generation)));
        response.Insert(L"data", data); return response;
    };
    auto text = [&](std::uint64_t generation, wchar_t const *value) {
        auto response = message(L"nativeReader", generation);
        auto data = response.GetNamedObject(L"data");
        data.Insert(L"kind", JsonValue::CreateStringValue(L"text"));
        data.Insert(L"text", JsonValue::CreateStringValue(value));
        data.Insert(L"rect", JsonObject::Parse(LR"({"x":100,"y":100,"width":600,"height":360})"));
        data.Insert(L"durationMs", JsonValue::CreateNumberValue(0));
        data.Insert(L"easing", JsonArray::Parse(L"[0.22,1,0.36,1]"));
        return response;
    };
    stage = 117;
    winrt::check_hresult(!state->window ? S_OK : E_FAIL);
    reader.Receive(text(1, L"可选择的原生文本 / Native selectable text"));
    co_await NextNativeFrame();
    const auto handle = state->window;
    winrt::check_hresult(IsWindowVisible(handle) && ReaderWindowHandle() == reinterpret_cast<std::uintptr_t>(handle) &&
        state->committed == 1 && state->body.Children().Size() == 1 ? S_OK : E_FAIL);
    const auto selected = state->displayed.as<Grid>().Children().GetAt(0).as<ScrollViewer>()
        .Content().as<StackPanel>().Children().GetAt(0).as<TextBlock>();
    winrt::check_hresult(selected.IsTextSelectionEnabled() ? S_OK : E_FAIL);
    selected.SelectAll();
    winrt::check_hresult(selected.SelectedText() == selected.Text() ? S_OK : E_FAIL);
    std::wstring longText;
    for (int line = 0; line < 120; ++line) longText += L"New selection\n";
    reader.Receive(text(3, longText.c_str())); co_await NextNativeFrame();
    reader.Receive(text(1, L"Old selection"));
    winrt::check_hresult(state->window == handle && state->committed == 3 ? S_OK : E_FAIL);

    stage = 118;
    const auto key = [&](unsigned value, bool repeated = false, bool control = false, bool shift = false,
        bool alt = false, bool composing = false) { return state->HandleKey(value, repeated, control, shift, alt, composing); };
    events.clear();
    winrt::check_hresult(key(VK_SPACE, true) && events.empty() && key(VK_ESCAPE) &&
        events.back().first == L"nativeReaderClose" && events.back().second == 3 ? S_OK : E_FAIL);
    winrt::check_hresult(key(VK_LEFT) && events.back().first == L"readerPrevious" &&
        key(VK_TAB, false, false, true) && events.back().first == L"readerPrevious" &&
        key(VK_TAB, false, true) && events.back().first == L"readerNextCategory" ? S_OK : E_FAIL);
    const auto count = events.size();
    winrt::check_hresult(!key(VK_SPACE, false, false, false, false, true) &&
        !key(VK_RIGHT, false, false, false, true) && !key('C', false, true) &&
        events.size() == count ? S_OK : E_FAIL);
    stage = 1181;
    const auto caption = state->root.Children().GetAt(0).try_as<Grid>();
    winrt::check_hresult(caption && caption.BorderThickness().Bottom == 1 &&
        caption.BorderBrush().as<SolidColorBrush>().Color().A == 0 ? S_OK : E_FAIL);
    stage = 11811;
    state->root.UpdateLayout();
    const auto textScroll = state->displayed.as<Grid>().Children().GetAt(0).as<ScrollViewer>();
    const auto inset = textScroll.Content().as<StackPanel>().Children().GetAt(0).as<TextBlock>()
        .TransformToVisual(textScroll).TransformPoint({0, 0});
    const auto belowCaption = [&](FrameworkElement const &element, FrameworkElement const &root, double gap) {
        const auto top = element.TransformToVisual(root).TransformPoint({0, 0}).Y;
        const auto header = root.as<Grid>().Children().GetAt(0).as<Grid>();
        return std::abs(top - header.ActualHeight() - gap) < 1;
    };
    winrt::check_hresult(belowCaption(state->body, state->root, 8) &&
        inset.X >= 23 && inset.Y >= 21 ? S_OK : E_FAIL);
    const auto toolbarKey = [&](unsigned value, FrameworkElement const &origin) {
        // Route through the same reader handler as root.PreviewKeyDown. A
        // glyph origin must retain the containing native button's ownership.
        return state->HandleKey(value, false, false, false, false, false, origin);
    };
    const auto pinGlyph = state->pin.Content().as<FontIcon>();
    const auto closeGlyph = state->windowClose.Content().as<FontIcon>();
    winrt::check_hresult(state->root.Children().Size() == 2 && state->formTitle.Text() == Text(L"Preview") &&
        state->windowClose.Visibility() == Visibility::Visible && state->windowClose.IsEnabled() &&
        state->windowClose.ActualWidth() == CompactActionSize && state->windowClose.ActualHeight() == CompactActionSize &&
        closeGlyph.Glyph() == L"\uE8BB" && state->body.Background() &&
        state->captionIcon.Visibility() == Visibility::Collapsed &&
        state->pin.ActualWidth() == CompactActionSize && state->pin.ActualHeight() == CompactActionSize &&
        pinGlyph.Glyph() == L"\uE718" ? S_OK : E_FAIL);
    for (auto const &origin : std::array<FrameworkElement, 4>{state->pin, pinGlyph, state->windowClose, closeGlyph}) {
        for (auto value : {VK_SPACE, VK_TAB, VK_LEFT, VK_RIGHT, VK_RETURN}) {
            winrt::check_hresult(!toolbarKey(value, origin) && events.size() == count ? S_OK : E_FAIL);
        }
    }
    winrt::check_hresult(!state->HandleKey(VK_TAB, false, true, true, false, false, state->pin) &&
        events.size() == count ? S_OK : E_FAIL);
    winrt::check_hresult(toolbarKey(VK_ESCAPE, state->pin.Content().as<FrameworkElement>()) &&
        events.size() == count + 1 && events.back().first == L"nativeReaderClose" ? S_OK : E_FAIL);
    winrt::check_hresult(toolbarKey(VK_LEFT, state->displayed) && events.back().first == L"readerPrevious" &&
        toolbarKey(VK_TAB, state->displayed) && events.back().first == L"readerNext" &&
        toolbarKey(VK_SPACE, state->displayed) && events.back().first == L"nativeReaderClose" ? S_OK : E_FAIL);
    // Toggle peer invokes the same Click handler as the real native control.
    const auto toggle = Peers::FrameworkElementAutomationPeer::CreatePeerForElement(state->pin)
        .GetPattern(Peers::PatternInterface::Toggle).as<Provider::IToggleProvider>();
    toggle.Toggle();
    co_await NextNativeFrame();
    winrt::check_hresult(events.back().first == L"nativeReaderPin" && pinGlyph.Glyph() == L"\uE842" ? S_OK : E_FAIL);
    toggle.Toggle();
    co_await NextNativeFrame();
    winrt::check_hresult(events.back().first == L"nativeReaderUnpin" && pinGlyph.Glyph() == L"\uE718" ? S_OK : E_FAIL);

    stage = 1182;
    const auto contentFocus = state->root.Children().GetAt(1).try_as<ContentControl>();
    winrt::check_hresult(contentFocus && contentFocus.Content() == state->body &&
        contentFocus.IsTabStop() && !contentFocus.try_as<Primitives::ButtonBase>() ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderFocus", 3));
    co_await NextNativeFrame();
    if (GetForegroundWindow() == handle) {
        winrt::check_hresult(Input::FocusManager::GetFocusedElement(state->root.XamlRoot()) == contentFocus ? S_OK : E_FAIL);
    } else {
        std::fprintf(stderr, "WinUI reader focus target: physical foreground assertion skipped\n");
    }
    winrt::check_hresult(toolbarKey(VK_RIGHT, contentFocus) && events.back().first == L"readerNext" ? S_OK : E_FAIL);
    stage = 11821;
    const auto closePosition = state->windowClose.TransformToVisual(state->root).TransformPoint({0, 0});
    winrt::check_hresult(textScroll.ScrollableHeight() > 80 && textScroll.ChangeView(nullptr, 80.0, nullptr, true) ? S_OK : E_FAIL);
    for (int frame = 0; frame < 10 && textScroll.VerticalOffset() < 79; ++frame) co_await NextNativeFrame();
    winrt::check_hresult(textScroll.VerticalOffset() >= 79 &&
        state->windowClose.TransformToVisual(state->root).TransformPoint({0, 0}) == closePosition ? S_OK : E_FAIL);
    const auto beforeClose = events.size();
    Peers::FrameworkElementAutomationPeer::CreatePeerForElement(state->windowClose)
        .GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
    co_await NextNativeFrame();
    winrt::check_hresult(events.size() == beforeClose + 1 &&
        events.back() == std::pair<std::wstring, std::uint64_t>{L"nativeReaderClose", 3} ? S_OK : E_FAIL);

    stage = 119;
    UseLanguage(true); reader.SetAppearance(ElementTheme::Dark); co_await NextNativeFrame();
    const auto dark = state->root.Background().as<SolidColorBrush>().Color();
    UseLanguage(false); reader.SetAppearance(ElementTheme::Light); co_await NextNativeFrame();
    const auto light = state->root.Background().as<SolidColorBrush>().Color();
    DWORD systemBackdrop{};
    const bool contrast = HighContrastEnabled();
    const bool supported = SUCCEEDED(DwmGetWindowAttribute(handle, ReaderBackdropAttribute, &systemBackdrop, sizeof(systemBackdrop))) &&
        winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController::IsSupported();
    winrt::check_hresult(systemBackdrop == 0 && (supported && !contrast
            ? dark.A == 0 && light.A == 0 && state->source.SystemBackdrop()
            : dark.A == 255 && light.A == 255 && (contrast || dark.R < light.R)) ? S_OK : E_FAIL);
    if (state->systemCorners) {
        RECT frame{}; POINT origin{};
        winrt::check_bool(GetWindowRect(handle, &frame) && ClientToScreen(handle, &origin));
        winrt::check_hresult(origin.x == frame.left + 1 && origin.y == frame.top + 1 ? S_OK : E_FAIL);
    }
    winrt::check_hresult(state->body.Background() && state->body.BorderThickness() == UniformThickness(1) &&
        state->body.CornerRadius() == UniformRadius(8) && state->root.Padding() == UniformThickness(0) ? S_OK : E_FAIL);
    state->target = {120, 110, 720, 510}; state->durationMs = 240;
    state->MoveToTarget(false);
    RECT actual{}; winrt::check_bool(GetWindowRect(handle, &actual));
    winrt::check_hresult(EqualRect(&actual, &state->target) && !state->Moving() ? S_OK : E_FAIL);

    stage = 1191;
    RECT changedDpi{140, 120, 840, 620};
    SendMessageW(handle, WM_DPICHANGED, MAKEWPARAM(144, 144), reinterpret_cast<LPARAM>(&changedDpi));
    winrt::check_bool(GetWindowRect(handle, &actual));
    const auto expectedDpiBounds = FitToMonitorWorkArea(changedDpi);
    winrt::check_hresult(EqualRect(&actual, &expectedDpiBounds) && EqualRect(&state->target, &actual) ? S_OK : E_FAIL);
    state->MoveToTarget(false);
    winrt::check_bool(GetWindowRect(handle, &actual));
    winrt::check_hresult(EqualRect(&actual, &expectedDpiBounds) ? S_OK : E_FAIL);
    state->placing = true;
    RECT inFlight{200, 180, 600, 480};
    SendMessageW(handle, WM_DPICHANGED, MAKEWPARAM(144, 144), reinterpret_cast<LPARAM>(&inFlight));
    state->placing = false;
    winrt::check_bool(GetWindowRect(handle, &actual));
    winrt::check_hresult(EqualRect(&actual, &expectedDpiBounds) && EqualRect(&state->target, &actual) ? S_OK : E_FAIL);
    stage = 1192;
    winrt::check_bool(SetWindowPos(handle, nullptr, -30000, -30000, 0, 0,
        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE));
    SendMessageW(handle, WM_DISPLAYCHANGE, 0, 0);
    winrt::check_bool(GetWindowRect(handle, &actual));
    const auto displayBounds = FitToMonitorWorkArea(actual);
    winrt::check_hresult(EqualRect(&actual, &displayBounds) && EqualRect(&actual, &state->target) &&
        !state->Moving() ? S_OK : E_FAIL);

    stage = 120;
    auto files = text(4, L""); auto filesData = files.GetNamedObject(L"data");
    filesData.Insert(L"kind", JsonValue::CreateStringValue(L"files"));
    filesData.Insert(L"caption", JsonValue::CreateStringValue(L"report.zip"));
    filesData.Insert(L"count", JsonValue::CreateNumberValue(2));
    filesData.Insert(L"batch", JsonValue::CreateBooleanValue(true));
    filesData.Insert(L"missing", JsonValue::CreateBooleanValue(true));
    filesData.Insert(L"file", JsonObject::Parse(LR"({"path":".../documents/report.zip","label":"2 个文件","multiple":true,"light":{"name":"zip-light","asset":"zip"},"dark":{"name":"zip-dark","asset":"zip"}})"));
    reader.Receive(files); co_await NextNativeFrame();
    state->root.UpdateLayout();
    const auto fileInfo = state->displayed.as<Grid>().Children().GetAt(0).as<ScrollViewer>().Content().as<StackPanel>();
    const auto fileIcon = fileInfo.Children().GetAt(0).as<Grid>();
    winrt::check_hresult(fileInfo.Children().Size() == 5 &&
        fileIcon.Width() == 104 && belowCaption(state->body, state->root, 8) &&
        fileInfo.Children().GetAt(1).as<TextBlock>().Text() == L"report.zip" &&
        fileInfo.Children().GetAt(2).as<TextBlock>().Text() == L".../documents/report.zip" &&
        fileInfo.Children().GetAt(3).as<TextBlock>().Text() == L"共 2 个文件，暂不支持批量文件预览" &&
        fileInfo.Children().GetAt(4).as<TextBlock>().Text() == L"源文件不存在或已移动" ? S_OK : E_FAIL);
    stage = 1201;
    const auto awaitFileTheme = [&](ElementTheme theme, wchar_t const *icon) -> winrt::Windows::Foundation::IAsyncAction {
        reader.SetAppearance(theme);
        const auto deadline = std::chrono::steady_clock::now() + std::chrono::seconds(2);
        const auto ready = [&] {
            return fileIcon.IsLoaded() && fileIcon.ActualTheme() == theme &&
                winrt::unbox_value<winrt::hstring>(fileIcon.Tag()) == icon;
        };
        while (!ready() && std::chrono::steady_clock::now() < deadline) co_await NextNativeFrame();
        if (!ready()) std::fprintf(stderr, "WinUI reader file theme: target=%d actual=%d tag=%ls loaded=%d\n",
            static_cast<int>(theme), static_cast<int>(fileIcon.ActualTheme()),
            winrt::unbox_value<winrt::hstring>(fileIcon.Tag()).c_str(), fileIcon.IsLoaded());
        winrt::check_hresult(ready() ? S_OK : E_FAIL);
    };
    co_await awaitFileTheme(ElementTheme::Dark, L"zip-dark");
    co_await awaitFileTheme(ElementTheme::Light, L"zip-light");
    stage = 1202;
    auto missing = text(5, L""); auto missingData = missing.GetNamedObject(L"data");
    missingData.Insert(L"kind", JsonValue::CreateStringValue(L"image"));
    missingData.Insert(L"imagePath", JsonValue::CreateStringValue(L"Z:\\vpaste-missing-synthetic-image.png"));
    reader.Receive(missing);
    for (int frame = 0; frame < 180 && state->committed != 5; ++frame) co_await NextNativeFrame();
    winrt::check_hresult(state->committed == 5 && state->body.Children().Size() == 1 &&
        !state->pending && !state->loadTimeout.IsEnabled() ? S_OK : E_FAIL);
    auto released = winrt::make_weak(state->displayed);
    reader.Receive(message(L"nativeReaderHide", 6)); co_await NextNativeFrame();
    winrt::check_hresult(!IsWindowVisible(handle) && state->body.Children().Size() == 0 &&
        !state->displayed && !released.get() ? S_OK : E_FAIL);
    reader.Receive(text(5, L"Late reply")); reader.Receive(text(6, L"Retired reply"));
    winrt::check_hresult(!IsWindowVisible(handle) && state->committed == 0 ? S_OK : E_FAIL);
    reader.Receive(text(7, L"Reopened")); co_await NextNativeFrame();
    reader.Receive(message(L"nativeReaderHide", 6));
    winrt::check_hresult(IsWindowVisible(handle) && state->committed == 7 && state->window == handle ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderBegin", 9));
    reader.Receive(text(7, L"Superseded")); state->ImageError(7);
    winrt::check_hresult(state->committed == 7 && state->latest == 9 && !state->pin.IsEnabled() ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderHide", 10));

    stage = 121;
    winrt::check_hresult(LocalAssetUri(LR"(\\?\UNC\fixture.invalid\sample #.png)").AbsoluteUri() ==
        LocalAssetUri(LR"(\\fixture.invalid\sample #.png)").AbsoluteUri() ? S_OK : E_FAIL);
    struct ImageFixture {
        std::wstring path;
        ~ImageFixture() { if (!path.empty()) DeleteFileW(path.c_str()); }
    } fixture;
    wchar_t temporary[MAX_PATH]{}; winrt::check_bool(GetTempPathW(MAX_PATH, temporary) > 0);
    GUID id{}; winrt::check_hresult(CoCreateGuid(&id));
    fixture.path = std::wstring{temporary} + L"vpaste-reader-" + std::to_wstring(id.Data1) + L"-图片 #100%.bmp";
    {
        winrt::handle file{CreateFileW(fixture.path.c_str(), GENERIC_WRITE, FILE_SHARE_READ,
            nullptr, CREATE_NEW, FILE_ATTRIBUTE_TEMPORARY, nullptr)};
        winrt::check_bool(static_cast<bool>(file));
        const BITMAPFILEHEADER header{0x4D42, 70, 0, 0, 54};
        const BITMAPINFOHEADER bitmap{40, 2, 2, 1, 24, BI_RGB, 16, 0, 0, 0, 0};
        const std::uint8_t pixels[16]{255, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255, 255, 255, 255, 0, 0};
        const auto write = [&](void const *bytes, DWORD size) {
            DWORD written = 0; winrt::check_bool(WriteFile(file.get(), bytes, size, &written, nullptr));
            winrt::check_hresult(written == size ? S_OK : E_FAIL);
        };
        write(&header, sizeof(header)); write(&bitmap, sizeof(bitmap)); write(pixels, sizeof(pixels));
    }
    auto image = text(11, L""); auto imageData = image.GetNamedObject(L"data");
    imageData.Insert(L"kind", JsonValue::CreateStringValue(L"image"));
    imageData.Insert(L"imagePath", JsonValue::CreateStringValue(LR"(\\?\)" + fixture.path));
    imageData.Insert(L"caption", JsonValue::CreateStringValue(L"图片 #100%.bmp"));
    imageData.Insert(L"detail", JsonValue::CreateStringValue(fixture.path));
    reader.Receive(image);
    for (int frame = 0; frame < 180 && state->committed != 11; ++frame) co_await NextNativeFrame();
    winrt::check_hresult(state->committed == 11 && state->window == handle &&
        state->displayed.as<Grid>().Children().GetAt(0).as<StackPanel>().Children().GetAt(0).as<TextBlock>().Text() == L"图片 #100%.bmp" &&
        state->displayedImage && state->displayedImage->image.Source() ? S_OK : E_FAIL);
    co_await NextNativeFrame();
    const auto &pane = state->displayedImage;
    winrt::check_hresult(belowCaption(state->body, state->root, 8) &&
        std::abs(pane->frame.Width() - 2) < 0.01 &&
        std::abs(pane->frame.Height() - 2) < 0.01 && pane->matte ? S_OK : E_FAIL);
    // A large image needs repeated tiles, not a centered 256-DIP patch. Verify
    // pixels across tile boundaries, separately from the image's own alpha.
    for (const auto appearance : {ElementTheme::Light, ElementTheme::Dark}) {
        reader.SetAppearance(appearance);
        auto matte = ReaderTransparencyMatte(); matte.Width(560); matte.Height(96);
        state->body.Children().Append(matte);
        for (int frame = 0; frame < 6; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(HighContrastEnabled() || matte.Children().Size() == 3 ? S_OK : E_FAIL);
        if (!HighContrastEnabled()) {
            Imaging::RenderTargetBitmap bitmap; co_await bitmap.RenderAsync(matte, 560, 96);
            const auto buffer = co_await bitmap.GetPixelsAsync();
            winrt::com_array<std::uint8_t> pixels(buffer.Length());
            winrt::Windows::Storage::Streams::DataReader::FromBuffer(buffer).ReadBytes(pixels);
            winrt::check_hresult(bitmap.PixelWidth() == 560 && bitmap.PixelHeight() == 96 ? S_OK : E_FAIL);
            // Fractional layout can antialias one edge into two adjacent color
            // changes. Count light/dark crossings, not those intermediate shades.
            const auto midpoint = appearance == ElementTheme::Dark ? 70 : 229;
            int transitions = 0;
            for (int x = 1; x < 560; ++x)
                if ((pixels[(12 * 560 + x) * 4] > midpoint) != (pixels[(12 * 560 + x - 1) * 4] > midpoint)) ++transitions;
            std::fprintf(stderr, "WinUI reader matte: theme=%d transitions=%d logical=%.1fx%.1f pixels=%dx%d scale=%.3f\n",
                static_cast<int>(appearance), transitions, matte.ActualWidth(), matte.ActualHeight(),
                bitmap.PixelWidth(), bitmap.PixelHeight(), matte.XamlRoot().RasterizationScale());
            winrt::check_hresult(transitions >= 68 && transitions <= 71 ? S_OK : E_FAIL);
        }
        state->body.Children().RemoveAtEnd();
    }
    auto decoded = winrt::make_weak(state->displayed);
    reader.Receive(message(L"nativeReaderHide", 12)); co_await NextNativeFrame();
    winrt::check_hresult(!decoded.get() && state->body.Children().Size() == 0 ? S_OK : E_FAIL);

    stage = 122;
    imageData.Insert(L"generation", JsonValue::CreateNumberValue(13));
    reader.Receive(image); reader.Receive(text(15, L"Newer text replaces pending image"));
    for (int frame = 0; frame < 3; ++frame) co_await NextNativeFrame();
    state->ImageError(13);
    winrt::check_hresult(state->committed == 15 && state->body.Children().Size() == 1 &&
        state->displayed.as<Grid>().Children().GetAt(0).try_as<ScrollViewer>() ? S_OK : E_FAIL);
    // A new rectangle starts from the actual current rectangle; reduced motion
    // commits the target synchronously even if an animation was in progress.
    state->target = {180, 120, 880, 570}; state->durationMs = 240;
    state->MoveToTarget(true);
    state->target = {140, 110, 740, 510}; state->MoveToTarget(true);
    winrt::check_bool(GetWindowRect(handle, &actual));
    winrt::check_hresult(EqualRect(&state->from, &actual) ? S_OK : E_FAIL);
    state->MoveToTarget(false); winrt::check_bool(GetWindowRect(handle, &actual));
    winrt::check_hresult(EqualRect(&state->target, &actual) && !state->Moving() ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderHide", 16));

    stage = 123;
    // A hidden owner invalidates even a successfully prepared hover result.
    state->owner = handle;
    auto hover = text(17, L"Must not open over another app");
    hover.GetNamedObject(L"data").Insert(L"hover", JsonValue::CreateBooleanValue(true));
    reader.Receive(hover); co_await NextNativeFrame();
    winrt::check_hresult(!IsWindowVisible(handle) && state->retired && state->committed == 0 &&
        events.back().first == L"nativeReaderCancelled" && events.back().second == 17 ? S_OK : E_FAIL);
    state->owner = nullptr;

    stage = 124;
    reader.Receive(text(19, L"Reader activation follows the shared focus policy"));
    SendMessageW(handle, WM_ACTIVATE, WA_INACTIVE, 0);
    winrt::check_hresult(events.back().first == L"nativeReaderBlur" &&
        events.back().second == 19 ? S_OK : E_FAIL);
    state->target = {200, 180, 800, 580}; state->durationMs = 240;
    state->MoveToTarget(true); reader.Receive(message(L"nativeReaderBegin", 21));
    winrt::check_hresult(state->Moving() && state->latest == 21 && IsWindowVisible(handle) ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderHide", 22));

    stage = 1242;
    reader.Receive(text(24, L"Visible content remains until its replacement is ready"));
    co_await NextNativeFrame();
    const auto oldContent = state->displayed;
    auto replacement = text(26, L"Continuous next content");
    replacement.GetNamedObject(L"data").Insert(L"durationMs", JsonValue::CreateNumberValue(240));
    replacement.GetNamedObject(L"data").Insert(L"rect", JsonObject::Parse(LR"({"x":160,"y":120,"width":640,"height":400})"));
    reader.Receive(replacement);
    winrt::check_hresult(state->window == handle && IsWindowVisible(handle) &&
        state->displayed && state->body.Children().Size() >= 1 && state->body.Children().Size() <= 2 ? S_OK : E_FAIL);
    if (NativeAnimationsEnabled()) winrt::check_hresult(state->outgoing == oldContent && !oldContent.IsHitTestVisible() ? S_OK : E_FAIL);
    bool displacementStarted = false;
    for (int frame = 0; frame < 90 && state->outgoing; ++frame) {
        co_await NextNativeFrame();
        displacementStarted = displacementStarted || (state->contentEnterOffset && state->contentExitOffset);
        winrt::check_hresult(IsWindowVisible(handle) && state->body.Children().Size() >= 1 &&
            state->body.Children().Size() <= 2 ? S_OK : E_FAIL);
    }
    winrt::check_hresult(!state->outgoing && state->body.Children().Size() == 1 && state->displayed.Opacity() == 1 &&
        state->displayed.Translation().y == 0 && (displacementStarted || !NativeAnimationsEnabled()) ? S_OK : E_FAIL);
    const auto accepted = state->displayed;
    reader.Receive(message(L"nativeReaderBegin", 27)); co_await NextNativeFrame();
    winrt::check_hresult(state->displayed == accepted && accepted.Opacity() == 1 && IsWindowVisible(handle) ? S_OK : E_FAIL);
    reader.Receive(text(28, L"Reduced motion settles immediately"));
    winrt::check_bool(GetWindowRect(handle, &actual));
    winrt::check_hresult(!state->outgoing && state->body.Children().Size() == 1 &&
        state->displayed.Opacity() == 1 && !state->Moving() &&
        EqualRect(&state->target, &actual) ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderHide", 28));

    stage = 1243;
    // Renderer handoff must animate the outer rectangle, not just fade a new
    // HWND at its final size. Sample actual OS bounds while frames advance.
    const auto shared = CreateWindowExW(WS_EX_TOOLWINDOW, L"STATIC", L"Preview handoff fixture",
        WS_POPUP, 120, 90, 880, 600, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
    winrt::check_bool(shared != nullptr);
    struct SharedFixture { HWND window; ~SharedFixture() { DestroyWindow(window); } } sharedFixture{shared};
    ShowWindow(shared, SW_SHOWNOACTIVATE);
    RECT sharedBounds{}; winrt::check_bool(GetWindowRect(shared, &sharedBounds));
    auto handoff = text(29, L"Native preview inherits the visible shared rectangle");
    handoff.GetNamedObject(L"data").Insert(L"handoffWindow", JsonValue::CreateNumberValue(
        static_cast<double>(reinterpret_cast<std::uintptr_t>(shared))));
    handoff.GetNamedObject(L"data").Insert(L"durationMs", JsonValue::CreateNumberValue(240));
    reader.Receive(handoff); winrt::check_bool(GetWindowRect(handle, &actual));
    const bool animatedHandoff = NativeAnimationsEnabled();
    winrt::check_hresult((animatedHandoff ? EqualRect(&actual, &sharedBounds) && state->Moving()
        : EqualRect(&actual, &state->target)) ? S_OK : E_FAIL);
    bool intermediate = false;
    for (int frame = 0; frame < 90 && state->Moving(); ++frame) {
        co_await NextNativeFrame(); winrt::check_bool(GetWindowRect(handle, &actual));
        intermediate = intermediate || (!EqualRect(&actual, &sharedBounds) && !EqualRect(&actual, &state->target));
        winrt::check_hresult(IsWindowVisible(handle) ? S_OK : E_FAIL);
    }
    winrt::check_bool(GetWindowRect(handle, &actual));
    winrt::check_hresult(EqualRect(&actual, &state->target) && (!animatedHandoff || intermediate) ? S_OK : E_FAIL);
    if (animatedHandoff && state->movementFrames.size() > 1) {
        double maximum = 0;
        for (std::size_t i = 1; i < state->movementFrames.size(); ++i)
            maximum = std::max(maximum, std::chrono::duration<double, std::milli>(
                state->movementFrames[i] - state->movementFrames[i - 1]).count());
        const auto span = std::chrono::duration<double, std::milli>(
            state->movementFrames.back() - state->movementFrames.front()).count();
        std::fprintf(stderr, "WinUI reader resize cadence: frames=%zu mean=%.2fms max=%.2fms\n",
            state->movementFrames.size(), span / (state->movementFrames.size() - 1), maximum);
    }
    reader.Receive(message(L"nativeReaderHide", 29)); ShowWindow(shared, SW_HIDE);

    stage = 1241;
    const auto started = std::chrono::steady_clock::now();
    RecordNativeResources("reader-before");
    for (std::uint64_t cycle = 0; cycle < 20; ++cycle) {
        const auto generation = 30 + cycle * 4;
        reader.Receive(text(generation, L"Repeated native reader lifecycle"));
        co_await NextNativeFrame();
        auto textContent = winrt::make_weak(state->displayed);
        imageData.Insert(L"generation", JsonValue::CreateNumberValue(static_cast<double>(generation + 1)));
        reader.Receive(image);
        for (int frame = 0; frame < 180 && state->committed != generation + 1; ++frame) co_await NextNativeFrame();
        for (int frame = 0; frame < 90 && state->outgoing; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(state->committed == generation + 1 && !textContent.get() ? S_OK : E_FAIL);
        auto imageContent = winrt::make_weak(state->displayed);
        reader.Receive(message(L"nativeReaderHide", generation + 2));
        co_await NextNativeFrame();
        winrt::check_hresult(!imageContent.get() && !state->pending && !state->displayed &&
            !state->Moving() && !state->loadTimeout.IsEnabled() &&
            state->window == handle && !IsWindowVisible(handle) ? S_OK : E_FAIL);
    }
    RecordNativeResources("reader-after-20-text-image-hide");
    std::printf("WinUI reader 20 text/image/hide cycles: %.2f ms including decode/render waits\n",
        std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - started).count());

    stage = 1244;
    reader.Receive(text(200, L"Accepted geometry continues while the next image decodes"));
    co_await NextNativeFrame();
    const auto acceptedTarget = state->target;
    const auto acceptedContent = state->displayed;
    imageData.Insert(L"generation", JsonValue::CreateNumberValue(201));
    imageData.Insert(L"rect", JsonObject::Parse(LR"({"x":240,"y":160,"width":320,"height":640})"));
    reader.Receive(image);
    winrt::check_hresult(state->committed == 200 && state->pending &&
        state->displayed == acceptedContent && EqualRect(&state->target, &acceptedTarget) ? S_OK : E_FAIL);
    reader.Receive(text(202, L"Newer text wins over pending image geometry"));
    co_await NextNativeFrame();
    state->ImageError(201);
    winrt::check_hresult(state->committed == 202 && state->displayed != acceptedContent ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderHide", 204));

    stage = 1245;
    winrt::Windows::Storage::StorageFolder formArtifacts{nullptr};
    wchar_t artifactPath[MAX_PATH]{};
    const auto pathLength = GetEnvironmentVariableW(L"VPASTE_WINUI_AUXILIARY_ARTIFACT_DIR", artifactPath, MAX_PATH);
    if (pathLength > 0 && pathLength < MAX_PATH)
        formArtifacts = co_await winrt::Windows::Storage::StorageFolder::GetFolderFromPathAsync(artifactPath);
    auto ocr = text(205, L"");
    ocr.GetNamedObject(L"data").Insert(L"kind", JsonValue::CreateStringValue(L"ocr"));
    reader.Receive(ocr);
    co_await NextNativeFrame();
    winrt::check_hresult(state->window == handle && reader.IsOcrActive() && state->form && state->form->work.IsActive() &&
        !state->body.Background() && state->windowClose.Visibility() == Visibility::Visible &&
        state->captionIcon.Visibility() == Visibility::Visible && state->captionIcon.as<PathIcon>().Data() &&
        !state->pin.IsChecked().Value() ? S_OK : E_FAIL);
    // 提交/激活期间的瞬态 WA_INACTIVE 不得误发 nativeReaderBlur。
    {
        const auto eventsBeforeActivatingBlur = events.size();
        state->activating = true;
        SendMessageW(handle, WM_ACTIVATE, WA_INACTIVE, 0);
        state->activating = false;
        winrt::check_hresult(events.size() == eventsBeforeActivatingBlur ? S_OK : E_FAIL);
    }
    reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":205,"record":{"status":"running","text":"","error":null}}})"));
    auto field = state->form->field;
    winrt::check_hresult(field.Visibility() == Visibility::Visible && !state->HandleKey(VK_LEFT, false, false, false, false, false, field) &&
        !state->HandleKey(VK_SPACE, false, false, false, false, false, field) ? S_OK : E_FAIL);
    reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":205,"record":{"status":"complete","text":"原始结果","stale_engine":true,"error":null}}})"));
    co_await NextNativeFrame();
    winrt::check_hresult(field.Text() == L"原始结果" && !state->form->status.IsOpen() ? S_OK : E_FAIL);
    auto originalImage = message(L"nativeOcrImage", 205);
    originalImage.GetNamedObject(L"data").Insert(L"path", JsonValue::CreateStringValue(fixture.path));
    reader.Receive(originalImage);
    stage = 12451;
    for (int frame = 0; frame < 60 && state->form->imageProgress.IsActive(); ++frame) co_await NextNativeFrame();
    winrt::check_hresult(!state->form->imageProgress.IsActive() && !state->form->imageMissing ? S_OK : E_FAIL);
    const auto alignedOcrPanes = [&] {
        state->root.UpdateLayout();
        const auto imagePane = VisualTreeHelper::GetParent(state->displayedImage->root).as<FrameworkElement>();
        const auto imageTop = imagePane.TransformToVisual(state->root).TransformPoint({0, 0}).Y;
        const auto resultTop = field.TransformToVisual(state->root).TransformPoint({0, 0}).Y;
        const auto imageTitle = state->form->imageTitle;
        const auto resultTitle = state->form->resultTitle;
        return belowCaption(imageTitle, state->root, 12) && belowCaption(resultTitle, state->root, 12) &&
            imageTitle.FontSize() >= 13 && resultTitle.FontSize() == imageTitle.FontSize() &&
            !field.Header() && imagePane.ActualHeight() > 0 &&
            std::abs(imageTop - resultTop) < 1 && std::abs(imagePane.ActualHeight() - field.ActualHeight()) < 1;
    };
    state->displayedImage->SetZoom(2);
    winrt::check_hresult(alignedOcrPanes() && state->displayedImage->tools.Visibility() == Visibility::Visible ? S_OK : E_FAIL);
    state->displayedImage->SetZoom(std::nullopt);
    const auto captionMovesWithoutModalTracking = [](auto const &reader) {
        RECT before{}, after{};
        POINT cursor{};
        winrt::check_bool(GetWindowRect(reader->window, &before) && ClientToScreen(reader->window, &cursor));
        reader->captionGrab = {0, 0};
        reader->captionPointer = 1;
        reader->MoveCaption(cursor);
        const bool stayed = !reader->captionMoved;
        reader->MoveCaption({cursor.x + 50, cursor.y + 20});
        winrt::check_bool(GetWindowRect(reader->window, &after));
        OffsetRect(&before, 50, 20);
        const bool moved = reader->captionMoved && EqualRect(&before, &after) && EqualRect(&after, &reader->target);
        reader->EndCaptionDrag();
        return stayed && moved && !reader->captionPointer && !reader->captionMoved;
    };
    stage = 12451;
    winrt::check_hresult(captionMovesWithoutModalTracking(state) ? S_OK : E_FAIL);
    if (formArtifacts) {
        const auto previous = state->theme;
        reader.SetAppearance(ElementTheme::Light);
        co_await CaptureNativeView(state->root, formArtifacts, L"ocr-light.png");
        reader.SetAppearance(ElementTheme::Dark);
        co_await CaptureNativeView(state->root, formArtifacts, L"ocr-dark.png");
        reader.SetAppearance(previous);
    }
    stage = 12452;
    field.Text(L"改过的文本");
    // Deliver a poll without allowing a queued TextChanged event to run first.
    reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":205,"record":{"status":"complete","text":"晚到的识别结果","error":null}}})"));
    winrt::check_hresult(field.Text() == L"改过的文本" && state->form->edited && !state->form->work.IsActive() ? S_OK : E_FAIL);
    stage = 12453;
    winrt::check_hresult(!state->pin.IsChecked().Value() &&
        !(GetWindowLongPtrW(handle, GWL_EXSTYLE) & WS_EX_TOPMOST) ? S_OK : E_FAIL);
    const auto beforeBlur = events.size();
    SendMessageW(handle, WM_ACTIVATE, WA_INACTIVE, 0);
    winrt::check_hresult(events.size() == beforeBlur && IsWindowVisible(handle) && field.Text() == L"改过的文本" ? S_OK : E_FAIL);
    stage = 12454;
    state->CloseForm();
    const auto keep = state->form->discard;
    winrt::check_hresult(keep && keep.CloseButtonText() == L"继续编辑" && keep.PrimaryButtonText() == L"放弃修改" ? S_OK : E_FAIL);
    keep.Hide();
    const auto waitForClose = [&]() -> winrt::Windows::Foundation::IAsyncAction {
        const auto until = std::chrono::steady_clock::now() + std::chrono::seconds(2);
        while (state->form->discard && std::chrono::steady_clock::now() < until) co_await NextNativeFrame();
        winrt::check_hresult(!state->form->discard ? S_OK : E_FAIL);
    };
    co_await waitForClose();
    winrt::check_hresult(IsWindowVisible(handle) && reader.HasOcrDraft() && field.Text() == L"改过的文本" ? S_OK : E_FAIL);
    stage = 1246;
    Peers::ButtonAutomationPeer(state->form->primary).GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
    co_await NextNativeFrame();
    winrt::check_hresult(writeRequest && events.at(writeRequest - 1) == std::pair<std::wstring, std::uint64_t>{L"nativeOcrCopy", 205} &&
        sentText == L"改过的文本" && !state->form->primary.IsEnabled() ? S_OK : E_FAIL);
    auto reply = JsonObject::Parse(LR"({"op":"nativeOcrCopy","error":"copy failed"})");
    reply.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(writeRequest)));
    reader.Receive(reply);
    winrt::check_hresult(state->form->copyError.IsOpen() && state->form->primary.IsEnabled() ? S_OK : E_FAIL);
    co_await NextNativeFrame();
    winrt::check_hresult(alignedOcrPanes() ? S_OK : E_FAIL);
    Peers::ButtonAutomationPeer(state->form->primary).GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
    co_await NextNativeFrame();
    auto success = JsonObject::Parse(LR"({"op":"nativeOcrCopy","data":{"generation":205}})");
    success.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(writeRequest)));
    reader.Receive(success);
    winrt::check_hresult(state->form->copyContent.label.Text() == L"已复制" && !state->form->copyError.IsOpen() ? S_OK : E_FAIL);
    stage = 12455;
    SendMessageW(handle, WM_CLOSE, 0, 0);
    const auto discard = state->form->discard;
    winrt::check_hresult(discard ? S_OK : E_FAIL);
    const auto primary = [&](auto const &self, DependencyObject const &element) -> Button {
        if (const auto button = element.try_as<Button>(); button && button.Name() == L"PrimaryButton") return button;
        for (int i = 0; i < VisualTreeHelper::GetChildrenCount(element); ++i)
            if (const auto button = self(self, VisualTreeHelper::GetChild(element, i))) return button;
        return nullptr;
    };
    Button discardButton{nullptr};
    for (int frame = 0; frame < 30 && !discardButton; ++frame) {
        co_await NextNativeFrame();
        discardButton = primary(primary, discard);
    }
    winrt::check_hresult(discardButton && discardButton.IsLoaded() ? S_OK : E_FAIL);
    Peers::ButtonAutomationPeer(discardButton).GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
    co_await waitForClose();
    winrt::check_hresult(events.back() == std::pair<std::wstring, std::uint64_t>{L"nativeReaderClose", 205} ? S_OK : E_FAIL);
    reader.Receive(message(L"nativeReaderHide", 206));
    reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":205,"record":{"status":"complete","text":"after close","error":null}}})"));
    winrt::check_hresult(!reader.IsOcrActive() && !state->form && !IsWindowVisible(handle) ? S_OK : E_FAIL);

    stage = 12465;
    {
        // 原生 XAML 探针：覆盖 OCR 引擎标签、双语切换、可关闭提示条、行内下载进度/取消/失败重试、草稿保护与中途关窗不取消下载。
        auto ocr2 = text(2060, L"");
        ocr2.GetNamedObject(L"data").Insert(L"kind", JsonValue::CreateStringValue(L"ocr"));
        reader.Receive(ocr2);
        co_await NextNativeFrame();
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":2060,"engine":"system","localSupported":true,"hintDismissed":false,"modelStatus":{"stage":"missing","downloadedBytes":0,"totalBytes":0},"record":{"status":"complete","text":"Windows 识别结果","engine":"system","error":null}}})"));
        co_await NextNativeFrame();
        winrt::check_hresult(state->form && state->form->engineLabel.Text() == L"Windows 内置模型" &&
            state->form->upgradeBanner.Visibility() == Visibility::Visible &&
            winrt::unbox_value<winrt::hstring>(state->form->upgradeAction.Content()) == L"改用 PP-OCRv5" &&
            state->form->upgradeDismiss.Visibility() == Visibility::Visible ? S_OK : E_FAIL);

        // 动态切换英文并校验引擎标签与提示按钮即时刷新，再恢复中文。
        UseLanguage(true);
        reader.SetAppearance(ElementTheme::Light);
        co_await NextNativeFrame();
        winrt::check_hresult(state->form->engineLabel.Text() == L"Windows built-in" &&
            winrt::unbox_value<winrt::hstring>(state->form->upgradeAction.Content()) == L"Use PP-OCRv5" ? S_OK : E_FAIL);
        UseLanguage(false);
        reader.SetAppearance(ElementTheme::Dark);
        co_await NextNativeFrame();
        winrt::check_hresult(state->form->engineLabel.Text() == L"Windows 内置模型" ? S_OK : E_FAIL);

        // 点击「改用 PP-OCRv5」弹出 1 步轻确认框 -> 确认后发出 nativeOcrSwitchLocal。
        const auto invokeBtn = [](Button const &button) {
            Peers::ButtonAutomationPeer(button).GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
        };
        const auto waitForDialogDismiss = [&]() -> winrt::Windows::Foundation::IAsyncAction {
            const auto until = std::chrono::steady_clock::now() + std::chrono::seconds(2);
            while (state->form && state->form->discard && std::chrono::steady_clock::now() < until) co_await NextNativeFrame();
            winrt::check_hresult(!state->form || !state->form->discard ? S_OK : E_FAIL);
        };
        invokeBtn(state->form->upgradeAction);
        co_await NextNativeFrame();
        const auto confirmDialog = state->form->discard;
        winrt::check_hresult(confirmDialog && confirmDialog.PrimaryButtonText() == L"下载并切换" ? S_OK : E_FAIL);
        Button confirmPrimary{nullptr};
        for (int frame = 0; frame < 30 && !confirmPrimary; ++frame) {
            co_await NextNativeFrame();
            confirmPrimary = primary(primary, confirmDialog);
        }
        winrt::check_hresult(confirmPrimary && confirmPrimary.IsLoaded() ? S_OK : E_FAIL);
        invokeBtn(confirmPrimary);
        co_await waitForDialogDismiss();
        winrt::check_hresult(events.back() == std::pair<std::wstring, std::uint64_t>{L"nativeOcrSwitchLocal", 2060} ? S_OK : E_FAIL);

        // 行内下载进度 -> 取消恢复原系统引擎。
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrModelProgress","data":{"stage":"downloading","downloadedBytes":50,"totalBytes":100}})"));
        co_await NextNativeFrame();
        winrt::check_hresult(state->form->downloadProgress.Visibility() == Visibility::Visible &&
            std::abs(state->form->downloadProgress.Value() - 50.0) < 0.5 &&
            state->form->upgradeText.Text() == L"正在下载 PP-OCRv5 (50%)" &&
            winrt::unbox_value<winrt::hstring>(state->form->upgradeAction.Content()) == L"取消" ? S_OK : E_FAIL);
        invokeBtn(state->form->upgradeAction);
        co_await NextNativeFrame();
        winrt::check_hresult(events.back() == std::pair<std::wstring, std::uint64_t>{L"nativeOcrCancelDownload", 2060} ? S_OK : E_FAIL);
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrModelProgress","data":{"stage":"cancelled","downloadedBytes":50,"totalBytes":100}})"));
        co_await NextNativeFrame();
        winrt::check_hresult(state->form->downloadProgress.Visibility() == Visibility::Collapsed &&
            state->form->engineLabel.Text() == L"Windows 内置模型" ? S_OK : E_FAIL);

        // 模拟下载失败 -> 点击重试零弹窗直接发 nativeOcrSwitchLocal。
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrModelProgress","data":{"stage":"error","downloadedBytes":10,"totalBytes":100,"error":"network error"}})"));
        co_await NextNativeFrame();
        winrt::check_hresult(state->form->upgradeText.Text() == L"network error" &&
            winrt::unbox_value<winrt::hstring>(state->form->upgradeAction.Content()) == L"重试" ? S_OK : E_FAIL);
        const auto eventsBeforeRetry = events.size();
        invokeBtn(state->form->upgradeAction);
        co_await NextNativeFrame();
        winrt::check_hresult(!state->form->discard && events.size() > eventsBeforeRetry &&
            events.back() == std::pair<std::wstring, std::uint64_t>{L"nativeOcrSwitchLocal", 2060} ? S_OK : E_FAIL);

        // 下载中途用户手改文本 -> 下载完成后切至 PP-OCRv5 但不覆盖草稿，显示保留提示且不发 nativeOcrRetry。
        state->form->field.Text(L"下载中途手改草稿");
        const auto eventsBeforeMidDraftReady = events.size();
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrModelProgress","data":{"stage":"ready","downloadedBytes":100,"totalBytes":100}})"));
        co_await NextNativeFrame();
        winrt::check_hresult(state->form->engineLabel.Text() == L"PP-OCRv5 模型" &&
            state->form->field.Text() == L"下载中途手改草稿" &&
            state->form->upgradeText.Text() == L"已切换为 PP-OCRv5，当前保留您的编辑内容。" &&
            events.size() == eventsBeforeMidDraftReady ? S_OK : E_FAIL);

        // 恢复原文本并切回 system + ready 态 -> 点「切换并重识」零弹窗直接发 nativeOcrSwitchLocal。
        state->form->initializing = true;
        state->form->field.Text(state->form->original);
        state->form->initializing = false;
        state->form->edited = false;
        state->form->draftKeptNotice = false;
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":2060,"engine":"system","localSupported":true,"hintDismissed":false,"modelStatus":{"stage":"ready","downloadedBytes":100,"totalBytes":100},"record":{"status":"complete","text":"Windows 识别结果","engine":"system","error":null}}})"));
        co_await NextNativeFrame();
        winrt::check_hresult(winrt::unbox_value<winrt::hstring>(state->form->upgradeAction.Content()) == L"切换并重识" ? S_OK : E_FAIL);
        invokeBtn(state->form->upgradeDismiss);
        co_await NextNativeFrame();
        winrt::check_hresult(events.back() == std::pair<std::wstring, std::uint64_t>{L"nativeOcrDismissHint", 2060} &&
            state->form->upgradeBanner.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);

        // 关闭常规提示后，空结果仍展示急救引导；点击「切换并重识」零弹窗直接发 nativeOcrSwitchLocal。
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrState","data":{"generation":2060,"engine":"system","localSupported":true,"hintDismissed":true,"modelStatus":{"stage":"ready","downloadedBytes":100,"totalBytes":100},"record":{"status":"empty","text":"","engine":"system","error":null}}})"));
        co_await NextNativeFrame();
        winrt::check_hresult(state->form->upgradeBanner.Visibility() == Visibility::Visible &&
            winrt::unbox_value<winrt::hstring>(state->form->upgradeAction.Content()) == L"切换并重识" &&
            state->form->upgradeDismiss.Visibility() == Visibility::Collapsed ? S_OK : E_FAIL);
        invokeBtn(state->form->upgradeAction);
        co_await NextNativeFrame();
        winrt::check_hresult(!state->form->discard &&
            events.back() == std::pair<std::wstring, std::uint64_t>{L"nativeOcrSwitchLocal", 2060} ? S_OK : E_FAIL);

        // 下载中途关闭识图窗绝不发 nativeOcrCancelDownload。
        reader.Receive(JsonObject::Parse(LR"({"op":"nativeOcrModelProgress","data":{"stage":"downloading","downloadedBytes":30,"totalBytes":100}})"));
        co_await NextNativeFrame();
        const auto eventsBeforeHide = events.size();
        reader.Receive(message(L"nativeReaderHide", 2061));
        co_await NextNativeFrame();
        winrt::check_hresult(events.size() == eventsBeforeHide && !reader.IsOcrActive() ? S_OK : E_FAIL);
    }

    stage = 1247;
    {
        Reader editor(request, nullptr, true);
        auto open = text(12, L"原始文本");
        open.Insert(L"op", JsonValue::CreateStringValue(L"nativeEditorOpen"));
        open.GetNamedObject(L"data").Insert(L"kind", JsonValue::CreateStringValue(L"editor"));
        editor.Receive(open);
        co_await NextNativeFrame();
        const auto edit = editor.impl_;
        const auto footer = edit->displayed.as<Grid>().Children().GetAt(1).as<Border>();
        const auto accent = Application::Current().Resources().Lookup(winrt::box_value(L"AccentButtonStyle"));
        winrt::check_hresult(!edit->body.Background() && edit->formTitle.Text() == L"编辑文本" &&
            belowCaption(edit->form->resultTitle, edit->root, 12) &&
            edit->form->resultTitle.Text() == L"文字内容" &&
            edit->form->field.TransformToVisual(edit->form->resultTitle).TransformPoint({0, 0}).Y >=
                edit->form->resultTitle.ActualHeight() + 7 &&
            edit->captionIcon.Visibility() == Visibility::Visible && edit->captionIcon.try_as<PathIcon>() &&
            edit->pin.Visibility() == Visibility::Visible && edit->pin.IsChecked().Value() &&
            edit->windowClose.Visibility() == Visibility::Visible && footer.BorderThickness().Top == 1 &&
            edit->form->primary.Style() == accent &&
            edit->form->cancel.ReadLocalValue(FrameworkElement::StyleProperty()) == DependencyProperty::UnsetValue() &&
            edit->form->primary.ReadLocalValue(Control::CornerRadiusProperty()) == DependencyProperty::UnsetValue() &&
            edit->form->cancel.ReadLocalValue(Control::PaddingProperty()) == DependencyProperty::UnsetValue() &&
            edit->form->primary.MinHeight() == AuxiliaryActionHeight &&
            edit->form->primary.ActualWidth() > 0 ? S_OK : E_FAIL);
        if (formArtifacts) {
            editor.SetAppearance(ElementTheme::Light);
            co_await CaptureNativeView(edit->root, formArtifacts, L"edit-light.png");
            editor.SetAppearance(ElementTheme::Dark);
            co_await CaptureNativeView(edit->root, formArtifacts, L"edit-dark.png");
        }
        winrt::check_hresult(editor.Generation() == 12 && edit->window != handle &&
            ReaderWindowHandle() == reinterpret_cast<std::uintptr_t>(handle) &&
            !edit->form->primary.IsEnabled() && edit->form->field.Text() == L"原始文本" ? S_OK : E_FAIL);
        stage = 12470;
        winrt::check_hresult(captionMovesWithoutModalTracking(edit) ? S_OK : E_FAIL);
        stage = 12471;
        auto draft = edit->form->field;
        draft.Text(L"新文本\r\n第二行");
        for (int frame = 0; frame < 15 && !edit->form->primary.IsEnabled(); ++frame) co_await NextNativeFrame();
        winrt::check_hresult(edit->form->primary.IsEnabled() ? S_OK : E_FAIL);
        stage = 12472;
        edit->CloseForm();
        co_await NextNativeFrame();
        winrt::check_hresult(edit->form->discard ? S_OK : E_FAIL);
        edit->form->discard.Hide();
        // Island frame callbacks can run faster than the system dialog's exit
        // transition. Wait for the dismissal, with a wall-clock deadline.
        const auto dismissalDeadline = std::chrono::steady_clock::now() + std::chrono::seconds(1);
        while (edit->form->discard && std::chrono::steady_clock::now() < dismissalDeadline) co_await NextNativeFrame();
        stage = 12476;
        winrt::check_hresult(!edit->form->discard && NormalizedLines(draft.Text()) == L"新文本\n第二行" ? S_OK : E_FAIL);
        stage = 12473;
        Peers::ButtonAutomationPeer(edit->form->primary).GetPattern(Peers::PatternInterface::Invoke).as<Provider::IInvokeProvider>().Invoke();
        co_await NextNativeFrame();
        winrt::check_hresult(writeRequest && events.at(writeRequest - 1) == std::pair<std::wstring, std::uint64_t>{L"nativeEditorSave", 12} &&
            sentText == L"新文本\n第二行" && draft.IsReadOnly() ? S_OK : E_FAIL);
        stage = 12474;
        auto error = JsonObject::Parse(LR"({"op":"nativeEditorSave","error":"editor.changed"})");
        error.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(writeRequest)));
        editor.Receive(error);
        winrt::check_hresult(edit->form->status.IsOpen() && !draft.IsReadOnly() &&
            NormalizedLines(draft.Text()) == L"新文本\n第二行" ? S_OK : E_FAIL);
    }
    stage = 12475;
    winrt::check_hresult(ReaderWindowHandle() == reinterpret_cast<std::uintptr_t>(handle) ? S_OK : E_FAIL);
    if (const auto length = GetEnvironmentVariableW(L"VPASTE_WINUI_READER_GIF", nullptr, 0)) {
        stage = 12477;
        std::wstring path(length, L'\0');
        const auto size = GetEnvironmentVariableW(L"VPASTE_WINUI_READER_GIF", path.data(), length);
        winrt::check_hresult(size && size < length ? S_OK : E_FAIL);
        path.resize(size);
        auto gif = text(207, L"");
        const auto data = gif.GetNamedObject(L"data");
        data.Insert(L"kind", JsonValue::CreateStringValue(L"image"));
        data.Insert(L"imagePath", JsonValue::CreateStringValue(path));
        reader.Receive(gif);
        for (int frame = 0; frame < 180 && state->committed != 207; ++frame) co_await NextNativeFrame();
        winrt::check_hresult(state->committed == 207 ? S_OK : E_FAIL);
        const auto control = state->displayedImage->image;
        const auto bitmap = control.Source().as<Imaging::BitmapImage>();
        winrt::check_hresult(bitmap.IsAnimatedBitmap() && (!NativeAnimationsEnabled() || bitmap.IsPlaying()) ? S_OK : E_FAIL);
        reader.Receive(message(L"nativeReaderHide", 208));
    }
}
#endif
}
