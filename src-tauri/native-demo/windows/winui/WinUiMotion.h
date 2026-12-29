#pragma once
#include <windows.h>
#undef GetCurrentTime
#include <chrono>
#include <algorithm>
#include <array>
#include <cmath>
#include <string_view>
#include <winrt/Microsoft.UI.Composition.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Windows.Data.Json.h>
#include <winrt/Windows.UI.ViewManagement.h>

namespace vpaste::winui {
inline double BezierProgress(double progress, std::array<double, 4> const &curve) {
    if (progress <= 0 || progress >= 1) return std::clamp(progress, 0.0, 1.0);
    const auto coordinate = [](double t, double a, double b) {
        return 3 * (1 - t) * (1 - t) * t * a + 3 * (1 - t) * t * t * b + t * t * t;
    };
    double low = 0, high = 1;
    for (int step = 0; step < 16; ++step) {
        const auto t = (low + high) / 2;
        if (coordinate(t, curve[0], curve[2]) < progress) low = t; else high = t;
    }
    return coordinate((low + high) / 2, curve[1], curve[3]);
}

// The DLL embeds the same source consumed by React and the Rust reader.
inline winrt::Windows::Data::Json::JsonObject MotionTokens() {
    // Only resource bytes may outlive the UI STA. A static JsonObject would be
    // released during DLL teardown, after COM and its implementation unload.
    static const auto json = [] {
        const auto module = GetModuleHandleW(L"VPasteWinUiPanel.dll");
        const auto resource = FindResourceW(module, L"VPASTE_MOTION_TOKENS", RT_RCDATA);
        winrt::check_bool(resource != nullptr);
        const auto loaded = LoadResource(module, resource);
        winrt::check_bool(loaded != nullptr);
        const auto bytes = static_cast<const char *>(LockResource(loaded));
        winrt::check_bool(bytes != nullptr);
        return std::string_view{bytes, SizeofResource(module, resource)};
    }();
    return winrt::Windows::Data::Json::JsonObject::Parse(winrt::to_hstring(json));
}

// 纯 C++ POD 数值缓存：仅在首次访问时解析嵌入的 tokens.json，绝不持有任何静态 WinRT 对象，
// 避免 DLL 卸载晚于 COM/Windows App Runtime 析构时发生进程退出崩溃。
struct MotionTiming {
    double durationQuick = 0.12;
    double durationFast = 0.18;
    double durationStandard = 0.24;
    double durationSlow = 0.32;
    float distanceSubtle = 6.0f;
    float distanceStandard = 10.0f;
    float distanceEmphasis = 16.0f;
    double staggerTight = 0.018;
    double continuousMarquee = 8.0;
    double cardPreviewDelay = 0.32;
    double cardPreviewMinDuration = 1.5;
    double cardPreviewMaxDuration = 8.5;
    double cardPreviewSecondsPerDip = 0.012;
    double cardPreviewBottomPause = 0.9;
    double cardPreviewRestartPause = 1.1;
    double cardPreviewOverflowThreshold = 8.0;
    std::array<float, 4> easingEnter{0.22f, 1.0f, 0.36f, 1.0f};
    std::array<float, 4> easingExit{0.4f, 0.0f, 1.0f, 1.0f};
    std::array<float, 4> easingStandard{0.4f, 0.0f, 0.2f, 1.0f};

    double DurationByName(std::wstring_view name) const noexcept {
        if (name == L"quick") return durationQuick;
        if (name == L"fast") return durationFast;
        if (name == L"standard") return durationStandard;
        if (name == L"slow") return durationSlow;
        return durationStandard;
    }

