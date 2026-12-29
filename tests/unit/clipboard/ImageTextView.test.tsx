import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ImageTextView from "../../../src/clipboard/ImageTextView";
import AppThemeProvider from "../../../src/ui/AppThemeProvider";
import { MotionTestProvider } from "../../../src/ui/motion/MotionTestProvider";
import { clipboardKeyDownAction } from "../../../src/clipboard/clipboardKeyboard";

const { invoke, emitTo, listen } = vi.hoisted(() => ({ invoke: vi.fn(), emitTo: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke, convertFileSrc: (path: string) => `asset://${path}` }));
vi.mock("@tauri-apps/api/event", () => ({ emitTo, listen }));

const t = (key: string, params?: Record<string, string | number>) =>
    params?.percent !== undefined ? `${key}:${params.percent}` : key;
const complete = { status: "complete", text: "发票 invoice 2048", error: null };
const pending = { status: "pending", text: "", error: null };

function show(hash = "image", onClose = vi.fn(), imagePath = "") {
    return render(<AppThemeProvider><MotionTestProvider><ImageTextView hash={hash} imagePath={imagePath} t={t} onClose={onClose} /></MotionTestProvider></AppThemeProvider>);
}

const listeners = new Map<string, (event: { payload: unknown }) => void>();
const emitEvent = (name: string, payload: unknown) => act(() => { listeners.get(name)?.({ payload }); });

beforeEach(() => {
    listeners.clear();
    invoke.mockReset();
    emitTo.mockReset().mockResolvedValue(undefined);
    listen.mockReset().mockImplementation(async (name: string, handler: (event: { payload: unknown }) => void) => {
        listeners.set(name, handler);
        return () => { listeners.delete(name); };
    });
});
afterEach(() => { cleanup(); vi.unstubAllEnvs(); vi.restoreAllMocks(); vi.useRealTimers(); });

