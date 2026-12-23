#include <windows.h>
#undef GetCurrentTime
#include "WinUiLanguage.h"
#include "WinUiTagManager.h"
#include "WinUiAppearance.h"
#include "WinUiCardArtwork.h"
#include "WinUiHeaderArtwork.h"
#include "WinUiIconMotion.h"
#include "WinUiNameEmoji.h"

#include <algorithm>
#include <map>
#include <optional>
#include <utility>
#include <vector>

#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.h>
#include <winrt/Windows.UI.Text.h>
#ifdef _DEBUG
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Provider.h>
#include <winrt/Windows.Storage.h>
winrt::Windows::Foundation::IAsyncAction NextNativeFrame();
winrt::Windows::Foundation::IAsyncAction CaptureNativeView(winrt::Microsoft::UI::Xaml::FrameworkElement view,
    winrt::Windows::Storage::StorageFolder folder, winrt::hstring name);
#endif

namespace vpaste::winui {
namespace {

using namespace winrt::Microsoft::UI::Xaml;
using namespace winrt::Microsoft::UI::Xaml::Controls;
using namespace winrt::Microsoft::UI::Xaml::Media;
using namespace winrt::Windows::Data::Json;
using winrt::Windows::UI::Color;

struct TagSaveVisualSource : winrt::implements<TagSaveVisualSource, IAnimatedVisualSource2, IAnimatedVisualSource> {
    TagSaveVisualSource() {
        // Use the checked glyph's official press segment and play it back to
        // its resting frame on release. The SDK source is authored for CheckBox.
        const auto markers = source_.Markers();
        const auto normal = markers.Lookup(L"NormalOnToPressedOn_Start");
        const auto pressed = markers.Lookup(L"NormalOnToPressedOn_End");
        buttonMarkers_ = winrt::single_threaded_map<winrt::hstring, double>(std::map<winrt::hstring, double>{
            {L"Normal", normal},
            {L"NormalToPressed_Start", normal},
            {L"NormalToPressed_End", pressed},
            {L"PressedToNormal_Start", pressed},
            {L"PressedToNormal_End", normal},
        }).GetView();
    }

