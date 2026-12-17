#pragma once

#include "WinUiMaterialRecipe.h"
#include <windows.h>
#undef GetCurrentTime
#include <algorithm>
#include <optional>
#include <winrt/Microsoft.UI.Composition.SystemBackdrops.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.UI.h>

namespace vpaste::winui {

// Own input activity for the Win32 HWND. The island's default configuration
// continues to supply theme and contrast policy to the stock Acrylic recipe,
// while ApplyRecipe supports switching cleanly between custom Light Acrylic
// and reset native Dark/HighContrast Acrylic without lingering properties.
struct ActiveAcrylicBackdrop : winrt::Microsoft::UI::Xaml::Media::SystemBackdropT<ActiveAcrylicBackdrop> {
    using Target = winrt::Microsoft::UI::Composition::ICompositionSupportsSystemBackdrop;
    using Root = winrt::Microsoft::UI::Xaml::XamlRoot;
    using Base = winrt::Microsoft::UI::Xaml::Media::SystemBackdropT<ActiveAcrylicBackdrop>;
    using Configuration = winrt::Microsoft::UI::Composition::SystemBackdrops::SystemBackdropConfiguration;
    using Controller = winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController;
    using AcrylicKind = winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicKind;
    using BackdropTheme = winrt::Microsoft::UI::Composition::SystemBackdrops::SystemBackdropTheme;

    explicit ActiveAcrylicBackdrop(bool active) : inputActive(active) {}

    void OnTargetConnected(Target const &target, Root const &root) {
        try {
            Base::OnTargetConnected(target, root);
            connectedTarget = target;
            configuration = Configuration{};
            ApplyTheme(target, root);
            configuration.IsInputActive(EffectiveInputActive());
            Controller acrylic;
            if (!acrylic.AddSystemBackdropTarget(target)) {
                OutputDebugStringW(L"vPaste: AddSystemBackdropTarget returned false; falling back to opaque canvas.\n");
                CleanupControllerState();
                return;
            }
            acrylic.SetSystemBackdropConfiguration(configuration);
            controller = std::move(acrylic);
            if (customRecipe) {
                (void)ApplyRecipe(*customRecipe);
            }
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(L"vPaste: ActiveAcrylicBackdrop::OnTargetConnected failed; falling back to opaque canvas. ");
            OutputDebugStringW(error.message().c_str());
            CleanupControllerState();
        } catch (...) {
            OutputDebugStringW(L"vPaste: ActiveAcrylicBackdrop::OnTargetConnected failed with unknown exception; falling back to opaque canvas.\n");
            CleanupControllerState();
        }
    }
    void OnTargetDisconnected(Target const &target) {
        CleanupControllerState();
        try {
            Base::OnTargetDisconnected(target);
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(error.message().c_str());
        } catch (...) {}
    }
    void OnDefaultSystemBackdropConfigurationChanged(Target const &target, Root const &root) {
        try {
            if (configuration) ApplyTheme(target, root);
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(error.message().c_str());
        } catch (...) {}
    }

    void SetInputActive(bool active) noexcept {
        inputActive = active;
        SyncInputActive();
    }
    void OnWindowActivation(WPARAM activation) noexcept {
        SetInputActive(LOWORD(activation) != WA_INACTIVE && !HIWORD(activation));
    }

    // 应用指定亚克力配方；切回 Default/Thin 时先 ResetProperties（失败则重建控制器）避免残留自定义属性。
    HRESULT ApplyRecipe(AcrylicRecipe const &recipe) noexcept {
        customRecipe = recipe;
        themeOverride = recipe.dark ? BackdropTheme::Dark : BackdropTheme::Light;
        if (!controller || !configuration) return S_OK;
        try {
            configuration.Theme(*themeOverride);
            configuration.IsInputActive(EffectiveInputActive());
            if (recipe.mode == AcrylicMaterialMode::Default || recipe.mode == AcrylicMaterialMode::Thin) {
                if (!ResetControllerProperties()) {
                    return E_FAIL;
                }
                controller.Kind(recipe.mode == AcrylicMaterialMode::Thin
                    ? AcrylicKind::Thin
                    : AcrylicKind::Default);
                controller.SetSystemBackdropConfiguration(configuration);
            } else {
                controller.Kind(AcrylicKind::Base);
                controller.TintColor(recipe.tintColor);
                controller.TintOpacity(std::clamp(recipe.tintOpacity, 0.0f, 1.0f));
                controller.LuminosityOpacity(std::clamp(recipe.luminosityOpacity, 0.0f, 1.0f));
                controller.FallbackColor(recipe.fallbackColor);
                controller.SetSystemBackdropConfiguration(configuration);
            }
            return S_OK;
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(error.message().c_str());
            return error.code();
        } catch (...) {
            return E_FAIL;
        }
    }

