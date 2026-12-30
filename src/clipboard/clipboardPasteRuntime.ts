import { invoke } from "@tauri-apps/api/core";
import { error } from "@tauri-apps/plugin-log";
import { Item, ItemType } from "./Item";
import { compactPath, getBackendTypeLabel } from "./itemPresentation";

type Translate = (
    key: string,
    params?: Record<string, string | number>,
) => string;

type PasteAccessibilityPermissionStatus = {
    granted: boolean;
    needs_settings: boolean;
};

export const PASTE_CLIPBOARD_CHANGED_ERROR_CODE = "VPASTE_CLIPBOARD_CHANGED:";

type CopyReceipt =
    | { changeCount: number; targetPid: number | null }
    | {
        sequence: number;
        owner: number;
        marker: number[];
        target: { window: number; process: number } | null;
    }
    | null;

function rawErrorMessage(pasteError: unknown): string {
    if (pasteError instanceof Error) return pasteError.message;
    return String(pasteError);
}

export function isClipboardChangedPasteError(pasteError: unknown): boolean {
    return rawErrorMessage(pasteError).startsWith(PASTE_CLIPBOARD_CHANGED_ERROR_CODE);
}

export function formatPasteErrorMessage(pasteError: unknown): string {
    const message = rawErrorMessage(pasteError);
    if (message.startsWith(PASTE_CLIPBOARD_CHANGED_ERROR_CODE)) {
        return message.slice(PASTE_CLIPBOARD_CHANGED_ERROR_CODE.length);
    }
    return pasteError instanceof Error ? String(pasteError) : message;
}

type PasteCommandArgs = {
    hash: string;
    restoreAlt?: boolean;
    triggerKey: string;
};

type ClipboardPasteRuntimeOptions = {
    pasteInFlight: { current: boolean };
    closeContextMenu: () => void;
    getItems: () => Item[];
    nativeHistory?: () => boolean;
    hideWindow: () => Promise<void>;
    refreshHistory: () => Promise<void>;
    selectItem: (hash: string) => void;
    showToast: (
        message: string,
        kind?: "info" | "warning" | "error",
    ) => void;
    t: Translate;
};

