#include <windows.h>
#undef GetCurrentTime
#include "WinUiLanguage.h"
#include "WinUiFilterEditor.h"
#include "WinUiAppearance.h"
#include "WinUiIconMotion.h"
#include "WinUiNameEmoji.h"
#include "WinUiEditorKeys.h"
#include "WinUiRichContent.h"

#include <algorithm>
#include <cwctype>
#include <iterator>
#include <set>
#include <utility>
#include <vector>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Media.Imaging.h>
#include <winrt/Windows.Foundation.Collections.h>
#ifdef _DEBUG
#include <cstdio>
#include <winrt/Microsoft.UI.Xaml.Automation.Peers.h>
#include <winrt/Microsoft.UI.Xaml.Automation.Provider.h>
#include <winrt/Windows.Storage.h>
winrt::Windows::Foundation::IAsyncAction NextNativeFrame();
winrt::Windows::Foundation::IAsyncAction CaptureNativeView(winrt::Microsoft::UI::Xaml::FrameworkElement view,
    winrt::Windows::Storage::StorageFolder folder, winrt::hstring name);
#endif

namespace vpaste::winui {
using namespace winrt::Microsoft::UI::Xaml;
using namespace winrt::Microsoft::UI::Xaml::Controls;
using namespace winrt::Windows::Data::Json;

#ifdef _DEBUG
winrt::Windows::Foundation::IAsyncAction TestTagManagerRowPolish(FrameworkElement host, std::uint32_t &stage);
winrt::Windows::Foundation::IAsyncAction TestOnboardingPager(FrameworkElement host, std::uint32_t &stage);
#endif

namespace {
winrt::hstring String(const JsonObject &object, const wchar_t *key, const wchar_t *fallback = L"") {
    const auto value = object.GetNamedValue(key, nullptr);
    return value && value.ValueType() == JsonValueType::String ? value.GetString() : winrt::hstring{fallback};
}
JsonObject Object(const JsonObject &object, const wchar_t *key) {
    const auto value = object.GetNamedValue(key, nullptr);
    return value && value.ValueType() == JsonValueType::Object ? value.GetObject() : JsonObject{};
}
TextBlock Label(const winrt::hstring &text, bool title = false) {
    TextBlock label;
    label.Text(text);
    label.TextWrapping(TextWrapping::Wrap);
    ApplyStyle(label, title ? L"VPaste.CompactTitle" : L"VPaste.Secondary");
    return label;
}
Button Action(const winrt::hstring &text, bool primary = false) {
    Button button;
    StyleAuxiliaryAction(button, primary);
    button.Content(winrt::box_value(text));
    return button;
}
std::wstring Lower(std::wstring value) {
    std::transform(value.begin(), value.end(), value.begin(), [](wchar_t c) { return std::towlower(c); });
    return value;
}

// 按需构建局部紧凑芯片样式（分段拼接规避 MSVC 单字面量上限，不缓存静态 WinRT 对象）。
ResourceDictionary FilterTypeChipResources() {
    std::wstring xaml = LR"(
        <ResourceDictionary xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
                            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
            <ResourceDictionary.ThemeDictionaries>
                <ResourceDictionary x:Key="Light">
                    <SolidColorBrush x:Key="FilterChipBg" Color="#B3FFFFFF"/>
                    <SolidColorBrush x:Key="FilterChipBgOver" Color="#80F6F6F6"/>
                    <SolidColorBrush x:Key="FilterChipBgPressed" Color="#4DF0F0F0"/>
                    <SolidColorBrush x:Key="FilterChipBorder" Color="#14000000"/>
                    <SolidColorBrush x:Key="FilterChipFg" Color="#E4000000"/>
                    <SolidColorBrush x:Key="FilterChipFgOver" Color="#E4000000"/>
                    <SolidColorBrush x:Key="FilterChipCheckedAccent" Color="{ThemeResource SystemAccentColorDark1}"/>
                    <SolidColorBrush x:Key="FilterChipCheckedFg" Color="{ThemeResource SystemAccentColorDark2}"/>
                    <x:Double x:Key="FilterChipCheckedFillOpacity">0.12</x:Double>
                </ResourceDictionary>
                <ResourceDictionary x:Key="Dark">
                    <SolidColorBrush x:Key="FilterChipBg" Color="#10FFFFFF"/>
                    <SolidColorBrush x:Key="FilterChipBgOver" Color="#18FFFFFF"/>
                    <SolidColorBrush x:Key="FilterChipBgPressed" Color="#0AFFFFFF"/>
                    <SolidColorBrush x:Key="FilterChipBorder" Color="#1CFFFFFF"/>
                    <SolidColorBrush x:Key="FilterChipFg" Color="#FFFFFFFF"/>
                    <SolidColorBrush x:Key="FilterChipFgOver" Color="#FFFFFFFF"/>
                    <SolidColorBrush x:Key="FilterChipCheckedAccent" Color="{ThemeResource SystemAccentColorLight2}"/>
                    <SolidColorBrush x:Key="FilterChipCheckedFg" Color="{ThemeResource SystemAccentColorLight3}"/>
                    <x:Double x:Key="FilterChipCheckedFillOpacity">0.18</x:Double>
                </ResourceDictionary>
                <ResourceDictionary x:Key="HighContrast">
                    <SolidColorBrush x:Key="FilterChipBg" Color="{ThemeResource SystemColorButtonFaceColor}"/>
                    <SolidColorBrush x:Key="FilterChipBgOver" Color="{ThemeResource SystemColorHighlightColor}"/>
                    <SolidColorBrush x:Key="FilterChipBgPressed" Color="{ThemeResource SystemColorHighlightColor}"/>
                    <SolidColorBrush x:Key="FilterChipBorder" Color="{ThemeResource SystemColorButtonTextColor}"/>
                    <SolidColorBrush x:Key="FilterChipFg" Color="{ThemeResource SystemColorButtonTextColor}"/>
                    <SolidColorBrush x:Key="FilterChipFgOver" Color="{ThemeResource SystemColorHighlightTextColor}"/>
                    <SolidColorBrush x:Key="FilterChipCheckedAccent" Color="{ThemeResource SystemColorHighlightColor}"/>
                    <SolidColorBrush x:Key="FilterChipCheckedFg" Color="{ThemeResource SystemColorHighlightTextColor}"/>
                    <x:Double x:Key="FilterChipCheckedFillOpacity">1.0</x:Double>
                </ResourceDictionary>
            </ResourceDictionary.ThemeDictionaries>)";
    xaml += LR"(
            <Style x:Key="FilterTypeChipStyle" TargetType="RadioButton">
                <Setter Property="MinWidth" Value="82"/>
                <Setter Property="MinHeight" Value="32"/>
                <Setter Property="Padding" Value="6,4"/>
                <Setter Property="CornerRadius" Value="6"/>
                <Setter Property="HorizontalAlignment" Value="Stretch"/>
                <Setter Property="HorizontalContentAlignment" Value="Center"/>
                <Setter Property="VerticalContentAlignment" Value="Center"/>
                <Setter Property="UseSystemFocusVisuals" Value="True"/>
                <Setter Property="Foreground" Value="{ThemeResource FilterChipFg}"/>
                <Setter Property="Template">
                    <Setter.Value>
                        <ControlTemplate TargetType="RadioButton">
                            <Grid x:Name="ChipRoot" CornerRadius="{TemplateBinding CornerRadius}"
                                  Background="{ThemeResource FilterChipBg}"
                                  BorderBrush="{ThemeResource FilterChipBorder}"
                                  BorderThickness="1"
                                  Control.IsTemplateFocusTarget="True">
                                <Border x:Name="SelectedFill" CornerRadius="{TemplateBinding CornerRadius}"
                                        Background="{ThemeResource FilterChipCheckedAccent}"
                                        Opacity="0" IsHitTestVisible="False"/>
                                <ContentPresenter x:Name="ContentPresenter"
                                                  Content="{TemplateBinding Content}"
                                                  ContentTemplate="{TemplateBinding ContentTemplate}"
                                                  Foreground="{TemplateBinding Foreground}"
                                                  Padding="{TemplateBinding Padding}"
                                                  HorizontalAlignment="{TemplateBinding HorizontalContentAlignment}"
                                                  VerticalAlignment="{TemplateBinding VerticalContentAlignment}"/>
                                <VisualStateManager.VisualStateGroups>
                                    <VisualStateGroup x:Name="CommonStates">
                                        <VisualState x:Name="Normal"/>
                                        <VisualState x:Name="PointerOver">
                                            <VisualState.Setters>
                                                <Setter Target="ChipRoot.Background" Value="{ThemeResource FilterChipBgOver}"/>
                                                <Setter Target="ContentPresenter.Foreground" Value="{ThemeResource FilterChipFgOver}"/>
                                            </VisualState.Setters>
                                        </VisualState>
                                        <VisualState x:Name="Pressed">
                                            <VisualState.Setters>
                                                <Setter Target="ChipRoot.Background" Value="{ThemeResource FilterChipBgPressed}"/>
                                                <Setter Target="ContentPresenter.Foreground" Value="{ThemeResource FilterChipFgOver}"/>
                                            </VisualState.Setters>
                                        </VisualState>
                                        <VisualState x:Name="Disabled">
                                            <VisualState.Setters>
                                                <Setter Target="ChipRoot.Opacity" Value="0.45"/>
                                            </VisualState.Setters>
                                        </VisualState>
                                    </VisualStateGroup>
                                    <VisualStateGroup x:Name="CheckStates">
                                        <VisualState x:Name="Checked">
                                            <VisualState.Setters>
                                                <Setter Target="SelectedFill.Opacity" Value="{ThemeResource FilterChipCheckedFillOpacity}"/>
                                                <Setter Target="ChipRoot.BorderBrush" Value="{ThemeResource FilterChipCheckedAccent}"/>
                                                <Setter Target="ContentPresenter.Foreground" Value="{ThemeResource FilterChipCheckedFg}"/>
                                                <Setter Target="ContentPresenter.FontWeight" Value="SemiBold"/>
                                            </VisualState.Setters>
                                        </VisualState>
                                        <VisualState x:Name="Unchecked"/>
                                        <VisualState x:Name="Indeterminate"/>
                                    </VisualStateGroup>
                                </VisualStateManager.VisualStateGroups>
                            </Grid>
                        </ControlTemplate>
                    </Setter.Value>
                </Setter>
            </Style>
        </ResourceDictionary>)";
    return Markup::XamlReader::Load(winrt::hstring{xaml}).as<ResourceDictionary>();
}