    auto Markers() const { return buttonMarkers_; }
    void SetColorProperty(winrt::hstring const &name, Color const &color) {
        source_.SetColorProperty(name, color);
    }
    IAnimatedVisual TryCreateAnimatedVisual(winrt::Microsoft::UI::Composition::Compositor const &compositor,
                                           winrt::Windows::Foundation::IInspectable &diagnostics) {
        return source_.TryCreateAnimatedVisual(compositor, diagnostics);
    }

private:
    AnimatedVisuals::AnimatedAcceptVisualSource source_;
    winrt::Windows::Foundation::Collections::IMapView<winrt::hstring, double> buttonMarkers_{nullptr};
};

TextBlock MakeText(const winrt::hstring &text, double size, bool bold = false) {
    TextBlock block;
    block.Text(text);
    block.FontSize(size);
    block.FontWeight(bold ? winrt::Windows::UI::Text::FontWeights::SemiBold()
                          : winrt::Windows::UI::Text::FontWeights::Normal());
    block.TextTrimming(TextTrimming::CharacterEllipsis);
    block.VerticalAlignment(VerticalAlignment::Center);
    ApplyStyle(block, size < 14 ? L"VPaste.Secondary" : L"VPaste.Body");
    return block;
}

Button MakeButton(const winrt::hstring &text, double minWidth = 64) {
    Button button;
    button.Content(winrt::box_value(text));
    button.MinWidth(minWidth);
    button.Height(32);
    button.Padding(Thickness{8, 0, 8, 0});
    button.FontSize(13);
    return button;
}

// Microsoft Fluent UI System Icons 的 Dismiss 24 Regular，与卡片图标使用同一 MIT 来源。
constexpr wchar_t DismissArtwork[] =
    L"M4.39705 4.55379L4.46967 4.46967C4.73594 4.2034 5.1526 4.1792 5.44621 4.39705L5.53033 4.46967L12 10.939"
    L"L18.4697 4.46967C18.7626 4.17678 19.2374 4.17678 19.5303 4.46967C19.8232 4.76256 19.8232 5.23744 19.5303 5.53033"
    L"L13.061 12L19.5303 18.4697C19.7966 18.7359 19.8208 19.1526 19.6029 19.4462L19.5303 19.5303"
    L"C19.2641 19.7966 18.8474 19.8208 18.5538 19.6029L18.4697 19.5303L12 13.061L5.53033 19.5303"
    L"C5.23744 19.8232 4.76256 19.8232 4.46967 19.5303C4.17678 19.2374 4.17678 18.7626 4.46967 18.4697"
    L"L10.939 12L4.46967 5.53033C4.2034 5.26406 4.1792 4.8474 4.39705 4.55379L4.46967 4.46967L4.39705 4.55379Z";

// 将卡片双层 Fluent 24 Regular 矢量路径合并为 16 DIP 列表图标，并复用一致的光学缩放参数。
PathIcon TagRowIcon(CardArtwork::DualLayerGlyph const &artwork, const wchar_t *foregroundResource = nullptr) {
    const auto path = std::wstring{artwork.base} + L" " + artwork.accent;
    return HeaderIconLayer(path.c_str(),
        HeaderIconMetrics{CompactIconSize, artwork.opticalScale, artwork.offsetX, artwork.offsetY},
        foregroundResource);
}

// 为删除图标按钮配置浅/深色克制警示红悬停与按压色，高对比度回退系统高亮文字色以匹配按钮高亮底色。
void SetDeleteHoverBrush(Button const &button) {
    button.Resources(Markup::XamlReader::Load(LR"(
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
            <ResourceDictionary.ThemeDictionaries>
                <ResourceDictionary x:Key="Light">
                    <SolidColorBrush x:Key="ButtonForegroundPointerOver" Color="#FFAE303B"/>
                    <SolidColorBrush x:Key="ButtonForegroundPressed" Color="#FF92242E"/>
                </ResourceDictionary>
                <ResourceDictionary x:Key="Dark">
                    <SolidColorBrush x:Key="ButtonForegroundPointerOver" Color="#FFF18C90"/>
                    <SolidColorBrush x:Key="ButtonForegroundPressed" Color="#FFE57378"/>
                </ResourceDictionary>
                <ResourceDictionary x:Key="HighContrast">
                    <SolidColorBrush x:Key="ButtonForegroundPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}"/>
                    <SolidColorBrush x:Key="ButtonForegroundPressed" Color="{ThemeResource SystemColorHighlightTextColor}"/>
                </ResourceDictionary>
            </ResourceDictionary.ThemeDictionaries>
        </ResourceDictionary>)").as<ResourceDictionary>());
}

bool TagRowAnimationsEnabled() {
#ifdef _DEBUG
    if (GetEnvironmentVariableW(L"VPASTE_WINUI_TEST_TAG_REDUCE_MOTION", nullptr, 0)) return false;
#endif
    return NativeAnimationsEnabled() && !HighContrastEnabled();
}

// 仅使用 XAML 门面属性播放 140ms 淡入与微位移，不直接操作底层视觉句柄，并在卸载时安全回收动画。
void AnimateTagRow(Border const &row, bool afterRemoval) {
    const auto motionKey = winrt::box_value(L"VPaste.TagRowMotion");
    row.Loaded([played = false, afterRemoval, motionKey](auto const &sender, auto const &) mutable {
        if (std::exchange(played, true) || !TagRowAnimationsEnabled()) return;
        const auto target = sender.as<Border>();
        const auto compositor = CompositionTarget::GetCompositorForCurrentThread();
        const auto &timing = CachedMotionTiming();
        const auto &curve = timing.easingEnter;
        const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
        const auto duration = std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
            std::chrono::milliseconds{140});
        auto fade = compositor.CreateScalarKeyFrameAnimation();
        fade.Target(L"Opacity"); fade.Duration(duration);
        fade.InsertKeyFrame(0, afterRemoval ? 0.85f : 0.35f); fade.InsertKeyFrame(1, 1, easing);
        auto move = compositor.CreateVector3KeyFrameAnimation();
        move.Target(L"Translation"); move.Duration(duration);
        move.InsertKeyFrame(0, {0, afterRemoval ? 4.f : 3.f, 0}); move.InsertKeyFrame(1, {0, 0, 0}, easing);
        auto motion = compositor.CreateAnimationGroup();
        motion.Add(fade); motion.Add(move);
        target.StartAnimation(motion);
        target.Resources().Insert(motionKey, motion);
    });
    row.Unloaded([motionKey](auto const &sender, auto const &) {
        const auto target = sender.as<Border>();
        const auto resources = target.Resources();
        if (const auto active = resources.TryLookup(motionKey)) {
            target.StopAnimation(active.as<winrt::Microsoft::UI::Composition::ICompositionAnimationBase>());
            resources.Remove(motionKey);
            target.Opacity(1);
            target.Translation({0, 0, 0});
        }
    });
}

struct Tag {
    std::int64_t id = 0;
    std::wstring name;
};

} // namespace

struct TagManager::Impl : std::enable_shared_from_this<TagManager::Impl> {
    Impl(RequestCallback requestCallback, CloseCallback closeCallback)
        : request(std::move(requestCallback)), close(std::move(closeCallback)) {}

    RequestCallback request;
    CloseCallback close;
    Grid root{nullptr};
    Grid header{nullptr};
    StackPanel rows{nullptr};
    TextBox addName{nullptr};
    TextBlock title{nullptr};
    TextBlock count{nullptr};
    TextBlock status{nullptr};
    TextBlock guidance{nullptr};
    StackPanel emptyState{nullptr};
    InfoBar feedback{nullptr};
    Button add{nullptr};
    Button addEmoji{nullptr};
    Button closeButton{nullptr};
    ScrollViewer list{nullptr};
    std::vector<Tag> tags;
    TextBox editingBox{nullptr};
    std::optional<std::int64_t> editingId;
    std::wstring editingName;
    std::optional<std::int64_t> confirmingDeleteId;
    std::optional<std::int64_t> focusTagId;
    std::wstring deletingName;
    ContentDialog confirmation{nullptr};
    std::wstring pendingOperation;
    winrt::hstring error;
    bool english = false;
    bool busy = false;
    bool showError = false;
    ElementTheme theme = ElementTheme::Default;

