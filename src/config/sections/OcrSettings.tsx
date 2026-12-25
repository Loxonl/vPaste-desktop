import { useEffect, useState } from "react";
import { Button, LinearProgress, MenuItem, Select } from "@mui/material";
import { SettingsRow } from "../../ui/settings/SettingsPrimitives";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
import type { ConfigData, SettingsSectionProps } from "../settingsTypes";
import { isMacPlatform } from "../../shortcutDisplay";
import styles from "./OcrSettings.module.css";

type Progress = {
    stage: "unsupported" | "missing" | "downloading" | "verifying" | "extracting" | "ready" | "error" | "cancelled";
    downloadedBytes: number;
    totalBytes: number;
    error?: string;
};

export default function OcrSettings({ bridge, config, t, onSave }: SettingsSectionProps) {
    const [state, setState] = useState<Progress>();
    const [failure, setFailure] = useState("");
    const [confirmDownload, setConfirmDownload] = useState(false);
    const [saving, setSaving] = useState(false);
    const [confirmed, setConfirmed] = useState(false);

    const mac = isMacPlatform();
    const unsupported = state?.stage === "unsupported";
    const local = config.image_ocr_engine === "local_ppocr_v5";
    const ready = state?.stage === "ready";
    const busy = Boolean(state && ["downloading", "verifying", "extracting"].includes(state.stage));
    const systemTitle = t(mac ? "ocr.engineMac" : "ocr.engineWindows");
    const systemDesc = t(mac ? "ocr.engineMacDesc" : "ocr.engineWindowsDesc");
    const ppocrTitle = t("ocr.enginePpocr");
    const ppocrDesc = unsupported
        ? t("ocr.macUnavailableDesc")
        : t(mac ? "ocr.enginePpocrMacDesc" : "ocr.enginePpocrWinDesc");

    useEffect(() => {
        let disposed = false;
        let updated = false;
        const listener = bridge.listen<Progress>("ocr-model-progress", ({ payload }) => {
            updated = true;
            if (!disposed) {
                setState(payload);
                if (payload.stage === "downloading" || payload.stage === "ready" || payload.stage === "cancelled") {
                    setFailure("");
                }
            }
        });
        void listener.then(() => bridge.invoke<Progress>("ocr_model_status"))
            .then(result => {
                if (!disposed && !updated) setState(result);
            })
            .catch(e => {
                if (!disposed) setFailure(String(e));
            });
        return () => {
            disposed = true;
            void listener.then(stop => stop()).catch(e => setFailure(String(e)));
        };
    }, [bridge]);

    // 统一串行化设置保存与模型下载，避免并发切换产生竞态。
    const run = async (action: () => Promise<unknown>) => {
        setFailure("");
        setSaving(true);
        try {
            await action();
        } catch (e) {
            if (String(e) !== "cancelled") setFailure(String(e));
        } finally {
            setSaving(false);
        }
    };

    const saveEngine = (engine: ConfigData["image_ocr_engine"]) =>
        void run(() => onSave({ ...config, image_ocr_engine: engine }));

    const startDownload = () => {
        setConfirmDownload(false);
        setConfirmed(true);
        void run(async () => {
            // 后端下载、校验并安装完成后会原子持久化 LocalPpocrV5 并广播 ocr-engine-changed，
            // 前端无需再二次调用 onSave 回放可能过期的设置快照。
            await bridge.invoke("download_ocr_model");
            setState(current => ({
                stage: "ready",
                downloadedBytes: current?.totalBytes ?? 0,
                totalBytes: current?.totalBytes ?? 0,
            }));
        });
    };

    const handleEngineChange = (engine: ConfigData["image_ocr_engine"]) => {
        if (engine === config.image_ocr_engine) return;
        if (engine === "local_ppocr_v5" && !ready) {
            setConfirmDownload(true);
            return;
        }
        saveEngine(engine);
    };

    const cancelDownload = () => {
        void bridge.invoke("cancel_ocr_model").catch(e => setFailure(String(e)));
    };

    const percent = state && state.totalBytes > 0
        ? Math.min(100, Math.max(0, Math.round((100 * state.downloadedBytes) / state.totalBytes)))
        : 0;
    const progressLabel = state?.stage === "downloading"
        ? t("ocr.downloading", { percent })
        : state?.stage === "verifying"
            ? t("ocr.verifying")
            : t("ocr.extracting");
    const issue = !busy
        ? (failure || (state?.stage === "error" ? (state.error || t("ocr.failed")) : "") || (local && state?.stage === "missing" ? t("ocr.model_unavailable") : ""))
        : "";

    return (
        <>
            <SettingsRow
                labelId="ocr-engine"
                label={t("ocr.engine")}
                control={(
                    <div className={styles.control}>
                        <Select
                            size="small"
                            className={styles.select}
                            value={unsupported ? "system" : config.image_ocr_engine}
                            disabled={saving || busy || (mac && !state)}
                            SelectDisplayProps={{ "aria-labelledby": "ocr-engine" }}
                            renderValue={value => (value === "local_ppocr_v5" ? ppocrTitle : systemTitle)}
                            onChange={event => handleEngineChange(event.target.value as ConfigData["image_ocr_engine"])}
                        >
                            <MenuItem value="system">
                                <div className={styles.option}>
                                    <div className={styles.optionTitle}>{systemTitle}</div>
                                    <div className={styles.optionDesc}>{systemDesc}</div>
                                </div>
                            </MenuItem>
                            <MenuItem value="local_ppocr_v5" disabled={unsupported}>
                                <div className={styles.option}>
                                    <div className={styles.optionTitle}>{ppocrTitle}</div>
                                    <div className={styles.optionDesc}>{ppocrDesc}</div>
                                </div>
                            </MenuItem>
                        </Select>
                        {busy && state && (
                            <div className={styles.progress}>
                                <LinearProgress
                                    variant="determinate"
                                    aria-label={t("ocr.download")}
                                    value={percent}
                                />
                                <div className={styles.progressRow}>
                                    <span className={styles.status} role="status" aria-label={t("ocr.download")}>{progressLabel}</span>
                                    <Button size="small" onClick={cancelDownload}>{t("common.cancel")}</Button>
                                </div>
                            </div>
                        )}
                        {issue && (
                            <div className={styles.errorRow}>
                                <span role="alert" className={styles.error}>{issue}</span>
                                <Button size="small" disabled={saving} onClick={confirmed ? startDownload : () => setConfirmDownload(true)}>{t("common.retry")}</Button>
                            </div>
                        )}
                    </div>
                )}
            />
            <ConfirmDialog
                open={confirmDownload}
                title={t("ocr.downloadConfirmTitle")}
                description={t(mac ? "ocr.macDownloadConfirmDesc" : "ocr.downloadConfirmDesc")}
                cancelLabel={t("common.cancel")}
                confirmLabel={t("ocr.download")}
                destructive={false}
                onCancel={() => setConfirmDownload(false)}
                onConfirm={startDownload}
            />
        </>
    );
}
