import type { SettingsBridge } from "./SettingsBridge";

interface PersistSettingsOptions<TConfig, TPaths> {
    bridge: SettingsBridge;
    previousConfig: TConfig;
    nextConfig: TConfig;
    applyConfig: (config: TConfig) => void;
    applyStoragePaths: (paths: TPaths) => void;
    serialize: (config: TConfig) => string;
    /** 保存失败时优先重读后端权威配置回填界面，避免残留陈旧或错位状态。 */
    reloadAuthoritativeConfig?: () => Promise<TConfig | null>;
}

export async function persistSettings<TConfig, TSaveResult, TPaths>({
    bridge,
    previousConfig,
    nextConfig,
    applyConfig,
    applyStoragePaths,
    serialize,
    reloadAuthoritativeConfig,
}: PersistSettingsOptions<TConfig, TPaths>): Promise<TSaveResult> {
    applyConfig(nextConfig);

    let saveResult: TSaveResult;
    try {
        saveResult = await bridge.invoke<TSaveResult>("save_config", {
            config: serialize(nextConfig),
        });
    } catch (cause) {
        let authoritative: TConfig | null = null;
        if (reloadAuthoritativeConfig) {
            try {
                authoritative = await reloadAuthoritativeConfig();
            } catch (reloadCause) {
                console.warn("Failed to reload authoritative settings after save failure", reloadCause);
            }
        }
        applyConfig(authoritative ?? previousConfig);
        throw cause;
    }
    try {
        applyStoragePaths(await bridge.invoke<TPaths>("get_storage_paths", {}));
    } catch (cause) {
        console.warn("Failed to refresh storage paths after saving settings", cause);
    }
    return saveResult;
}
