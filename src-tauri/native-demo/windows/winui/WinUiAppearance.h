#pragma once

#include <windows.h>
#include "WinUiLanguage.h"
#undef GetCurrentTime
#include <string>
#include <string_view>
#include <utility>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Automation.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Markup.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Composition.SystemBackdrops.h>
#include <winrt/Windows.UI.ViewManagement.h>

namespace vpaste::winui {

inline constexpr wchar_t WindowCanvasResource[] = L"VPaste.WindowCanvasBrush";
inline constexpr double ManagementInset = 12;
inline constexpr double QueueContentWidth = 360;
inline constexpr double QueueContentHeight = 448;
inline constexpr double TagContentHeight = 420;
inline constexpr double ManagementMinHeight = 320;
inline constexpr double CompactActionSize = 32;
inline constexpr double CompactIconSize = 16;
inline constexpr double HeaderButtonWidth = 32;
inline constexpr double HeaderButtonHeight = 30;
inline constexpr double AuxiliaryInset = 16;
inline constexpr double AuxiliaryGap = 8;
inline constexpr double AuxiliaryActionHeight = 36;
inline constexpr double TabFontSize = 14;
inline constexpr double TabMaxWidth = 128;
inline constexpr double ManagementRowRadius = 8;
inline constexpr double DragSourceOpacity = 0.65;
// Native ThemeShadow elevation in DIPs, kept deliberately small for the dock.
inline constexpr float CardElevation = 4;
inline constexpr float HoveredCardElevation = 8;
inline constexpr float HeaderElevation = 4;

inline bool HighContrastEnabled() noexcept {
    HIGHCONTRASTW settings{sizeof(HIGHCONTRASTW)};
    // 锁屏、UAC 安全桌面切换或 RDP 断连瞬间 SystemParametersInfoW 可能返回 FALSE，安全降级为 false 避免触发未捕获异常。
    if (!SystemParametersInfoW(SPI_GETHIGHCONTRAST, sizeof(settings), &settings, 0)) {
        return false;
    }
    return (settings.dwFlags & HCF_HIGHCONTRASTON) != 0;
}

inline bool SystemTransparencyEffectsEnabled() noexcept {
    try {
        using winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController;
        using winrt::Windows::UI::ViewManagement::UISettings;
        return UISettings().AdvancedEffectsEnabled() && DesktopAcrylicController::IsSupported();
    } catch (...) {
        return false;
    }
}

// WinRT structs are aggregates, unlike XAML's uniform "8" shorthand.
inline winrt::Microsoft::UI::Xaml::Thickness UniformThickness(double value) {
    return {value, value, value, value};
}

inline winrt::Microsoft::UI::Xaml::CornerRadius UniformRadius(double value) {
    return {value, value, value, value};
}

inline void ApplyElevation(const winrt::Microsoft::UI::Xaml::UIElement &element,
                           float elevation, bool contrast,
                           const winrt::Microsoft::UI::Xaml::UIElement &receiver = nullptr) {
    using namespace winrt::Microsoft::UI::Xaml::Media;
    if (!element) return;
    auto translation = element.Translation();
    translation.z = contrast ? 0 : elevation;
    element.Translation(translation);
    if (contrast) {
        element.Shadow(nullptr);
    } else if (!element.Shadow()) {
        ThemeShadow shadow;
        // Windows 10 needs a sibling receiver. Windows 11 draws the standard
        // drop shadow automatically and ignores this receiver collection.
        if (receiver) shadow.Receivers().Append(receiver);
        element.Shadow(shadow);
    }
}

// Shipping clipboard file-stage colors (src/ui/tokens.css), with Windows
// contrast themes retaining the system brushes instead of the product palette.
inline void ApplyFileStage(winrt::Microsoft::UI::Xaml::Controls::Border const &stage,
    bool dark, bool missing, bool image) {
    using namespace winrt::Microsoft::UI::Xaml;
    if (HighContrastEnabled()) return;
    const winrt::Windows::UI::Color background = missing
        ? (dark ? winrt::Windows::UI::Color{204, 52, 38, 28} : winrt::Windows::UI::Color{242, 250, 241, 229})
        : (dark ? winrt::Windows::UI::Color{184, 15, 18, 23} : winrt::Windows::UI::Color{255, 255, 255, 255});
    stage.Background(image && !missing ? nullptr : Media::SolidColorBrush{background});
    stage.BorderThickness(UniformThickness(image ? 0 : 1));
    stage.BorderBrush(Media::SolidColorBrush{dark ? winrt::Windows::UI::Color{20, 255, 255, 255}
        : winrt::Windows::UI::Color{15, 0, 0, 0}});
}

// Setters keep ThemeResource expressions alive on the actual element, including
// an explicit app theme and Windows contrast themes. Do not cache resolved brushes.
inline void InstallAppearanceResources() {
    using namespace winrt::Microsoft::UI::Xaml;
    // 分段追加 XAML 文本，确保每个宽原始字面量远小于 MSVC 16380 字节上限。
    std::wstring xaml;
    xaml.reserve(44000);
    xaml += LR"(<ResourceDictionary
            xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
            xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml">
          <ResourceDictionary.ThemeDictionaries>
            <ResourceDictionary x:Key="Light">
              <SolidColorBrush x:Key="SelectorBarItemForegroundSelected" Color="{ThemeResource SystemAccentColorDark1}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccent" Color="{ThemeResource SystemAccentColorDark2}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccentPointerOver" Color="{ThemeResource SystemAccentColorDark3}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccentPressed" Color="{ThemeResource SystemAccentColorDark1}"/>
              <SolidColorBrush x:Key="VPaste.CardHoverBorderBrush" Color="#381C2321"/>
              <SolidColorBrush x:Key="VPaste.TrayIconUpdateAccent" Color="#16734B"/>
              <SolidColorBrush x:Key="VPaste.TrayIconDangerAccent" Color="#C42B1C"/>
              <SolidColorBrush x:Key="VPaste.TraySeparatorBrush" Color="#18000000"/>
              <SolidColorBrush x:Key="VPaste.FavoriteStarFillBrush" Color="#FFD54F"/>
              <SolidColorBrush x:Key="VPaste.PinBadgeBackgroundBrush" Color="#EBFFFFFF"/>
              <SolidColorBrush x:Key="VPaste.PinBadgeForegroundBrush" Color="{ThemeResource SystemAccentColorDark1}"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarSurface" Color="#A3FFFFFF"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarStroke" Color="#1C1C2321"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarBadgeForeground" Color="#E01864D2"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarDivider" Color="#241C2321"/>
              <SolidColorBrush x:Key="VPaste.CategoryShortcutHintBackground" Color="#8CFFFFFF"/>
              <SolidColorBrush x:Key="VPaste.CategoryShortcutHintBorderBrush" Color="#22000000"/>
            </ResourceDictionary>)";
    xaml += LR"(
            <ResourceDictionary x:Key="Dark">
              <SolidColorBrush x:Key="SelectorBarItemForegroundSelected" Color="{ThemeResource SystemAccentColorLight2}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccent" Color="{ThemeResource SystemAccentColorLight3}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccentPointerOver" Color="{ThemeResource SystemAccentColorLight3}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccentPressed" Color="{ThemeResource SystemAccentColorLight2}"/>
              <SolidColorBrush x:Key="VPaste.CardHoverBorderBrush" Color="#4DFFFFFF"/>
              <SolidColorBrush x:Key="VPaste.TrayIconUpdateAccent" Color="#65D9A0"/>
              <SolidColorBrush x:Key="VPaste.TrayIconDangerAccent" Color="#FF99A4"/>
              <SolidColorBrush x:Key="VPaste.TraySeparatorBrush" Color="#1FFFFFFF"/>
              <SolidColorBrush x:Key="VPaste.FavoriteStarFillBrush" Color="#FFD54F"/>
              <SolidColorBrush x:Key="VPaste.PinBadgeBackgroundBrush" Color="#EB1D2229"/>
              <SolidColorBrush x:Key="VPaste.PinBadgeForegroundBrush" Color="{ThemeResource SystemAccentColorLight2}"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarSurface" Color="#9E1A1F26"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarStroke" Color="#1EFFFFFF"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarBadgeForeground" Color="#EB70A6FF"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarDivider" Color="#33FFFFFF"/>
              <SolidColorBrush x:Key="VPaste.CategoryShortcutHintBackground" Color="#66222730"/>
              <SolidColorBrush x:Key="VPaste.CategoryShortcutHintBorderBrush" Color="#28FFFFFF"/>
            </ResourceDictionary>)";
    xaml += LR"(
            <ResourceDictionary x:Key="HighContrast">
              <SolidColorBrush x:Key="SelectorBarItemForegroundSelected" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccent" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccentPointerOver" Color="{ThemeResource SystemColorHighlightTextColor}"/>
              <SolidColorBrush x:Key="VPaste.CardMenuIconAccentPressed" Color="{ThemeResource SystemColorHighlightTextColor}"/>
              <SolidColorBrush x:Key="VPaste.CardHoverBorderBrush" Color="{ThemeResource SystemColorHighlightColor}"/>
              <SolidColorBrush x:Key="VPaste.TrayIconUpdateAccent" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.TrayIconDangerAccent" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.TraySeparatorBrush" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.FavoriteStarFillBrush" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.PinBadgeBackgroundBrush" Color="{ThemeResource SystemColorButtonFaceColor}"/>
              <SolidColorBrush x:Key="VPaste.PinBadgeForegroundBrush" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarSurface" Color="{ThemeResource SystemColorButtonFaceColor}"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarStroke" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarBadgeForeground" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.DeveloperToolbarDivider" Color="{ThemeResource SystemColorButtonTextColor}"/>
              <SolidColorBrush x:Key="VPaste.CategoryShortcutHintBackground" Color="{ThemeResource SystemColorButtonFaceColor}"/>
              <SolidColorBrush x:Key="VPaste.CategoryShortcutHintBorderBrush" Color="{ThemeResource SystemColorButtonTextColor}"/>
            </ResourceDictionary>
          </ResourceDictionary.ThemeDictionaries>)";
    xaml += LR"(
          <Style x:Key="VPaste.Body" TargetType="TextBlock">
            <Setter Property="FontSize" Value="14"/>
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorPrimaryBrush}"/>
          </Style>
          <Style x:Key="VPaste.Secondary" TargetType="TextBlock">
            <Setter Property="FontSize" Value="12"/>
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorSecondaryBrush}"/>
          </Style>
          <Style x:Key="VPaste.CategoryShortcutHint" TargetType="Border">
            <Setter Property="Width" Value="16"/>
            <Setter Property="Height" Value="16"/>
            <Setter Property="CornerRadius" Value="4"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="Background" Value="{ThemeResource VPaste.CategoryShortcutHintBackground}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource VPaste.CategoryShortcutHintBorderBrush}"/>
          </Style>
          <Style x:Key="VPaste.CategoryShortcutHintText" TargetType="TextBlock" BasedOn="{StaticResource VPaste.Secondary}">
            <Setter Property="FontSize" Value="10.5"/>
            <Setter Property="FontWeight" Value="Normal"/>
            <Setter Property="HorizontalAlignment" Value="Center"/>
            <Setter Property="VerticalAlignment" Value="Center"/>
          </Style>
          <Style x:Key="VPaste.TabDivider" TargetType="Border">
            <Setter Property="Width" Value="1"/>
            <Setter Property="Height" Value="16"/>
            <Setter Property="VerticalAlignment" Value="Center"/>
            <Setter Property="Background" Value="{ThemeResource DividerStrokeColorDefaultBrush}"/>
            <Setter Property="IsHitTestVisible" Value="False"/>
          </Style>
          <Style x:Key="VPaste.Caption" TargetType="TextBlock">
            <Setter Property="FontSize" Value="12"/>
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorTertiaryBrush}"/>
          </Style>
          <Style x:Key="VPaste.WarningText" TargetType="TextBlock" BasedOn="{StaticResource VPaste.Body}">
            <Setter Property="Foreground" Value="{ThemeResource SystemFillColorCautionBrush}"/>
          </Style>
          <Style x:Key="VPaste.Title" TargetType="TextBlock" BasedOn="{StaticResource VPaste.Body}">
            <Setter Property="FontSize" Value="20"/>
            <Setter Property="FontWeight" Value="SemiBold"/>
          </Style>
          <Style x:Key="VPaste.CompactTitle" TargetType="TextBlock" BasedOn="{StaticResource VPaste.Body}">
            <Setter Property="FontWeight" Value="SemiBold"/>
          </Style>
          <Style x:Key="VPaste.EmptyTitle" TargetType="TextBlock" BasedOn="{StaticResource VPaste.Body}">
            <Setter Property="FontSize" Value="16"/>
            <Setter Property="FontWeight" Value="SemiBold"/>
          </Style>
          <Style x:Key="VPaste.CardTitle" TargetType="TextBlock">
            <Setter Property="FontSize" Value="13"/>
            <Setter Property="FontWeight" Value="Bold"/>
            <Setter Property="Foreground" Value="White"/>
          </Style>
          <Style x:Key="VPaste.CardTime" TargetType="TextBlock">
            <Setter Property="FontSize" Value="11"/>
            <Setter Property="Foreground" Value="White"/>
            <Setter Property="Opacity" Value="0.94"/>
          </Style>
          <Style x:Key="VPaste.CardTag" TargetType="TextBlock">
            <Setter Property="FontSize" Value="11"/>
            <Setter Property="FontWeight" Value="SemiBold"/>
            <Setter Property="Foreground" Value="{ThemeResource AccentFillColorDefaultBrush}"/>
          </Style>
          <Style x:Key="VPaste.ContrastCardTitle" TargetType="TextBlock" BasedOn="{StaticResource VPaste.CardTitle}">
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorPrimaryBrush}"/>
          </Style>
          <Style x:Key="VPaste.ContrastCardTime" TargetType="TextBlock" BasedOn="{StaticResource VPaste.CardTime}">
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorPrimaryBrush}"/>
            <Setter Property="Opacity" Value="1"/>
          </Style>
          <Style x:Key="VPaste.ContrastCardHeader" TargetType="Border">
            <Setter Property="Background" Value="{ThemeResource ControlFillColorDefaultBrush}"/>
          </Style>)";
    xaml += LR"(
          <Style x:Key="VPaste.ClipboardItem" TargetType="ListViewItem">
            <Setter Property="FocusVisualPrimaryBrush" Value="{ThemeResource AccentFillColorDefaultBrush}"/>
            <Setter Property="FocusVisualPrimaryThickness" Value="2"/>
            <Setter Property="FocusVisualSecondaryThickness" Value="0"/>
          </Style>
          <Style x:Key="VPaste.Surface" TargetType="Border">
            <Setter Property="Background" Value="{ThemeResource SolidBackgroundFillColorTertiaryBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource ControlStrokeColorDefaultBrush}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="CornerRadius" Value="8"/>
          </Style>
          <Style x:Key="VPaste.QueueRow" TargetType="Border" BasedOn="{StaticResource VPaste.Surface}">
            <Setter Property="Background" Value="{ThemeResource CardBackgroundFillColorDefaultBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource CardStrokeColorDefaultBrush}"/>
            <Setter Property="CornerRadius" Value="4"/>
          </Style>
          <Style x:Key="VPaste.QueueCanvas" TargetType="Grid">
            <Setter Property="Background" Value="{ThemeResource SolidBackgroundFillColorBaseBrush}"/>
          </Style>
          <Style x:Key="VPaste.ReaderCanvas" TargetType="Grid">
            <Setter Property="Background" Value="{ThemeResource ApplicationPageBackgroundThemeBrush}"/>
          </Style>
          <Style x:Key="VPaste.AuxiliaryReadingSurface" TargetType="Grid">
            <Setter Property="Background" Value="{ThemeResource CardBackgroundFillColorDefaultBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource CardStrokeColorDefaultBrush}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="CornerRadius" Value="8"/>
          </Style>
          <Style x:Key="VPaste.AuxiliaryGroup" TargetType="Border">
            <Setter Property="Background" Value="{ThemeResource LayerFillColorDefaultBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource CardStrokeColorDefaultBrush}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="CornerRadius" Value="8"/>
            <Setter Property="Padding" Value="12"/>
          </Style>
          <Style x:Key="VPaste.AuxiliaryFooter" TargetType="Border">
            <Setter Property="BorderBrush" Value="{ThemeResource CardStrokeColorDefaultBrush}"/>
            <Setter Property="BorderThickness" Value="0,1,0,0"/>
            <Setter Property="Padding" Value="0,12,0,0"/>
          </Style>
          <Style x:Key="VPaste.AuxiliaryCaption" TargetType="Grid">
            <Setter Property="BorderBrush" Value="{ThemeResource CardStrokeColorDefaultBrush}"/>
            <Setter Property="BorderThickness" Value="0,0,0,1"/>
          </Style>
          <Style x:Key="VPaste.ReaderCaption" TargetType="Grid" BasedOn="{StaticResource VPaste.AuxiliaryCaption}">
            <Setter Property="BorderBrush" Value="{ThemeResource SystemControlTransparentBrush}"/>
          </Style>
          <Style x:Key="VPaste.AuxiliaryTitle" TargetType="TextBlock" BasedOn="{StaticResource VPaste.CompactTitle}">
            <Setter Property="FontSize" Value="16"/>
            <Setter Property="VerticalAlignment" Value="Center"/>
            <Setter Property="TextTrimming" Value="CharacterEllipsis"/>
          </Style>)";
    xaml += LR"(
          <Style x:Key="VPaste.SelectedSurface" TargetType="Border" BasedOn="{StaticResource VPaste.Surface}">
            <Setter Property="BorderBrush" Value="{ThemeResource AccentFillColorDefaultBrush}"/>
            <Setter Property="BorderThickness" Value="2"/>
          </Style>
          <Style x:Key="VPaste.CardOutline" TargetType="Border" BasedOn="{StaticResource VPaste.SelectedSurface}">
            <Setter Property="Background" Value="Transparent"/>
            <Setter Property="IsHitTestVisible" Value="False"/>
          </Style>
          <Style x:Key="VPaste.CardHoverOutline" TargetType="Border">
            <Setter Property="Background" Value="Transparent"/>
            <Setter Property="BorderBrush" Value="{ThemeResource VPaste.CardHoverBorderBrush}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="IsHitTestVisible" Value="False"/>
          </Style>
          <Style x:Key="VPaste.EmptyIconBadge" TargetType="Border">
            <Setter Property="Width" Value="52"/>
            <Setter Property="Height" Value="52"/>
            <Setter Property="CornerRadius" Value="26"/>
            <Setter Property="Background" Value="{ThemeResource SubtleFillColorSecondaryBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource ControlStrokeColorDefaultBrush}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="HorizontalAlignment" Value="Center"/>
            <Setter Property="Margin" Value="0,0,0,4"/>
          </Style>
          <Style x:Key="VPaste.CardTagSurface" TargetType="Border" BasedOn="{StaticResource VPaste.Surface}">
            <Setter Property="Background" Value="{ThemeResource SolidBackgroundFillColorSecondaryBrush}"/>
            <Setter Property="CornerRadius" Value="10"/>
          </Style>
          <Style x:Key="VPaste.Inset" TargetType="Border">
            <Setter Property="Background" Value="{ThemeResource SubtleFillColorSecondaryBrush}"/>
            <Setter Property="CornerRadius" Value="4"/>
          </Style>
          <Style x:Key="VPaste.Glyph" TargetType="FontIcon">
            <Setter Property="FontSize" Value="16"/>
            <Setter Property="Foreground" Value="{ThemeResource TextFillColorSecondaryBrush}"/>
          </Style>
          <Style x:Key="VPaste.IconButton" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
            <Setter Property="Background" Value="Transparent"/>
            <Setter Property="BorderBrush" Value="Transparent"/>
            <Setter Property="Padding" Value="0"/>
          </Style>
          <Style x:Key="VPaste.CompactButton" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
            <Setter Property="MinHeight" Value="32"/>
            <Setter Property="FontSize" Value="13"/>
            <Setter Property="Padding" Value="12,4"/>
            <Setter Property="CornerRadius" Value="4"/>
          </Style>
          <Style x:Key="VPaste.RoundToolbarButton" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
            <Setter Property="Width" Value="28"/>
            <Setter Property="Height" Value="28"/>
            <Setter Property="MinWidth" Value="0"/>
            <Setter Property="MinHeight" Value="0"/>
            <Setter Property="Padding" Value="0"/>
            <Setter Property="CornerRadius" Value="14"/>
            <Setter Property="HorizontalContentAlignment" Value="Center"/>
            <Setter Property="VerticalContentAlignment" Value="Center"/>
            <Setter Property="Background" Value="{ThemeResource ControlFillColorDefaultBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource ControlStrokeColorDefaultBrush}"/>
          </Style>)";
    xaml += LR"(
          <Style x:Key="VPaste.HeaderButton" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
            <Setter Property="Background" Value="{ThemeResource SystemControlTransparentBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource SystemControlTransparentBrush}"/>
          </Style>
          <Style x:Key="VPaste.HeaderUpdateButton" TargetType="Button" BasedOn="{StaticResource VPaste.HeaderButton}">
            <Setter Property="Foreground" Value="{ThemeResource HyperlinkForeground}"/>
          </Style>
          <Style x:Key="VPaste.SearchTrigger" TargetType="Button" BasedOn="{StaticResource DefaultButtonStyle}">
            <Setter Property="Width" Value="34"/>
            <Setter Property="Height" Value="32"/>
            <Setter Property="CornerRadius" Value="16"/>
            <Setter Property="Padding" Value="0"/>
            <Setter Property="HorizontalContentAlignment" Value="Center"/>
            <Setter Property="VerticalContentAlignment" Value="Center"/>
            <Setter Property="Background" Value="{ThemeResource ControlFillColorDefaultBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource CircleElevationBorderBrush}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="Template">
              <Setter.Value>
                <ControlTemplate TargetType="Button">
                  <ContentPresenter x:Name="Surface" AutomationProperties.AccessibilityView="Raw"
                                    Background="{TemplateBinding Background}" BackgroundSizing="{TemplateBinding BackgroundSizing}"
                                    BorderBrush="{TemplateBinding BorderBrush}" BorderThickness="{TemplateBinding BorderThickness}"
                                    CornerRadius="{TemplateBinding CornerRadius}" Content="{TemplateBinding Content}"
                                    Foreground="{TemplateBinding Foreground}" Padding="{TemplateBinding Padding}"
                                    HorizontalContentAlignment="{TemplateBinding HorizontalContentAlignment}"
                                    VerticalContentAlignment="{TemplateBinding VerticalContentAlignment}">
                    <ContentPresenter.BackgroundTransition>
                      <BrushTransition Duration="0:0:0.083"/>
                    </ContentPresenter.BackgroundTransition>
                    <!-- Keep the theme's circle stroke through hover and press. -->
                    <VisualStateManager.VisualStateGroups>
                      <VisualStateGroup x:Name="CommonStates">
                        <VisualState x:Name="Normal"/>
                        <VisualState x:Name="PointerOver">
                          <VisualState.Setters>
                            <Setter Target="Surface.Background" Value="{ThemeResource ButtonBackgroundPointerOver}"/>
                            <Setter Target="Surface.Foreground" Value="{ThemeResource ButtonForegroundPointerOver}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Pressed">
                          <VisualState.Setters>
                            <Setter Target="Surface.Background" Value="{ThemeResource ButtonBackgroundPressed}"/>
                            <Setter Target="Surface.Foreground" Value="{ThemeResource ButtonForegroundPressed}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Disabled">
                          <VisualState.Setters>
                            <Setter Target="Surface.Background" Value="{ThemeResource ButtonBackgroundDisabled}"/>
                            <Setter Target="Surface.BorderBrush" Value="{ThemeResource ButtonBorderBrushDisabled}"/>
                            <Setter Target="Surface.Foreground" Value="{ThemeResource ButtonForegroundDisabled}"/>
                          </VisualState.Setters>
                        </VisualState>
                      </VisualStateGroup>
                    </VisualStateManager.VisualStateGroups>
                  </ContentPresenter>
                </ControlTemplate>
              </Setter.Value>
            </Setter>
          </Style>
          <Style x:Key="VPaste.SearchField" TargetType="Grid">
            <Setter Property="Height" Value="32"/>
            <Setter Property="CornerRadius" Value="16"/>
            <Setter Property="VerticalAlignment" Value="Center"/>
            <Setter Property="BackgroundSizing" Value="InnerBorderEdge"/>
            <Setter Property="Background" Value="{ThemeResource ControlFillColorDefaultBrush}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource CircleElevationBorderBrush}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="Padding" Value="3,1,5,1"/>
          </Style>
          <Style x:Key="VPaste.SearchFieldPointerOver" TargetType="Grid" BasedOn="{StaticResource VPaste.SearchField}">
            <Setter Property="Background" Value="{ThemeResource TextControlBackgroundPointerOver}"/>
          </Style>
          <Style x:Key="VPaste.SearchFieldFocused" TargetType="Grid" BasedOn="{StaticResource VPaste.SearchField}">
            <Setter Property="Background" Value="{ThemeResource TextControlBackgroundFocused}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource AccentButtonBackground}"/>
            <Setter Property="BorderThickness" Value="2"/>
            <!-- Keep the text and prefix at the same inset as the 1-DIP state. -->
            <Setter Property="Padding" Value="2,0,4,0"/>
          </Style>
          <Style x:Key="VPaste.DeveloperGroupSurface" TargetType="Border">
            <Setter Property="Background" Value="{ThemeResource VPaste.DeveloperToolbarSurface}"/>
            <Setter Property="BorderBrush" Value="{ThemeResource VPaste.DeveloperToolbarStroke}"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="CornerRadius" Value="16"/>
            <Setter Property="Padding" Value="2"/>
          </Style>
          <Style x:Key="VPaste.DeveloperBadge" TargetType="TextBlock">
            <Setter Property="FontSize" Value="9"/>
            <Setter Property="FontWeight" Value="ExtraBold"/>
            <Setter Property="Foreground" Value="{ThemeResource VPaste.DeveloperToolbarBadgeForeground}"/>
            <Setter Property="VerticalAlignment" Value="Center"/>
          </Style>
          <Style x:Key="VPaste.DeveloperDivider" TargetType="Border">
            <Setter Property="Background" Value="{ThemeResource VPaste.DeveloperToolbarDivider}"/>
            <Setter Property="Width" Value="1"/>
            <Setter Property="Height" Value="14"/>
            <Setter Property="VerticalAlignment" Value="Center"/>
          </Style>
          <Style x:Key="VPaste.SelectionBar" TargetType="Border" BasedOn="{StaticResource VPaste.Surface}">
            <Setter Property="Background" Value="{ThemeResource SolidBackgroundFillColorSecondaryBrush}"/>
            <Setter Property="CornerRadius" Value="10"/>
            <Setter Property="Padding" Value="12,8"/>
          </Style>
          <Style x:Key="VPaste.ClipboardHeader" TargetType="Grid">
            <Setter Property="Background" Value="{ThemeResource SystemControlTransparentBrush}"/>
          </Style>)";
    xaml += LR"(
          <Style x:Key="VPaste.CardMenuPresenter" TargetType="MenuFlyoutPresenter">
            <Setter Property="MinWidth" Value="220"/>
            <Setter Property="CornerRadius" Value="8"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="Padding" Value="0,4,0,4"/>
          </Style>
          <Style x:Key="VPaste.CompactMenuPresenter" TargetType="MenuFlyoutPresenter">
            <Setter Property="MinWidth" Value="168"/>
            <Setter Property="CornerRadius" Value="8"/>
            <Setter Property="BorderThickness" Value="1"/>
            <Setter Property="Padding" Value="0,4,0,4"/>
          </Style>
          <Style x:Key="VPaste.CardMenuSeparator" TargetType="MenuFlyoutSeparator">
            <Setter Property="Padding" Value="12,1,12,1"/>
            <Setter Property="Background" Value="{ThemeResource DividerStrokeColorDefaultBrush}"/>
          </Style>
          <Style x:Key="VPaste.CardMenuShortcutRow" TargetType="MenuFlyoutItem">
            <Setter Property="UseSystemFocusVisuals" Value="False"/>
            <Setter Property="Padding" Value="0"/>
            <Setter Property="Template">
              <Setter.Value>
                <ControlTemplate TargetType="MenuFlyoutItem">
                  <ContentPresenter Content="{TemplateBinding Tag}" HorizontalContentAlignment="Stretch"/>
                </ControlTemplate>
              </Setter.Value>
            </Setter>
          </Style>
          <Style x:Key="VPaste.CardMenuShortcut" TargetType="Button">
            <Setter Property="Width" Value="42"/>
            <Setter Property="Height" Value="38"/>
            <Setter Property="CornerRadius" Value="4"/>
            <Setter Property="HorizontalAlignment" Value="Center"/>
            <Setter Property="UseSystemFocusVisuals" Value="True"/>
            <Setter Property="Foreground" Value="{ThemeResource MenuFlyoutItemForeground}"/>
            <Setter Property="Template">
              <Setter.Value>
                <ControlTemplate TargetType="Button">
                  <Grid>
                    <ContentPresenter x:Name="Surface" Content="{TemplateBinding Content}"
                                      Background="{ThemeResource SystemControlTransparentBrush}"
                                      Foreground="{TemplateBinding Foreground}" CornerRadius="{TemplateBinding CornerRadius}"
                                      HorizontalContentAlignment="Center" VerticalContentAlignment="Center"
                                      Control.IsTemplateFocusTarget="True"/>
                    <TextBlock x:Name="AccentBrushHost" Width="0" Height="0" Opacity="0" IsHitTestVisible="False"
                               AutomationProperties.AccessibilityView="Raw"
                               Foreground="{ThemeResource VPaste.CardMenuIconAccent}"/>
                    <VisualStateManager.VisualStateGroups>
                      <VisualStateGroup x:Name="CommonStates">
                        <VisualState x:Name="Normal"/>
                        <VisualState x:Name="PointerOver">
                          <VisualState.Setters>
                            <Setter Target="Surface.Background" Value="{ThemeResource MenuFlyoutItemBackgroundPointerOver}"/>
                            <Setter Target="Surface.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundPointerOver}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource VPaste.CardMenuIconAccentPointerOver}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Pressed">
                          <VisualState.Setters>
                            <Setter Target="Surface.Background" Value="{ThemeResource MenuFlyoutItemBackgroundPressed}"/>
                            <Setter Target="Surface.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundPressed}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource VPaste.CardMenuIconAccentPressed}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Disabled">
                          <VisualState.Setters>
                            <Setter Target="Surface.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundDisabled}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundDisabled}"/>
                          </VisualState.Setters>
                        </VisualState>
                      </VisualStateGroup>
                    </VisualStateManager.VisualStateGroups>
                  </Grid>
                </ControlTemplate>
              </Setter.Value>
            </Setter>
          </Style>)";
    xaml += LR"(
          <Style x:Key="VPaste.CardMenuItem" TargetType="MenuFlyoutItem" BasedOn="{StaticResource DefaultMenuFlyoutItemStyle}">
            <Setter Property="Template">
              <Setter.Value>
                <ControlTemplate TargetType="MenuFlyoutItem">
                  <Grid x:Name="LayoutRoot" Padding="{TemplateBinding Padding}" Background="{TemplateBinding Background}"
                        BorderBrush="{TemplateBinding BorderBrush}" BorderThickness="{TemplateBinding BorderThickness}"
                        Margin="{StaticResource MenuFlyoutItemMargin}" CornerRadius="{TemplateBinding CornerRadius}">
                    <VisualStateManager.VisualStateGroups>
                      <VisualStateGroup x:Name="CommonStates">
                        <VisualState x:Name="Normal"/>
                        <VisualState x:Name="PointerOver">
                          <VisualState.Setters>
                            <Setter Target="LayoutRoot.Background" Value="{ThemeResource MenuFlyoutItemBackgroundPointerOver}"/>
                            <Setter Target="TextBlock.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundPointerOver}"/>
                            <Setter Target="IconContent.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundPointerOver}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource VPaste.CardMenuIconAccentPointerOver}"/>
                            <Setter Target="KeyboardAcceleratorTextBlock.Foreground" Value="{ThemeResource MenuFlyoutItemKeyboardAcceleratorTextForegroundPointerOver}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Pressed">
                          <VisualState.Setters>
                            <Setter Target="LayoutRoot.Background" Value="{ThemeResource MenuFlyoutItemBackgroundPressed}"/>
                            <Setter Target="TextBlock.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundPressed}"/>
                            <Setter Target="IconContent.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundPressed}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource VPaste.CardMenuIconAccentPressed}"/>
                            <Setter Target="KeyboardAcceleratorTextBlock.Foreground" Value="{ThemeResource MenuFlyoutItemKeyboardAcceleratorTextForegroundPressed}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Disabled">
                          <VisualState.Setters>
                            <Setter Target="LayoutRoot.Background" Value="{ThemeResource MenuFlyoutItemBackgroundDisabled}"/>
                            <Setter Target="TextBlock.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundDisabled}"/>
                            <Setter Target="IconContent.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundDisabled}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource MenuFlyoutItemForegroundDisabled}"/>
                            <Setter Target="KeyboardAcceleratorTextBlock.Foreground" Value="{ThemeResource MenuFlyoutItemKeyboardAcceleratorTextForegroundDisabled}"/>
                          </VisualState.Setters>
                        </VisualState>
                      </VisualStateGroup>
                      <VisualStateGroup x:Name="CheckPlaceholderStates">)";
    xaml += LR"(
                        <VisualState x:Name="NoPlaceholder"/>
                        <VisualState x:Name="CheckPlaceholder">
                          <VisualState.Setters>
                            <Setter Target="TextBlock.Margin" Value="{ThemeResource MenuFlyoutItemPlaceholderThemeThickness}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="IconPlaceholder">
                          <VisualState.Setters>
                            <Setter Target="TextBlock.Margin" Value="{ThemeResource MenuFlyoutItemPlaceholderThemeThickness}"/>
                            <Setter Target="IconRoot.Visibility" Value="Visible"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="CheckAndIconPlaceholder">
                          <VisualState.Setters>
                            <Setter Target="TextBlock.Margin" Value="{ThemeResource MenuFlyoutItemDoublePlaceholderThemeThickness}"/>
                            <Setter Target="IconRoot.Margin" Value="{ThemeResource MenuFlyoutItemPlaceholderThemeThickness}"/>
                            <Setter Target="IconRoot.Visibility" Value="Visible"/>
                          </VisualState.Setters>
                        </VisualState>
                      </VisualStateGroup>
                      <VisualStateGroup x:Name="PaddingSizeStates">
                        <VisualState x:Name="DefaultPadding"/>
                        <VisualState x:Name="NarrowPadding">
                          <Storyboard>
                            <ObjectAnimationUsingKeyFrames Storyboard.TargetName="LayoutRoot" Storyboard.TargetProperty="Padding">
                              <DiscreteObjectKeyFrame KeyTime="0" Value="{StaticResource MenuFlyoutItemThemePaddingNarrow}"/>
                            </ObjectAnimationUsingKeyFrames>
                          </Storyboard>
                        </VisualState>
                      </VisualStateGroup>
                      <VisualStateGroup x:Name="KeyboardAcceleratorTextVisibility">
                        <VisualState x:Name="KeyboardAcceleratorTextCollapsed"/>
                        <VisualState x:Name="KeyboardAcceleratorTextVisible">
                          <VisualState.Setters>
                            <Setter Target="KeyboardAcceleratorTextBlock.Visibility" Value="Visible"/>
                          </VisualState.Setters>
                        </VisualState>
                      </VisualStateGroup>
                    </VisualStateManager.VisualStateGroups>
                    <Grid.ColumnDefinitions>
                      <ColumnDefinition Width="*"/>
                      <ColumnDefinition Width="Auto"/>
                    </Grid.ColumnDefinitions>
                    <TextBlock x:Name="AccentBrushHost" Width="0" Height="0" Opacity="0" IsHitTestVisible="False"
                               AutomationProperties.AccessibilityView="Raw"
                               Foreground="{ThemeResource VPaste.CardMenuIconAccent}"/>
                    <Viewbox x:Name="IconRoot" HorizontalAlignment="Left" VerticalAlignment="Center" Width="16" Height="16" Visibility="Collapsed">
                      <ContentPresenter x:Name="IconContent" Content="{TemplateBinding Tag}" Foreground="{TemplateBinding Foreground}"/>
                    </Viewbox>
                    <TextBlock x:Name="TextBlock" Text="{TemplateBinding Text}" TextTrimming="{ThemeResource MenuFlyoutItemTextTrimming}"
                               Foreground="{TemplateBinding Foreground}" HorizontalAlignment="{TemplateBinding HorizontalContentAlignment}"
                               VerticalAlignment="{TemplateBinding VerticalContentAlignment}"/>
                    <TextBlock x:Name="KeyboardAcceleratorTextBlock" Grid.Column="1" Style="{ThemeResource CaptionTextBlockStyle}"
                               Text="{TemplateBinding KeyboardAcceleratorTextOverride}"
                               MinWidth="{Binding RelativeSource={RelativeSource TemplatedParent}, Path=TemplateSettings.KeyboardAcceleratorTextMinWidth}"
                               Margin="24,4,0,0" Foreground="{ThemeResource MenuFlyoutItemKeyboardAcceleratorTextForeground}"
                               TextAlignment="Right" HorizontalAlignment="Right" VerticalAlignment="{TemplateBinding VerticalContentAlignment}"
                               Visibility="Collapsed" AutomationProperties.AccessibilityView="Raw"/>
                  </Grid>
                </ControlTemplate>
              </Setter.Value>
            </Setter>
          </Style>)";
    xaml += LR"(
          <Style x:Key="VPaste.CardMenuSubItem" TargetType="MenuFlyoutSubItem" BasedOn="{StaticResource DefaultMenuFlyoutSubItemStyle}">
            <Setter Property="Template">
              <Setter.Value>
                <ControlTemplate TargetType="MenuFlyoutSubItem">
                  <Grid x:Name="LayoutRoot" Padding="{TemplateBinding Padding}" Background="{TemplateBinding Background}"
                        BorderBrush="{TemplateBinding BorderBrush}" BorderThickness="{TemplateBinding BorderThickness}"
                        Margin="{StaticResource MenuFlyoutItemMargin}" CornerRadius="{TemplateBinding CornerRadius}">
                    <VisualStateManager.VisualStateGroups>
                      <VisualStateGroup x:Name="CommonStates">
                        <VisualState x:Name="Normal"/>
                        <VisualState x:Name="PointerOver">
                          <VisualState.Setters>
                            <Setter Target="LayoutRoot.Background" Value="{ThemeResource MenuFlyoutSubItemBackgroundPointerOver}"/>
                            <Setter Target="TextBlock.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundPointerOver}"/>
                            <Setter Target="SubItemChevron.Foreground" Value="{ThemeResource MenuFlyoutSubItemChevronPointerOver}"/>
                            <Setter Target="IconContent.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundPointerOver}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource VPaste.CardMenuIconAccentPointerOver}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Pressed">
                          <VisualState.Setters>
                            <Setter Target="LayoutRoot.Background" Value="{ThemeResource MenuFlyoutSubItemBackgroundPressed}"/>
                            <Setter Target="TextBlock.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundPressed}"/>
                            <Setter Target="SubItemChevron.Foreground" Value="{ThemeResource MenuFlyoutSubItemChevronPressed}"/>
                            <Setter Target="IconContent.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundPressed}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource VPaste.CardMenuIconAccentPressed}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="SubMenuOpened">
                          <VisualState.Setters>
                            <Setter Target="LayoutRoot.Background" Value="{ThemeResource MenuFlyoutSubItemBackgroundSubMenuOpened}"/>
                            <Setter Target="TextBlock.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundSubMenuOpened}"/>
                            <Setter Target="SubItemChevron.Foreground" Value="{ThemeResource MenuFlyoutSubItemChevronSubMenuOpened}"/>
                            <Setter Target="IconContent.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundSubMenuOpened}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource VPaste.CardMenuIconAccentPointerOver}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="Disabled">
                          <VisualState.Setters>
                            <Setter Target="LayoutRoot.Background" Value="{ThemeResource MenuFlyoutSubItemBackgroundDisabled}"/>
                            <Setter Target="TextBlock.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundDisabled}"/>
                            <Setter Target="SubItemChevron.Foreground" Value="{ThemeResource MenuFlyoutSubItemChevronDisabled}"/>
                            <Setter Target="IconContent.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundDisabled}"/>
                            <Setter Target="AccentBrushHost.Foreground" Value="{ThemeResource MenuFlyoutSubItemForegroundDisabled}"/>
                          </VisualState.Setters>
                        </VisualState>
                      </VisualStateGroup>)";
    xaml += LR"(
                      <VisualStateGroup x:Name="CheckPlaceholderStates">
                        <VisualState x:Name="NoPlaceholder"/>
                        <VisualState x:Name="CheckPlaceholder">
                          <VisualState.Setters>
                            <Setter Target="TextBlock.Margin" Value="{ThemeResource MenuFlyoutItemPlaceholderThemeThickness}"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="IconPlaceholder">
                          <VisualState.Setters>
                            <Setter Target="TextBlock.Margin" Value="{ThemeResource MenuFlyoutItemPlaceholderThemeThickness}"/>
                            <Setter Target="IconRoot.Visibility" Value="Visible"/>
                          </VisualState.Setters>
                        </VisualState>
                        <VisualState x:Name="CheckAndIconPlaceholder">
                          <VisualState.Setters>
                            <Setter Target="TextBlock.Margin" Value="{ThemeResource MenuFlyoutItemDoublePlaceholderThemeThickness}"/>
                            <Setter Target="IconRoot.Margin" Value="{ThemeResource MenuFlyoutItemPlaceholderThemeThickness}"/>
                            <Setter Target="IconRoot.Visibility" Value="Visible"/>
                          </VisualState.Setters>
                        </VisualState>
                      </VisualStateGroup>
                      <VisualStateGroup x:Name="PaddingSizeStates">
                        <VisualState x:Name="DefaultPadding"/>
                        <VisualState x:Name="NarrowPadding">
                          <Storyboard>
                            <ObjectAnimationUsingKeyFrames Storyboard.TargetName="LayoutRoot" Storyboard.TargetProperty="Padding">
                              <DiscreteObjectKeyFrame KeyTime="0" Value="{StaticResource MenuFlyoutItemThemePaddingNarrow}"/>
                            </ObjectAnimationUsingKeyFrames>
                          </Storyboard>
                        </VisualState>
                      </VisualStateGroup>
                    </VisualStateManager.VisualStateGroups>
                    <Grid>
                      <Grid.ColumnDefinitions>
                        <ColumnDefinition Width="*"/>
                        <ColumnDefinition Width="Auto"/>
                      </Grid.ColumnDefinitions>
                      <TextBlock x:Name="AccentBrushHost" Width="0" Height="0" Opacity="0" IsHitTestVisible="False"
                                 AutomationProperties.AccessibilityView="Raw"
                                 Foreground="{ThemeResource VPaste.CardMenuIconAccent}"/>
                      <Viewbox x:Name="IconRoot" Grid.Column="0" HorizontalAlignment="Left" VerticalAlignment="Center" Width="16" Height="16" Visibility="Collapsed">
                        <ContentPresenter x:Name="IconContent" Content="{TemplateBinding Tag}" Foreground="{TemplateBinding Foreground}"/>
                      </Viewbox>
                      <TextBlock x:Name="TextBlock" Grid.Column="0" Foreground="{TemplateBinding Foreground}" Text="{TemplateBinding Text}"
                                 TextTrimming="{ThemeResource MenuFlyoutItemTextTrimming}" HorizontalAlignment="{TemplateBinding HorizontalContentAlignment}"
                                 VerticalAlignment="{TemplateBinding VerticalContentAlignment}"/>
                      <FontIcon x:Name="SubItemChevron" Grid.Column="1" Glyph="&#xE974;" FontFamily="{ThemeResource SymbolThemeFontFamily}"
                                FontSize="12" AutomationProperties.AccessibilityView="Raw" Foreground="{ThemeResource MenuFlyoutSubItemChevron}"
                                Margin="{StaticResource MenuFlyoutItemChevronMargin}" MirroredWhenRightToLeft="True"/>
                    </Grid>
                  </Grid>
                </ControlTemplate>
              </Setter.Value>
            </Setter>
          </Style>
        </ResourceDictionary>)";
    Application::Current().Resources().MergedDictionaries().Append(
        Markup::XamlReader::Load(winrt::hstring{xaml}).as<ResourceDictionary>());
}

