import { useCallback, useEffect, useRef, useState, type ClipboardEvent } from "react";
import { Button, IconButton, LinearProgress, TextField } from "@mui/material";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";
import ContentCopyOutlinedIcon from "@mui/icons-material/ContentCopyOutlined";
import RefreshIcon from "@mui/icons-material/Refresh";
import CloseIcon from "@mui/icons-material/Close";
import { OperationStatus } from "../ui/OperationStatus";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { isMacPlatform, isWindowsPlatform } from "../shortcutDisplay";
import type { ConfigData, TFunction } from "../config/settingsTypes";
import styles from "./ImageTextView.module.css";

type OcrEngine = ConfigData["image_ocr_engine"];

type OcrRecord = {
    status: "unrecognized" | "pending" | "running" | "complete" | "empty" | "failed";
    text: string;
    stale_engine: boolean;
    error: "model_unavailable" | "language_unavailable" | "unsupported" | "resource_limit" | "timeout" | "failed" | null;
    engine?: OcrEngine;
    record_engine?: OcrEngine;
};

type ModelProgress = {
    stage: "unsupported" | "missing" | "downloading" | "verifying" | "extracting" | "ready" | "error" | "cancelled";
    downloadedBytes: number;
    totalBytes: number;
    error?: string | null;
};

type ConfirmKind = null | "download" | "overwrite_ready" | "overwrite_download";

const BUSY_STAGES = new Set<ModelProgress["stage"]>(["downloading", "verifying", "extracting"]);

