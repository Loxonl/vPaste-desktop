import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import DataSettings from "../../../src/config/sections/DataSettings";
import enUS from "../../../src/lang/locales/en-US";
import zhCN from "../../../src/lang/locales/zh-CN";
import type { SettingsBridge } from "../../../src/config/SettingsBridge";
import { DEFAULT_CONFIG } from "../../../src/config/settingsTypes";
import AppThemeProvider from "../../../src/ui/AppThemeProvider";
import { MotionTestProvider } from "../../../src/ui/motion/MotionTestProvider";

vi.mock("@tauri-apps/plugin-log", () => ({ error: vi.fn(async () => undefined) }));

afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
});

function createBridge(): SettingsBridge {
    return {
        invoke: vi.fn(async (command: string) => {
            if (command === "list_recent_app_source_options") return [];
            if (command === "list_running_app_source_options") return [];
            if (command === "estimate_storage_cleanup") return { bytes: 0, items: 0 };
            return null;
        }) as SettingsBridge["invoke"],
        listen: vi.fn(async () => () => undefined) as unknown as SettingsBridge["listen"],
        open: vi.fn(async () => null),
        save: vi.fn(async () => null),
        convertFileSrc: vi.fn(path => path),
        startWindowDragging: vi.fn(async () => undefined),
        hideWindow: vi.fn(async () => undefined),
    };
}

function renderLocalizedSettings(bridge: SettingsBridge, pack = zhCN) {
    const t = (key: string, params: Record<string, string | number> = {}) => Object.entries(params).reduce(
        (text, [name, value]) => text.replaceAll(`{${name}}`, String(value)), pack.translations[key] ?? key,
    );
    render(<MotionTestProvider><AppThemeProvider><DataSettings bridge={bridge} config={DEFAULT_CONFIG}
        storagePaths={null} onSave={vi.fn(async () => null)} onBlockingOperationChange={vi.fn()} t={t} />
    </AppThemeProvider></MotionTestProvider>);
    return { user: userEvent.setup(), t };
}