struct TypeOption { const wchar_t *value; const wchar_t *emoji; const wchar_t *chinese; const wchar_t *english; };
constexpr TypeOption TypeOptions[] = {
    {L"", L"", L"不限", L"Any"},
    {L"Text", L"📝", L"文本", L"Text"},
    {L"Image", L"🖼️", L"图片", L"Image"},
    {L"File", L"📁", L"文件", L"File"},
    {L"Link", L"🔗", L"链接", L"Link"},
    {L"Color", L"🎨", L"颜色", L"Color"},
};
// Kept in parity with appSource.ts and the shipping language packs by a unit test.
struct AppSourceName { const wchar_t *source; const wchar_t *chinese; const wchar_t *english; };
constexpr AppSourceName AppSourceNames[] = {
    {L"360chrome", L"360安全浏览器", L"360 Secure Browser"},
    {L"360se", L"360安全浏览器", L"360 Secure Browser"},
    {L"acrobat", L"Adobe Acrobat", L"Adobe Acrobat"},
    {L"acrord32", L"Adobe Acrobat Reader", L"Adobe Acrobat Reader"},
    {L"chrome", L"Google Chrome", L"Google Chrome"},
    {L"cursor", L"Cursor", L"Cursor"},
    {L"dingtalk", L"钉钉", L"DingTalk"},
    {L"discord", L"Discord", L"Discord"},
    {L"everything", L"Everything", L"Everything"},
    {L"excel", L"Microsoft Excel", L"Microsoft Excel"},
    {L"explorer", L"文件资源管理器", L"File Explorer"},
    {L"feishu", L"飞书", L"Feishu"},
    {L"firefox", L"Firefox", L"Firefox"},
    {L"idea64", L"IntelliJ IDEA", L"IntelliJ IDEA"},
    {L"lark", L"Lark", L"Lark"},
    {L"listary", L"Listary", L"Listary"},
    {L"msedge", L"Microsoft Edge", L"Microsoft Edge"},
    {L"notepad3", L"Notepad3", L"Notepad3"},
    {L"notion", L"Notion", L"Notion"},
    {L"obs", L"OBS Studio", L"OBS Studio"},
    {L"obs studio", L"OBS Studio", L"OBS Studio"},
    {L"obs64", L"OBS Studio", L"OBS Studio"},
    {L"obsidian", L"Obsidian", L"Obsidian"},
    {L"onenote", L"Microsoft OneNote", L"Microsoft OneNote"},
    {L"photoshop", L"Adobe Photoshop", L"Adobe Photoshop"},
    {L"pixpin", L"PixPin", L"PixPin"},
    {L"potplayer", L"PotPlayer", L"PotPlayer"},
    {L"potplayermini64", L"PotPlayer", L"PotPlayer"},
    {L"powerpnt", L"Microsoft PowerPoint", L"Microsoft PowerPoint"},
    {L"pycharm64", L"PyCharm", L"PyCharm"},
    {L"qq", L"QQ", L"QQ"},
    {L"slack", L"Slack", L"Slack"},
    {L"snipaste", L"Snipaste", L"Snipaste"},
    {L"sumatrapdf", L"SumatraPDF", L"SumatraPDF"},
    {L"tabby", L"Tabby", L"Tabby"},
    {L"teams", L"Microsoft Teams", L"Microsoft Teams"},
    {L"telegram", L"Telegram", L"Telegram"},
    {L"ticktick", L"滴答清单", L"TickTick"},
    {L"tim", L"TIM", L"TIM"},
    {L"vpaste", L"vPaste", L"vPaste"},
    {L"wechat", L"微信", L"WeChat"},
    {L"weixin", L"微信", L"WeChat"},
    {L"winword", L"Microsoft Word", L"Microsoft Word"},
    {L"wxwork", L"企业微信", L"WeCom"},
};
}

struct FilterEditor::Impl : std::enable_shared_from_this<FilterEditor::Impl> {
    struct App { std::wstring source; std::wstring icon; };
    Request request;
    Saved saved;
    Flyout flyout{nullptr};
    std::function<void()> returnFocus;
    Grid root{nullptr};
    StackPanel form{nullptr}, sourceRows{nullptr}, actions{nullptr};
    TextBox name{nullptr}, amount{nullptr}, sourceSearch{nullptr};
    RadioButtons type{nullptr};
    ComboBox favorite{nullptr}, unit{nullptr};
    TextBlock title{nullptr}, nameLabel{nullptr}, sourceLabel{nullptr}, error{nullptr};
    Button emoji{nullptr}, save{nullptr}, cancel{nullptr}, close{nullptr};
    DropDownButton sourceButton{nullptr};
    JsonObject draft;
    std::wstring originalName, operation;
    std::vector<App> apps;
    std::set<std::wstring> selectedSources;
    std::uint64_t pending = 0, sourcesRequest = 0;
    bool english = false, busy = false, active = false;
    static constexpr const wchar_t *units[] = {L"minute", L"hour", L"day", L"week", L"month"};
    Impl(Request r, Saved s) : request(std::move(r)), saved(std::move(s)) {}

    void Hide() {
        active = false; pending = 0; sourcesRequest = 0; busy = false;
        if (sourceButton && sourceButton.Flyout()) sourceButton.Flyout().Hide();
        CloseEditorFlyout(std::exchange(flyout, nullptr), std::exchange(returnFocus, {}));
    }

