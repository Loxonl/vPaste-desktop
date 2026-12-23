#pragma once
#include "WinUiMotion.h"
#include <winrt/Windows.Foundation.Numerics.h>

namespace vpaste::winui {
// One composition-owned line crosses both SelectorBars. Native items still own
// keyboard selection, focus, hover and press; no history/card transform is used.
class TabIndicator {
public:
    explicit TabIndicator(winrt::Microsoft::UI::Xaml::FrameworkElement const &element) : host(element) {}
    ~TabIndicator() {
        try {
            if (host && host.IsLoaded()) {
                winrt::Microsoft::UI::Xaml::Hosting::ElementCompositionPreview::SetElementChildVisual(host, nullptr);
            }
        } catch (...) {}
    }
    void Move(winrt::Windows::Foundation::Rect const &bounds, winrt::Windows::UI::Color color,
              bool selectionChanged, bool enabled = NativeAnimationsEnabled(), float scroll = 0) {
        using namespace winrt::Microsoft::UI::Xaml::Hosting;
        if (!host.IsLoaded() || bounds.Width <= 0) { Hide(); return; }
        if (!visual) {
            const auto compositor = ElementCompositionPreview::GetElementVisual(host).Compositor();
            visual = compositor.CreateShapeVisual(); visual.RelativeSizeAdjustment({1, 1});
            line = compositor.CreateRoundedRectangleGeometry(); line.CornerRadius({1.5f, 1.5f});
            const auto shape = compositor.CreateSpriteShape(line);
            brush = compositor.CreateColorBrush(color); shape.FillBrush(brush);
            visual.Shapes().Append(shape);
            ElementCompositionPreview::SetElementChildVisual(host, visual);
        }
        brush.Color(color); visual.Opacity(1);
        const auto top = bounds.Y + bounds.Height - 3;
        const auto oldEdges = Edges(target, targetScroll);
        const auto nextEdges = Edges(bounds, scroll);
        // 跨固定区与滚动区切换时参考滚动基数不同，需将起点统一换算到目标 scroll 坐标系避免视口跳变。
        const bool scrollDomainChanged = positioned && selectionChanged && std::abs(scroll - targetScroll) > 0.25f;
        const auto visualFrom = scrollDomainChanged ? Edges(target, scroll) : oldEdges;
        // Coordinates in the scroll content stay stable when the viewport pans.
        const bool moved = scrollDomainChanged || std::abs(nextEdges.x - oldEdges.x) > 0.25f || bounds.Width != target.Width;
        if (positioned && selectionChanged && enabled && moved) {
            if (scrollDomainChanged) StopTracking();
            Animate(visualFrom, nextEdges, scroll, top);
        } else if (!positioned || moved || (!enabled && track) || (!track && target != bounds)) {
            StopTracking();
            line.Offset({bounds.X + 10, top});
            line.Size({Width(bounds), 3});
        } else if (track) {
            if (scroll != targetScroll) track.InsertScalar(L"Scroll", scroll);
            if (top != target.Y + target.Height - 3) track.InsertScalar(L"Top", top);
        }
        target = bounds; targetScroll = scroll; positioned = true;
    }
    void Hide() {
        if (visual) visual.Opacity(0);
        StopTracking();
        positioned = false;
    }
    winrt::Windows::Foundation::Rect Target() const { return target; }
#ifdef _DEBUG
    auto TestGeometry() const { return line; }
    auto TestTrack() const { return track; }
#endif
private:
    using Edges2 = winrt::Windows::Foundation::Numerics::float2;

    static float Width(winrt::Windows::Foundation::Rect const &bounds) {
        return std::max(4.0f, bounds.Width - 20);
    }

    static Edges2 Edges(winrt::Windows::Foundation::Rect const &bounds, float scroll) {
        const auto left = bounds.X + scroll + 10;
        return {left, left + Width(bounds)};
    }

    void Animate(Edges2 const &from, Edges2 const &to, float scroll, float top) {
        const auto compositor = visual.Compositor();
        if (!track) {
            track = compositor.CreatePropertySet();
            track.InsertVector2(L"Edges", from);
            track.InsertScalar(L"Scroll", scroll);
            track.InsertScalar(L"Top", top);
            const auto offset = compositor.CreateExpressionAnimation(L"Vector2(track.Edges.X - track.Scroll, track.Top)");
            const auto size = compositor.CreateExpressionAnimation(L"Vector2(track.Edges.Y - track.Edges.X, 3)");
            offset.SetReferenceParameter(L"track", track);
            size.SetReferenceParameter(L"track", track);
            line.StartAnimation(L"Offset", offset);
            line.StartAnimation(L"Size", size);
        } else {
            track.InsertScalar(L"Scroll", scroll);
            track.InsertScalar(L"Top", top);
        }

        const auto animation = compositor.CreateVector2KeyFrameAnimation();
        animation.Duration(std::chrono::milliseconds(450));
        animation.SetVector2Parameter(L"destination", to);
        // Limit the extra width by the resting tabs so repeated retargets cannot grow it.
        animation.SetScalarParameter(L"widthLimit", std::max(from.y - from.x, to.y - to.x) + 56);
        const auto stretch = compositor.CreateCubicBezierEasingFunction({0.35f, 0.0f}, {0.25f, 1.0f});
        const auto contract = compositor.CreateCubicBezierEasingFunction({0.1f, 0.9f}, {0.2f, 1.0f});
        // One starting value carries both presented edges through interruptions.
        // The leading edge lands at one third of the timeline and stays there.
        animation.InsertExpressionKeyFrame(0, L"this.StartingValue");
        animation.InsertExpressionKeyFrame(0.333f,
            L"destination.X + destination.Y >= this.StartingValue.X + this.StartingValue.Y ? "
            L"Vector2(Max(0.86 * this.StartingValue.X + 0.14 * destination.X, destination.Y - widthLimit), destination.Y) : "
            L"Vector2(destination.X, Min(0.86 * this.StartingValue.Y + 0.14 * destination.Y, destination.X + widthLimit))",
            stretch);
        animation.InsertKeyFrame(1, to, contract);
        track.StartAnimation(L"Edges", animation);
    }

    void StopTracking() {
        if (!track) return;
        line.StopAnimation(L"Offset");
        line.StopAnimation(L"Size");
        track.StopAnimation(L"Edges");
        track = nullptr;
    }

    winrt::Microsoft::UI::Xaml::FrameworkElement host{nullptr};
    winrt::Microsoft::UI::Composition::ShapeVisual visual{nullptr};
    winrt::Microsoft::UI::Composition::CompositionRoundedRectangleGeometry line{nullptr};
    winrt::Microsoft::UI::Composition::CompositionColorBrush brush{nullptr};
    winrt::Microsoft::UI::Composition::CompositionPropertySet track{nullptr};
    winrt::Windows::Foundation::Rect target{};
    float targetScroll = 0;
    bool positioned = false;
};
}
