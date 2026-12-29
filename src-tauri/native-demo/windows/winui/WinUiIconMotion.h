#pragma once
#include "WinUiAppearance.h"
#include "WinUiMotion.h"
#include <winrt/Microsoft.UI.Input.h>
#include <winrt/Microsoft.UI.Xaml.Controls.AnimatedVisuals.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Windows.System.h>

namespace vpaste::winui {
enum class IconInteraction { Normal, PointerOver, Pressed, ReleasedOver, Reset };
enum class AnimatedIconHover { Official, Scale };

template<typename Update>
void BindIconInteraction(winrt::Microsoft::UI::Xaml::Controls::Button const &button, Update update) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    using winrt::Microsoft::UI::Input::PointerDeviceType;
    using winrt::Windows::System::VirtualKey;
    const auto onPointer = [&](RoutedEvent const &event, Input::PointerEventHandler const &handler) {
        // ButtonBase handles presses and releases before ordinary routed handlers.
        button.AddHandler(event, winrt::box_value(handler), true);
    };
    onPointer(UIElement::PointerEnteredEvent(), [update](auto const &sender, auto const &args) {
        if (sender.template as<Button>().IsEnabled() && args.Pointer().PointerDeviceType() != PointerDeviceType::Touch)
            update(IconInteraction::PointerOver);
    });
    onPointer(UIElement::PointerPressedEvent(), [update](auto const &sender, auto const &args) {
        const auto control = sender.template as<Button>();
        if (control.IsEnabled() && args.GetCurrentPoint(control).Properties().IsLeftButtonPressed())
            update(IconInteraction::Pressed);
    });
    onPointer(UIElement::PointerReleasedEvent(), [update](auto const &sender, auto const &args) {
        const auto control = sender.template as<Button>();
        if (!control.IsLoaded() || control.Visibility() != Visibility::Visible) {
            update(IconInteraction::Reset);
            return;
        }
        const auto point = args.GetCurrentPoint(control).Position();
        const bool over = control.IsEnabled() && args.Pointer().PointerDeviceType() != PointerDeviceType::Touch &&
            point.X >= 0 && point.Y >= 0 && point.X < control.ActualWidth() && point.Y < control.ActualHeight();
        update(over ? IconInteraction::ReleasedOver : IconInteraction::Normal);
    });
    const Input::PointerEventHandler pointerReset{[update](auto const &, auto const &) { update(IconInteraction::Normal); }};
    onPointer(UIElement::PointerExitedEvent(), pointerReset);
    onPointer(UIElement::PointerCaptureLostEvent(), pointerReset);
    onPointer(UIElement::PointerCanceledEvent(), pointerReset);

    button.AddHandler(UIElement::KeyDownEvent(), winrt::box_value(Input::KeyEventHandler{
        [update](auto const &sender, auto const &args) {
            if (sender.template as<Button>().IsEnabled() && !args.KeyStatus().WasKeyDown &&
                (args.Key() == VirtualKey::Space || args.Key() == VirtualKey::Enter))
                update(IconInteraction::Pressed);
        }}), true);
    button.AddHandler(UIElement::KeyUpEvent(), winrt::box_value(Input::KeyEventHandler{
        [update](auto const &, auto const &args) {
            if (args.Key() == VirtualKey::Space || args.Key() == VirtualKey::Enter) update(IconInteraction::Normal);
        }}), true);
    button.GotFocus([update](auto const &sender, auto const &) {
        if (sender.template as<Button>().FocusState() == FocusState::Keyboard) update(IconInteraction::Reset);
    });
    button.LostFocus([update](auto const &, auto const &) { update(IconInteraction::Reset); });
    button.Unloaded([update](auto const &, auto const &) { update(IconInteraction::Reset); });
    button.RegisterPropertyChangedCallback(Control::IsEnabledProperty(), [update](auto const &sender, auto const &) {
        if (!sender.template as<Button>().IsEnabled()) update(IconInteraction::Reset);
    });
    button.RegisterPropertyChangedCallback(UIElement::VisibilityProperty(), [update](auto const &sender, auto const &) {
        if (sender.template as<Button>().Visibility() != Visibility::Visible) update(IconInteraction::Reset);
    });
}

inline winrt::Microsoft::UI::Xaml::Controls::AnimatedIcon MakeAnimatedIcon(
    winrt::Microsoft::UI::Xaml::Controls::IAnimatedVisualSource2 const &source,
    winrt::Microsoft::UI::Xaml::Controls::Symbol symbol) {
    using namespace winrt::Microsoft::UI::Xaml;
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    FontIconSource fallback;
    fallback.FontFamily(Media::FontFamily{L"Segoe MDL2 Assets"});
    fallback.FontSize(CompactIconSize);
    fallback.Glyph(winrt::hstring{std::wstring(1, static_cast<wchar_t>(symbol))});
    AnimatedIcon icon;
    icon.Width(CompactIconSize);
    icon.Height(CompactIconSize);
    icon.IsHitTestVisible(false);
    icon.FallbackIconSource(fallback);
    icon.Source(source);
    AnimatedIcon::SetState(icon, L"Normal");
    return icon;
}

inline constexpr wchar_t IconScaleResource[] = L"VPaste.IconScale";