    winrt::hstring Text(const wchar_t *zh, const wchar_t *en) const { return english ? vpaste::winui::Localized(en) : zh; }
    void SetError(const winrt::hstring &message) {
        error.Text(message);
        error.Visibility(message.empty() ? Visibility::Collapsed : Visibility::Visible);
    }
    void SetFormEnabled(bool value) {
        sourceButton.IsEnabled(value);
        for (const auto &input : {name, amount, sourceSearch}) input.IsEnabled(value);
        type.IsEnabled(value);
        for (const auto &choice : {favorite, unit}) choice.IsEnabled(value);
        for (const auto &row : sourceRows.Children()) if (const auto control = row.try_as<Control>()) control.IsEnabled(value);
    }
    void SetBusy(bool value) {
        busy = value;
        SetFormEnabled(!value);
        for (const auto &button : {save, cancel, close}) button.IsEnabled(!value);
    }
    ComboBox Choice(const winrt::hstring &header, const std::vector<winrt::hstring> &labels, int selected) {
        ComboBox control;
        control.Header(winrt::box_value(header));
        control.HorizontalAlignment(HorizontalAlignment::Stretch);
        control.MinHeight(32);
        control.FontSize(13);
        Automation::AutomationProperties::SetName(control, header);
        for (const auto &label : labels) control.Items().Append(winrt::box_value(label));
        control.SelectedIndex(selected);
        return control;
    }
    TextBox Input(const winrt::hstring &header) {
        TextBox input;
        input.Header(winrt::box_value(header));
        input.MinHeight(32);
        input.FontSize(13);
        Automation::AutomationProperties::SetName(input, header);
        return input;
    }
    void LocalizeTypeOptions() {
        const auto header = Text(L"类型", L"Type");
        type.Header(winrt::box_value(header));
        Automation::AutomationProperties::SetName(type, header);
        for (std::uint32_t index = 0; index < std::size(TypeOptions); ++index) {
            const auto &option = TypeOptions[index];
            const auto choice = type.Items().GetAt(index).as<RadioButton>();
            const auto label = Text(option.chinese, option.english);
            if (option.emoji[0] == L'\0') {
                choice.Content().as<TextBlock>().Text(label);
            } else {
                choice.Content().as<StackPanel>().Children().GetAt(1).as<TextBlock>().Text(label);
            }
            Automation::AutomationProperties::SetName(choice, label);
        }
    }
    void BuildTypeOptions(winrt::hstring const &selectedValue) {
        type = RadioButtons{};
        type.MaxColumns(3);
        type.HorizontalAlignment(HorizontalAlignment::Stretch);
        const auto chipResources = FilterTypeChipResources();
        type.Resources().MergedDictionaries().Append(chipResources);
        const auto chipStyle = chipResources.Lookup(winrt::box_value(L"FilterTypeChipStyle")).as<Style>();
        Automation::AutomationProperties::SetAutomationId(type, L"filter-content-type");
        int selected = 0;
        for (std::uint32_t index = 0; index < std::size(TypeOptions); ++index) {
            const auto &option = TypeOptions[index];
            RadioButton choice;
            choice.Style(chipStyle);
            // 「不限」芯片保持清爽纯文字居中；其余 5 类内容使用彩色 Emoji 与文字水平居中排布。
            if (option.emoji[0] == L'\0') {
                TextBlock label;
                label.FontSize(13);
                label.HorizontalAlignment(HorizontalAlignment::Center);
                label.VerticalAlignment(VerticalAlignment::Center);
                label.TextTrimming(TextTrimming::CharacterEllipsis);
                choice.Content(label);
            } else {
                StackPanel content;
                content.Orientation(Orientation::Horizontal);
                content.Spacing(5);
                content.HorizontalAlignment(HorizontalAlignment::Center);
                content.VerticalAlignment(VerticalAlignment::Center);
                TextBlock emojiGlyph;
                emojiGlyph.Text(option.emoji);
                emojiGlyph.FontSize(14);
                emojiGlyph.IsColorFontEnabled(true);
                emojiGlyph.VerticalAlignment(VerticalAlignment::Center);
                Automation::AutomationProperties::SetAccessibilityView(emojiGlyph, Automation::Peers::AccessibilityView::Raw);
                content.Children().Append(emojiGlyph);
                TextBlock label;
                label.FontSize(13);
                label.VerticalAlignment(VerticalAlignment::Center);
                label.TextTrimming(TextTrimming::CharacterEllipsis);
                content.Children().Append(label);
                choice.Content(content);
            }
            type.Items().Append(choice);
            if (selectedValue == option.value) selected = static_cast<int>(index);
        }
        LocalizeTypeOptions();
        type.SelectedIndex(selected);
    }
    winrt::hstring SourceName(std::wstring const &source) const {
        const auto first = source.find_first_not_of(L" \t\r\n\f\v\uFEFF");
        if (first == std::wstring::npos) return L"";
        auto name = source.substr(first, source.find_last_not_of(L" \t\r\n\f\v\uFEFF") - first + 1);
        if (Lower(name).ends_with(L".exe")) name.resize(name.size() - 4);
        const auto normalized = Lower(name);
        for (const auto &app : AppSourceNames)
            if (normalized == app.source) return english ? app.english : app.chinese;
        return winrt::hstring{name};
    }
    Grid SourceIcon(std::wstring const &path) const {
        Grid icon; icon.Width(20); icon.Height(20);
        icon.VerticalAlignment(VerticalAlignment::Center);
        Automation::AutomationProperties::SetAccessibilityView(icon, Automation::Peers::AccessibilityView::Raw);
        auto fallback = Glyph(L"\uE7F4"); fallback.FontSize(16); icon.Children().Append(fallback);
        if (!path.empty()) {
            try {
                Image image; image.Width(20); image.Height(20); image.Stretch(Media::Stretch::Uniform);
                Media::Imaging::BitmapImage bitmap; bitmap.DecodePixelWidth(40); bitmap.UriSource(LocalAssetUri(winrt::hstring{path}));
                image.ImageOpened([fallback](auto const &, auto const &) { fallback.Visibility(Visibility::Collapsed); });
                image.ImageFailed([](auto const &sender, auto const &) { sender.as<Image>().Visibility(Visibility::Collapsed); });
                image.Source(bitmap); icon.Children().Append(image);
            } catch (winrt::hresult_error const &) { /* Keep an unmasked native placeholder for missing icons. */ }
        }
        return icon;
    }
    void SourceSummary() {
        sourceLabel.Text(Text(L"来源应用", L"Source app"));
        const auto summary = selectedSources.empty() ? Text(L"不限", L"Any")
            : selectedSources.size() == 1 ? SourceName(*selectedSources.begin())
            : english ? winrt::hstring{vpaste::winui::FormatLabel(L"{count} apps selected", L"{count}", std::to_wstring(selectedSources.size()))}
            : L"已选择 " + winrt::to_hstring(selectedSources.size()) + L" 个应用";
        Grid content; content.ColumnSpacing(6);
        for (auto const &selected : selectedSources) {
            if (content.ColumnDefinitions().Size() == 2) break;
            const auto app = std::find_if(apps.begin(), apps.end(), [&](auto const &option) { return option.source == selected; });
            const auto icon = SourceIcon(app == apps.end() ? std::wstring{} : app->icon);
            Grid::SetColumn(icon, content.ColumnDefinitions().Size());
            ColumnDefinition column; column.Width(GridLength{1, GridUnitType::Auto});
            content.ColumnDefinitions().Append(column); content.Children().Append(icon);
        }
        TextBlock label; label.Text(summary); label.FontSize(13); label.VerticalAlignment(VerticalAlignment::Center);
        label.TextTrimming(TextTrimming::CharacterEllipsis);
        label.MaxLines(1);
        Automation::AutomationProperties::SetAutomationId(label, L"filter-source-summary");
        Grid::SetColumn(label, content.ColumnDefinitions().Size());
        content.ColumnDefinitions().Append(ColumnDefinition{});
        content.Children().Append(label); sourceButton.Content(content);
        Automation::AutomationProperties::SetName(sourceButton, sourceLabel.Text() + L": " + summary);
        ToolTipService::SetToolTip(sourceButton, winrt::box_value(summary));
        if (sourceRows.Children().Size())
            sourceRows.Children().GetAt(0).as<CheckBox>().IsChecked(selectedSources.empty());
    }
    void RenderSources() {
        sourceRows.Children().Clear();
        const auto search = Lower(std::wstring{sourceSearch.Text()});
        auto weak = weak_from_this();
        CheckBox any; any.Content(winrt::box_value(Text(L"不限", L"Any")));
        any.IsChecked(selectedSources.empty()); any.MinHeight(36);
        any.Checked([weak](auto const &, auto const &) {
            if (const auto self = weak.lock(); self && !self->busy) {
                self->selectedSources.clear(); self->RenderSources();
            }
        });
        any.Unchecked([weak](auto const &, auto const &) {
            if (const auto self = weak.lock(); self && !self->busy && self->selectedSources.empty())
                self->SourceSummary();
        });
        sourceRows.Children().Append(any);
        for (const auto &app : apps) {
            const auto displayName = SourceName(app.source);
            if (!search.empty() && Lower(app.source).find(search) == std::wstring::npos &&
                Lower(std::wstring{displayName}).find(search) == std::wstring::npos) continue;
            CheckBox check;
            check.IsEnabled(!busy);
            check.MinHeight(36);
            check.HorizontalAlignment(HorizontalAlignment::Stretch);
            check.HorizontalContentAlignment(HorizontalAlignment::Stretch);
            check.IsChecked(selectedSources.count(app.source) > 0);
            Automation::AutomationProperties::SetName(check, displayName);
            Grid content; content.ColumnSpacing(8);
            ColumnDefinition lead; lead.Width(GridLength{1, GridUnitType::Auto});
            content.ColumnDefinitions().Append(lead); content.ColumnDefinitions().Append(ColumnDefinition{});
            content.Children().Append(SourceIcon(app.icon));
            auto label = Label(displayName);
            ApplyStyle(label, L"VPaste.Body"); label.FontSize(13);
            label.VerticalAlignment(VerticalAlignment::Center);
            Grid::SetColumn(label, 1);
            content.Children().Append(label);
            check.Content(content);
            ToolTipService::SetToolTip(check, winrt::box_value(app.source));
            check.Checked([weak, source = app.source](auto const &, auto const &) {
                if (auto self = weak.lock()) { self->selectedSources.insert(source); self->SourceSummary(); }
            });
            check.Unchecked([weak, source = app.source](auto const &, auto const &) {
                if (auto self = weak.lock()) { self->selectedSources.erase(source); self->SourceSummary(); }
            });
            sourceRows.Children().Append(check);
        }
        if (sourceRows.Children().Size() == 1)
            sourceRows.Children().Append(Label(Text(L"没有匹配的近期应用", L"No matching recent apps")));
        SourceSummary();
    }
    void Send(const wchar_t *operation, JsonObject payload) {
        if (!active || busy || !request) return;
        SetError(L"");
        SetBusy(true);
        this->operation = operation;
        try {
            pending = request(operation, payload);
            if (!pending) {
                SetBusy(false);
                SetError(Text(L"保存请求未发送，请重试", L"Could not send the save request. Try again."));
            }
        } catch (const winrt::hresult_error &failure) {
            pending = 0; SetBusy(false); SetError(failure.message());
        }
    }
    void ApplyLanguage(bool useEnglish) {
        english = useEnglish;
        if (!active || !root) return;
        const bool isAdd = String(draft, L"id").empty();
        if (title) title.Text(isAdd ? Text(L"添加标签", L"Add Tab") : Text(L"编辑标签", L"Edit Tab"));
        if (close) NameIconButton(close, Text(L"关闭", L"Close"));
        if (nameLabel) nameLabel.Text(Text(L"名称", L"Name"));
        if (name) Automation::AutomationProperties::SetName(name, Text(L"名称", L"Name"));
        if (emoji) SetNameEmojiLanguage(emoji, english);
        auto replaceChoice = [](ComboBox const &box, winrt::hstring const &header, const std::vector<winrt::hstring> &labels) {
            if (!box) return;
            const auto selected = box.SelectedIndex();
            box.Header(winrt::box_value(header));
            Automation::AutomationProperties::SetName(box, header);
            box.Items().Clear();
            for (const auto &label : labels) box.Items().Append(winrt::box_value(label));
            box.SelectedIndex(selected);
        };
        LocalizeTypeOptions();
        replaceChoice(favorite, Text(L"收藏状态", L"Favorite State"),
            {Text(L"不限", L"Any"), Text(L"仅收藏", L"Favorites only"), Text(L"未收藏", L"Not favorite")});
        replaceChoice(unit, Text(L"单位", L"Unit"),
            {Text(L"分钟", L"Minutes"), Text(L"小时", L"Hours"), Text(L"天", L"Days"), Text(L"周", L"Weeks"), Text(L"月", L"Months")});
        if (amount) {
            const auto recentLabel = Text(L"最近", L"Recent");
            amount.Header(winrt::box_value(recentLabel));
            amount.PlaceholderText(Text(L"不限", L"Any time"));
            Automation::AutomationProperties::SetName(amount, recentLabel);
        }
        if (sourceButton) Automation::AutomationProperties::SetName(sourceButton, Text(L"来源应用", L"Source app"));
        if (sourceSearch) {
            sourceSearch.PlaceholderText(Text(L"筛选近 7 天的来源应用", L"Find source apps from the last 7 days"));
            Automation::AutomationProperties::SetName(sourceSearch, Text(L"筛选来源应用", L"Find source apps"));
        }
        if (cancel) cancel.Content(winrt::box_value(Text(L"取消", L"Cancel")));
        if (save) save.Content(winrt::box_value(Text(L"保存", L"Save")));
        RenderSources();
    }

