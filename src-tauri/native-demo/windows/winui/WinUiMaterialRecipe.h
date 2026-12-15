#pragma once

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <winrt/Windows.UI.h>

namespace vpaste::winui {

// WinUI 3 主面板底层亚克力材质模式（Release 与 Debug 共用）。
enum class AcrylicMaterialMode : int {
    Default = 0, // DesktopAcrylicKind::Default (Base)
    Thin = 1,    // DesktopAcrylicKind::Thin
    Custom = 2,  // 自定义 LuminosityOpacity / TintOpacity / TintColor
};

// 卡片本体描边风格（Release 与 Debug 共用）。
enum class CardBorderStyle : int {
    SystemDefault = 0,
    SoftGlass = 1,
};

// 传递给 ActiveAcrylicBackdrop / DesktopAcrylicController 的底层配方。
struct AcrylicRecipe {
    AcrylicMaterialMode mode = AcrylicMaterialMode::Default;
    float luminosityOpacity = 0.85f;
    float tintOpacity = 0.0f;
    winrt::Windows::UI::Color tintColor{255, 255, 255, 255};
    winrt::Windows::UI::Color fallbackColor{255, 246, 247, 249};
    bool dark = false;
};

// WinUI 3 主面板四层视觉材质参数（底层亚克力、顶栏渐变与发丝边、主画布叠层、卡片本体）。
struct PanelMaterialProfile {
    // 1. 底层亚克力
    AcrylicMaterialMode mode = AcrylicMaterialMode::Default;
    double luminosityOpacity = 0.85; // 0.00 ~ 1.00
    double tintOpacity = 0.00;       // 0.00 ~ 1.00
    std::uint8_t tintR = 255;
    std::uint8_t tintG = 255;
    std::uint8_t tintB = 255;

    // 2. 标题栏 / 顶栏 (g_panel.header)
    bool headerGradientEnabled = false;
    int headerTopOpacityPct = 0;     // 0 ~ 100
    int headerBottomOpacityPct = 0;  // 0 ~ 100
    bool headerBottomDivider = false;
    bool headerTopHighlight = false;

    // 3. 卡片背面区域（主画布叠层）
    bool canvasOverlayEnabled = false;
    int canvasTopOpacityPct = 0;     // 0 ~ 45
    int canvasBottomOpacityPct = 0;  // 0 ~ 45