    float DistanceByName(std::wstring_view name) const noexcept {
        if (name == L"subtle") return distanceSubtle;
        if (name == L"standard") return distanceStandard;
        if (name == L"emphasis") return distanceEmphasis;
        return distanceStandard;
    }
};

inline MotionTiming const &CachedMotionTiming() {
    static const MotionTiming cached = [] {
        const auto tokens = MotionTokens();
        const auto duration = tokens.GetNamedObject(L"duration");
        const auto distance = tokens.GetNamedObject(L"distance");
        const auto stagger = tokens.GetNamedObject(L"stagger");
        const auto continuous = tokens.GetNamedObject(L"continuous");
        const auto cardPreview = tokens.GetNamedObject(L"cardPreview");
        const auto easing = tokens.GetNamedObject(L"easing");
        const auto readCurve = [&](wchar_t const *name) {
            const auto curve = easing.GetNamedArray(name);
            return std::array<float, 4>{
                static_cast<float>(curve.GetNumberAt(0)),
                static_cast<float>(curve.GetNumberAt(1)),
                static_cast<float>(curve.GetNumberAt(2)),
                static_cast<float>(curve.GetNumberAt(3)),
            };
        };
        MotionTiming timing{};
        timing.durationQuick = duration.GetNamedNumber(L"quick");
        timing.durationFast = duration.GetNamedNumber(L"fast");
        timing.durationStandard = duration.GetNamedNumber(L"standard");
        timing.durationSlow = duration.GetNamedNumber(L"slow");
        timing.distanceSubtle = static_cast<float>(distance.GetNamedNumber(L"subtle"));
        timing.distanceStandard = static_cast<float>(distance.GetNamedNumber(L"standard"));
        timing.distanceEmphasis = static_cast<float>(distance.GetNamedNumber(L"emphasis"));
        timing.staggerTight = stagger.GetNamedNumber(L"tight");
        timing.continuousMarquee = continuous.GetNamedNumber(L"marquee");
        timing.cardPreviewDelay = cardPreview.GetNamedNumber(L"delay");
        timing.cardPreviewMinDuration = cardPreview.GetNamedNumber(L"minDuration");
        timing.cardPreviewMaxDuration = cardPreview.GetNamedNumber(L"maxDuration");
        timing.cardPreviewSecondsPerDip = cardPreview.GetNamedNumber(L"secondsPerDip");
        timing.cardPreviewBottomPause = cardPreview.GetNamedNumber(L"bottomPause");
        timing.cardPreviewRestartPause = cardPreview.GetNamedNumber(L"restartPause");
        timing.cardPreviewOverflowThreshold = cardPreview.GetNamedNumber(L"overflowThreshold");
        timing.easingEnter = readCurve(L"enter");
        timing.easingExit = readCurve(L"exit");
        timing.easingStandard = readCurve(L"standard");
        return timing;
    }();
    return cached;
}

inline bool NativeAnimationsEnabled() {
    return winrt::Windows::UI::ViewManagement::UISettings().AnimationsEnabled();
}

inline constexpr wchar_t FeedbackAnimationResource[] = L"VPaste.FeedbackAnimation";
inline constexpr wchar_t FeedbackSlideAnimationResource[] = L"VPaste.FeedbackSlideAnimation";
inline constexpr wchar_t SearchMotionScaleResource[] = L"VPaste.SearchMotionScale";
inline constexpr wchar_t SearchMotionSlideResource[] = L"VPaste.SearchMotionSlide";
inline constexpr wchar_t FavoriteBounceResource[] = L"VPaste.FavoriteBounce";
inline constexpr wchar_t PinBounceResource[] = L"VPaste.PinBounce";
inline constexpr wchar_t HoverBorderOpacityResource[] = L"VPaste.HoverBorderOpacity";
inline constexpr wchar_t TraySwitchSlideResource[] = L"VPaste.TraySwitchSlide";

// 停止并移除挂在元素 Resources() 上的指定 Composition Facade 动画。
inline void StopResourceAnimation(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                                  wchar_t const *resourceKey) {
    if (!element) return;
    const auto key = winrt::box_value(resourceKey);
    const auto resources = element.Resources();
    if (!resources.HasKey(key)) return;
    if (const auto active = resources.TryLookup(key)) {
        element.StopAnimation(active.as<winrt::Microsoft::UI::Composition::ICompositionAnimationBase>());
        resources.Remove(key);
    }
}

// The outer frame owns list motion. Inner cards retain elevation and drag transforms.
inline bool AnimateHistoryTranslation(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                                      float offset, double duration, double delay, bool enabled) {
    const auto key = winrt::box_value(L"VPaste.ResultAnimation");
    const auto resources = element.Resources();
    if (resources.HasKey(key)) {
        if (const auto previous = resources.TryLookup(key)) {
            element.StopAnimation(previous.as<winrt::Microsoft::UI::Composition::ICompositionAnimationBase>());
        }
        resources.Remove(key);
    }
    element.Translation({0, 0, 0});
    if (!enabled || !element.IsLoaded()) return false;
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &curve = CachedMotionTiming().easingEnter;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto animation = compositor.CreateVector3KeyFrameAnimation();
    animation.Target(L"Translation");
    animation.InsertKeyFrame(0, {offset, 0, 0});
    animation.InsertKeyFrame(1, {0, 0, 0}, easing);
    animation.Duration(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{duration}));
    animation.DelayTime(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{delay}));
    animation.DelayBehavior(winrt::Microsoft::UI::Composition::AnimationDelayBehavior::SetInitialValueBeforeDelay);
    element.StartAnimation(animation);
    element.Resources().Insert(key, animation);
    return true;
}