    void Save() {
        if (!active || busy) return;
        const auto text = std::wstring{name.Text()};
        if (text.find_first_not_of(L" \t\r\n") == std::wstring::npos) name.Text(Text(L"新筛选", L"New filter"));
        else if (text.size() > 20 && text != originalName) {
            SetError(Text(L"请输入 1–20 个字符的筛选名称", L"Use a filter name of 1–20 characters")); name.Focus(FocusState::Programmatic); return;
        }
        // Clone rather than mutate the active tab before persistence succeeds.
        auto next = JsonObject::Parse(draft.Stringify());
        next.Insert(L"name", JsonValue::CreateStringValue(name.Text()));
        auto filter = Object(next, L"filter");
        filter.Insert(L"itemType", JsonValue::CreateStringValue(TypeOptions[std::max(0, type.SelectedIndex())].value));
        constexpr const wchar_t *favorites[] = {L"any", L"yes", L"no"};
        filter.Insert(L"favorite", JsonValue::CreateStringValue(favorites[std::max(0, favorite.SelectedIndex())]));
        filter.Insert(L"relativeAmount", JsonValue::CreateStringValue(amount.Text()));
        filter.Insert(L"relativeUnit", JsonValue::CreateStringValue(units[std::max(0, unit.SelectedIndex())]));
        JsonArray sources;
        for (const auto &source : selectedSources) sources.Append(JsonValue::CreateStringValue(source));
        filter.Insert(L"appSources", sources);
        filter.Insert(L"appSource", JsonValue::CreateStringValue(L""));
        next.Insert(L"filter", filter);
        JsonObject payload; payload.Insert(L"tab", next);
        Send(L"filtersSave", payload);
    }
    void Build(JsonObject value, bool useEnglish) {
        english = useEnglish; draft = JsonObject::Parse(value.Stringify());
        pending = 0; sourcesRequest = 0; busy = false; active = true; apps.clear(); selectedSources.clear();
        originalName = String(draft, L"name");
        const auto filter = Object(draft, L"filter");
        const auto rawSources = filter.GetNamedValue(L"appSources", nullptr);
        if (rawSources && rawSources.ValueType() == JsonValueType::Array) {
            for (const auto &source : rawSources.GetArray())
                if (source.ValueType() == JsonValueType::String && !source.GetString().empty()) selectedSources.insert(std::wstring{source.GetString()});
        } else if (!String(filter, L"appSource").empty()) selectedSources.insert(std::wstring{String(filter, L"appSource")});
        for (const auto &source : selectedSources) apps.push_back({source, {}});

        root = Grid{}; root.Width(320); root.MaxHeight(556); root.RowSpacing(8);
        for (int i = 0; i < 4; ++i) { RowDefinition row; row.Height(GridLength{1, i == 1 ? GridUnitType::Star : GridUnitType::Auto}); root.RowDefinitions().Append(row); }
        title = Label(String(draft, L"id").empty() ? Text(L"添加标签", L"Add Tab") : Text(L"编辑标签", L"Edit Tab"), true);
        const auto weak = weak_from_this();
        close = AuxiliaryClose(Text(L"关闭", L"Close"));
        BindIconMotion(close);
        close.Click([weak](auto const &sender, auto const &) {
            if (auto self = weak.lock(); self && !self->busy && sender == self->close) self->Hide();
        });
        auto caption = AuxiliaryCaption(title, close, Glyph(L"\uE71C"));
        caption.Padding(Thickness{0, 0, 0, AuxiliaryGap});
        root.Children().Append(caption);
        title.TextWrapping(TextWrapping::Wrap);
        form = StackPanel{}; form.Spacing(AuxiliaryGap);
        name = Input(Text(L"名称", L"Name"));
        name.MaxLength(static_cast<int>(std::max<std::size_t>(20, originalName.size()))); name.Text(originalName);
        name.Header(nullptr);
        StackPanel nameGroup; nameGroup.Spacing(4);
        nameLabel = Label(Text(L"名称", L"Name")); ApplyStyle(nameLabel, L"VPaste.Body"); nameLabel.FontSize(13);
        nameGroup.Children().Append(nameLabel);
        Grid nameRow; nameRow.ColumnSpacing(8);
        ColumnDefinition emojiColumn; emojiColumn.Width(GridLength{1, GridUnitType::Auto});
        nameRow.ColumnDefinitions().Append(emojiColumn); nameRow.ColumnDefinitions().Append(ColumnDefinition{});
        emoji = NameEmojiButton(name, english);
        BindIconMotion(emoji);
        nameRow.Children().Append(emoji);
        Grid::SetColumn(name, 1); nameRow.Children().Append(name); nameGroup.Children().Append(nameRow);
        form.Children().Append(AuxiliaryGroup(nameGroup));
        StackPanel criteria; criteria.Spacing(AuxiliaryGap);
        BuildTypeOptions(String(filter, L"itemType"));
        criteria.Children().Append(type);
        int unitIndex = 2;
        for (int i = 0; i < 5; ++i) if (String(filter, L"relativeUnit") == units[i]) unitIndex = i;
        const auto fav = String(filter, L"favorite");
        favorite = Choice(Text(L"收藏状态", L"Favorite State"), {Text(L"不限", L"Any"), Text(L"仅收藏", L"Favorites only"), Text(L"未收藏", L"Not favorite")}, fav == L"yes" ? 1 : fav == L"no" ? 2 : 0);
        criteria.Children().Append(favorite);
        Grid time; time.ColumnSpacing(12);
        for (int i = 0; i < 2; ++i) time.ColumnDefinitions().Append(ColumnDefinition{});
        amount = Input(Text(L"最近", L"Recent")); amount.MaxLength(20);
        amount.PlaceholderText(Text(L"不限", L"Any time")); amount.Text(String(filter, L"relativeAmount"));
        unit = Choice(Text(L"单位", L"Unit"), {Text(L"分钟", L"Minutes"), Text(L"小时", L"Hours"), Text(L"天", L"Days"), Text(L"周", L"Weeks"), Text(L"月", L"Months")}, unitIndex);
        time.Children().Append(amount); Grid::SetColumn(unit, 1); time.Children().Append(unit); criteria.Children().Append(time);
        sourceLabel = Label(L""); ApplyStyle(sourceLabel, L"VPaste.Body"); sourceLabel.FontSize(13);
        criteria.Children().Append(sourceLabel);
        sourceButton = DropDownButton{}; sourceButton.MinHeight(32);
        sourceButton.HorizontalAlignment(HorizontalAlignment::Stretch);
        sourceButton.HorizontalContentAlignment(HorizontalAlignment::Stretch);
        Automation::AutomationProperties::SetName(sourceButton, Text(L"来源应用", L"Source app"));
        StackPanel sourcePopup; sourcePopup.Width(288); sourcePopup.Spacing(8);
        sourceSearch = TextBox{}; sourceSearch.MinHeight(32); sourceSearch.FontSize(13);
        sourceSearch.PlaceholderText(Text(L"筛选近 7 天的来源应用", L"Find source apps from the last 7 days"));
        Automation::AutomationProperties::SetName(sourceSearch, Text(L"筛选来源应用", L"Find source apps"));
        sourceSearch.TextChanged([weak](auto const &sender, auto const &) {
            if (auto self = weak.lock(); self && self->active && sender == self->sourceSearch) self->RenderSources();
        });
        sourcePopup.Children().Append(sourceSearch);
        ScrollViewer sourceList; sourceList.MaxHeight(216); sourceList.HorizontalScrollMode(ScrollMode::Disabled);
        sourceList.VerticalScrollMode(ScrollMode::Enabled); sourceList.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        sourceList.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled);
        sourceList.Padding(Thickness{0, 0, 12, 0});
        sourceRows = StackPanel{}; sourceList.Content(sourceRows); sourcePopup.Children().Append(sourceList);
        Flyout sourceFlyout; sourceFlyout.Content(sourcePopup);
        sourceFlyout.ShouldConstrainToRootBounds(false);
        sourceFlyout.Placement(Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft);
        sourceButton.Flyout(sourceFlyout); criteria.Children().Append(sourceButton);
        form.Children().Append(AuxiliaryGroup(criteria));
        ScrollViewer scroll; scroll.MaxHeight(448); scroll.HorizontalScrollMode(ScrollMode::Disabled);
        scroll.VerticalScrollMode(ScrollMode::Enabled); scroll.VerticalScrollBarVisibility(ScrollBarVisibility::Auto);
        scroll.HorizontalScrollBarVisibility(ScrollBarVisibility::Disabled); scroll.Content(form);
        scroll.Padding(Thickness{0, 0, 12, 0});
        Grid::SetRow(scroll, 1); root.Children().Append(scroll);
        error = Label(L""); error.Visibility(Visibility::Collapsed); Grid::SetRow(error, 2); root.Children().Append(error);
        actions = StackPanel{};
        cancel = Action(Text(L"取消", L"Cancel"));
        cancel.Click([weak](auto const &sender, auto const &) {
            if (auto self = weak.lock(); self && !self->busy && sender == self->cancel) self->Hide();
        }); actions.Children().Append(cancel);
        save = Action(Text(L"保存", L"Save"), true);
        save.Click([weak](auto const &sender, auto const &) {
            if (auto self = weak.lock(); self && sender == self->save) self->Save();
        }); actions.Children().Append(save);
        for (const auto &field : {name, amount}) {
            BindSingleLineEditorKeys(field, [weak](auto const &sender, bool submit) {
                if (const auto self = weak.lock(); self && self->active && !self->busy &&
                    (sender == self->name || sender == self->amount)) {
                    if (submit) self->Save(); else self->Hide();
                }
            });
        }
        const auto footer = AuxiliaryFooter(actions);
        Grid::SetRow(footer, 3); root.Children().Append(footer);
        root.Unloaded([weak](auto const &sender, auto const &) {
            if (auto self = weak.lock(); self && sender == self->root) self->Hide();
        });
        RenderSources();
    }
};