    winrt::hstring Text(const wchar_t *chinese, const wchar_t *englishText) const {
        return english ? winrt::hstring{vpaste::winui::Localized(englishText)} : winrt::hstring{chinese};
    }

    bool IsDark() const {
        if (theme == ElementTheme::Dark) return true;
        if (theme == ElementTheme::Light) return false;
        return root && root.ActualTheme() == ElementTheme::Dark;
    }

    void Build() {
        root = Grid{};
        root.Padding(UniformThickness(ManagementInset));
        root.RowDefinitions().Append(RowDefinition{});
        root.RowDefinitions().Append(RowDefinition{});
        root.RowDefinitions().Append(RowDefinition{});
        root.RowDefinitions().Append(RowDefinition{});
        root.RowDefinitions().Append(RowDefinition{});
        root.RowDefinitions().GetAt(0).Height(GridLength{1, GridUnitType::Auto});
        root.RowDefinitions().GetAt(1).Height(GridLength{1, GridUnitType::Auto});
        root.RowDefinitions().GetAt(2).Height(GridLength{1, GridUnitType::Star});
        root.RowDefinitions().GetAt(3).Height(GridLength{1, GridUnitType::Auto});
        root.RowDefinitions().GetAt(4).Height(GridLength{1, GridUnitType::Auto});

        header = Grid{};
        ApplyStyle(header, L"VPaste.AuxiliaryCaption");
        header.ColumnDefinitions().Append(ColumnDefinition{});
        header.ColumnDefinitions().Append(ColumnDefinition{});
        header.ColumnDefinitions().Append(ColumnDefinition{});
        header.ColumnDefinitions().GetAt(0).Width(GridLength{1, GridUnitType::Auto});
        header.ColumnDefinitions().GetAt(1).Width(GridLength{1, GridUnitType::Star});
        header.ColumnDefinitions().GetAt(2).Width(GridLength{1, GridUnitType::Auto});
        header.ColumnSpacing(8);
        header.MinHeight(40);
        title = MakeText(Text(L"管理标签", L"Manage tags"), 14, true);
        ApplyStyle(title, L"VPaste.AuxiliaryTitle");
        Grid::SetColumn(title, 1);
        header.Children().Append(title);
        closeButton = NamedIconButton(MakeAnimatedIcon(AnimatedVisuals::AnimatedBackVisualSource{}, Symbol::Back),
            Text(L"返回剪贴板", L"Back to clipboard"));
        BindAnimatedIcon(closeButton, AnimatedIconHover::Scale);
        auto weak = weak_from_this();
        closeButton.Click([weak](auto const &, auto const &) {
            if (auto self = weak.lock()) {
                if (!self->busy && self->close) self->close();
            }
        });
        header.Children().Append(closeButton);
        count = MakeText(L"", 12);
        Grid::SetColumn(count, 2);
        header.Children().Append(count);
        Grid::SetRow(header, 0);
        root.Children().Append(header);

        root.Unloaded([weak](auto const &, auto const &) {
            if (auto self = weak.lock(); self && self->confirmation) self->confirmation.Hide();
        });
        Grid addRow;
        addRow.ColumnSpacing(8);
        addRow.ColumnDefinitions().Append(ColumnDefinition{});
        addRow.ColumnDefinitions().Append(ColumnDefinition{});
        addRow.ColumnDefinitions().Append(ColumnDefinition{});
        addRow.ColumnDefinitions().GetAt(0).Width(GridLength{1, GridUnitType::Auto});
        addRow.ColumnDefinitions().GetAt(1).Width(GridLength{1, GridUnitType::Star});
        addRow.ColumnDefinitions().GetAt(2).Width(GridLength{1, GridUnitType::Auto});
        addRow.Margin(Thickness{0, 8, 0, 12});
        addName = TextBox{};
        addName.MaxLength(20);
        addName.MinHeight(32);
        addName.FontSize(13);
        addName.PlaceholderText(Text(L"输入标签名称", L"Enter a tag name"));
        addName.VerticalAlignment(VerticalAlignment::Center);
        addName.HorizontalAlignment(HorizontalAlignment::Stretch);
        Automation::AutomationProperties::SetName(addName, Text(L"新标签名称", L"New tag name"));
        addName.TextChanged([weak](auto const &sender, auto const &) {
            if (auto self = weak.lock()) {
                self->add.IsEnabled(!self->busy && !sender.as<TextBox>().Text().empty());
            }
        });
        addName.KeyDown([weak](auto const &, auto const &args) {
            if (static_cast<std::uint32_t>(args.OriginalKey()) == VK_PROCESSKEY) return;
            if (args.Key() == winrt::Windows::System::VirtualKey::Enter && !args.KeyStatus().WasKeyDown) {
                if (auto self = weak.lock()) self->CreateTag();
                args.Handled(true);
            }
        });
        addEmoji = NameEmojiButton(addName, english);
        BindIconMotion(addEmoji);
        addRow.Children().Append(addEmoji);
        Grid::SetColumn(addName, 1);
        addRow.Children().Append(addName);
        add = MakeButton(Text(L"添加", L"Add"), 68);
        add.VerticalAlignment(VerticalAlignment::Bottom);
        add.Style(Application::Current().Resources().Lookup(winrt::box_value(L"AccentButtonStyle")).as<Style>());
        add.IsEnabled(false);
        Automation::AutomationProperties::SetName(add, Text(L"添加标签", L"Add tag"));
        add.Click([weak](auto const &, auto const &) {
            if (auto self = weak.lock()) self->CreateTag();
        });
        Grid::SetColumn(add, 2);
        addRow.Children().Append(add);
        Grid::SetRow(addRow, 1);
        root.Children().Append(addRow);

        list = ScrollViewer{};
        list.VerticalScrollMode(ScrollMode::Enabled);
        list.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        list.HorizontalScrollMode(ScrollMode::Disabled);
        list.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
        rows = StackPanel{};
        rows.Spacing(4);
        list.Content(rows);
        const auto group = AuxiliaryGroup(list);
        group.Padding(UniformThickness(AuxiliaryGap));
        Grid::SetRow(group, 2);
        root.Children().Append(group);

        status = MakeText(L"", 12);
        feedback = InfoBar{};
        feedback.IsOpen(false);
        feedback.IsClosable(false);
        feedback.Margin(Thickness{0, 12, 0, 4});
        Grid::SetRow(feedback, 3);
        root.Children().Append(feedback);

        guidance = MakeText(
            Text(L"在剪贴项的操作菜单中添加标签，再从主面板按标签筛选。", L"Assign tags in an item's menu, then filter by tag in the main panel."),
            12);
        guidance.Margin(Thickness{0, 4, 0, 0});
        guidance.TextWrapping(TextWrapping::Wrap);
        Grid::SetRow(guidance, 4);
        root.Children().Append(guidance);
        emptyState = EmptyState(L"\uE8EC", Text(L"还没有标签", L"No tags yet"),
            Text(L"创建一个标签，让常用内容更容易找到。", L"Create a tag to keep frequently used items easy to find."));
        Grid::SetRow(emptyState, 2);
        root.Children().Append(emptyState);

        root.ActualThemeChanged([weak](auto const &, auto const &) {
            if (auto self = weak.lock()) self->ApplyTheme();
        });
        ApplyLanguage();
        ApplyTheme();
    }

