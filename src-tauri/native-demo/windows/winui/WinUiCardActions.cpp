#include "WinUiLanguage.h"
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
#include <winrt/Microsoft.UI.Xaml.Media.h>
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

// 在控件可视化树中查找由 ControlTemplate 驱动四态与主题语义画刷的隐藏代理节点。
TextBlock FindAccentBrushHost(DependencyObject const &root) {
    if (!root) return nullptr;
    if (const auto block = root.try_as<TextBlock>(); block && block.Name() == L"AccentBrushHost") {
        return block;
    }
    const int count = Media::VisualTreeHelper::GetChildrenCount(root);
    for (int index = 0; index < count; ++index) {
        if (const auto found = FindAccentBrushHost(Media::VisualTreeHelper::GetChild(root, index))) {
            return found;
        }
    }
    return nullptr;
}

PathIcon FindAccentLayer(Grid const &icon) {
    if (!icon) return nullptr;
    for (const auto &child : icon.Children()) {
        if (const auto layer = child.try_as<PathIcon>(); layer && layer.Name() == L"CardIconAccent") {
            return layer;
        }
    }
    return nullptr;
}

Grid CurrentCardIcon(Control const &owner) {
    if (const auto button = owner.try_as<Button>()) return button.Content().try_as<Grid>();
    if (const auto item = owner.try_as<MenuFlyoutItem>()) return item.Tag().try_as<Grid>();
    if (const auto branch = owner.try_as<MenuFlyoutSubItem>()) return branch.Tag().try_as<Grid>();
    return nullptr;
}

// 查找宿主模板根上的 CommonStates 状态组，使点睛层即时响应四态与禁用切换。
VisualStateGroup FindCommonStatesGroup(Control const &owner) {
    if (!owner || Media::VisualTreeHelper::GetChildrenCount(owner) == 0) return nullptr;
    const auto root = Media::VisualTreeHelper::GetChild(owner, 0).try_as<FrameworkElement>();
    if (!root) return nullptr;
    for (const auto &group : VisualStateManager::GetVisualStateGroups(root)) {
        if (group.Name() == L"CommonStates") return group;
    }
    return nullptr;
}

// 将点睛层前景色同步到宿主模板内的 AccentBrushHost（不依赖 XAML 反射元数据或 PathIcon 弱引用），
// 并在 Loaded/Unloaded 生命周期内自动跟随四态、禁用回退与浅/深/高对比度切换。
void BindCardIconAccent(Control const &host, Grid const &icon) {
    if (!FindAccentLayer(icon)) return;
    struct Subscription {
        winrt::weak_ref<TextBlock> brushHost;
        winrt::weak_ref<VisualStateGroup> stateGroup;
        std::int64_t foregroundToken = 0;
        winrt::event_token themeToken{};
        winrt::event_token stateToken{};
        bool attached = false;
    };
    const auto sub = std::make_shared<Subscription>();
    const auto detach = [sub]() {
        if (!sub->attached) return;
        if (const auto bh = sub->brushHost.get()) {
            if (sub->foregroundToken) bh.UnregisterPropertyChangedCallback(TextBlock::ForegroundProperty(), sub->foregroundToken);
            if (sub->themeToken) bh.ActualThemeChanged(sub->themeToken);
        }
        if (const auto group = sub->stateGroup.get(); group && sub->stateToken) {
            group.CurrentStateChanged(sub->stateToken);
        }
        sub->brushHost = nullptr;
        sub->stateGroup = nullptr;
        sub->foregroundToken = 0;
        sub->themeToken = {};
        sub->stateToken = {};
        sub->attached = false;
    };
    const auto attach = [weakHost = winrt::make_weak(host), sub, detach]() {
        const auto owner = weakHost.get();
        if (!owner) return;
        auto brushHost = FindAccentBrushHost(owner);
        if (!brushHost) {
            owner.ApplyTemplate();
            brushHost = FindAccentBrushHost(owner);
        }
        if (!brushHost) return;
        const auto sync = [weakHost, weakBh = winrt::make_weak(brushHost)]() {
            const auto currentOwner = weakHost.get();
            const auto bh = weakBh.get();
            if (!currentOwner || !bh) return;
            if (const auto acc = FindAccentLayer(CurrentCardIcon(currentOwner))) {
                acc.Foreground(bh.Foreground());
            }
        };
        if (sub->attached && sub->brushHost.get() == brushHost) {
            sync();
            return;
        }
        detach();
        sync();
        sub->brushHost = winrt::make_weak(brushHost);
        sub->foregroundToken = brushHost.RegisterPropertyChangedCallback(
            TextBlock::ForegroundProperty(), [sync](auto const &, auto const &) { sync(); });
        sub->themeToken = brushHost.ActualThemeChanged([sync](auto const &, auto const &) { sync(); });
        if (const auto group = FindCommonStatesGroup(owner)) {
            sub->stateGroup = winrt::make_weak(group);
            sub->stateToken = group.CurrentStateChanged([sync](auto const &, auto const &) { sync(); });
        }
        sub->attached = true;
    };
    if (icon.IsLoaded()) attach();
    icon.Loaded([attach](auto const &, auto const &) { attach(); });
    icon.Unloaded([detach](auto const &, auto const &) { detach(); });
    host.Loaded([attach](auto const &, auto const &) { attach(); });
}
}

void SetCardShortcutLabel(Button const &button, winrt::hstring const &label, winrt::hstring const &shortcut) {
    Automation::AutomationProperties::SetName(button, label);
    const auto tip = shortcut.empty() ? label : label + L" (" + shortcut + L")";
    ToolTipService::SetToolTip(button, winrt::box_value(tip));
}