FilterEditor::FilterEditor(Request request, Saved saved) : m_impl(std::make_shared<Impl>(std::move(request), std::move(saved))) {}
FilterEditor::~FilterEditor() {
    try { Hide(); }
    catch (const winrt::hresult_error &error) { OutputDebugStringW(error.message().c_str()); }
}
void FilterEditor::Show(FrameworkElement anchor, JsonObject draft, bool english, ElementTheme theme,
    FrameworkElement owner, std::function<void()> closed) {
    if (m_impl->busy) return;
    Hide(); m_impl->Build(draft, english); m_impl->root.RequestedTheme(theme);
    m_impl->returnFocus = std::move(closed);
    m_impl->flyout = Flyout{};
    m_impl->flyout.ShouldConstrainToRootBounds(false);
    m_impl->flyout.Placement(Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft);
    m_impl->flyout.Content(m_impl->root);
    m_impl->flyout.Closed([weak = std::weak_ptr<Impl>{m_impl}](auto const &sender, auto const &) {
        if (const auto self = weak.lock(); self && sender == self->flyout) self->Hide();
    });
    m_impl->flyout.Closing([weak = std::weak_ptr<Impl>{m_impl}](auto const &sender, auto const &args) {
        if (const auto self = weak.lock(); self && sender == self->flyout && self->active && self->busy) args.Cancel(true);
    });
    m_impl->flyout.Opened([weak = std::weak_ptr<Impl>{m_impl}](auto const &sender, auto const &) {
        if (const auto self = weak.lock(); self && sender == self->flyout) {
            self->name.Focus(FocusState::Programmatic);
        }
    });
    if (owner) {
        const auto bounds = anchor.TransformToVisual(owner).TransformBounds(
            {0, 0, static_cast<float>(anchor.ActualWidth()), static_cast<float>(anchor.ActualHeight())});
        Controls::Primitives::FlyoutShowOptions options;
        options.Placement(Controls::Primitives::FlyoutPlacementMode::TopEdgeAlignedLeft);
        options.Position(winrt::box_value(winrt::Windows::Foundation::Point{bounds.X, bounds.Y})
            .as<winrt::Windows::Foundation::IReference<winrt::Windows::Foundation::Point>>());
        m_impl->flyout.ShowAt(owner, options);
    } else m_impl->flyout.ShowAt(anchor);
    if (m_impl->request) m_impl->sourcesRequest = m_impl->request(L"filterSources", JsonObject{});
}
void FilterEditor::Receive(JsonObject response) {
    if (!m_impl->active) return;
    const auto id = static_cast<std::uint64_t>(response.GetNamedNumber(L"id", 0));
    const auto operation = String(response, L"op");
    if (id && id == m_impl->sourcesRequest && operation == L"filterSources") {
        m_impl->sourcesRequest = 0;
        if (response.HasKey(L"error")) { m_impl->SetError(String(response, L"error")); return; }
        const auto sources = response.GetNamedObject(L"data").GetNamedArray(L"sources");
        m_impl->apps.clear();
        std::set<std::wstring> seen;
        for (const auto &value : sources) {
            const auto option = value.GetObject(); const auto source = std::wstring{String(option, L"source")};
            if (!source.empty() && seen.insert(source).second) m_impl->apps.push_back({source, std::wstring{String(option, L"icon_path")}});
        }
        for (const auto &source : m_impl->selectedSources) if (seen.insert(source).second) m_impl->apps.push_back({source, {}});
        m_impl->RenderSources();
    } else if (id && id == m_impl->pending && operation == m_impl->operation) {
        m_impl->pending = 0; m_impl->SetBusy(false);
        if (response.HasKey(L"error")) { m_impl->SetError(String(response, L"error")); return; }
        const auto items = response.GetNamedObject(L"data").GetNamedArray(L"items");
        Hide();
        if (m_impl->saved) m_impl->saved(items);
    }
}
void FilterEditor::Hide() {
    if (m_impl) m_impl->Hide();
}
bool FilterEditor::IsOpen() const { return m_impl && m_impl->active; }
void FilterEditor::SetTheme(ElementTheme theme) { if (m_impl->root) m_impl->root.RequestedTheme(theme); }
void FilterEditor::SetLanguage(bool english) { if (m_impl) m_impl->ApplyLanguage(english); }
#ifdef _DEBUG
FrameworkElement FilterEditor::TestLoad(JsonObject draft, bool english) {
    Hide(); m_impl->Build(draft, english);
    if (m_impl->request) m_impl->sourcesRequest = m_impl->request(L"filterSources", JsonObject{});
    return m_impl->root;
}
void FilterEditor::TestName(const winrt::hstring &name) { m_impl->name.Text(name); }
winrt::hstring FilterEditor::TestName() const { return m_impl->name.Text(); }
void FilterEditor::TestTypeIndex(int index) { if (m_impl->type) m_impl->type.SelectedIndex(index); }
winrt::hstring FilterEditor::TestError() const { return m_impl->error ? m_impl->error.Text() : L""; }
winrt::hstring FilterEditor::TestTitle() const {
    if (!m_impl->root || m_impl->root.Children().Size() == 0) return L"";
    if (const auto caption = m_impl->root.Children().GetAt(0).try_as<Grid>()) {
        for (const auto &child : caption.Children()) {
            if (const auto text = child.try_as<TextBlock>()) return text.Text();
        }
    }
    return L"";
}
FrameworkElement FilterEditor::TestRoot() const { return m_impl->root; }
void FilterEditor::TestSave() { m_impl->Save(); }

