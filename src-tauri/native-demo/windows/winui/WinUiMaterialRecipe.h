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
    int headerTopOpacityPct = 0;     // 0 ~ 70
    int headerBottomOpacityPct = 0;  // 0 ~ 60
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
