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
const historyImageMetadataCache = new Map<string, HistoryImageMetadata>();
// 按路径维护单调失效版本号：refreshKey 强刷、降级换源或手动重试时原子递增，阻止旧在途回包污染共享缓存。
const pathCacheVersion = new Map<string, number>();

function getPathCacheVersion(path: string): number {
    return pathCacheVersion.get(path) ?? 0;
}

function invalidatePathCache(path: string) {
    if (!path) return;
    pathCacheVersion.set(path, getPathCacheVersion(path) + 1);
    historyImageMetadataCache.delete(path);
    for (const key of Array.from(historyPreviewSrcCache.keys())) {
        try {
            const parsed = JSON.parse(key) as [string, unknown];
            if (Array.isArray(parsed) && parsed[0] === path) {
                historyPreviewSrcCache.delete(key);
            }
        } catch {
            // 忽略非结构化键。
        }
    }
    for (const key of Array.from(mediaPending.keys())) {
        try {
            const parsed = JSON.parse(key) as [string, unknown];
            if (Array.isArray(parsed) && parsed[0] === path) {
                mediaPending.delete(key);
            }
        } catch {
            // 忽略非结构化键。
        }
    }
}

function useLiveReducedMotion(): boolean {
    const motionReduced = Boolean(useReducedMotion());
    const [mediaReduced, setMediaReduced] = useState(() =>
        typeof window !== "undefined" && typeof window.matchMedia === "function"
            ? window.matchMedia("(prefers-reduced-motion: reduce)").matches
            : false,
    );

    useEffect(() => {
        if (typeof window === "undefined" || typeof window.matchMedia !== "function") return;
        const mediaQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
        const sync = () => setMediaReduced(mediaQuery.matches);
        sync();
        if (typeof mediaQuery.addEventListener === "function") {
            mediaQuery.addEventListener("change", sync);
            return () => mediaQuery.removeEventListener("change", sync);
        }
        if (typeof mediaQuery.addListener === "function") {
            mediaQuery.addListener(sync);
            return () => mediaQuery.removeListener(sync);
        }
        return undefined;
    }, []);

    return motionReduced || mediaReduced;
}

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

type MediaResource = { assetPath: string; cardAssetPath?: string; metadata: HistoryImageMetadata };
const mediaPending = new Map<string, Promise<MediaResource>>();
let mediaGeneration = 0;

export function releaseHistoryMediaResources() {
    mediaGeneration += 1;
    historyPreviewSrcCache.clear();
    historyImageMetadataCache.clear();
    pathCacheVersion.clear();
    mediaPending.clear();
}

function previewCacheKey(path: string): string {
    return JSON.stringify([path, cardPixelWidth()]);
}

type TFunction = (key: string, params?: Record<string, string | number>) => string;