    void Send(const wchar_t *operation, std::int64_t id = 0,
              const std::wstring &name = {}) {
        if (!request || busy) return;
        pendingOperation = operation;
        busy = true;
        showError = false;
        error = L"";
        status.Text(Text(L"正在处理…", L"Working…"));
        UpdateEnabled();
        RenderTags();
        try {
            if (!request(operation, id, name))
                SetError(std::wstring{Text(L"操作未能发送，请重试", L"Could not send this action; try again")});
        } catch (winrt::hresult_error const &failure) {
            SetError(std::wstring{failure.message()});
        }
    }

    void CreateTag() {
        if (busy || !addName) return;
        const auto name = addName.Text();
        if (name.empty()) {
            addName.Focus(FocusState::Programmatic);
            return;
        }
        Send(L"tagsCreate", 0, std::wstring{name});
    }

    void UpdateTag(std::int64_t id) {
        if (busy || !editingId || *editingId != id) return;
        if (!editingBox) return;
        const auto name = editingBox.Text();
        if (name.empty()) {
            editingBox.Focus(FocusState::Programmatic);
            return;
        }
        Send(L"tagsRename", id, std::wstring{name});
    }

    void CancelEdit() {
        focusTagId = editingId;
        editingId.reset();
        editingName.clear();
        RenderTags(focusTagId);
    }

    void LocalizeConfirmation() {
        if (!confirmation) return;
        confirmation.Title(winrt::box_value(Text(L"删除标签？", L"Delete tag?")));
        confirmation.Content(winrt::box_value(winrt::hstring{deletingName} + Text(
            L"\n不会删除剪贴板内容，但该标签会从所有剪贴项中移除。",
            L"\nClipboard content is kept; this tag is removed from all items.")));
        confirmation.PrimaryButtonText(Text(L"删除", L"Delete"));
        confirmation.CloseButtonText(Text(L"取消", L"Cancel"));
    }

    winrt::fire_and_forget ConfirmDelete(std::int64_t id, std::wstring name) {
        const auto lifetime = shared_from_this();
        if (busy || confirmingDeleteId || !root.IsLoaded()) co_return;
        confirmingDeleteId = id;
        deletingName = std::move(name);
        try {
            confirmation = MakeConfirmationDialog(root, L"", L"", L"", L"");
            LocalizeConfirmation();
            const auto result = co_await confirmation.ShowAsync();
            confirmation = nullptr;
            confirmingDeleteId.reset();
            deletingName.clear();
            if (root.IsLoaded() && result == ContentDialogResult::Primary && !busy &&
                std::any_of(tags.begin(), tags.end(), [id](const auto &tag) { return tag.id == id; })) {
                Send(L"tagsDelete", id);
            }
        } catch (const winrt::hresult_error &error) {
            confirmation = nullptr;
            confirmingDeleteId.reset();
            deletingName.clear();
            if (root.IsLoaded()) SetError(std::wstring{error.message()});
        }
    }

