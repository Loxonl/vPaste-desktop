import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import Preview from "../../../src/clipboard/Preview";
import type { FilePreviewInfo } from "../../../src/clipboard/itemPresentation";
import { MotionTestProvider } from "../../../src/ui/motion/MotionTestProvider";
import { motionDurationsMs, motionTokens } from "../../../src/ui/motion";
import userEvent from "@testing-library/user-event";

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), emitTo: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke, convertFileSrc: (path: string) => `asset://${path}` }));
vi.mock("@tauri-apps/api/event", () => ({ listen: tauri.listen, emitTo: tauri.emitTo }));
vi.mock("@tauri-apps/plugin-log", () => ({ error: vi.fn() }));
vi.mock("../../../src/lang", () => ({ useLanguage: () => ({ t: (key: string) => key }) }));

let listeners: Map<string, (event: { payload: unknown }) => void>;
const emit = (name: string, payload?: unknown) => act(() => listeners.get(name)?.({ payload }));
const text = (id: number, content: string, direction = 0) => ({
    request_id: id, item_type: "Text", content, navigation_direction: direction,
});

beforeAll(async () => { await import("../../../src/clipboard/ImageTextView"); });

beforeEach(() => {
    listeners = new Map();
    tauri.listen.mockReset().mockImplementation(async (name, callback) => {
        listeners.set(name, callback);
        return () => listeners.delete(name);
    });
    tauri.emitTo.mockReset().mockResolvedValue(undefined);
    tauri.invoke.mockReset().mockImplementation(async (command: string) => {
        if (command === "commit_preview_window") return true;
        if (command === "history_image_metadata") return { isGif: false, width: 320, height: 200 };
        return undefined;
    });
});
afterEach(cleanup);