type ClipboardCardPreviewProps = {
    item: Item;
    active: boolean;
    // 全局单活跃 GIF 焦点播放许可（可选：未传时兼容独立单测按 active && mediaPlaybackReady 计算）。
    gifPlaybackActive?: boolean;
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

type MediaRequestSnapshot = {
    generation: number;
    pathVersion: number;
    width?: number;
};

function isSnapshotCurrent(path: string, snapshot: MediaRequestSnapshot): boolean {
    return snapshot.generation === mediaGeneration && snapshot.pathVersion === getPathCacheVersion(path);
}

function commitStaticMediaCache(path: string, resource: MediaResource, snapshot: MediaRequestSnapshot) {
    if (!path || !isSnapshotCurrent(path, snapshot)) return;
    const isPlaceholder = isMetadataPlaceholder(resource.metadata);
    // 非 L2 且静态资产为空串代表瞬态构建/写入失败，严禁将空串或失败态写入共享静态缓存。
    if (!resource.assetPath && !isPlaceholder) {
        invalidatePathCache(path);
        return;
    }
    rememberValue(historyImageMetadataCache, path, resource.metadata);
    if (snapshot.width !== undefined) {
        rememberValue(historyPreviewSrcCache, JSON.stringify([path, snapshot.width]), resource.assetPath);
    }
}

function commitMetadataCacheIfCurrent(
    path: string,
    metadata: HistoryImageMetadata,
    snapshot: MediaRequestSnapshot,
) {
    if (!path || !isSnapshotCurrent(path, snapshot)) return;
    rememberValue(historyImageMetadataCache, path, metadata);
}

function commitReconciledStaticCache(
    previewPath: string,
    sourcePath: string,
    cardAssetPath: string,
    metadata: HistoryImageMetadata,
    width: number | undefined,
) {
    // 同快照权威复核结果落地前先作废该路径旧版本，阻止任何更早发出的静态 card 在途回包反向覆盖。
    invalidatePathCache(previewPath);
    if (sourcePath && sourcePath !== previewPath) {
        invalidatePathCache(sourcePath);
    }
    // 显式空串代表新静态海报暂未落盘（瞬态失败）或受限占位，仅做缓存失效绝不向共享静态缓存写入空串命中。
    if (!cardAssetPath) return;
    const targetPath = previewPath || sourcePath;
    if (!targetPath) return;
    rememberValue(historyImageMetadataCache, targetPath, metadata);
    if (sourcePath && sourcePath !== targetPath) {
        rememberValue(historyImageMetadataCache, sourcePath, metadata);
    }
    if (width !== undefined) {
        rememberValue(historyPreviewSrcCache, JSON.stringify([targetPath, width]), cardAssetPath);
    }
}

// 统一媒体解析请求：
// - intent === "animated" 严禁命中前端内存缓存或共享 pending，必须每次直连 Rust 复核源字节真值；
// - 任何过期、失焦、卸载或被 refreshKey 取代的回包绝不自动写入共享缓存，交由调用方确认当前有效后提交。
function requestHistoryMedia(
    path: string,
    intent: "card" | "animated",
    refresh = false,
): { promise: Promise<MediaResource>; snapshot: MediaRequestSnapshot } {
    if (refresh) {
        invalidatePathCache(path);
    }
    const width = cardPixelWidth();
    const generation = mediaGeneration;
    const pathVersion = getPathCacheVersion(path);
    const snapshot: MediaRequestSnapshot = { generation, pathVersion, width };

    if (intent === "animated") {
        const promise = invoke<MediaResource>("resolve_history_media", {
            path,
            intent: "animated",
            refresh,
            cardPixelWidth: width,
        }).then(resource => ({
            ...resource,
            assetPath: resource.assetPath ? convertFileSrc(resource.assetPath) : "",
            cardAssetPath: typeof resource.cardAssetPath === "string"
                ? (resource.cardAssetPath ? convertFileSrc(resource.cardAssetPath) : "")
                : undefined,
        }));
        return { promise, snapshot };
    }

    const key = JSON.stringify([path, intent, refresh, width, generation, pathVersion]);
    const pending = mediaPending.get(key);
    if (pending) return { promise: pending, snapshot };
    const request = invoke<MediaResource>("resolve_history_media", {
        path,
        intent,
        refresh,
        ...(width ? { cardPixelWidth: width } : {}),
    })
        .then(resource => ({
            ...resource,
            assetPath: resource.assetPath ? convertFileSrc(resource.assetPath) : "",
        }))
        .finally(() => {
            if (mediaPending.get(key) === request) mediaPending.delete(key);
        });
    mediaPending.set(key, request);
    return { promise: request, snapshot };
}

async function loadHistoryPreviewSrc(path: string): Promise<string> {
    if (!path) return "";
    const cached = cachedValue(historyPreviewSrcCache, previewCacheKey(path));
    if (cached !== undefined) return cached;
    try {
        const { promise, snapshot } = requestHistoryMedia(path, "card");
        const resource = await promise;
        commitStaticMediaCache(path, resource, snapshot);
        return resource.assetPath;
    } catch (reason) {
        error(`Failed to load image preview: ${reason}`);
        return "";
    }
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
    gifPlaybackActive,
    refreshKey = 0,
    t,
    onGifFormatChange,
}: {
    item: Item;
    active: boolean;
    gifPlaybackActive?: boolean;
    refreshKey?: number;
    t: TFunction;
    onGifFormatChange: (isGif: boolean) => void;
}) {
    const reducedMotion = useLiveReducedMotion();
    const gifPlaybackAllowed = (gifPlaybackActive ?? active) && !reducedMotion;
    const sourcePath = item.getContent();
    const pixelWidth = useCardPreviewPixelWidth();
    const previewPath = item.getPreviewContent() || sourcePath;
    const stableIdentity = `${item.getHash()}\u0000${sourcePath}\u0000${previewPath}`;
    const initialMetadata = cachedValue(historyImageMetadataCache, sourcePath);
    const [naturalSize, setNaturalSize] = useState<{ width: number, height: number } | null>(null);
    const [stageSize, setStageSize] = useState<{ width: number, height: number }>({ width: 0, height: 0 });
    const [posterSrc, setPosterSrc] = useState(() => cachedValue(historyPreviewSrcCache, previewCacheKey(previewPath)) || "");
    const [animatedSrc, setAnimatedSrc] = useState("");
    // 每次应用新加载或恢复结果时递增尝试序号，确保恢复返回相同 URL 时也会卸载旧坏 <img> 并重新挂载触发加载。
    const [imageAttempt, setImageAttempt] = useState(0);
    const [previewLimited, setPreviewLimited] = useState(isMetadataPlaceholder(initialMetadata));
    const [staticPosterOnly, setStaticPosterOnly] = useState(isStaticPosterOnly(initialMetadata));
    const [imageMetadata, setImageMetadata] = useState<HistoryImageMetadata | undefined>(initialMetadata);
    const [loadFailed, setLoadFailed] = useState(false);
    // 当卡片尚无静态海报（如失败或手动重试在途）时切焦点，允许自愈补查一次静态海报并作废旧重试代际。
    const [missingPosterRetryEpoch, setMissingPosterRetryEpoch] = useState(0);
    const prevActiveRef = useRef(active);
    const prevRefreshKeyRef = useRef(refreshKey);
    // 预取观测（420px 缓冲区）：仅驱动静态首帧加载。
    const [isVisible, setIsVisible] = useState(false);
    // 真实可视区观测（rootMargin: 0px）：专职判定焦点动图播放资格，排除缓冲区外卡片。
    const [isInViewport, setIsInViewport] = useState(false);
    const stageRef = useRef<HTMLDivElement>(null);
    // 仅追踪当前卡片是否已因 <img> onError 触发过一次自动刷新恢复，避免损坏新图再次出错时无限重试或常驻坏图。
    const autoRecoveredRef = useRef(false);
    const stableIdentityRef = useRef(stableIdentity);
    const requestGenerationRef = useRef(0);
    const animatedGenerationRef = useRef(0);
    const onGifFormatChangeRef = useRef(onGifFormatChange);
    onGifFormatChangeRef.current = onGifFormatChange;
    stableIdentityRef.current = stableIdentity;
    const imageSrc = animatedSrc || posterSrc;
    const metadataAllowsAutoplay = allowsGifAutoplay(imageMetadata);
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
        const root = stage.closest(`.${styles["cards-container"]}`);

        // 420px 预取区仅用于静态首帧海报加载。
        const prefetchObserver = new IntersectionObserver(([entry]) => {
            setIsVisible(entry.isIntersecting);
        }, {
            root,
            rootMargin: '0px 420px',
            threshold: 0.25,
        });
        prefetchObserver.observe(stage);

        // 真实可见视口（0px 扩展）专职控制动图播放资格。
        const viewportObserver = new IntersectionObserver(([entry]) => {
            setIsInViewport(entry.isIntersecting);
        }, {
            root,
            rootMargin: '0px',
            threshold: 0.01,
        });
        viewportObserver.observe(stage);

        return () => {
            prefetchObserver.disconnect();
            viewportObserver.disconnect();
        };
    }, [stableIdentity]);

    useEffect(() => {
        const cachedMetadata = cachedValue(historyImageMetadataCache, sourcePath);
        setPosterSrc(cachedValue(historyPreviewSrcCache, previewCacheKey(previewPath)) || "");
        setAnimatedSrc("");
        setNaturalSize(naturalSizeFromMetadata(cachedMetadata));
        setImageMetadata(cachedMetadata);
        setPreviewLimited(isMetadataPlaceholder(cachedMetadata));
        setStaticPosterOnly(isStaticPosterOnly(cachedMetadata));
        setLoadFailed(false);
        // 严禁凭文件后缀 .gif 猜测亮标，仅在后端元数据明确证实为真多帧动图时展示 GIF 角标。
        onGifFormatChangeRef.current(cachedMetadata?.isAnimatedGif === true);
    }, [stableIdentity, sourcePath, previewPath]);

    useEffect(() => {
        autoRecoveredRef.current = false;
        requestGenerationRef.current += 1;
        animatedGenerationRef.current += 1;
    }, [stableIdentity]);

    useEffect(() => {
        if (prevActiveRef.current !== active) {
            prevActiveRef.current = active;
            if (isVisible && !posterSrc && !previewLimited) {
                setMissingPosterRetryEpoch(epoch => epoch + 1);
            }
        }
    }, [active, isVisible, posterSrc, previewLimited]);

    // 静态首帧独立 Effect：冷焦点同样 0ms 立即加载展示静态海报，绝不等待 140ms 动图防抖。
    // refreshKey 递增时同步作废旧路径缓存并强制回源，过期/卸载响应绝不污染共享缓存。
    useEffect(() => {
        const refreshTriggered = refreshKey > 0 && prevRefreshKeyRef.current !== refreshKey;
        prevRefreshKeyRef.current = refreshKey;
        if (refreshTriggered) {
            invalidatePathCache(sourcePath);
            if (previewPath !== sourcePath) invalidatePathCache(previewPath);
            animatedGenerationRef.current += 1;
            setAnimatedSrc("");
        }
        if (!isVisible) return;

        let cancelled = false;
        if (!sourcePath) {
            setPosterSrc("");
            setAnimatedSrc("");
            setLoadFailed(true);
            return;
        }
        const identity = stableIdentity;
        const requestId = ++requestGenerationRef.current;
        const isCurrentRequest = () =>
            !cancelled && stableIdentityRef.current === identity && requestGenerationRef.current === requestId;

        const applyStaticResource = (resource: MediaResource, snapshot: MediaRequestSnapshot | null) => {
            if (!isCurrentRequest()) return;
            if (snapshot) {
                commitStaticMediaCache(previewPath, resource, snapshot);
                if (sourcePath !== previewPath) {
                    commitMetadataCacheIfCurrent(sourcePath, resource.metadata, snapshot);
                }
            }
            const metadata = resource.metadata;
            const limited = isMetadataPlaceholder(metadata);
            onGifFormatChangeRef.current(metadata?.isAnimatedGif === true);
            setImageMetadata(metadata);
            setNaturalSize(naturalSizeFromMetadata(metadata));
            setStaticPosterOnly(isStaticPosterOnly(metadata));
            if (limited) {
                setPreviewLimited(true);
                setLoadFailed(false);
                setPosterSrc("");
                setAnimatedSrc("");
                return;
            }
            setPreviewLimited(false);
            if (resource.assetPath) {
                setLoadFailed(false);
                setPosterSrc(resource.assetPath);
                setImageAttempt(attempt => attempt + 1);
            } else {
                setPosterSrc("");
                setAnimatedSrc("");
                setLoadFailed(true);
            }
        };

        if (!refreshTriggered) {
            const cachedSrc = cachedValue(historyPreviewSrcCache, previewCacheKey(previewPath));
            const cachedMeta = cachedValue(historyImageMetadataCache, sourcePath);
            if (cachedSrc !== undefined && cachedMeta !== undefined) {
                applyStaticResource({ assetPath: cachedSrc, metadata: cachedMeta }, null);
                return () => {
                    cancelled = true;
                };
            }
        }

        const { promise, snapshot } = requestHistoryMedia(previewPath, "card", refreshTriggered);
        void promise
            .then(resource => applyStaticResource(resource, snapshot))
            .catch(reason => {
                error(`Failed to load image preview: ${reason}`);
                if (!isCurrentRequest()) return;
                setPreviewLimited(false);
                setStaticPosterOnly(false);
                setPosterSrc("");
                setAnimatedSrc("");
                setLoadFailed(true);
            });

        return () => {
            cancelled = true;
        };
    }, [stableIdentity, sourcePath, previewPath, isVisible, pixelWidth, missingPosterRetryEpoch, refreshKey]);

    // 按需焦点动图独立 Effect：仅在全局单活跃 + 真实视口内 + Level 0 + 非减弱动画下延迟 140ms 直连 Rust 复核 animated；
    // 失焦或触发阻断时 0ms 立即清定时器、递增代际并切回静态 posterSrc；绝不复用旧前端 animated 缓存。
    useEffect(() => {
        const animRequestId = ++animatedGenerationRef.current;
        if (!gifPlaybackAllowed || !isInViewport || !sourcePath || previewLimited || !metadataAllowsAutoplay) {
            setAnimatedSrc("");
            return;
        }
        let cancelled = false;
        const identity = stableIdentity;
        const isCurrentAnimated = () =>
            !cancelled && stableIdentityRef.current === identity && animatedGenerationRef.current === animRequestId;

        const timer = window.setTimeout(() => {
            if (!isCurrentAnimated()) return;
            const { promise, snapshot } = requestHistoryMedia(sourcePath, "animated", false);
            void promise
                .then(resource => {
                    if (!isCurrentAnimated() || !isSnapshotCurrent(sourcePath, snapshot)) return;
                    // 收到后端权威 animated 复核回包立即递增静态请求代际，彻底阻止更早发出的在途静帧逆序反盖 state 或共享缓存！
                    requestGenerationRef.current += 1;
                    const metadata = resource.metadata;
                    const hasReconciledCard = typeof resource.cardAssetPath === "string";
                    onGifFormatChangeRef.current(metadata?.isAnimatedGif === true);
                    setImageMetadata(metadata);
                    setNaturalSize(naturalSizeFromMetadata(metadata));
                    setStaticPosterOnly(isStaticPosterOnly(metadata));
                    if (isMetadataPlaceholder(metadata)) {
                        invalidatePathCache(previewPath);
                        if (sourcePath !== previewPath) invalidatePathCache(sourcePath);
                        setPreviewLimited(true);
                        setStaticPosterOnly(false);
                        setLoadFailed(false);
                        setPosterSrc("");
                        setAnimatedSrc("");
                        return;
                    }
                    setPreviewLimited(false);
                    if (hasReconciledCard) {
                        const reconciledPoster = resource.cardAssetPath ?? "";
                        if (!reconciledPoster) {
                            // 非 L2 但后端显式返回空 cardAssetPath：代表换源后新静态 PNG 写入瞬态失败；
                            // 立即失效旧缓存、撤下旧海报 A 并切入可重试失败态，严禁残留旧图或展示正常静态预览提示。
                            commitReconciledStaticCache(previewPath, sourcePath, "", metadata, snapshot.width);
                            setStaticPosterOnly(false);
                            setPosterSrc("");
                            setAnimatedSrc("");
                            setLoadFailed(true);
                            return;
                        }
                        commitReconciledStaticCache(previewPath, sourcePath, reconciledPoster, metadata, snapshot.width);
                        setLoadFailed(false);
                        setPosterSrc(reconciledPoster);
                    } else {
                        commitMetadataCacheIfCurrent(sourcePath, metadata, snapshot);
                    }
                    if (allowsGifAutoplay(metadata) && resource.assetPath) {
                        setAnimatedSrc(resource.assetPath);
                    } else {
                        // 源已降级为 L1/单帧等：优先直接采信同快照 cardAssetPath 刷新底图，严禁盲查旧热 Card 触发 L1→L0 循环。
                        setAnimatedSrc("");
                        if (!hasReconciledCard) {
                            invalidatePathCache(previewPath);
                            if (sourcePath !== previewPath) invalidatePathCache(sourcePath);
                            const cardReqId = ++requestGenerationRef.current;
                            const cardReq = requestHistoryMedia(previewPath, "card", true);
                            void cardReq.promise
                                .then(cardRes => {
                                    if (stableIdentityRef.current !== identity || requestGenerationRef.current !== cardReqId) return;
                                    commitStaticMediaCache(previewPath, cardRes, cardReq.snapshot);
                                    if (sourcePath !== previewPath) {
                                        commitMetadataCacheIfCurrent(sourcePath, cardRes.metadata, cardReq.snapshot);
                                    }
                                    setImageMetadata(cardRes.metadata);
                                    setNaturalSize(naturalSizeFromMetadata(cardRes.metadata));
                                    setStaticPosterOnly(isStaticPosterOnly(cardRes.metadata));
                                    if (isMetadataPlaceholder(cardRes.metadata)) {
                                        setPreviewLimited(true);
                                        setPosterSrc("");
                                    } else if (cardRes.assetPath) {
                                        setLoadFailed(false);
                                        setPosterSrc(cardRes.assetPath);
                                        setImageAttempt(attempt => attempt + 1);
                                    }
                                })
                                .catch(() => undefined);
                        }
                    }
                })
                .catch(reason => {
                    error(`Failed to load animated image preview: ${reason}`);
                    if (!isCurrentAnimated()) return;
                    // 动图加载失败静默保留底层静态首帧海报，绝不清空已展示的静态图。
                    setAnimatedSrc("");
                });
        }, ACTIVE_IMAGE_LOAD_DELAY_MS);

        return () => {
            cancelled = true;
            window.clearTimeout(timer);
            animatedGenerationRef.current += 1;
            setAnimatedSrc("");
        };
    }, [stableIdentity, sourcePath, previewPath, isInViewport, gifPlaybackAllowed, previewLimited, metadataAllowsAutoplay, refreshKey]);

    const recoverImageSource = (manualRetry = false) => {
        if (!sourcePath || previewLimited) return;
        if (manualRetry) {
            autoRecoveredRef.current = false;
            setLoadFailed(false);
        }
        const identity = stableIdentity;
        const requestId = ++requestGenerationRef.current;
        animatedGenerationRef.current += 1;
        setAnimatedSrc("");
        invalidatePathCache(previewPath);
        if (sourcePath !== previewPath) invalidatePathCache(sourcePath);
        const { promise, snapshot } = requestHistoryMedia(sourcePath, "card", true);
        void promise
            .then(resource => {
                // 校验卡片身份与请求代际，防止过期恢复回调覆盖已切换的新卡片或污染共享缓存。
                if (stableIdentityRef.current !== identity || requestGenerationRef.current !== requestId) return;
                commitStaticMediaCache(previewPath, resource, snapshot);
                if (sourcePath !== previewPath) {
                    commitStaticMediaCache(sourcePath, resource, snapshot);
                }
                onGifFormatChangeRef.current(resource.metadata.isAnimatedGif === true);
                setImageMetadata(resource.metadata);
                setNaturalSize(naturalSizeFromMetadata(resource.metadata));
                setStaticPosterOnly(isStaticPosterOnly(resource.metadata));
                if (isMetadataPlaceholder(resource.metadata)) {
                    setPreviewLimited(true);
                    setLoadFailed(false);
                    setPosterSrc("");
                    setAnimatedSrc("");
                    return;
                }
                setPreviewLimited(false);
                if (resource.assetPath) {
                    setLoadFailed(false);
                    setPosterSrc(resource.assetPath);
                    setImageAttempt(attempt => attempt + 1);
                } else {
                    setPosterSrc("");
                    setLoadFailed(true);
                }
            })
            .catch(e => {
                error(`Failed to recover history image preview: ${e}`);
                if (stableIdentityRef.current !== identity || requestGenerationRef.current !== requestId) return;
                setPreviewLimited(false);
                setPosterSrc("");
                setLoadFailed(true);
            });
    };

    const handleImageError = () => {
        if (!sourcePath || previewLimited) return;
        // 若正在播动图出错，先立即回落静态海报，避免把正常的静态海报一并销毁。
        if (animatedSrc && posterSrc) {
            animatedGenerationRef.current += 1;
            setAnimatedSrc("");
            return;
        }
        if (!autoRecoveredRef.current) {
            autoRecoveredRef.current = true;
            recoverImageSource(false);
            return;
        }
        // 自动刷新恢复出的新图再次加载失败时，立即卸载损坏的 <img> 并切入可重试失败占位。
        requestGenerationRef.current += 1;
        animatedGenerationRef.current += 1;
        setAnimatedSrc("");
        setPosterSrc("");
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
                {!previewLimited && !loadFailed && (naturalSize || staticPosterOnly) && (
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
    gifPlaybackActive,
    refreshKey,
    searchQuery,
    t,
    onGifFormatChange,
}: {
    item: Item;
    gifPlaybackActive: boolean;
    refreshKey: number;
    searchQuery: string;
    t: TFunction;
    onGifFormatChange: (isGif: boolean) => void;
}) {
    const reducedMotion = useLiveReducedMotion();
    const gifPlaybackAllowed = gifPlaybackActive && !reducedMotion;
    const pixelWidth = useCardPreviewPixelWidth();
    const [previewInfo, setPreviewInfo] = useState<FilePreviewInfo | null>(null);
    // 预取观测（420px）用于静态海报加载；真实视口观测（0px）用于动图播放资格判定。
    const [isVisible, setIsVisible] = useState(false);
    const [isInViewport, setIsInViewport] = useState(false);
    const [imageSize, setImageSize] = useState<{ width: number, height: number } | null>(null);
    const [posterSrc, setPosterSrc] = useState("");
    const [animatedSrc, setAnimatedSrc] = useState("");
    const [imageAttempt, setImageAttempt] = useState(0);
    const [previewLimited, setPreviewLimited] = useState(false);
    const [loadFailed, setLoadFailed] = useState(false);
    const [staticPosterOnly, setStaticPosterOnly] = useState(false);
    const [fileMediaMetadata, setFileMediaMetadata] = useState<HistoryImageMetadata | undefined>(undefined);
    const previewRef = useRef<HTMLDivElement>(null);
    const autoRecoveredRef = useRef(false);
    const requestGenerationRef = useRef(0);
    const animatedGenerationRef = useRef(0);
    const onGifFormatChangeRef = useRef(onGifFormatChange);
    onGifFormatChangeRef.current = onGifFormatChange;
    const previewSrc = animatedSrc || posterSrc;
    const fileMetadataAllowsAutoplay = allowsGifAutoplay(fileMediaMetadata);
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
        const root = element.closest(`.${styles["cards-container"]}`);

        const prefetchObserver = new IntersectionObserver(([entry]) => {
            setIsVisible(entry.isIntersecting);
        }, {
            root,
            rootMargin: '0px 420px',
            threshold: 0.25,
        });
        prefetchObserver.observe(element);

        const viewportObserver = new IntersectionObserver(([entry]) => {
            setIsInViewport(entry.isIntersecting);
        }, {
            root,
            rootMargin: '0px',
            threshold: 0.01,
        });
        viewportObserver.observe(element);

        return () => {
            prefetchObserver.disconnect();
            viewportObserver.disconnect();
        };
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
        onGifFormatChangeRef.current(false);
        autoRecoveredRef.current = false;
        requestGenerationRef.current += 1;
        animatedGenerationRef.current += 1;
        setAnimatedSrc("");
    }, [item.getHash()]);

    // 静态首帧独立 Effect：0ms 加载静态 MediaIntent::Card 海报，不混用无条件 refresh=true 或动图定时。
    useEffect(() => {
        setImageSize(null);
        setPosterSrc("");
        setAnimatedSrc("");
        let cancelled = false;
        autoRecoveredRef.current = false;
        setPreviewLimited(false);
        setLoadFailed(false);
        setStaticPosterOnly(false);
        setFileMediaMetadata(undefined);
        const requestId = ++requestGenerationRef.current;
        if (previewInfo?.preview_path && previewInfo.exists) {
            const targetPath = previewInfo.preview_path;
            const forceRefresh = refreshKey > 0;
            const applyFileStaticResource = (resource: MediaResource, snapshot: MediaRequestSnapshot | null) => {
                if (cancelled || requestGenerationRef.current !== requestId) return;
                if (snapshot) {
                    commitStaticMediaCache(targetPath, resource, snapshot);
                }
                const limited = isMetadataPlaceholder(resource.metadata);
                // 严格依据后端真动图元数据回调 GIF 角标，绝不凭文件后缀猜测。
                onGifFormatChangeRef.current(resource.metadata.isAnimatedGif === true);
                setFileMediaMetadata(resource.metadata);
                setPreviewLimited(limited);
                setStaticPosterOnly(isStaticPosterOnly(resource.metadata));
                setImageSize(naturalSizeFromMetadata(resource.metadata));
                if (limited) {
                    setPosterSrc("");
                    setAnimatedSrc("");
                    setLoadFailed(false);
                } else if (resource.assetPath) {
                    setPosterSrc(resource.assetPath);
                    setImageAttempt(attempt => attempt + 1);
                    setLoadFailed(false);
                } else {
                    setPosterSrc("");
                    setLoadFailed(true);
                }
            };
            if (!forceRefresh) {
                const cachedSrc = cachedValue(historyPreviewSrcCache, previewCacheKey(targetPath));
                const cachedMeta = cachedValue(historyImageMetadataCache, targetPath);
                if (cachedSrc !== undefined && cachedMeta !== undefined) {
                    applyFileStaticResource({ assetPath: cachedSrc, metadata: cachedMeta }, null);
                    return () => {
                        cancelled = true;
                    };
                }
            }
            const { promise, snapshot } = requestHistoryMedia(targetPath, "card", forceRefresh);
            void promise
                .then(resource => applyFileStaticResource(resource, snapshot))
                .catch(reason => {
                    error(`Failed to load file image preview: ${reason}`);
                    if (cancelled || requestGenerationRef.current !== requestId) return;
                    onGifFormatChangeRef.current(false);
                    setPosterSrc("");
                    setAnimatedSrc("");
                    setPreviewLimited(false);
                    setStaticPosterOnly(false);
                    setLoadFailed(true);
                });
        } else {
            onGifFormatChangeRef.current(false);
        }
        return () => {
            cancelled = true;
        };
    }, [item.getHash(), previewInfo?.preview_path, previewInfo?.exists, refreshKey, pixelWidth]);

    // 单文件 GIF 焦点播放独立 Effect：接入全局单活跃 + 真实视口 + 140ms 防抖 + 直连 Rust 复核 + 0ms 失焦还静帧。
    useEffect(() => {
        const animRequestId = ++animatedGenerationRef.current;
        const targetPath = previewInfo?.kind === "single-preview" && previewInfo.exists
            ? previewInfo.preview_path
            : "";
        if (!gifPlaybackAllowed || !isInViewport || !targetPath || effectivePreviewLimited || !fileMetadataAllowsAutoplay) {
            setAnimatedSrc("");
            return;
        }
        let cancelled = false;
        const isCurrentAnimated = () => !cancelled && animatedGenerationRef.current === animRequestId;
        const timer = window.setTimeout(() => {
            if (!isCurrentAnimated()) return;
            const { promise, snapshot } = requestHistoryMedia(targetPath, "animated", false);
            void promise
                .then(resource => {
                    if (!isCurrentAnimated() || !isSnapshotCurrent(targetPath, snapshot)) return;
                    // 收到权威 animated 回包立即递增静态请求代际，杜绝迟到旧静帧逆序反盖 state/DOM 或污染共享缓存。
                    requestGenerationRef.current += 1;
                    const limited = isMetadataPlaceholder(resource.metadata);
                    const hasReconciledCard = typeof resource.cardAssetPath === "string";
                    onGifFormatChangeRef.current(resource.metadata.isAnimatedGif === true);
                    setFileMediaMetadata(resource.metadata);
                    setPreviewLimited(limited);
                    setStaticPosterOnly(isStaticPosterOnly(resource.metadata));
                    setImageSize(naturalSizeFromMetadata(resource.metadata));
                    if (limited) {
                        invalidatePathCache(targetPath);
                        setStaticPosterOnly(false);
                        setLoadFailed(false);
                        setPosterSrc("");
                        setAnimatedSrc("");
                        return;
                    }
                    if (hasReconciledCard) {
                        const reconciledPoster = resource.cardAssetPath ?? "";
                        if (!reconciledPoster) {
                            // 非 L2 但后端显式返回空 cardAssetPath：新静态 PNG 写入瞬态失败；
                            // 立即失效旧缓存、撤下旧红 A 并切入可重试失败态，绝不写入空串缓存或残留旧图。
                            commitReconciledStaticCache(targetPath, targetPath, "", resource.metadata, snapshot.width);
                            setPreviewLimited(false);
                            setStaticPosterOnly(false);
                            setPosterSrc("");
                            setAnimatedSrc("");
                            setLoadFailed(true);
                            return;
                        }
                        commitReconciledStaticCache(targetPath, targetPath, reconciledPoster, resource.metadata, snapshot.width);
                        setLoadFailed(false);
                        setPosterSrc(reconciledPoster);
                    } else {
                        commitMetadataCacheIfCurrent(targetPath, resource.metadata, snapshot);
                    }
                    if (allowsGifAutoplay(resource.metadata) && resource.assetPath) {
                        setAnimatedSrc(resource.assetPath);
                    } else {
                        // 源已降级（如替换为 201 帧 L1）：优先直接用同快照 cardAssetPath 刷新底图，严禁回查旧热 Card 循环。
                        setAnimatedSrc("");
                        if (!hasReconciledCard) {
                            invalidatePathCache(targetPath);
                            const cardReqId = ++requestGenerationRef.current;
                            const cardReq = requestHistoryMedia(targetPath, "card", true);
                            void cardReq.promise
                                .then(cardRes => {
                                    if (requestGenerationRef.current !== cardReqId) return;
                                    commitStaticMediaCache(targetPath, cardRes, cardReq.snapshot);
                                    setFileMediaMetadata(cardRes.metadata);
                                    setStaticPosterOnly(isStaticPosterOnly(cardRes.metadata));
                                    setImageSize(naturalSizeFromMetadata(cardRes.metadata));
                                    if (isMetadataPlaceholder(cardRes.metadata)) {
                                        setPreviewLimited(true);
                                        setPosterSrc("");
                                    } else if (cardRes.assetPath) {
                                        setLoadFailed(false);
                                        setPosterSrc(cardRes.assetPath);
                                        setImageAttempt(attempt => attempt + 1);
                                    }
                                })
                                .catch(() => undefined);
                        }
                    }
                })
                .catch(reason => {
                    error(`Failed to load animated file preview: ${reason}`);
                    if (!isCurrentAnimated()) return;
                    setAnimatedSrc("");
                });
        }, ACTIVE_IMAGE_LOAD_DELAY_MS);

        return () => {
            cancelled = true;
            window.clearTimeout(timer);
            animatedGenerationRef.current += 1;
            setAnimatedSrc("");
        };
    }, [
        item.getHash(),
        previewInfo?.kind,
        previewInfo?.exists,
        previewInfo?.preview_path,
        gifPlaybackAllowed,
        isInViewport,
        effectivePreviewLimited,
        fileMetadataAllowsAutoplay,
    ]);

    const recoverFileImageSource = (manualRetry = false) => {
        const targetPath = previewInfo?.preview_path;
        if (!targetPath || effectivePreviewLimited) return;
        if (manualRetry) {
            autoRecoveredRef.current = false;
            setLoadFailed(false);
        }
        const requestId = ++requestGenerationRef.current;
        animatedGenerationRef.current += 1;
        setAnimatedSrc("");
        invalidatePathCache(targetPath);
        const { promise, snapshot } = requestHistoryMedia(targetPath, "card", true);
        void promise
            .then(resource => {
                if (requestGenerationRef.current !== requestId) return;
                commitStaticMediaCache(targetPath, resource, snapshot);
                const limited = isMetadataPlaceholder(resource.metadata);
                onGifFormatChangeRef.current(resource.metadata.isAnimatedGif === true);
                setFileMediaMetadata(resource.metadata);
                setImageSize(naturalSizeFromMetadata(resource.metadata));
                setStaticPosterOnly(isStaticPosterOnly(resource.metadata));
                if (limited) {
                    setPreviewLimited(true);
                    setLoadFailed(false);
                    setPosterSrc("");
                    return;
                }
                setPreviewLimited(false);
                if (resource.assetPath) {
                    setLoadFailed(false);
                    setPosterSrc(resource.assetPath);
                    setImageAttempt(attempt => attempt + 1);
                } else {
                    setPosterSrc("");
                    setLoadFailed(true);
                }
            })
            .catch(reason => {
                error(`Failed to recover file image preview: ${reason}`);
                if (requestGenerationRef.current !== requestId) return;
                setPreviewLimited(false);
                setPosterSrc("");
                setLoadFailed(true);
            });
    };

    const handleFileImageError = () => {
        if (!previewInfo?.preview_path || effectivePreviewLimited) return;
        // 动图播放出错时优先回落静态海报，避免破坏已展示的静态首帧。
        if (animatedSrc && posterSrc) {
            animatedGenerationRef.current += 1;
            setAnimatedSrc("");
            return;
        }
        if (!autoRecoveredRef.current) {
            autoRecoveredRef.current = true;
            recoverFileImageSource(false);
            return;
        }
        // 恢复后再次出错时立即卸载坏 <img> 并切入可重试失败占位，杜绝残留坏图。
        requestGenerationRef.current += 1;
        animatedGenerationRef.current += 1;
        setAnimatedSrc("");
        setPosterSrc("");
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
    gifPlaybackActive,
    refreshKey,
    searchQuery,
    mediaPlaybackReady,
    linkAutoPreview = true,
    t,
    onGifFormatChange,
}: ClipboardCardPreviewProps) {
    const resolvedGifPlaybackActive = gifPlaybackActive ?? (active && mediaPlaybackReady);
    if (item.getType() === ItemType.Image) {
        return (
            <ImagePreview
                item={item}
                active={active && mediaPlaybackReady}
                gifPlaybackActive={resolvedGifPlaybackActive}
                refreshKey={refreshKey}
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
                gifPlaybackActive={resolvedGifPlaybackActive}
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
