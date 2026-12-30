import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fireEvent, render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Item, ItemType } from "../../../src/clipboard/Item";
import ClipboardCardPreview, { ImagePreview, releaseHistoryMediaResources } from "../../../src/clipboard/ClipboardCardPreview";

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
});
