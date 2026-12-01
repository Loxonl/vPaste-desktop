import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Item, ItemType } from "../../../src/clipboard/Item";
import ClipboardCardPreview, { releaseHistoryMediaResources } from "../../../src/clipboard/ClipboardCardPreview";

const { invokeMock } = vi.hoisted(() => ({
    invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
    convertFileSrc: (path: string) => `asset://${path}`,
    invoke: invokeMock,
}));

const sampleMediaResponse = {
    assetPath: "/cache/link-thumb.png",
    metadata: {
        width: 640,
        height: 360,
        isGif: false,
        sourceBytes: 2048,
        previewLimited: false,
        animationLimited: false,
    },
};

function renderLinkCard(item: Item, linkAutoPreview: boolean, searchQuery = "") {
    return render(
        <ClipboardCardPreview
            item={item}
            active={false}
            refreshKey={0}
            searchQuery={searchQuery}
            mediaPlaybackReady={false}
            linkAutoPreview={linkAutoPreview}
            t={key => key}
            onGifFormatChange={vi.fn()}
        />,
    );
}

describe("ClipboardCardPreview link cards", () => {
    beforeEach(() => {
        invokeMock.mockReset();
        releaseHistoryMediaResources();
        invokeMock.mockImplementation(async (command: string) => {
            if (command === "resolve_history_media") {
                return sampleMediaResponse;
            }
            return null;
        });
    });

    afterEach(() => {
        cleanup();
    });

    it("renders the media placeholder when link auto preview is enabled", () => {
        const item = new Item(
            1,
            "link-enabled",
            ItemType.Link,
            "https://example.com:8080/preview",
            Date.now(),
        );
        const { container } = renderLinkCard(item, true);

        expect(container.querySelector('[class*="link-preview-media"]')).not.toBeNull();
        expect(screen.getByText("example.com:8080")).toBeInTheDocument();
        expect(screen.getByText("https://example.com:8080/preview")).toBeInTheDocument();
    });

    it("removes the media block and skips loading cached link thumbnails when link auto preview is disabled", async () => {
        const item = new Item(
            2,
            "link-disabled",
            ItemType.Link,
            "https://example.com/docs/guide|||/tmp/cached-preview.png|||Example Docs",
            Date.now(),
        );
        const { container, rerender } = renderLinkCard(item, false);

        expect(container.querySelector('[class*="link-preview-media"]')).toBeNull();
        expect(container.querySelector('[class*="compact"]')).not.toBeNull();
        expect(screen.getByText("Example Docs")).toBeInTheDocument();
        expect(screen.getByText("https://example.com/docs/guide")).toBeInTheDocument();
        expect(invokeMock).not.toHaveBeenCalled();

        rerender(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                linkAutoPreview={true}
                t={key => key}
                onGifFormatChange={vi.fn()}
            />,
        );

        expect(container.querySelector('[class*="link-preview-media"]')).not.toBeNull();
        await waitFor(() => {
            expect(invokeMock).toHaveBeenCalledWith("resolve_history_media", expect.objectContaining({
                path: "/tmp/cached-preview.png",
            }));
        });
    });

    it("handles repeated toggle cycles without letting stale in-flight media resolutions leak into disabled state", async () => {
        let resolveFirstRequest: ((value: typeof sampleMediaResponse) => void) | null = null;
        invokeMock.mockImplementationOnce(() => new Promise(resolve => {
            resolveFirstRequest = resolve;
        }));

        const item = new Item(
            3,
            "link-toggle-race",
            ItemType.Link,
            "https://example.org/article|||/tmp/race-preview.png|||Example Article",
            Date.now(),
        );
        const { container, rerender } = renderLinkCard(item, true);

        expect(invokeMock).toHaveBeenCalledTimes(1);

        // 在异步缩略图解析返回前切为关闭态
        rerender(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                linkAutoPreview={false}
                t={key => key}
                onGifFormatChange={vi.fn()}
            />,
        );

        expect(container.querySelector('[class*="link-preview-media"]')).toBeNull();
        expect(container.querySelector("img")).toBeNull();

        // 旧请求此时完成，不得污染已关闭的卡片
        resolveFirstRequest?.(sampleMediaResponse);
        await Promise.resolve();
        expect(container.querySelector('[class*="link-preview-media"]')).toBeNull();
        expect(container.querySelector("img")).toBeNull();

        // 再次开启应能正常恢复缩略图显示
        rerender(
            <ClipboardCardPreview
                item={item}
                active={false}
                refreshKey={0}
                searchQuery=""
                mediaPlaybackReady={false}
                linkAutoPreview={true}
                t={key => key}
                onGifFormatChange={vi.fn()}
            />,
        );

        await waitFor(() => {
            const img = container.querySelector("img");
            expect(img).not.toBeNull();
            expect(img?.getAttribute("src")).toBe("asset:///cache/link-thumb.png");
        });
    });

    it("renders compact link fallbacks safely for empty titles, bare domains, schemeless, hostless, malformed and very long URLs", () => {
        const longUrl = `https://example.com/archive/${"segment-".repeat(32)}?ref=preview`;
        const cases = [
            {
                id: 10,
                hash: "link-bare-domain",
                content: "https://example.com",
                expectedTitle: "example.com",
                expectedUrl: "https://example.com",
            },
            {
                id: 11,
                hash: "link-empty-title-with-cache",
                content: "https://docs.example.org/reference|||/tmp/ignored.png|||",
                expectedTitle: "docs.example.org",
                expectedUrl: "https://docs.example.org/reference",
            },
            {
                id: 12,
                hash: "link-no-scheme",
                content: "example.com/docs/getting-started",
                expectedTitle: "example.com/docs/getting-started",
                expectedUrl: "example.com/docs/getting-started",
            },
            {
                id: 13,
                hash: "link-malformed",
                content: "http://[::1",
                expectedTitle: "http://[::1",
                expectedUrl: "http://[::1",
            },
            {
                id: 14,
                hash: "link-hostless-mailto",
                content: "mailto:support@example.com",
                expectedTitle: "mailto:support@example.com",
                expectedUrl: "mailto:support@example.com",
            },
            {
                id: 15,
                hash: "link-long-url",
                content: longUrl,
                expectedTitle: "example.com",
                expectedUrl: longUrl,
            },
        ];

        for (const testCase of cases) {
            const item = new Item(
                testCase.id,
                testCase.hash,
                ItemType.Link,
                testCase.content,
                Date.now(),
            );
            const { container, unmount } = renderLinkCard(item, false);
            const titleNode = container.querySelector('[class*="link-preview-title"]');
            const urlNode = container.querySelector('[class*="link-preview-url"]');

            expect(container.querySelector('[class*="link-preview-media"]')).toBeNull();
            expect(container.querySelector('[class*="compact"]')).not.toBeNull();
            expect(titleNode?.textContent).toBe(testCase.expectedTitle);
            expect(urlNode?.textContent).toBe(testCase.expectedUrl);
            unmount();
        }

        expect(invokeMock).not.toHaveBeenCalled();
    });
});