    // 高对比度模式下清除全部自定义亚克力属性并恢复系统原生默认策略。
    HRESULT ResetToSystemDefault() noexcept {
        customRecipe.reset();
        themeOverride.reset();
        if (!controller || !configuration) return S_OK;
        try {
            if (!ResetControllerProperties()) return E_FAIL;
            controller.Kind(AcrylicKind::Default);
            controller.SetSystemBackdropConfiguration(configuration);
            return S_OK;
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(error.message().c_str());
            return error.code();
        } catch (...) {
            return E_FAIL;
        }
    }

    void SetForceInputActive(bool forced) noexcept {
        forceInputActive = forced;
        SyncInputActive();
    }

#ifdef _DEBUG
    bool TestForceInputActive() const noexcept { return forceInputActive; }

    bool TestInputActive() const { return configuration && configuration.IsInputActive(); }

    std::optional<AcrylicRecipe> TestAppliedRecipe() const { return customRecipe; }
#endif

private:
    bool EffectiveInputActive() const noexcept {
        return forceInputActive ? true : inputActive;
    }

    void CleanupControllerState() noexcept {
        if (controller) {
            try {
                controller.Close();
            } catch (winrt::hresult_error const &error) {
                OutputDebugStringW(error.message().c_str());
            } catch (...) {}
        }
        controller = nullptr;
        configuration = nullptr;
        connectedTarget = nullptr;
    }

    void SyncInputActive() noexcept {
        const bool effective = EffectiveInputActive();
        try {
            if (configuration && configuration.IsInputActive() != effective) {
                configuration.IsInputActive(effective);
            }
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(error.message().c_str());
        } catch (...) {}
    }

    // 切回 Default/Thin 或高对比度时必须清理手动赋过的 Tint/Luminosity 属性；若 ResetProperties 失败则重建控制器。
    bool ResetControllerProperties() {
        try {
            controller.ResetProperties();
            return true;
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(L"vPaste: ResetProperties failed, rebuilding DesktopAcrylicController. ");
            OutputDebugStringW(error.message().c_str());
        } catch (...) {}
        if (!connectedTarget || !configuration) return false;
        try {
            if (controller) {
                try { controller.Close(); } catch (...) {}
            }
            controller = nullptr;
            Controller fresh;
            if (!fresh.AddSystemBackdropTarget(connectedTarget)) return false;
            fresh.SetSystemBackdropConfiguration(configuration);
            controller = std::move(fresh);
            return true;
        } catch (winrt::hresult_error const &error) {
            OutputDebugStringW(error.message().c_str());
            return false;
        } catch (...) {
            return false;
        }
    }

    void ApplyTheme(Target const &target, Root const &root) const {
        const auto defaults = GetDefaultSystemBackdropConfiguration(target, root);
        configuration.Theme(themeOverride ? *themeOverride : defaults.Theme());
        configuration.IsHighContrast(defaults.IsHighContrast());
        configuration.HighContrastBackgroundColor(defaults.HighContrastBackgroundColor());
    }

    Target connectedTarget{nullptr};
    Controller controller{nullptr};
    Configuration configuration{nullptr};
    bool inputActive;
    bool forceInputActive = false;
    std::optional<AcrylicRecipe> customRecipe;
    std::optional<BackdropTheme> themeOverride;
};

inline bool ConfigureIslandAcrylic(winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource const &source,
    HWND window, bool enabled, winrt::com_ptr<ActiveAcrylicBackdrop> &backdrop) noexcept {
    using winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController;
    using winrt::Microsoft::UI::Xaml::Media::SystemBackdrop;
    if (!source) {
        backdrop = nullptr;
        return false;
    }
    if (!enabled) {
        if (backdrop) {
            try {
                source.SystemBackdrop(nullptr);
            } catch (winrt::hresult_error const &error) {
                OutputDebugStringW(error.message().c_str());
            } catch (...) {}
        }
        backdrop = nullptr;
    } else if (!backdrop) {
        try {
            // 将 IsSupported() 纳入 try 块，防止在旧版 Win10 / RDP / 设备丢失路径抛出未捕获异常。
            if (DesktopAcrylicController::IsSupported()) {
                auto material = winrt::make_self<ActiveAcrylicBackdrop>(GetForegroundWindow() == window);
                source.SystemBackdrop(material.as<SystemBackdrop>());
                backdrop = std::move(material);
            }
        } catch (winrt::hresult_error const &error) {
            try {
                if (source.SystemBackdrop()) source.SystemBackdrop(nullptr);
            } catch (...) {}
            backdrop = nullptr;
            OutputDebugStringW(L"vPaste: Acrylic initialization failed; using an opaque canvas. ");
            OutputDebugStringW(error.message().c_str());
        } catch (...) {
            try {
                if (source.SystemBackdrop()) source.SystemBackdrop(nullptr);
            } catch (...) {}
            backdrop = nullptr;
            OutputDebugStringW(L"vPaste: Acrylic initialization failed with unknown exception; using an opaque canvas.\n");
        }
    }
    return static_cast<bool>(backdrop);
}

} // namespace vpaste::winui