inline bool AnimateResultItem(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                              std::size_t index, bool enabled = NativeAnimationsEnabled()) {
    const auto &timing = CachedMotionTiming();
    return AnimateHistoryTranslation(element, timing.distanceEmphasis, timing.durationSlow,
        (index % 12) * timing.staggerTight, enabled);
}

inline void ResetFeedbackOpacity(winrt::Microsoft::UI::Xaml::FrameworkElement const &element) {
    if (!element || !element.IsLoaded()) return;
    StopResourceAnimation(element, FeedbackAnimationResource);
    StopResourceAnimation(element, FeedbackSlideAnimationResource);
    const auto current = element.Translation();
    // 保留 ThemeShadow 所依赖的 Z 轴抬升高度，仅复位平面位移与不透明度。
    if (current.x != 0.0f || current.y != 0.0f) element.Translation({0.0f, 0.0f, current.z});
    element.Opacity(1);
}

// Only status/selection surfaces use this. Card drag and window geometry retain
// their existing owners; WinUI keeps its built-in control/menu transitions.
inline bool FadeFeedback(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                         bool enabled = NativeAnimationsEnabled()) {
    if (!element || !element.IsLoaded()) return false;
    ResetFeedbackOpacity(element);
    if (!enabled) return false;
    // Keep opacity and ThemeShadow's Translation on the XAML animation facade.
    // Mixing it with GetElementVisual breaks hit testing on elevated surfaces.
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &timing = CachedMotionTiming();
    const auto &curve = timing.easingEnter;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto animation = compositor.CreateScalarKeyFrameAnimation();
    animation.Target(L"Opacity");
    animation.InsertKeyFrame(0, 0);
    animation.InsertKeyFrame(1, 1, easing);
    animation.Duration(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{timing.durationFast}));
    element.StartAnimation(animation);
    element.Resources().Insert(winrt::box_value(FeedbackAnimationResource), animation);
    return true;
}

// 上浮渐入微动效（TranslationY -> 0 + Opacity 0 -> 1）：全程走 XAML Facade StartAnimation，
// 绝不调用 GetElementVisual，并完整保留宿主现有的 Translation.z 阴影高度。
inline bool SlideUpFadeFeedback(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                                float distanceY = 10.0f,
                                bool enabled = NativeAnimationsEnabled(),
                                double durationOverride = 0.0) {
    if (!element || !element.IsLoaded()) return false;
    ResetFeedbackOpacity(element);
    if (!enabled) return false;
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &timing = CachedMotionTiming();
    const auto &curve = timing.easingEnter;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto duration = std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{durationOverride > 0.0 ? durationOverride : timing.durationFast});
    const float currentZ = element.Translation().z;

    const auto opacityAnim = compositor.CreateScalarKeyFrameAnimation();
    opacityAnim.Target(L"Opacity");
    opacityAnim.InsertKeyFrame(0.0f, 0.0f);
    opacityAnim.InsertKeyFrame(1.0f, 1.0f, easing);
    opacityAnim.Duration(duration);
    element.StartAnimation(opacityAnim);
    element.Resources().Insert(winrt::box_value(FeedbackAnimationResource), opacityAnim);

    const auto slideAnim = compositor.CreateVector3KeyFrameAnimation();
    slideAnim.Target(L"Translation");
    slideAnim.InsertKeyFrame(0.0f, {0.0f, distanceY, currentZ});
    slideAnim.InsertKeyFrame(1.0f, {0.0f, 0.0f, currentZ}, easing);
    slideAnim.Duration(duration);
    element.StartAnimation(slideAnim);
    element.Resources().Insert(winrt::box_value(FeedbackSlideAnimationResource), slideAnim);
    return true;
}

// 复位搜索框或触发按钮的横向展开/收起 Facade 动画，防止中断后残留缩放或位移。
inline void ResetSearchMotion(winrt::Microsoft::UI::Xaml::FrameworkElement const &element) {
    if (!element) return;
    StopResourceAnimation(element, FeedbackAnimationResource);
    StopResourceAnimation(element, SearchMotionScaleResource);
    StopResourceAnimation(element, SearchMotionSlideResource);
    element.Scale({1.0f, 1.0f, 1.0f});
    const auto current = element.Translation();
    if (current.x != 0.0f || current.y != 0.0f) element.Translation({0.0f, 0.0f, current.z});
    element.Opacity(1.0);
}

