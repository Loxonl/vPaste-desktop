#include "WinUiCardActions.h"
#include "WinUiAppearance.h"
#include "WinUiCardArtwork.h"
#include "WinUiHeaderArtwork.h"
#include "WinUiIconMotion.h"
#include <shlobj.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Windows.System.h>
#include <memory>
#include <utility>

namespace vpaste::winui {
using namespace winrt::Microsoft::UI::Xaml;
using namespace winrt::Microsoft::UI::Xaml::Controls;
using namespace winrt::Windows::Data::Json;

namespace {
void DismissBeforeClick(auto const &item, MenuFlyout const &flyout, std::function<void()> action) {
    if (!action) return;
    item.Click([weak = winrt::make_weak(flyout), action = std::move(action)](auto const &, auto const &) {
        if (const auto owner = weak.get()) {
            owner.Hide();
            action();
        }
    });
}
}

void SetCardShortcutLabel(Button const &button, winrt::hstring const &label, winrt::hstring const &shortcut) {
    Automation::AutomationProperties::SetName(button, label);
    const auto tip = shortcut.empty() ? label : label + L" (" + shortcut + L")";
    ToolTipService::SetToolTip(button, winrt::box_value(tip));
}

PathIcon CardMenuIcon(const wchar_t *artwork, bool shortcut) {
    // Keep the link badge and the open folder's right edge inside the viewBox.
    return HeaderIcon(artwork, HeaderIconMetrics{shortcut ? 18.0 : 16.0,
        artwork == CardArtwork::CopyFolder ? 1.08 : 1.12, artwork == CardArtwork::OpenFolder ? -0.4 : 0, 0});
}

Button MakeCardShortcut(MenuFlyout const &flyout, winrt::hstring const &label,
    const wchar_t *artwork, winrt::hstring const &shortcut, std::function<void()> action) {
    Button button;
    ApplyStyle(button, L"VPaste.CardMenuShortcut");
    button.Content(CardMenuIcon(artwork, true));
    BindIconMotion(button);
    SetCardShortcutLabel(button, label, shortcut);
    DismissBeforeClick(button, flyout, std::move(action));
    return button;
}

MenuFlyoutItem MakeCardShortcutRow(Grid const &shortcuts, MenuFlyoutItem const &preview) {
    shortcuts.Margin({6, 0, 6, 0});
    shortcuts.XYFocusKeyboardNavigation(Input::XYFocusKeyboardNavigationMode::Enabled);
    const auto buttons = shortcuts.Children();
    for (std::uint32_t index = 0; index < buttons.Size(); ++index) {
        ColumnDefinition column;
        column.Width({1, GridUnitType::Star});
        shortcuts.ColumnDefinitions().Append(column);
        Grid::SetColumn(buttons.GetAt(index).as<FrameworkElement>(), index);
    }
    MenuFlyoutItem row;
    ApplyStyle(row, L"VPaste.CardMenuShortcutRow");
    row.Tag(shortcuts);
    row.AllowFocusOnInteraction(false);
    Automation::AutomationProperties::SetAccessibilityView(row, Automation::Peers::AccessibilityView::Raw);
    row.GettingFocus([](auto const &sender, Input::GettingFocusEventArgs const &args) {
        if (args.NewFocusedElement() != sender || args.FocusState() != FocusState::Keyboard) return;
        for (const auto &child : sender.template as<MenuFlyoutItem>().Tag().template as<Grid>().Children()) {
            if (const auto button = child.try_as<Button>(); button && button.IsEnabled() &&
                args.TrySetNewFocusedElement(button)) break;
        }
    });
    shortcuts.PreviewKeyDown([preview = winrt::make_weak(preview)](auto const &sender, Input::KeyRoutedEventArgs const &args) {
        using winrt::Windows::System::VirtualKey;
        const auto grid = sender.template as<Grid>();
        if (args.Key() == VirtualKey::Up) {
            if (const auto item = preview.get()) args.Handled(item.Focus(FocusState::Keyboard));
        } else if (args.Key() == VirtualKey::Left || args.Key() == VirtualKey::Right) {
            // Keep horizontal navigation inside the shortcut row at either boundary.
            args.Handled(true);
            const auto children = grid.Children();
            const auto focused = Input::FocusManager::GetFocusedElement(grid.XamlRoot()).try_as<UIElement>();
            std::uint32_t index{};
            if (!focused || !children.IndexOf(focused, index)) return;
            const int direction = args.Key() == VirtualKey::Left ? -1 : 1;
            for (int next = static_cast<int>(index) + direction; next >= 0 && next < static_cast<int>(children.Size());
                 next += direction) {
                if (children.GetAt(next).as<Button>().Focus(FocusState::Keyboard)) break;
            }
        }
    });
    const auto first = buttons.GetAt(0).as<Button>();
    preview.PreviewKeyDown([first = winrt::make_weak(first)](auto const &, Input::KeyRoutedEventArgs const &args) {
        if (args.Key() == winrt::Windows::System::VirtualKey::Down) {
            if (const auto button = first.get(); button && button.IsLoaded())
                args.Handled(button.Focus(FocusState::Keyboard));
        }
    });
    return row;
}

MenuFlyoutItem MakeCardMenuItem(MenuFlyout const &flyout, winrt::hstring const &label,
    const wchar_t *artwork, winrt::hstring const &shortcut, std::function<void()> action) {
    MenuFlyoutItem item;
    item.Text(label);
    item.Icon(CardMenuIcon(artwork));
    item.KeyboardAcceleratorTextOverride(shortcut);
    DismissBeforeClick(item, flyout, std::move(action));
    return item;
}

PathIcon MakeImageTextIcon() { return HeaderIcon(CardArtwork::ScanText); }

MenuFlyoutItem MakeImageTextAction(MenuFlyout const &flyout, std::wstring const &hash,
    bool english, CardActionRequest const &request) {
    return MakeCardMenuItem(flyout, english ? L"Recognize text in image" : L"识别图片文字",
        CardArtwork::ScanText, {}, [request, hash] { (void)request(L"imageText", hash, {}); });
}

CardMenuExtras AppendCardActions(MenuFlyout const &flyout, Grid const &shortcuts, std::wstring const &hash,
    winrt::hstring const &type, bool english, CardActionRequest request, winrt::hstring const &plainShortcut) {
    CardMenuExtras extras;
    const auto items = flyout.Items();
    auto action = [request, hash](const wchar_t *operation) {
        return [request, hash, operation] { (void)request(operation, hash, {}); };
    };
    if (type == L"Text" || type == L"TextFile" || type == L"Link") {
        extras.pastePlain = MakeCardShortcut(flyout, english ? L"Paste as plain text" : L"粘贴为纯文本",
            CardArtwork::PastePlain, plainShortcut, action(L"pastePlain"));
        shortcuts.Children().Append(extras.pastePlain);
    } else if (type == L"File") {
        shortcuts.Children().Append(MakeCardShortcut(flyout, english ? L"Copy containing folder" : L"复制所在目录",
            CardArtwork::CopyFolder, {}, action(L"copyFolder")));
        items.Append(MakeCardMenuItem(flyout, english ? L"Open containing folder" : L"打开所在目录",
            CardArtwork::OpenFolder, {}, action(L"openFolder")));
    }
    if (type == L"Image" || type == L"File") {
        extras.exportImage = MakeCardMenuItem(flyout, english ? L"Export image…" : L"导出图片…",
            CardArtwork::ExportImage, {}, action(L"exportPrepare"));
        extras.exportImage.IsEnabled(false);
        if (type == L"File") extras.exportImage.Visibility(Visibility::Collapsed);
        items.Append(extras.exportImage);
    }
    if (type == L"Color") {
        extras.colors = MenuFlyoutSubItem{};
        extras.colors.Text(english ? L"Copy color as" : L"复制颜色格式");
        extras.colors.Icon(CardMenuIcon(CardArtwork::CopyColor));
        extras.colors.IsEnabled(false);
        items.Append(extras.colors);
    }
    if (items.Size() > 0) {
        MenuFlyoutSeparator divider;
        ApplyStyle(divider, L"VPaste.CardMenuSeparator");
        if (type == L"Image") extras.exportDivider = divider;
        items.Append(divider);
    }
    return extras;
}

void UpdateCardActions(MenuFlyout const &flyout, CardMenuExtras const &menu, JsonObject const &metadata,
    std::wstring const &hash, CardActionRequest request) {
    if (menu.exportImage) {
        const bool canExport = metadata.GetNamedBoolean(L"canExportImage", false);
        const auto visibility = canExport ? Visibility::Visible : Visibility::Collapsed;
        menu.exportImage.IsEnabled(canExport);
        menu.exportImage.Visibility(visibility);
        if (menu.exportDivider) menu.exportDivider.Visibility(visibility);
    }
    if (!menu.colors) return;
    const auto items = menu.colors.Items();
    items.Clear();
    for (auto const &value : metadata.GetNamedArray(L"colorFormats", JsonArray{})) {
        const auto color = value.GetObject();
        const auto format = std::wstring{color.GetNamedString(L"format")};
        MenuFlyoutItem item;
        item.Text(format + L"   " + std::wstring{color.GetNamedString(L"value")});
        DismissBeforeClick(item, flyout, [request, hash, format] {
            (void)request(L"copyColor", hash, format);
        });
        items.Append(item);
    }
    menu.colors.IsEnabled(items.Size() > 0);
}

ImageExport::ImageExport(HWND owner, CardActionRequest request, Report report)
    : owner_(owner), request_(std::move(request)), report_(std::move(report)) {}
ImageExport::~ImageExport() { Cancel(); }

void ImageExport::Start(std::wstring const &hash) {
    if (busy_ || dialog_) return;
    busy_ = true;
    ++generation_;
    hash_ = hash;
    operation_ = L"exportPrepare";
    pending_ = request_(operation_, hash_, {});
    if (!pending_) { Cancel(); report_(L"Export unavailable / 暂时无法导出", true); }
}

void ImageExport::Cancel() noexcept {
    ++generation_;
    busy_ = false;
    pending_ = 0;
    if (dialog_) (void)dialog_->Close(HRESULT_FROM_WIN32(ERROR_CANCELLED));
}

std::optional<std::wstring> ImageExport::Choose(std::wstring const &name) {
    const auto generation = generation_;
#ifdef _DEBUG
    if (testChooser_) return testChooser_(name);
#endif
    dialog_ = winrt::create_instance<IFileSaveDialog>(CLSID_FileSaveDialog, CLSCTX_INPROC_SERVER);
    struct Release { winrt::com_ptr<IFileSaveDialog> &dialog; ~Release() { dialog = nullptr; } } release{dialog_};
    const COMDLG_FILTERSPEC filters[] = {
        {L"PNG", L"*.png"}, {L"JPEG", L"*.jpg;*.jpeg"}, {L"WebP", L"*.webp"}, {L"Bitmap", L"*.bmp"}};
    winrt::check_hresult(dialog_->SetFileTypes(ARRAYSIZE(filters), filters));
    winrt::check_hresult(dialog_->SetDefaultExtension(L"png"));
    winrt::check_hresult(dialog_->SetFileName(name.c_str()));
    FILEOPENDIALOGOPTIONS options{};
    winrt::check_hresult(dialog_->GetOptions(&options));
    winrt::check_hresult(dialog_->SetOptions(options | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT | FOS_STRICTFILETYPES | FOS_NOCHANGEDIR));
    // Separate Windows MRU for exports; SetDefaultFolder does not override it.
    static constexpr GUID client{0x0e4529bf,0x2b3a,0x481c,{0xb5,0xee,0x98,0x50,0xb3,0xe0,0x58,0x48}};
    winrt::check_hresult(dialog_->SetClientGuid(client));
    winrt::com_ptr<IShellItem> desktop;
    if (SUCCEEDED(SHGetKnownFolderItem(FOLDERID_Desktop, KF_FLAG_DEFAULT, nullptr, IID_PPV_ARGS(desktop.put()))))
        winrt::check_hresult(dialog_->SetDefaultFolder(desktop.get()));
    if (!busy_ || generation != generation_) return std::nullopt;
    const auto result = dialog_->Show(owner_);
    if (result == HRESULT_FROM_WIN32(ERROR_CANCELLED)) return std::nullopt;
    winrt::check_hresult(result);
    winrt::com_ptr<IShellItem> chosen;
    winrt::check_hresult(dialog_->GetResult(chosen.put()));
    PWSTR raw = nullptr;
    winrt::check_hresult(chosen->GetDisplayName(SIGDN_FILESYSPATH, &raw));
    std::unique_ptr<wchar_t, decltype(&CoTaskMemFree)> path{raw, &CoTaskMemFree};
    return std::wstring{path.get()};
}

void ImageExport::Receive(JsonObject const &response) {
    if (!busy_ || response.GetNamedString(L"op", L"") != operation_ ||
        static_cast<std::uint64_t>(response.GetNamedNumber(L"id", 0)) != pending_) return;
    try {
        if (response.HasKey(L"error")) {
            Cancel(); report_(std::wstring{response.GetNamedString(L"error")}, true); return;
        }
        const auto data = response.GetNamedObject(L"data");
        if (operation_ == L"exportImage") {
            Cancel();
            const auto warning = data.GetNamedValue(L"warning", nullptr);
            const bool hasWarning = warning && warning.ValueType() == JsonValueType::String;
            report_(hasWarning ? L"图片已保存 / Image saved: " + std::wstring{warning.GetString()}
                : L"Image exported / 图片已导出", hasWarning);
            return;
        }
        const auto generation = generation_;
        std::optional<std::wstring> path;
        {
            (void)request_(L"modalBegin", {}, {});
            struct EndModal {
                CardActionRequest &request;
                ~EndModal() { (void)request(L"modalEnd", {}, {}); }
            } end{request_};
            path = Choose(std::wstring{data.GetNamedString(L"fileName")});
        }
        if (generation != generation_ || !busy_) return;
        if (!path) { Cancel(); return; }
        operation_ = L"exportImage";
        pending_ = request_(operation_, hash_, *path);
        if (!pending_) { Cancel(); report_(L"Export unavailable / 暂时无法导出", true); }
    } catch (winrt::hresult_error const &error) {
        Cancel(); report_(std::wstring{error.message()}, true);
    } catch (...) {
        Cancel(); report_(L"Export failed / 导出失败", true);
    }
}
}
