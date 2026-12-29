import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import GeneralSettings from "../../../src/config/sections/GeneralSettings";
import type { SettingsBridge } from "../../../src/config/SettingsBridge";
import { DEFAULT_CONFIG } from "../../../src/config/settingsTypes";
import AppThemeProvider from "../../../src/ui/AppThemeProvider";
import { MotionTestProvider } from "../../../src/ui/motion/MotionTestProvider";

afterEach(() => {
    cleanup(); vi.unstubAllEnvs();
    vi.restoreAllMocks();
});

const bridge: SettingsBridge = {
    invoke: vi.fn(async (command: string) => {
        if (command === "get_clipboard_panel_size_state") {
            return {
                preference: null,
                recommended: "medium",
                effective: "medium",
                display: {
                    pixel_width: 1920,
                    pixel_height: 1080,
                    scale_factor: 1.25,
                    logical_width: 1536,
                    logical_height: 864,
                    work_width: 1536,
                    work_height: 824,
                },
            };
        }
        if (command === "get_update_state") {
            return {
                status: "idle",
                currentVersion: "1.6.0",
                availableVersion: null,
                downloadedBytes: 0,
                totalBytes: null,
                error: null,
                portable: false,
                feedEnabled: true,
                releaseUrl: "",
            };
        }
        return null;
    }) as SettingsBridge["invoke"],
    listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
    open: vi.fn(),
    save: vi.fn(),
    convertFileSrc: vi.fn(path => path),
    startWindowDragging: vi.fn(),
    hideWindow: vi.fn(),
};

