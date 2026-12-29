import { readFileSync } from "node:fs";

const binary = readFileSync(process.argv[2]);
const forbidden = [
    "_setForceMainAppearance:", "_wantsKeyDownForEvent:", "allowsPictureInPictureMediaPlayback",
    "fullScreenEnabled", "_alternateActionButtonTitles", "_identityImageHasBorder",
    'tell application "System Events"', "Failed to remove legacy macOS LaunchAgent entry",
    "tauri-plugin-updater", "osascript", "huggingface.co", "modelscope.cn", "ch_PP-OCRv5",
    "libonnxruntime", "ocr-onnxruntime-macos", "ort::init_from",
];
const found = forbidden.filter(marker => binary.includes(marker));
if (found.length) throw new Error(`Unexpected Mac App Store binary markers: ${found.join(", ")}`);