    void UpdateEnabled() {
        if (add) add.IsEnabled(!busy && !addName.Text().empty());
        if (addName) addName.IsEnabled(!busy);
        if (closeButton) closeButton.IsEnabled(!busy);
        if (confirmation) confirmation.IsPrimaryButtonEnabled(!busy && confirmingDeleteId &&
            std::any_of(tags.begin(), tags.end(), [this](const auto &tag) { return tag.id == *confirmingDeleteId; }));
    }

    void RenderTags(std::optional<std::int64_t> changedRow = {}, bool afterRemoval = false) {
        if (!rows) return;
        rows.Children().Clear();
        editingBox = nullptr;
        auto weak = weak_from_this();
        for (const auto &tag : tags) {
            Grid row;
            row.ColumnDefinitions().Append(ColumnDefinition{});
            row.ColumnDefinitions().Append(ColumnDefinition{});
            row.ColumnDefinitions().Append(ColumnDefinition{});
            row.ColumnDefinitions().GetAt(0).Width(GridLength{24, GridUnitType::Pixel});
            row.ColumnDefinitions().GetAt(1).Width(GridLength{1, GridUnitType::Star});
            row.ColumnDefinitions().GetAt(2).Width(GridLength{1, GridUnitType::Auto});
            row.ColumnSpacing(8);

            Grid details;
            details.ColumnSpacing(8);
            for (int column = 0; column < 3; ++column) {
                ColumnDefinition definition;
                definition.Width(GridLength{1, column == 0 ? GridUnitType::Star : GridUnitType::Auto});
                details.ColumnDefinitions().Append(definition);
            }
            Border surface;
            surface.Child(row);
            surface.Padding(Thickness{8, 4, 8, 4});
            surface.CornerRadius(UniformRadius(ManagementRowRadius));
            surface.BorderThickness(Thickness{1, 1, 1, 1});
            surface.MinHeight(42);
            if (changedRow == tag.id) AnimateTagRow(surface, afterRemoval);
            if (editingId == tag.id) {
                ColumnDefinition emojiColumn; emojiColumn.Width(GridLength{1, GridUnitType::Auto});
                details.ColumnDefinitions().InsertAt(0, emojiColumn);
                TextBox editName;
                editName.Text(editingName);
                editName.MaxLength(20);
                editName.MinHeight(32);
                editName.FontSize(13);
                editName.IsEnabled(!busy);
                Automation::AutomationProperties::SetName(editName, Text(L"编辑标签名称", L"Edit tag name"));
                editName.TextChanged([weak](auto const &sender, auto const &) {
                    if (auto self = weak.lock()) {
                        self->editingName = std::wstring{sender.as<TextBox>().Text()};
                    }
                });
                editName.Loaded([weak, id = tag.id](auto const &sender, auto const &) {
                    if (auto self = weak.lock(); self && !self->busy && self->editingId == id && self->editingBox == sender) {
                        const auto box = sender.as<TextBox>();
                        box.Focus(FocusState::Programmatic);
                        box.SelectAll();
                    }
                });
                editName.KeyDown([weak, id = tag.id](auto const &, auto const &args) {
                    if (static_cast<std::uint32_t>(args.OriginalKey()) == VK_PROCESSKEY) return;
                    if (auto self = weak.lock(); self && !self->busy && !args.KeyStatus().WasKeyDown) {
                        if (args.Key() == winrt::Windows::System::VirtualKey::Enter) {
                            self->UpdateTag(id);
                            args.Handled(true);
                        } else if (args.Key() == winrt::Windows::System::VirtualKey::Escape) {
                            self->CancelEdit();
                            args.Handled(true);
                        }
                    }
                });
                editingBox = editName;
                const auto editEmoji = NameEmojiButton(editName, english);
                BindIconMotion(editEmoji);
                details.Children().Append(editEmoji);
                Grid::SetColumn(editName, 1);
                details.Children().Append(editName);
                Button save = NamedIconButton(MakeAnimatedIcon(winrt::make<TagSaveVisualSource>(), Symbol::Accept),
                    Text(L"保存标签名称", L"Save tag name"));
                BindAnimatedIcon(save, AnimatedIconHover::Scale);
                save.IsEnabled(!busy);
                save.Click([weak, id = tag.id](auto const &, auto const &) {
                    if (auto self = weak.lock()) self->UpdateTag(id);
                });
                Grid::SetColumn(save, 2);
                details.Children().Append(save);
                Button cancel = NamedIconButton(HeaderIcon(DismissArtwork), Text(L"取消重命名", L"Cancel rename"));
                BindIconMotion(cancel);
                cancel.IsEnabled(!busy);
                cancel.Click([weak](auto const &, auto const &) {
                    if (auto self = weak.lock()) {
                        self->CancelEdit();
                    }
                });
                Grid::SetColumn(cancel, 3);
                details.Children().Append(cancel);
                Grid::SetColumnSpan(details, 3);
                row.Children().Append(details);
                ApplyStyle(surface, L"VPaste.SelectedSurface");
            } else {
                TextBlock name = MakeText(winrt::hstring{tag.name}, 14, true);
                name.MaxLines(2);
                name.TextWrapping(TextWrapping::Wrap);
                StackPanel actions;
                actions.Orientation(Orientation::Horizontal);
                actions.Spacing(6);
                actions.VerticalAlignment(VerticalAlignment::Center);
                Button rename = NamedIconButton(TagRowIcon(CardArtwork::Edit), Text(L"重命名标签", L"Rename tag"));
                BindIconMotion(rename);
                rename.IsEnabled(!busy);
                rename.Click([weak, id = tag.id, currentName = tag.name](auto const &, auto const &) {
                    if (auto self = weak.lock()) {
                        self->editingId = id;
                        self->editingName = currentName;
                        self->RenderTags(id);
                        if (self->editingBox) self->editingBox.SelectAll();
                    }
                });
                rename.Loaded([weak, id = tag.id](auto const &sender, auto const &) {
                    if (auto self = weak.lock(); self && !self->busy && self->focusTagId == id &&
                        sender.as<Button>().Focus(FocusState::Programmatic)) {
                        self->focusTagId.reset();
                    }
                });
                actions.Children().Append(rename);
                Button remove = NamedIconButton(TagRowIcon(CardArtwork::Delete), Text(L"删除标签", L"Delete tag"));
                SetDeleteHoverBrush(remove);
                BindIconMotion(remove);
                remove.IsEnabled(!busy);
                remove.Click([weak, id = tag.id, name = tag.name](auto const &, auto const &) {
                    if (auto self = weak.lock()) {
                        self->ConfirmDelete(id, name);
                    }
                });
                actions.Children().Append(remove);
                Grid::SetColumn(name, 1);
                Grid::SetColumn(actions, 2);
                row.Children().Append(name);
                row.Children().Append(actions);
                const auto prefix = TagRowIcon(CardArtwork::Tag, L"TextFillColorSecondaryBrush");
                prefix.VerticalAlignment(VerticalAlignment::Center);
                Automation::AutomationProperties::SetAccessibilityView(prefix, Automation::Peers::AccessibilityView::Raw);
                row.Children().Append(prefix);
                ApplyStyle(surface, L"VPaste.Surface");
            }
            rows.Children().Append(surface);
        }

        emptyState.Visibility(tags.empty() ? Visibility::Visible : Visibility::Collapsed);
        list.Visibility(tags.empty() ? Visibility::Collapsed : Visibility::Visible);
        count.Text(winrt::hstring{std::to_wstring(tags.size())} + Text(L" 个标签", L" tags"));
        ApplyTheme();
    }