inline void ApplyStyle(const winrt::Microsoft::UI::Xaml::FrameworkElement &element,
                       const wchar_t *key) {
    element.Style(winrt::Microsoft::UI::Xaml::Application::Current().Resources()
        .Lookup(winrt::box_value(key)).as<winrt::Microsoft::UI::Xaml::Style>());
}

inline void ApplyHeaderButton(const winrt::Microsoft::UI::Xaml::Controls::Button &button,
                              const wchar_t *styleKey = L"VPaste.HeaderButton") {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    ApplyStyle(button, styleKey);
    button.Width(HeaderButtonWidth);
    button.Height(HeaderButtonHeight);
    button.Padding(UniformThickness(0));
    button.BorderThickness(UniformThickness(1));
    button.BackgroundSizing(BackgroundSizing::InnerBorderEdge);
    button.VerticalAlignment(VerticalAlignment::Center);
    button.HorizontalContentAlignment(HorizontalAlignment::Center);
    button.VerticalContentAlignment(VerticalAlignment::Center);
    button.UseSystemFocusVisuals(true);
    // Keep the native Disabled foreground and scope transparent chrome to this button.
    const auto resources = button.Resources();
    const auto transparent = button.Background();
    for (auto key : {L"ButtonBackgroundDisabled", L"ButtonBorderBrushDisabled",
                     L"AccentButtonBackgroundDisabled", L"AccentButtonBorderBrushDisabled"}) {
        resources.Insert(winrt::box_value(key), transparent);
    }
    // FontIcons created by NamedIconButton must inherit the template's state foreground.
    if (const auto icon = button.Content().try_as<FontIcon>()) icon.ClearValue(FrameworkElement::StyleProperty());
}