    // 4. 卡片本体 (row.surface)
    int cardOpacityPct = 100;        // 55 ~ 100
    CardBorderStyle cardBorderStyle = CardBorderStyle::SystemDefault;
};

// 将 0~100 百分比精确整数四舍五入映射为 0~255 Alpha 字节，避免 2.55 浮点表示误差（90% -> 230，70% -> 179，20% -> 51）。
inline std::uint8_t MaterialPercentToAlpha(int pct) noexcept {
    const int clamped = std::clamp(pct, 0, 100);
    return static_cast<std::uint8_t>((clamped * 255 + 50) / 100);
}

// WinUI 3 主面板正式默认外观（Release 与 Debug 均生效）：
// - 浅色模式：定制轻雾亚克力 (Lum=0.58, Tint=0.14, #F4F6F4) + 顶栏 70%->20% 竖向玻璃渐变与 1 DIP 底线/顶高光 + 90% 透明卡片与系统原生极淡灰边 (SystemDefault，与 macOS 统一)。
// - 深色模式：纯系统原生 Default 亚克力 + 全透明顶栏 + 100% 系统原生实心卡片与默认描边。
inline PanelMaterialProfile DefaultPanelMaterialProfile(bool dark) noexcept {
    PanelMaterialProfile p;
    if (!dark) {
        p.mode = AcrylicMaterialMode::Custom;
        p.luminosityOpacity = 0.58;
        p.tintOpacity = 0.14;
        p.tintR = 0xF4;
        p.tintG = 0xF6;
        p.tintB = 0xF4;
        p.headerGradientEnabled = true;
        p.headerTopOpacityPct = 70;
        p.headerBottomOpacityPct = 20;
        p.headerBottomDivider = true;
        p.headerTopHighlight = true;
        p.canvasOverlayEnabled = false;
        p.canvasTopOpacityPct = 0;
        p.canvasBottomOpacityPct = 0;
        p.cardOpacityPct = 90;
        p.cardBorderStyle = CardBorderStyle::SystemDefault;
    } else {
        p.mode = AcrylicMaterialMode::Default;
        p.luminosityOpacity = 0.96;
        p.tintOpacity = 0.15;
        p.tintR = 0x20;
        p.tintG = 0x20;
        p.tintB = 0x20;
        p.headerGradientEnabled = false;
        p.headerTopOpacityPct = 0;
        p.headerBottomOpacityPct = 0;
        p.headerBottomDivider = false;
        p.headerTopHighlight = false;
        p.canvasOverlayEnabled = false;
        p.canvasTopOpacityPct = 0;
        p.canvasBottomOpacityPct = 0;
        p.cardOpacityPct = 100;
        p.cardBorderStyle = CardBorderStyle::SystemDefault;
    }
    return p;
}

namespace detail {

inline double LerpDouble(double a, double b, double u) noexcept {
    return a + (b - a) * u;
}

inline int LerpRoundedInt(int a, int b, double u) noexcept {
    return static_cast<int>(std::lround(LerpDouble(static_cast<double>(a), static_cast<double>(b), u)));
}

inline std::uint8_t LerpChannel(std::uint8_t a, std::uint8_t b, double u) noexcept {
    return static_cast<std::uint8_t>(std::clamp(LerpRoundedInt(static_cast<int>(a), static_cast<int>(b), u), 0, 255));
}

} // namespace detail

// 根据设置页「面板通透度」滑块 (0..=100) 生成浅/深色安全材质配方。
// 不变量：MaterialProfileForTransparency(50, dark) 与 DefaultPanelMaterialProfile(dark) 所有字段逐项完全一致。
inline PanelMaterialProfile MaterialProfileForTransparency(int transparencyPct, bool dark) noexcept {
    const int t = std::clamp(transparencyPct, 0, 100);
    if (t == 50) {
        return DefaultPanelMaterialProfile(dark);
    }

    PanelMaterialProfile p;
    p.mode = AcrylicMaterialMode::Custom;
    p.canvasOverlayEnabled = false;
    p.canvasTopOpacityPct = 0;
    p.canvasBottomOpacityPct = 0;
    p.cardBorderStyle = CardBorderStyle::SystemDefault;

    if (!dark) {
        p.tintR = 0xF4;
        p.tintG = 0xF6;
        p.tintB = 0xF4;
        if (t == 0) {
            p.luminosityOpacity = 1.00;
            p.tintOpacity = 1.00;
            p.headerGradientEnabled = false;
            p.headerTopOpacityPct = 0;
            p.headerBottomOpacityPct = 0;
            p.headerBottomDivider = false;
            p.headerTopHighlight = false;
            p.cardOpacityPct = 100;
        } else if (t < 25) {
            const double u = static_cast<double>(t) / 25.0;
            p.luminosityOpacity = detail::LerpDouble(1.00, 0.82, u);
            p.tintOpacity = detail::LerpDouble(1.00, 0.35, u);
            p.headerGradientEnabled = true;
            p.headerTopOpacityPct = detail::LerpRoundedInt(100, 85, u);
            p.headerBottomOpacityPct = detail::LerpRoundedInt(100, 45, u);
            p.headerBottomDivider = true;
            p.headerTopHighlight = true;
            p.cardOpacityPct = detail::LerpRoundedInt(100, 96, u);
        } else if (t < 50) {
            const double u = static_cast<double>(t - 25) / 25.0;
            p.luminosityOpacity = detail::LerpDouble(0.82, 0.58, u);
            p.tintOpacity = detail::LerpDouble(0.35, 0.14, u);
            p.headerGradientEnabled = true;
            p.headerTopOpacityPct = detail::LerpRoundedInt(85, 70, u);
            p.headerBottomOpacityPct = detail::LerpRoundedInt(45, 20, u);
            p.headerBottomDivider = true;
            p.headerTopHighlight = true;
            p.cardOpacityPct = detail::LerpRoundedInt(96, 90, u);
        } else {
            const double u = static_cast<double>(t - 50) / 50.0;
            p.luminosityOpacity = detail::LerpDouble(0.58, 0.36, u);
            p.tintOpacity = detail::LerpDouble(0.14, 0.06, u);
            p.headerGradientEnabled = true;
            p.headerTopOpacityPct = detail::LerpRoundedInt(70, 55, u);
            p.headerBottomOpacityPct = detail::LerpRoundedInt(20, 12, u);
            p.headerBottomDivider = true;
            p.headerTopHighlight = true;
            p.cardOpacityPct = detail::LerpRoundedInt(90, 82, u);
        }
        return p;
    }

    p.headerGradientEnabled = false;
    p.headerTopOpacityPct = 0;
    p.headerBottomOpacityPct = 0;
    p.headerBottomDivider = false;
    p.headerTopHighlight = false;

    if (t == 0) {
        p.luminosityOpacity = 1.00;
        p.tintOpacity = 1.00;
        p.tintR = 0x1C;
        p.tintG = 0x20;
        p.tintB = 0x26;
        p.cardOpacityPct = 100;
    } else if (t < 50) {
        const double u = static_cast<double>(t) / 50.0;
        p.luminosityOpacity = detail::LerpDouble(1.00, 0.96, u);
        p.tintOpacity = detail::LerpDouble(1.00, 0.15, u);
        p.tintR = detail::LerpChannel(0x1C, 0x20, u);
        p.tintG = detail::LerpChannel(0x20, 0x20, u);
        p.tintB = detail::LerpChannel(0x26, 0x20, u);
        p.cardOpacityPct = 100;
    } else {
        const double u = static_cast<double>(t - 50) / 50.0;
        p.luminosityOpacity = detail::LerpDouble(0.96, 0.64, u);
        p.tintOpacity = detail::LerpDouble(0.15, 0.22, u);
        p.tintR = detail::LerpChannel(0x20, 0x12, u);
        p.tintG = detail::LerpChannel(0x20, 0x16, u);
        p.tintB = detail::LerpChannel(0x20, 0x1D, u);
        p.cardOpacityPct = detail::LerpRoundedInt(100, 90, u);
    }
    return p;
}

// 将材质配置转换为 DesktopAcrylicController 底层配方。
inline AcrylicRecipe ToAcrylicRecipe(PanelMaterialProfile const &profile, bool dark) noexcept {
    AcrylicRecipe recipe;
    recipe.mode = profile.mode;
    recipe.luminosityOpacity = static_cast<float>(std::clamp(profile.luminosityOpacity, 0.0, 1.0));
    recipe.tintOpacity = static_cast<float>(std::clamp(profile.tintOpacity, 0.0, 1.0));
    recipe.tintColor = winrt::Windows::UI::Color{255, profile.tintR, profile.tintG, profile.tintB};
    // 浅色自定义模式使用与 TintColor 协调的微暖白 #F4F6F4 作为非激活态回退底色，避免失焦瞬间突兀跳色。
    recipe.fallbackColor = dark
        ? winrt::Windows::UI::Color{255, 23, 27, 34}
        : (profile.mode == AcrylicMaterialMode::Custom
            ? winrt::Windows::UI::Color{255, profile.tintR, profile.tintG, profile.tintB}
            : winrt::Windows::UI::Color{255, 246, 247, 249});
    recipe.dark = dark;
    return recipe;
}

} // namespace vpaste::winui
