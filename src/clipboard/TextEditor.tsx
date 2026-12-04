import { useEffect, useRef, useState } from "react";
import Button from "@mui/material/Button";
import TextField from "@mui/material/TextField";
import CloseIcon from "@mui/icons-material/Close";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { notifyAuxiliaryWindowReady } from "../auxiliaryWindowReady";
import { useLanguage } from "../lang";
import { loadAndApplyTheme } from "../theme";
import { ConfirmDialog } from "../ui/ConfirmDialog";
import { OperationStatus } from "../ui/OperationStatus";
import { ToolbarIconButton } from "../ui/ToolbarIconButton";
import { prepareRichEditorHtml, sanitizeEditorHtml, serializeRichDraft, type TextDocument } from "./textEditorContent";
import styles from "./TextEditor.module.css";
import { applyRichPreviewCanvas } from "./useRichPreviewCanvas";
import { WinUiCloseIcon, WinUiEditIcon } from "./winUiChromeIcons";

const errorMessage = (reason: unknown) => reason instanceof Error ? reason.message : String(reason);

export default function TextEditor() {
    const { t } = useLanguage();
    const winuiChrome = new URLSearchParams(window.location.search).get("chrome") === "winui";
    const ipcDragRegion = winuiChrome ? undefined : true;
    const [entry, setEntry] = useState<TextDocument | null>(null);
    const [draft, setDraft] = useState("");
    const [initial, setInitial] = useState("");
    const [loading, setLoading] = useState(winuiChrome);
    const [saving, setSaving] = useState(false);
    const [composing, setComposing] = useState(false);
    const [failure, setFailure] = useState("");
    const [confirmClose, setConfirmClose] = useState(false);
    // WinUI 模式下富文本编辑窗默认置顶，与原生纯文本编辑窗初始状态保持一致。
    const [pinned, setPinned] = useState(true);
    const pinnedRef = useRef(true);
    const richRef = useRef<HTMLDivElement>(null);
    const plainRef = useRef<HTMLTextAreaElement>(null);
    const generation = useRef(0);
    const saveInFlight = useRef(false);
    const closeRef = useRef(() => {});
    const rich = Boolean(entry?.html);
    const dirty = draft !== initial;

    const close = async () => {
        if (saveInFlight.current) return;
        try {
            await invoke("hide_text_editor_window");
            generation.current += 1;
            setEntry(null);
            setDraft("");
            setInitial("");
            setFailure("");
            setConfirmClose(false);
        } catch (reason) { setFailure(errorMessage(reason)); }
    };
    closeRef.current = () => {
        if (saveInFlight.current) return;
        if (dirty) setConfirmClose(true);
        else void close();
    };

    useEffect(() => {
        let disposed = false;
        const syncAlwaysOnTop = async () => {
            if (!winuiChrome) return;
            try {
                const topmost = await getCurrentWindow().isAlwaysOnTop();
                if (!disposed && typeof topmost === "boolean") {
                    pinnedRef.current = topmost;
                    setPinned(topmost);
                }
            } catch {
                // 非 Tauri 环境或查询失败时保持当前置顶状态。
            }
        };
        const load = async () => {
            if (saveInFlight.current) return;
            const request = ++generation.current;
            setLoading(true);
            setEntry(null);
            setDraft("");
            setInitial("");
            setComposing(false);
            setFailure("");
            setConfirmClose(false);
            void loadAndApplyTheme();
            void syncAlwaysOnTop();
            try {
                const document = await invoke<TextDocument | null>("get_text_editor_document");
                if (disposed || request !== generation.current) return;
                if (document) {
                    const content = document.html ? prepareRichEditorHtml(document.html) : document.text;
                    setEntry({ ...document, html: document.html ? content : "" });
                    setDraft(content);
                    setInitial(content);
                } else setFailure("editor.missing");
            } catch (reason) {
                if (!disposed && request === generation.current) setFailure(errorMessage(reason));
            } finally {
                if (!disposed && request === generation.current) setLoading(false);
            }
        };
        const unlistenOpen = listen("text-editor-open", () => { void load(); });
        const unlistenClose = listen("text-editor-close-requested", () => closeRef.current());
        const cancelReady = notifyAuxiliaryWindowReady([unlistenOpen, unlistenClose]);
        // The WinUI host publishes the target only after this page reports ready.
        if (winuiChrome) {
            void syncAlwaysOnTop();
        } else {
            void Promise.all([unlistenOpen, unlistenClose]).then(() => {
                if (!disposed) void load();
            });
        }
        const keyDown = (event: KeyboardEvent) => {
            if (event.isComposing || event.keyCode === 229) return;
            if (event.key === "F2") event.preventDefault();
            if (event.key === "Escape" && !document.querySelector('[role="alertdialog"]')) {
                event.preventDefault();
                closeRef.current();
            }
        };
        window.addEventListener("keydown", keyDown);
        return () => {
            cancelReady();
            disposed = true;
            generation.current += 1;
            window.removeEventListener("keydown", keyDown);
            void unlistenOpen.then(unlisten => unlisten());
            void unlistenClose.then(unlisten => unlisten());
        };
    }, [winuiChrome]);

    useEffect(() => {
        if (!entry) return;
        if (entry.html && richRef.current) {
            richRef.current.innerHTML = entry.html;
            applyRichPreviewCanvas(richRef.current);
            richRef.current.focus();
        } else plainRef.current?.focus();
    }, [entry]);

    const save = async () => {
        if (!entry || !dirty || composing || saveInFlight.current) return;
        saveInFlight.current = true;
        setSaving(true);
        setFailure("");
        try {
            const content = rich ? serializeRichDraft(richRef.current?.innerHTML || draft) : { text: draft, html: "", rtf: "" };
            if (!content.text.replace(/[\s\u200b\u200c\u200d\ufeff]/g, "")) { setFailure("editor.blank"); return; }
            await invoke("save_clipboard_text", { update: { id: entry.id, revision: entry.revision, ...content } });
            saveInFlight.current = false;
            await close();
        } catch (reason) { setFailure(errorMessage(reason)); }
        finally { saveInFlight.current = false; setSaving(false); }
    };

    const togglePinned = async () => {
        const previous = pinnedRef.current;
        const next = !previous;
        pinnedRef.current = next;
        setPinned(next);
        try {
            await getCurrentWindow().setAlwaysOnTop(next);
        } catch {
            pinnedRef.current = previous;
            setPinned(previous);
        }
    };

    const failureMessage = failure.startsWith("editor.")
        ? t(failure) : t("editor.failed", { error: failure });

    return (
        <div className={styles.window} data-chrome={winuiChrome ? "winui" : undefined}>
            <section className={styles.panel} aria-labelledby="text-editor-title">
                <header className={styles.header} data-tauri-drag-region={ipcDragRegion}>
                    {winuiChrome ? <h1 className={styles.title} id="text-editor-title">
                        <WinUiEditIcon className={styles.titleIcon} />
                        <span className={styles.titleText}>{t("editor.title")}</span>
                    </h1> : <strong id="text-editor-title" data-tauri-drag-region>{t("menu.editText")}</strong>}
                    {winuiChrome ? <div className={styles.headerActions}>
                        <ToolbarIconButton
                            label={pinned ? t("editor.unpin") : t("editor.pin")}
                            size="medium"
                            disableRipple
                            aria-pressed={pinned}
                            className={[styles.headerAction, pinned ? styles.pinned : ""].filter(Boolean).join(" ")}
                            onClick={() => { void togglePinned(); }}
                        >
                            <span className={`${styles.glyph} ${styles.actionIcon}`} aria-hidden="true">{pinned ? "\uE842" : "\uE718"}</span>
                        </ToolbarIconButton>
                        <ToolbarIconButton
                            label={t("common.close")}
                            size="medium"
                            disableRipple
                            disabled={saving}
                            className={styles.headerAction}
                            onClick={() => closeRef.current()}
                        >
                            <WinUiCloseIcon className={styles.actionIcon} />
                        </ToolbarIconButton>
                    </div> : <ToolbarIconButton label={t("common.close")} size="small" disabled={saving} onClick={() => closeRef.current()}>
                        <CloseIcon />
                    </ToolbarIconButton>}
                </header>
                {winuiChrome && <span className={styles.fieldLabel}>{t("editor.content")}</span>}
                {rich ? <div
                    ref={richRef}
                    className={styles.rich}
                    role="textbox"
                    aria-label={t("editor.content")}
                    aria-multiline="true"
                    aria-busy={saving}
                    contentEditable={!loading && !saving}
                    suppressContentEditableWarning
                    spellCheck={false}
                    onInput={event => setDraft(event.currentTarget.innerHTML)}
                    onCompositionStart={() => setComposing(true)}
                    onCompositionEnd={event => { setComposing(false); setDraft(event.currentTarget.innerHTML); }}
                    onClick={event => { if ((event.target as Element).closest("a")) event.preventDefault(); }}
                    onDrop={event => event.preventDefault()}
                    onPaste={event => {
                        event.preventDefault();
                        const html = event.clipboardData.getData("text/html");
                        // Editing commands preserve WebView's native undo history.
                        document.execCommand(html ? "insertHTML" : "insertText", false,
                            html ? sanitizeEditorHtml(html) : event.clipboardData.getData("text/plain"));
                        setDraft(event.currentTarget.innerHTML);
                        applyRichPreviewCanvas(event.currentTarget);
                    }}
                /> : <TextField
                    className={styles.plain}
                    fullWidth multiline minRows={13} maxRows={13}
                    value={draft}
                    disabled={!entry || loading || saving}
                    inputRef={plainRef}
                    inputProps={{ "aria-label": t("editor.content"), spellCheck: false }}
                    onChange={event => setDraft(event.target.value)}
                    onCompositionStart={() => setComposing(true)}
                    onCompositionEnd={() => setComposing(false)}
                />}
                {loading && <OperationStatus busy message={t("editor.loading")} />}
                {failure && <OperationStatus tone="error" message={failureMessage} />}
                <footer className={styles.actions}>
                    <Button className={winuiChrome ? styles.action : undefined} disableElevation={winuiChrome || undefined} disableRipple={winuiChrome || undefined} variant={winuiChrome ? "contained" : "text"} color={winuiChrome ? "inherit" : "primary"} disabled={saving} onClick={() => closeRef.current()}>{t("common.cancel")}</Button>
                    <Button className={winuiChrome ? styles.primaryAction : undefined} disableElevation={winuiChrome || undefined} disableRipple={winuiChrome || undefined} variant="contained" disabled={!entry || !dirty || !draft.trim() || loading || saving || composing} onClick={() => { void save(); }}>{t("editor.save")}</Button>
                </footer>
            </section>
            <ConfirmDialog open={confirmClose} title={t("editor.discardTitle")} description={t("editor.discardDescription")}
                cancelLabel={t("editor.keepEditing")} confirmLabel={t("editor.discard")}
                onCancel={() => setConfirmClose(false)} onConfirm={() => { void close(); }} />
        </div>
    );
}