inline std::string_view ResourceBytes(wchar_t const *name) {
    const auto module = GetModuleHandleW(L"VPasteWinUiPanel.dll");
    const auto resource = FindResourceW(module, name, RT_RCDATA);
    winrt::check_bool(resource != nullptr);
    const auto bytes = static_cast<char const *>(LockResource(LoadResource(module, resource)));
    winrt::check_bool(bytes != nullptr);
    return {bytes, SizeofResource(module, resource)};
}

inline winrt::hstring Text(const wchar_t *key, const wchar_t *english = nullptr) {
    return winrt::hstring{Localized(key, english)};
}

// Simplified Chinese is embedded, so startup and switching never wait for the backend.
inline void UseLanguage(bool english) {
    static const auto chinese = [] {
        Translations labels;
        for (const auto &entry : winrt::Windows::Data::Json::JsonObject::Parse(
                 winrt::to_hstring(ResourceBytes(L"VPASTE_CHINESE_LABELS"))))
            labels.emplace(entry.Key().c_str(), entry.Value().GetString().c_str());
        return labels;
    }();
    SetTranslations(english ? Translations{} : chinese);
}

inline winrt::hstring TypeLabel(const winrt::hstring &type) {
    if (type == L"Image") return Text(L"Image");
    if (type == L"File") return Text(L"File");
    if (type == L"TextFile") return Text(L"Text file");
    if (type == L"Link") return Text(L"Link");
    if (type == L"Color") return Text(L"Color");
    return Text(L"Text");
}

