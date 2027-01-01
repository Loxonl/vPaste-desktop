import { describe, expect, it, vi } from "vitest";
import type { SettingsBridge } from "../../../src/config/SettingsBridge";
import { persistSettings } from "../../../src/config/settingsPersistence";

function createBridge(invoke: SettingsBridge["invoke"]): SettingsBridge {
    return {
        invoke,
        listen: vi.fn(),
        open: vi.fn(),
        save: vi.fn(),
        convertFileSrc: vi.fn(),
        startWindowDragging: vi.fn(),
        hideWindow: vi.fn(),
    };
}

describe("persistSettings", () => {
    it("applies the new value and refreshes storage paths after saving", async () => {
        const invoke = vi.fn()
            .mockResolvedValueOnce({ shortcut_conflict: false, message: '配置已保存' })
            .mockResolvedValueOnce({ history_storage_dir: "D:/vPaste" });
        const applyConfig = vi.fn();
        const applyStoragePaths = vi.fn();

        const result = await persistSettings({
            bridge: createBridge(invoke as SettingsBridge["invoke"]),
            previousConfig: { theme: "light" },
            nextConfig: { theme: "dark" },
            applyConfig,
            applyStoragePaths,
            serialize: JSON.stringify,
        });

        expect(result).toEqual({ shortcut_conflict: false, message: '配置已保存' });
        expect(applyConfig).toHaveBeenCalledWith({ theme: "dark" });
        expect(invoke).toHaveBeenNthCalledWith(1, "save_config", {
            config: JSON.stringify({ theme: "dark" }),
        });
        expect(applyStoragePaths).toHaveBeenCalledWith({
            history_storage_dir: "D:/vPaste",
        });
    });

    it("keeps the committed config when refreshing paths fails", async () => {
        const invoke = vi.fn().mockResolvedValueOnce("saved").mockRejectedValueOnce(new Error("paths"));
        const applyConfig = vi.fn();
        await expect(persistSettings({
            bridge: createBridge(invoke), previousConfig: 1, nextConfig: 2,
            applyConfig, applyStoragePaths: vi.fn(), serialize: JSON.stringify,
        })).resolves.toBe("saved");
        expect(applyConfig.mock.calls).toEqual([[2]]);
    });

    it("restores the previous value when persistence fails", async () => {
        const failure = new Error("save failed");
        const bridge = createBridge(vi.fn().mockRejectedValue(failure) as SettingsBridge["invoke"]);
        const applyConfig = vi.fn();

        await expect(persistSettings({
            bridge,
            previousConfig: { theme: "light" },
            nextConfig: { theme: "dark" },
            applyConfig,
            applyStoragePaths: vi.fn(),
            serialize: JSON.stringify,
        })).rejects.toBe(failure);

        expect(applyConfig).toHaveBeenNthCalledWith(1, { theme: "dark" });
        expect(applyConfig).toHaveBeenNthCalledWith(2, { theme: "light" });
    });

    it("reloads authoritative config when persistence fails", async () => {
        const failure = new Error("save failed");
        const bridge = createBridge(vi.fn().mockRejectedValue(failure) as SettingsBridge["invoke"]);
        const applyConfig = vi.fn();

        await expect(persistSettings({
            bridge,
            previousConfig: { theme: "light", hide_in_screen_capture: false },
            nextConfig: { theme: "light", hide_in_screen_capture: true },
            applyConfig,
            applyStoragePaths: vi.fn(),
            serialize: JSON.stringify,
            reloadAuthoritativeConfig: async () => ({ theme: "dark", hide_in_screen_capture: false }),
        })).rejects.toBe(failure);

        expect(applyConfig).toHaveBeenNthCalledWith(1, { theme: "light", hide_in_screen_capture: true });
        expect(applyConfig).toHaveBeenNthCalledWith(2, { theme: "dark", hide_in_screen_capture: false });
    });
});
