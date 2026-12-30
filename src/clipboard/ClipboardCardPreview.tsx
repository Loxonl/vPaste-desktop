import React, { useEffect, useRef, useState } from "react";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { error } from "@tauri-apps/plugin-log";
import Button from "@mui/material/Button";
import WarningAmberOutlinedIcon from "@mui/icons-material/WarningAmberOutlined";
import LinkOutlinedIcon from "@mui/icons-material/LinkOutlined";
import styles from "./Clipboard.module.css";
import { classes } from "../ui/classNames";
import { motionTokens, useReducedMotion } from "../ui/motion";
import { Item, ItemType } from "./Item";
import { FileTypePresentation } from "./FileTypePresentation";
import { HistoryMediaImage } from "./HistoryMediaImage";
import { richResourceUrls, type RichRenderPayload } from "./historyResourceTypes";
import { cardPreviewPixelWidth as cardPixelWidth, useCardPreviewPixelWidth } from "./useCardPreviewPixelWidth";
import { richHtmlHasVisibleContent, sanitizeRichHtml } from "./richPreview";
import { useRichPreviewCanvas } from "./useRichPreviewCanvas";
import {
    compactPath,
    isSingleImageFileItem,
    parseFilePaths,
    parseLinkContent,
    type FilePreviewInfo,
} from "./itemPresentation";

const HISTORY_IMAGE_CACHE_LIMIT = 96;
const ACTIVE_IMAGE_LOAD_DELAY_MS = 140;

const historyPreviewSrcCache = new Map<string, string>();
const historyOriginalSrcCache = new Map<string, string>();
const historyImageMetadataCache = new Map<string, HistoryImageMetadata>();

export type GifPreviewTier =
    | "staticImage"
    | "autoPlayOnFocus"
    | "staticPosterOnly"
    | "metadataPlaceholderOnly";

export type GifDegradeReason =
    | "none"
    | "fileTooLarge"
    | "resolutionTooLarge"
    | "tooManyFrames"
    | "decodedMemoryTooLarge"
    | "decodeFailed"
    | "sourceMissing";

type HistoryImageMetadata = {
    schemaVersion?: number;
    width: number;
    height: number;
    isGif: boolean;
    isAnimatedGif?: boolean;
    frameCount?: number;
    allFramesVerified?: boolean;
    previewTier?: GifPreviewTier;
    degradeReason?: GifDegradeReason;
    sourceBytes?: number;
    previewLimited?: boolean;
    animationLimited?: boolean;
};

function isMetadataPlaceholder(metadata: HistoryImageMetadata | undefined): boolean {
    return metadata?.previewTier === "metadataPlaceholderOnly" || Boolean(metadata?.previewLimited);
}

function isStaticPosterOnly(metadata: HistoryImageMetadata | undefined): boolean {
    return !isMetadataPlaceholder(metadata)
        && (metadata?.previewTier === "staticPosterOnly" || Boolean(metadata?.animationLimited));
}

function allowsGifAutoplay(metadata: HistoryImageMetadata | undefined): boolean {
    if (!metadata || metadata.isAnimatedGif !== true) return false;
    if (isMetadataPlaceholder(metadata) || isStaticPosterOnly(metadata)) return false;
    // 防御缺口收口：缺少 previewTier 一律保守拒绝，绝不自行升格播放。
    return metadata.previewTier === "autoPlayOnFocus";
}

function degradeReasonText(reason: GifDegradeReason | undefined, t: TFunction): string {
    switch (reason) {
        case "fileTooLarge": return t("clipboard.degrade.fileTooLarge");
        case "resolutionTooLarge": return t("clipboard.degrade.resolutionTooLarge");
        case "tooManyFrames": return t("clipboard.degrade.tooManyFrames");
        case "decodedMemoryTooLarge": return t("clipboard.degrade.decodedMemoryTooLarge");
        case "sourceMissing": return t("clipboard.degrade.sourceMissing");
        case "decodeFailed": return t("clipboard.previewItemFailed", { error: "" }).trim();
        default: return "";
    }
}

function buildPlaceholderSummary(
    metadata: HistoryImageMetadata | undefined,
    dimensions: { width: number; height: number } | null,
    t: TFunction,
): string {
    const parts: string[] = [];
    if (metadata?.isGif) parts.push(t("clipboard.gifFormat"));
    if (dimensions && dimensions.width > 0 && dimensions.height > 0) {
        parts.push(`${dimensions.width} × ${dimensions.height}`);
    }
    const sizeText = formatByteSize(metadata?.sourceBytes);
    if (sizeText) parts.push(sizeText);
    const reasonText = degradeReasonText(metadata?.degradeReason, t);
    if (reasonText) parts.push(reasonText);
    return parts.join(" · ");
}

type MediaResource = { assetPath: string; metadata: HistoryImageMetadata };
const mediaPending = new Map<string, Promise<MediaResource>>();
let mediaGeneration = 0;

export function releaseHistoryMediaResources() {
    mediaGeneration += 1;
    historyPreviewSrcCache.clear(); historyOriginalSrcCache.clear(); historyImageMetadataCache.clear();
    mediaPending.clear();
}

function previewCacheKey(path: string): string {
    return JSON.stringify([path, cardPixelWidth()]);
}

type TFunction = (key: string, params?: Record<string, string | number>) => string;

type ClipboardCardPreviewProps = {
    item: Item;
    active: boolean;
    refreshKey: number;
    searchQuery: string;
    mediaPlaybackReady: boolean;
    linkAutoPreview?: boolean;
    t: TFunction;
    onGifFormatChange: (isGif: boolean) => void;
};