inline winrt::hstring TypeGlyph(const winrt::hstring &type) {
    if (type == L"Image") return L"\uEB9F"; // Photo2
    if (type == L"File") return L"\uE8B7"; // OpenFolderHorizontal
    if (type == L"Link") return L"\uE71B"; // Link
    if (type == L"Color") return L"\uE790"; // Color
    return L"\uE8A5"; // Document
}

inline winrt::Microsoft::UI::Xaml::Controls::FontIcon Glyph(const winrt::hstring &glyph) {
    winrt::Microsoft::UI::Xaml::Controls::FontIcon icon;
    icon.Glyph(glyph);
    ApplyStyle(icon, L"VPaste.Glyph");
    return icon;
}

inline winrt::Microsoft::UI::Xaml::Controls::FontIcon CompactSymbol(
    winrt::Microsoft::UI::Xaml::Controls::Symbol symbol) {
    auto icon = Glyph(winrt::hstring{std::wstring(1, static_cast<wchar_t>(symbol))});
    icon.FontSize(CompactIconSize);
    return icon;
}

inline winrt::Microsoft::UI::Xaml::Controls::StackPanel EmptyState(
    const winrt::hstring &glyph, const winrt::hstring &title, const winrt::hstring &description) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    StackPanel panel;
    panel.Spacing(6);
    panel.MaxWidth(380);
    panel.HorizontalAlignment(HorizontalAlignment::Center);
    panel.VerticalAlignment(VerticalAlignment::Center);
    TextBlock heading;
    heading.Text(title);
    heading.TextAlignment(TextAlignment::Center);
    ApplyStyle(heading, L"VPaste.EmptyTitle");
    TextBlock detail;
    detail.Text(description);
    detail.TextWrapping(TextWrapping::Wrap);
    detail.TextAlignment(TextAlignment::Center);
    detail.MaxWidth(340);
    detail.LineHeight(19);
    ApplyStyle(detail, L"VPaste.Secondary");
    // 使用柔和圆底徽章包裹空状态图标，保持 Children[0]=图标徽章, [1]=主标题, [2]=副文案的索引契约。
    Border iconBadge;
    ApplyStyle(iconBadge, L"VPaste.EmptyIconBadge");
    auto icon = Glyph(glyph);
    icon.FontSize(22);
    icon.HorizontalAlignment(HorizontalAlignment::Center);
    icon.VerticalAlignment(VerticalAlignment::Center);
    iconBadge.Child(icon);
    panel.Children().Append(heading);
    panel.Children().Append(detail);
    panel.Children().InsertAt(0, iconBadge);
    return panel;
}