// 搜索栏展开平滑过渡：从左锚点横向展开 + 淡入，不触发布局重排且保持 TextBox/IME 焦点稳定。
inline bool AnimateSearchExpand(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                                bool enabled = NativeAnimationsEnabled()) {
    if (!element || !element.IsLoaded()) return false;
    ResetSearchMotion(element);
    if (!enabled) return false;
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &timing = CachedMotionTiming();
    const auto &curve = timing.easingEnter;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto duration = std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{timing.durationFast});
    const float centerY = static_cast<float>((element.ActualHeight() > 0 ? element.ActualHeight() : 32.0) / 2.0);
    element.CenterPoint({0.0f, centerY, 0.0f});
    const float currentZ = element.Translation().z;

    const auto scaleAnim = compositor.CreateVector3KeyFrameAnimation();
    scaleAnim.Target(L"Scale");
    scaleAnim.InsertKeyFrame(0.0f, {0.42f, 1.0f, 1.0f});
    scaleAnim.InsertKeyFrame(1.0f, {1.0f, 1.0f, 1.0f}, easing);
    scaleAnim.Duration(duration);
    element.StartAnimation(scaleAnim);
    element.Resources().Insert(winrt::box_value(SearchMotionScaleResource), scaleAnim);

    const auto slideAnim = compositor.CreateVector3KeyFrameAnimation();
    slideAnim.Target(L"Translation");
    slideAnim.InsertKeyFrame(0.0f, {-6.0f, 0.0f, currentZ});
    slideAnim.InsertKeyFrame(1.0f, {0.0f, 0.0f, currentZ}, easing);
    slideAnim.Duration(duration);
    element.StartAnimation(slideAnim);
    element.Resources().Insert(winrt::box_value(SearchMotionSlideResource), slideAnim);

    const auto opacityAnim = compositor.CreateScalarKeyFrameAnimation();
    opacityAnim.Target(L"Opacity");
    opacityAnim.InsertKeyFrame(0.0f, 0.0f);
    opacityAnim.InsertKeyFrame(1.0f, 1.0f, easing);
    opacityAnim.Duration(duration);
    element.StartAnimation(opacityAnim);
    element.Resources().Insert(winrt::box_value(FeedbackAnimationResource), opacityAnim);
    return true;
}

// 搜索栏收起时放大镜触发按钮接棒平滑收拢回弹过渡，不延后隐藏输入框。
inline bool AnimateSearchCollapseTrigger(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                                         bool enabled = NativeAnimationsEnabled()) {
    if (!element || !element.IsLoaded()) return false;
    ResetSearchMotion(element);
    if (!enabled) return false;
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &timing = CachedMotionTiming();
    const auto &curve = timing.easingEnter;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto duration = std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{timing.durationQuick});
    const float centerY = static_cast<float>((element.ActualHeight() > 0 ? element.ActualHeight() : 32.0) / 2.0);
    element.CenterPoint({0.0f, centerY, 0.0f});
    const float currentZ = element.Translation().z;

    const auto scaleAnim = compositor.CreateVector3KeyFrameAnimation();
    scaleAnim.Target(L"Scale");
    scaleAnim.InsertKeyFrame(0.0f, {1.18f, 1.0f, 1.0f});
    scaleAnim.InsertKeyFrame(1.0f, {1.0f, 1.0f, 1.0f}, easing);
    scaleAnim.Duration(duration);
    element.StartAnimation(scaleAnim);
    element.Resources().Insert(winrt::box_value(SearchMotionScaleResource), scaleAnim);

    const auto slideAnim = compositor.CreateVector3KeyFrameAnimation();
    slideAnim.Target(L"Translation");
    slideAnim.InsertKeyFrame(0.0f, {8.0f, 0.0f, currentZ});
    slideAnim.InsertKeyFrame(1.0f, {0.0f, 0.0f, currentZ}, easing);
    slideAnim.Duration(duration);
    element.StartAnimation(slideAnim);
    element.Resources().Insert(winrt::box_value(SearchMotionSlideResource), slideAnim);

    const auto opacityAnim = compositor.CreateScalarKeyFrameAnimation();
    opacityAnim.Target(L"Opacity");
    opacityAnim.InsertKeyFrame(0.0f, 0.0f);
    opacityAnim.InsertKeyFrame(1.0f, 1.0f, easing);
    opacityAnim.Duration(duration);
    element.StartAnimation(opacityAnim);
    element.Resources().Insert(winrt::box_value(FeedbackAnimationResource), opacityAnim);
    return true;
}