function cachedValue<T>(cache: Map<string, T>, key: string): T | undefined {
    const value = cache.get(key);
    if (value === undefined) return undefined;
    cache.delete(key);
    cache.set(key, value);
    return value;
}

function rememberValue<T>(cache: Map<string, T>, key: string, value: T) {
    cache.delete(key);
    cache.set(key, value);
    while (cache.size > HISTORY_IMAGE_CACHE_LIMIT) {
        const oldestKey = cache.keys().next().value;
        if (oldestKey === undefined) break;
        cache.delete(oldestKey);
    }
}

function loadHistoryMedia(path: string, intent: "card" | "animated", refresh = false): Promise<MediaResource> {
    const width = intent === "card" ? cardPixelWidth() : undefined;
    const key = JSON.stringify([path, intent, refresh, width]);
    const pending = mediaPending.get(key);
    if (pending) return pending;
    const generation = mediaGeneration;
    const request = invoke<MediaResource>("resolve_history_media", { path, intent, refresh, ...(width ? { cardPixelWidth: width } : {}) })
        .then(resource => {
            const src = resource.assetPath ? convertFileSrc(resource.assetPath) : "";
            if (generation === mediaGeneration) {
                rememberValue(historyImageMetadataCache, path, resource.metadata);
                rememberValue(intent === "card" ? historyPreviewSrcCache : historyOriginalSrcCache, width ? JSON.stringify([path, width]) : path, src);
            }
            return { ...resource, assetPath: src };
        })
        .finally(() => { if (mediaPending.get(key) === request) mediaPending.delete(key); });
    mediaPending.set(key, request);
    return request;
}

async function loadHistoryPreviewSrc(path: string): Promise<string> {
    if (!path) return "";
    const cached = cachedValue(historyPreviewSrcCache, previewCacheKey(path));
    if (cached !== undefined) return cached;
    try { return (await loadHistoryMedia(path, "card")).assetPath; }
    catch (reason) { error(`Failed to load image preview: ${reason}`); return ""; }
}

async function loadHistoryImageMetadata(path: string): Promise<HistoryImageMetadata> {
    const cached = cachedValue(historyImageMetadataCache, path);
    return cached ?? (await loadHistoryMedia(path, "card")).metadata;
}