inline void NameIconButton(const winrt::Microsoft::UI::Xaml::Controls::Button &button,
                           const winrt::hstring &label) {
    winrt::Microsoft::UI::Xaml::Automation::AutomationProperties::SetName(button, label);
    winrt::Microsoft::UI::Xaml::Controls::ToolTipService::SetToolTip(button, winrt::box_value(label));
}

inline winrt::Microsoft::UI::Xaml::Controls::Button NamedIconButton(
    const winrt::Microsoft::UI::Xaml::Controls::IconElement &icon, const winrt::hstring &label) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    Button button;
    ApplyStyle(button, L"VPaste.IconButton");
    button.Width(CompactActionSize);
    button.Height(CompactActionSize);
    button.Padding(Thickness{0});
    // SymbolIcon has no FontSize property and otherwise renders at its system
    // default. Use the same symbol glyph at an explicit compact size.
    if (const auto symbol = icon.try_as<SymbolIcon>()) button.Content(CompactSymbol(symbol.Symbol()));
    else button.Content(icon);
    NameIconButton(button, label);
    return button;
}

inline winrt::Microsoft::UI::Xaml::Controls::ContentDialog MakeConfirmationDialog(
    const winrt::Microsoft::UI::Xaml::FrameworkElement &owner,
    const winrt::hstring &title, const winrt::hstring &content,
    const winrt::hstring &confirm, const winrt::hstring &cancel) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    ContentDialog dialog;
    dialog.XamlRoot(owner.XamlRoot());
    dialog.RequestedTheme(owner.ActualTheme());
    dialog.Title(winrt::box_value(title));
    dialog.Content(winrt::box_value(content));
    dialog.PrimaryButtonText(confirm);
    dialog.CloseButtonText(cancel);
    dialog.DefaultButton(ContentDialogButton::Close);
    return dialog;
}