// 弹性微弹缩放（1.0 -> peakScale -> 1.0），用于收藏星标点亮（1.22x / 180ms）与托盘状态切换微弹。
inline bool AnimatePulseScale(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                              float peakScale = 1.22f,
                              double durationSeconds = 0.18,
                              wchar_t const *resourceKey = FavoriteBounceResource,
                              bool enabled = NativeAnimationsEnabled()) {
    if (!element) return false;
    StopResourceAnimation(element, resourceKey);
    element.Scale({1.0f, 1.0f, 1.0f});
    if (!enabled || !element.IsLoaded()) return false;
    const float cx = static_cast<float>((element.ActualWidth() > 0 ? element.ActualWidth() : element.Width()) / 2.0);
    const float cy = static_cast<float>((element.ActualHeight() > 0 ? element.ActualHeight() : element.Height()) / 2.0);
    if (std::isfinite(cx) && std::isfinite(cy) && cx > 0.0f && cy > 0.0f) {
        element.CenterPoint({cx, cy, 0.0f});
    }
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &curve = CachedMotionTiming().easingEnter;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto animation = compositor.CreateVector3KeyFrameAnimation();
    animation.Target(L"Scale");
    animation.InsertKeyFrame(0.0f, {1.0f, 1.0f, 1.0f});
    animation.InsertKeyFrame(0.45f, {peakScale, peakScale, 1.0f}, easing);
    animation.InsertKeyFrame(1.0f, {1.0f, 1.0f, 1.0f}, easing);
    animation.Duration(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{durationSeconds}));
    element.StartAnimation(animation);
    element.Resources().Insert(winrt::box_value(resourceKey), animation);
    return true;
}

// 平滑不透明度过渡（用于卡片 1px 悬停高亮框，仅作用于不挂 ThemeShadow 的覆盖边框）。
inline void AnimateOpacityTo(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                             float targetOpacity,
                             double durationSeconds = 0.14,
                             wchar_t const *resourceKey = HoverBorderOpacityResource,
                             bool enabled = NativeAnimationsEnabled()) {
    if (!element) return;
    StopResourceAnimation(element, resourceKey);
    if (!enabled || !element.IsLoaded()) {
        element.Opacity(targetOpacity);
        return;
    }
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &curve = CachedMotionTiming().easingStandard;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto animation = compositor.CreateScalarKeyFrameAnimation();
    animation.Target(L"Opacity");
    animation.InsertExpressionKeyFrame(0.0f, L"this.StartingValue");
    animation.InsertKeyFrame(1.0f, targetOpacity, easing);
    animation.Duration(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{durationSeconds}));
    element.StartAnimation(animation);
    element.Resources().Insert(winrt::box_value(resourceKey), animation);
}

// 水平位移过渡（仅通过 XAML Facade Translation 驱动，零 GetElementVisual 调用），用于托盘状态开关圆球左右平滑滑动。
inline bool AnimateTranslationX(winrt::Microsoft::UI::Xaml::FrameworkElement const &element,
                                float fromX,
                                float toX,
                                double durationSeconds = 0.16,
                                wchar_t const *resourceKey = TraySwitchSlideResource,
                                bool enabled = NativeAnimationsEnabled()) {
    if (!element) return false;
    StopResourceAnimation(element, resourceKey);
    const auto current = element.Translation();
    element.Translation({toX, current.y, current.z});
    if (!enabled || !element.IsLoaded() || std::abs(fromX - toX) < 0.01f) return false;
    const auto compositor = winrt::Microsoft::UI::Xaml::Media::CompositionTarget::GetCompositorForCurrentThread();
    const auto &curve = CachedMotionTiming().easingStandard;
    const auto easing = compositor.CreateCubicBezierEasingFunction({curve[0], curve[1]}, {curve[2], curve[3]});
    const auto animation = compositor.CreateVector3KeyFrameAnimation();
    animation.Target(L"Translation");
    animation.InsertKeyFrame(0.0f, {fromX, current.y, current.z});
    animation.InsertKeyFrame(1.0f, {toX, current.y, current.z}, easing);
    animation.Duration(std::chrono::duration_cast<winrt::Windows::Foundation::TimeSpan>(
        std::chrono::duration<double>{durationSeconds}));
    element.StartAnimation(animation);
    element.Resources().Insert(winrt::box_value(resourceKey), animation);
    return true;
}
}
