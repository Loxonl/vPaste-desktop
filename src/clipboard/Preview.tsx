import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState, type SyntheticEvent } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { error } from "@tauri-apps/plugin-log";
import PushPinIcon from "@mui/icons-material/PushPin";
import PushPinOutlinedIcon from "@mui/icons-material/PushPinOutlined";
import { ToolbarIconButton } from "../ui/ToolbarIconButton";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { ItemType } from "./Item";
import { isImagePath, type FilePreviewInfo } from "./itemPresentation";
import { richHtmlHasVisibleContent, sanitizeRichHtml } from "./richPreview";
import { richResourceUrls, type RichImageResource } from "./historyResourceTypes";
import { useRichPreviewCanvas } from "./useRichPreviewCanvas";
import { clipboardTabNavigationDirection } from "./clipboardKeyboard";
import { useLanguage } from "../lang";
import { notifyAuxiliaryWindowReady } from "../auxiliaryWindowReady";
import { m, motionDurationsMs, motionTokens, useMotionPreset, useReducedMotionConfig } from "../ui/motion";
import styles from "./Preview.module.css";
import { NativeLinkPreview } from "./NativeLinkPreview";
import { WinUiCloseIcon } from "./winUiChromeIcons";

const FileTypePresentation = lazy(() => import("./FileTypePresentation")
    .then(module => ({ default: module.FileTypePresentation })));
const ImageTextView = lazy(() => import("./ImageTextView"));

type PreviewPayload = {
    request_id?: number;
    navigation_direction?: number;
    hover?: boolean;
    native_toolbar?: boolean;
    protect_image_text_draft?: boolean;
    item_type?: ItemType | string;
    itemType?: ItemType | string;
    content: string;
    preview_content?: string;
    previewContent?: string;
    preview_asset_path?: string;
    previewAssetPath?: string;
    text_content?: string;
    textContent?: string;
    text_truncated?: boolean;
    textTruncated?: boolean;
    rich_html?: string;
    richHtml?: string;
    has_rich_format?: boolean;
    rich_resources?: RichImageResource[];
    richResources?: RichImageResource[];
};

type PreviewNavigationDirection = -1 | 0 | 1;

function parseFilePaths(content: string): string[] {
    try {
        const parsed = JSON.parse(content);
        return Array.isArray(parsed) ? parsed.filter(v => typeof v === "string") : [];
    } catch {
        return [];
    }
}

function fileName(path: string): string {
    return path.split(/[\\/]/).filter(Boolean).pop() || path;
}

function compactPath(path: string): string {
    if (path.length <= 92) return path;
    return `...${path.slice(path.length - 89)}`;
}