    void ApplyLanguage() {
        title.Text(Text(L"管理标签", L"Manage tags"));
        NameIconButton(closeButton, Text(L"返回剪贴板", L"Back to clipboard"));
        LocalizeConfirmation();
        addName.PlaceholderText(Text(L"输入标签名称", L"Enter a tag name"));
        SetNameEmojiLanguage(addEmoji, english);
        Automation::AutomationProperties::SetName(addName, Text(L"新标签名称", L"New tag name"));
        add.Content(winrt::box_value(Text(L"添加", L"Add")));
        guidance.Text(Text(L"在剪贴项的操作菜单中添加标签，再从主面板按标签筛选。",
                            L"Assign tags in an item's menu, then filter by tag in the main panel."));
        emptyState.Children().GetAt(1).as<TextBlock>().Text(Text(L"还没有标签", L"No tags yet"));
        emptyState.Children().GetAt(2).as<TextBlock>().Text(Text(L"创建一个标签，让常用内容更容易找到。",
            L"Create a tag to keep frequently used items easy to find."));
        if (!showError) {
            status.Text(busy ? Text(L"正在处理…", L"Working…") : Text(L"", L""));
        }
        RenderTags();
    }

    void ApplyTheme() {
        if (!root) return;
        const bool dark = IsDark();
        if (confirmation) confirmation.RequestedTheme(dark ? ElementTheme::Dark : ElementTheme::Light);
        root.Background(WindowCanvasBackground());
        feedback.Severity(showError ? InfoBarSeverity::Error : InfoBarSeverity::Informational);
        feedback.Message(status.Text());
        feedback.IsOpen(!status.Text().empty());
    }