describe("General settings accessibility", () => {
    it("keeps system OCR without model controls or requests in the Mac App Store", async () => {
        vi.stubEnv("VITE_MAC_APP_STORE", "1");
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        render(<AppThemeProvider><MotionTestProvider><GeneralSettings bridge={bridge} config={DEFAULT_CONFIG} languages={[]} t={key => key} onSave={vi.fn()} /></MotionTestProvider></AppThemeProvider>);
        expect(screen.getByRole("checkbox", { name: "settings.imageOcr" })).toBeChecked();
        expect(screen.queryByRole("combobox", { name: "ocr.engine" })).toBeNull();
    });

    it("renders one labeled OCR switch without explanatory text and saves its value", async () => {
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider><MotionTestProvider><GeneralSettings bridge={bridge} config={DEFAULT_CONFIG} languages={[]} t={key => key} onSave={onSave} /></MotionTestProvider></AppThemeProvider>);
        const control = screen.getByRole("checkbox", { name: "settings.imageOcr" });
        expect(control).toBeChecked();
        expect(control).not.toHaveAttribute("aria-describedby");
        await userEvent.click(control);
        expect(onSave).toHaveBeenCalledWith({ ...DEFAULT_CONFIG, image_ocr_enabled: false });
    });
    it.each(["Win32", "MacIntel"])("renders a single OCR engine row on %s, prompts to download when missing, auto-enables after download, and omits disk/delete UI", async platform => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const mac = platform === "MacIntel";
        const systemOptionName = mac
            ? "ocr.engineMac ocr.engineMacDesc"
            : "ocr.engineWindows ocr.engineWindowsDesc";
        const localOptionName = mac
            ? "ocr.enginePpocr ocr.enginePpocrMacDesc"
            : "ocr.enginePpocr ocr.enginePpocrWinDesc";
        let notify: (event: unknown) => void = () => undefined;
        let finishDownload!: () => void;
        let failDownload!: (reason?: unknown) => void;
        const listen = vi.fn(async (event, handler) => {
            if (event === "ocr-model-progress") notify = handler;
            return () => undefined;
        });
        const invoke = vi.fn(async (command: string) => {
            if (command === "ocr_model_status") return { stage: "missing", downloadedBytes: 0, totalBytes: 0, diskBytes: 0 };
            if (command === "download_ocr_model") {
                return new Promise<void>((resolve, reject) => {
                    finishDownload = resolve;
                    failDownload = reject;
                });
            }
            return bridge.invoke(command);
        });
        const onSave = vi.fn(async () => null);
        const api = { ...bridge, listen, invoke } as SettingsBridge;
        const user = userEvent.setup();
        render(
            <AppThemeProvider>
                <MotionTestProvider>
                    <GeneralSettings
                        bridge={api}
                        config={DEFAULT_CONFIG}
                        languages={[]}
                        t={(key, params) => params?.percent !== undefined ? `${key}:${params.percent}` : key}
                        onSave={onSave}
                    />
                </MotionTestProvider>
            </AppThemeProvider>,
        );

        // 仅展示单行识别引擎设置，不渲染删除按钮与空间占用信息；选中态只显示主名不显示副标。
        const select = await screen.findByRole("combobox", { name: "ocr.engine" });
        expect(select).toHaveTextContent(mac ? "ocr.engineMac" : "ocr.engineWindows");
        expect(select).not.toHaveTextContent(mac ? "ocr.engineMacDesc" : "ocr.engineWindowsDesc");
        expect(screen.queryByRole("button", { name: "ocr.remove" })).not.toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "ocr.download" })).not.toBeInTheDocument();
        expect(screen.queryByText(/MB/)).not.toBeInTheDocument();

        // 两个选项展开态包含主名+能力副标；未就绪时选择高精度模型弹出确认框，点取消保持系统默认。
        await user.click(select);
        expect(screen.getByRole("option", { name: systemOptionName })).toBeVisible();
        const localOption = screen.getByRole("option", { name: localOptionName });
        expect(localOption).not.toHaveAttribute("aria-disabled", "true");
        await user.click(localOption);
        expect(await screen.findByText("ocr.downloadConfirmTitle")).toBeVisible();
        expect(screen.getByText(mac ? "ocr.macDownloadConfirmDesc" : "ocr.downloadConfirmDesc")).toBeVisible();
        await user.click(screen.getByRole("button", { name: "common.cancel" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
        expect(invoke).not.toHaveBeenCalledWith("download_ocr_model");
        expect(onSave).not.toHaveBeenCalled();

        // 再次选择并确认「下载并启用」，展示简洁进度条且不含镜像名/文件计数/磁盘占用；取消后回退原引擎。
        await user.click(select);
        await user.click(screen.getByRole("option", { name: localOptionName }));
        await user.click(await screen.findByRole("button", { name: "ocr.download" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
        expect(invoke).toHaveBeenCalledWith("download_ocr_model");
        act(() => notify({
            payload: {
                stage: "downloading",
                activeSource: "ModelScope",
                fileIndex: 1,
                fileCount: 3,
                downloadedBytes: 5,
                totalBytes: 10,
                speedBytesPerSec: 1_000_000,
                diskBytes: 12_345_678,
            },
        }));
        expect(await screen.findByRole("progressbar")).toHaveAttribute("aria-valuenow", "50");
        expect(screen.getByRole("status", { name: "ocr.download" })).toHaveTextContent("ocr.downloading:50");
        expect(screen.queryByText(/ModelScope/)).not.toBeInTheDocument();
        expect(screen.queryByText(/1\/3/)).not.toBeInTheDocument();
        expect(screen.queryByText(/MB/)).not.toBeInTheDocument();

        await user.click(screen.getByRole("button", { name: "common.cancel" }));
        expect(invoke).toHaveBeenCalledWith("cancel_ocr_model");
        await act(async () => {
            notify({ payload: { stage: "cancelled", downloadedBytes: 5, totalBytes: 10 } });
            failDownload("cancelled");
        });
        expect(onSave).not.toHaveBeenCalled();
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();

        // 下载失败时显示简洁错误提示与重试按钮；重试成功后由后端原子持久化并广播，不再触发冗余二次 onSave。
        await user.click(select);
        await user.click(screen.getByRole("option", { name: localOptionName }));
        await user.click(await screen.findByRole("button", { name: "ocr.download" }));
        await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
        await act(async () => {
            notify({ payload: { stage: "error", downloadedBytes: 0, totalBytes: 10, error: "network failed" } });
            failDownload("network failed");
        });
        expect(await screen.findByRole("alert")).toHaveTextContent("network failed");
        await user.click(screen.getByRole("button", { name: "common.retry" }));
        act(() => notify({ payload: { stage: "extracting", downloadedBytes: 10, totalBytes: 10 } }));
        expect(screen.getByRole("status", { name: "ocr.download" })).toHaveTextContent("ocr.extracting");
        await act(async () => {
            notify({ payload: { stage: "ready", downloadedBytes: 10, totalBytes: 10, diskBytes: 33_866_974 } });
            finishDownload();
        });
        await waitFor(() => expect(screen.queryByRole("progressbar")).not.toBeInTheDocument());
        expect(onSave).not.toHaveBeenCalled();
        expect(screen.queryByRole("button", { name: "ocr.remove" })).not.toBeInTheDocument();
        expect(screen.queryByText(/MB/)).not.toBeInTheDocument();
    });

    it("does not restore a stale OCR setting when a download finishes after OCR is disabled", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        let finish!: () => void;
        const invoke = vi.fn(async (command: string) => {
            if (command === "ocr_model_status") return { stage: "missing" };
            if (command === "download_ocr_model") return new Promise<void>(resolve => { finish = resolve; });
            return bridge.invoke(command);
        });
        const onSave = vi.fn(async () => null);
        const api = { ...bridge, invoke } as SettingsBridge;
        const view = (enabled: boolean) => <AppThemeProvider><MotionTestProvider><GeneralSettings
            bridge={api} config={{ ...DEFAULT_CONFIG, image_ocr_enabled: enabled }}
            languages={[]} t={key => key} onSave={onSave}
        /></MotionTestProvider></AppThemeProvider>;
        const { rerender } = render(view(true));
        await userEvent.click(await screen.findByRole("combobox", { name: "ocr.engine" }));
        await userEvent.click(screen.getByRole("option", { name: "ocr.enginePpocr ocr.enginePpocrMacDesc" }));
        await userEvent.click(await screen.findByRole("button", { name: "ocr.download" }));
        rerender(view(false));
        await act(async () => finish());
        expect(onSave).not.toHaveBeenCalled();
    });

    it("keeps macOS built-in engine on unsupported macOS versions even with a saved local preference", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const invoke = vi.fn(async (command: string) => command === "ocr_model_status"
            ? { stage: "unsupported" } : bridge.invoke(command));
        render(<AppThemeProvider><MotionTestProvider><GeneralSettings
            bridge={{ ...bridge, invoke } as SettingsBridge}
            config={{ ...DEFAULT_CONFIG, image_ocr_engine: "local_ppocr_v5" }}
            languages={[]} t={key => key} onSave={vi.fn()}
        /></MotionTestProvider></AppThemeProvider>);
        const select = await screen.findByRole("combobox", { name: "ocr.engine" });
        await waitFor(() => expect(select).toHaveTextContent("ocr.engineMac"));
        await userEvent.click(select);
        expect(screen.getByRole("option", { name: "ocr.enginePpocr ocr.macUnavailableDesc" })).toHaveAttribute("aria-disabled", "true");
        expect(invoke).not.toHaveBeenCalledWith("download_ocr_model");
    });

    it("loads the native automatic panel size without entering an error state", async () => {
        render(<AppThemeProvider><MotionTestProvider><GeneralSettings bridge={bridge} config={DEFAULT_CONFIG} languages={[]} onSave={vi.fn(async () => null)} t={key => key} /></MotionTestProvider></AppThemeProvider>);

        const slider = await screen.findByRole("slider", { name: "settings.panelSize" });
        await waitFor(() => expect(slider).toBeEnabled());
        expect(slider).toHaveAttribute("aria-valuenow", "1");
        expect(slider).toHaveAttribute("aria-valuetext", "settings.panelSize.medium · 90%");
        expect(screen.getByText("settings.panelSize.default")).toBeVisible();
        expect(screen.queryByText("settings.panelSize.recommendation")).not.toBeInTheDocument();
        expect(screen.queryByText("settings.panelSize.automatic")).not.toBeInTheDocument();
        expect(screen.queryByText("settings.panelSize.hint")).not.toBeInTheDocument();
        expect(screen.queryByRole("button", { name: "settings.panelSize.restoreAuto" })).not.toBeInTheDocument();
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });

    it.each([false, true])("preserves keyboard height preview and release/escape handling (cancel=%s)", async cancel => {
        const onSaved = vi.fn();
        const invoke = vi.fn(async (command: string, args?: unknown) => {
            if (command === "begin_clipboard_size_preview") return 7;
            if (command === "update_clipboard_size_preview") return undefined;
            if (command === "finish_clipboard_size_preview") {
                const size = (args as { size: "large" | null }).size;
                return { preference: size, effective: size ?? "medium", recommended: "medium", display: null };
            }
            return bridge.invoke(command);
        }) as SettingsBridge["invoke"];
        render(<AppThemeProvider><MotionTestProvider><GeneralSettings bridge={{ ...bridge, invoke }} config={DEFAULT_CONFIG} languages={[]} onSave={vi.fn(async () => null)} onPanelSizeSaved={onSaved} t={key => key} /></MotionTestProvider></AppThemeProvider>);
        const slider = await screen.findByRole("slider", { name: "settings.panelSize" });
        await waitFor(() => expect(slider).toBeEnabled());
        fireEvent.keyDown(slider, { key: "End" });
        fireEvent.change(slider, { target: { value: "2" } });
        if (cancel) fireEvent.keyDown(slider, { key: "Escape" });
        fireEvent.keyUp(slider, { key: "End" });

        await waitFor(() => expect(invoke).toHaveBeenCalledWith("finish_clipboard_size_preview", { sessionId: 7, size: cancel ? null : "large" }));
        expect(invoke).toHaveBeenCalledWith("begin_clipboard_size_preview", { size: "medium" });
        await waitFor(() => expect(onSaved).toHaveBeenLastCalledWith(cancel ? null : "large"));
        expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "finish_clipboard_size_preview")).toHaveLength(1);
    });

    it("offers immediate single-click paste by default, double-click paste, and opt-in hover preview", async () => {
        const onSave = vi.fn(async () => null);
        render(<AppThemeProvider><MotionTestProvider><GeneralSettings bridge={bridge} config={DEFAULT_CONFIG} languages={[]} onSave={onSave} t={key => key} /></MotionTestProvider></AppThemeProvider>);
        const user = userEvent.setup();
        await user.click(screen.getByRole("combobox", { name: "settings.mousePaste" }));
        await user.click(screen.getByRole("option", { name: "settings.mousePaste.double" }));
        expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ mouse_paste_mode: "double" }));
        const hover = screen.getByRole("checkbox", { name: "settings.hoverPreview" });
        expect(hover).not.toBeChecked();
        await user.click(hover);
        expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ hover_preview_enabled: true }));
    });

    it("lets a portable user opt in to launch at startup", async () => {
        vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
        const portableBridge = {
            ...bridge,
            invoke: vi.fn(async (command: string) => {
                if (command === "get_update_state") {
                    return {
                        status: "idle",
                        currentVersion: "1.6.0",
                        availableVersion: null,
                        downloadedBytes: 0,
                        totalBytes: null,
                        error: null,
                        portable: true,
                        feedEnabled: true,
                        releaseUrl: "",
                    };
                }
                return bridge.invoke(command);
            }) as SettingsBridge["invoke"],
        };
        const onSave = vi.fn(async () => null);
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <GeneralSettings
                        bridge={portableBridge}
                        config={{ ...DEFAULT_CONFIG, startup: false }}
                        languages={[]}
                        onSave={onSave}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );

        const startup = await screen.findByRole("checkbox", { name: "settings.startup" });
        expect(startup).toBeEnabled();
        await userEvent.click(startup);
        expect(onSave).toHaveBeenCalledWith(expect.objectContaining({ startup: true }));
    });

    it("keeps portable startup unavailable outside Windows", async () => {
        vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux x86_64");
        vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (X11; Linux x86_64)");
        const portableBridge = {
            ...bridge,
            invoke: vi.fn(async (command: string) => command === "get_update_state"
                ? { portable: true, status: "idle", currentVersion: "1.6.0", availableVersion: null, downloadedBytes: 0, totalBytes: null, error: null, feedEnabled: true, releaseUrl: "" }
                : bridge.invoke(command)) as SettingsBridge["invoke"],
        };
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <GeneralSettings
                        bridge={portableBridge}
                        config={{ ...DEFAULT_CONFIG, startup: false }}
                        languages={[]}
                        onSave={vi.fn(async () => null)}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );

        await waitFor(() => expect(screen.getByRole("checkbox", { name: "settings.startup" })).toBeDisabled());
    });

    it("associates standard switches and selects with their visible setting labels", async () => {
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <GeneralSettings
                        bridge={bridge}
                        config={DEFAULT_CONFIG}
                        languages={[
                            { value: "zh-CN", label: "简体中文" },
                            { value: "en-US", label: "English" },
                        ]}
                        onSave={vi.fn(async () => null)}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );

        expect(await screen.findByRole("checkbox", { name: "settings.startup" })).toBeInTheDocument();
        expect(screen.getByRole("checkbox", { name: "settings.trayIcon" })).toBeInTheDocument();
        expect(screen.getByRole("checkbox", { name: "settings.linkAutoPreview" })).toHaveAccessibleDescription("settings.linkAutoPreview.desc");
        expect(screen.getByRole("combobox", { name: "settings.language" })).toBeVisible();
        expect(screen.getByRole("combobox", { name: "settings.themeMode" })).toBeVisible();
    });

    it("uses a status badge for completed macOS permissions and a MUI action for missing permission", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const macBridge = {
            ...bridge,
            invoke: vi.fn(async (command: string) => {
                if (command === "get_update_state") {
                    return {
                        status: "idle",
                        currentVersion: "1.6.0",
                        availableVersion: null,
                        downloadedBytes: 0,
                        totalBytes: null,
                        error: null,
                        portable: false,
                        feedEnabled: true,
                        releaseUrl: "",
                    };
                }
                if (command === "get_onboarding_permission_status") {
                    return {
                        background: { done: true },
                        paste: { done: false },
                    };
                }
                return bridge.invoke(command);
            }) as SettingsBridge["invoke"],
        };

        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <GeneralSettings
                        bridge={macBridge}
                        config={DEFAULT_CONFIG}
                        languages={[]}
                        onSave={vi.fn(async () => null)}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );

        const enabled = await screen.findByRole("status");
        expect(enabled).toHaveTextContent("settings.permissions.enabled");
        expect(enabled.closest("[data-motion-state='permission-granted']")).toHaveAttribute(
            "data-motion-preset",
            "stateIndicator",
        );
        expect(screen.getByRole("button", { name: "settings.permissions.required" })).toHaveClass("MuiButton-outlinedWarning");
    });

    it("hides panel transparency outside Windows or when WinUI 3 main panel is unavailable", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)");
        const macInvoke = vi.fn(async (command: string, args?: unknown) => bridge.invoke(command, args)) as SettingsBridge["invoke"];
        render(
            <AppThemeProvider>
                <MotionTestProvider>
                    <GeneralSettings
                        bridge={{ ...bridge, invoke: macInvoke }}
                        config={DEFAULT_CONFIG}
                        languages={[]}
                        onSave={vi.fn(async () => null)}
                        t={key => key}
                    />
                </MotionTestProvider>
            </AppThemeProvider>,
        );
        await screen.findByRole("slider", { name: "settings.panelSize" });
        expect(macInvoke).not.toHaveBeenCalledWith("get_winui_panel_transparency_state");
        expect(screen.queryByRole("slider", { name: "settings.panelTransparency" })).not.toBeInTheDocument();

        cleanup();
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
        const webviewFallbackBridge: SettingsBridge = {
            ...bridge,
            invoke: vi.fn(async (command: string) => {
                if (command === "get_winui_panel_transparency_state") {
                    return { value: 50, supported: false, enabled: false, disabledReason: "unsupported" };
                }
                return bridge.invoke(command);
            }) as SettingsBridge["invoke"],
        };
        render(
            <AppThemeProvider>
                <MotionTestProvider>
                    <GeneralSettings
                        bridge={webviewFallbackBridge}
                        config={DEFAULT_CONFIG}
                        languages={[]}
                        onSave={vi.fn(async () => null)}
                        t={key => key}
                    />
                </MotionTestProvider>
            </AppThemeProvider>,
        );
        await waitFor(() => expect(webviewFallbackBridge.invoke).toHaveBeenCalledWith("get_winui_panel_transparency_state"));
        expect(screen.queryByRole("slider", { name: "settings.panelTransparency" })).not.toBeInTheDocument();
    });

    it.each([false, true])("renders WinUI transparency slider below height and supports live preview commit/escape (cancel=%s)", async cancel => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
        const onSaved = vi.fn();
        let savedValue = 50;
        const invoke = vi.fn(async (command: string, args?: unknown) => {
            if (command === "get_winui_panel_transparency_state") {
                return { value: savedValue, supported: true, enabled: true, disabledReason: null };
            }
            if (command === "begin_winui_panel_transparency_preview") return 17;
            if (command === "update_winui_panel_transparency_preview") return undefined;
            if (command === "finish_winui_panel_transparency_preview") {
                const transparency = (args as { transparency: number | null }).transparency;
                if (typeof transparency === "number") savedValue = transparency;
                return { value: savedValue, supported: true, enabled: true, disabledReason: null };
            }
            return bridge.invoke(command);
        }) as SettingsBridge["invoke"];

        render(
            <AppThemeProvider>
                <MotionTestProvider>
                    <GeneralSettings
                        bridge={{ ...bridge, invoke }}
                        config={DEFAULT_CONFIG}
                        languages={[]}
                        onSave={vi.fn(async () => null)}
                        onPanelTransparencySaved={onSaved}
                        t={key => key}
                    />
                </MotionTestProvider>
            </AppThemeProvider>,
        );

        const transparencySlider = await screen.findByRole("slider", { name: "settings.panelTransparency" });
        const sizeSlider = screen.getByRole("slider", { name: "settings.panelSize" });
        expect(
            Boolean(sizeSlider.compareDocumentPosition(transparencySlider) & Node.DOCUMENT_POSITION_FOLLOWING),
        ).toBe(true);

        await waitFor(() => expect(transparencySlider).toBeEnabled());
        expect(transparencySlider).toHaveAttribute("min", "0");
        expect(transparencySlider).toHaveAttribute("max", "100");
        expect(transparencySlider).toHaveAttribute("step", "5");
        expect(transparencySlider).toHaveAttribute("aria-valuenow", "50");
        expect(transparencySlider).toHaveAttribute("aria-valuetext", "50% · settings.panelTransparency.default");
        expect(screen.queryByText("50%")).not.toBeInTheDocument();
        expect(screen.getByText("settings.panelTransparency.default")).toBeVisible();

        fireEvent.keyDown(transparencySlider, { key: "ArrowRight" });
        fireEvent.change(transparencySlider, { target: { value: "75" } });
        expect(transparencySlider).toHaveAttribute("aria-valuenow", "75");
        expect(transparencySlider).toHaveAttribute("aria-valuetext", "75%");
        expect(screen.queryByText("75%")).not.toBeInTheDocument();
        if (cancel) fireEvent.keyDown(transparencySlider, { key: "Escape" });
        fireEvent.keyUp(transparencySlider, { key: "ArrowRight" });

        await waitFor(() => expect(invoke).toHaveBeenCalledWith(
            "finish_winui_panel_transparency_preview",
            { sessionId: 17, transparency: cancel ? null : 75 },
        ));
        expect(invoke).toHaveBeenCalledWith("begin_winui_panel_transparency_preview", { transparency: 50 });
        await waitFor(() => expect(onSaved).toHaveBeenLastCalledWith(cancel ? 50 : 75));
        expect(transparencySlider).toHaveAttribute("aria-valuenow", cancel ? "50" : "75");
        expect(transparencySlider).toHaveAttribute(
            "aria-valuetext",
            cancel ? "50% · settings.panelTransparency.default" : "75%",
        );
        expect(screen.queryByText(cancel ? "50%" : "75%")).not.toBeInTheDocument();
    });

    it.each([
        ["high_contrast", "settings.panelTransparency.disabledHighContrast"],
        ["transparency_off", "settings.panelTransparency.disabledTransparencyOff"],
    ] as const)("disables panel transparency with accessible reason for %s", async (disabledReason, expectedKey) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
        let capabilityHandler: ((event: { payload: unknown }) => void) | undefined;
        const capabilityBridge: SettingsBridge = {
            ...bridge,
            listen: vi.fn(async (eventName: string, handler: (event: { payload: unknown }) => void) => {
                if (eventName === "winui-panel-transparency-capabilities-changed") {
                    capabilityHandler = handler;
                }
                return () => undefined;
            }) as unknown as SettingsBridge["listen"],
            invoke: vi.fn(async (command: string) => {
                if (command === "get_winui_panel_transparency_state") {
                    return { value: 50, supported: true, enabled: false, disabledReason };
                }
                return bridge.invoke(command);
            }) as SettingsBridge["invoke"],
        };

        render(
            <AppThemeProvider>
                <MotionTestProvider>
                    <GeneralSettings
                        bridge={capabilityBridge}
                        config={DEFAULT_CONFIG}
                        languages={[]}
                        onSave={vi.fn(async () => null)}
                        t={key => key}
                    />
                </MotionTestProvider>
            </AppThemeProvider>,
        );

        const slider = await screen.findByRole("slider", { name: "settings.panelTransparency" });
        expect(slider).toBeDisabled();
        expect(slider).toHaveAccessibleDescription(expectedKey);
        expect(screen.getByText(expectedKey)).toBeVisible();

        capabilityHandler?.({
            payload: { value: 65, supported: true, enabled: true, disabledReason: null },
        });
        await waitFor(() => expect(slider).toBeEnabled());
        expect(screen.queryByText(expectedKey)).not.toBeInTheDocument();
    });

    it("surfaces a clear error alert when panel transparency preview fails", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)");
        const failingBridge: SettingsBridge = {
            ...bridge,
            invoke: vi.fn(async (command: string) => {
                if (command === "get_winui_panel_transparency_state") {
                    return { value: 50, supported: true, enabled: true, disabledReason: null };
                }
                if (command === "begin_winui_panel_transparency_preview") {
                    throw new Error("preview failed");
                }
                return bridge.invoke(command);
            }) as SettingsBridge["invoke"],
        };

        render(
            <AppThemeProvider>
                <MotionTestProvider>
                    <GeneralSettings
                        bridge={failingBridge}
                        config={DEFAULT_CONFIG}
                        languages={[]}
                        onSave={vi.fn(async () => null)}
                        t={key => key}
                    />
                </MotionTestProvider>
            </AppThemeProvider>,
        );

        const slider = await screen.findByRole("slider", { name: "settings.panelTransparency" });
        fireEvent.keyDown(slider, { key: "ArrowRight" });
        fireEvent.change(slider, { target: { value: "55" } });

        const alert = await screen.findByRole("alert");
        expect(alert).toHaveTextContent("settings.panelTransparency.error");
        expect(slider).toHaveAccessibleDescription("settings.panelTransparency.error");
    });

    it("shows follow system with the resolved system language above a divider and orders languages with English first", async () => {
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <GeneralSettings
                        bridge={bridge}
                        config={{ ...DEFAULT_CONFIG, multilingual: "system", system_language: "Chinese" }}
                        languages={[
                            { value: "English", label: "English" },
                            { value: "Chinese", label: "简体中文" },
                            { value: "zh-Hant", label: "繁體中文" },
                            { value: "ja", label: "日本語" },
                            { value: "ko", label: "한국어" },
                            { value: "fr", label: "Français" },
                            { value: "de", label: "Deutsch" },
                            { value: "es", label: "Español" },
                            { value: "pt", label: "Português" },
                        ]}
                        onSave={vi.fn(async () => null)}
                        t={(key, params) => key === "settings.language.systemWithCurrent"
                            ? `跟随系统（${params?.language}）`
                            : key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );

        const select = await screen.findByRole("combobox", { name: "settings.language" });
        expect(select).toHaveTextContent("跟随系统（简体中文）");
        fireEvent.mouseDown(select);

        const options = await screen.findAllByRole("option");
        expect(options.map(option => option.textContent)).toEqual([
            "跟随系统（简体中文）",
            "English",
            "简体中文",
            "繁體中文",
            "日本語",
            "한국어",
            "Français",
            "Deutsch",
            "Español",
            "Português",
        ]);
        expect(options[0]).toHaveClass("MuiMenuItem-divider");
    });
});