describe("continuous preview session", () => {
    it("opens the macOS OCR editor unpinned", async () => {
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "commit_preview_window") return true;
            if (command === "recognize_image_text") return { status: "complete", text: "Recognized text", error: null };
            return undefined;
        });
        render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", { request_id: 1, item_type: "ImageText", content: "image", protect_image_text_draft: true });
        await screen.findByDisplayValue("Recognized text");
        expect(screen.getByRole("button", { name: "preview.pin" })).toHaveAttribute("aria-pressed", "false");
    });

    it("keeps a macOS OCR draft until the user confirms discarding it", async () => {
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "commit_preview_window") return true;
            if (command === "recognize_image_text") return { status: "complete", text: "Recognized text", error: null };
            return undefined;
        });
        render(<MotionTestProvider reducedMotion="always"><Preview /></MotionTestProvider>);
        const openOcr = (request_id: number) => emit("preview-item", {
            request_id, item_type: "ImageText", content: "image", protect_image_text_draft: true,
        });
        openOcr(1);
        const editor = await screen.findByDisplayValue("Recognized text");
        fireEvent.change(editor, { target: { value: "My draft" } });
        const user = userEvent.setup();
        await user.click(screen.getByRole("button", { name: "common.close" }));
        expect(tauri.invoke).not.toHaveBeenCalledWith("hide_preview_window");
        expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
        await user.click(screen.getByRole("button", { name: "editor.keepEditing" }));
        await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
        expect(editor).toHaveValue("My draft");

        fireEvent.keyDown(editor, { key: "Escape" });
        expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
        await user.keyboard("{Escape}");
        await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
        expect(editor).toHaveValue("My draft");

        emit("preview-close-requested");
        expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
        await user.click(screen.getByRole("button", { name: "editor.discard" }));
        expect(tauri.invoke).toHaveBeenCalledWith("hide_preview_window");
        emit("preview-clear");
        openOcr(2);
        const reopened = await screen.findByDisplayValue("Recognized text");
        tauri.invoke.mockClear();
        fireEvent.keyDown(reopened, { key: "Escape" });
        expect(tauri.invoke).toHaveBeenCalledWith("hide_preview_window");
        await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
    });

    it("commits the shared image-text window while OCR is loading and releases it on clear", async () => {
        let finishOcr!: (result: { status: string; text: string; error: null }) => void;
        const ocr = new Promise(resolve => { finishOcr = resolve; });
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "commit_preview_window") return true;
            if (command === "recognize_image_text") return ocr;
            return undefined;
        });
        render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", { request_id: 1, item_type: "ImageText", content: "image" });
        await screen.findByRole("dialog", { name: "ocr.title" }, { timeout: 4000 });
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("commit_preview_window", expect.objectContaining({ requestId: 1 })));
        expect(screen.getByText("ocr.recognizing")).toBeInTheDocument();
        const pin = await screen.findByRole("button", { name: "preview.unpin" });
        expect(pin).toHaveAttribute("aria-pressed", "true");
        await userEvent.click(pin);
        expect(tauri.invoke).toHaveBeenCalledWith("set_preview_pinned", { pinned: false });
        await userEvent.click(screen.getByRole("button", { name: "preview.pin" }));
        expect(tauri.invoke).toHaveBeenCalledWith("set_preview_pinned", { pinned: true });
        for (const key of [" ", "ArrowLeft", "ArrowRight", "Tab"]) fireEvent.keyDown(window, { key });
        fireEvent.keyDown(window, { key: "Tab", ctrlKey: true });
        expect(tauri.invoke).not.toHaveBeenCalledWith("preview_navigate_selection", expect.anything());
        expect(tauri.invoke).not.toHaveBeenCalledWith("hide_preview_window");
        fireEvent.keyDown(window, { key: "Escape" });
        expect(tauri.invoke).toHaveBeenCalledWith("hide_preview_window");
        emit("preview-clear");
        await act(async () => { finishOcr({ status: "complete", text: "stale result", error: null }); });
        expect(screen.queryByText("stale result")).not.toBeInTheDocument();
        emit("preview-item", text(2, "Ordinary preview"));
        await waitFor(() => expect(screen.getByText("Ordinary preview").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        expect(screen.getByRole("button", { name: "preview.pin" })).toBeInTheDocument();
    });

    it("leaves text navigation and copy keys to the OCR field and closes through its primary action", async () => {
        tauri.invoke.mockImplementation(async (command: string) => command === "commit_preview_window" ? true
            : command === "recognize_image_text" ? { status: "complete", text: "中文 recognized text", error: null } : undefined);
        render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", { request_id: 1, item_type: "ImageText", content: "image" });
        const field = await screen.findByRole("textbox", { name: "ocr.title" });
        for (const key of ["ArrowLeft", "ArrowRight", "Tab", " "]) fireEvent.keyDown(field, { key });
        expect(tauri.invoke).not.toHaveBeenCalledWith("preview_navigate_selection", expect.anything());
        expect(screen.getAllByRole("button")).toHaveLength(4);
        expect(screen.getByRole("button", { name: "ocr.retry" })).toBeEnabled();
        await userEvent.click(screen.getByRole("button", { name: "common.close" }));
        expect(tauri.invoke).toHaveBeenCalledWith("hide_preview_window");
    });

    it.each(["never", "always"] as const)("clears pin and content before reusing the page (reduced motion: %s)", async reducedMotion => {
        const user = userEvent.setup();
        render(<MotionTestProvider reducedMotion={reducedMotion}><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "Closed content"));
        await waitFor(() => expect(screen.getByText("Closed content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        await user.click(screen.getByRole("button", { name: "preview.pin" }));
        expect(screen.getByRole("button", { name: "preview.unpin" })).toHaveAttribute("aria-pressed", "true");
        emit("preview-clear");
        expect(screen.queryByText("Closed content")).not.toBeInTheDocument();
        expect(screen.getByRole("button", { name: "preview.pin" })).toHaveAttribute("aria-pressed", "false");
        emit("preview-item", text(3, "Reopened content"));
        await waitFor(() => expect(screen.getByText("Reopened content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        expect(screen.queryByText("Closed content")).not.toBeInTheDocument();
    });

    it("routes preview navigation through the active main-panel backend", async () => {
        render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "Backend navigation"));
        await screen.findByText("Backend navigation");
        fireEvent.keyDown(window, { key: "ArrowRight" });
        expect(tauri.invoke).toHaveBeenCalledWith("preview_navigate_selection", { direction: 1, key: "ArrowRight" });
        fireEvent.keyDown(window, { key: "Tab", ctrlKey: true, shiftKey: true });
        expect(tauri.invoke).toHaveBeenCalledWith("preview_navigate_selection", { direction: -1, key: "Tab", ctrlKey: true });
        expect(tauri.emitTo).not.toHaveBeenCalledWith("clipboard", "preview-navigate-selection", expect.anything());
    });

    it("routes hover retention through the active main-panel backend", async () => {
        const { container } = render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", { ...text(1, "Hover retention"), hover: true });
        await waitFor(() => expect(screen.getByText("Hover retention").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        fireEvent.mouseEnter(container.firstElementChild!);
        expect(tauri.invoke).toHaveBeenCalledWith("preview_pointer_changed", { inside: true });
        fireEvent.mouseLeave(container.firstElementChild!);
        expect(tauri.invoke).toHaveBeenCalledWith("preview_pointer_changed", { inside: false });
    });

    it("does not close on repeated Space but closes on the next physical press", () => {
        render(<MotionTestProvider><Preview /></MotionTestProvider>);
        fireEvent.keyDown(window, { key: " ", repeat: true });
        expect(tauri.invoke).not.toHaveBeenCalledWith("hide_preview_window");
        fireEvent.keyDown(window, { key: " " });
        expect(tauri.invoke).toHaveBeenCalledWith("hide_preview_window");
    });

    it("passes the authoritative navigation direction and shared geometry timing to the native commit", async () => {
        render(<MotionTestProvider reducedMotion="always"><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "First"));
        await waitFor(() => expect(screen.getByText("First").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        emit("preview-item", text(2, "Next", 1));
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("commit_preview_window", {
            requestId: 2, reducedMotion: true, durationMs: motionDurationsMs.standard, easing: motionTokens.easing.enter,
        }));
        expect(screen.getByText("Next").closest("[data-preview-direction]"))
            .toHaveAttribute("data-preview-direction", "forward");
        expect(screen.getByText("Next").closest("[data-preview-phase]"))
            .not.toHaveAttribute("inert");
    });

    it("reports a text file read failure after loading its file information", async () => {
        tauri.invoke.mockImplementation(async (command: string) => {
            if (command === "commit_preview_window") return true;
            if (command === "file_preview_info") return {
                kind: "text-preview",
                paths: ["vanished.txt"],
                exists: true,
                missing_paths: [],
                display_path: "vanished.txt",
                secondary_text: "",
                extension: "txt",
                preview_path: "",
            } satisfies FilePreviewInfo;
            if (command === "read_preview_text_file") throw new Error("File removed after lookup");
            return undefined;
        });
        render(<MotionTestProvider reducedMotion="always"><Preview /></MotionTestProvider>);
        emit("preview-item", { request_id: 1, item_type: "File", content: '["vanished.txt"]' });
        const feedback = await screen.findByText("clipboard.previewFailed");
        await waitFor(() => expect(feedback.closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
    });

    it("reports unavailable formatting even when the replacement text matches", async () => {
        render(<MotionTestProvider reducedMotion="always"><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "Same text"));
        await waitFor(() => expect(screen.getByText("Same text").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        expect(screen.queryByRole("status")).not.toBeInTheDocument();

        emit("preview-item", { ...text(2, "Same text"), has_rich_format: true });
        expect(await screen.findByRole("status")).toHaveTextContent("preview.richFormatUnavailable");

        emit("preview-item", { ...text(3, "Same text"), has_rich_format: true, rich_html: "<strong>Restored text</strong>" });
        await waitFor(() => expect(screen.getByText("Restored text").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        await waitFor(() => expect(screen.queryByRole("status")).not.toBeInTheDocument());
    });

    it("reuses an unchanged viewer and requests native animation only in normal motion mode", async () => {
        render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "Same content"));
        await waitFor(() => expect(screen.getByText("Same content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        const viewer = screen.getByText("Same content");
        emit("preview-item", text(2, "Same content"));
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("commit_preview_window", expect.objectContaining({
            requestId: 2, reducedMotion: false,
        })));
        expect(screen.getByText("Same content")).toBe(viewer);
        expect(document.querySelectorAll("[data-preview-phase]")).toHaveLength(1);
    });

    it.each(["never", "always"] as const)("retains the outgoing layer until its own exit animation completes (reduced motion: %s)", async reducedMotion => {
        render(<MotionTestProvider reducedMotion={reducedMotion}><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "Outgoing"));
        await waitFor(() => expect(screen.getByText("Outgoing").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        // A current layer can still be entering at opacity zero; test the exit of a fully visible viewer.
        await waitFor(() => expect(screen.getByText("Outgoing").closest("[data-preview-phase]"))
            .toHaveStyle({ opacity: "1" }));
        emit("preview-item", text(2, "Incoming"));
        await waitFor(() => expect(screen.getByText("Incoming").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        const outgoing = screen.getByText("Outgoing").closest("[data-preview-phase]");
        expect(outgoing).toHaveAttribute("data-preview-phase", "exiting");
        expect(outgoing).toHaveAttribute("inert");
        expect(outgoing).toHaveAttribute("aria-hidden", "true");
        await waitFor(() => expect(screen.queryByText("Outgoing")).not.toBeInTheDocument());
    });

    it("keeps the current viewer when a native commit is rejected", async () => {
        render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "Pinned content"));
        await waitFor(() => expect(screen.getByText("Pinned content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        tauri.invoke.mockImplementation(async (command: string) => command === "commit_preview_window" ? false : undefined);
        emit("preview-item", text(2, "Rejected content"));
        await waitFor(() => expect(screen.queryByText("Rejected content")).not.toBeInTheDocument());
        expect(screen.getByText("Pinned content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current");
    });

    it("keeps the current content until the next image loads and discards a superseded image", async () => {
        const { container } = render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", text(1, "Existing content"));
        await waitFor(() => expect(screen.getByText("Existing content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        emit("preview-item", { request_id: 2, item_type: "Image", content: "slow.png", preview_asset_path: "slow.png" });
        await waitFor(() => expect(container.querySelector('img[src="asset://slow.png"]')).not.toBeNull());
        const slowImage = container.querySelector('img[src="asset://slow.png"]')!;
        expect(screen.getByText("Existing content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current");
        expect(tauri.invoke).not.toHaveBeenCalledWith("commit_preview_window", expect.objectContaining({ requestId: 2 }));
        emit("preview-item", text(3, "Latest content"));
        await waitFor(() => expect(screen.getByText("Latest content").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        fireEvent.load(slowImage);
        expect(tauri.invoke).not.toHaveBeenCalledWith("commit_preview_window", expect.objectContaining({ requestId: 2 }));
        expect(container.querySelectorAll("[data-preview-phase]").length).toBeLessThanOrEqual(2);
    });

    it("commits a prepared image only after its load event", async () => {
        const { container } = render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", { request_id: 1, item_type: "Image", content: "ready.png", preview_asset_path: "ready.png" });
        await waitFor(() => expect(container.querySelector('img[src="asset://ready.png"]')).not.toBeNull());
        expect(tauri.invoke).not.toHaveBeenCalledWith("commit_preview_window", expect.anything());
        fireEvent.load(container.querySelector("img")!);
        await waitFor(() => expect(tauri.invoke).toHaveBeenCalledWith("commit_preview_window", expect.objectContaining({ requestId: 1 })));
    });

    it("cancels pending content when the preview closes and ignores older native requests", async () => {
        const { container } = render(<MotionTestProvider><Preview /></MotionTestProvider>);
        emit("preview-item", text(5, "Newest"));
        await waitFor(() => expect(screen.getByText("Newest").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        emit("preview-item", text(4, "Obsolete"));
        expect(screen.queryByText("Obsolete")).not.toBeInTheDocument();
        emit("preview-item", { request_id: 6, item_type: "Image", content: "closed.png", preview_asset_path: "closed.png" });
        await waitFor(() => expect(container.querySelector("img")).not.toBeNull());
        const image = container.querySelector("img")!;
        emit("preview-clear");
        fireEvent.load(image);
        expect(tauri.invoke).not.toHaveBeenCalledWith("commit_preview_window", expect.objectContaining({ requestId: 6 }));
        expect(screen.queryByText("Newest")).not.toBeInTheDocument();
    });

    it.each(["never", "always"] as const)("keeps a warm reopened item when a closed image finishes late (reduced motion: %s)", async reducedMotion => {
        const { container } = render(<MotionTestProvider reducedMotion={reducedMotion}><Preview /></MotionTestProvider>);
        emit("preview-item", { request_id: 1, item_type: "Image", content: "closed.png", preview_asset_path: "closed.png" });
        await waitFor(() => expect(container.querySelector("img")).not.toBeNull());
        const image = container.querySelector("img")!;
        emit("preview-clear");
        emit("preview-item", text(3, "New session"));
        await waitFor(() => expect(screen.getByText("New session").closest("[data-preview-phase]"))
            .toHaveAttribute("data-preview-phase", "current"));
        fireEvent.load(image);
        expect(tauri.invoke).not.toHaveBeenCalledWith("commit_preview_window", expect.objectContaining({ requestId: 1 }));
        expect(screen.getByText("New session")).toBeInTheDocument();
        expect(container.querySelector("img")).toBeNull();
    });
});