describe("Data settings actions", () => {
    it("offers current history actions without requesting retired migration commands", async () => {
        const bridge = createBridge();
        render(<MotionTestProvider><AppThemeProvider>
            <DataSettings bridge={bridge} config={DEFAULT_CONFIG} storagePaths={null}
                onSave={vi.fn(async () => null)} onBlockingOperationChange={vi.fn()} t={key => key} />
        </AppThemeProvider></MotionTestProvider>);
        await waitFor(() => expect(bridge.invoke).toHaveBeenCalledWith("estimate_storage_cleanup", { days: 0 }));
        expect(bridge.invoke).not.toHaveBeenCalledWith("get_history_format_status");
        expect(bridge.listen).not.toHaveBeenCalledWith("history-format-status-changed", expect.anything());
        expect(screen.queryByRole("button", { name: "settings.legacyHistory.clear" })).not.toBeInTheDocument();
        expect(screen.getByRole("button", { name: "settings.importHistory" })).toBeEnabled();
        expect(screen.getByRole("button", { name: "settings.exportHistory" })).toBeEnabled();
    });

    it.each([{ name: "Chinese", pack: zhCN }, { name: "English", pack: enUS }])("shows cleanup scope, count, protection, and warning before deleting ($name)", async ({ pack }) => {
        const bridge = createBridge();
        const invoke = vi.mocked(bridge.invoke).getMockImplementation()!;
        vi.mocked(bridge.invoke).mockImplementation(async (command, args) => command === "estimate_storage_cleanup"
            ? { bytes: 2048, items: 12 } : invoke(command, args));
        const { user, t } = renderLocalizedSettings(bridge, pack);
        await user.click(screen.getByRole("button", { name: t("settings.cleanupSelect") }));
        await user.click(screen.getByRole("menuitem", { name: t("settings.cleanup.all"), exact: true }));
        await user.click(screen.getByRole("button", { name: new RegExp(`^${t("common.cleanup")}`) }));
        const dialog = await screen.findByRole("alertdialog", { name: t("settings.cleanup.confirmTitle") });
        expect(within(dialog).getAllByRole("listitem")).toHaveLength(3);
        expect(dialog).toHaveTextContent(t("settings.cleanup.keepProtected"));
        expect(dialog).toHaveAccessibleDescription(new RegExp(t("settings.cleanup.irreversible").replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
        expect(bridge.invoke).not.toHaveBeenCalledWith("cleanup_storage_history", expect.anything());
    });

    it("saves the macOS screen capture setting with concise subtitle and structured light info tooltip", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        const onSave = vi.fn(async () => null);
        const user = userEvent.setup();
        render(<MotionTestProvider><AppThemeProvider>
            <DataSettings bridge={createBridge()} config={DEFAULT_CONFIG} storagePaths={null} onSave={onSave}
                onBlockingOperationChange={vi.fn()} t={key => zhCN.translations[key] ?? key} />
        </AppThemeProvider></MotionTestProvider>);
        const setting = screen.getByRole("checkbox", { name: zhCN.translations["settings.hideInScreenCapture"] });
        expect(setting).not.toBeChecked();
        expect(zhCN.translations["settings.hideInScreenCapture.desc"]).not.toMatch(/[。.]$/)
        expect(setting).toHaveAccessibleDescription(zhCN.translations["settings.hideInScreenCapture.desc"]);
        expect(setting).not.toHaveAccessibleDescription(/macOS 15|Windows 10|2004|黑色区域/);

        const infoButton = screen.getByRole("button", { name: zhCN.translations["settings.hideInScreenCapture.infoAria"] });
        await user.hover(infoButton);
        const tooltip = await screen.findByRole("tooltip");
        const macLines = zhCN.translations["settings.hideInScreenCapture.infoMac"].split("\n");
        expect(macLines).toHaveLength(3);
        const tooltipItems = tooltip.querySelectorAll("[class*='setting-info-tooltip-item']");
        expect(tooltipItems).toHaveLength(3);
        expect(tooltip.querySelector("[class*='setting-info-tooltip']")).not.toBeNull();
        for (const [idx, line] of macLines.entries()) {
            expect(line).not.toMatch(/[。.]$/)
            expect(tooltipItems[idx]).toHaveTextContent(line);
        }
        await user.unhover(infoButton);

        // 键盘聚焦同样触发说明提示，且点击图标按钮绝不误触右侧开关。
        infoButton.focus();
        expect(await screen.findByRole("tooltip")).toHaveTextContent(macLines[0]);
        await user.click(infoButton);
        expect(onSave).not.toHaveBeenCalled();
        expect(setting).not.toBeChecked();

        await user.click(setting);
        expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_CONFIG, hide_in_screen_capture: true });
    });

    it.each([{ name: "Chinese", pack: zhCN }, { name: "English", pack: enUS }])("saves the Windows screen capture setting with concise subtitle and structured Windows info tooltip ($name)", async ({ pack }) => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        const onSave = vi.fn(async () => null);
        const user = userEvent.setup();
        render(<MotionTestProvider><AppThemeProvider>
            <DataSettings bridge={createBridge()} config={DEFAULT_CONFIG} storagePaths={null} onSave={onSave}
                onBlockingOperationChange={vi.fn()} t={key => pack.translations[key] ?? key} />
        </AppThemeProvider></MotionTestProvider>);
        const setting = screen.getByRole("checkbox", { name: pack.translations["settings.hideInScreenCapture"] });
        expect(setting).not.toBeChecked();
        expect(pack.translations["settings.hideInScreenCapture.desc"]).not.toMatch(/[。.]$/)
        expect(setting).toHaveAccessibleDescription(pack.translations["settings.hideInScreenCapture.desc"]);
        expect(setting).not.toHaveAccessibleDescription(/Windows 10|2004|macOS|黑色区域|black area/i);

        const infoButton = screen.getByRole("button", { name: pack.translations["settings.hideInScreenCapture.infoAria"] });
        await user.hover(infoButton);
        const tooltip = await screen.findByRole("tooltip");
        const winLines = pack.translations["settings.hideInScreenCapture.infoWin"].split("\n");
        expect(winLines).toHaveLength(3);
        const tooltipItems = tooltip.querySelectorAll("[class*='setting-info-tooltip-item']");
        expect(tooltipItems).toHaveLength(3);
        for (const [idx, line] of winLines.entries()) {
            expect(line).not.toMatch(/[。.]$/)
            expect(tooltipItems[idx]).toHaveTextContent(line);
        }
        expect(tooltip).not.toHaveTextContent(/macOS/);
        await user.click(infoButton);
        expect(onSave).not.toHaveBeenCalled();
        expect(setting).not.toBeChecked();

        await user.click(setting);
        expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_CONFIG, hide_in_screen_capture: true });
    });

    it("does not offer the screen capture setting on Linux", () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
        renderLocalizedSettings(createBridge());
        expect(screen.queryByText(zhCN.translations["settings.hideInScreenCapture"])).not.toBeInTheDocument();
    });

    it("shows only the empty-state instruction when no privacy apps are available", async () => {
        const { user, t } = renderLocalizedSettings(createBridge());
        await user.click(screen.getByRole("button", { name: t("settings.privacyApps.manage") }));
        const dialog = screen.getByRole("dialog", { name: t("settings.privacyApps.manage") });
        await waitFor(() => expect(within(dialog).getByText(t("settings.privacyApps.noOptions"))).toBeVisible());
        expect(within(dialog).queryByText(t("settings.privacyApps.help"))).not.toBeInTheDocument();
    });

    function renderPrivacyApps(ignored: string[], options: { recent?: unknown; running?: unknown; picked?: unknown }, platform = "MacIntel") {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const bridge = createBridge();
        const invoke = vi.mocked(bridge.invoke).getMockImplementation()!;
        const answers: Record<string, unknown> = {
            list_recent_app_source_options: options.recent ?? [],
            list_running_app_source_options: options.running ?? [],
            app_source_option_for_file: options.picked ?? null,
        };
        vi.mocked(bridge.invoke).mockImplementation(async (command, args) => {
            if (!(command in answers)) return invoke(command, args);
            if (answers[command] instanceof Error) throw answers[command];
            return answers[command];
        });
        const config = { ...DEFAULT_CONFIG, ignored_app_sources: ignored };
        const onSave = vi.fn(async () => null);
        render(<MotionTestProvider><AppThemeProvider>
            <DataSettings bridge={bridge} config={config} storagePaths={null} onSave={onSave}
                onBlockingOperationChange={vi.fn()} t={key => key} />
        </AppThemeProvider></MotionTestProvider>);
        return { bridge, config, onSave, user: userEvent.setup() };
    }
    const listedApps = (dialog: HTMLElement) => within(dialog).getAllByRole("checkbox").map(item => item.getAttribute("aria-label"));

    it("offers running apps before recent sources on macOS without repeating either", async () => {
        const { bridge, config, onSave, user } = renderPrivacyApps(["Vault"], {
            running: [{ source: "Mail", icon_path: "" }, { source: "Notes", icon_path: "/icons/notes.png" }],
            recent: [{ source: "Mail", icon_path: "/icons/mail.png" }, { source: "Pages", icon_path: "" }],
        });
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const dialog = screen.getByRole("dialog");
        await waitFor(() => expect(listedApps(dialog)).toEqual(["Vault", "Mail", "Notes", "Pages"]));
        expect(bridge.convertFileSrc).toHaveBeenCalledWith("/icons/mail.png");
        expect(within(dialog).getByText("settings.privacyApps.helpMac")).toBeVisible();
        await user.click(within(dialog).getByRole("checkbox", { name: "Notes" }));
        expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...config, ignored_app_sources: ["Vault", "Notes"] });
    });

    it("keeps one app list when the other cannot be loaded", async () => {
        const { user } = renderPrivacyApps([], { recent: new Error("database is busy"), running: [{ source: "Mail" }] });
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        await waitFor(() => expect(listedApps(screen.getByRole("dialog"))).toEqual(["Mail"]));
    });

    it("ignores an app chosen from disk once and explains an unrecognized one", async () => {
        const { bridge, config, onSave, user } = renderPrivacyApps(["Mail"], { picked: { source: "Vault", icon_path: "/icons/vault.png" } });
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const choose = await screen.findByRole("button", { name: "settings.privacyApps.choose" });
        await waitFor(() => expect(choose).toBeEnabled());

        await user.click(choose);
        expect(bridge.open).toHaveBeenCalledWith({ multiple: false, defaultPath: "/Applications",
            filters: [{ name: "settings.privacyApps.chooseFileType", extensions: ["app"] }] });
        expect(onSave).not.toHaveBeenCalled();

        vi.mocked(bridge.open).mockResolvedValue("/Applications/Vault.app");
        await user.click(choose);
        await waitFor(() => expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...config, ignored_app_sources: ["Mail", "Vault"] }));
        expect(bridge.invoke).toHaveBeenCalledWith("app_source_option_for_file", { path: "/Applications/Vault.app" });
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();

        vi.mocked(bridge.invoke).mockImplementation(async () => null);
        await waitFor(() => expect(choose).toBeEnabled());
        await user.click(choose);
        expect(await screen.findByRole("alert")).toHaveTextContent("settings.privacyApps.chooseFailed");
        expect(onSave).toHaveBeenCalledOnce();
    });

    it("does not add an already ignored app twice", async () => {
        const { bridge, onSave, user } = renderPrivacyApps(["Vault"], { picked: { source: "Vault", icon_path: "" } });
        vi.mocked(bridge.open).mockResolvedValue("/Applications/Vault.app");
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const choose = await screen.findByRole("button", { name: "settings.privacyApps.choose" });
        await waitFor(() => expect(choose).toBeEnabled());
        await user.click(choose);
        await waitFor(() => expect(bridge.invoke).toHaveBeenCalledWith("app_source_option_for_file", { path: "/Applications/Vault.app" }));
        expect(onSave).not.toHaveBeenCalled();
    });

    it("disables the choose-app button while file selection is pending so rapid clicks cannot open multiple pickers", async () => {
        const { bridge, user } = renderPrivacyApps([], {});
        let resolveOpen: ((value: string | null) => void) | null = null;
        vi.mocked(bridge.open).mockImplementation(() => new Promise<string | null>(resolve => {
            resolveOpen = resolve;
        }));
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const choose = await screen.findByRole("button", { name: "settings.privacyApps.choose" });
        await waitFor(() => expect(choose).toBeEnabled());

        await user.click(choose);
        expect(bridge.open).toHaveBeenCalledOnce();
        expect(choose).toBeDisabled();

        // 按钮禁用期间连续点击不会再次调用 bridge.open。
        await user.click(choose).catch(() => undefined);
        expect(bridge.open).toHaveBeenCalledOnce();

        resolveOpen?.(null);
        await waitFor(() => expect(choose).toBeEnabled());
    });

    it("shows an error alert and does not keep a chosen app checked when saving fails", async () => {
        const { bridge, onSave, user } = renderPrivacyApps(["Mail"], {
            picked: { source: "Vault", icon_path: "/icons/vault.png" },
        });
        vi.mocked(bridge.open).mockResolvedValue("/Applications/Vault.app");
        onSave.mockRejectedValueOnce(new Error("disk full"));

        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const dialog = screen.getByRole("dialog");
        const choose = await within(dialog).findByRole("button", { name: "settings.privacyApps.choose" });
        await waitFor(() => expect(choose).toBeEnabled());

        await user.click(choose);

        await waitFor(() => expect(within(dialog).getByRole("alert")).toHaveTextContent("clipboard.actionFailed"));
        expect(onSave).toHaveBeenCalledOnce();
        // The list replaces the loading indicator only after its exit animation.
        await waitFor(() => expect(listedApps(dialog)).toEqual(["Mail"]));
        expect(within(dialog).queryByRole("checkbox", { name: "Vault" })).not.toBeInTheDocument();
    });

    it("offers running apps on Windows and treats one program in two cases as one app", async () => {
        const { config, onSave, user } = renderPrivacyApps(["KeePass.exe"], {
            running: [{ source: "chrome", icon_path: "" }, { source: "KEEPASS", icon_path: "/icons/keepass.png" }],
            recent: [{ source: "Chrome", icon_path: "/icons/chrome.png" }, { source: "Zed", icon_path: "" }],
        }, "Win32");
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const dialog = screen.getByRole("dialog");
        await waitFor(() => expect(listedApps(dialog)).toEqual(["KeePass", "chrome", "Zed"]));
        expect(within(dialog).getByText("settings.privacyApps.helpWin")).toBeVisible();
        const keepass = within(dialog).getByRole("checkbox", { name: "KeePass" });
        expect(keepass).toBeChecked();
        await user.click(within(dialog).getByRole("checkbox", { name: "chrome" }));
        expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...config, ignored_app_sources: ["KeePass.exe", "chrome"] });
    });

    it("ignores an .exe chosen from disk on Windows and explains an unrecognized one", async () => {
        const { bridge, config, onSave, user } = renderPrivacyApps([], { picked: { source: "KeePass", icon_path: "" } }, "Win32");
        let resolveOpen!: (value: string | null) => void;
        vi.mocked(bridge.open).mockImplementation(() => new Promise<string | null>(resolve => { resolveOpen = resolve; }));
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const choose = await screen.findByRole("button", { name: "settings.privacyApps.choose" });
        await waitFor(() => expect(choose).toBeEnabled());

        await user.click(choose);
        expect(bridge.open).toHaveBeenCalledExactlyOnceWith({ multiple: false,
            filters: [{ name: "settings.privacyApps.chooseFileType", extensions: ["exe"] }] });
        expect(choose).toBeDisabled();
        await user.click(choose).catch(() => undefined);
        expect(bridge.open).toHaveBeenCalledOnce();

        const path = "C:\\Program Files\\KeePass\\KeePass.exe";
        resolveOpen(path);
        await waitFor(() => expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...config, ignored_app_sources: ["KeePass"] }));
        expect(bridge.invoke).toHaveBeenCalledWith("app_source_option_for_file", { path });
        await waitFor(() => expect(choose).toBeEnabled());

        vi.mocked(bridge.open).mockResolvedValue("C:\\broken.exe");
        vi.mocked(bridge.invoke).mockImplementation(async () => null);
        await user.click(choose);
        expect(await screen.findByRole("alert")).toHaveTextContent("settings.privacyApps.chooseFailed");
        expect(onSave).toHaveBeenCalledOnce();
    });

    it("reports a failed save of a chosen .exe on Windows and leaves it off", async () => {
        const { bridge, onSave, user } = renderPrivacyApps(["Mail"], { picked: { source: "KeePass", icon_path: "" } }, "Win32");
        vi.mocked(bridge.open).mockResolvedValue("C:\\KeePass.exe");
        onSave.mockRejectedValueOnce(new Error("disk full"));
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const dialog = screen.getByRole("dialog");
        const choose = await within(dialog).findByRole("button", { name: "settings.privacyApps.choose" });
        await waitFor(() => expect(choose).toBeEnabled());
        await user.click(choose);
        await waitFor(() => expect(within(dialog).getByRole("alert")).toHaveTextContent("clipboard.actionFailed"));
        await waitFor(() => expect(listedApps(dialog)).toEqual(["Mail"]));
    });

    it("keeps the Linux manager to recent sources only", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Linux x86_64");
        const bridge = createBridge();
        const { user, t } = renderLocalizedSettings(bridge);
        await user.click(screen.getByRole("button", { name: t("settings.privacyApps.manage") }));
        await waitFor(() => expect(screen.getByText(t("settings.privacyApps.noOptions"))).toBeVisible());
        expect(screen.queryByRole("button", { name: t("settings.privacyApps.choose") })).not.toBeInTheDocument();
        expect(bridge.invoke).not.toHaveBeenCalledWith("list_running_app_source_options");
    });

    it("groups sensitive content protection with the ignored apps", async () => {
        const onSave = vi.fn(async () => null);
        render(<MotionTestProvider><AppThemeProvider>
            <DataSettings bridge={createBridge()} config={DEFAULT_CONFIG} storagePaths={null} onSave={onSave}
                onBlockingOperationChange={vi.fn()} t={key => key} />
        </AppThemeProvider></MotionTestProvider>);
        const setting = screen.getByRole("checkbox", { name: "settings.sensitiveContentProtection" });
        expect(setting).toBeChecked();
        expect(setting).toHaveAccessibleDescription("settings.sensitiveContentProtection.desc");
        await userEvent.setup().click(setting);
        expect(onSave).toHaveBeenCalledExactlyOnceWith({ ...DEFAULT_CONFIG, sensitive_content_protection: false });
    });

    it.each([{ name: "Chinese", pack: zhCN }, { name: "English", pack: enUS }])("keeps all import statistics on separate lines and localizes the archive picker ($name)", async ({ pack }) => {
        const bridge = createBridge();
        vi.mocked(bridge.open).mockResolvedValue("archive.vphistory");
        const invoke = vi.mocked(bridge.invoke).getMockImplementation()!;
        vi.mocked(bridge.invoke).mockImplementation(async (command, args) => command === "import_history_archive"
            ? { merged_items: 12, skipped_items: 3, copied_files: 4 } : invoke(command, args));
        const { user, t } = renderLocalizedSettings(bridge, pack);
        await user.click(screen.getByRole("button", { name: t("settings.importHistory") }));
        const detail = await screen.findByText(t("settings.importSuccessFiles", { files: 4 }), { exact: true });
        const status = detail.closest('[role="status"]')!;
        expect(status).toHaveTextContent(t("settings.importSuccess", { merged: 12, skipped: 3 }));
        expect(bridge.open).toHaveBeenCalledWith({ multiple: false,
            filters: [{ name: t("settings.historyArchiveFileType"), extensions: ["vphistory"] }] });
    });

    it("keeps managed privacy apps, import, and export wired to their existing handlers", async () => {
        const bridge = createBridge();
        const onSave = vi.fn(async () => null);
        const config = { ...DEFAULT_CONFIG, ignored_app_sources: ["Code.exe"] };
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={bridge}
                        config={config}
                        storagePaths={null}
                        onSave={onSave}
                        onBlockingOperationChange={vi.fn()}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );
        const user = userEvent.setup();

        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        await user.click(await screen.findByRole("checkbox", { name: "Code" }));
        expect(onSave).toHaveBeenCalledWith({ ...config, ignored_app_sources: [] });

        await user.click(screen.getAllByRole("button", { name: "common.close" })[0]);
        await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

        await user.click(screen.getByRole("button", { name: /settings\.importHistory/ }));
        await user.click(screen.getByRole("button", { name: /settings\.exportHistory/ }));

        await waitFor(() => expect(bridge.open).toHaveBeenCalledOnce());
        expect(bridge.save).toHaveBeenCalledOnce();
    });

    it("restores the protected app switch when saving fails", async () => {
        const bridge = createBridge();
        const onSave = vi.fn(async () => {
            throw new Error("save failed");
        });
        const config = { ...DEFAULT_CONFIG, ignored_app_sources: ["Code.exe"] };
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={bridge}
                        config={config}
                        storagePaths={null}
                        onSave={onSave}
                        onBlockingOperationChange={vi.fn()}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );
        const user = userEvent.setup();

        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const protectedAppSwitch = await screen.findByRole("checkbox", { name: "Code" });
        expect(protectedAppSwitch).toBeChecked();

        await user.click(protectedAppSwitch);

        await waitFor(() => expect(screen.getByRole("checkbox", { name: "Code" })).toBeChecked());
        expect(onSave).toHaveBeenCalledWith({ ...config, ignored_app_sources: [] });
    });

    it("keeps real application icons square and contained", async () => {
        const bridge = createBridge();
        vi.mocked(bridge.invoke).mockImplementation(async (command: string) => {
            if (command === "list_recent_app_source_options") {
                return [{ source: "Code.exe", icon_path: "C:\\icons\\code.png" }];
            }
            if (command === "estimate_storage_cleanup") return { bytes: 0, items: 0 };
            return null;
        });
        const config = { ...DEFAULT_CONFIG, ignored_app_sources: ["Code.exe"] };
        const { container } = render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={bridge}
                        config={config}
                        storagePaths={null}
                        onSave={vi.fn(async () => null)}
                        onBlockingOperationChange={vi.fn()}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );

        await waitFor(() => expect(bridge.convertFileSrc).toHaveBeenCalledWith("C:\\icons\\code.png"));
        const appIcon = container.querySelector(".MuiAvatar-square img");
        expect(appIcon).not.toBeNull();
        expect(appIcon?.parentElement?.className).toContain("app-icon");
    });

    it("uses standard storage and transfer actions and confirms cleanup", async () => {
        const bridge = createBridge();
        vi.mocked(bridge.invoke).mockImplementation(async (command: string) => {
            if (command === "list_recent_app_source_options") return [];
            if (command === "estimate_storage_cleanup") return { bytes: 2048, items: 4 };
            if (command === "cleanup_storage_history") return { bytes: 2048, items: 4 };
            return null;
        });
        vi.mocked(bridge.open).mockResolvedValueOnce(null);

        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={bridge}
                        config={DEFAULT_CONFIG}
                        storagePaths={{
                            app_data_dir: "C:\\Users\\demo\\AppData",
                            history_storage_dir: "C:\\Users\\demo\\Documents\\vPaste",
                        }}
                        onSave={vi.fn(async () => null)}
                        onBlockingOperationChange={vi.fn()}
                        t={(key, params) => key === "settings.cleanup.confirm" ? `Range ${params?.range}`
                            : key === "settings.cleanup.confirmCount" ? `Delete ${params?.items}` : key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );
        const user = userEvent.setup();

        expect(screen.getByText("C:\\Users\\demo\\Documents\\vPaste")).toBeVisible();
        await user.click(screen.getByRole("button", { name: "settings.storageDir.change" }));
        expect(bridge.open).toHaveBeenCalledOnce();

        const importButton = screen.getByRole("button", { name: "settings.importHistory" });
        const exportButton = screen.getByRole("button", { name: "settings.exportHistory" });
        expect(importButton).toHaveClass("MuiButton-outlined");
        expect(exportButton).toHaveClass("MuiButton-outlined");

        await user.click(screen.getByRole("button", { name: "settings.cleanupSelect" }));
        await user.click(screen.getByRole("menuitem", { name: "settings.cleanup.30" }));
        const cleanupButton = screen.getByRole("button", { name: /common\.cleanup/ });
        await waitFor(() => expect(cleanupButton).toBeEnabled());

        await user.click(cleanupButton);
        const cleanupDialog = screen.getByRole("alertdialog", { name: "settings.cleanup.confirmTitle" });
        expect(within(cleanupDialog).getAllByRole("listitem")).toHaveLength(3);
        expect(cleanupDialog).toHaveTextContent("Range settings.cleanup.30");
        expect(cleanupDialog).toHaveTextContent("Delete 4");
        await user.click(screen.getByRole("button", { name: "common.cancel", exact: true }));
        expect(bridge.invoke).not.toHaveBeenCalledWith("cleanup_storage_history", expect.anything());

        await user.click(cleanupButton);
        await user.click(screen.getByRole("button", { name: "common.cleanup", exact: true }));
        await waitFor(() => expect(bridge.invoke).toHaveBeenCalledWith("cleanup_storage_history", { days: 30 }));
    });

    it("resolves Windows summary chip icons case-insensitively and strips .exe suffix with fallback", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        const bridge = createBridge();
        vi.mocked(bridge.invoke).mockImplementation(async (command: string) => {
            if (command === "list_recent_app_source_options") {
                return [{ source: "code", icon_path: "C:\\icons\\code.png" }];
            }
            if (command === "list_running_app_source_options") {
                return [{ source: "1Password", icon_path: "C:\\icons\\1password.png" }];
            }
            if (command === "estimate_storage_cleanup") return { bytes: 0, items: 0 };
            return null;
        });

        const { container } = render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={bridge}
                        config={{ ...DEFAULT_CONFIG, ignored_app_sources: ["Code.EXE", "1password", "KeePass.exe"] }}
                        storagePaths={null}
                        onSave={vi.fn(async () => null)}
                        onBlockingOperationChange={vi.fn()}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );

        await waitFor(() => {
            expect(bridge.convertFileSrc).toHaveBeenCalledWith("C:\\icons\\code.png");
            expect(bridge.convertFileSrc).toHaveBeenCalledWith("C:\\icons\\1password.png");
        });

        const codeChip = screen.getByTitle("Code.EXE");
        const onepassChip = screen.getByTitle("1password");
        const keepassChip = screen.getByTitle("KeePass.exe");
        expect(codeChip.querySelector("img")).not.toBeNull();
        expect(onepassChip.querySelector("img")).not.toBeNull();
        // 缺图应用回退首字母头像
        expect(keepassChip.querySelector("img")).toBeNull();
        expect(keepassChip.textContent).toContain("K");
        expect(container.querySelectorAll(".MuiAvatar-square img")).toHaveLength(2);
    });

    it("shows a persistent dismissible alert when saving security toggles fails and clears it on next success", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        const onSave = vi.fn()
            .mockRejectedValueOnce(new Error("disk full"))
            .mockResolvedValueOnce(null);
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={createBridge()}
                        config={DEFAULT_CONFIG}
                        storagePaths={null}
                        onSave={onSave}
                        onBlockingOperationChange={vi.fn()}
                        t={(key, params) => params?.error ? `${key}:${params.error}` : key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );
        const user = userEvent.setup();
        const captureToggle = screen.getByRole("checkbox", { name: "settings.hideInScreenCapture" });
        await user.click(captureToggle);

        const alert = await screen.findByRole("alert");
        expect(alert).toHaveTextContent("disk full");

        await user.click(captureToggle);
        await waitFor(() => expect(screen.queryByRole("alert")).not.toBeInTheDocument());
    });

    it("distinguishes app list load failure with retry and blocks closing privacy dialog while saving", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        const bridge = createBridge();
        let runningAttempts = 0;
        vi.mocked(bridge.invoke).mockImplementation(async (command: string) => {
            if (command === "list_recent_app_source_options") return [];
            if (command === "list_running_app_source_options") {
                runningAttempts += 1;
                if (runningAttempts <= 2) {
                    throw new Error("enumerate failed");
                }
                return [{ source: "Notepad", icon_path: null }];
            }
            if (command === "estimate_storage_cleanup") return { bytes: 0, items: 0 };
            return null;
        });

        let rejectSave!: (reason: Error) => void;
        const onSave = vi.fn(() => new Promise<null>((_resolve, reject) => { rejectSave = reject; }));

        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={bridge}
                        config={DEFAULT_CONFIG}
                        storagePaths={null}
                        onSave={onSave}
                        onBlockingOperationChange={vi.fn()}
                        t={(key, params) => params?.error ? `${key}:${params.error}` : key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );
        const user = userEvent.setup();

        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const dialog = await screen.findByRole("dialog", { name: "settings.privacyApps.manage" });
        expect(await within(dialog).findByRole("alert")).toHaveTextContent("enumerate failed");

        await user.click(within(dialog).getByRole("button", { name: "settings.updateRetry" }));
        const notepadToggle = await within(dialog).findByRole("checkbox", { name: "Notepad" });

        await user.click(notepadToggle);
        const closeButtons = within(dialog).getAllByRole("button", { name: "common.close" });
        for (const closeButton of closeButtons) {
            expect(closeButton).toBeDisabled();
        }

        rejectSave(new Error("save failed"));
        expect(await within(dialog).findByRole("alert")).toHaveTextContent("save failed");
        for (const closeButton of closeButtons) {
            expect(closeButton).toBeEnabled();
        }
    });

    it("shows platform-consistent empty state copy in Windows privacy app dialog", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        render(
            <MotionTestProvider>
                <AppThemeProvider>
                    <DataSettings
                        bridge={createBridge()}
                        config={DEFAULT_CONFIG}
                        storagePaths={null}
                        onSave={vi.fn(async () => null)}
                        onBlockingOperationChange={vi.fn()}
                        t={key => key}
                    />
                </AppThemeProvider>
            </MotionTestProvider>,
        );
        const user = userEvent.setup();
        await user.click(screen.getByRole("button", { name: "settings.privacyApps.manage" }));
        const dialog = await screen.findByRole("dialog", { name: "settings.privacyApps.manage" });
        expect(await within(dialog).findByText("settings.privacyApps.helpWin")).toBeInTheDocument();
        expect(within(dialog).queryByText("settings.privacyApps.noOptions")).not.toBeInTheDocument();
        expect(within(dialog).getByRole("button", { name: "settings.privacyApps.choose" })).toBeEnabled();
    });
});
