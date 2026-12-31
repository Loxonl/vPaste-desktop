import { readFileSync } from "node:fs";
import { join } from "node:path";
import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Item, ItemType } from "../../../src/clipboard/Item";
import ClipboardCardPreview, { ImagePreview, releaseHistoryMediaResources } from "../../../src/clipboard/ClipboardCardPreview";
import {
    applyKeyboardSelection,
    applyPointerHover,
    applyPointerLeaveCards,
    createGifFocusArbiterState,
    dispatchPointerHoverWithArbiter,
    resolveActiveGifHash,
} from "../../../src/clipboard/gifFocusArbiter";
import { clipboardKeyDownAction } from "../../../src/clipboard/clipboardKeyboard";

const clipboardStyles = readFileSync(
    join(process.cwd(), "src", "clipboard", "Clipboard.module.css"),
    "utf8",
);
const uiTokens = readFileSync(
    join(process.cwd(), "src", "ui", "tokens.css"),
    "utf8",
);
const filePresentationStyles = readFileSync(
    join(process.cwd(), "src", "clipboard", "FileTypePresentation.module.css"),
    "utf8",
);

const { invokeMock } = vi.hoisted(() => ({
    invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
    convertFileSrc: (path: string) => `asset://${path}`,
    invoke: invokeMock,
}));

vi.mock("@tauri-apps/plugin-log", () => ({
    error: vi.fn(),
}));

class ImmediateIntersectionObserver {
    private readonly callback: IntersectionObserverCallback;

    constructor(callback: IntersectionObserverCallback) {
        this.callback = callback;
    }

    observe(target: Element) {
        this.callback([{ isIntersecting: true, target } as IntersectionObserverEntry], this as never);
    }

    disconnect() {}
    unobserve() {}
    takeRecords() {
        return [];
    }
    root = null;
    rootMargin = "";
    thresholds = [];
}

class ImmediateResizeObserver {
    observe() {}
    disconnect() {}
    unobserve() {}
}

