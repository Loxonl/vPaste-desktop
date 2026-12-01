#pragma once

#include <windows.h>
#undef GetCurrentTime
#include <winrt/Microsoft.UI.Composition.SystemBackdrops.h>
#include <winrt/Microsoft.UI.Xaml.Hosting.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>

namespace vpaste::winui {

// Own input activity for the Win32 HWND. The island's default configuration
// continues to supply theme and contrast policy to the stock Acrylic recipe.
struct ActiveAcrylicBackdrop : winrt::Microsoft::UI::Xaml::Media::SystemBackdropT<ActiveAcrylicBackdrop> {
    using Target = winrt::Microsoft::UI::Composition::ICompositionSupportsSystemBackdrop;
    using Root = winrt::Microsoft::UI::Xaml::XamlRoot;
    using Base = winrt::Microsoft::UI::Xaml::Media::SystemBackdropT<ActiveAcrylicBackdrop>;
    using Configuration = winrt::Microsoft::UI::Composition::SystemBackdrops::SystemBackdropConfiguration;
    using Controller = winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController;

    explicit ActiveAcrylicBackdrop(bool active) : inputActive(active) {}

    void OnTargetConnected(Target const &target, Root const &root) {
        Base::OnTargetConnected(target, root);
        configuration = Configuration{};
        ApplyTheme(target, root);
        configuration.IsInputActive(inputActive);
        Controller acrylic;
        winrt::check_hresult(acrylic.AddSystemBackdropTarget(target) ? S_OK : E_FAIL);
        acrylic.SetSystemBackdropConfiguration(configuration);
        controller = std::move(acrylic);
    }
    void OnTargetDisconnected(Target const &target) {
        if (controller) controller.Close();
        controller = nullptr;
        configuration = nullptr;
        Base::OnTargetDisconnected(target);
    }
    void OnDefaultSystemBackdropConfigurationChanged(Target const &target, Root const &root) {
        if (configuration) ApplyTheme(target, root);
    }

    void SetInputActive(bool active) noexcept {
        inputActive = active;
        try {
            if (configuration && configuration.IsInputActive() != active) configuration.IsInputActive(active);
        }
        catch (winrt::hresult_error const &error) { OutputDebugStringW(error.message().c_str()); }
    }
    void OnWindowActivation(WPARAM activation) noexcept {
        SetInputActive(LOWORD(activation) != WA_INACTIVE && !HIWORD(activation));
    }
#ifdef _DEBUG
    bool TestInputActive() const { return configuration && configuration.IsInputActive(); }
#endif

private:
    void ApplyTheme(Target const &target, Root const &root) const {
        const auto defaults = GetDefaultSystemBackdropConfiguration(target, root);
        configuration.Theme(defaults.Theme());
        configuration.IsHighContrast(defaults.IsHighContrast());
        configuration.HighContrastBackgroundColor(defaults.HighContrastBackgroundColor());
    }

    Controller controller{nullptr};
    Configuration configuration{nullptr};
    bool inputActive;
};

inline bool ConfigureIslandAcrylic(winrt::Microsoft::UI::Xaml::Hosting::DesktopWindowXamlSource const &source,
    HWND window, bool enabled, winrt::com_ptr<ActiveAcrylicBackdrop> &backdrop) {
    using winrt::Microsoft::UI::Composition::SystemBackdrops::DesktopAcrylicController;
    using winrt::Microsoft::UI::Xaml::Media::SystemBackdrop;
    if (!enabled) {
        if (backdrop) source.SystemBackdrop(nullptr);
        backdrop = nullptr;
    } else if (!backdrop && DesktopAcrylicController::IsSupported()) {
        try {
            auto material = winrt::make_self<ActiveAcrylicBackdrop>(GetForegroundWindow() == window);
            source.SystemBackdrop(material.as<SystemBackdrop>());
            backdrop = std::move(material);
        } catch (winrt::hresult_error const &error) {
            if (source.SystemBackdrop()) source.SystemBackdrop(nullptr);
            OutputDebugStringW(L"vPaste: Acrylic initialization failed; using an opaque canvas. ");
            OutputDebugStringW(error.message().c_str());
        }
    }
    return static_cast<bool>(backdrop);
}

} // namespace vpaste::winui