    void SetTags(JsonArray const &nextTags) {
        const auto previous = std::exchange(tags, {});
        for (std::uint32_t index = 0; index < nextTags.Size(); ++index) {
            const auto item = nextTags.GetObjectAt(index);
            const auto id = static_cast<std::int64_t>(item.GetNamedNumber(L"id", 0));
            const auto name = item.GetNamedString(L"name", L"");
            if (id > 0 && !name.empty()) tags.push_back(Tag{id, std::wstring{name}});
        }
        busy = false;
        showError = false;
        status.Text(Text(L"", L""));
        std::optional<std::int64_t> changedRow;
        const bool removed = pendingOperation == L"tagsDelete";
        if (pendingOperation == L"tagsCreate") {
            addName.Text(L"");
            const auto added = std::find_if(tags.begin(), tags.end(), [&](const auto &tag) {
                return std::none_of(previous.begin(), previous.end(), [&](const auto &old) { return old.id == tag.id; });
            });
            if (added != tags.end()) changedRow = added->id;
        } else if (pendingOperation == L"tagsRename") {
            focusTagId = editingId;
            changedRow = editingId;
            editingId.reset();
            editingName.clear();
        } else if (removed && tags.size() < previous.size() && !tags.empty()) {
            // 让移除位置后的首行轻移入位，保留其余行的静止状态。
            std::size_t index = 0;
            while (index < tags.size() && tags[index].id == previous[index].id) ++index;
            changedRow = tags[std::min(index, tags.size() - 1)].id;
        }
        pendingOperation.clear();
        UpdateEnabled();
        RenderTags(changedRow, removed);
    }

    void Refresh(bool force = false) {
        if (force) {
            busy = false;
            pendingOperation.clear();
            editingId.reset();
            editingName.clear();
            if (const auto dialog = std::exchange(confirmation, nullptr)) dialog.Hide();
        }
        Send(L"tagsList");
    }

    void SetError(const std::wstring &message) {
        busy = false;
        showError = true;
        pendingOperation.clear();
        status.Text(winrt::hstring{message});
        UpdateEnabled();
        RenderTags();
    }

    void SetLanguage(bool useEnglish) {
        english = useEnglish;
        ApplyLanguage();
        ApplyTheme();
    }