export default function ImageTextView({ hash, imagePath, t, onClose, onDraftEdited, active = true }: {
    hash: string;
    imagePath: string;
    t: TFunction;
    onClose?: () => void;
    onDraftEdited?: () => void;
    active?: boolean;
}) {
    const closeButton = useRef<HTMLButtonElement>(null);
    const editor = useRef<HTMLTextAreaElement>(null);
    const [record, setRecord] = useState<OcrRecord | null>(null);
    const [loading, setLoading] = useState(true);
    const [loadError, setLoadError] = useState<string | null>(null);
    const [copying, setCopying] = useState(false);
    const [copyFailed, setCopyFailed] = useState(false);
    const [text, setText] = useState("");
    const edited = useRef(false);
    const [imageSrc, setImageSrc] = useState("");
    const [imageError, setImageError] = useState(false);
    const [retry, setRetry] = useState(0);
    const requested = useRef<string | null>(null);
    const generation = useRef(0);

    const mac = isMacPlatform();
    const showEngine = isWindowsPlatform() || mac;
    const supportsLocalOcr = import.meta.env.VITE_MAC_APP_STORE !== "1" && showEngine;
    const [engine, setEngine] = useState<OcrEngine>("system");
    const [modelStatus, setModelStatus] = useState<ModelProgress | null>(null);
    const [hintDismissed, setHintDismissed] = useState(false);
    const [confirmKind, setConfirmKind] = useState<ConfirmKind>(null);
    const [switching, setSwitching] = useState(false);
    const [downloadError, setDownloadError] = useState("");
    const [draftKeptNotice, setDraftKeptNotice] = useState(false);

    const textRef = useRef(text);
    textRef.current = text;
    const recordRef = useRef(record);
    recordRef.current = record;
    const hashRef = useRef(hash);
    hashRef.current = hash;
    const wasDownloadingRef = useRef(false);

    const hasUnsavedDraft = useCallback(
        () => edited.current && textRef.current !== (recordRef.current?.text ?? ""),
        [],
    );

    const triggerForceRetry = useCallback(() => {
        edited.current = false;
        setDraftKeptNotice(false);
        requested.current = hashRef.current;
        setRetry(value => value + 1);
    }, []);

    const handleModelReadyAfterDownload = useCallback(() => {
        if (!wasDownloadingRef.current) return;
        wasDownloadingRef.current = false;
        setDownloadError("");
        setEngine("local_ppocr_v5");
        if (hasUnsavedDraft()) {
            // 下载期间用户手改了文本：保留当前编辑内容，仅温和提示已完成切换。
            setDraftKeptNotice(true);
            return;
        }
        triggerForceRetry();
    }, [hasUnsavedDraft, triggerForceRetry]);

    useEffect(() => {
        if (!active) return;
        let cancelled = false;
        setImageSrc("");
        setImageError(false);
        if (!imagePath) return;
        void invoke<{ assetPath: string }>("resolve_history_media", { path: imagePath, intent: "preview" })
            .then(resource => {
                if (cancelled) return;
                if (resource.assetPath) setImageSrc(convertFileSrc(resource.assetPath));
                else setImageError(true);
            })
            .catch(() => { if (!cancelled) setImageError(true); });
        return () => { cancelled = true; };
    }, [imagePath, active]);

    useEffect(() => {
        if (!active || !supportsLocalOcr) return;
        let disposed = false;
        let receivedProgress = false;
        const cleanups: Promise<() => void>[] = [];

        if (typeof listen === "function") {
            cleanups.push(
                listen<ModelProgress>("ocr-model-progress", ({ payload }) => {
                    receivedProgress = true;
                    if (disposed) return;
                    setModelStatus(payload);
                    if (BUSY_STAGES.has(payload.stage)) {
                        wasDownloadingRef.current = true;
                        setDownloadError("");
                    } else if (payload.stage === "ready") {
                        handleModelReadyAfterDownload();
                    } else if (payload.stage === "cancelled") {
                        wasDownloadingRef.current = false;
                        setDownloadError("");
                    } else if (payload.stage === "error") {
                        wasDownloadingRef.current = false;
                        setDownloadError(payload.error || t("ocr.downloadFailed"));
                    }
                }),
            );
            cleanups.push(
                listen<OcrEngine>("ocr-engine-changed", ({ payload }) => {
                    if (!disposed) setEngine(payload === "local_ppocr_v5" ? "local_ppocr_v5" : "system");
                }),
            );
            cleanups.push(
                listen<boolean>("ocr-upgrade-hint-dismissed", ({ payload }) => {
                    if (!disposed && payload) setHintDismissed(true);
                }),
            );
        }

        void Promise.all(cleanups)
            .catch(() => undefined)
            .then(() => {
                if (disposed) return;
                void invoke<ModelProgress>("ocr_model_status")
                    .then(status => {
                        if (disposed || receivedProgress || !status) return;
                        setModelStatus(status);
                        if (BUSY_STAGES.has(status.stage)) {
                            wasDownloadingRef.current = true;
                        }
                    })
                    .catch(() => undefined);
                void invoke<string>("get_config")
                    .then(raw => {
                        if (disposed || typeof raw !== "string") return;
                        const parsed = JSON.parse(raw) as Partial<ConfigData>;
                        if (parsed.image_ocr_engine === "local_ppocr_v5" || parsed.image_ocr_engine === "system") {
                            setEngine(parsed.image_ocr_engine);
                        }
                        if (typeof parsed.ocr_upgrade_hint_dismissed === "boolean") {
                            setHintDismissed(parsed.ocr_upgrade_hint_dismissed);
                        }
                    })
                    .catch(() => undefined);
            });

        return () => {
            // 中途关闭识图窗绝不取消后台模型下载：保留后端下载任务继续完成并自动生效。
            disposed = true;
            for (const unlisten of cleanups) {
                void unlisten.then(stop => stop()).catch(() => undefined);
            }
        };
    }, [active, supportsLocalOcr, handleModelReadyAfterDownload, t]);

    useEffect(() => {
        if (!active) return;
        const current = ++generation.current;
        const force = requested.current === hash;
        requested.current = null;
        let timer: ReturnType<typeof setTimeout> | undefined;
        setLoading(true);
        setRecord(null);
        setLoadError(null);
        setCopying(false);
        setCopyFailed(false);
        setText("");
        setConfirmKind(null);
        setDraftKeptNotice(false);
        edited.current = false;
        const load = async (first: boolean) => {
            try {
                const result = await (first
                    ? invoke<OcrRecord>("recognize_image_text", { hash, force })
                    : invoke<OcrRecord>("get_image_ocr", { hash }));
                if (current !== generation.current) return;
                setRecord(result);
                if (result.engine === "local_ppocr_v5" || result.engine === "system") {
                    setEngine(result.engine);
                }
                if (!edited.current) setText(result.text);
                setLoading(false);
                if (result.status === "pending" || result.status === "running") {
                    timer = setTimeout(() => { void load(false); }, 500);
                }
            } catch (error) {
                if (current !== generation.current) return;
                setLoading(false);
                setLoadError(String(error) === "image_missing" ? "ocr.imageMissing" : "ocr.failed");
            }
        };
        void load(true);
        return () => { ++generation.current; clearTimeout(timer); };
    }, [hash, active, retry]);

    const copyText = async (content: string) => {
        await invoke("copy", { item: content, itemType: "Text", hash: null });
        // Native writes are excluded from automatic capture. Record explicit
        // user copies as new history.
        await invoke("record_text_history", { content });
        await emitTo("clipboard", "listen_new_clipboard", "");
    };
    const copyAll = async () => {
        if (!text || copying) return;
        (closeButton.current ?? editor.current)?.focus();
        const current = generation.current;
        setCopying(true);
        setCopyFailed(false);
        try {
            await copyText(text);
        } catch {
            if (current === generation.current) setCopyFailed(true);
        } finally {
            if (current === generation.current) setCopying(false);
        }
    };
    const copySelection = (event: ClipboardEvent) => {
        const field = event.target;
        if (!(field instanceof HTMLTextAreaElement)) return;
        const selected = field.value.slice(field.selectionStart, field.selectionEnd);
        if (!selected) return;
        // Keep WebView from publishing its own clipboard payload and source.
        event.preventDefault();
        const current = generation.current;
        setCopyFailed(false);
        void copyText(selected).catch(() => {
            if (current === generation.current) setCopyFailed(true);
        });
    };

    const switchReadyModelNow = async () => {
        setSwitching(true);
        setDownloadError("");
        try {
            await invoke("set_image_ocr_engine", { engine: "local_ppocr_v5" });
            setEngine("local_ppocr_v5");
            triggerForceRetry();
        } catch (error) {
            setDownloadError(String(error) || t("ocr.downloadFailed"));
        } finally {
            setSwitching(false);
        }
    };

    const startDownload = async () => {
        setConfirmKind(null);
        setSwitching(true);
        setDownloadError("");
        setDraftKeptNotice(false);
        wasDownloadingRef.current = true;
        setModelStatus(current => ({
            stage: "downloading",
            downloadedBytes: current?.downloadedBytes ?? 0,
            totalBytes: current?.totalBytes ?? 0,
        }));
        try {
            await invoke("download_ocr_model");
            setModelStatus(current => ({
                stage: "ready",
                downloadedBytes: current?.totalBytes ?? 0,
                totalBytes: current?.totalBytes ?? 0,
            }));
            handleModelReadyAfterDownload();
        } catch (error) {
            const detail = String(error);
            if (detail === "Download in progress") {
                // 另一窗口已发起下载：静默接入同一份实时进度，不向用户报错。
                void invoke<ModelProgress>("ocr_model_status")
                    .then(status => { if (status) setModelStatus(status); })
                    .catch(() => undefined);
            } else if (detail === "cancelled") {
                wasDownloadingRef.current = false;
                setModelStatus(current => ({
                    stage: "cancelled",
                    downloadedBytes: current?.downloadedBytes ?? 0,
                    totalBytes: current?.totalBytes ?? 0,
                }));
            } else {
                wasDownloadingRef.current = false;
                setModelStatus(current => ({
                    stage: "error",
                    downloadedBytes: current?.downloadedBytes ?? 0,
                    totalBytes: current?.totalBytes ?? 0,
                    error: detail,
                }));
                setDownloadError(detail || t("ocr.downloadFailed"));
            }
        } finally {
            setSwitching(false);
        }
    };

    const handleCancelDownload = () => {
        void invoke("cancel_ocr_model").catch(error => {
            setDownloadError(String(error) || t("ocr.downloadFailed"));
        });
    };

    const handleDismissHint = () => {
        setHintDismissed(true);
        void invoke("dismiss_ocr_upgrade_hint").catch(() => undefined);
    };

    const handleUpgradeClick = () => {
        if (switching) return;
        const ready = modelStatus?.stage === "ready" && record?.error !== "model_unavailable";
        if (hasUnsavedDraft()) {
            setConfirmKind(ready ? "overwrite_ready" : "overwrite_download");
            return;
        }
        if (ready) {
            void switchReadyModelNow();
            return;
        }
        setConfirmKind("download");
    };

    const handleDialogConfirm = () => {
        if (confirmKind === "download") {
            void startDownload();
            return;
        }
        if (confirmKind === "overwrite_ready") {
            setConfirmKind(null);
            void switchReadyModelNow();
            return;
        }
        if (confirmKind === "overwrite_download") {
            // 确认放弃草稿后，继续进入未下载模型的 1 步轻确认框。
            edited.current = false;
            setText(record?.text ?? "");
            setConfirmKind("download");
        }
    };

    const busy = loading || record?.status === "pending" || record?.status === "running";
    const message = loadError ?? (busy ? "ocr.recognizing"
        : record?.error ? `ocr.${record.error}`
        : record?.status === "empty" ? "ocr.empty" : null);

    const unsupported = modelStatus?.stage === "unsupported";
    const localSupported = supportsLocalOcr && !unsupported;
    const modelBusy = Boolean(modelStatus && BUSY_STAGES.has(modelStatus.stage));
    const modelReady = modelStatus?.stage === "ready";
    const activeEngine: OcrEngine = localSupported ? engine : "system";
    const engineLabel = activeEngine === "local_ppocr_v5"
        ? t("ocr.enginePpocr")
        : t(mac ? "ocr.engineMac" : "ocr.engineWindows");
    const percent = modelStatus && modelStatus.totalBytes > 0
        ? Math.min(100, Math.max(0, Math.round((100 * modelStatus.downloadedBytes) / modelStatus.totalBytes)))
        : 0;
    const downloadProgressLabel = modelStatus?.stage === "verifying"
        ? t("ocr.verifying")
        : modelStatus?.stage === "extracting"
            ? t("ocr.extracting")
            : t("ocr.inlineDownloading", { percent });

    const imageMissing = loadError === "ocr.imageMissing";
    const showDownloadError = localSupported && !modelBusy && Boolean(downloadError || modelStatus?.stage === "error");
    const showRepairHint = localSupported && !modelBusy && !showDownloadError && !busy && !imageMissing
        && record?.error === "model_unavailable";
    const isRescueHint = record?.status === "empty" || record?.error === "language_unavailable";
    const showUpgradeHint = localSupported && !modelBusy && !showDownloadError && !showRepairHint && !draftKeptNotice
        && activeEngine === "system" && !busy && !imageMissing && record !== null
        && (isRescueHint || (record.status === "complete" && !record.error && !hintDismissed));

    const bannerErrorText = downloadError || modelStatus?.error || t("ocr.downloadFailed");

    return (
        <section className={styles.root} role="dialog" aria-label={t("ocr.title")} data-keyboard-passthrough="dialog">
            <div className={styles.imagePane}>
                {imageSrc && !imageError ? (
                    <img className={styles.image} src={imageSrc} alt={t("type.image")} draggable={false} onError={() => setImageError(true)} />
                ) : (
                    <OperationStatus message={t(imageError ? "ocr.imageMissing" : "type.image")} busy={Boolean(imagePath) && !imageError} />
                )}
            </div>
            <div className={styles.textPane}>
                <div className={styles.body}>
                    {showEngine && (
                        <div className={styles.resultHeader}>
                            <span className={styles.resultHeading}>{t("ocr.recognizedText")}</span>
                            <span className={styles.engineBadge} data-testid="ocr-engine-badge">{engineLabel}</span>
                        </div>
                    )}
                    {record && (
                        <TextField
                            autoFocus
                            inputRef={editor}
                            fullWidth
                            multiline
                            label={t("ocr.title")}
                            InputLabelProps={{ shrink: true }}
                            className={styles.field}
                            value={text}
                            onChange={event => {
                                edited.current = true;
                                setText(event.target.value);
                                onDraftEdited?.();
                            }}
                            onCopy={copySelection}
                            InputProps={{ inputComponent: "textarea", className: styles.input }}
                            inputProps={{ spellCheck: false, className: styles.text }}
                        />
                    )}
                    {message && <OperationStatus message={t(message)} busy={busy} tone={loadError || record?.error ? "error" : "neutral"} />}
                    {copyFailed && <OperationStatus message={t("ocr.copyFailed")} tone="error" />}
                    {modelBusy && localSupported && (
                        <div className={styles.upgradeBanner} data-testid="ocr-inline-download">
                            <div className={styles.upgradeRow}>
                                <span className={styles.upgradeText} role="status">{downloadProgressLabel}</span>
                                <div className={styles.upgradeControls}>
                                    <Button size="small" onClick={handleCancelDownload}>{t("common.cancel")}</Button>
                                </div>
                            </div>
                            <LinearProgress variant="determinate" aria-label={t("ocr.downloadConfirmTitle")} value={percent} />
                        </div>
                    )}
                    {showDownloadError && (
                        <div className={`${styles.upgradeBanner} ${styles.upgradeBannerError}`} data-testid="ocr-inline-download-error">
                            <div className={styles.upgradeRow}>
                                <span className={`${styles.upgradeText} ${styles.upgradeErrorText}`} role="alert">{bannerErrorText}</span>
                                <div className={styles.upgradeControls}>
                                    <Button size="small" disabled={switching} onClick={() => { void startDownload(); }}>{t("common.retry")}</Button>
                                </div>
                            </div>
                        </div>
                    )}
                    {draftKeptNotice && !modelBusy && !showDownloadError && (
                        <div className={styles.upgradeBanner} data-testid="ocr-draft-kept-notice">
                            <div className={styles.upgradeRow}>
                                <span className={styles.upgradeText} role="status">{t("ocr.draftKeptNotice")}</span>
                                <div className={styles.upgradeControls}>
                                    <IconButton size="small" aria-label={t("ocr.dismissHint")} onClick={() => setDraftKeptNotice(false)}>
                                        <CloseIcon fontSize="small" />
                                    </IconButton>
                                </div>
                            </div>
                        </div>
                    )}
                    {showRepairHint && (
                        <div className={styles.upgradeBanner} data-testid="ocr-inline-repair-hint">
                            <div className={styles.upgradeRow}>
                                <span className={styles.upgradeText}>{t("ocr.inlineHintRepair")}</span>
                                <div className={styles.upgradeControls}>
                                    <Button size="small" variant="outlined" disabled={switching} onClick={handleUpgradeClick}>
                                        {t("ocr.redownload")}
                                    </Button>
                                </div>
                            </div>
                        </div>
                    )}
                    {showUpgradeHint && (
                        <div className={styles.upgradeBanner} data-testid="ocr-inline-upgrade-hint">
                            <div className={styles.upgradeRow}>
                                <span className={styles.upgradeText}>
                                    {t(isRescueHint ? "ocr.inlineHintRescue" : "ocr.inlineHint")}
                                </span>
                                <div className={styles.upgradeControls}>
                                    <Button size="small" variant="outlined" disabled={switching} onClick={handleUpgradeClick}>
                                        {t(modelReady ? "ocr.switchAndRetry" : "ocr.usePpocr")}
                                    </Button>
                                    {!isRescueHint && (
                                        <IconButton size="small" aria-label={t("ocr.dismissHint")} onClick={handleDismissHint}>
                                            <CloseIcon fontSize="small" />
                                        </IconButton>
                                    )}
                                </div>
                            </div>
                        </div>
                    )}
                </div>
                <div className={styles.actions}>
                    <Button className={styles.action} variant="text" color="inherit"
                        disabled={busy || copying || text !== (record?.text ?? "")}
                        onClick={() => { requested.current = hash; setRetry(value => value + 1); }}>
                        <RefreshIcon fontSize="small" />
                        {t("ocr.retry")}
                    </Button>
                    <Button className={styles.action} variant="text" color="inherit" disabled={!text || copying} onClick={() => { void copyAll(); }}>
                        <ContentCopyOutlinedIcon fontSize="small" />
                        {t("ocr.copy")}
                    </Button>
                    {onClose && <Button ref={closeButton} className={styles.action} variant="text" color="inherit" onClick={onClose}>
                        <CloseIcon fontSize="small" />
                        {t("common.close")}
                    </Button>}
                </div>
            </div>
            {supportsLocalOcr && <ConfirmDialog
                open={confirmKind === "download"}
                title={t("ocr.downloadConfirmTitle")}
                description={t(mac ? "ocr.macInlineDownloadConfirmDesc" : "ocr.inlineDownloadConfirmDesc")}
                cancelLabel={t("common.cancel")}
                confirmLabel={t("ocr.downloadAndSwitch")}
                destructive={false}
                keyboardPassthrough
                onCancel={() => setConfirmKind(null)}
                onConfirm={handleDialogConfirm}
            />}
            {supportsLocalOcr && <ConfirmDialog
                open={confirmKind === "overwrite_ready" || confirmKind === "overwrite_download"}
                title={t("ocr.overwriteDraftTitle")}
                description={t("ocr.overwriteDraftDesc")}
                cancelLabel={t("common.cancel")}
                confirmLabel={t("ocr.overwriteAndRetry")}
                destructive={false}
                keyboardPassthrough
                onCancel={() => setConfirmKind(null)}
                onConfirm={handleDialogConfirm}
            />}
        </section>
    );
}