inline winrt::Microsoft::UI::Xaml::Controls::Button AuxiliaryClose(const winrt::hstring &label) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    auto button = NamedIconButton(SymbolIcon{Symbol::Cancel}, label);
    ApplyStyle(button, L"SubtleButtonStyle");
    button.CornerRadius(UniformRadius(6));
    Automation::AutomationProperties::SetAutomationId(button, L"AuxiliaryClose");
    return button;
}

inline winrt::Microsoft::UI::Xaml::Controls::Grid AuxiliaryCaption(
    const winrt::Microsoft::UI::Xaml::Controls::TextBlock &title,
    const winrt::Microsoft::UI::Xaml::FrameworkElement &commands,
    const winrt::Microsoft::UI::Xaml::Controls::IconElement &icon = nullptr) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    Grid caption;
    ApplyStyle(caption, L"VPaste.AuxiliaryCaption");
    caption.MinHeight(AuxiliaryActionHeight); caption.ColumnSpacing(AuxiliaryGap);
    if (icon) {
        ColumnDefinition lead;
        lead.Width(GridLength{1, GridUnitType::Auto});
        caption.ColumnDefinitions().Append(lead);
        icon.VerticalAlignment(VerticalAlignment::Center);
        Automation::AutomationProperties::SetAccessibilityView(icon, Automation::Peers::AccessibilityView::Raw);
        caption.Children().Append(icon);
    }
    ColumnDefinition end;
    end.Width(GridLength{1, GridUnitType::Auto});
    caption.ColumnDefinitions().Append(ColumnDefinition{});
    caption.ColumnDefinitions().Append(end);
    ApplyStyle(title, L"VPaste.AuxiliaryTitle");
    title.TextWrapping(TextWrapping::NoWrap);
    Automation::AutomationProperties::SetAutomationId(title, L"AuxiliaryTitle");
    Grid::SetColumn(title, icon ? 1 : 0); caption.Children().Append(title);
    commands.VerticalAlignment(VerticalAlignment::Center);
    Grid::SetColumn(commands, icon ? 2 : 1); caption.Children().Append(commands);
    return caption;
}

