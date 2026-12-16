const MAC_PLATFORM_PATTERNS = ["mac", "darwin", "os x"];

const CODE_TO_SHORTCUT_KEY: Record<string, string> = {
    Space: "Space",
    Enter: "Enter",
    NumpadEnter: "Enter",
    Tab: "Tab",
    Backspace: "Backspace",
    Delete: "Delete",
    Insert: "Insert",
    Home: "Home",
    End: "End",
    PageUp: "PageUp",
    PageDown: "PageDown",
    ArrowUp: "ArrowUp",
    ArrowDown: "ArrowDown",
    ArrowLeft: "ArrowLeft",
    ArrowRight: "ArrowRight",
    Minus: "-",
    Equal: "=",
    BracketLeft: "[",
    BracketRight: "]",
    Backslash: "\\",
    Semicolon: ";",
    Quote: "'",
    Backquote: "`",
    Comma: ",",
    Period: ".",
    Slash: "/",
};

function resolveShortcutKeyFromCode(code?: string): string | null {
    if (!code) return null;
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^F(?:[1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
    if (/^Numpad[0-9]$/.test(code)) return code;
    return CODE_TO_SHORTCUT_KEY[code] ?? null;
}

const NAMED_SHORTCUT_KEYS: Record<string, string> = {
    enter: "Enter",
    return: "Enter",
    tab: "Tab",
    backspace: "Backspace",
    delete: "Delete",
    del: "Delete",
    insert: "Insert",
    home: "Home",
    end: "End",
    pageup: "PageUp",
    pagedown: "PageDown",
    arrowup: "ArrowUp",
    arrowdown: "ArrowDown",
    arrowleft: "ArrowLeft",
    arrowright: "ArrowRight",
};

function normalizePlainShortcutKey(rawKey: string): string | null {
    if (rawKey === " " || rawKey === "Spacebar") return "Space";
    if (/^[a-zA-Z0-9]$/.test(rawKey)) return rawKey.toUpperCase();
    if (/^[-=[\]\\;'`,./]$/.test(rawKey)) return rawKey;
    if (/^F(?:[1-9]|1[0-9]|2[0-4])$/i.test(rawKey)) return rawKey.toUpperCase();
    return NAMED_SHORTCUT_KEYS[rawKey.toLowerCase()] ?? null;
}

function isMacOption(event: KeyboardEvent): boolean {
    return event.altKey && isMacPlatform();
}

export function shouldIgnoreShortcutEvent(event: KeyboardEvent): boolean {
    if (event.isComposing || (event.getModifierState("AltGraph") && !isMacPlatform())) return true;
    // Option can start a dead key before composition begins.
    return event.keyCode === 229
        && !(event.key === "Dead" && isMacOption(event) && resolveShortcutKeyFromCode(event.code));
}

export function isUnresolvedShortcutKey(key: string): boolean {
    return /^(process|unidentified)$/i.test(key);
}

export function resolveShortcutEventKey(event: KeyboardEvent): string | null {
    const rawKey = event.key || "";
    if (shouldIgnoreShortcutEvent(event) || isUnresolvedShortcutKey(rawKey)) return null;

    if (isMacPlatform()) {
        const physicalKey = resolveShortcutKeyFromCode(event.code);
        if (physicalKey) return physicalKey;
    }
    if (rawKey.toLowerCase() === "dead") return null;

    // Require both the shifted symbol and its key position to avoid remapping other layouts.
    if (event.ctrlKey && event.shiftKey && !event.altKey) {
        if (rawKey === "!" && event.code === "Digit1") return "1";
        if (rawKey === "+" && event.code === "Equal") return "=";
    }

    return normalizePlainShortcutKey(rawKey) ?? (rawKey.length > 1 ? rawKey : null);
}

type NavigatorWithUserAgentData = Navigator & {
    userAgentData?: {
        platform?: string;
    };
};

function platformString(): string {
    if (typeof navigator === "undefined") return "";

    const currentNavigator = navigator as NavigatorWithUserAgentData;
    const userAgentDataPlatform = currentNavigator.userAgentData?.platform;
    if (typeof userAgentDataPlatform === "string") {
        return userAgentDataPlatform.toLowerCase();
    }

    return (navigator.platform || "").toLowerCase();
}

export function isMacPlatform(): boolean {
    const platform = platformString();
    return MAC_PLATFORM_PATTERNS.some(pattern => platform.includes(pattern));
}

export function isWindowsPlatform(): boolean {
    return platformString().startsWith("win");
}

export function getModifierDisplayLabel(modifier: string, macPlatform = isMacPlatform()): string {
    const normalized = modifier.trim().toLowerCase();

    if (normalized === "control" || normalized === "ctrl") return "Ctrl";
    if (normalized === "alt") return macPlatform ? "Option" : "Alt";
    if (normalized === "shift") return "Shift";
    if (["command", "meta", "cmd", "super", "win", "windows"].includes(normalized)) return macPlatform ? "Command" : "Win";
    return modifier;
}

export function formatShortcutLabel(value?: string, macPlatform = isMacPlatform()): string {
    if (!value) return "";

    return value
        .split("+")
        .map(part => {
            const normalized = part.trim().toLowerCase();
            if (["control", "ctrl", "alt", "shift", "command", "meta", "cmd", "super", "win", "windows"].includes(normalized)) {
                return getModifierDisplayLabel(part, macPlatform);
            }
            if (normalized === "enter" || normalized === "return") return "Enter";
            if (normalized === "escape" || normalized === "esc") return "Esc";
            if (normalized === " ") return "Space";
            if (part.length === 1) return part.toUpperCase();
            return part.charAt(0).toUpperCase() + part.slice(1).toLowerCase();
        })
        .join(" + ");
}