function normalizeLinkUrl(url: string): string {
    const value = url.trim();
    if (!value) return "";
    if (/^https?:\/\//i.test(value)) return value;
    return `https://${value}`;
}

function payloadType(payload: PreviewPayload): ItemType {
    return (payload.item_type || payload.itemType || ItemType.Text) as ItemType;
}

function payloadPreviewContent(payload: PreviewPayload): string {
    return payload.preview_content || payload.previewContent || "";
}

function payloadPreviewAssetPath(payload: PreviewPayload): string {
    return payload.preview_asset_path || payload.previewAssetPath || "";
}

function payloadTextContent(payload: PreviewPayload): string {
    return payload.text_content || payload.textContent || "";
}

function payloadRichHtml(payload: PreviewPayload): string {
    return payload.rich_html || payload.richHtml || "";
}

type PreviewBodyProps = {
    payload: PreviewPayload;
    t: (key: string, params?: Record<string, string | number>) => string;
    onReady?: () => void;
    onClose?: () => void;
    onImageTextDraftEdited?: () => void;
    active?: boolean;
};

export function PreviewBody(props: PreviewBodyProps) {
    return <Suspense fallback={null}><PreviewContent {...props} /></Suspense>;
}

function PreviewContent({ payload, t, onReady, onClose, onImageTextDraftEdited, active = true }: PreviewBodyProps) {
    const [fileInfo, setFileInfo] = useState<FilePreviewInfo | null>(null);
    const [fileError, setFileError] = useState("");
    const [fileText, setFileText] = useState("");
    const [fileTextTruncated, setFileTextTruncated] = useState(false);
    const [fileTextReady, setFileTextReady] = useState(false);
    const [imageLoaded, setImageLoaded] = useState(false);
    const [imageError, setImageError] = useState(false);
    const readySentRef = useRef(false);
    const [imageSrc, setImageSrc] = useState("");
    const [filePreviewSrc, setFilePreviewSrc] = useState("");
    const type = payloadType(payload);
    const linkUrl = type === ItemType.Link ? normalizeLinkUrl(payload.content.split("|||")[0]) : "";
    const richHtml = useMemo(() => sanitizeRichHtml(payloadRichHtml(payload), 720, false,
        richResourceUrls(payload.rich_resources ?? payload.richResources ?? [])), [payload]);
    const richPreviewRef = useRichPreviewCanvas(richHtml);
    const text = useMemo(() => {
        if (type === ItemType.Link) return linkUrl;
        return payloadTextContent(payload) || payload.content;
    }, [linkUrl, payload.content, payload.text_content, payload.textContent, type]);

    const ready = type === ItemType.Image
        ? imageLoaded
        : type === ItemType.File
            ? !!fileError || (!!fileInfo && (fileInfo.kind === "single-preview"
                ? imageLoaded
                : fileInfo.kind === "text-preview" ? fileTextReady : true))
            : true;
    useEffect(() => {
        if (!ready || readySentRef.current) return;
        readySentRef.current = true;
        onReady?.();
    }, [ready, onReady]);

    const imageReady = (event: SyntheticEvent<HTMLImageElement>) => {
        const image = event.currentTarget;
        void Promise.resolve(image.decode?.()).catch(() => undefined)
            .then(() => setImageLoaded(true));
    };
    const imageFailed = () => {
        setImageError(true);
        setImageLoaded(true);
    };

    useEffect(() => {
        let cancelled = false;
        setFileInfo(null);
        setFileError("");
        setFileText("");
        setFileTextTruncated(false);
        setFileTextReady(false);
        setFilePreviewSrc("");
        if (type !== ItemType.File) return;
        invoke<FilePreviewInfo>("file_preview_info", { content: payload.content })
            .then(info => {
                if (!cancelled) setFileInfo(info);
                if (info.kind === "text-preview" && info.display_path) {
                    return invoke<{ text: string; truncated: boolean }>("read_preview_text_file", { path: info.display_path })
                        .then(preview => {
                            if (!cancelled) {
                                setFileText(preview.text);
                                setFileTextTruncated(preview.truncated);
                                setFileTextReady(true);
                            }
                        });
                }
            })
            .catch(e => {
                if (!cancelled) setFileError(String(e));
                error(`Failed to load preview file info: ${e}`);
            });
        return () => {
            cancelled = true;
        };
    }, [payload.content, type]);

    useEffect(() => {
        let cancelled = false;
        setImageSrc("");
        if (type !== ItemType.Image) return;
        const sourcePath = payload.content || payloadPreviewContent(payload);
        const assetPath = payloadPreviewAssetPath(payload);
        if (!sourcePath) return;

        if (assetPath) {
            setImageSrc(convertFileSrc(assetPath));
            return;
        }
        invoke<{ assetPath: string }>("resolve_history_media", { path: sourcePath, intent: "preview" })
            .then(resource => {
                if (cancelled) return;
                if (resource.assetPath) setImageSrc(convertFileSrc(resource.assetPath));
                else imageFailed();
            })
            .catch(() => { if (!cancelled) imageFailed(); });
        return () => {
            cancelled = true;
        };
    }, [payload, type]);

    useEffect(() => {
        let cancelled = false;
        setFilePreviewSrc("");
        if (!fileInfo?.preview_path) return;
        invoke<{ assetPath: string }>("resolve_history_media", { path: fileInfo.preview_path, intent: "preview" })
            .then(resource => {
                if (cancelled) return;
                if (resource.assetPath) setFilePreviewSrc(convertFileSrc(resource.assetPath));
                else imageFailed();
            })
            .catch(() => { if (!cancelled) imageFailed(); });
        return () => {
            cancelled = true;
        };
    }, [fileInfo?.preview_path]);

    if (payload.item_type === "ImageText") {
        return <ImageTextView hash={payload.content} imagePath={payloadPreviewContent(payload)} t={t} active={active}
            onClose={payload.native_toolbar ? undefined : onClose}
            onDraftEdited={payload.protect_image_text_draft ? onImageTextDraftEdited : undefined} />;
    }

    if (type === ItemType.Image) {
        if (imageError) return <div className={styles["preview-empty"]}>{t("preview.unsupported")}</div>;
        return (
            <div className={styles["preview-image-stage"]}>
                <img
                    src={imageSrc || undefined}
                    alt=""
                    onLoad={imageReady}
                    onError={imageFailed}
                    className={styles["transparency-grid"]}
                />
            </div>
        );
    }

    if (type === ItemType.Color) {
        return (
            <div className={styles["preview-color-stage"]} style={{ background: payload.content }}>
                <span>{payload.content}</span>
            </div>
        );
    }

    if (type === ItemType.Link) {
        return (
            <div className={styles["preview-link-stage"]}>
                <NativeLinkPreview url={linkUrl} requestId={payload.request_id ?? 0} active={active} t={t} />
            </div>
        );
    }

    if (type === ItemType.File) {
        if (fileError) {
            return <div className={styles["preview-empty"]}>{t("clipboard.previewFailed", { error: fileError })}</div>;
        }
        if (!fileInfo) {
            return <div className={styles["preview-empty"]}>{t("preview.generating")}</div>;
        }
        const paths = fileInfo.paths.length ? fileInfo.paths : parseFilePaths(payload.content);
        const mainPath = fileInfo.display_path || paths[0] || "";
        if (fileInfo.kind === "pdf-preview") {
            return (
                <div className={styles["preview-pdf-stage"]}>
                    <iframe src={convertFileSrc(mainPath)} title={fileName(mainPath)} />
                </div>
            );
        }
        if (fileInfo.kind === "text-preview") {
            return (
                <div className={styles["preview-text-stage"]}>
                    <pre className={styles["preview-text"]}>{fileTextReady ? fileText : t("preview.readingText")}</pre>
                    {fileTextTruncated && <div role="status" className={styles["preview-text-note"]}>{t("preview.textTruncated")}</div>}
                </div>
            );
        }
        if (fileInfo.kind === "single-preview" && fileInfo.preview_path) {
            if (imageError) return <div className={styles["preview-empty"]}>{t("preview.unsupported")}</div>;
            return (
                <div className={styles["preview-file-stage"]}>
                    <div className={styles["preview-file-image-wrap"]}>
                        <img
                            src={filePreviewSrc || undefined}
                            alt=""
                            onLoad={imageReady}
                            onError={imageFailed}
                            className={isImagePath(mainPath) ? styles["transparency-grid"] : undefined}
                        />
                    </div>
                    <div className={styles["preview-file-caption"]}>
                        <strong>{fileName(mainPath)}</strong>
                        <span>{compactPath(mainPath)}</span>
                    </div>
                </div>
            );
        }
        return (
            <div className={styles["preview-file-info"]}>
                <FileTypePresentation
                    path={mainPath}
                    extension={fileInfo.extension}
                    kind={fileInfo.kind}
                    containsDirectories={fileInfo.contains_directories}
                    multipleLabel={t("clipboard.fileCount", { count: paths.length })}
                    variant="preview"
                />
                <div className={styles["preview-file-name"]}>{fileName(mainPath) || t("common.file")}</div>
                <div className={styles["preview-file-path"]}>{compactPath(mainPath)}</div>
                {fileInfo.kind === "multiple" && <div className={styles["preview-file-note"]}>{t("preview.multipleNote", { count: paths.length })}</div>}
                {!fileInfo.exists && <div className={styles["preview-file-warning"]}>{t("preview.fileMissing")}</div>}
            </div>
        );
    }

    if (richHtmlHasVisibleContent(richHtml)) {
        return (
            <div
                ref={richPreviewRef}
                className={styles["preview-rich"]}
                dangerouslySetInnerHTML={{ __html: richHtml }}
            />
        );
    }

    return (
        <div className={styles["preview-text-stage"]}>
            <pre className={styles["preview-text"]}>{text || t("preview.noText")}</pre>
            {(payload.text_truncated || payload.textTruncated) && <div role="status" className={styles["preview-text-note"]}>{t("preview.textTruncated")}</div>}
            {payload.has_rich_format && <div role="status" className={styles["preview-text-note"]}>{t("preview.richFormatUnavailable")}</div>}
        </div>
    );
}

type PreviewLayer = {
    id: number;
    payload: PreviewPayload;
    direction: PreviewNavigationDirection;
    phase: "pending" | "current" | "exiting";
};

function samePreviewContent(a: PreviewPayload, b: PreviewPayload) {
    return payloadType(a) === payloadType(b) && a.content === b.content
        && payloadPreviewContent(a) === payloadPreviewContent(b)
        && payloadPreviewAssetPath(a) === payloadPreviewAssetPath(b)
        && payloadTextContent(a) === payloadTextContent(b)
        && Boolean(a.text_truncated || a.textTruncated) === Boolean(b.text_truncated || b.textTruncated)
        && Boolean(a.has_rich_format) === Boolean(b.has_rich_format)
        && payloadRichHtml(a) === payloadRichHtml(b);
}

export default function Preview() {
    const { t } = useLanguage();
    const contentMotion = useMotionPreset("preview");
    const reducedMotionRef = useRef(false);
    reducedMotionRef.current = Boolean(useReducedMotionConfig());
    const [layers, setLayers] = useState<PreviewLayer[]>([]);
    const [pinned, setPinned] = useState(false);
    const pinnedRef = useRef(false);
    const hoverRef = useRef(false);
    const pendingNavigationDirectionRef = useRef<PreviewNavigationDirection>(0);
    const sequenceRef = useRef(0);
    const latestRequestRef = useRef(0);
    const currentLayerRef = useRef<PreviewLayer | null>(null);
    const pendingLayerRef = useRef<PreviewLayer | null>(null);
    const imageTextDraftEdited = useRef(false);
    const [confirmImageTextClose, setConfirmImageTextClose] = useState(false);
    const confirmImageTextCloseRef = useRef(false);
    confirmImageTextCloseRef.current = confirmImageTextClose;

    const hidePreview = useCallback(() => {
        pendingLayerRef.current = null;
        void invoke("hide_preview_window").catch(e => error(`Failed to hide preview: ${e}`));
    }, []);
    const closePreview = useCallback(() => {
        if (currentLayerRef.current?.payload.protect_image_text_draft && imageTextDraftEdited.current) {
            setConfirmImageTextClose(true);
            return;
        }
        hidePreview();
    }, [hidePreview]);

    const commitLayer = useCallback(async (layer: PreviewLayer, reuse = false) => {
        if (pendingLayerRef.current?.id !== layer.id) return;
        try {
            const accepted = layer.payload.request_id === undefined || await invoke<boolean>("commit_preview_window", {
                requestId: layer.payload.request_id,
                reducedMotion: reducedMotionRef.current,
                durationMs: motionDurationsMs.standard,
                easing: motionTokens.easing.enter,
            });
            if (pendingLayerRef.current?.id !== layer.id) return;
            pendingLayerRef.current = null;
            if (!accepted) {
                setLayers(current => current.filter(entry => entry.id !== layer.id));
                return;
            }
            const next = reuse
                ? { ...currentLayerRef.current!, payload: layer.payload, phase: "current" as const }
                : { ...layer, phase: "current" as const };
            currentLayerRef.current = next;
            hoverRef.current = layer.payload.hover === true;
            const initiallyPinned = layer.payload.item_type === "ImageText"
                && !layer.payload.native_toolbar && !layer.payload.protect_image_text_draft;
            pinnedRef.current = initiallyPinned;
            setPinned(initiallyPinned);
            setLayers(current => reuse ? [next] : current.map(entry => ({
                ...entry,
                phase: entry.id === layer.id ? "current" : "exiting",
            })));
        } catch (previewError) {
            if (pendingLayerRef.current?.id === layer.id) {
                pendingLayerRef.current = null;
                setLayers(current => current.filter(entry => entry.id !== layer.id));
            }
            error(`Failed to commit preview: ${previewError}`);
        }
    }, []);

    useEffect(() => {
        const receive = (payload: PreviewPayload) => {
            if (payload.request_id !== undefined && payload.request_id <= latestRequestRef.current) return;
            if (payload.request_id !== undefined) latestRequestRef.current = payload.request_id;
            const direction = payload.navigation_direction ?? pendingNavigationDirectionRef.current;
            pendingNavigationDirectionRef.current = 0;
            const layer: PreviewLayer = {
                id: ++sequenceRef.current, payload, phase: "pending",
                direction: direction < 0 ? -1 : direction > 0 ? 1 : 0,
            };
            pendingLayerRef.current = layer;
            if (currentLayerRef.current && samePreviewContent(currentLayerRef.current.payload, payload)) {
                void commitLayer(layer, true);
            } else {
                setLayers(current => [...current.filter(entry => entry.phase === "current"), layer]);
            }
        };
        const unlisten = listen<PreviewPayload>("preview-item", event => receive(event.payload));
        const unlistenClear = listen("preview-clear", () => {
            sequenceRef.current += 1;
            pendingLayerRef.current = null;
            currentLayerRef.current = null;
            imageTextDraftEdited.current = false;
            setConfirmImageTextClose(false);
            hoverRef.current = false;
            pinnedRef.current = false;
            setPinned(false);
            pendingNavigationDirectionRef.current = 0;
            setLayers([]);
        });
        const unlistenPromoted = listen("preview-promoted", () => { hoverRef.current = false; });
        const unlistenClose = listen("preview-close-requested", closePreview);
        const unlistenBrowserKey = listen<{ key: string; ctrlKey: boolean; shiftKey: boolean }>("preview-browser-key", event => {
            window.dispatchEvent(new KeyboardEvent("keydown", event.payload));
        });
        const cancelReady = notifyAuxiliaryWindowReady([unlisten, unlistenClear, unlistenPromoted, unlistenBrowserKey, unlistenClose]);
        // Replay a first request that arrived while this lazy route was still loading.
        const mountSequence = sequenceRef.current;
        void Promise.all([unlisten, unlistenClear]).then(() => invoke<PreviewPayload | null>("pending_preview_item"))
            .then(payload => {
                if (payload && sequenceRef.current === mountSequence) receive(payload);
            }).catch(e => error(`Failed to restore pending preview: ${e}`));
        const handleKeyDown = (event: KeyboardEvent) => {
            if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
            if (event.key === "Escape" && confirmImageTextCloseRef.current) return;
            if (event.key !== "Escape" && event.target instanceof Element
                && event.target.closest("[data-preview-toolbar] button")) return;
            const imageText = (pendingLayerRef.current ?? currentLayerRef.current)?.payload.item_type === "ImageText";
            if (imageText && event.key !== "Escape") return;
            const tabDirection = clipboardTabNavigationDirection(event);
            if (tabDirection !== null) {
                event.preventDefault();
                void invoke("preview_navigate_selection", { direction: tabDirection, key: "Tab", ctrlKey: true })
                    .catch(e => error(`Failed to switch preview category: ${e}`));
                return;
            }
            const plainTab = event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey;
            if (event.key === "ArrowRight" || event.key === "ArrowLeft" || plainTab) {
                event.preventDefault();
                const direction = event.key === "ArrowLeft" || (event.key === "Tab" && event.shiftKey) ? -1 : 1;
                pendingNavigationDirectionRef.current = direction;
                void invoke("preview_navigate_selection", { direction, key: event.key })
                    .catch(e => {
                        if (pendingNavigationDirectionRef.current === direction) {
                            pendingNavigationDirectionRef.current = 0;
                        }
                        error(`Failed to navigate preview selection: ${e}`);
                    });
                return;
            }
            if (event.key === "Escape" || event.key === " " || event.key === "Spacebar") {
                event.preventDefault();
                if (event.repeat) return;
                closePreview();
            }
        };
        window.addEventListener("keydown", handleKeyDown);
        return () => {
            sequenceRef.current += 1;
            pendingLayerRef.current = null;
            cancelReady();
            unlisten.then(fn => fn()).catch(e => error(`Failed to unlisten preview: ${e}`));
            unlistenClear.then(fn => fn()).catch(e => error(`Failed to unlisten preview clear: ${e}`));
            unlistenPromoted.then(fn => fn()).catch(e => error(`Failed to unlisten preview promotion: ${e}`));
            unlistenClose.then(fn => fn()).catch(e => error(`Failed to unlisten preview close: ${e}`));
            unlistenBrowserKey.then(fn => fn()).catch(() => error("Failed to unlisten webpage preview keys"));
            window.removeEventListener("keydown", handleKeyDown);
        };
    }, [commitLayer, closePreview]);

    const togglePinned = () => {
        const next = !pinnedRef.current;
        pinnedRef.current = next;
        setPinned(next);
        void invoke("set_preview_pinned", { pinned: next }).catch(e => error(`Failed to set preview pinned: ${e}`));
    };
    const nativeToolbar = new URLSearchParams(window.location.search).get("chrome") === "winui"
        || layers.some(layer => layer.phase !== "exiting" && layer.payload.native_toolbar === true);
    const pinButton = <ToolbarIconButton
        size="medium"
        className={[styles[nativeToolbar ? "preview-native-action" : "preview-pin"], pinned ? styles.pinned : ""].join(" ")}
        disableRipple={nativeToolbar || undefined}
        disabled={nativeToolbar && (pendingLayerRef.current !== null || currentLayerRef.current === null)}
        label={pinned ? t("preview.unpin") : t("preview.pin")}
        aria-pressed={pinned}
        onClick={togglePinned}
    >
        {nativeToolbar
            ? <span className={`${styles["preview-native-glyph"]} ${styles["preview-native-icon"]}`} aria-hidden="true">{pinned ? "\uE842" : "\uE718"}</span>
            : pinned ? <PushPinIcon fontSize="small" /> : <PushPinOutlinedIcon fontSize="small" />}
    </ToolbarIconButton>;
    // WinUI 顶栏右侧补齐关闭按钮，与原生阅读器及富文本编辑窗保持一致的按钮组布局。
    const closeButton = <ToolbarIconButton
        size="medium"
        className={styles["preview-native-action"]}
        disableRipple
        label={t("common.close")}
        onClick={closePreview}
    >
        <WinUiCloseIcon className={styles["preview-native-icon"]} />
    </ToolbarIconButton>;

    return (
        <div className={styles["preview-shell"]} data-chrome={nativeToolbar ? "winui" : undefined}
            onMouseEnter={() => { if (hoverRef.current) void invoke("preview_pointer_changed", { inside: true }).catch(e => error(`Failed to retain hover preview: ${e}`)); }}
            onMouseLeave={() => { if (hoverRef.current) void invoke("preview_pointer_changed", { inside: false }).catch(e => error(`Failed to leave hover preview: ${e}`)); }}
        >
            {nativeToolbar ? <header className={styles["preview-native-toolbar"]} data-preview-toolbar="native">
                <h1 className={styles["preview-native-title"]}>{t("preview.title")}</h1>
                <div className={styles["preview-native-actions"]}>
                    {pinButton}
                    {closeButton}
                </div>
            </header> : pinButton}
            <div className={styles["preview-content"]}>
                {layers.length === 0 && <div className={styles["preview-empty"]}>{t("preview.waiting")}</div>}
                {layers.map(layer => (
                    <m.div
                        key={layer.id}
                        className={styles["preview-state"]}
                        data-motion-preset="preview"
                        data-preview-phase={layer.phase}
                        aria-hidden={layer.phase !== "current"}
                        {...(layer.phase !== "current" ? { inert: "" } : {})}
                        data-preview-direction={layer.direction < 0
                            ? "backward"
                            : layer.direction > 0
                                ? "forward"
                                : "neutral"}
                        custom={layer.direction}
                        variants={contentMotion}
                        initial="initial"
                        animate={layer.phase === "current" ? "animate" : layer.phase === "exiting" ? "exit" : "initial"}
                        onAnimationComplete={definition => {
                            if (definition === "exit" && layer.phase === "exiting") {
                                setLayers(current => current.filter(entry => entry.id !== layer.id));
                            }
                        }}
                    >
                        <PreviewBody payload={layer.payload} t={t} active={layer.phase === "current"} onReady={() => { void commitLayer(layer); }}
                            onClose={closePreview} onImageTextDraftEdited={() => { imageTextDraftEdited.current = true; }} />
                    </m.div>
                ))}
            </div>
            <ConfirmDialog open={confirmImageTextClose} title={t("editor.discardTitle")} description={t("editor.discardDescription")}
                cancelLabel={t("editor.keepEditing")} confirmLabel={t("editor.discard")}
                onCancel={() => setConfirmImageTextClose(false)} onConfirm={hidePreview} />
        </div>
    );
}