winrt::Windows::Foundation::IAsyncAction TestFilterEditorControls(FrameworkElement host, std::uint32_t &stage) {
    if (GetEnvironmentVariableW(L"VPASTE_WINUI_BATCH3_CHECK", nullptr, 0)) {
        co_await TestTagManagerRowPolish(host, stage);
        co_await TestOnboardingPager(host, stage);
    }
    const auto fixture = host.as<Border>();
    std::vector<JsonObject> requests;
    int saved = 0;
    FilterEditor editor{
        [&](std::wstring const &op, JsonObject payload) {
            payload.Insert(L"op", JsonValue::CreateStringValue(op));
            payload.Insert(L"id", JsonValue::CreateNumberValue(static_cast<double>(requests.size() + 1)));
            requests.push_back(payload); return static_cast<std::uint64_t>(requests.size());
        },
        [&](JsonArray const &) { ++saved; }};
    auto draft = JsonObject::Parse(LR"({"id":"saved","name":"Work","filter":{"itemType":"Text","appSources":["Absent app"]}})");
    Grid root{nullptr};
    const auto mount = [&] { root = editor.TestLoad(draft, true).as<Grid>(); fixture.Child(root); };
    const auto actions = [&] { return root.Children().GetAt(3).as<Border>().Child().as<StackPanel>(); };
    const auto form = [&] { return root.Children().GetAt(1).as<ScrollViewer>().Content().as<StackPanel>(); };
    const auto sourceButton = [&] {
        const auto criteria = form().Children().GetAt(1).as<Border>().Child().as<StackPanel>();
        return criteria.Children().GetAt(criteria.Children().Size() - 1).as<DropDownButton>();
    };
    const auto invoke = [](FrameworkElement const &element) {
        Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(element)
            .GetPattern(Automation::Peers::PatternInterface::Invoke).as<Automation::Provider::IInvokeProvider>().Invoke();
    };
    const auto reply = [&](JsonObject const &request, wchar_t const *op, wchar_t const *error = L"") {
        JsonObject response; response.Insert(L"id", request.GetNamedValue(L"id"));
        response.Insert(L"op", JsonValue::CreateStringValue(op));
        if (*error) response.Insert(L"error", JsonValue::CreateStringValue(error));
        else response.Insert(L"data", JsonObject::Parse(LR"({"items":[{"id":"saved","name":"Saved"}]})"));
        editor.Receive(response);
    };
    const auto filterSources = [](TextBox search, StackPanel rows, winrt::hstring query,
        std::uint32_t expectedCount, winrt::hstring expectedName) -> winrt::Windows::Foundation::IAsyncAction {
        auto changed = std::make_shared<bool>(false);
        const auto observer = search.TextChanged(winrt::auto_revoke,
            [changed](auto const &, auto const &) { *changed = true; });
        search.Text(query);
        const auto matches = [&] {
            return *changed && rows.Children().Size() == expectedCount &&
                (expectedName.empty() || Automation::AutomationProperties::GetName(rows.Children().GetAt(1)) == expectedName);
        };
        for (int frame = 0; frame < 60 && !matches(); ++frame) co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI filter source search: query=%s loaded=%d changed=%d rows=%u\n",
            winrt::to_string(query).c_str(), search.IsLoaded(), *changed, rows.Children().Size());
        winrt::check_hresult(search.IsLoaded() && matches() ? S_OK : E_FAIL);
    };
    const auto openSources = [](DropDownButton source, TextBox search) -> winrt::Windows::Foundation::IAsyncAction {
        auto opened = std::make_shared<bool>(false);
        const auto popup = source.Flyout().as<Flyout>();
        const auto observer = popup.Opened(winrt::auto_revoke,
            [opened](auto const &, auto const &) { *opened = true; });
        winrt::check_hresult(source.IsLoaded() && source.IsEnabled() ? S_OK : E_FAIL);
        popup.ShowAt(source);
        for (int frame = 0; frame < 60 && (!*opened || !search.IsLoaded()); ++frame) co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI filter source open: enabled=%d opened=%d loaded=%d\n",
            source.IsEnabled(), *opened, search.IsLoaded());
        winrt::check_hresult(*opened && search.IsLoaded() ? S_OK : E_FAIL);
        search.Focus(FocusState::Programmatic);
    };
    const auto closeSources = [](DropDownButton source, TextBox search) -> winrt::Windows::Foundation::IAsyncAction {
        auto closed = std::make_shared<bool>(false);
        const auto popup = source.Flyout().as<Flyout>();
        const auto observer = popup.Closed(winrt::auto_revoke,
            [closed](auto const &, auto const &) { *closed = true; });
        popup.Hide();
        for (int frame = 0; frame < 60 && (!*closed || search.IsLoaded()); ++frame) co_await NextNativeFrame();
        std::fprintf(stderr, "WinUI filter source close: closed=%d loaded=%d\n", *closed, search.IsLoaded());
        winrt::check_hresult(*closed && !search.IsLoaded() ? S_OK : E_FAIL);
        source.Focus(FocusState::Programmatic);
        co_await NextNativeFrame();
    };

    stage = 851;
    mount(); co_await NextNativeFrame();
    stage = 85101;
    winrt::check_hresult(actions().Children().Size() == 2 ? S_OK : E_FAIL);
    const auto criteria = form().Children().GetAt(1).as<Border>().Child().as<StackPanel>();
    const auto types = criteria.Children().GetAt(0).as<RadioButtons>();
    const auto anyChip = types.Items().GetAt(0).as<RadioButton>();
    const auto image = types.Items().GetAt(2).as<RadioButton>();
    const auto imageEmoji = image.Content().as<StackPanel>().Children().GetAt(0).as<TextBlock>();
    stage = 85119;
    winrt::check_hresult(types.IsLoaded() && types.Items().Size() == 6 && types.SelectedIndex() == 1 &&
        anyChip.Content().try_as<TextBlock>() && anyChip.Content().as<TextBlock>().Text() == L"Any" &&
        image.IsLoaded() && image.IsEnabled() && imageEmoji.Text() == L"🖼️" && imageEmoji.IsColorFontEnabled() &&
        types.Items().GetAt(1).as<RadioButton>().Content().as<StackPanel>().Children().GetAt(0).as<TextBlock>().Text() == L"📝" &&
        types.Items().GetAt(3).as<RadioButton>().Content().as<StackPanel>().Children().GetAt(0).as<TextBlock>().Text() == L"📁" &&
        types.Items().GetAt(4).as<RadioButton>().Content().as<StackPanel>().Children().GetAt(0).as<TextBlock>().Text() == L"🔗" &&
        types.Items().GetAt(5).as<RadioButton>().Content().as<StackPanel>().Children().GetAt(0).as<TextBlock>().Text() == L"🎨"
        ? S_OK : E_FAIL);
    Automation::Peers::FrameworkElementAutomationPeer::CreatePeerForElement(image)
        .GetPattern(Automation::Peers::PatternInterface::SelectionItem).as<Automation::Provider::ISelectionItemProvider>().Select();
    co_await NextNativeFrame();
    editor.SetLanguage(false);
    winrt::check_hresult(types.SelectedIndex() == 2 && Automation::AutomationProperties::GetName(image) == L"图片" ? S_OK : E_FAIL);
    editor.SetLanguage(true);
    const auto source = sourceButton();
    const auto summary = [&] {
        const auto content = source.Content().as<Grid>();
        return content.Children().GetAt(content.Children().Size() - 1).as<TextBlock>().Text();
    };
    stage = 85102;
    winrt::check_hresult(source.IsEnabled() && source.Flyout() &&
        summary() == L"Absent app" && source.Content().as<Grid>().Children().Size() == 2 ? S_OK : E_FAIL);
    const auto placeholder = source.Content().as<Grid>().Children().GetAt(0).as<Grid>();
    stage = 85103;
    winrt::check_hresult(placeholder.Width() == 20 && placeholder.Height() == 20 &&
        placeholder.Children().Size() == 1 && placeholder.Children().GetAt(0).as<FontIcon>().Visibility() == Visibility::Visible ? S_OK : E_FAIL);
    const auto nameGroup = form().Children().GetAt(0).as<Border>().Child().as<StackPanel>();
    const auto emoji = nameGroup.Children().GetAt(1).as<Grid>().Children().GetAt(0).as<Button>();
    const auto caption = root.Children().GetAt(0).as<Grid>();
    const auto close = caption.Children().GetAt(2).as<Button>();
    stage = 85104;
    winrt::check_hresult(emoji.IsEnabled() && emoji.Width() == 32 && emoji.Flyout() &&
        !emoji.Content().as<FrameworkElement>().IsHitTestVisible() && !close.Content().as<FrameworkElement>().IsHitTestVisible() &&
        Automation::AutomationProperties::GetAutomationId(close) == L"AuxiliaryClose" ? S_OK : E_FAIL);
    const auto popup = source.Flyout().as<Flyout>().Content().as<StackPanel>();
    const auto sources = popup.Children().GetAt(1).as<ScrollViewer>().Content().as<StackPanel>();
    stage = 85105;
    sources.Children().GetAt(1).as<CheckBox>().IsChecked(false);
    winrt::check_hresult(summary() == L"Any" && source.Content().as<Grid>().Children().Size() == 1 &&
        sources.Children().GetAt(0).as<CheckBox>().IsChecked().Value() ? S_OK : E_FAIL);
    stage = 85106;
    sources.Children().GetAt(0).as<CheckBox>().IsChecked(false);
    winrt::check_hresult(sources.Children().GetAt(0).as<CheckBox>().IsChecked().Value() ? S_OK : E_FAIL);
    stage = 85107;
    sources.Children().GetAt(1).as<CheckBox>().IsChecked(true);
    winrt::check_hresult(summary() == L"Absent app" &&
        !sources.Children().GetAt(0).as<CheckBox>().IsChecked().Value() ? S_OK : E_FAIL);
    stage = 85108;
    sources.Children().GetAt(0).as<CheckBox>().IsChecked(true);
    winrt::check_hresult(summary() == L"Any" &&
        !sources.Children().GetAt(1).as<CheckBox>().IsChecked().Value() ? S_OK : E_FAIL);
    stage = 85109;
    sources.Children().GetAt(1).as<CheckBox>().IsChecked(true);
    auto sourceReply = JsonObject::Parse(LR"({"op":"filterSources","data":{"sources":[{"source":"chrome.exe","icon_path":"Z:\\missing-app-icon.png"},{"source":"Code.exe"}]}})");
    sourceReply.Insert(L"id", requests.back().GetNamedValue(L"id")); editor.Receive(sourceReply);
    stage = 85110;
    winrt::check_hresult(sources.Children().Size() == 4 ? S_OK : E_FAIL);
    stage = 85111;
    sources.Children().GetAt(1).as<CheckBox>().IsChecked(true);
    winrt::check_hresult(summary() == L"2 apps selected" && source.Content().as<Grid>().Children().Size() == 3 ? S_OK : E_FAIL);
    stage = 85112;
    sources.Children().GetAt(2).as<CheckBox>().IsChecked(true);
    winrt::check_hresult(summary() == L"3 apps selected" && source.Content().as<Grid>().Children().Size() == 3 ? S_OK : E_FAIL);
    stage = 85113;
    const auto search = popup.Children().GetAt(0).as<TextBox>();
    co_await openSources(source, search);
    co_await filterSources(search, sources, L"google", 2, L"Google Chrome");
    winrt::check_hresult(sources.Children().Size() == 2 &&
        sources.Children().GetAt(1).as<CheckBox>().Content().as<Grid>().Children().GetAt(1).as<TextBlock>().Text() == L"Google Chrome" ? S_OK : E_FAIL);
    stage = 85114;
    co_await filterSources(search, sources, L"CHROME.EXE", 2, L"Google Chrome");
    winrt::check_hresult(sources.Children().Size() == 2 &&
        Automation::AutomationProperties::GetName(sources.Children().GetAt(1)) == L"Google Chrome" ? S_OK : E_FAIL);
    stage = 85115;
    sources.Children().GetAt(0).as<CheckBox>().IsChecked(true);
    sources.Children().GetAt(1).as<CheckBox>().IsChecked(true);
    winrt::check_hresult(summary() == L"Google Chrome" ? S_OK : E_FAIL);
    stage = 85116;
    // A user dismisses the source popup before activating the footer Save.
    // Unloaded can precede Closed; wait for both before a later reopening.
    co_await closeSources(source, search);
    editor.TestSave();
    const auto sourceSave = requests.back();
    const auto savedFilter = sourceSave.GetNamedObject(L"tab").GetNamedObject(L"filter");
    winrt::check_hresult(savedFilter.GetNamedArray(L"appSources").GetStringAt(0) == L"chrome.exe" &&
        savedFilter.GetNamedString(L"itemType") == L"Image" ? S_OK : E_FAIL);
    stage = 85117;
    reply(sourceSave, L"filtersSave", L"Keep the selector open for regression coverage");
    co_await NextNativeFrame();
    co_await openSources(source, search);
    co_await filterSources(search, sources, L"code", 2, L"Code");
    sources.Children().GetAt(0).as<CheckBox>().IsChecked(true);
    sources.Children().GetAt(1).as<CheckBox>().IsChecked(true);
    winrt::check_hresult(summary() == L"Code" ? S_OK : E_FAIL);
    stage = 85118;
    co_await filterSources(search, sources, L"", 4, L"");
    sources.Children().GetAt(0).as<CheckBox>().IsChecked(true);
    winrt::check_hresult(summary() == L"Any" && source.Content().as<Grid>().Children().Size() == 1 ? S_OK : E_FAIL);
    co_await closeSources(source, search);
    stage = 852;
    {
        const auto localizedDraft = JsonObject::Parse(LR"({"name":"本地化","filter":{"appSources":["  WeIxIn.EXE  "]}})");
        root = editor.TestLoad(localizedDraft, false).as<Grid>(); fixture.Child(root);
        co_await NextNativeFrame();
        const auto localizedSource = sourceButton();
        const auto localizedSummary = [&] {
            const auto content = localizedSource.Content().as<Grid>();
            return content.Children().GetAt(content.Children().Size() - 1).as<TextBlock>().Text();
        };
        stage = 85201;
        winrt::check_hresult(localizedSummary() == L"微信" &&
            Automation::AutomationProperties::GetName(localizedSource) == L"来源应用: 微信" ? S_OK : E_FAIL);
        auto localizedReply = JsonObject::Parse(LR"({"op":"filterSources","data":{"sources":[{"source":"  WeIxIn.EXE  "},{"source":"EXPLORER.exe"}]}})");
        localizedReply.Insert(L"id", requests.back().GetNamedValue(L"id")); editor.Receive(localizedReply);
        const auto localizedPopup = localizedSource.Flyout().as<Flyout>().Content().as<StackPanel>();
        const auto localizedSearch = localizedPopup.Children().GetAt(0).as<TextBox>();
        const auto localizedSources = localizedPopup.Children().GetAt(1).as<ScrollViewer>().Content().as<StackPanel>();
        stage = 85202;
        co_await openSources(localizedSource, localizedSearch);
        co_await filterSources(localizedSearch, localizedSources, L"文件资源", 2, L"文件资源管理器");
        winrt::check_hresult(localizedSources.Children().Size() == 2 &&
            Automation::AutomationProperties::GetName(localizedSources.Children().GetAt(1)) == L"文件资源管理器" ? S_OK : E_FAIL);
        stage = 85203;
        co_await filterSources(localizedSearch, localizedSources, L"explorer", 2, L"文件资源管理器");
        winrt::check_hresult(localizedSources.Children().Size() == 2 ? S_OK : E_FAIL);
        stage = 85204;
        localizedSources.Children().GetAt(0).as<CheckBox>().IsChecked(true);
        localizedSources.Children().GetAt(1).as<CheckBox>().IsChecked(true);
        winrt::check_hresult(localizedSummary() == L"文件资源管理器" ? S_OK : E_FAIL);
        stage = 85205;
        co_await closeSources(localizedSource, localizedSearch);
        editor.TestSave();
        winrt::check_hresult(requests.back().GetNamedObject(L"tab").GetNamedObject(L"filter").GetNamedArray(L"appSources").GetStringAt(0) == L"EXPLORER.exe" ? S_OK : E_FAIL);
    }
    stage = 85;
    const std::wstring legacy(32, L'x'); draft.Insert(L"name", JsonValue::CreateStringValue(legacy));
    mount(); co_await NextNativeFrame();
    winrt::check_hresult(editor.TestName() == legacy ? S_OK : E_FAIL);
    editor.Hide(); draft.Insert(L"name", JsonValue::CreateStringValue(L"Work"));

    stage = 86;
    mount(); co_await NextNativeFrame(); editor.TestName(L"Changed"); editor.TestSave();
    const auto save = requests.back(); const auto count = requests.size();
    reply(save, L"filtersDelete"); editor.TestSave();
    winrt::check_hresult(saved == 0 && requests.size() == count && editor.TestName() == L"Changed" ? S_OK : E_FAIL);
    reply(save, L"filtersSave", L"Synthetic write failure");
    winrt::check_hresult(root.Children().GetAt(2).as<TextBlock>().Text() == L"Synthetic write failure" &&
        editor.TestName() == L"Changed" && actions().Children().GetAt(1).as<Button>().IsEnabled() ? S_OK : E_FAIL);
    editor.TestSave(); editor.TestSave();
    winrt::check_hresult(requests.size() == count + 1 ? S_OK : E_FAIL);
    const auto abandoned = requests.back(); editor.Hide(); reply(abandoned, L"filtersSave");
    winrt::check_hresult(saved == 0 ? S_OK : E_FAIL);
    mount(); co_await NextNativeFrame(); editor.TestName(L"Fresh draft");
    reply(abandoned, L"filtersSave");
    winrt::check_hresult(editor.TestName() == L"Fresh draft" && saved == 0 ? S_OK : E_FAIL);
    editor.TestSave(); const auto accepted = requests.back(); reply(accepted, L"filtersSave"); reply(accepted, L"filtersSave");
    winrt::check_hresult(saved == 1 ? S_OK : E_FAIL);

    stage = 87;
    mount(); co_await NextNativeFrame();
    const auto beforeCancel = requests.size(); invoke(actions().Children().GetAt(0).as<Button>()); co_await NextNativeFrame();
    editor.TestSave(); winrt::check_hresult(requests.size() == beforeCancel ? S_OK : E_FAIL);
    stage = 871;
    mount(); co_await NextNativeFrame(); editor.TestSave(); const auto unloaded = requests.back();
    fixture.Child(nullptr);
    for (int frame = 0; frame < 30 && editor.IsOpen(); ++frame) co_await NextNativeFrame();
    winrt::check_hresult(!root.IsLoaded() && !editor.IsOpen() ? S_OK : E_FAIL);
    reply(unloaded, L"filtersSave");
    winrt::check_hresult(saved == 1 ? S_OK : E_FAIL);

    stage = 872;
    draft = JsonObject::Parse(LR"({"name":"","filter":{}})");
    mount(); co_await NextNativeFrame(); editor.TestName(L"  "); editor.TestSave();
    const auto defaultSave = requests.back();
    winrt::check_hresult(editor.IsOpen() && editor.TestName() == L"New filter" &&
        defaultSave.GetNamedObject(L"tab").GetNamedString(L"name") == editor.TestName() ? S_OK : E_FAIL);
    reply(defaultSave, L"filtersSave", L"Synthetic default save failure");
    winrt::check_hresult(editor.IsOpen() && editor.TestName() == L"New filter" &&
        root.Children().GetAt(2).as<TextBlock>().Text() == L"Synthetic default save failure" ? S_OK : E_FAIL);
    editor.TestSave(); reply(requests.back(), L"filtersSave");
    winrt::check_hresult(!editor.IsOpen() && saved == 2 ? S_OK : E_FAIL);
    editor.Hide();
    wchar_t artifactPath[MAX_PATH]{};
    const auto artifactLength = GetEnvironmentVariableW(L"VPASTE_WINUI_BATCH3_ARTIFACT_DIR", artifactPath, MAX_PATH);
    if (artifactLength > 0 && artifactLength < MAX_PATH) {
        const auto folder = co_await winrt::Windows::Storage::StorageFolder::GetFolderFromPathAsync(artifactPath);
        for (const bool dark : {false, true}) {
            const auto sampleDraft = JsonObject::Parse(dark
                ? LR"({"id":"batch3-filter","name":"Design assets","filter":{"itemType":"Image","favorite":"yes","relativeAmount":"7","relativeUnit":"day","appSources":["chrome.exe","Code.exe"]}})"
                : LR"({"id":"batch3-filter","name":"📌 设计素材","filter":{"itemType":"Image","favorite":"yes","relativeAmount":"7","relativeUnit":"day","appSources":["weixin.exe","explorer.exe"]}})");
            root = editor.TestLoad(sampleDraft, dark).as<Grid>();
            editor.SetTheme(dark ? ElementTheme::Dark : ElementTheme::Light);
            auto sampleSources = JsonObject::Parse(
                LR"({"op":"filterSources","data":{"sources":[{"source":"weixin.exe"},{"source":"explorer.exe"},{"source":"chrome.exe"},{"source":"Code.exe"}]}})");
            sampleSources.Insert(L"id", requests.back().GetNamedValue(L"id"));
            editor.Receive(sampleSources);
            Border plate;
            plate.Width(344);
            plate.RequestedTheme(dark ? ElementTheme::Dark : ElementTheme::Light);
            plate.Background(Media::SolidColorBrush{dark ? winrt::Windows::UI::Color{255, 32, 32, 32}
                                                         : winrt::Windows::UI::Color{255, 243, 243, 243}});
            plate.Padding(UniformThickness(12));
            plate.Child(root);
            // 通过真实非受限 Flyout 弹出完整高度的筛选器编辑器，避免被 302 DIP 停靠栏高度裁剪。
            Flyout previewFlyout;
            previewFlyout.ShouldConstrainToRootBounds(false);
            previewFlyout.Placement(Controls::Primitives::FlyoutPlacementMode::Full);
            previewFlyout.Content(plate);
            Border anchor; anchor.Width(16); anchor.Height(16);
            fixture.Child(anchor);
            co_await NextNativeFrame();
            previewFlyout.ShowAt(anchor);
            for (int frame = 0; frame < 30 && !root.IsLoaded(); ++frame) co_await NextNativeFrame();
            co_await NextNativeFrame();
            co_await CaptureNativeView(plate, folder, dark ? L"filter-editor-dark.png" : L"filter-editor-light.png");
            previewFlyout.Hide();
            co_await NextNativeFrame();
            editor.Hide();
            fixture.Child(nullptr);
        }
    }
    fixture.Child(nullptr);
}
#endif
} // namespace vpaste::winui
