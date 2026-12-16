import type { SettingsBridge } from "./SettingsBridge";

interface PersistSettingsOptions<TConfig, TPaths> {
    bridge: SettingsBridge;
    previousConfig: TConfig;
    nextConfig: TConfig;
    applyConfig: (config: TConfig) => void;
    applyStoragePaths: (paths: TPaths) => void;
    serialize: (config: TConfig) => string;
}

export async function persistSettings<TConfig, TSaveResult, TPaths>({
    bridge,
    previousConfig,
    nextConfig,
    applyConfig,
    applyStoragePaths,
    serialize,
}: PersistSettingsOptions<TConfig, TPaths>): Promise<TSaveResult> {
    applyConfig(nextConfig);

    let saveResult: TSaveResult;
    try {
        saveResult = await bridge.invoke<TSaveResult>("save_config", {
            config: serialize(nextConfig),
        });
    } catch (cause) {
        applyConfig(previousConfig);
        throw cause;
    }
    try {
        applyStoragePaths(await bridge.invoke<TPaths>("get_storage_paths", {}));
    } catch (cause) {
        console.warn("Failed to refresh storage paths after saving settings", cause);
    }
    return saveResult;
}