inline winrt::Microsoft::UI::Xaml::Controls::Border AuxiliaryGroup(
    const winrt::Microsoft::UI::Xaml::UIElement &content) {
    winrt::Microsoft::UI::Xaml::Controls::Border group;
    ApplyStyle(group, L"VPaste.AuxiliaryGroup");
    group.Child(content);
    return group;
}

inline void StyleAuxiliaryAction(const winrt::Microsoft::UI::Xaml::Controls::Button &button, bool primary = false) {
    if (primary) ApplyStyle(button, L"AccentButtonStyle");
    button.MinHeight(AuxiliaryActionHeight); button.MinWidth(76);
}

inline winrt::Microsoft::UI::Xaml::Controls::Border AuxiliaryFooter(
    const winrt::Microsoft::UI::Xaml::Controls::StackPanel &actions) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    actions.Orientation(Orientation::Horizontal);
    actions.Spacing(AuxiliaryGap);
    actions.HorizontalAlignment(HorizontalAlignment::Right);
    Controls::Border footer; ApplyStyle(footer, L"VPaste.AuxiliaryFooter"); footer.Child(actions);
    return footer;
}

// The native host owns this shared brush. Transparent paint preserves hit
// testing while exposing its one system backdrop, including in the other views.
inline winrt::Microsoft::UI::Xaml::Media::Brush WindowCanvasBackground() {
    auto resources = winrt::Microsoft::UI::Xaml::Application::Current().Resources();
    auto brush = resources.TryLookup(winrt::box_value(WindowCanvasResource));
    if (!brush) brush = resources.Lookup(winrt::box_value(L"ApplicationPageBackgroundThemeBrush"));
    return brush.as<winrt::Microsoft::UI::Xaml::Media::Brush>();
}