Grid MakeCardIcon(CardArtwork::DualLayerGlyph const &glyph, double size) {
    const HeaderIconMetrics metrics{size, glyph.opticalScale, glyph.offsetX, glyph.offsetY};
    Grid container;
    container.Width(size);
    container.Height(size);
    container.HorizontalAlignment(HorizontalAlignment::Center);
    container.VerticalAlignment(VerticalAlignment::Center);
    container.IsHitTestVisible(false);

    // 基础层不设局部 Foreground，完整沿用原生按钮/菜单项的四态与高对比度前景色。
    auto baseLayer = HeaderIconLayer(glyph.base, metrics, nullptr);
    baseLayer.Name(L"CardIconBase");
    baseLayer.IsHitTestVisible(false);
    container.Children().Append(baseLayer);

    // 点睛层仅在存在 accent 路径时叠加；单色图标（如 Add）保持严格单层。
    if (glyph.accent && glyph.accent[0] != L'\0') {
        auto accentLayer = HeaderIconLayer(glyph.accent, metrics, L"VPaste.CardMenuIconAccent");
        accentLayer.Name(L"CardIconAccent");
        accentLayer.IsHitTestVisible(false);
        container.Children().Append(accentLayer);
    }
    return container;
}

Grid CardMenuIcon(CardArtwork::DualLayerGlyph const &glyph, bool shortcut) {
    return MakeCardIcon(glyph, shortcut ? 18.0 : 16.0);
}

void SetCardShortcutIcon(Button const &button, CardArtwork::DualLayerGlyph const &glyph) {
    const auto icon = CardMenuIcon(glyph, true);
    button.Content(icon);
    BindCardIconAccent(button, icon);
}

void SetCardMenuItemIcon(MenuFlyoutItem const &item, CardArtwork::DualLayerGlyph const &glyph) {
    ApplyStyle(item, L"VPaste.CardMenuItem");
    // 保留空 PathIcon 以触发 WinUI 原生 IconPlaceholder 缩进与对齐逻辑，实际双层图形由 Tag 注入 IconContent。
    item.Icon(PathIcon{});
    const auto icon = CardMenuIcon(glyph, false);
    item.Tag(icon);
    BindCardIconAccent(item, icon);
}

void SetCardMenuSubItemIcon(MenuFlyoutSubItem const &item, CardArtwork::DualLayerGlyph const &glyph) {
    ApplyStyle(item, L"VPaste.CardMenuSubItem");
    item.Icon(PathIcon{});
    const auto icon = CardMenuIcon(glyph, false);
    item.Tag(icon);
    BindCardIconAccent(item, icon);
}

Button MakeCardShortcut(MenuFlyout const &flyout, winrt::hstring const &label,
    CardArtwork::DualLayerGlyph const &artwork, winrt::hstring const &shortcut, std::function<void()> action) {
    Button button;
    ApplyStyle(button, L"VPaste.CardMenuShortcut");
    SetCardShortcutIcon(button, artwork);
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
    CardArtwork::DualLayerGlyph const &artwork, winrt::hstring const &shortcut, std::function<void()> action) {
    MenuFlyoutItem item;
    item.Text(label);
    SetCardMenuItemIcon(item, artwork);
    item.KeyboardAcceleratorTextOverride(shortcut);
    DismissBeforeClick(item, flyout, std::move(action));
    return item;
}

PathIcon MakeImageTextIcon() {
    const auto combined = std::wstring{CardArtwork::ScanText.base} + CardArtwork::ScanText.accent;
    return HeaderIcon(combined.c_str());
}

MenuFlyoutItem MakeImageTextAction(MenuFlyout const &flyout, std::wstring const &hash,
    bool english, CardActionRequest const &request) {
    return MakeCardMenuItem(flyout, english ? vpaste::winui::Localized(L"Recognize text in image") : L"识别图片文字",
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
        extras.pastePlain = MakeCardShortcut(flyout, english ? vpaste::winui::Localized(L"Paste as plain text") : L"粘贴为纯文本",
            CardArtwork::PastePlain, plainShortcut, action(L"pastePlain"));
        shortcuts.Children().Append(extras.pastePlain);
    } else if (type == L"File") {
        shortcuts.Children().Append(MakeCardShortcut(flyout, english ? vpaste::winui::Localized(L"Copy containing folder") : L"复制所在目录",
            CardArtwork::CopyFolder, {}, action(L"copyFolder")));
        items.Append(MakeCardMenuItem(flyout, english ? vpaste::winui::Localized(L"Open containing folder") : L"打开所在目录",
            CardArtwork::OpenFolder, {}, action(L"openFolder")));
    }
    if (type == L"Image" || type == L"File") {
        extras.exportImage = MakeCardMenuItem(flyout, english ? vpaste::winui::Localized(L"Export image…") : L"导出图片…",
            CardArtwork::ExportImage, {}, action(L"exportPrepare"));
        extras.exportImage.IsEnabled(false);
        if (type == L"File") extras.exportImage.Visibility(Visibility::Collapsed);
        items.Append(extras.exportImage);
    }
    if (type == L"Color") {
        extras.colors = MenuFlyoutSubItem{};
        extras.colors.Text(english ? vpaste::winui::Localized(L"Copy color as") : L"复制颜色格式");
        SetCardMenuSubItemIcon(extras.colors, CardArtwork::CopyColor);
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