describe("ImagePreview", () => {
    beforeEach(() => {
        vi.clearAllMocks();
        releaseHistoryMediaResources();
        vi.stubGlobal("IntersectionObserver", ImmediateIntersectionObserver);
        vi.stubGlobal("ResizeObserver", ImmediateResizeObserver);
        invokeMock.mockImplementation(async (command: string, args?: { refresh?: boolean }) => {
            if (command === "resolve_history_media") {
                return {
                    assetPath: args?.refresh ? "C:\\cache\\recovered.png" : "C:\\cache\\preview.png",
                    metadata: { width: 320, height: 180, isGif: false, sourceBytes: 1024, previewLimited: false, animationLimited: false },
                };
            }
            if (command === "file_preview_info") {
                return {
                    kind: "single-preview",
                    paths: ["C:\\images\\transparent.png"],
                    exists: true,
                    missing_paths: [],
                    display_path: "C:\\images\\transparent.png",
                    secondary_text: "",
                    extension: "PNG",
                    preview_path: "C:\\images\\transparent.png",
                    image_width: 320,
                    image_height: 180,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
    });

    it("keeps the painted image when a refreshed row has the same stable identity", async () => {
        const item = new Item(
            1,
            "stable-image-hash",
            ItemType.Image,
            "C:\\history\\stable-image.bin",
            Date.now(),
        );
        const onGifFormatChange = vi.fn();
        const t = ((key: string) => key) as never;
        const { container, rerender } = render(
            <ImagePreview
                item={item}
                active={false}
                t={t}
                onGifFormatChange={onGifFormatChange}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\preview.png");
        });
        const firstImage = container.querySelector("img");
        expect(firstImage?.className).toContain("image-preview-img");
        expect(firstImage).not.toHaveAttribute("loading");

        const refreshedItem = new Item(
            2,
            "stable-image-hash",
            ItemType.Image,
            "C:\\history\\stable-image.bin",
            Date.now() + 1,
        );
        rerender(
            <ImagePreview
                item={refreshedItem}
                active={false}
                t={t}
                onGifFormatChange={onGifFormatChange}
            />,
        );
        const refreshedImage = container.querySelector("img");
        expect(refreshedImage).toBe(firstImage);
        expect(invokeMock.mock.calls.filter(([command]) => (
            command === "resolve_history_media"
        ))).toHaveLength(1);
    });

    it("recovers a failed asset source without making refresh keys recreate the image", async () => {
        const item = new Item(
            2,
            "recover-image-hash",
            ItemType.Image,
            "C:\\history\\recover-image.bin",
            Date.now(),
        );
        const { container } = render(
            <ImagePreview
                item={item}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\preview.png");
        });

        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\recovered.png",
            );
        });
        expect(invokeMock).toHaveBeenCalledWith("resolve_history_media", {
            path: "C:\\history\\recover-image.bin", intent: "card", refresh: true, cardPixelWidth: 240,
        });
    });

    it("keeps oversized images in a stable metadata fallback without requesting an asset", async () => {
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "resolve_history_media") {
                return { assetPath: "", metadata: {
                    width: 12_000,
                    height: 5_000,
                    isGif: false,
                    sourceBytes: 48 * 1024 * 1024,
                    previewLimited: true,
                    animationLimited: false,
                } };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        const item = new Item(
            3,
            "oversized-image-hash",
            ItemType.Image,
            "C:\\history\\oversized-image.bin",
            Date.now(),
        );
        const { container, rerender } = render(
            <ImagePreview
                item={item}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-limited='true']"))
                .toHaveTextContent("clipboard.largeImagePreview");
        });
        rerender(
            <ImagePreview
                item={new Item(
                    4,
                    "oversized-image-hash",
                    ItemType.Image,
                    "C:\\history\\oversized-image.bin",
                    Date.now() + 1,
                )}
                active={true}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        expect(container.querySelector("img")).toBeNull();
        expect(invokeMock.mock.calls.filter(([command]) => (
            command === "resolve_history_media"
        ))).toHaveLength(1);
        expect(invokeMock).not.toHaveBeenCalledWith(
            "history_file_data_url",
            expect.anything(),
        );
    });

    it("shares in-flight metadata and preview work across duplicate mounted cards", async () => {
        const item = new Item(
            5,
            "single-flight-image-hash",
            ItemType.Image,
            "C:\\history\\single-flight-image.bin",
            Date.now(),
        );
        const props = {
            item,
            active: false,
            t: ((key: string) => key) as never,
            onGifFormatChange: vi.fn(),
        };

        const { container } = render(
            <>
                <ImagePreview {...props} />
                <ImagePreview {...props} />
            </>,
        );

        await waitFor(() => {
            expect(container.querySelectorAll("img")).toHaveLength(2);
        });
        expect(invokeMock.mock.calls.filter(([command]) => (
            command === "resolve_history_media"
        ))).toHaveLength(1);
    });

    it("styles transparency with a checkerboard confined to the image bounds", () => {
        const imageRule = clipboardStyles.match(/\.transparency-grid\s*\{([^}]*)\}/)?.[1];
        const stageRule = clipboardStyles.match(/\.image-preview-stage\s*\{([^}]*)\}/)?.[1];

        expect(imageRule).toContain("background-image:");
        expect(imageRule).toContain("linear-gradient");
        expect(stageRule).not.toContain("background-image:");
        expect(stageRule).not.toContain("background: #fff");
    });

    it("uses one restrained metadata treatment for image dimensions and color values", () => {
        const metadataRule = clipboardStyles.match(/\.preview-metadata\s*\{([^}]*)\}/)?.[1];
        const colorRule = clipboardStyles.match(/\.color-value\s*\{([^}]*)\}/)?.[1];

        expect(metadataRule).toContain("border-radius: var(--ui-radius-control)");
        expect(metadataRule).toContain("font-size: 11px");
        expect(metadataRule).toContain("font-weight: 500");
        expect(metadataRule).toContain("color: var(--ui-clipboard-metadata-text)");
        expect(metadataRule).toContain("background: var(--ui-clipboard-metadata-surface)");
        expect(uiTokens).toContain("--ui-clipboard-metadata-text: rgba(30, 34, 40, 0.88)");
        expect(uiTokens).toContain("--ui-clipboard-metadata-surface: rgba(248, 250, 252, 0.68)");
        expect(metadataRule).not.toContain("0 8px 22px");
        expect(colorRule).not.toContain("font-weight:");
    });

    it("uses the transparency checkerboard for a copied single-image file", async () => {
        const item = new Item(
            2,
            "transparent-file-hash",
            ItemType.File,
            JSON.stringify(["C:\\images\\transparent.png"]),
            Date.now(),
        );
        const t = ((key: string) => key) as never;
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={t}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")?.className).toContain("transparency-grid");
        });

        const image = container.querySelector("img");
        const stage = image?.parentElement;
        expect(image).not.toHaveAttribute("style");
        expect(stage?.className).toContain("image-file-stage");

        const imageFileStageRule = clipboardStyles.match(/\.file-preview-stage:not\(\.image-file-stage\)\s*\{([^}]*)\}/)?.[1];
        expect(imageFileStageRule).toContain("background: var(--ui-clipboard-file-stage-surface)");
        expect(uiTokens).toContain("--ui-clipboard-file-stage-surface: #ffffff");
    });

    it("renders the mapped icon with a close extension label for known files", async () => {
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "pdf-preview",
                    paths: ["C:\\Documents\\report.pdf"],
                    exists: true,
                    missing_paths: [],
                    display_path: "C:\\Documents\\report.pdf",
                    secondary_text: "",
                    extension: "PDF",
                    preview_path: "",
                    image_width: null,
                    image_height: null,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        const item = new Item(
            3,
            "pdf-file-hash",
            ItemType.File,
            JSON.stringify(["C:\\Documents\\report.pdf"]),
            Date.now(),
        );
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-file-presentation='known']")).not.toBeNull();
        });
        expect(container.querySelector("[data-file-presentation='known']")).toHaveTextContent("PDF");
        expect(container.querySelector("[data-file-presentation='known'] img")).toHaveAttribute("alt", "");
    });

    it("renders TXT with a dedicated lined text-document icon", async () => {
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "single-icon",
                    paths: ["C:\\Documents\\notes.txt"],
                    exists: true,
                    missing_paths: [],
                    display_path: "C:\\Documents\\notes.txt",
                    secondary_text: "",
                    extension: "TXT",
                    preview_path: "",
                    image_width: null,
                    image_height: null,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        const item = new Item(
            4,
            "txt-file-hash",
            ItemType.File,
            JSON.stringify(["C:\\Documents\\notes.txt"]),
            Date.now(),
        );
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-file-icon-name='text-document']"))
                .toHaveTextContent("TXT");
        });
        expect(container.querySelector("svg[data-file-text-document='lined']")).not.toBeNull();
        expect(container.querySelector("[data-file-icon-name='text-document'] img")).toBeNull();
    });

    it("uses the U1 document icon with an extension label for unknown files", async () => {
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "single-icon",
                    paths: ["C:\\Documents\\archive.vpxzz"],
                    exists: true,
                    missing_paths: [],
                    display_path: "C:\\Documents\\archive.vpxzz",
                    secondary_text: "",
                    extension: "VPXZZ",
                    preview_path: "",
                    image_width: null,
                    image_height: null,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        const item = new Item(
            4,
            "unknown-file-hash",
            ItemType.File,
            JSON.stringify(["C:\\Documents\\archive.vpxzz"]),
            Date.now(),
        );
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-file-presentation='unknown']")).toHaveTextContent("VPXZZ");
        });
        expect(container.querySelectorAll("[data-file-presentation='unknown'] img")).toHaveLength(1);
    });

    it("uses the M5 three-document stack and a count label for multiple files", async () => {
        const paths = [
            "C:\\Documents\\one.vpxzz",
            "C:\\Documents\\two.vpxzz",
            "C:\\Documents\\three.vpxzz",
        ];
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "multiple",
                    paths,
                    exists: true,
                    missing_paths: [],
                    display_path: paths[0],
                    secondary_text: "",
                    extension: "",
                    preview_path: "",
                    contains_directories: false,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        const item = new Item(5, "multiple-file-hash", ItemType.File, JSON.stringify(paths), Date.now());
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string, params?: { count?: number }) => key === "clipboard.fileCount" ? `${params?.count} files` : key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-file-presentation='multiple']")).toHaveTextContent("3 files");
        });
        const stack = container.querySelector("svg[data-file-stack='m5']");
        expect(stack).not.toBeNull();
        expect(stack?.querySelectorAll("[data-file-stack-layer]")).toHaveLength(3);
        expect(container.querySelectorAll("[data-file-presentation='multiple'] img")).toHaveLength(0);
        expect(container.querySelector("[data-file-presentation='multiple']")).toHaveAttribute(
            "data-file-icon-name",
            "document",
        );
    });

    it("keeps the folder-resource icon for mixed files and folders", async () => {
        const paths = ["C:\\Documents\\one.pdf", "C:\\Documents\\assets"];
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "multiple",
                    paths,
                    exists: true,
                    missing_paths: [],
                    display_path: paths[0],
                    secondary_text: "",
                    extension: "",
                    preview_path: "",
                    contains_directories: true,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        const item = new Item(6, "mixed-file-hash", ItemType.File, JSON.stringify(paths), Date.now());
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string, params?: { count?: number }) => key === "clipboard.fileCount" ? `${params?.count} files` : key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-file-presentation='mixed']")).toHaveTextContent("2 files");
        });
        expect(container.querySelectorAll("[data-file-presentation='mixed'] img")).toHaveLength(1);
        expect(container.querySelector("[data-file-presentation='mixed']")).toHaveAttribute(
            "data-file-icon-name",
            "folder-resource",
        );
    });

    it("keeps the Material Icon Theme folder for a single folder", async () => {
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "single-folder",
                    paths: ["C:\\Documents\\assets"],
                    exists: true,
                    missing_paths: [],
                    display_path: "C:\\Documents\\assets",
                    secondary_text: "",
                    extension: "",
                    preview_path: "",
                    contains_directories: true,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });
        const item = new Item(
            7,
            "folder-hash",
            ItemType.File,
            JSON.stringify(["C:\\Documents\\assets"]),
            Date.now(),
        );
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-file-presentation='folder']")).toHaveAttribute(
                "data-file-icon-name",
                "folder",
            );
        });
        const folderIcon = container.querySelector("svg[data-file-folder-icon='yellow']");
        expect(folderIcon).not.toBeNull();
        expect(folderIcon?.querySelector("path")).toHaveAttribute("fill", "#fbc02d");
        expect(container.querySelector("[data-file-presentation='folder']")).toHaveTextContent("");
    });

    it("centers the icon independently while keeping the label attached below it", () => {
        const presentationRule = filePresentationStyles.match(/\.presentation\s*\{([^}]*)\}/)?.[1];
        const multipleIconRule = filePresentationStyles.match(/\.multipleIcon\s*\{([^}]*)\}/)?.[1];
        const labelRule = filePresentationStyles.match(/\.label\s*\{([^}]*)\}/)?.[1];

        expect(presentationRule).toContain("position: relative");
        expect(presentationRule).toContain("align-items: center");
        expect(presentationRule).toContain("justify-content: center");
        expect(multipleIconRule).toContain("width: 76px");
        expect(multipleIconRule).toContain("height: 60px");
        expect(labelRule).toContain("position: absolute");
        expect(labelRule).toContain("top: calc(50% + 26px)");
        expect(labelRule).toContain("font-weight: 500");
    });

    it("hides the GIF badge and keeps static preview for single-frame GIFs", async () => {
        const onGifFormatChange = vi.fn();
        invokeMock.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
            if (command === "history_image_metadata") {
                return {
                    width: 320,
                    height: 180,
                    isGif: true,
                    isAnimatedGif: false,
                    sourceBytes: 2048,
                    previewLimited: false,
                    animationLimited: false,
                };
            }
            if (command === "resolve_history_media") {
                return {
                    assetPath: "C:\\cache\\single-frame-thumb.png",
                    metadata: {
                        width: 320,
                        height: 180,
                        isGif: true,
                        isAnimatedGif: false,
                        sourceBytes: 2048,
                        previewLimited: false,
                        animationLimited: false,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command} ${JSON.stringify(args)}`);
        });

        const item = new Item(
            8,
            "single-frame-gif-hash",
            ItemType.Image,
            "C:\\history\\chart.gif",
            Date.now(),
        );
        const { container } = render(
            <ImagePreview
                item={item}
                active={true}
                t={((key: string) => key) as never}
                onGifFormatChange={onGifFormatChange}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\single-frame-thumb.png",
            );
        });
        // 即使文件后缀为 .gif，在初始渲染与元数据加载完成后均严禁触发动图角标 true。
        expect(onGifFormatChange).not.toHaveBeenCalledWith(true);
        expect(onGifFormatChange).toHaveBeenLastCalledWith(false);
        expect(invokeMock).not.toHaveBeenCalledWith(
            "resolve_history_media",
            expect.objectContaining({ intent: "animated" }),
        );
    });

    it("renders a retryable failure placeholder instead of a blank card when preview loading rejects", async () => {
        let shouldFail = true;
        invokeMock.mockImplementation(async (command: string, args?: { refresh?: boolean }) => {
            if (command === "resolve_history_media") {
                if (shouldFail) {
                    throw new Error("corrupt cached thumbnail");
                }
                return {
                    assetPath: args?.refresh ? "C:\\cache\\retried-ok.png" : "C:\\cache\\ok.png",
                    metadata: {
                        width: 160,
                        height: 90,
                        isGif: false,
                        isAnimatedGif: false,
                        sourceBytes: 2048,
                        previewLimited: false,
                        animationLimited: false,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        const item = new Item(
            9,
            "failed-preview-hash",
            ItemType.Image,
            "C:\\history\\broken-preview.bin",
            Date.now(),
        );
        const { container } = render(
            <ImagePreview
                item={item}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-failed='true']")).not.toBeNull();
        });
        expect(container.querySelector("[data-image-preview-limited='true']")).toBeNull();
        expect(container.querySelector("img")).toBeNull();

        shouldFail = false;
        const retryButton = container.querySelector("[data-image-preview-failed='true'] button") as HTMLButtonElement;
        expect(retryButton).not.toBeNull();
        fireEvent.click(retryButton);

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\retried-ok.png",
            );
        });
        expect(container.querySelector("[data-image-preview-failed='true']")).toBeNull();
    });

    it("ignores stale recoverImageSource responses after switching to another card", async () => {
        let resolveStaleRecovery: ((value: unknown) => void) | null = null;
        invokeMock.mockImplementation((command: string, args?: { path?: string; refresh?: boolean }) => {
            if (command === "resolve_history_media") {
                if (args?.path === "C:\\history\\card-a.bin" && args?.refresh) {
                    return new Promise(resolve => {
                        resolveStaleRecovery = resolve;
                    });
                }
                if (args?.path === "C:\\history\\card-a.bin") {
                    return Promise.resolve({
                        assetPath: "C:\\cache\\card-a.png",
                        metadata: { width: 100, height: 100, isGif: false, isAnimatedGif: false, sourceBytes: 512, previewLimited: false, animationLimited: false },
                    });
                }
                if (args?.path === "C:\\history\\card-b.bin") {
                    return Promise.resolve({
                        assetPath: "C:\\cache\\card-b.png",
                        metadata: { width: 200, height: 120, isGif: false, isAnimatedGif: false, sourceBytes: 1024, previewLimited: false, animationLimited: false },
                    });
                }
            }
            return Promise.reject(new Error(`Unexpected command: ${command}`));
        });

        const itemA = new Item(10, "hash-card-a", ItemType.Image, "C:\\history\\card-a.bin", Date.now());
        const itemB = new Item(11, "hash-card-b", ItemType.Image, "C:\\history\\card-b.bin", Date.now() + 1);
        const { container, rerender } = render(
            <ImagePreview
                item={itemA}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\card-a.png");
        });

        // A 卡触发 onError 发起慢速恢复，在尚未返回前切换到 B 卡。
        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(resolveStaleRecovery).not.toBeNull();
        });

        rerender(
            <ImagePreview
                item={itemB}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\card-b.png");
        });

        // 此时 A 卡的过期恢复回调到达，必须被身份与代际校验拦截，绝不覆盖 B 卡。
        resolveStaleRecovery!({
            assetPath: "C:\\cache\\stale-card-a-recovered.png",
            metadata: { width: 100, height: 100, isGif: false, isAnimatedGif: false, sourceBytes: 512, previewLimited: false, animationLimited: false },
        });
        await Promise.resolve();
        await Promise.resolve();

        expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\card-b.png");
    });

    it("unmounts the broken image and shows retryable failure UI when recovered source errors again", async () => {
        const item = new Item(
            12,
            "double-error-hash",
            ItemType.Image,
            "C:\\history\\double-error.bin",
            Date.now(),
        );
        const { container } = render(
            <ImagePreview
                item={item}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\preview.png");
        });

        // 首次 onError 自动刷新恢复出新图 recovered.png。
        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\recovered.png");
        });

        // 恢复后的新图再次触发 onError：必须卸载损坏的 <img> 并切换为可重试失败占位。
        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-failed='true']")).not.toBeNull();
        });
        expect(container.querySelector("img")).toBeNull();
        expect(container.querySelector("[data-image-preview-failed='true'] button")).not.toBeNull();
    });

    it("does not leave a blank card when toggling active while manual retry is still pending", async () => {
        let rejectInitial = true;
        let resolvePendingRetry: ((value: unknown) => void) | null = null;
        invokeMock.mockImplementation((command: string, args?: { refresh?: boolean }) => {
            if (command === "resolve_history_media") {
                if (rejectInitial) {
                    return Promise.reject(new Error("initial decode failed"));
                }
                if (args?.refresh) {
                    return new Promise(resolve => {
                        resolvePendingRetry = resolve;
                    });
                }
                return Promise.resolve({
                    assetPath: "C:\\cache\\active-loaded.png",
                    metadata: {
                        width: 240,
                        height: 160,
                        isGif: false,
                        isAnimatedGif: false,
                        sourceBytes: 2048,
                        previewLimited: false,
                        animationLimited: false,
                    },
                });
            }
            return Promise.reject(new Error(`Unexpected command: ${command}`));
        });

        const item = new Item(
            13,
            "retry-active-race-hash",
            ItemType.Image,
            "C:\\history\\retry-active-race.bin",
            Date.now(),
        );
        const { container, rerender } = render(
            <ImagePreview
                item={item}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-failed='true']")).not.toBeNull();
        });

        // 点击 Retry 挂起 refresh 请求，随后同卡切换 active=true。
        rejectInitial = false;
        fireEvent.click(container.querySelector("[data-image-preview-failed='true'] button")!);
        await waitFor(() => {
            expect(resolvePendingRetry).not.toBeNull();
        });

        rerender(
            <ImagePreview
                item={item}
                active={true}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        // 新 active 主加载必须正常发出并渲染，绝不被旧重试标志拦截成白卡。
        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\active-loaded.png",
            );
        });
        expect(container.querySelector("[data-image-preview-failed='true']")).toBeNull();

        // 随后旧 Retry 恢复迟到回包，必须被新代际校验忽略，不得覆盖已渲染的新图。
        resolvePendingRetry!({
            assetPath: "C:\\cache\\stale-retry.png",
            metadata: {
                width: 240,
                height: 160,
                isGif: false,
                isAnimatedGif: false,
                sourceBytes: 2048,
                previewLimited: false,
                animationLimited: false,
            },
        });
        await Promise.resolve();
        await Promise.resolve();

        expect(container.querySelector("img")).toHaveAttribute(
            "src",
            "asset://C:\\cache\\active-loaded.png",
        );
        expect(container.querySelector("[data-image-preview-failed='true']")).toBeNull();
    });

    it("propagates previewLimited from secondary or recovery media loads without showing retry", async () => {
        invokeMock.mockImplementation(async (command: string, args?: { path?: string; refresh?: boolean }) => {
            if (command === "resolve_history_media") {
                if (args?.refresh || args?.path === "C:\\history\\limited-preview.png") {
                    return {
                        assetPath: "",
                        metadata: {
                            width: 12000,
                            height: 6000,
                            isGif: true,
                            isAnimatedGif: true,
                            sourceBytes: 38 * 1024 * 1024,
                            previewLimited: true,
                            animationLimited: true,
                        },
                    };
                }
                return {
                    assetPath: "C:\\cache\\initial-ok.png",
                    metadata: {
                        width: 200,
                        height: 100,
                        isGif: false,
                        isAnimatedGif: false,
                        sourceBytes: 1024,
                        previewLimited: false,
                        animationLimited: false,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        // 场景 A：secondary previewPath 返回 previewLimited=true，主加载必须透传受限占位而非失败按钮。
        const secondaryItem = new Item(
            14,
            "secondary-limited-hash",
            ItemType.Image,
            "C:\\history\\secondary-limited-source.bin",
            Date.now(),
            "",
            "C:\\history\\limited-preview.png",
        );
        const { container, rerender } = render(
            <ImagePreview
                item={secondaryItem}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-limited='true']")).not.toBeNull();
        });
        expect(container.querySelector("[data-image-preview-failed='true']")).toBeNull();
        expect(container.querySelector("img")).toBeNull();

        // 场景 B：onError 自动恢复刷新返回 previewLimited=true，同样透传受限占位且不显示 Retry。
        const recoveryItem = new Item(
            15,
            "recovery-limited-hash",
            ItemType.Image,
            "C:\\history\\recovery-limited-source.bin",
            Date.now() + 1,
        );
        rerender(
            <ImagePreview
                item={recoveryItem}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );
        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\initial-ok.png",
            );
        });
        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-limited='true']")).not.toBeNull();
        });
        expect(container.querySelector("[data-image-preview-failed='true']")).toBeNull();
        expect(container.querySelector("img")).toBeNull();
    });

    it("remounts the image element when auto recovery returns the same URL and falls back to retryable error", async () => {
        let initialReject = true;
        const sameAssetPath = "C:\\cache\\same-digest-preview.png";
        invokeMock.mockImplementation(async (command: string, args?: { refresh?: boolean }) => {
            if (command === "resolve_history_media") {
                if (initialReject) {
                    return Promise.reject(new Error("initial cache unavailable"));
                }
                if (args?.refresh) {
                    return {
                        assetPath: sameAssetPath,
                        metadata: {
                            width: 180,
                            height: 120,
                            isGif: false,
                            isAnimatedGif: false,
                            sourceBytes: 2048,
                            previewLimited: false,
                            animationLimited: false,
                        },
                    };
                }
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        const item = new Item(
            16,
            "same-url-recovery-hash",
            ItemType.Image,
            "C:\\history\\same-url-source.bin",
            Date.now(),
        );
        const { container } = render(
            <ImagePreview
                item={item}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        // 1. 首次拒绝 -> 展示失败占位与 Retry 按钮。
        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-failed='true'] button")).not.toBeNull();
        });

        // 2. 点击 Retry 返回刷新路径 P。
        initialReject = false;
        fireEvent.click(container.querySelector("[data-image-preview-failed='true'] button")!);
        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", `asset://${sameAssetPath}`);
        });
        const firstImg = container.querySelector("img")!;

        // 3. 触发 onError -> 自动 refresh 再次返回同一个 URL P，必须强制卸载旧坏 <img> 并重新挂载全新 <img>。
        fireEvent.error(firstImg);
        await waitFor(() => {
            const currentImg = container.querySelector("img");
            expect(currentImg).not.toBeNull();
            expect(currentImg).not.toBe(firstImg);
            expect(currentImg).toHaveAttribute("src", `asset://${sameAssetPath}`);
        });

        // 4. 新挂载的 <img> 再次出错 -> 彻底卸载坏图并展示失败占位与可点击 Retry 按钮，不陷永久白卡。
        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-failed='true']")).not.toBeNull();
        });
        expect(container.querySelector("img")).toBeNull();
        expect(container.querySelector("[data-image-preview-failed='true'] button")).not.toBeNull();
    });

    it("keeps Level 1 staticPosterOnly GIFs strictly static with still-preview hint even when active", async () => {
        const onGifFormatChange = vi.fn();
        invokeMock.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
            if (command === "resolve_history_media") {
                return {
                    assetPath: "C:\\cache\\level1-poster.png",
                    metadata: {
                        schemaVersion: 2,
                        width: 2500,
                        height: 1000,
                        isGif: true,
                        isAnimatedGif: true,
                        frameCount: 201,
                        allFramesVerified: false,
                        previewTier: "staticPosterOnly",
                        degradeReason: "tooManyFrames",
                        sourceBytes: 8 * 1024 * 1024,
                        // 刻意给兼容旧布尔置 false，验证前端严格服从 previewTier 只降不升。
                        previewLimited: false,
                        animationLimited: false,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command} ${JSON.stringify(args)}`);
        });

        const item = new Item(
            17,
            "level1-static-poster-hash",
            ItemType.Image,
            "C:\\history\\level1-201.gif",
            Date.now(),
        );
        const { container } = render(
            <ImagePreview
                item={item}
                active={true}
                t={((key: string) => key) as never}
                onGifFormatChange={onGifFormatChange}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\level1-poster.png",
            );
        });
        // 等待超过 140ms 防抖，断言绝不自行升档发起 intent: "animated"。
        await new Promise(resolve => window.setTimeout(resolve, 200));
        expect(invokeMock).not.toHaveBeenCalledWith(
            "resolve_history_media",
            expect.objectContaining({ intent: "animated" }),
        );
        expect(onGifFormatChange).toHaveBeenLastCalledWith(true);
        const badge = container.querySelector("[data-image-preview-tier='staticPosterOnly']");
        expect(badge).not.toBeNull();
        expect(badge).toHaveTextContent("2500 x 1000 · clipboard.stillPreview");
    });

    it("renders complete Level 2 metadataPlaceholderOnly details with 13-byte header size and degrade reason", async () => {
        const secretPath = "C:\\Users\\demo\\AppData\\Local\\vPaste\\data\\secret-hash-001";
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "resolve_history_media") {
                return {
                    assetPath: "",
                    metadata: {
                        schemaVersion: 2,
                        width: 1920,
                        height: 1080,
                        isGif: true,
                        isAnimatedGif: false,
                        frameCount: 0,
                        allFramesVerified: false,
                        previewTier: "metadataPlaceholderOnly",
                        degradeReason: "fileTooLarge",
                        sourceBytes: 34_603_008,
                        previewLimited: false,
                        animationLimited: true,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        const item = new Item(
            18,
            "level2-placeholder-hash",
            ItemType.Image,
            secretPath,
            Date.now(),
        );
        const { container } = render(
            <ImagePreview
                item={item}
                active={true}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("[data-image-preview-tier='metadataPlaceholderOnly']")).not.toBeNull();
        });
        const placeholder = container.querySelector("[data-image-preview-tier='metadataPlaceholderOnly']")!;
        expect(placeholder).toHaveAttribute("data-degrade-reason", "fileTooLarge");
        expect(placeholder).toHaveTextContent("clipboard.largeImagePreview");
        expect(placeholder).toHaveTextContent("clipboard.gifFormat");
        expect(placeholder).toHaveTextContent("1920 × 1080");
        expect(placeholder).toHaveTextContent("33 MB");
        expect(placeholder).toHaveTextContent("clipboard.degrade.fileTooLarge");
        expect(placeholder.textContent).not.toContain(secretPath);
        expect(container.querySelector("img")).toBeNull();
        expect(invokeMock).not.toHaveBeenCalledWith(
            "resolve_history_media",
            expect.objectContaining({ intent: "animated" }),
        );
    });

    it("loads single .gif FilePreview via static card intent without unconditional refresh or animated escalation", async () => {
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "single-preview",
                    paths: ["C:\\Downloads\\huge-clip.gif"],
                    exists: true,
                    missing_paths: [],
                    display_path: "C:\\Downloads\\huge-clip.gif",
                    secondary_text: "",
                    extension: "GIF",
                    preview_path: "C:\\Downloads\\huge-clip.gif",
                    image_width: 1920,
                    image_height: 1080,
                };
            }
            if (command === "resolve_history_media") {
                return {
                    assetPath: "C:\\cache\\file-gif-poster.png",
                    metadata: {
                        schemaVersion: 2,
                        width: 1920,
                        height: 1080,
                        isGif: true,
                        isAnimatedGif: true,
                        frameCount: 250,
                        allFramesVerified: false,
                        previewTier: "staticPosterOnly",
                        degradeReason: "tooManyFrames",
                        sourceBytes: 12 * 1024 * 1024,
                        previewLimited: false,
                        animationLimited: true,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        const item = new Item(
            19,
            "file-gif-level1-hash",
            ItemType.File,
            JSON.stringify(["C:\\Downloads\\huge-clip.gif"]),
            Date.now(),
        );
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={true}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={true}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\file-gif-poster.png",
            );
        });
        expect(invokeMock).toHaveBeenCalledWith("resolve_history_media", {
            path: "C:\\Downloads\\huge-clip.gif",
            intent: "card",
            refresh: false,
            cardPixelWidth: 240,
        });
        expect(invokeMock).not.toHaveBeenCalledWith(
            "resolve_history_media",
            expect.objectContaining({ intent: "animated" }),
        );
        expect(container.querySelector("[data-image-preview-tier='staticPosterOnly']"))
            .toHaveTextContent("1920 x 1080 · clipboard.stillPreview");
    });

    it("notifies onGifFormatChange for animated File GIFs (201 frames) and keeps single-frame File GIFs false", async () => {
        const onGifFormatChange = vi.fn();
        let animated = true;
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "file_preview_info") {
                return {
                    kind: "single-preview",
                    paths: [animated ? "C:\\Downloads\\frames-201.gif" : "C:\\Downloads\\single.gif"],
                    exists: true,
                    missing_paths: [],
                    display_path: animated ? "C:\\Downloads\\frames-201.gif" : "C:\\Downloads\\single.gif",
                    secondary_text: "",
                    extension: "GIF",
                    preview_path: animated ? "C:\\Downloads\\frames-201.gif" : "C:\\Downloads\\single.gif",
                    image_width: 640,
                    image_height: 480,
                };
            }
            if (command === "resolve_history_media") {
                return {
                    assetPath: animated ? "C:\\cache\\frames-201.png" : "C:\\cache\\single.png",
                    metadata: {
                        schemaVersion: 2,
                        width: 640,
                        height: 480,
                        isGif: true,
                        isAnimatedGif: animated,
                        frameCount: animated ? 201 : 1,
                        allFramesVerified: !animated,
                        previewTier: animated ? "staticPosterOnly" : "staticImage",
                        degradeReason: animated ? "tooManyFrames" : "none",
                        sourceBytes: 1024 * 1024,
                        previewLimited: false,
                        animationLimited: animated,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        const animatedItem = new Item(
            20,
            "file-gif-201-badge-hash",
            ItemType.File,
            JSON.stringify(["C:\\Downloads\\frames-201.gif"]),
            Date.now(),
        );
        const { rerender } = render(
            <ClipboardCardPreview
                item={animatedItem}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={onGifFormatChange}
            />,
        );
        await waitFor(() => {
            expect(onGifFormatChange).toHaveBeenLastCalledWith(true);
        });

        animated = false;
        const singleItem = new Item(
            21,
            "file-gif-single-badge-hash",
            ItemType.File,
            JSON.stringify(["C:\\Downloads\\single.gif"]),
            Date.now() + 1,
        );
        rerender(
            <ClipboardCardPreview
                item={singleItem}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={onGifFormatChange}
            />,
        );
        await waitFor(() => {
            expect(onGifFormatChange).toHaveBeenLastCalledWith(false);
        });
    });

    it("recovers once on FilePreview img error and replaces broken img with retryable placeholder on second error", async () => {
        const refreshedAsset = "C:\\cache\\file-refreshed.png";
        invokeMock.mockImplementation(async (command: string, args?: { refresh?: boolean }) => {
            if (command === "file_preview_info") {
                return {
                    kind: "single-preview",
                    paths: ["C:\\Downloads\\photo.png"],
                    exists: true,
                    missing_paths: [],
                    display_path: "C:\\Downloads\\photo.png",
                    secondary_text: "",
                    extension: "PNG",
                    preview_path: "C:\\Downloads\\photo.png",
                    image_width: 400,
                    image_height: 300,
                };
            }
            if (command === "resolve_history_media") {
                return {
                    assetPath: args?.refresh ? refreshedAsset : "C:\\cache\\file-initial.png",
                    metadata: {
                        schemaVersion: 2,
                        width: 400,
                        height: 300,
                        isGif: false,
                        isAnimatedGif: false,
                        frameCount: 0,
                        allFramesVerified: false,
                        previewTier: "staticImage",
                        degradeReason: "none",
                        sourceBytes: 4096,
                        previewLimited: false,
                        animationLimited: false,
                    },
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        const item = new Item(
            22,
            "file-preview-img-error-hash",
            ItemType.File,
            JSON.stringify(["C:\\Downloads\\photo.png"]),
            Date.now(),
        );
        const { container } = render(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\file-initial.png",
            );
        });

        // 首次 <img> 加载错误：自动发起一次 refresh=true 恢复。
        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute("src", `asset://${refreshedAsset}`);
        });
        expect(invokeMock).toHaveBeenCalledWith("resolve_history_media", {
            path: "C:\\Downloads\\photo.png",
            intent: "card",
            refresh: true,
            cardPixelWidth: 240,
        });

        // 刷新后再次出错：必须彻底卸载坏 <img>，切换到可重试失败占位。
        fireEvent.error(container.querySelector("img")!);
        await waitFor(() => {
            expect(container.querySelector("[data-file-preview-failed='true']")).not.toBeNull();
        });
        expect(container.querySelector("img")).toBeNull();
        expect(container.querySelector("[data-file-preview-failed='true'] button")).not.toBeNull();
    });

    it("refuses animated escalation when previewTier is missing and renders non-retryable SourceMissing L2 placeholders", async () => {
        invokeMock.mockImplementation(async (command: string, args?: { path?: string }) => {
            if (command === "resolve_history_media" && args?.path === "C:\\history\\missing-tier.gif") {
                return {
                    assetPath: "C:\\cache\\missing-tier-poster.png",
                    metadata: {
                        width: 320,
                        height: 240,
                        isGif: true,
                        isAnimatedGif: true,
                        sourceBytes: 1024,
                        previewLimited: false,
                        animationLimited: false,
                    },
                };
            }
            if (command === "resolve_history_media" && args?.path === "C:\\history\\gone-image.gif") {
                return {
                    assetPath: "",
                    metadata: {
                        schemaVersion: 2,
                        width: 0,
                        height: 0,
                        isGif: true,
                        isAnimatedGif: false,
                        frameCount: 0,
                        allFramesVerified: false,
                        previewTier: "metadataPlaceholderOnly",
                        degradeReason: "sourceMissing",
                        sourceBytes: 0,
                        previewLimited: true,
                        animationLimited: true,
                    },
                };
            }
            if (command === "file_preview_info") {
                return {
                    kind: "single-preview",
                    paths: ["C:\\Downloads\\deleted.gif"],
                    exists: false,
                    missing_paths: ["C:\\Downloads\\deleted.gif"],
                    display_path: "C:\\Downloads\\deleted.gif",
                    secondary_text: "",
                    extension: "GIF",
                    preview_path: "C:\\Downloads\\deleted.gif",
                    image_width: null,
                    image_height: null,
                };
            }
            throw new Error(`Unexpected command: ${command}`);
        });

        // 1. 缺 previewTier 的旧元数据：保守拒绝动图播放，绝不升格发 intent: "animated"。
        const missingTierItem = new Item(
            23,
            "missing-tier-gif-hash",
            ItemType.Image,
            "C:\\history\\missing-tier.gif",
            Date.now(),
        );
        const { container, rerender } = render(
            <ImagePreview
                item={missingTierItem}
                active={true}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );
        await waitFor(() => {
            expect(container.querySelector("img")).toHaveAttribute(
                "src",
                "asset://C:\\cache\\missing-tier-poster.png",
            );
        });
        await new Promise(resolve => window.setTimeout(resolve, 200));
        expect(invokeMock).not.toHaveBeenCalledWith(
            "resolve_history_media",
            expect.objectContaining({ intent: "animated" }),
        );

        // 2. 历史 Image 缺源返回 SourceMissing L2：明确不可重试，绝不渲染 Retry 按钮。
        const missingImageItem = new Item(
            24,
            "missing-source-image-hash",
            ItemType.Image,
            "C:\\history\\gone-image.gif",
            Date.now() + 1,
        );
        rerender(
            <ImagePreview
                item={missingImageItem}
                active={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );
        await waitFor(() => {
            const placeholder = container.querySelector("[data-image-preview-tier='metadataPlaceholderOnly']");
            expect(placeholder).not.toBeNull();
            expect(placeholder).toHaveAttribute("data-degrade-reason", "sourceMissing");
            expect(placeholder).toHaveTextContent("clipboard.degrade.sourceMissing");
        });
        expect(container.querySelector("[data-image-preview-failed='true']")).toBeNull();
        expect(container.querySelector("button")).toBeNull();

        // 3. 单图 File 源文件缺失（exists: false）：直接进入 SourceMissing L2 占位，无 Retry。
        const missingFileItem = new Item(
            25,
            "missing-source-file-hash",
            ItemType.File,
            JSON.stringify(["C:\\Downloads\\deleted.gif"]),
            Date.now() + 2,
        );
        const { container: fileContainer } = render(
            <ClipboardCardPreview
                item={missingFileItem}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                t={((key: string) => key) as never}
                onGifFormatChange={vi.fn()}
            />,
        );
        await waitFor(() => {
            const placeholder = fileContainer.querySelector("[data-image-preview-tier='metadataPlaceholderOnly']");
            expect(placeholder).not.toBeNull();
            expect(placeholder).toHaveAttribute("data-degrade-reason", "sourceMissing");
            expect(placeholder).toHaveTextContent("deleted.gif");
            expect(placeholder).toHaveTextContent("clipboard.degrade.sourceMissing");
        });
        expect(fileContainer.querySelector("img")).toBeNull();
        expect(fileContainer.querySelector("button")).toBeNull();
    });

    it("PR-3: loads static poster at 0ms for cold-focused GIF, waits 140ms for animated, and restores poster at 0ms on blur", async () => {
        vi.useFakeTimers();
        try {
            invokeMock.mockImplementation(async (command: string, args?: { intent?: string }) => {
                if (command === "resolve_history_media") {
                    const isAnim = args?.intent === "animated";
                    return {
                        assetPath: isAnim ? "C:\\cache\\cold-focus-anim.gif" : "C:\\cache\\cold-focus-poster.png",
                        metadata: {
                            schemaVersion: 2,
                            width: 120,
                            height: 120,
                            isGif: true,
                            isAnimatedGif: true,
                            frameCount: 4,
                            allFramesVerified: true,
                            previewTier: "autoPlayOnFocus",
                            degradeReason: "none",
                            sourceBytes: 2048,
                            previewLimited: false,
                            animationLimited: false,
                        },
                    };
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const item = new Item(301, "pr3-cold-focus", ItemType.Image, "C:\\history\\cold-focus.gif", Date.now());
            const { container, rerender } = render(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );

            // 0ms 微任务冲洗：冷焦点立即发起 card 静图加载展示静态首帧，绝不等待 140ms。
            await act(async () => {
                await vi.advanceTimersByTimeAsync(0);
            });
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\cold-focus-poster.png");
            expect(invokeMock).toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "card" }),
            );
            expect(invokeMock).not.toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "animated" }),
            );

            // 100ms 仍未满 140ms 防抖门槛，不发起 animated。
            await act(async () => {
                await vi.advanceTimersByTimeAsync(100);
            });
            expect(invokeMock).not.toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "animated" }),
            );

            // 满 140ms 后发起 animated 并切换为动图。
            await act(async () => {
                await vi.advanceTimersByTimeAsync(50);
            });
            expect(invokeMock).toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "animated" }),
            );
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\cold-focus-anim.gif");

            // 失焦后 0ms 立即同步还原静态首帧海报，绝不残留动图。
            rerender(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\cold-focus-poster.png");
        } finally {
            vi.useRealTimers();
        }
    });

    it("PR-3: FilePreview aligns with single-active 140ms focus autoplay and 0ms poster restore without refresh=true", async () => {
        vi.useFakeTimers();
        try {
            invokeMock.mockImplementation(async (command: string, args?: { intent?: string }) => {
                if (command === "file_preview_info") {
                    return {
                        kind: "single-preview",
                        paths: ["C:\\Downloads\\focus-file.gif"],
                        exists: true,
                        missing_paths: [],
                        display_path: "C:\\Downloads\\focus-file.gif",
                        secondary_text: "",
                        extension: "GIF",
                        preview_path: "C:\\Downloads\\focus-file.gif",
                        image_width: 80,
                        image_height: 80,
                    };
                }
                if (command === "resolve_history_media") {
                    const isAnim = args?.intent === "animated";
                    return {
                        assetPath: isAnim ? "C:\\cache\\file-anim.gif" : "C:\\cache\\file-poster.png",
                        metadata: {
                            schemaVersion: 2,
                            width: 80,
                            height: 80,
                            isGif: true,
                            isAnimatedGif: true,
                            frameCount: 6,
                            allFramesVerified: true,
                            previewTier: "autoPlayOnFocus",
                            degradeReason: "none",
                            sourceBytes: 4096,
                            previewLimited: false,
                            animationLimited: false,
                        },
                    };
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const fileItem = new Item(
                302,
                "pr3-file-gif",
                ItemType.File,
                JSON.stringify(["C:\\Downloads\\focus-file.gif"]),
                Date.now(),
            );
            const { container, rerender } = render(
                <ClipboardCardPreview
                    item={fileItem}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );

            await act(async () => {
                await vi.advanceTimersByTimeAsync(200);
            });
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\file-poster.png");
            expect(invokeMock).toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "card", refresh: false }),
            );
            expect(invokeMock).not.toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "animated" }),
            );

            // 获得全局单活跃焦点：100ms 未满不播，140ms 后切 animated（且 refresh=false）。
            rerender(
                <ClipboardCardPreview
                    item={fileItem}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => {
                await vi.advanceTimersByTimeAsync(100);
            });
            expect(invokeMock).not.toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "animated" }),
            );
            await act(async () => {
                await vi.advanceTimersByTimeAsync(50);
            });
            expect(invokeMock).toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "animated", refresh: false }),
            );
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\file-anim.gif");

            // 失去单活跃焦点：0ms 立即还原静态首帧。
            rerender(
                <ClipboardCardPreview
                    item={fileItem}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\file-poster.png");
        } finally {
            vi.useRealTimers();
        }
    });

    it("PR-3: prefetch-only card outside actual viewport never starts animated playback and stale animated replies never revive", async () => {
        vi.useFakeTimers();
        try {
            // 模拟双 IntersectionObserver：420px 预取区相交（isVisible=true），0px 真实视口不相交（isInViewport=false）。
            class SplitViewportObserver {
                private readonly callback: IntersectionObserverCallback;
                private readonly isPrefetch: boolean;
                constructor(callback: IntersectionObserverCallback, options?: IntersectionObserverInit) {
                    this.callback = callback;
                    this.isPrefetch = (options?.rootMargin || "").includes("420");
                }
                observe(target: Element) {
                    this.callback([{ isIntersecting: this.isPrefetch, target } as IntersectionObserverEntry], this as never);
                }
                disconnect() {}
                unobserve() {}
                takeRecords() { return []; }
                root = null;
                rootMargin = "";
                thresholds = [];
            }
            vi.stubGlobal("IntersectionObserver", SplitViewportObserver);

            invokeMock.mockImplementation(async (command: string, args?: { intent?: string }) => {
                if (command === "resolve_history_media") {
                    return {
                        assetPath: args?.intent === "animated" ? "C:\\cache\\offscreen-anim.gif" : "C:\\cache\\offscreen-poster.png",
                        metadata: {
                            schemaVersion: 2,
                            width: 100,
                            height: 100,
                            isGif: true,
                            isAnimatedGif: true,
                            frameCount: 3,
                            allFramesVerified: true,
                            previewTier: "autoPlayOnFocus",
                            degradeReason: "none",
                            sourceBytes: 1024,
                            previewLimited: false,
                            animationLimited: false,
                        },
                    };
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const offscreenItem = new Item(303, "pr3-offscreen", ItemType.Image, "C:\\history\\offscreen.gif", Date.now());
            const { container } = render(
                <ImagePreview
                    item={offscreenItem}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => {
                await vi.advanceTimersByTimeAsync(250);
            });
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\offscreen-poster.png");
            expect(invokeMock).not.toHaveBeenCalledWith(
                "resolve_history_media",
                expect.objectContaining({ intent: "animated" }),
            );

            // 切回正常可见视口，验证迟到过期 animated 回调在失焦后绝不复活。
            vi.stubGlobal("IntersectionObserver", ImmediateIntersectionObserver);
            let resolveLateAnimated!: (value: unknown) => void;
            invokeMock.mockImplementation((command: string, args?: { intent?: string }) => {
                if (command === "resolve_history_media") {
                    if (args?.intent === "animated") {
                        return new Promise(resolve => { resolveLateAnimated = resolve; });
                    }
                    return Promise.resolve({
                        assetPath: "C:\\cache\\late-poster.png",
                        metadata: {
                            schemaVersion: 2,
                            width: 100,
                            height: 100,
                            isGif: true,
                            isAnimatedGif: true,
                            frameCount: 3,
                            allFramesVerified: true,
                            previewTier: "autoPlayOnFocus",
                            degradeReason: "none",
                            sourceBytes: 1024,
                            previewLimited: false,
                            animationLimited: false,
                        },
                    });
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const lateItem = new Item(304, "pr3-late-reply", ItemType.Image, "C:\\history\\late-reply.gif", Date.now());
            const { container: lateContainer, rerender } = render(
                <ImagePreview
                    item={lateItem}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            // 先冲洗 0ms 静图微任务拿到 metadataAllowsAutoplay=true，再推进 150ms 触发 140ms 防抖发起 animated。
            await act(async () => {
                await vi.advanceTimersByTimeAsync(0);
            });
            await act(async () => {
                await vi.advanceTimersByTimeAsync(150);
            });
            expect(resolveLateAnimated).toBeTypeOf("function");

            // 动画回包尚未到达前失焦。
            rerender(
                <ImagePreview
                    item={lateItem}
                    active={false}
                    gifPlaybackActive={false}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => {
                resolveLateAnimated({
                    assetPath: "C:\\cache\\stale-anim-should-not-revive.gif",
                    metadata: {
                        schemaVersion: 2,
                        width: 100,
                        height: 100,
                        isGif: true,
                        isAnimatedGif: true,
                        frameCount: 3,
                        allFramesVerified: true,
                        previewTier: "autoPlayOnFocus",
                        degradeReason: "none",
                        sourceBytes: 1024,
                        previewLimited: false,
                        animationLimited: false,
                    },
                });
                await vi.advanceTimersByTimeAsync(10);
            });
            expect(lateContainer.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\late-poster.png");
        } finally {
            vi.useRealTimers();
        }
    });

    it("PR-3 R2: animated intent never uses stale frontend cache when same path is replaced by B (playable or L1 201-frame), and late A never pollutes cache", async () => {
        vi.useFakeTimers();
        try {
            const sharedPath = "C:\\history\\same-path-inplace.gif";
            let phase: "A" | "B_playable" | "B_l1_201" = "A";
            let animatedCalls = 0;

            invokeMock.mockImplementation(async (command: string, args?: { path?: string; intent?: string }) => {
                if (command === "resolve_history_media" && args?.path === sharedPath) {
                    if (args.intent === "animated") {
                        animatedCalls += 1;
                        if (phase === "A") {
                            return {
                                assetPath: "C:\\cache\\anim-sha-A.gif",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                                },
                            };
                        }
                        if (phase === "B_playable") {
                            return {
                                assetPath: "C:\\cache\\anim-sha-B.gif",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 6, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                                },
                            };
                        }
                        return {
                            assetPath: "",
                            metadata: {
                                schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                frameCount: 201, allFramesVerified: false, previewTier: "staticPosterOnly",
                                degradeReason: "tooManyFrames", sourceBytes: 1024, previewLimited: false, animationLimited: true,
                            },
                        };
                    }
                    if (phase === "B_l1_201") {
                        return {
                            assetPath: "C:\\cache\\poster-B-201.png",
                            metadata: {
                                schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                frameCount: 201, allFramesVerified: false, previewTier: "staticPosterOnly",
                                degradeReason: "tooManyFrames", sourceBytes: 1024, previewLimited: false, animationLimited: true,
                            },
                        };
                    }
                    return {
                        assetPath: phase === "A" ? "C:\\cache\\poster-A.png" : "C:\\cache\\poster-B.png",
                        metadata: {
                            schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                            frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                            degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                        },
                    };
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const item = new Item(401, "same-path-hash", ItemType.Image, sharedPath, Date.now());
            const { container, rerender } = render(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\anim-sha-A.gif");
            expect(animatedCalls).toBe(1);

            // 失焦后同路径原位替换为同长同 mtime 的可播 B，再次聚焦必须直连 Rust 拿到 B（绝不命中旧 A 缓存）。
            rerender(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            phase = "B_playable";
            rerender(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(animatedCalls).toBe(2);
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\anim-sha-B.gif");

            // 再次失焦并原位替换为 201 帧 L1 B：直连 Rust 收到 staticPosterOnly 后立即停播并刷新 B 静态海报，不残留 A。
            rerender(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            phase = "B_l1_201";
            rerender(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(animatedCalls).toBe(3);
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\poster-B-201.png");

            // 验证旧 A 迟到回包在 refreshKey 强刷后既不覆写画面，也不污染共享静态缓存。
            releaseHistoryMediaResources();
            let resolveStaleA!: (value: unknown) => void;
            let cardCallIndex = 0;
            invokeMock.mockImplementation((command: string) => {
                if (command === "resolve_history_media") {
                    cardCallIndex += 1;
                    if (cardCallIndex === 1) {
                        return new Promise(resolve => { resolveStaleA = resolve; });
                    }
                    return Promise.resolve({
                        assetPath: "C:\\cache\\fresh-B-after-refresh.png",
                        metadata: {
                            schemaVersion: 2, width: 64, height: 64, isGif: false, isAnimatedGif: false,
                            previewTier: "staticImage", degradeReason: "none", sourceBytes: 512,
                            previewLimited: false, animationLimited: false,
                        },
                    });
                }
                return Promise.reject(new Error(`Unexpected command: ${command}`));
            });

            const freshItem = new Item(402, "refresh-pollution-hash", ItemType.Image, "C:\\history\\pollute.gif", Date.now());
            const view1 = render(
                <ImagePreview
                    item={freshItem}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(resolveStaleA).toBeTypeOf("function");

            // refreshKey 递增作废旧路径版本并拉取新 B。
            view1.rerender(
                <ImagePreview
                    item={freshItem}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={1}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(view1.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\fresh-B-after-refresh.png");

            // 旧 A 迟到回包：绝不覆写画面，也绝不污染共享静态缓存。
            await act(async () => {
                resolveStaleA({
                    assetPath: "C:\\cache\\stale-A-should-never-cache.png",
                    metadata: {
                        schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                        previewTier: "autoPlayOnFocus", degradeReason: "none", sourceBytes: 512,
                        previewLimited: false, animationLimited: false,
                    },
                });
                await vi.advanceTimersByTimeAsync(0);
            });
            expect(view1.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\fresh-B-after-refresh.png");

            // 新挂同路径组件读取共享缓存时仍只能拿到新 B，绝不会拿到旧 A。
            const view2 = render(
                <ImagePreview
                    item={freshItem}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            expect(view2.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\fresh-B-after-refresh.png");
        } finally {
            vi.useRealTimers();
        }
    });

    it("PR-3 R2: enabling prefers-reduced-motion mid-playback stops GIF immediately in 0ms", async () => {
        vi.useFakeTimers();
        try {
            let reducedMatches = false;
            const listeners = new Set<() => void>();
            vi.stubGlobal("matchMedia", vi.fn(() => ({
                get matches() { return reducedMatches; },
                media: "(prefers-reduced-motion: reduce)",
                addEventListener: (_event: string, listener: () => void) => listeners.add(listener),
                removeEventListener: (_event: string, listener: () => void) => listeners.delete(listener),
            })));

            invokeMock.mockImplementation(async (command: string, args?: { intent?: string }) => {
                if (command === "resolve_history_media") {
                    return {
                        assetPath: args?.intent === "animated" ? "C:\\cache\\live-rm-anim.gif" : "C:\\cache\\live-rm-poster.png",
                        metadata: {
                            schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                            frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                            degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                        },
                    };
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const item = new Item(403, "live-rm-hash", ItemType.Image, "C:\\history\\live-rm.gif", Date.now());
            const { container } = render(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\live-rm-anim.gif");

            // 播放中动态切换系统“减弱动画”：0ms 立即回落静态海报。
            act(() => {
                reducedMatches = true;
                listeners.forEach(listener => listener());
            });
            expect(container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\live-rm-poster.png");
        } finally {
            vi.unstubAllGlobals();
            vi.useRealTimers();
        }
    });

    it("PR-3 R2: focus arbiter isolates keyboard A from hover B, filters jitter, falls back to A on leave, and blocks during unfocusable preview window", () => {
        const baseGate = {
            queueSelectionMode: false,
            tutorialActive: false,
            previewWindowOpen: false,
            panelEntered: true,
            windowFocused: true,
            cardsScrolling: false,
            cardDragging: false,
            draggingTab: false,
            overlayOpen: false,
            searchingOrComposing: false,
            reducedMotion: false,
        };

        // 1. 键选 A 并开启指针静止抑制态。
        let state = applyKeyboardSelection(createGifFocusArbiterState(), "card-A", true);
        expect(resolveActiveGifHash(state, "card-A", baseGate)).toBe("card-A");

        // 2. 静止鼠标首次重挂事件与 < 2px 微抖动：绝不抢夺焦点。
        const baseline = applyPointerHover(state, "card-B", { x: 100, y: 50 });
        expect(baseline.accepted).toBe(false);
        state = baseline.next;
        const jitter = applyPointerHover(state, "card-B", { x: 101, y: 50 });
        expect(jitter.accepted).toBe(false);
        state = jitter.next;
        expect(resolveActiveGifHash(state, "card-A", baseGate)).toBe("card-A");

        // 3. 真实移动 >= 2px 悬停 B：切权到 B，但独立保留 keyboardHash = A。
        const moved = applyPointerHover(state, "card-B", { x: 104, y: 50 });
        expect(moved.accepted).toBe(true);
        state = moved.next;
        expect(state.keyboardHash).toBe("card-A");
        expect(resolveActiveGifHash(state, "card-B", baseGate)).toBe("card-B");

        // 4. 非抢焦预览窗打开期间全周期阻断播放，即使主窗仍 windowFocused=true 也返回 null。
        expect(resolveActiveGifHash(state, "card-B", { ...baseGate, previewWindowOpen: true })).toBeNull();

        // 5. 指针移出全部卡片：立即回落到独立键选卡 A。
        state = applyPointerLeaveCards(state);
        expect(resolveActiveGifHash(state, "card-B", baseGate)).toBe("card-A");
    });

    it("PR-3 R3: same-path hot-cache swap updates poster to green B on blur and stops L1 re-query without 140ms loop", async () => {
        vi.useFakeTimers();
        try {
            let phase: "red-A" | "green-L0-B" | "green-L1-B" = "red-A";
            let cardCalls = 0;
            let animatedCalls = 0;
            invokeMock.mockImplementation(async (command: string, args?: { intent?: string }) => {
                if (command === "resolve_history_media") {
                    if (args?.intent === "card") {
                        cardCalls += 1;
                        return {
                            assetPath: "C:\\cache\\red-A-hot-poster.png",
                            metadata: {
                                schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                            },
                        };
                    }
                    if (args?.intent === "animated") {
                        animatedCalls += 1;
                        if (phase === "green-L0-B") {
                            return {
                                assetPath: "C:\\cache\\green-B-anim.gif",
                                cardAssetPath: "C:\\cache\\green-B-poster.png",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                                },
                            };
                        }
                        if (phase === "green-L1-B") {
                            return {
                                assetPath: "",
                                cardAssetPath: "C:\\cache\\green-L1-B-poster.png",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 201, allFramesVerified: true, previewTier: "staticPosterOnly",
                                    degradeReason: "tooManyFrames", sourceBytes: 1024, previewLimited: false, animationLimited: true,
                                },
                            };
                        }
                    }
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const item = new Item(410, "hot-swap-r3-hash", ItemType.Image, "C:\\history\\hot-swap-r3.gif", Date.now());
            const view = render(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\red-A-hot-poster.png");
            expect(cardCalls).toBe(1);

            // 1. 同路径原位换源为绿可播 L0 B，焦点满 140ms 后播放绿 B，失焦 0ms 还原绿 B 静态首帧（不再回退红 A）。
            phase = "green-L0-B";
            view.rerender(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\green-B-anim.gif");
            expect(animatedCalls).toBe(1);

            view.rerender(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\green-B-poster.png");

            // 2. 同路径原位换源为绿 201 帧 L1 B：140ms 后停播并直接刷新绿 L1 海报，不再发旧 card 请求，继续推进 600ms 无循环。
            phase = "green-L1-B";
            view.rerender(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\green-L1-B-poster.png");
            expect(cardCalls).toBe(1);
            expect(animatedCalls).toBe(2);

            await act(async () => { await vi.advanceTimersByTimeAsync(600); });
            expect(cardCalls).toBe(1);
            expect(animatedCalls).toBe(2);
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\green-L1-B-poster.png");
        } finally {
            vi.useRealTimers();
        }
    });

    it("PR-3 R3: late static card response cannot overwrite authoritative L2 placeholder or L1 green B state and cache", async () => {
        vi.useFakeTimers();
        try {
            let resolveStaleStaticCard: ((value: unknown) => void) | null = null;
            let cardCallIndex = 0;
            let animatedResultKind: "L2" | "L1" = "L2";
            invokeMock.mockImplementation((command: string, args?: { intent?: string }) => {
                if (command === "resolve_history_media") {
                    if (args?.intent === "card") {
                        cardCallIndex += 1;
                        if (cardCallIndex === 1) {
                            return Promise.resolve({
                                assetPath: "C:\\cache\\init-red-A.png",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                                },
                            });
                        }
                        // 第 2 次 card 请求（模拟 refreshKey 重拉旧静帧）挂起，晚于权威 animated 回包才到达。
                        return new Promise(resolve => {
                            resolveStaleStaticCard = resolve;
                        });
                    }
                    if (args?.intent === "animated") {
                        if (animatedResultKind === "L2") {
                            return Promise.resolve({
                                assetPath: "",
                                cardAssetPath: "",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 0, allFramesVerified: false, previewTier: "metadataPlaceholderOnly",
                                    degradeReason: "fileTooLarge", sourceBytes: 40_000_000,
                                    previewLimited: true, animationLimited: true,
                                },
                            });
                        }
                        return Promise.resolve({
                            assetPath: "",
                            cardAssetPath: "C:\\cache\\fresh-L1-green-B.png",
                            metadata: {
                                schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                frameCount: 201, allFramesVerified: true, previewTier: "staticPosterOnly",
                                degradeReason: "tooManyFrames", sourceBytes: 1024,
                                previewLimited: false, animationLimited: true,
                            },
                        });
                    }
                }
                return Promise.reject(new Error(`Unexpected command: ${command}`));
            });

            // 子用例 A：迟到旧静帧晚于权威 L2 占位回包到达 -> 绝不反盖 L2 占位也不污染共享缓存。
            const itemL2 = new Item(411, "out-of-order-l2-hash", ItemType.Image, "C:\\history\\ooo-l2.gif", Date.now());
            const viewL2 = render(
                <ImagePreview
                    item={itemL2}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(viewL2.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\init-red-A.png");

            // 触发 refreshKey=1 挂起旧 card，同时激活焦点让 animated 在 140ms 后先行返回 L2 占位。
            viewL2.rerender(
                <ImagePreview
                    item={itemL2}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={1}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(viewL2.container.querySelector("[data-image-preview-limited='true']")).not.toBeNull();
            expect(viewL2.container.querySelector("img")).toBeNull();
            expect(resolveStaleStaticCard).toBeTypeOf("function");

            // 放行更早发出的旧静态红 A 回包：必须被递增后的静态代际彻底丢弃。
            await act(async () => {
                resolveStaleStaticCard!({
                    assetPath: "C:\\cache\\stale-red-A-must-drop.png",
                    metadata: {
                        schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                        frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                        degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                    },
                });
                await vi.advanceTimersByTimeAsync(0);
            });
            expect(viewL2.container.querySelector("[data-image-preview-limited='true']")).not.toBeNull();
            expect(viewL2.container.querySelector("img")).toBeNull();

            // 子用例 B：迟到旧静帧晚于权威 L1 绿 B 回包到达 -> 保持绿 B 且共享缓存绝不被红 A 污染。
            releaseHistoryMediaResources();
            cardCallIndex = 0;
            resolveStaleStaticCard = null;
            animatedResultKind = "L1";
            const itemL1 = new Item(412, "out-of-order-l1-hash", ItemType.Image, "C:\\history\\ooo-l1.gif", Date.now());
            const viewL1 = render(
                <ImagePreview
                    item={itemL1}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            viewL1.rerender(
                <ImagePreview
                    item={itemL1}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={1}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(viewL1.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\fresh-L1-green-B.png");

            await act(async () => {
                resolveStaleStaticCard!({
                    assetPath: "C:\\cache\\stale-red-A-must-not-pollute.png",
                    metadata: {
                        schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                        frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                        degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                    },
                });
                await vi.advanceTimersByTimeAsync(0);
            });
            expect(viewL1.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\fresh-L1-green-B.png");

            // 新挂载同路径组件读取共享缓存仍命中绿 L1 B，绝不命中迟到红 A。
            const viewL1Fresh = render(
                <ImagePreview
                    item={itemL1}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            expect(viewL1Fresh.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\fresh-L1-green-B.png");
        } finally {
            vi.useRealTimers();
        }
    });

    it("PR-3 R3: 1px pointer jitter over card B after keyboard-selecting A keeps selection on A, skips B hover preview, and Enter pastes A", () => {
        let focusState = applyKeyboardSelection(createGifFocusArbiterState(), "card-A", true);
        let selectedHash = "card-A";
        const hoverPreviewEnters: string[] = [];
        const pastedHashes: string[] = [];

        const simulateHover = (hash: string, point: { x: number; y: number }) =>
            dispatchPointerHoverWithArbiter(focusState, hash, point, {
                onStateChange: next => {
                    focusState = next;
                },
                onAcceptedHover: () => {
                    selectedHash = hash;
                    hoverPreviewEnters.push(hash);
                },
            });

        // 1. 键选 A 后指针落在 B 上先建立基线，再微移 1px：两次均必须被仲裁器拒绝。
        expect(simulateHover("card-B", { x: 200, y: 80 })).toBe(false);
        expect(simulateHover("card-B", { x: 201, y: 80 })).toBe(false);
        expect(selectedHash).toBe("card-A");
        expect(hoverPreviewEnters).toEqual([]);

        // 2. 此时按 Enter：通过真实 clipboardKeyDownAction 判定 paste-selected，严格粘贴 A。
        const action = clipboardKeyDownAction(new KeyboardEvent("keydown", { key: "Enter" }), {
            contextMenuOpen: false,
            isMac: false,
            pasteAsTextShortcut: "Shift+Enter",
            quickInputEnabled: true,
            searchHasText: false,
            searchComposing: false,
            searchInput: null,
            searchOpen: false,
            tabQuickSelectEnabled: true,
        });
        expect(action).toEqual({ type: "paste-selected", plainText: false });
        if (action?.type === "paste-selected") {
            pastedHashes.push(selectedHash);
        }
        expect(pastedHashes).toEqual(["card-A"]);
    });

    it("PR-3 R4: ImagePreview transient empty cardAssetPath on L1 swap drops red A, skips empty cache, shows retryable failure (not still preview), recovers green B, and stays distinct from L2", async () => {
        vi.useFakeTimers();
        try {
            let phase: "red-A" | "transient-fail-L1-B" | "recovered-L1-B" = "red-A";
            let cardCalls = 0;
            let animatedCalls = 0;
            const l1GreenMeta = {
                schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                frameCount: 201, allFramesVerified: true, previewTier: "staticPosterOnly",
                degradeReason: "tooManyFrames", sourceBytes: 1024, previewLimited: false, animationLimited: true,
            };
            invokeMock.mockImplementation(async (command: string, args?: { path?: string; intent?: string }) => {
                if (command === "resolve_history_media") {
                    if (args?.path === "C:\\history\\transient-img-l2.gif") {
                        if (args?.intent === "card") {
                            return {
                                assetPath: "C:\\cache\\red-A-for-l2.png",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                                },
                            };
                        }
                        return {
                            assetPath: "",
                            cardAssetPath: "",
                            metadata: {
                                schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                frameCount: 0, allFramesVerified: false, previewTier: "metadataPlaceholderOnly",
                                degradeReason: "fileTooLarge", sourceBytes: 40_000_000,
                                previewLimited: true, animationLimited: true,
                            },
                        };
                    }
                    if (args?.intent === "card") {
                        cardCalls += 1;
                        if (phase === "red-A") {
                            return {
                                assetPath: "C:\\cache\\red-A-transient.png",
                                metadata: {
                                    schemaVersion: 2, width: 64, height: 64, isGif: true, isAnimatedGif: true,
                                    frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 1024, previewLimited: false, animationLimited: false,
                                },
                            };
                        }
                        if (phase === "transient-fail-L1-B") {
                            return { assetPath: "", metadata: l1GreenMeta };
                        }
                        return { assetPath: "C:\\cache\\green-B-recovered.png", metadata: l1GreenMeta };
                    }
                    if (args?.intent === "animated") {
                        animatedCalls += 1;
                        return { assetPath: "", cardAssetPath: "", metadata: l1GreenMeta };
                    }
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const item = new Item(420, "transient-img-hash", ItemType.Image, "C:\\history\\transient-img.gif", Date.now());
            const view = render(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\red-A-transient.png");
            expect(cardCalls).toBe(1);

            // 1. 同路径原位替换为同长同 mtime 201 帧 L1 绿 B 且新 PNG 落盘瞬态失败（显式 cardAssetPath === ""）。
            phase = "transient-fail-L1-B";
            view.rerender(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(animatedCalls).toBe(1);
            // 立即撤下旧红 A，绝不显示 L2 占位或正常 Still preview 提示，而是显示可重试失败 UI。
            expect(view.container.querySelector("img")).toBeNull();
            expect(view.container.querySelector("[data-image-preview-failed='true']")).not.toBeNull();
            expect(view.container.querySelector("[data-image-preview-limited='true']")).toBeNull();
            expect(view.container.textContent).not.toContain("clipboard.stillPreview");

            // 校验空串绝未写入共享静态缓存：新挂载同路径组件必须发起真实 card 请求而非命中空串缓存。
            const callsBeforeProbeMount = cardCalls;
            const probeMount = render(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(cardCalls).toBe(callsBeforeProbeMount + 1);
            expect(probeMount.container.querySelector("[data-image-preview-failed='true']")).not.toBeNull();
            probeMount.unmount();

            // 2. 解除写入故障并触发用户重试：恢复展示绿 B 与 Still preview，无失败 UI。
            phase = "recovered-L1-B";
            const retryButton = view.container.querySelector("[data-image-preview-failed='true'] button") as HTMLButtonElement;
            expect(retryButton).not.toBeNull();
            await act(async () => {
                fireEvent.click(retryButton);
                await vi.advanceTimersByTimeAsync(0);
            });
            expect(view.container.querySelector("[data-image-preview-failed='true']")).toBeNull();
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\green-B-recovered.png");
            expect(view.container.textContent).toContain("clipboard.stillPreview");

            // 3. 失焦及重挂后始终稳态展示绿 B（绝不回退红 A），推进 600ms 无重复请求循环。
            const cardCallsAfterRecover = cardCalls;
            const animCallsAfterRecover = animatedCalls;
            view.rerender(
                <ImagePreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\green-B-recovered.png");
            const remounted = render(
                <ImagePreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(600); });
            expect(remounted.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\green-B-recovered.png");
            expect(cardCalls).toBe(cardCallsAfterRecover);
            expect(animatedCalls).toBe(animCallsAfterRecover);

            // 4. 明确 L2 占位（metadataPlaceholderOnly）与非 L2 瞬态失败清晰区分：显示 L2 占位且无重试按钮。
            const itemL2 = new Item(421, "transient-img-l2-hash", ItemType.Image, "C:\\history\\transient-img-l2.gif", Date.now());
            const viewL2 = render(
                <ImagePreview
                    item={itemL2}
                    active={true}
                    gifPlaybackActive={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(viewL2.container.querySelector("[data-image-preview-limited='true']")).not.toBeNull();
            expect(viewL2.container.querySelector("[data-image-preview-failed='true']")).toBeNull();
            expect(viewL2.container.querySelector("img")).toBeNull();
        } finally {
            vi.useRealTimers();
        }
    });

    it("PR-3 R4: FilePreview transient empty cardAssetPath on L1 swap drops red A, skips empty cache, shows retryable failure (not still preview), recovers green B, and stays distinct from L2", async () => {
        vi.useFakeTimers();
        try {
            let phase: "red-A" | "transient-fail-L1-B" | "recovered-L1-B" = "red-A";
            let cardCalls = 0;
            let animatedCalls = 0;
            const l1GreenMeta = {
                schemaVersion: 2, width: 80, height: 80, isGif: true, isAnimatedGif: true,
                frameCount: 201, allFramesVerified: true, previewTier: "staticPosterOnly",
                degradeReason: "tooManyFrames", sourceBytes: 2048, previewLimited: false, animationLimited: true,
            };
            invokeMock.mockImplementation(async (command: string, args?: { content?: string; path?: string; intent?: string }) => {
                if (command === "file_preview_info") {
                    const targetPath = args?.content || "C:\\history\\file-transient.gif";
                    return {
                        kind: "single-preview",
                        paths: [targetPath],
                        exists: true,
                        missing_paths: [],
                        display_path: targetPath,
                        secondary_text: "2.0 KB",
                        extension: "gif",
                        preview_path: targetPath,
                        contains_directories: false,
                        image_width: 80,
                        image_height: 80,
                    };
                }
                if (command === "resolve_history_media") {
                    if (args?.path === "C:\\history\\file-transient-l2.gif") {
                        if (args?.intent === "card") {
                            return {
                                assetPath: "C:\\cache\\file-red-A-for-l2.png",
                                metadata: {
                                    schemaVersion: 2, width: 80, height: 80, isGif: true, isAnimatedGif: true,
                                    frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 2048, previewLimited: false, animationLimited: false,
                                },
                            };
                        }
                        return {
                            assetPath: "",
                            cardAssetPath: "",
                            metadata: {
                                schemaVersion: 2, width: 80, height: 80, isGif: true, isAnimatedGif: true,
                                frameCount: 0, allFramesVerified: false, previewTier: "metadataPlaceholderOnly",
                                degradeReason: "fileTooLarge", sourceBytes: 40_000_000,
                                previewLimited: true, animationLimited: true,
                            },
                        };
                    }
                    if (args?.intent === "card") {
                        cardCalls += 1;
                        if (phase === "red-A") {
                            return {
                                assetPath: "C:\\cache\\file-red-A-transient.png",
                                metadata: {
                                    schemaVersion: 2, width: 80, height: 80, isGif: true, isAnimatedGif: true,
                                    frameCount: 4, allFramesVerified: true, previewTier: "autoPlayOnFocus",
                                    degradeReason: "none", sourceBytes: 2048, previewLimited: false, animationLimited: false,
                                },
                            };
                        }
                        if (phase === "transient-fail-L1-B") {
                            return { assetPath: "", metadata: l1GreenMeta };
                        }
                        return { assetPath: "C:\\cache\\file-green-B-recovered.png", metadata: l1GreenMeta };
                    }
                    if (args?.intent === "animated") {
                        animatedCalls += 1;
                        return { assetPath: "", cardAssetPath: "", metadata: l1GreenMeta };
                    }
                }
                throw new Error(`Unexpected command: ${command}`);
            });

            const item = new Item(422, "transient-file-hash", ItemType.File, "C:\\history\\file-transient.gif", Date.now());
            const view = render(
                <ClipboardCardPreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\file-red-A-transient.png");
            expect(cardCalls).toBe(1);

            // 1. 同路径原位替换为同长同 mtime 201 帧 L1 绿 B 且新 PNG 落盘瞬态失败（显式 cardAssetPath === ""）。
            phase = "transient-fail-L1-B";
            view.rerender(
                <ClipboardCardPreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(animatedCalls).toBe(1);
            expect(view.container.querySelector("img")).toBeNull();
            expect(view.container.querySelector("[data-file-preview-failed='true']")).not.toBeNull();
            expect(view.container.querySelector("[data-image-preview-limited='true']")).toBeNull();
            expect(view.container.textContent).not.toContain("clipboard.stillPreview");

            // 验证空串绝未写入共享静态缓存：重挂同路径文件卡会发起新 card 请求而非命中空串。
            const callsBeforeProbe = cardCalls;
            const probeView = render(
                <ClipboardCardPreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            expect(cardCalls).toBe(callsBeforeProbe + 1);
            expect(probeView.container.querySelector("[data-file-preview-failed='true']")).not.toBeNull();
            probeView.unmount();

            // 2. 解除写入故障并点击重试按钮：恢复展示绿 B 与 Still preview。
            phase = "recovered-L1-B";
            const retryButton = view.container.querySelector("[data-file-preview-failed='true'] button") as HTMLButtonElement;
            expect(retryButton).not.toBeNull();
            await act(async () => {
                fireEvent.click(retryButton);
                await vi.advanceTimersByTimeAsync(0);
            });
            expect(view.container.querySelector("[data-file-preview-failed='true']")).toBeNull();
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\file-green-B-recovered.png");
            expect(view.container.textContent).toContain("clipboard.stillPreview");

            // 3. 失焦及重挂后始终稳态展示绿 B（绝不回退红 A），推进 600ms 无重复请求循环。
            const cardCallsAfterRecover = cardCalls;
            const animCallsAfterRecover = animatedCalls;
            view.rerender(
                <ClipboardCardPreview
                    item={item}
                    active={false}
                    gifPlaybackActive={false}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            expect(view.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\file-green-B-recovered.png");
            const remounted = render(
                <ClipboardCardPreview
                    item={item}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(600); });
            expect(remounted.container.querySelector("img")).toHaveAttribute("src", "asset://C:\\cache\\file-green-B-recovered.png");
            expect(cardCalls).toBe(cardCallsAfterRecover);
            expect(animatedCalls).toBe(animCallsAfterRecover);

            // 4. 明确 L2 占位（metadataPlaceholderOnly）与非 L2 瞬态失败清晰区分。
            const itemL2 = new Item(423, "transient-file-l2-hash", ItemType.File, "C:\\history\\file-transient-l2.gif", Date.now());
            const viewL2 = render(
                <ClipboardCardPreview
                    item={itemL2}
                    active={true}
                    gifPlaybackActive={true}
                    refreshKey={0}
                    searchQuery=""
                    mediaPlaybackReady={true}
                    t={((key: string) => key) as never}
                    onGifFormatChange={vi.fn()}
                />,
            );
            await act(async () => { await vi.advanceTimersByTimeAsync(0); });
            await act(async () => { await vi.advanceTimersByTimeAsync(150); });
            expect(viewL2.container.querySelector("[data-image-preview-limited='true']")).not.toBeNull();
            expect(viewL2.container.querySelector("[data-file-preview-failed='true']")).toBeNull();
            expect(viewL2.container.querySelector("img")).toBeNull();
        } finally {
            vi.useRealTimers();
        }
    });
});