// 专属 dwExtraInfo 标记（ASCII "VPFG"），用于区分前景破锁合成输入与用户物理输入/自有钩子。
inline constexpr ULONG_PTR ForegroundUnlockInputExtraInfo = 0x56504647ULL;

// 纯逻辑判定：仅当物理左/右 Alt 均未按住时允许注入配对 VK_LMENU down+up 打破 Foreground Lock，
// 避免在用户按住 Alt+V / Alt+1..9 期间发 KEYUP 打断快捷键提示，或向欧式键盘注入 AltGr。
inline WORD SelectForegroundUnlockVirtualKey(bool leftAltDown, bool rightAltDown) noexcept {
    if (!leftAltDown && !rightAltDown) return VK_LMENU;
    return 0;
}

struct InactivePanelInput {
    bool down = false;
    bool pressedSinceLastPoll = false;
    HWND foreground = nullptr;
    bool external = false;
};

inline InactivePanelInput SampleInactivePanelInput() noexcept {
    const int buttons = GetAsyncKeyState(VK_LBUTTON) | GetAsyncKeyState(VK_RBUTTON) | GetAsyncKeyState(VK_MBUTTON);
    const HWND foreground = GetForegroundWindow();
    DWORD process = 0;
    if (foreground) GetWindowThreadProcessId(foreground, &process);
    // The low bit is best effort: another application can consume it first.
    return {(buttons & 0x8000) != 0, (buttons & 1) != 0, foreground,
        process != 0 && process != GetCurrentProcessId()};
}

struct InactiveOutsideClickGuard {
    bool visible = false;
    bool foreground = false;
    bool tagManagerViewActive = false;
    bool hiddenForCardDrag = false;
    bool sizePreviewActive = false;
    bool deleteConfirmationOpen = false;
    bool nativeEditorOpen = false;
};

struct InactiveOutsideClickDetector {
    bool mouseWasDown = false;
    HWND lastForeground = nullptr;

    void Reset(bool currentlyDown, HWND foreground = nullptr) noexcept {
        mouseWasDown = currentlyDown;
        lastForeground = foreground;
    }

    bool Observe(InactivePanelInput input, POINT cursor, RECT const &bounds,
                 InactiveOutsideClickGuard const &guard) noexcept {
        const bool wasDown = std::exchange(mouseWasDown, input.down);
        // Ignore transient null HWNDs. Consume changes even under a guard.
        const bool switched = input.external && input.foreground && lastForeground &&
            input.foreground != lastForeground;
        if (input.foreground) lastForeground = input.foreground;
        if (!guard.visible || guard.foreground || guard.tagManagerViewActive ||
            guard.hiddenForCardDrag || guard.sizePreviewActive ||
            guard.deleteConfirmationOpen || guard.nativeEditorOpen) {
            return false;
        }
        if (switched) return true;
        if (wasDown || (!input.down && !input.pressedSinceLastPoll)) return false;
        if (bounds.right <= bounds.left || bounds.bottom <= bounds.top) return false;
        return PtInRect(&bounds, cursor) == FALSE;
    }
};

// 后台唤起面板/托盘弹窗/编辑器时的三层渐进前台激活：
// Layer 1：直接前台快路径（持有合法 WM_HOTKEY 前台权时零 AttachThreadInput、零 SendInput）；
// Layer 2：附加外部前台输入队列 + BringWindowToTop + SetActiveWindow + SetForegroundWindow；
// Layer 3：仅当前两层均失败时，触发单次配对 VK_LMENU 破锁回退（规避物理 Alt 冲突）。
inline bool ActivateWindowFromBackground(HWND window) noexcept {
    if (!window || !IsWindow(window)) return false;
    if (GetForegroundWindow() == window) return true;

    // Layer 1: 持有合法前台权快路径
    BringWindowToTop(window);
    if (SetForegroundWindow(window) != FALSE || GetForegroundWindow() == window) {
        return true;
    }

    // Layer 2: 输入队列附加 + 补齐 SetActiveWindow
    const auto foreground = GetForegroundWindow();
    const auto foregroundThread = foreground ? GetWindowThreadProcessId(foreground, nullptr) : 0;
    const auto currentThread = GetCurrentThreadId();
    if (foregroundThread != 0 && foregroundThread != currentThread) {
        const bool attached = AttachThreadInput(currentThread, foregroundThread, TRUE) != FALSE;
        BringWindowToTop(window);
        SetActiveWindow(window);
        const bool focused = SetForegroundWindow(window) != FALSE || GetForegroundWindow() == window;
        if (attached) AttachThreadInput(currentThread, foregroundThread, FALSE);
        if (focused || GetForegroundWindow() == window) return true;
    }

    // Layer 3: Foreground Lock 破锁回退（单次，绝不循环）
    const bool leftAltDown = (GetAsyncKeyState(VK_LMENU) & 0x8000) != 0;
    const bool rightAltDown = (GetAsyncKeyState(VK_RMENU) & 0x8000) != 0;
    if (const WORD unlockVk = SelectForegroundUnlockVirtualKey(leftAltDown, rightAltDown); unlockVk != 0) {
        INPUT inputs[2]{};
        inputs[0].type = INPUT_KEYBOARD;
        inputs[0].ki.wVk = unlockVk;
        inputs[0].ki.dwFlags = KEYEVENTF_EXTENDEDKEY;
        inputs[0].ki.dwExtraInfo = ForegroundUnlockInputExtraInfo;
        inputs[1].type = INPUT_KEYBOARD;
        inputs[1].ki.wVk = unlockVk;
        inputs[1].ki.dwFlags = KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP;
        inputs[1].ki.dwExtraInfo = ForegroundUnlockInputExtraInfo;
        (void)SendInput(2, inputs, sizeof(INPUT));
    }
    BringWindowToTop(window);
    SetActiveWindow(window);
    (void)SetForegroundWindow(window);
    return GetForegroundWindow() == window;
}

// RequestedTheme 赋值后同一 UI 帧内 ActualTheme 尚未刷新，显式浅色/深色主题应立即使用请求值。
inline bool ResolveDarkTheme(winrt::Microsoft::UI::Xaml::ElementTheme requested,
                             winrt::Microsoft::UI::Xaml::ElementTheme actual) noexcept {
    using winrt::Microsoft::UI::Xaml::ElementTheme;
    if (requested == ElementTheme::Dark) return true;
    if (requested == ElementTheme::Light) return false;
    return actual == ElementTheme::Dark;
}

} // namespace vpaste::winui