function formatByteSize(bytes: number | undefined): string {
    if (!bytes || bytes <= 0) return "";
    const units = ["B", "KB", "MB", "GB"];
    let value = bytes;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
        value /= 1024;
        unit += 1;
    }
    return `${value >= 10 || unit === 0 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

function naturalSizeFromMetadata(metadata: HistoryImageMetadata | undefined) {
    return metadata && metadata.width > 0 && metadata.height > 0
        ? { width: metadata.width, height: metadata.height }
        : null;
}

function searchTerms(query: string): string[] {
    const value = query.trim();
    if (!value) return [];
    const terms = value.includes(" ")
        ? value.split(/\s+/)
        : [value];
    return Array.from(new Set(terms.filter(Boolean)))
        .sort((a, b) => b.length - a.length)
        .slice(0, 8);
}

function highlightRegex(query: string): RegExp | null {
    const terms = searchTerms(query);
    if (terms.length === 0) return null;
    const escaped = terms.map(term => term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
    return new RegExp(`(${escaped.join("|")})`, "gi");
}

function HighlightedText({ text, query }: { text: string; query: string }) {
    const regex = highlightRegex(query);
    if (!regex) return <>{text}</>;
    const parts = text.split(regex);
    return (
        <>
            {parts.map((part, index) => (
                (() => {
                    regex.lastIndex = 0;
                    return regex.test(part);
                })()
                    ? <mark className={classes(styles, "search-highlight")} key={`${part}-${index}`}>{part}</mark>
                    : <React.Fragment key={`${part}-${index}`}>{part}</React.Fragment>
            ))}
        </>
    );
}

function highlightRichHtml(html: string, query: string): string {
    const regex = highlightRegex(query);
    if (!regex || !html.trim()) return html;
    const document = new DOMParser().parseFromString(`<div>${html}</div>`, "text/html");
    const root = document.body.firstElementChild;
    if (!root) return html;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const nodes: Text[] = [];
    let current = walker.nextNode();
    while (current) {
        if (current.textContent?.trim()) nodes.push(current as Text);
        current = walker.nextNode();
    }
    nodes.forEach(node => {
        const text = node.textContent || "";
        regex.lastIndex = 0;
        if (!regex.test(text)) return;
        regex.lastIndex = 0;
        const fragment = document.createDocumentFragment();
        text.split(regex).forEach(part => {
            if (!part) return;
            regex.lastIndex = 0;
            if (regex.test(part)) {
                const mark = document.createElement("mark");
                mark.className = styles["search-highlight"];
                mark.textContent = part;
                fragment.appendChild(mark);
            } else {
                fragment.appendChild(document.createTextNode(part));
            }
        });
        node.replaceWith(fragment);
    });
    return root.innerHTML;
}

function AutoScrollPreview({
    active,
    className,
    html,
    children,
}: {
    active: boolean;
    className: string;
    html?: string;
    children?: React.ReactNode;
}) {
    const ref = useRichPreviewCanvas(html);
    const reducedMotion = useReducedMotion();

    useEffect(() => {
        const element = ref.current;
        if (!element) return;

        if (html !== undefined) {
            element.setAttribute("inert", "");
        }

        let frame = 0;
        let timeout = 0;
        let cancelled = false;
        const cleanup = () => {
            cancelled = true;
            window.cancelAnimationFrame(frame);
            window.clearTimeout(timeout);
            if (html !== undefined) {
                element.removeAttribute("inert");
            }
        };

        if (!active || reducedMotion) {
            element.scrollTo({ top: 0, behavior: reducedMotion ? "auto" : "smooth" });
            return cleanup;
        }

        const maxScroll = element.scrollHeight - element.clientHeight;
        const timing = motionTokens.cardPreview;
        if (maxScroll <= timing.overflowThreshold) return cleanup;

        const start = () => {
            const startTime = performance.now();
            const duration = Math.min(timing.maxDuration, Math.max(timing.minDuration, maxScroll * timing.secondsPerDip)) * 1000;
            const animate = (now: number) => {
                if (cancelled) return;
                const progress = Math.min(1, (now - startTime) / duration);
                element.scrollTop = maxScroll * progress;
                if (progress < 1) {
                    frame = window.requestAnimationFrame(animate);
                } else {
                    timeout = window.setTimeout(() => {
                        if (cancelled) return;
                        element.scrollTo({ top: 0, behavior: "smooth" });
                        timeout = window.setTimeout(() => {
                            if (!cancelled) start();
                        }, timing.restartPause * 1000);
                    }, timing.bottomPause * 1000);
                }
            };
            frame = window.requestAnimationFrame(animate);
        };

        timeout = window.setTimeout(start, timing.delay * 1000);
        return cleanup;
    }, [active, html, children, reducedMotion]);

    if (html !== undefined) {
        return <div ref={ref} className={className} dangerouslySetInnerHTML={{ __html: html }} />;
    }
    return <div ref={ref} className={className}>{children}</div>;
}

export function ImagePreview({
    item,
    active,
    t,
    onGifFormatChange,
}: {
    item: Item;
    active: boolean;
    t: TFunction;
    onGifFormatChange: (isGif: boolean) => void;
}) {
    const sourcePath = item.getContent();
    const pixelWidth = useCardPreviewPixelWidth();
    const previewPath = item.getPreviewContent() || sourcePath;
    const stableIdentity = `${item.getHash()}\u0000${sourcePath}\u0000${previewPath}`;
    const initialMetadata = cachedValue(historyImageMetadataCache, sourcePath);
    const [naturalSize, setNaturalSize] = useState<{ width: number, height: number } | null>(null);
    const [stageSize, setStageSize] = useState<{ width: number, height: number }>({ width: 0, height: 0 });
    const [imageSrc, setImageSrc] = useState(() => cachedValue(historyPreviewSrcCache, previewCacheKey(previewPath)) || "");
    // 每次应用新加载或恢复结果时递增尝试序号，确保恢复返回相同 URL 时也会卸载旧坏 <img> 并重新挂载触发加载。
    const [imageAttempt, setImageAttempt] = useState(0);
    const [previewLimited, setPreviewLimited] = useState(isMetadataPlaceholder(initialMetadata));
    const [staticPosterOnly, setStaticPosterOnly] = useState(isStaticPosterOnly(initialMetadata));
    const [imageMetadata, setImageMetadata] = useState<HistoryImageMetadata | undefined>(initialMetadata);
    const [loadFailed, setLoadFailed] = useState(false);
    const [isVisible, setIsVisible] = useState(false);
    const stageRef = useRef<HTMLDivElement>(null);
    // 仅追踪当前卡片是否已因 <img> onError 触发过一次自动刷新恢复，避免损坏新图再次出错时无限重试或常驻坏图。
    const autoRecoveredRef = useRef(false);
    const stableIdentityRef = useRef(stableIdentity);
    const requestGenerationRef = useRef(0);
    stableIdentityRef.current = stableIdentity;
    const width = naturalSize?.width || 0;
    const height = naturalSize?.height || 0;
    const stageWidth = stageSize.width;
    const stageHeight = stageSize.height;
    const smallImage = width > 0 && height > 0 && width < 100 && height < 100;
    const realSizeImage = width >= 100 && height >= 100 && width <= stageWidth && height <= stageHeight;
    const imageStyle: React.CSSProperties = realSizeImage
        ? { width: `${width}px`, height: `${height}px` }
        : smallImage
            ? { width: `${width}px`, height: `${height}px` }
            : { maxWidth: '100%', maxHeight: '100%' };

    useEffect(() => {
        const stage = stageRef.current;
        if (!stage) return;

        const updateStageSize = () => {
            const next = {
                width: stage.clientWidth,
                height: stage.clientHeight,
            };
            setStageSize(previous => previous.width === next.width && previous.height === next.height ? previous : next);
        };
        updateStageSize();

        const resizeObserver = new ResizeObserver(updateStageSize);
        resizeObserver.observe(stage);
        return () => resizeObserver.disconnect();
    }, []);

    useEffect(() => {
        const stage = stageRef.current;
        if (!stage) return;

        const observer = new IntersectionObserver(([entry]) => {
            setIsVisible(entry.isIntersecting);
        }, {
            root: stage.closest(`.${styles["cards-container"]}`),
            rootMargin: '0px 420px',
            threshold: 0.25,
        });
        observer.observe(stage);
        return () => observer.disconnect();
    }, [stableIdentity]);

    useEffect(() => {
        const cachedMetadata = cachedValue(historyImageMetadataCache, sourcePath);
        setImageSrc(cachedValue(historyPreviewSrcCache, previewCacheKey(previewPath)) || "");
        setNaturalSize(naturalSizeFromMetadata(cachedMetadata));
        setImageMetadata(cachedMetadata);
        setPreviewLimited(isMetadataPlaceholder(cachedMetadata));
        setStaticPosterOnly(isStaticPosterOnly(cachedMetadata));
        setLoadFailed(false);
        // 严禁凭文件后缀 .gif 猜测亮标，仅在后端元数据明确证实为真多帧动图时展示 GIF 角标。
        onGifFormatChange(cachedMetadata?.isAnimatedGif === true);
    }, [stableIdentity, sourcePath, previewPath, onGifFormatChange]);

    useEffect(() => {
        autoRecoveredRef.current = false;
        requestGenerationRef.current += 1;
    }, [stableIdentity]);

    useEffect(() => {
        if (!isVisible) return;

        let cancelled = false;
        let timeout = 0;
        if (!sourcePath) {
            setImageSrc("");
            setLoadFailed(true);
            return;
        }
        const identity = stableIdentity;
        const requestId = ++requestGenerationRef.current;
        const isCurrentRequest = () =>
            !cancelled && stableIdentityRef.current === identity && requestGenerationRef.current === requestId;

        const applyLoadedResource = (resource: MediaResource) => {
            if (!isCurrentRequest()) return;
            const metadata = resource.metadata;
            const limited = isMetadataPlaceholder(metadata);
            onGifFormatChange(metadata?.isAnimatedGif === true);
            setImageMetadata(metadata);
            setNaturalSize(naturalSizeFromMetadata(metadata));
            setStaticPosterOnly(isStaticPosterOnly(metadata));
            if (limited) {
                setPreviewLimited(true);
                setLoadFailed(false);
                setImageSrc("");
                return;
            }
            setPreviewLimited(false);
            if (resource.assetPath) {
                setLoadFailed(false);
                setImageSrc(resource.assetPath);
                setImageAttempt(attempt => attempt + 1);
            } else {
                setImageSrc("");
                setLoadFailed(true);
            }
        };

        const resolveMediaResource = async (
            targetPath: string,
            intent: "card" | "animated",
            fallbackMetadata: HistoryImageMetadata,
        ): Promise<MediaResource> => {
            const cachedSrc = intent === "card"
                ? cachedValue(historyPreviewSrcCache, previewCacheKey(targetPath))
                : cachedValue(historyOriginalSrcCache, targetPath);
            if (cachedSrc !== undefined) {
                const cachedMeta = cachedValue(historyImageMetadataCache, targetPath) ?? fallbackMetadata;
                return { assetPath: cachedSrc, metadata: cachedMeta };
            }
            return loadHistoryMedia(targetPath, intent);
        };

        const load = (metadata: HistoryImageMetadata) => {
            if (isMetadataPlaceholder(metadata)) return;
            // 严格只降不升消费后端 previewTier：仅 Level 0（autoPlayOnFocus）允许加载 animated，
            // Level 1（staticPosterOnly）与单帧 GIF 恒定走 card 静态首帧。
            const loadOriginal = active && allowsGifAutoplay(metadata);
            void resolveMediaResource(
                loadOriginal ? sourcePath : previewPath,
                loadOriginal ? "animated" : "card",
                metadata,
            )
                .then(applyLoadedResource)
                .catch(reason => {
                    error(`Failed to load image preview: ${reason}`);
                    if (!isCurrentRequest()) return;
                    setPreviewLimited(false);
                    setStaticPosterOnly(false);
                    setImageSrc("");
                    setLoadFailed(true);
                });
        };

        const loadWithMetadata = (metadata: HistoryImageMetadata) => {
            if (!isCurrentRequest()) return;
            const isAnimatedGif = metadata.isAnimatedGif === true;
            onGifFormatChange(isAnimatedGif);
            setImageMetadata(metadata);
            setPreviewLimited(isMetadataPlaceholder(metadata));
            setStaticPosterOnly(isStaticPosterOnly(metadata));
            if (isMetadataPlaceholder(metadata)) {
                setLoadFailed(false);
                setImageSrc("");
                return;
            }
            if (active) {
                timeout = window.setTimeout(() => load(metadata), ACTIVE_IMAGE_LOAD_DELAY_MS);
            } else {
                load(metadata);
            }
        };

        void loadHistoryImageMetadata(sourcePath)
            .then(metadata => {
                if (!isCurrentRequest()) return;
                setNaturalSize(naturalSizeFromMetadata(metadata));
                loadWithMetadata(metadata);
            })
            .catch(reason => {
                error(`Failed to load image metadata: ${reason}`);
                if (!isCurrentRequest()) return;
                setPreviewLimited(false);
                setImageSrc("");
                setLoadFailed(true);
            });

        return () => {
            cancelled = true;
            window.clearTimeout(timeout);
        };
    }, [stableIdentity, sourcePath, previewPath, isVisible, active, onGifFormatChange, pixelWidth]);

    const recoverImageSource = (manualRetry = false) => {
        if (!sourcePath || previewLimited) return;
        if (manualRetry) {
            autoRecoveredRef.current = false;
            setLoadFailed(false);
        }
        const identity = stableIdentity;
        const requestId = ++requestGenerationRef.current;
        historyPreviewSrcCache.delete(previewCacheKey(previewPath));
        historyOriginalSrcCache.delete(sourcePath);
        historyImageMetadataCache.delete(sourcePath);
        void loadHistoryMedia(sourcePath, "card", true)
            .then(resource => {
                // 校验卡片身份与请求代际，防止过期恢复回调覆盖已切换的新卡片。
                if (stableIdentityRef.current !== identity || requestGenerationRef.current !== requestId) return;
                onGifFormatChange(resource.metadata.isAnimatedGif === true);
                setImageMetadata(resource.metadata);
                setNaturalSize(naturalSizeFromMetadata(resource.metadata));
                setStaticPosterOnly(isStaticPosterOnly(resource.metadata));
                if (isMetadataPlaceholder(resource.metadata)) {
                    setPreviewLimited(true);
                    setLoadFailed(false);
                    setImageSrc("");
                    return;
                }
                setPreviewLimited(false);
                if (resource.assetPath) {
                    setLoadFailed(false);
                    setImageSrc(resource.assetPath);
                    setImageAttempt(attempt => attempt + 1);
                } else {
                    setImageSrc("");
                    setLoadFailed(true);
                }
            })
            .catch(e => {
                error(`Failed to recover history image preview: ${e}`);
                if (stableIdentityRef.current !== identity || requestGenerationRef.current !== requestId) return;
                setPreviewLimited(false);
                setImageSrc("");
                setLoadFailed(true);
            });
    };

    const handleImageError = () => {
        if (!sourcePath || previewLimited) return;
        if (!autoRecoveredRef.current) {
            autoRecoveredRef.current = true;
            recoverImageSource(false);
            return;
        }
        // 自动刷新恢复出的新图再次加载失败时，立即卸载损坏的 <img> 并切入可重试失败占位。
        requestGenerationRef.current += 1;
        setImageSrc("");
        setLoadFailed(true);
    };

    return (
        <div className={classes(styles, "image-preview")}>
            <div className={classes(styles, "image-preview-stage")} ref={stageRef}>
                {imageSrc && (
                    <HistoryMediaImage
                        key={`${stableIdentity}:${imageAttempt}`}
                        src={imageSrc}
                        alt=""
                        draggable={false}
                        decoding="async"
                        className={classes(styles, "image-preview-img transparency-grid")}
                        style={imageStyle}
                        onError={handleImageError}
                    />
                )}
                {previewLimited && (
                    <div
                        className={classes(styles, "image-preview-limited")}
                        data-image-preview-limited="true"
                        data-image-preview-tier="metadataPlaceholderOnly"
                        data-degrade-reason={imageMetadata?.degradeReason || "none"}
                    >
                        <WarningAmberOutlinedIcon />
                        <span>{t("clipboard.largeImagePreview")}</span>
                        {buildPlaceholderSummary(imageMetadata, naturalSize, t) && (
                            <small>{buildPlaceholderSummary(imageMetadata, naturalSize, t)}</small>
                        )}
                    </div>
                )}
                {!previewLimited && loadFailed && !imageSrc && (
                    <div className={classes(styles, "image-preview-limited")} data-image-preview-failed="true">
                        <WarningAmberOutlinedIcon />
                        <span>{t("clipboard.previewItemFailed", { error: "" }).trim()}</span>
                        <Button
                            size="small"
                            variant="text"
                            onMouseDown={(event) => event.stopPropagation()}
                            onDoubleClick={(event) => event.stopPropagation()}
                            onClick={(event) => {
                                event.stopPropagation();
                                recoverImageSource(true);
                            }}
                        >
                            {t("common.retry")}
                        </Button>
                    </div>
                )}
                {!previewLimited && (naturalSize || staticPosterOnly) && (
                    <div
                        className={classes(styles, "image-resolution preview-metadata")}
                        data-image-preview-tier={staticPosterOnly ? "staticPosterOnly" : (imageMetadata?.previewTier || "staticImage")}
                    >
                        {[
                            naturalSize ? `${naturalSize.width} x ${naturalSize.height}` : "",
                            staticPosterOnly ? t("clipboard.stillPreview") : "",
                        ].filter(Boolean).join(" · ")}
                    </div>
                )}
            </div>
            {item.getTextContent() && (
                <div className={classes(styles, "mixed-content-badge")}>{t("clipboard.mixedText")}</div>
            )}
        </div>
    );
}

function FilePreview({
    item,
    refreshKey,
    searchQuery,
    t,
    onGifFormatChange,
}: {
    item: Item;
    refreshKey: number;
    searchQuery: string;
    t: TFunction;
    onGifFormatChange: (isGif: boolean) => void;
}) {
    const pixelWidth = useCardPreviewPixelWidth();
    const [previewInfo, setPreviewInfo] = useState<FilePreviewInfo | null>(null);
    const [isVisible, setIsVisible] = useState(false);
    const [imageSize, setImageSize] = useState<{ width: number, height: number } | null>(null);
    const [previewSrc, setPreviewSrc] = useState("");
    const [imageAttempt, setImageAttempt] = useState(0);
    const [previewLimited, setPreviewLimited] = useState(false);
    const [loadFailed, setLoadFailed] = useState(false);
    const [staticPosterOnly, setStaticPosterOnly] = useState(false);
    const [fileMediaMetadata, setFileMediaMetadata] = useState<HistoryImageMetadata | undefined>(undefined);
    const previewRef = useRef<HTMLDivElement>(null);
    const autoRecoveredRef = useRef(false);
    const requestGenerationRef = useRef(0);
    const fallbackPaths = parseFilePaths(item.getContent());
    const firstPath = previewInfo?.display_path || fallbackPaths[0] || item.getContent();
    const fileName = firstPath.split(/[\\/]/).filter(Boolean).pop() || "";
    const dotIndex = fileName.lastIndexOf(".");
    const extension = previewInfo?.extension || (
        dotIndex > 0 && dotIndex < fileName.length - 1
            ? fileName.slice(dotIndex + 1).toUpperCase()
            : "FILE"
    );
    const isImageFile = isSingleImageFileItem(item);
    const isMultiple = previewInfo?.kind === "multiple" || fallbackPaths.length > 1;
    const isInvalid = previewInfo ? !previewInfo.exists : false;
    const isMissingImageFile = isInvalid && isImageFile && !isMultiple;
    const displayedImageSize = previewInfo?.image_width && previewInfo?.image_height
        ? { width: previewInfo.image_width, height: previewInfo.image_height }
        : imageSize;
    const effectiveMetadata: HistoryImageMetadata | undefined = fileMediaMetadata ?? (
        isMissingImageFile
            ? {
                width: 0,
                height: 0,
                isGif: extension.toLowerCase() === "gif",
                isAnimatedGif: false,
                previewTier: "metadataPlaceholderOnly",
                degradeReason: "sourceMissing",
                previewLimited: true,
                animationLimited: true,
            }
            : undefined
    );
    const effectivePreviewLimited = previewLimited || isMissingImageFile;

    useEffect(() => {
        const element = previewRef.current;
        if (!element) return;

        const observer = new IntersectionObserver(([entry]) => {
            setIsVisible(entry.isIntersecting);
        }, {
            root: element.closest(`.${styles["cards-container"]}`),
            threshold: 0.35,
        });
        observer.observe(element);
        return () => observer.disconnect();
    }, [item.getHash()]);

    useEffect(() => {
        if (!isVisible) return;

        let cancelled = false;
        void invoke<FilePreviewInfo>("file_preview_info", { content: item.getContent() })
            .then(info => {
                if (!cancelled) setPreviewInfo(info);
            })
            .catch(e => {
                error(`Failed to load file preview info: ${e}`);
                if (!cancelled) {
                    setPreviewInfo({
                        kind: fallbackPaths.length > 1 ? "multiple" : "single-icon",
                        paths: fallbackPaths,
                        exists: true,
                        missing_paths: [],
                        display_path: firstPath,
                        secondary_text: fallbackPaths.length > 1 ? t("clipboard.multipleFiles") : "",
                        extension,
                        preview_path: "",
                        contains_directories: false,
                        image_width: null,
                        image_height: null,
                    });
                }
            });

        return () => {
            cancelled = true;
        };
    }, [item.getHash(), isVisible, refreshKey]);

    useEffect(() => {
        onGifFormatChange(false);
        autoRecoveredRef.current = false;
        requestGenerationRef.current += 1;
    }, [item.getHash(), onGifFormatChange]);

    useEffect(() => {
        setImageSize(null);
        setPreviewSrc("");
        let cancelled = false;
        autoRecoveredRef.current = false;
        setPreviewLimited(false);
        setLoadFailed(false);
        setStaticPosterOnly(false);
        setFileMediaMetadata(undefined);
        const requestId = ++requestGenerationRef.current;
        if (previewInfo?.preview_path && previewInfo.exists) {
            // PR-2：统一消费后端 MediaIntent::Card 静态首帧与 previewTier 契约（禁止无条件 animated + refresh=true）。
            void loadHistoryMedia(previewInfo.preview_path, "card", refreshKey > 0)
                .then(resource => {
                    if (cancelled || requestGenerationRef.current !== requestId) return;
                    const limited = isMetadataPlaceholder(resource.metadata);
                    // 严格依据后端真动图元数据回调 GIF 角标，绝不凭文件后缀猜测。
                    onGifFormatChange(resource.metadata.isAnimatedGif === true);
                    setFileMediaMetadata(resource.metadata);
                    setPreviewLimited(limited);
                    setStaticPosterOnly(isStaticPosterOnly(resource.metadata));
                    setImageSize(naturalSizeFromMetadata(resource.metadata));
                    if (limited) {
                        setPreviewSrc("");
                        setLoadFailed(false);
                    } else if (resource.assetPath) {
                        setPreviewSrc(resource.assetPath);
                        setImageAttempt(attempt => attempt + 1);
                        setLoadFailed(false);
                    } else {
                        setPreviewSrc("");
                        setLoadFailed(true);
                    }
                })
                .catch(reason => {
                    error(`Failed to load file image preview: ${reason}`);
                    if (cancelled || requestGenerationRef.current !== requestId) return;
                    onGifFormatChange(false);
                    setPreviewSrc("");
                    setPreviewLimited(false);
                    setStaticPosterOnly(false);
                    setLoadFailed(true);
                });
        } else {
            onGifFormatChange(false);
        }
        return () => {
            cancelled = true;
        };
    }, [item.getHash(), previewInfo?.preview_path, refreshKey, pixelWidth, onGifFormatChange]);

    const recoverFileImageSource = (manualRetry = false) => {
        const targetPath = previewInfo?.preview_path;
        if (!targetPath || effectivePreviewLimited) return;
        if (manualRetry) {
            autoRecoveredRef.current = false;
            setLoadFailed(false);
        }
        const requestId = ++requestGenerationRef.current;
        historyPreviewSrcCache.delete(previewCacheKey(targetPath));
        historyOriginalSrcCache.delete(targetPath);
        historyImageMetadataCache.delete(targetPath);
        void loadHistoryMedia(targetPath, "card", true)
            .then(resource => {
                if (requestGenerationRef.current !== requestId) return;
                const limited = isMetadataPlaceholder(resource.metadata);
                onGifFormatChange(resource.metadata.isAnimatedGif === true);
                setFileMediaMetadata(resource.metadata);
                setImageSize(naturalSizeFromMetadata(resource.metadata));
                setStaticPosterOnly(isStaticPosterOnly(resource.metadata));
                if (limited) {
                    setPreviewLimited(true);
                    setLoadFailed(false);
                    setPreviewSrc("");
                    return;
                }
                setPreviewLimited(false);
                if (resource.assetPath) {
                    setLoadFailed(false);
                    setPreviewSrc(resource.assetPath);
                    setImageAttempt(attempt => attempt + 1);
                } else {
                    setPreviewSrc("");
                    setLoadFailed(true);
                }
            })
            .catch(reason => {
                error(`Failed to recover file image preview: ${reason}`);
                if (requestGenerationRef.current !== requestId) return;
                setPreviewLimited(false);
                setPreviewSrc("");
                setLoadFailed(true);
            });
    };

    const handleFileImageError = () => {
        if (!previewInfo?.preview_path || effectivePreviewLimited) return;
        if (!autoRecoveredRef.current) {
            autoRecoveredRef.current = true;
            recoverFileImageSource(false);
            return;
        }
        // 恢复后再次出错时立即卸载坏 <img> 并切入可重试失败占位，杜绝残留坏图。
        requestGenerationRef.current += 1;
        setPreviewSrc("");
        setLoadFailed(true);
    };

    return (
        <div className={classes(styles, `file-preview ${isInvalid ? 'invalid' : ''}`)} ref={previewRef}>
            <div className={classes(styles, `file-preview-stage ${isImageFile ? 'image-file-stage' : ''}`)}>
                {effectivePreviewLimited ? (
                    <div
                        className={classes(styles, "image-preview-limited")}
                        data-image-preview-limited="true"
                        data-image-preview-tier="metadataPlaceholderOnly"
                        data-degrade-reason={effectiveMetadata?.degradeReason || "none"}
                    >
                        <WarningAmberOutlinedIcon />
                        <span>{fileName || t("clipboard.largeImagePreview")}</span>
                        {buildPlaceholderSummary(effectiveMetadata, displayedImageSize, t) && (
                            <small>{buildPlaceholderSummary(effectiveMetadata, displayedImageSize, t)}</small>
                        )}
                    </div>
                ) : loadFailed && !previewSrc && previewInfo?.kind === "single-preview" ? (
                    <div
                        className={classes(styles, "image-preview-limited")}
                        data-image-preview-failed="true"
                        data-file-preview-failed="true"
                    >
                        <WarningAmberOutlinedIcon />
                        <span>{t("clipboard.previewItemFailed", { error: "" }).trim()}</span>
                        <Button
                            size="small"
                            variant="text"
                            onMouseDown={(event) => event.stopPropagation()}
                            onDoubleClick={(event) => event.stopPropagation()}
                            onClick={(event) => {
                                event.stopPropagation();
                                recoverFileImageSource(true);
                            }}
                        >
                            {t("common.retry")}
                        </Button>
                    </div>
                ) : previewInfo?.kind === "single-preview" && previewInfo.preview_path && previewSrc ? (
                    <>
                        <HistoryMediaImage
                            key={`${previewSrc}:${imageAttempt}`}
                            className={classes(styles, `file-preview-image ${isImageFile ? 'transparency-grid' : ''}`)}
                            src={previewSrc}
                            draggable={false}
                            alt=""
                            onLoad={(event) => {
                                setImageSize({
                                    width: event.currentTarget.naturalWidth,
                                    height: event.currentTarget.naturalHeight,
                                });
                            }}
                            onError={handleFileImageError}
                        />
                        {(displayedImageSize || staticPosterOnly) && (
                            <div
                                className={classes(styles, "image-resolution file-image-resolution preview-metadata")}
                                data-image-preview-tier={staticPosterOnly ? "staticPosterOnly" : (fileMediaMetadata?.previewTier || "staticImage")}
                            >
                                {[
                                    displayedImageSize ? `${displayedImageSize.width} x ${displayedImageSize.height}` : "",
                                    staticPosterOnly ? t("clipboard.stillPreview") : "",
                                ].filter(Boolean).join(" · ")}
                            </div>
                        )}
                    </>
                ) : (
                    <FileTypePresentation
                        path={firstPath}
                        extension={extension}
                        kind={previewInfo?.kind || (isMultiple ? "multiple" : "single-icon")}
                        containsDirectories={previewInfo?.contains_directories}
                        multipleLabel={t("clipboard.fileCount", {
                            count: previewInfo?.paths.length || fallbackPaths.length,
                        })}
                        variant="card"
                    />
                )}
                {isInvalid && (
                    <div className={classes(styles, "file-invalid-badge")}>
                        <WarningAmberOutlinedIcon />
                    </div>
                )}
            </div>
            <div className={classes(styles, "file-paths")}>
                <div className={classes(styles, "file-path-line")} title={firstPath}>
                    <HighlightedText text={compactPath(firstPath)} query={searchQuery} />
                </div>
                {isMultiple && (
                    <div className={classes(styles, "file-path-line secondary")}>
                        <HighlightedText text={previewInfo?.secondary_text || t("clipboard.multipleFiles")} query={searchQuery} />
                    </div>
                )}
            </div>
        </div>
    );
}

function linkHost(url: string): string {
    try {
        return new URL(url).host || url;
    } catch {
        return url;
    }
}

function LinkPreview({
    item,
    searchQuery,
    linkAutoPreview = true,
}: {
    item: Item;
    searchQuery: string;
    linkAutoPreview?: boolean;
}) {
    const pixelWidth = useCardPreviewPixelWidth();
    const { url, imagePath, title, imageKind } = parseLinkContent(item.getContent());
    const [imageFailed, setImageFailed] = useState(false);
    const [imageSrc, setImageSrc] = useState("");
    const [imageNaturalSize, setImageNaturalSize] = useState<{ width: number; height: number } | null>(null);
    const showImage = linkAutoPreview && Boolean(imagePath) && Boolean(imageSrc) && !imageFailed;
    const displayTitle = title || linkHost(url);
    const isSmallImage = imageKind === "icon"
        || Boolean(imageNaturalSize && Math.max(imageNaturalSize.width, imageNaturalSize.height) <= 96);

    useEffect(() => {
        setImageFailed(false);
        setImageNaturalSize(null);
        let cancelled = false;
        setImageSrc("");
        if (linkAutoPreview && imagePath) {
            loadHistoryPreviewSrc(imagePath)
                .then(src => {
                    if (!cancelled) setImageSrc(src);
                });
        }
        return () => {
            cancelled = true;
        };
    }, [item.getHash(), imagePath, linkAutoPreview, pixelWidth]);

    return (
        <div className={classes(styles, `link-preview ${linkAutoPreview ? "" : "compact"}`)}>
            {linkAutoPreview && (
                <div className={classes(styles, `link-preview-media ${showImage ? '' : 'fallback'} ${isSmallImage ? 'icon' : ''}`)}>
                    {showImage ? (
                        <HistoryMediaImage
                            src={imageSrc}
                            alt=""
                            draggable={false}
                            onLoad={event => {
                                const image = event.currentTarget;
                                setImageNaturalSize({
                                    width: image.naturalWidth,
                                    height: image.naturalHeight,
                                });
                            }}
                            onError={() => setImageFailed(true)}
                        />
                    ) : (
                        <LinkOutlinedIcon />
                    )}
                </div>
            )}
            <div className={classes(styles, "link-preview-text")}>
                <div className={classes(styles, "link-preview-title")} title={displayTitle}>
                    <HighlightedText text={displayTitle} query={searchQuery} />
                </div>
                <div className={classes(styles, "link-preview-url")} title={url}>
                    <HighlightedText text={url} query={searchQuery} />
                </div>
            </div>
        </div>
    );
}

function RichTextPreview({ item, active, searchQuery }: { item: Item; active: boolean; searchQuery: string }) {
    const [loaded, setLoaded] = useState<{ hash: string; render: RichRenderPayload } | null>(null);
    useEffect(() => {
        if (!item.isHistoryRecord() || item.getRichRender()) return;
        let current = true;
        void invoke<RichRenderPayload>("read_history_rich_render", { hash: item.getHash() })
            .then(render => { if (current) setLoaded({ hash: item.getHash(), render }); })
            .catch(() => { if (current) setLoaded(null); });
        return () => { current = false; };
    }, [item]);
    const render = item.getRichRender() ?? (loaded?.hash === item.getHash() ? loaded.render : undefined);
    const html = item.isHistoryRecord()
        ? sanitizeRichHtml(render?.html ?? "", 160, false, richResourceUrls(render?.resources ?? []))
        : sanitizeRichHtml(item.getRichHtml());
    if (!richHtmlHasVisibleContent(html)) {
        return (
            <AutoScrollPreview active={active} className={classes(styles, "card-preview-text")}>
                <HighlightedText text={item.getContent().trimStart()} query={searchQuery} />
            </AutoScrollPreview>
        );
    }
    return (
        <AutoScrollPreview
            active={active}
            className={classes(styles, "card-preview-rich")}
            html={highlightRichHtml(html, searchQuery)}
        />
    );
}

export default function ClipboardCardPreview({
    item,
    active,
    refreshKey,
    searchQuery,
    mediaPlaybackReady,
    linkAutoPreview = true,
    t,
    onGifFormatChange,
}: ClipboardCardPreviewProps) {
    if (item.getType() === ItemType.Image) {
        return (
            <ImagePreview
                item={item}
                active={active && mediaPlaybackReady}
                t={t}
                onGifFormatChange={onGifFormatChange}
            />
        );
    }
    if (item.getType() === ItemType.Color) {
        return (
            <div className={classes(styles, "card-preview-color")} style={{ background: item.getContent() }}>
                <span className={classes(styles, "color-value preview-metadata")}>
                    <HighlightedText text={item.getContent()} query={searchQuery} />
                </span>
            </div>
        );
    }
    if (item.getType() === ItemType.Link) {
        return <LinkPreview item={item} searchQuery={searchQuery} linkAutoPreview={linkAutoPreview} />;
    }
    if (item.getType() === ItemType.File) {
        return (
            <FilePreview
                item={item}
                refreshKey={refreshKey}
                searchQuery={searchQuery}
                t={t}
                onGifFormatChange={onGifFormatChange}
            />
        );
    }
    if (item.isRichText()) {
        return <RichTextPreview item={item} active={active} searchQuery={searchQuery} />;
    }
    return (
        <AutoScrollPreview active={active} className={classes(styles, "card-preview-text")}>
            <HighlightedText
                text={(item.getType() === ItemType.TextFile ? item.getPreviewContent() : item.getContent()).trimStart()}
                query={searchQuery}
            />
        </AutoScrollPreview>
    );
}