    void SetTheme(ElementTheme requestedTheme) {
        theme = requestedTheme;
        root.RequestedTheme(requestedTheme);
        ApplyTheme();
    }
};

TagManager::TagManager(RequestCallback request, CloseCallback close)
    : m_impl(std::make_shared<Impl>(std::move(request), std::move(close))) {
    m_impl->Build();
}

TagManager::~TagManager() = default;
TagManager::TagManager(TagManager &&) noexcept = default;
TagManager &TagManager::operator=(TagManager &&) noexcept = default;

FrameworkElement TagManager::Root() const {
    return m_impl ? m_impl->root : FrameworkElement{nullptr};
}

void TagManager::Refresh(bool force) {
    if (m_impl) m_impl->Refresh(force);
}

void TagManager::SetTags(JsonArray const &tags) {
    if (m_impl) m_impl->SetTags(tags);
}

void TagManager::SetError(const std::wstring &message) {
    if (m_impl) m_impl->SetError(message);
}

void TagManager::SetLanguage(bool english) {
    if (m_impl) m_impl->SetLanguage(english);
}

void TagManager::SetTheme(ElementTheme theme) {
    if (m_impl) m_impl->SetTheme(theme);
}

#ifdef _DEBUG
winrt::Windows::Foundation::IAsyncAction TestTagManagerRowPolish(FrameworkElement host, std::uint32_t &stage) {
    const auto fixture = host.as<Border>();
    std::wstring operation;
    TagManager manager([&](auto const &op, auto, auto const &) {
        operation = op;
        return std::uint64_t{1};
    }, [] {});
    manager.SetLanguage(true);
    manager.SetTheme(ElementTheme::Light);
    manager.SetTags(JsonArray::Parse(LR"([{"id":1,"name":"Documents"}])"));
    const auto root = manager.Root().as<Grid>();
    fixture.Child(root); co_await NextNativeFrame();
    const auto group = root.Children().GetAt(2).as<Border>();
    const auto rows = group.Child().as<ScrollViewer>().Content().as<StackPanel>();
    const auto row = [&] { return rows.Children().GetAt(0).as<Border>().Child().as<Grid>(); };
    const auto rowAction = [&](std::uint32_t index) { return row().Children().GetAt(1).as<StackPanel>().Children().GetAt(index).as<Button>(); };
    const auto checkIcon = [](IconElement const &element) {
        const auto icon = element.as<PathIcon>();
        winrt::check_hresult(icon.IsLoaded() && icon.Width() == CompactIconSize && icon.Height() == CompactIconSize && icon.Data() ? S_OK : E_FAIL);
    };
    const auto invoke = [](Button const &button) {
        Automation::Peers::ButtonAutomationPeer(button).GetPattern(Automation::Peers::PatternInterface::Invoke)
            .as<Automation::Provider::IInvokeProvider>().Invoke();
    };
    const auto motionKey = winrt::box_value(L"VPaste.TagRowMotion");
    stage = 3910;
    checkIcon(row().Children().GetAt(2).as<IconElement>());
    checkIcon(rowAction(0).Content().as<IconElement>());
    const auto remove = rowAction(1);
    const auto deleteIcon = remove.Content().as<PathIcon>();
    checkIcon(deleteIcon);
    for (const auto theme : {ElementTheme::Light, ElementTheme::Dark}) {
        manager.SetTheme(theme); co_await NextNativeFrame();
        winrt::check_hresult(VisualStateManager::GoToState(remove, L"PointerOver", false) ? S_OK : E_FAIL);
        co_await NextNativeFrame();
        const auto hover = deleteIcon.Foreground().as<SolidColorBrush>().Color();
        if (HighContrastEnabled()) {
            const auto system = GetSysColor(COLOR_HIGHLIGHTTEXT);
            winrt::check_hresult(hover == Color{255, GetRValue(system), GetGValue(system), GetBValue(system)} ? S_OK : E_FAIL);
        } else {
            const auto expected = theme == ElementTheme::Light ? Color{255, 174, 48, 59} : Color{255, 241, 140, 144};
            winrt::check_hresult(hover == expected ? S_OK : E_FAIL);
        }
        VisualStateManager::GoToState(remove, L"Normal", false);
    }
    stage = 3911;
    const auto rename = rowAction(0);
    rename.Focus(FocusState::Keyboard);
    invoke(rename); co_await NextNativeFrame();
    const auto editRow = row().Children().GetAt(0).as<Grid>();
    const auto input = editRow.Children().GetAt(1).as<TextBox>();
    const auto cancel = editRow.Children().GetAt(3).as<Button>();
    checkIcon(cancel.Content().as<IconElement>());
    winrt::check_hresult(input.Text() == L"Documents" && Input::FocusManager::GetFocusedElement(root.XamlRoot()) == input &&
        rows.Children().GetAt(0).as<Border>().Resources().HasKey(motionKey) == TagRowAnimationsEnabled() ? S_OK : E_FAIL);
    stage = 3912;
    invoke(cancel); co_await NextNativeFrame();
    winrt::check_hresult(Input::FocusManager::GetFocusedElement(root.XamlRoot()) == rowAction(0) &&
        rows.Children().GetAt(0).as<Border>().Resources().HasKey(motionKey) == TagRowAnimationsEnabled() ? S_OK : E_FAIL);
    manager.SetLanguage(false); co_await NextNativeFrame();
    winrt::check_hresult(Automation::AutomationProperties::GetName(rowAction(0)) == L"重命名标签" ? S_OK : E_FAIL);
    stage = 3913;
    const auto addRow = root.Children().GetAt(1).as<Grid>();
    addRow.Children().GetAt(1).as<TextBox>().Text(L"新标签"); co_await NextNativeFrame();
    invoke(addRow.Children().GetAt(2).as<Button>()); co_await NextNativeFrame();
    winrt::check_hresult(operation == L"tagsCreate" ? S_OK : E_FAIL);
    manager.SetTags(JsonArray::Parse(LR"([{"id":1,"name":"Documents"},{"id":2,"name":"新标签"}])"));
    co_await NextNativeFrame();
    winrt::check_hresult(rows.Children().Size() == 2 &&
        !rows.Children().GetAt(0).as<Border>().Resources().HasKey(motionKey) &&
        rows.Children().GetAt(1).as<Border>().Resources().HasKey(motionKey) == TagRowAnimationsEnabled() ? S_OK : E_FAIL);
    stage = 39131;
    // 校验删除标签后，接替位置的首行触发轻移微过渡且卸载旧行不残留动画。
    operation.clear();
    manager.SetTags(JsonArray::Parse(LR"([{"id":1,"name":"Documents"},{"id":2,"name":"新标签"},{"id":3,"name":"归档"}])"));
    co_await NextNativeFrame();
    winrt::check_hresult(rows.Children().Size() == 3 ? S_OK : E_FAIL);
    wchar_t path[MAX_PATH]{};
    const auto length = GetEnvironmentVariableW(L"VPASTE_WINUI_BATCH3_ARTIFACT_DIR", path, MAX_PATH);
    if (length > 0 && length < MAX_PATH) {
        const auto folder = co_await winrt::Windows::Storage::StorageFolder::GetFolderFromPathAsync(path);
        fixture.Child(nullptr);
        root.MaxWidth(520);
        Border plate;
        plate.Width(520);
        plate.Child(root);
        fixture.Child(plate);
        manager.SetTags(JsonArray::Parse(LR"([{"id":1,"name":"Design references"},{"id":2,"name":"📌 工作"},{"id":3,"name":"稍后处理"}])"));
        for (const bool dark : {false, true}) {
            plate.RequestedTheme(dark ? ElementTheme::Dark : ElementTheme::Light);
            plate.Background(SolidColorBrush{dark ? Color{255, 32, 32, 32} : Color{255, 243, 243, 243}});
            manager.SetLanguage(dark);
            manager.SetTheme(dark ? ElementTheme::Dark : ElementTheme::Light);
            co_await CaptureNativeView(plate, folder, dark ? L"tag-manager-dark.png" : L"tag-manager-light.png");
            invoke(rowAction(0)); co_await NextNativeFrame();
            co_await CaptureNativeView(plate, folder, dark ? L"tag-rename-dark.png" : L"tag-rename-light.png");
            invoke(row().Children().GetAt(0).as<Grid>().Children().GetAt(3).as<Button>());
            co_await NextNativeFrame();
        }
        plate.Child(nullptr);
    }
    fixture.Child(nullptr);
    stage = 3914;
}
#endif

} // namespace vpaste::winui