export function createClipboardPasteRuntime(
    options: ClipboardPasteRuntimeOptions,
) {
    const checkAccessibilityPermission = async (): Promise<boolean> => {
        try {
            const status = await invoke<PasteAccessibilityPermissionStatus>(
                "check_paste_accessibility_permission",
            );
            return status.granted;
        } catch (permissionError) {
            error(
                `Failed to check Accessibility permission: ${permissionError}`,
            );
            return false;
        }
    };

    const waitForQuickInputModifierRelease = async (
        triggerKey: string,
        timeoutMs: number = 3000,
    ): Promise<boolean> => {
        const started = Date.now();
        while (Date.now() - started < timeoutMs) {
            try {
                const pressed = await invoke<boolean>(
                    "is_quick_input_modifier_pressed",
                    { triggerKey },
                );
                if (!pressed) return true;
            } catch (modifierError) {
                error(
                    `Failed to wait for quick input modifier release: ${modifierError}`,
                );
                return false;
            }
            await new Promise(resolve => window.setTimeout(resolve, 16));
        }
        return false;
    };

    const showPasteFallbackNotice = async () => {
        await invoke("show_paste_fallback_notice").catch(noticeError => {
            error(`Failed to show paste fallback notice: ${noticeError}`);
        });
    };

    const invokePaste = async (args: PasteCommandArgs, receipt: CopyReceipt) => {
        try {
            await invoke("paste", receipt ? { ...args, receipt } : args);
        } catch (pasteError) {
            // 剪贴板已被外部替换导致粘贴中止时，严禁弹出通用“请手动粘贴”提示误导用户误贴外部内容。
            if (!isClipboardChangedPasteError(pasteError)) {
                await showPasteFallbackNotice();
            }
            throw pasteError;
        }
    };

    const finishCopyWithoutAutoPaste = async (alreadyHidden = false) => {
        await showPasteFallbackNotice();
        try {
            if (!alreadyHidden) await options.hideWindow();
        } finally {
            await invoke("restore_foreground_app").catch(restoreError => {
                error(`Failed to restore foreground app: ${restoreError}`);
            });
        }
    };

    const performHistoryPaste = async (
        hash: string, plainText: boolean, restoreAlt: boolean, triggerKey: string, hasPermission: boolean,
    ) => {
        try {
            const info = await invoke<{ itemType: string; missingPaths: string[] }>("history_item_action_info", { hash });
            if (info.missingPaths.length > 0) {
                options.showToast(options.t(info.missingPaths.length === 1 ? "clipboard.sourceMissingOne" : "clipboard.sourceMissingMany",
                    { path: compactPath(info.missingPaths[0], info.missingPaths.length === 1 ? 46 : 42) }), "warning");
                return;
            }
            options.selectItem(hash);
            const isAutoPasteImage = info.itemType === "Image" && hasPermission;
            if (restoreAlt && !isAutoPasteImage) {
                await options.hideWindow();
                await waitForQuickInputModifierRelease(triggerKey);
            }
            // 图像自动粘贴（含 Alt+数字 快捷路径）统一先等待后端在已锁定目标窗口下完成写板拿回执，再隐藏窗口并等待修饰键释放。
            const receipt = await invoke<CopyReceipt>("copy_history_record", {
                hash,
                plainText,
                ...(hasPermission ? { autoPaste: true } : {}),
            });
            if (isAutoPasteImage && restoreAlt) {
                await options.hideWindow();
                await waitForQuickInputModifierRelease(triggerKey);
            } else if (hasPermission && !restoreAlt) {
                await options.hideWindow();
            }
            if (!hasPermission) { await finishCopyWithoutAutoPaste(restoreAlt); return; }
            await invokePaste({ hash, restoreAlt, triggerKey }, receipt);
            await options.refreshHistory();
        } catch (pasteError) {
            error(`Failed to copy/paste history record: ${pasteError}`);
            options.showToast(
                options.t("clipboard.actionFailed", { error: formatPasteErrorMessage(pasteError) }),
                "error",
            );
        }
    };

    const performPasteItem = async (
        hash: string,
        plainText: boolean = false,
        restoreAlt: boolean = false,
        triggerKey: string = "",
    ) => {
        const hasPermission = await checkAccessibilityPermission();
        if (options.nativeHistory?.()) {
            await performHistoryPaste(hash, plainText, restoreAlt, triggerKey, hasPermission);
            return;
        }
        const item = options.getItems().find(candidate =>
            candidate.getHash() === hash
        );
        if (!item) return;

        options.selectItem(hash);
        let content = item.getContent();
        let itemType = getBackendTypeLabel(item.getType());
        const copyFromHistory = item.getType() === ItemType.TextFile;
        if (plainText && item.getTextContent()) {
            content = item.getTextContent();
            itemType = "Text";
        } else if (item.getType() === ItemType.Link) {
            content = content.split("|||")[0];
        } else if (item.getType() === ItemType.File) {
            const missingPaths = await invoke<string[]>("validate_file_item", {
                content,
            });
            if (missingPaths.length > 0) {
                const message = missingPaths.length === 1
                    ? options.t("clipboard.sourceMissingOne", {
                        path: compactPath(missingPaths[0], 46),
                    })
                    : options.t("clipboard.sourceMissingMany", {
                        path: compactPath(missingPaths[0], 42),
                    });
                options.showToast(message, "warning");
                return;
            }
        }

        try {
            const copyHash = plainText ? null : hash;
            const isAutoPasteImage = itemType === "Image" && hasPermission;
            if (restoreAlt && !isAutoPasteImage) {
                await options.hideWindow();
                await waitForQuickInputModifierRelease(triggerKey);
            }
            let receipt: CopyReceipt;
            if (copyFromHistory) {
                receipt = await invoke<CopyReceipt>("copy_history_item", {
                    hash: item.getHash(),
                    plainText,
                });
                if (hasPermission && !restoreAlt) {
                    await options.hideWindow();
                }
            } else {
                // 图像自动粘贴（含 Alt+数字 快捷路径）与普通路径统一先写板拿回执再隐藏窗口，避免并发 hideWindow 干扰目标窗口状态。
                receipt = await invoke<CopyReceipt>("copy", {
                    item: content,
                    itemType,
                    hash: copyHash,
                    ...(hasPermission ? { autoPaste: true } : {}),
                });
                if (isAutoPasteImage && restoreAlt) {
                    await options.hideWindow();
                    await waitForQuickInputModifierRelease(triggerKey);
                } else if (hasPermission && !restoreAlt) {
                    await options.hideWindow();
                }
            }
            if (!hasPermission) {
                await finishCopyWithoutAutoPaste(restoreAlt);
                return;
            }
            await invokePaste({ hash, restoreAlt, triggerKey }, receipt);
            await options.refreshHistory();
        } catch (pasteError) {
            error(`Failed to copy/paste: ${pasteError}`);
            options.showToast(
                options.t("clipboard.actionFailed", {
                    error: formatPasteErrorMessage(pasteError),
                }),
                "error",
            );
        }
    };

    const withPasteLock = async (operation: () => Promise<void>) => {
        // Shared with successive React renders; claim before the first await.
        if (options.pasteInFlight.current) return;
        options.pasteInFlight.current = true;
        try {
            await operation();
        } finally {
            options.pasteInFlight.current = false;
        }
    };

    const pasteItem = (
        hash: string,
        plainText = false,
        restoreAlt = false,
        triggerKey = "",
    ) => withPasteLock(() => performPasteItem(hash, plainText, restoreAlt, triggerKey));

    const pastePlainTextItem = (item: Item) => withPasteLock(async () => {
        const hasPermission = await checkAccessibilityPermission();
        if (options.nativeHistory?.()) {
            await performHistoryPaste(item.getHash(), true, false, "", hasPermission);
            return;
        }
        options.closeContextMenu();
        options.selectItem(item.getHash());
        try {
            const receipt = await invoke<CopyReceipt>("copy_history_item", {
                hash: item.getHash(),
                plainText: true,
            });
            if (!hasPermission) {
                await finishCopyWithoutAutoPaste();
                return;
            }
            await options.hideWindow();
            await invokePaste({ hash: item.getHash(), triggerKey: "" }, receipt);
        } catch (pasteError) {
            error(`Failed to paste plain text: ${pasteError}`);
            options.showToast(
                options.t("clipboard.actionFailed", {
                    error: formatPasteErrorMessage(pasteError),
                }),
                "error",
            );
        }
    });

    return {
        pasteItem,
        pastePlainTextItem,
        waitForQuickInputModifierRelease,
    };
}
