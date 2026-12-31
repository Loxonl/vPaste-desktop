// React WebView 主面板全局单活跃 GIF 焦点仲裁器（红线 05）：
// 独立保存键盘选中项与真实鼠标悬停项；改权前严格验真实位移（>= 2px）滤除微抖与静止重挂，
// 悬停 B 绝不覆盖键选 A，鼠标移出全部卡片后立即回落键选 A。

export type PointerPoint = { x: number; y: number };

export type GifFocusArbiterState = {
    keyboardHash: string;
    hoveredHash: string | null;
    keyboardSuppressesPointer: boolean;
    lastPointerPoint: PointerPoint | null;
};

export const GIF_POINTER_MOVE_THRESHOLD_SQ = 4;

export function createGifFocusArbiterState(): GifFocusArbiterState {
    return {
        keyboardHash: "",
        hoveredHash: null,
        keyboardSuppressesPointer: false,
        lastPointerPoint: null,
    };
}

export function applyKeyboardSelection(
    state: GifFocusArbiterState,
    hash: string,
    suppressPointer: boolean,
): GifFocusArbiterState {
    return {
        ...state,
        keyboardHash: hash,
        hoveredHash: suppressPointer ? null : state.hoveredHash,
        keyboardSuppressesPointer: suppressPointer ? true : state.keyboardSuppressesPointer,
    };
}

export function applyPointerHover(
    state: GifFocusArbiterState,
    hash: string,
    point?: PointerPoint,
): { next: GifFocusArbiterState; accepted: boolean } {
    if (!hash) {
        return { next: state, accepted: false };
    }
    if (point) {
        const previous = state.lastPointerPoint;
        if (!previous) {
            if (state.keyboardSuppressesPointer) {
                // 键盘抑制期间首次仅建立坐标基线，需后续真实位移 >= 2px 才解除抑制并抢权。
                return {
                    next: { ...state, lastPointerPoint: point },
                    accepted: false,
                };
            }
            return {
                next: {
                    ...state,
                    hoveredHash: hash,
                    lastPointerPoint: point,
                },
                accepted: true,
            };
        }
        const dx = point.x - previous.x;
        const dy = point.y - previous.y;
        if (dx * dx + dy * dy < GIF_POINTER_MOVE_THRESHOLD_SQ) {
            return { next: state, accepted: false };
        }
        return {
            next: {
                ...state,
                keyboardSuppressesPointer: false,
                hoveredHash: hash,
                lastPointerPoint: point,
            },
            accepted: true,
        };
    }
    if (state.keyboardSuppressesPointer) {
        return { next: state, accepted: false };
    }
    return {
        next: { ...state, hoveredHash: hash },
        accepted: true,
    };
}

export function applyPointerLeaveCards(
    state: GifFocusArbiterState,
    clearBaseline = false,
): GifFocusArbiterState {
    return {
        ...state,
        hoveredHash: null,
        lastPointerPoint: clearBaseline ? null : state.lastPointerPoint,
    };
}

export type GifPlaybackGateInput = {
    queueSelectionMode: boolean;
    tutorialActive: boolean;
    previewWindowOpen: boolean;
    panelEntered: boolean;
    windowFocused: boolean;
    cardsScrolling: boolean;
    cardDragging: boolean;
    draggingTab: boolean;
    overlayOpen: boolean;
    searchingOrComposing: boolean;
    reducedMotion: boolean;
};

export function resolveActiveGifHash(
    state: GifFocusArbiterState,
    fallbackSelectedHash: string,
    gate: GifPlaybackGateInput,
): string | null {
    if (
        gate.queueSelectionMode
        || gate.tutorialActive
        || gate.previewWindowOpen
        || !gate.panelEntered
        || !gate.windowFocused
        || gate.cardsScrolling
        || gate.cardDragging
        || gate.draggingTab
        || gate.overlayOpen
        || gate.searchingOrComposing
        || gate.reducedMotion
    ) {
        return null;
    }
    if (!state.keyboardSuppressesPointer && state.hoveredHash) {
        return state.hoveredHash;
    }
    return state.keyboardHash || fallbackSelectedHash || null;
}

// 统一封装主面板卡片悬停仲裁调度：严格尊重 applyPointerHover 返回的 accepted，
// 拒绝微抖/静止重挂时直接返回，绝不改写选中态或触发悬停预览，彻底避免 Enter 误贴。
export function dispatchPointerHoverWithArbiter(
    state: GifFocusArbiterState,
    hash: string,
    point: PointerPoint | undefined,
    handlers: {
        onStateChange: (next: GifFocusArbiterState) => void;
        onAcceptedHover: () => void;
    },
): boolean {
    const { next, accepted } = applyPointerHover(state, hash, point);
    if (next !== state) {
        handlers.onStateChange(next);
    }
    if (!accepted) {
        return false;
    }
    handlers.onAcceptedHover();
    return true;
}