describe("Image text view in the shared preview window", () => {
    it("keeps system OCR without model controls or requests in the Mac App Store", async () => {
        vi.stubEnv("VITE_MAC_APP_STORE", "1");
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        invoke.mockResolvedValue(complete);
        show();
        expect(await screen.findByRole("textbox")).toHaveValue(complete.text);
        expect(screen.getByTestId("ocr-engine-badge")).toHaveTextContent("ocr.engineMac");
        expect(screen.queryByTestId("ocr-inline-upgrade-hint")).toBeNull();
        expect(invoke).not.toHaveBeenCalledWith("ocr_model_status");
        expect(listeners.has("ocr-model-progress")).toBe(false);
    });

    it("loads the comparison image through the existing bounded preview pipeline", async () => {
        invoke.mockImplementation((command: string) => Promise.resolve(command === "resolve_history_media"
            ? { assetPath: "bounded.png" } : complete));
        show("image", vi.fn(), "original.png");
        const image = await screen.findByRole("img", { name: "type.image" });
        await waitFor(() => expect(image).toHaveAttribute("src", "asset://bounded.png"));
        expect(invoke).toHaveBeenCalledWith("resolve_history_media", { path: "original.png", intent: "preview" });
        expect(screen.getByRole("textbox")).toHaveValue(complete.text);
        expect(invoke.mock.calls.every(([command]) => ["recognize_image_text", "resolve_history_media"].includes(command))).toBe(true);
    });

    it("copies the latest edited draft without saving OCR data and keeps an empty draft editable", async () => {
        invoke.mockResolvedValue(complete);
        show();
        const field = await screen.findByRole("textbox");
        expect(field).not.toHaveAttribute("readonly");
        fireEvent.change(field, { target: { value: "" } });
        expect(field).toHaveValue("");
        expect(screen.getByRole("button", { name: "ocr.copy" })).toBeDisabled();
        fireEvent.change(field, { target: { value: "校正后的文字 😀\nnew line" } });
        await userEvent.click(screen.getByRole("button", { name: "ocr.copy" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("record_text_history", { content: "校正后的文字 😀\nnew line" }));
        expect(invoke).toHaveBeenCalledWith("copy", { item: "校正后的文字 😀\nnew line", itemType: "Text", hash: null });
        expect(invoke.mock.calls.every(([command]) => ["recognize_image_text", "copy", "record_text_history"].includes(command))).toBe(true);
    });

    it("does not let recognition completion replace a draft already edited by the user", async () => {
        invoke.mockResolvedValueOnce({ ...pending, text: "cached words" }).mockResolvedValueOnce(complete);
        show();
        const field = await screen.findByRole("textbox");
        fireEvent.change(field, { target: { value: "my correction" } });
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("get_image_ocr", { hash: "image" }));
        await waitFor(() => expect(screen.queryByText("ocr.recognizing")).not.toBeInTheDocument());
        expect(field).toHaveValue("my correction");
    });

    it("discards unsaved edits when a new reading session opens", async () => {
        invoke.mockResolvedValue(complete);
        const view = show();
        const field = await screen.findByRole("textbox");
        fireEvent.change(field, { target: { value: "local draft" } });
        invoke.mockResolvedValue({ ...complete, text: "second image text" });
        view.rerender(<AppThemeProvider><MotionTestProvider><ImageTextView hash="second" imagePath="" t={t} onClose={vi.fn()} /></MotionTestProvider></AppThemeProvider>);
        await waitFor(() => expect(screen.getByRole("textbox")).toHaveValue("second image text"));
    });

    it("records the click-time snapshot even when the user edits again before copying completes", async () => {
        let finishCopy!: () => void;
        const copy = new Promise<void>(resolve => { finishCopy = resolve; });
        invoke.mockImplementation((command: string) => command === "copy" ? copy : Promise.resolve(complete));
        show();
        const field = await screen.findByRole("textbox");
        fireEvent.change(field, { target: { value: "copy this version" } });
        await userEvent.click(screen.getByRole("button", { name: "ocr.copy" }));
        fireEvent.change(field, { target: { value: "later edit" } });
        await act(async () => { finishCopy(); });
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("record_text_history", { content: "copy this version" }));
        expect(field).toHaveValue("later edit");
    });

    it("keeps text editable and copyable when the comparison image is unavailable", async () => {
        invoke.mockImplementation((command: string) => command === "resolve_history_media"
            ? Promise.reject("missing image") : Promise.resolve(complete));
        show("image", vi.fn(), "deleted.png");
        await screen.findByText("ocr.imageMissing");
        const field = await screen.findByRole("textbox");
        fireEvent.change(field, { target: { value: "corrected text" } });
        await userEvent.click(screen.getByRole("button", { name: "ocr.copy" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("record_text_history", { content: "corrected text" }));
    });

    it("records full copied OCR text as new clipboard history", async () => {
        invoke.mockResolvedValue(complete);
        show();
        await screen.findByRole("textbox");
        await userEvent.click(screen.getByRole("button", { name: "ocr.copy" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("record_text_history", { content: complete.text }));
        await waitFor(() => expect(emitTo).toHaveBeenCalledWith("clipboard", "listen_new_clipboard", ""));
    });

    it("copies selected Unicode OCR text through the native path before recording history", async () => {
        const text = "前缀😀 发票\ninvoice 2048";
        let finishCopy!: () => void;
        const nativeCopy = new Promise<void>(resolve => { finishCopy = resolve; });
        invoke.mockImplementation((command: string) => command === "copy"
            ? nativeCopy : Promise.resolve({ ...complete, text }));
        show();
        const field = await screen.findByRole("textbox") as HTMLTextAreaElement;
        const start = text.indexOf("😀");
        const end = text.indexOf(" 2048");
        field.focus();
        field.setSelectionRange(start, end);
        const setData = vi.fn();
        expect(fireEvent.copy(field, { clipboardData: { setData } })).toBe(false);
        expect(setData).not.toHaveBeenCalled();
        expect(invoke).toHaveBeenCalledWith("copy", { item: text.slice(start, end), itemType: "Text", hash: null });
        expect(invoke).not.toHaveBeenCalledWith("record_text_history", expect.anything());
        expect(emitTo).not.toHaveBeenCalled();
        await act(async () => { finishCopy(); });
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("record_text_history", { content: text.slice(start, end) }));
        await waitFor(() => expect(emitTo).toHaveBeenCalledWith("clipboard", "listen_new_clipboard", ""));
        expect(field).toHaveFocus();
        expect([field.selectionStart, field.selectionEnd]).toEqual([start, end]);
    });

    it("does not record a selected copy when the native clipboard write fails", async () => {
        invoke.mockImplementation((command: string) => command === "copy"
            ? Promise.reject("clipboard busy") : Promise.resolve(complete));
        show();
        const field = await screen.findByRole("textbox") as HTMLTextAreaElement;
        field.setSelectionRange(0, 2);
        fireEvent.copy(field, { clipboardData: { setData: vi.fn() } });
        expect(await screen.findByRole("alert")).toHaveTextContent("ocr.copyFailed");
        expect(invoke).not.toHaveBeenCalledWith("record_text_history", expect.anything());
        expect(emitTo).not.toHaveBeenCalled();
        expect(field).toHaveValue(complete.text);
    });

    it("shows pending work immediately, then displays editable text without copying automatically", async () => {
        invoke.mockResolvedValueOnce(pending).mockResolvedValueOnce(complete);
        show();
        expect(screen.getByText("ocr.recognizing")).toBeInTheDocument();
        expect(screen.getByRole("button", { name: "ocr.copy" })).toBeDisabled();
        const text = await screen.findByRole("textbox", { name: "ocr.title" });
        await waitFor(() => expect(text).toHaveValue(complete.text));
        expect(text).not.toHaveAttribute("readonly");
        expect(invoke.mock.calls.map(call => call[0])).toEqual(["recognize_image_text", "get_image_ocr"]);
    });

    it("offers three neutral icon/text actions and keeps focus during copying", async () => {
        invoke.mockResolvedValue(complete);
        show();
        await screen.findByRole("textbox");
        expect(screen.getByLabelText("ocr.title", { selector: "textarea" })).toHaveValue(complete.text);
        expect(screen.queryByRole("heading")).not.toBeInTheDocument();
        expect(screen.getAllByRole("button")).toHaveLength(3);
        expect(screen.getByRole("button", { name: "ocr.retry" })).toBeEnabled();
        for (const button of screen.getAllByRole("button")) {
            expect(button).toHaveClass("MuiButton-textInherit");
            expect(button.querySelector("svg")).not.toBeNull();
        }
        await userEvent.click(screen.getByRole("button", { name: "ocr.copy" }));
        expect(invoke).toHaveBeenCalledWith("copy", { item: complete.text, itemType: "Text", hash: null });
        await waitFor(() => expect(screen.getByRole("button", { name: "ocr.copy" })).toBeEnabled());
        expect(screen.getByRole("button", { name: "common.close" })).toHaveFocus();
    });

    it("supports explicit retry without showing redundant stale notice and protects edited drafts", async () => {
        invoke.mockResolvedValueOnce({ ...complete, stale_engine: true }).mockResolvedValueOnce({ ...complete, text: "updated" });
        show();
        await screen.findByDisplayValue(complete.text);
        expect(screen.queryByText("ocr.stale")).not.toBeInTheDocument();
        expect(invoke).toHaveBeenCalledWith("recognize_image_text", { hash: "image", force: false });
        await userEvent.click(screen.getByRole("button", { name: "ocr.retry" }));
        expect(invoke).toHaveBeenCalledWith("recognize_image_text", { hash: "image", force: true });
        const field = await screen.findByDisplayValue("updated");
        fireEvent.change(field, { target: { value: "draft" } });
        expect(screen.getByRole("button", { name: "ocr.retry" })).toBeDisabled();
    });

    it.each(["model_unavailable", "language_unavailable", "unsupported", "resource_limit", "timeout", "failed"])("explains %s inside the view with retry available", async error => {
        invoke.mockResolvedValue({ status: "failed", text: "", error });
        show();
        expect(await screen.findByRole("alert")).toHaveTextContent(`ocr.${error}`);
        expect(screen.getAllByRole("button")).toHaveLength(3);
        expect(screen.getByRole("button", { name: "ocr.retry" })).toBeEnabled();
        expect(screen.getByRole("button", { name: "ocr.copy" })).toBeDisabled();
    });

    it("handles empty recognition separately from an error", async () => {
        invoke.mockResolvedValue({ status: "empty", text: "", error: null });
        show();
        expect(await screen.findByText("ocr.empty")).toBeInTheDocument();
        expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    });

    it("displays clipboard copy failure without losing the recognized text", async () => {
        invoke.mockImplementation((command: string) => command === "copy" ? Promise.reject("clipboard busy") : Promise.resolve(complete));
        show();
        await screen.findByRole("textbox");
        await userEvent.click(screen.getByRole("button", { name: "ocr.copy" }));
        expect(await screen.findByRole("alert")).toHaveTextContent("ocr.copyFailed");
        expect(screen.getByRole("textbox")).toHaveValue(complete.text);
    });

    it("stops polling when closed and ignores late responses", async () => {
        vi.useFakeTimers();
        let resolve: (value: typeof complete) => void = () => {};
        invoke.mockImplementation(() => new Promise(done => { resolve = done; }));
        const view = show();
        view.unmount();
        await act(async () => { resolve(complete); await vi.advanceTimersByTimeAsync(2000); });
        expect(invoke).toHaveBeenCalledTimes(1);
    });

    it("keeps Space, Enter, Tab and Escape inside the dialog", async () => {
        invoke.mockResolvedValue(complete);
        const onClose = vi.fn();
        show("image", onClose);
        await screen.findByRole("textbox");
        const close = screen.getByRole("button", { name: "common.close" });
        for (const key of [" ", "Enter", "Tab", "Escape"]) {
            const event = new KeyboardEvent("keydown", { key, bubbles: true });
            Object.defineProperty(event, "target", { value: close });
            expect(clipboardKeyDownAction(event, {
                contextMenuOpen: false, isMac: false, quickInputEnabled: true,
                searchHasText: false, searchComposing: false, searchInput: null,
                searchOpen: false, tabQuickSelectEnabled: true,
            })).toBeNull();
        }
        await userEvent.click(close);
        expect(onClose).toHaveBeenCalledOnce();
    });

    it("does not start reading OCR while the preview layer is inactive", () => {
        render(<MotionTestProvider><ImageTextView hash="image" imagePath="" t={t} onClose={vi.fn()} active={false} /></MotionTestProvider>);
        expect(invoke).not.toHaveBeenCalled();
    });

    it.each(["Win32", "MacIntel"])("shows engine badge and dismissible upgrade hint consistently on %s, switches immediately when model is ready", async platform => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue(platform);
        const mac = platform === "MacIntel";
        let currentEngine: "system" | "local_ppocr_v5" = "system";
        invoke.mockImplementation(async (command: string, args?: { force?: boolean; engine?: "system" | "local_ppocr_v5" }) => {
            if (command === "ocr_model_status") return { stage: "ready", downloadedBytes: 100, totalBytes: 100 };
            if (command === "get_config") return JSON.stringify({ image_ocr_engine: currentEngine, ocr_upgrade_hint_dismissed: false });
            if (command === "set_image_ocr_engine") {
                currentEngine = args?.engine ?? "local_ppocr_v5";
                return undefined;
            }
            if (command === "recognize_image_text") {
                return {
                    status: "complete",
                    text: args?.force ? "PP-OCRv5 高精度结果" : "系统默认结果",
                    error: null,
                    stale_engine: false,
                    engine: currentEngine,
                    record_engine: currentEngine,
                };
            }
            return undefined;
        });

        show();
        expect(await screen.findByTestId("ocr-engine-badge")).toHaveTextContent(mac ? "ocr.engineMac" : "ocr.engineWindows");
        expect(await screen.findByTestId("ocr-inline-upgrade-hint")).toBeVisible();
        const switchBtn = screen.getByRole("button", { name: "ocr.switchAndRetry" });

        // 模型已就绪：点击零弹窗直接切换设置并 force=true 重新识别，随后自动隐藏引导条并刷新引擎标签。
        await userEvent.click(switchBtn);
        expect(screen.queryByRole("dialog", { name: "ocr.downloadConfirmTitle" })).not.toBeInTheDocument();
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("set_image_ocr_engine", { engine: "local_ppocr_v5" }));
        await waitFor(() => expect(invoke).toHaveBeenCalledWith("recognize_image_text", { hash: "image", force: true }));
        await waitFor(() => expect(screen.getByRole("textbox")).toHaveValue("PP-OCRv5 高精度结果"));
        expect(screen.getByTestId("ocr-engine-badge")).toHaveTextContent("ocr.enginePpocr");
        expect(screen.queryByTestId("ocr-inline-upgrade-hint")).not.toBeInTheDocument();
    });

    it("handles confirm -> inline download -> cancel/retry -> auto re-recognize and keeps background download alive on unmount", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        let resolveDownload!: () => void;
        let rejectDownload!: (reason?: unknown) => void;
        let currentEngine: "system" | "local_ppocr_v5" = "system";

        invoke.mockImplementation(async (command: string, args?: { force?: boolean }) => {
            if (command === "ocr_model_status") return { stage: "missing", downloadedBytes: 0, totalBytes: 0 };
            if (command === "get_config") return JSON.stringify({ image_ocr_engine: currentEngine, ocr_upgrade_hint_dismissed: false });
            if (command === "download_ocr_model") {
                return new Promise<void>((resolve, reject) => {
                    resolveDownload = resolve;
                    rejectDownload = reject;
                });
            }
            if (command === "cancel_ocr_model") return undefined;
            if (command === "recognize_image_text") {
                return {
                    status: "complete",
                    text: args?.force ? "PP-OCRv5 结果" : "Windows 内置结果",
                    error: null,
                    stale_engine: false,
                    engine: currentEngine,
                    record_engine: currentEngine,
                };
            }
            return undefined;
        });

        const view = show();
        const useBtn = await screen.findByRole("button", { name: "ocr.usePpocr" });
        await userEvent.click(useBtn);

        // 1 步轻确认弹窗，明确说明体积与自动切换。
        expect(await screen.findByText("ocr.downloadConfirmTitle")).toBeVisible();
        expect(screen.getByText("ocr.inlineDownloadConfirmDesc")).toBeVisible();
        await userEvent.click(screen.getByRole("button", { name: "ocr.downloadAndSwitch" }));
        await waitFor(() => expect(screen.queryByText("ocr.downloadConfirmTitle")).not.toBeInTheDocument());

        // 原地变形为行内进度条 + 取消按钮；正文与复制按钮始终可用。
        expect(invoke).toHaveBeenCalledWith("download_ocr_model");
        emitEvent("ocr-model-progress", { stage: "downloading", downloadedBytes: 64, totalBytes: 100 });
        expect(await screen.findByRole("progressbar")).toHaveAttribute("aria-valuenow", "64");
        expect(screen.getByText("ocr.inlineDownloading:64")).toBeVisible();
        expect(screen.getByRole("button", { name: "ocr.copy" })).toBeEnabled();

        // 取消下载不改设置并回到引导态。
        await userEvent.click(screen.getByRole("button", { name: "common.cancel" }));
        expect(invoke).toHaveBeenCalledWith("cancel_ocr_model");
        await act(async () => {
            emitEvent("ocr-model-progress", { stage: "cancelled", downloadedBytes: 64, totalBytes: 100 });
            rejectDownload("cancelled");
        });
        expect(await screen.findByRole("button", { name: "ocr.usePpocr" })).toBeVisible();
        expect(screen.getByTestId("ocr-engine-badge")).toHaveTextContent("ocr.engineWindows");

        // 再次发起并模拟网络失败 -> 点击重试不再弹出确认框 -> 下载完成自动切换并重识。
        await userEvent.click(screen.getByRole("button", { name: "ocr.usePpocr" }));
        await userEvent.click(await screen.findByRole("button", { name: "ocr.downloadAndSwitch" }));
        await waitFor(() => expect(screen.queryByText("ocr.downloadConfirmTitle")).not.toBeInTheDocument());
        await act(async () => {
            emitEvent("ocr-model-progress", { stage: "error", downloadedBytes: 10, totalBytes: 100, error: "network down" });
            rejectDownload("network down");
        });
        expect(await screen.findByTestId("ocr-inline-download-error")).toHaveTextContent("network down");
        await userEvent.click(screen.getByRole("button", { name: "common.retry" }));
        expect(screen.queryByText("ocr.downloadConfirmTitle")).not.toBeInTheDocument();

        currentEngine = "local_ppocr_v5";
        await act(async () => {
            emitEvent("ocr-model-progress", { stage: "ready", downloadedBytes: 100, totalBytes: 100 });
            emitEvent("ocr-engine-changed", "local_ppocr_v5");
            resolveDownload();
        });
        await waitFor(() => expect(screen.getByRole("textbox")).toHaveValue("PP-OCRv5 结果"));
        expect(screen.getByTestId("ocr-engine-badge")).toHaveTextContent("ocr.enginePpocr");

        // 验证中途关闭窗口绝不调用 cancel_ocr_model。
        invoke.mockClear();
        view.unmount();
        expect(invoke).not.toHaveBeenCalledWith("cancel_ocr_model");
    });

    it("protects drafts both before switching and when edited mid-download", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        let resolveDownload!: () => void;
        invoke.mockImplementation(async (command: string) => {
            if (command === "ocr_model_status") return { stage: "missing", downloadedBytes: 0, totalBytes: 0 };
            if (command === "get_config") return JSON.stringify({ image_ocr_engine: "system", ocr_upgrade_hint_dismissed: false });
            if (command === "download_ocr_model") return new Promise<void>(resolve => { resolveDownload = resolve; });
            if (command === "recognize_image_text") return { ...complete, engine: "system", record_engine: "system" };
            return undefined;
        });

        show();
        const field = await screen.findByRole("textbox");
        fireEvent.change(field, { target: { value: "手改草稿" } });
        await userEvent.click(await screen.findByRole("button", { name: "ocr.usePpocr" }));
        // 切换前存在手改草稿：先弹覆盖确认框。
        expect(await screen.findByText("ocr.overwriteDraftTitle")).toBeVisible();
        await userEvent.click(screen.getByRole("button", { name: "ocr.overwriteAndRetry" }));
        // 确认后进入下载轻确认框。
        expect(await screen.findByText("ocr.downloadConfirmTitle")).toBeVisible();
        await userEvent.click(screen.getByRole("button", { name: "ocr.downloadAndSwitch" }));

        // 下载中途用户再次编辑文本：下载完成后引擎切至 PP-OCRv5，但不覆盖草稿且展示温和提示。
        fireEvent.change(field, { target: { value: "下载途中新编辑" } });
        await act(async () => {
            emitEvent("ocr-model-progress", { stage: "ready", downloadedBytes: 100, totalBytes: 100 });
            emitEvent("ocr-engine-changed", "local_ppocr_v5");
            resolveDownload();
        });
        expect(await screen.findByTestId("ocr-draft-kept-notice")).toHaveTextContent("ocr.draftKeptNotice");
        expect(field).toHaveValue("下载途中新编辑");
        expect(invoke).not.toHaveBeenCalledWith("recognize_image_text", { hash: "image", force: true });
    });

    it("persists hint dismissal for normal results while always showing rescue hint on empty/language_unavailable and hides on unsupported macOS", async () => {
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("Win32");
        invoke.mockImplementation(async (command: string) => {
            if (command === "ocr_model_status") return { stage: "missing", downloadedBytes: 0, totalBytes: 0 };
            if (command === "get_config") return JSON.stringify({ image_ocr_engine: "system", ocr_upgrade_hint_dismissed: false });
            if (command === "dismiss_ocr_upgrade_hint") return undefined;
            if (command === "recognize_image_text") return { ...complete, engine: "system", record_engine: "system" };
            return undefined;
        });

        show();
        expect(await screen.findByTestId("ocr-inline-upgrade-hint")).toBeVisible();
        await userEvent.click(screen.getByRole("button", { name: "ocr.dismissHint" }));
        expect(invoke).toHaveBeenCalledWith("dismiss_ocr_upgrade_hint");
        expect(screen.queryByTestId("ocr-inline-upgrade-hint")).not.toBeInTheDocument();

        // 已关闭常规提示后，空结果依然展示急救引导。
        cleanup();
        invoke.mockImplementation(async (command: string) => {
            if (command === "ocr_model_status") return { stage: "missing", downloadedBytes: 0, totalBytes: 0 };
            if (command === "get_config") return JSON.stringify({ image_ocr_engine: "system", ocr_upgrade_hint_dismissed: true });
            if (command === "recognize_image_text") return { status: "empty", text: "", error: null, stale_engine: false, engine: "system", record_engine: "system" };
            return undefined;
        });
        show();
        expect(await screen.findByTestId("ocr-inline-upgrade-hint")).toHaveTextContent("ocr.inlineHintRescue");

        // model_unavailable 允许就地重新下载。
        cleanup();
        invoke.mockImplementation(async (command: string) => {
            if (command === "ocr_model_status") return { stage: "missing", downloadedBytes: 0, totalBytes: 0 };
            if (command === "get_config") return JSON.stringify({ image_ocr_engine: "local_ppocr_v5", ocr_upgrade_hint_dismissed: true });
            if (command === "recognize_image_text") return { status: "failed", text: "", error: "model_unavailable", stale_engine: false, engine: "local_ppocr_v5", record_engine: "local_ppocr_v5" };
            return undefined;
        });
        show();
        expect(await screen.findByTestId("ocr-inline-repair-hint")).toBeVisible();
        expect(screen.getByRole("button", { name: "ocr.redownload" })).toBeVisible();

        // macOS < 13.3（unsupported）隐藏升级条。
        cleanup();
        vi.spyOn(window.navigator, "platform", "get").mockReturnValue("MacIntel");
        invoke.mockImplementation(async (command: string) => {
            if (command === "ocr_model_status") return { stage: "unsupported", downloadedBytes: 0, totalBytes: 0 };
            if (command === "get_config") return JSON.stringify({ image_ocr_engine: "system", ocr_upgrade_hint_dismissed: false });
            if (command === "recognize_image_text") return { ...complete, engine: "system", record_engine: "system" };
            return undefined;
        });
        show();
        await screen.findByRole("textbox");
        expect(screen.getByTestId("ocr-engine-badge")).toHaveTextContent("ocr.engineMac");
        expect(screen.queryByTestId("ocr-inline-upgrade-hint")).not.toBeInTheDocument();
    });
});