inline void SetGlyphInteraction(winrt::Microsoft::UI::Xaml::FrameworkElement const &icon,
                                 IconInteraction interaction, bool enabled = NativeAnimationsEnabled()) {
    using namespace winrt::Microsoft::UI::Composition;
    using winrt::Microsoft::UI::Xaml::Media::CompositionTarget;
    using winrt::Windows::Foundation::Numerics::float3;
    constexpr float3 rest{1, 1, 1}, compressed{0.92f, 0.92f, 1};
    const auto key = winrt::box_value(IconScaleResource);
    const auto resources = icon.Resources();
    if (!enabled || interaction == IconInteraction::Reset) {
        // Remove 仅作用于本地 ResourceDictionary，必须先校验 HasKey 避免 TryLookup 误命中后抛 E_FAIL 闪退。
        if (resources.HasKey(key)) {
            if (const auto previous = resources.TryLookup(key)) {
                icon.StopAnimation(previous.as<ICompositionAnimationBase>());
            }
            resources.Remove(key);
            icon.Scale(rest);
        }
        return;
    }
    if (!icon.IsLoaded() || (interaction == IconInteraction::Normal && !resources.HasKey(key))) return;

    // The XAML animation facade scales the artwork without changing button
    // bounds, capture, focus chrome or elevated parent surfaces.
    icon.CenterPoint({static_cast<float>(icon.ActualWidth() / 2), static_cast<float>(icon.ActualHeight() / 2), 0});
    const auto compositor = CompositionTarget::GetCompositorForCurrentThread();
    const auto &timing = CachedMotionTiming();
    const auto &curve = timing.easingEnter;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto animation = compositor.CreateVector3KeyFrameAnimation();
    animation.Target(L"Scale");
    animation.InsertExpressionKeyFrame(0, L"this.StartingValue");
    if (interaction == IconInteraction::PointerOver) animation.InsertKeyFrame(0.4f, {1.08f, 1.08f, 1}, easing);
    const bool pressed = interaction == IconInteraction::Pressed;
    animation.InsertKeyFrame(1, pressed ? compressed : rest, easing);
    animation.Duration(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{pressed ? timing.durationQuick : timing.durationFast}));
    icon.StartAnimation(animation);
    resources.Insert(key, animation);
}

inline void SetAnimatedIconInteraction(winrt::Microsoft::UI::Xaml::Controls::AnimatedIcon const &icon,
                                       IconInteraction interaction, winrt::Microsoft::UI::Xaml::Controls::Grid const &scaleHost,
                                       bool enabled = NativeAnimationsEnabled()) {
    using winrt::Microsoft::UI::Xaml::Controls::AnimatedIcon;
    const wchar_t *state = L"Normal";
    if (enabled) {
        if (interaction == IconInteraction::Pressed) state = L"Pressed";
        else if (!scaleHost &&
                 (interaction == IconInteraction::PointerOver || interaction == IconInteraction::ReleasedOver))
            state = L"PointerOver";
    }
    if (AnimatedIcon::GetState(icon) != state) AnimatedIcon::SetState(icon, state);
    if (scaleHost) {
        // Release any hover scale while the visual source handles the press.
        SetGlyphInteraction(scaleHost, interaction == IconInteraction::Pressed ? IconInteraction::Normal : interaction, enabled);
    }
}

inline void BindAnimatedIcon(winrt::Microsoft::UI::Xaml::Controls::Button const &button,
                            AnimatedIconHover hover = AnimatedIconHover::Official) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    const auto icon = button.Content().as<AnimatedIcon>();
    Grid scaleHost{nullptr};
    if (hover == AnimatedIconHover::Scale) {
        // AnimatedIcon reserves RenderTransform for mirroring. Scale its
        // artwork-only host without mixing XAML and Composition transforms.
        scaleHost = Grid{};
        scaleHost.Width(icon.Width());
        scaleHost.Height(icon.Height());
        scaleHost.IsHitTestVisible(false);
        button.Content(scaleHost);
        scaleHost.Children().Append(icon);
    }
    BindIconInteraction(button, [weak = winrt::make_weak(icon), host = winrt::make_weak(scaleHost)](IconInteraction interaction) {
        if (const auto current = weak.get()) SetAnimatedIconInteraction(current, interaction, host.get());
    });
}

template<typename ResolveGlyph>
void BindIconMotionTo(winrt::Microsoft::UI::Xaml::Controls::Button const &button, ResolveGlyph resolveGlyph) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    const auto prepare = [resolveGlyph](Button const &current) {
        if (const auto glyph = resolveGlyph(current)) glyph.IsHitTestVisible(false);
    };
    prepare(button);
    // Some buttons change artwork as their command or theme changes.
    button.RegisterPropertyChangedCallback(ContentControl::ContentProperty(), [prepare](auto const &sender, auto const &) {
        prepare(sender.template as<Button>());
    });
    BindIconInteraction(button, [weak = winrt::make_weak(button), resolveGlyph](IconInteraction interaction) {
        if (const auto current = weak.get()) {
            if (const auto glyph = resolveGlyph(current)) SetGlyphInteraction(glyph, interaction);
        }
    });
}

inline void BindIconMotion(winrt::Microsoft::UI::Xaml::Controls::Button const &button,
                           winrt::Microsoft::UI::Xaml::Controls::IconElement const &icon = nullptr) {
    using namespace winrt::Microsoft::UI::Xaml::Controls;
    if (icon) {
        BindIconMotionTo(button, [weak = winrt::make_weak(icon)](Button const &) { return weak.get(); });
    } else {
        BindIconMotionTo(button, [](Button const &current) { return current.Content().try_as<winrt::Microsoft::UI::Xaml::FrameworkElement>(); });
    }
}
}
