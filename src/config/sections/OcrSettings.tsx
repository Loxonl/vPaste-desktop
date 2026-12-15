import { useEffect, useState } from "react";
import { Button, LinearProgress, MenuItem, Select } from "@mui/material";
import { SettingsRow } from "../../ui/settings/SettingsPrimitives";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
import type { ConfigData, SettingsSectionProps } from "../settingsTypes";
import styles from "./OcrSettings.module.css";

type Progress = {
    stage: "missing" | "downloading" | "verifying" | "extracting" | "ready" | "error" | "cancelled";
    downloadedBytes: number;
    totalBytes: number;
    speedBytesPerSec: number;
    activeSource: string;
    fileIndex: number;
    fileCount: number;
    diskBytes: number;
    error?: string;
};

const mb = (bytes: number) => (bytes / 1_000_000).toFixed(1) + " MB";

export default function OcrSettings({ bridge, config, t, onSave }: SettingsSectionProps) {
    const [state, setState] = useState<Progress>();
    const [failure, setFailure] = useState("");
    const [confirm, setConfirm] = useState(false);
    const [saving, setSaving] = useState(false);
    const local = config.image_ocr_engine === "local_ppocr_v5";
    const ready = state?.stage === "ready";
    const busy = state && ["downloading", "verifying", "extracting"].includes(state.stage);

    useEffect(() => {
        let disposed = false;
        let updated = false;
        const listener = bridge.listen<Progress>("ocr-model-progress", ({ payload }) => {
            updated = true;
            if (!disposed) setState(payload);
        });
        void listener.then(() => bridge.invoke<Progress>("ocr_model_status"))
            .then(result => { if (!disposed && !updated) setState(result); })
            .catch(e => setFailure(String(e)));
        return () => {
            disposed = true;
            void listener.then(stop => stop()).catch(e => setFailure(String(e)));
        };
    }, [bridge]);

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
    const select = (engine: ConfigData["image_ocr_engine"]) =>
        void run(() => onSave({ ...config, image_ocr_engine: engine }));
    const remove = () => {
        setConfirm(false);
        void run(async () => {
            await bridge.invoke("delete_ocr_model");
            setState(await bridge.invoke<Progress>("ocr_model_status"));
        });
    };
    const issue = failure || state?.error || (local && state?.stage === "missing" ? t("ocr.model_unavailable") : "");

    return (
        <>
            <SettingsRow labelId="ocr-engine" label={t("ocr.engine")} control={
                <Select size="small" value={config.image_ocr_engine} disabled={saving || busy}
                    SelectDisplayProps={{ "aria-labelledby": "ocr-engine" }}
                    onChange={event => select(event.target.value as ConfigData["image_ocr_engine"])}>
                    <MenuItem value="system">{t("ocr.system")}</MenuItem>
                    <MenuItem value="local_ppocr_v5" disabled={!ready}>{t("ocr.local")}</MenuItem>
                </Select>
            } />
            <SettingsRow stacked label={t("ocr.local")} description={ready && state
                ? t("ocr.installed") + " · " + mb(state.diskBytes)
                : t("ocr.intro")} control={
                <div className={styles.model}>
                    {issue && <span role="alert" className={styles.error}>{issue}</span>}
                    {state?.stage === "cancelled" && <span role="status">{t("ocr.cancelled")}</span>}
                    {busy && state ? <>
                        <LinearProgress variant="determinate" aria-label={t("ocr.download")}
                            value={100 * state.downloadedBytes / Math.max(1, state.totalBytes)} />
                        <div className={styles.actions}>
                            <span>{state.activeSource} · {state.fileIndex}/{state.fileCount} · {mb(state.downloadedBytes)} / {mb(state.totalBytes)} · {state.stage === "downloading"
                                ? mb(state.speedBytesPerSec) + "/s" : t("ocr." + state.stage)}</span>
                            <Button size="small" onClick={() => void bridge.invoke("cancel_ocr_model").catch(e => setFailure(String(e)))}>{t("common.cancel")}</Button>
                        </div>
                    </> : <div className={styles.actions}>
                        {ready ? <Button size="small" variant="outlined" disabled={local || saving}
                            onClick={() => select("local_ppocr_v5")}>{t(local ? "ocr.enabled" : "ocr.enable")}</Button>
                            : <Button size="small" variant="outlined" disabled={saving || (!state && !failure)}
                                onClick={() => void run(() => bridge.invoke("download_ocr_model"))}>
                                {t(issue ? "common.retry" : "ocr.download")}
                            </Button>}
                        {!!state?.diskBytes && <Button color="error" size="small" disabled={saving}
                            onClick={() => setConfirm(true)}>{t("ocr.remove")}</Button>}
                    </div>}
                </div>
            } />
            <ConfirmDialog open={confirm} title={t("ocr.remove")} description={t("ocr.confirm")}
                cancelLabel={t("common.cancel")} confirmLabel={t("ocr.remove")}
                onCancel={() => setConfirm(false)} onConfirm={remove} />
        </>
    );
}
