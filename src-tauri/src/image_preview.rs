use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::clipboard_budget::{
    is_limit_error, ImageOperation, ANIMATION_FRAMES, ANIMATION_PIXELS, ANIMATION_SOURCE_BYTES,
    AUTOMATIC_PIXELS, IMAGE_SOURCE_BYTES, MAX_DIMENSION,
};
use crate::gif_inspect::{GifInspection, GifKind};
use crate::{app_runtime_dir, history_store};

pub const CARD_PREVIEW_MAX_SOURCE_BYTES: u64 = IMAGE_SOURCE_BYTES as u64;
pub const CARD_PREVIEW_MAX_PIXELS: u64 = AUTOMATIC_PIXELS;
pub const ANIMATED_PREVIEW_MAX_SOURCE_BYTES: u64 = ANIMATION_SOURCE_BYTES;
pub(crate) const CARD_PREVIEW_MAX_DIMENSION: u32 = MAX_DIMENSION;
/// 实时焦点动图播放附加保守门槛：单帧像素不超过 1920x1080（不改动 clipboard_budget 常量）。
pub const ANIMATION_MAX_FRAME_PIXELS: u64 = 2_073_600;
/// 实时焦点动图播放附加保守门槛：单边像素不超过 4096（不改动 clipboard_budget 常量）。
pub const ANIMATION_MAX_FRAME_DIMENSION: u32 = 4096;
/// 当前持久化元数据 schema 版本；命中旧版本（!= 2）时必须全量重算并回写。
pub const HISTORY_IMAGE_METADATA_SCHEMA_VERSION: u8 = 2;
const CARD_PREVIEW_CACHE_VERSION: &str = "card-preview-v8";

static IMAGE_DECODE_LOCK: Mutex<()> = Mutex::new(());
static METADATA_CACHE_TEMP_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(test)]
type TestMetadataBeforePublishHook = Box<dyn FnOnce(&str) + Send>;
#[cfg(test)]
pub(crate) static TEST_METADATA_FOR_PATH_BEFORE_PUBLISH_HOOK: Mutex<
    Option<TestMetadataBeforePublishHook>,
> = Mutex::new(None);

/// 三端统一消费的图片/GIF 预览分级契约（UI 层严格只降不升）。
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GifPreviewTier {
    /// 普通静态图片或安全预算内的单帧静态 GIF（不亮 GIF 动图角标）。
    #[default]
    StaticImage,
    /// Level 0：满足全部四维预算与全帧 LZW 验真的真多帧动图，允许焦点稳态播放。
    AutoPlayOnFocus,
    /// Level 1：超出动图播放任一门槛但在静态预算内，仅下发第 0 帧静态海报。
    StaticPosterOnly,
    /// Level 2：超出静态预算、源文件缺失或首帧解码失败，仅展示轻量元数据占位卡。
    MetadataPlaceholderOnly,
}

/// 预览降级或占位原因码，供三端展示明确、无路径泄漏的本地化提示。
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum GifDegradeReason {
    #[default]
    None,
    FileTooLarge,
    ResolutionTooLarge,
    TooManyFrames,
    DecodedMemoryTooLarge,
    DecodeFailed,
    SourceMissing,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryImageMetadata {
    /// 元数据结构版本；旧版缓存反序列化缺省为 0，读取时会触发全量重算。
    #[serde(default)]
    pub schema_version: u8,
    pub width: u32,
    pub height: u32,
    pub is_gif: bool,
    /// 经逐帧解码校验确认是否为真多帧动图（旧缓存兼容缺省为 None，由调用方平滑刷新）。
    #[serde(default)]
    pub is_animated_gif: Option<bool>,
    /// 单次探测得到的总帧数（非 GIF 静态图为 1，未知/超 32 MiB/损坏时为 0）。
    #[serde(default)]
    pub frame_count: u32,
    /// 是否在播放预算内全部帧 LZW 解码通过直至流尾 None。
    #[serde(default)]
    pub all_frames_verified: bool,
    /// 后端单一真相源判定的预览分级。
    #[serde(default)]
    pub preview_tier: GifPreviewTier,
    /// 后端单一真相源判定的降级原因。
    #[serde(default)]
    pub degrade_reason: GifDegradeReason,
    #[serde(default)]
    pub source_bytes: u64,
    /// 派生兼容字段：严格等于 `preview_tier == GifPreviewTier::MetadataPlaceholderOnly`。
    #[serde(default)]
    pub preview_limited: bool,
    /// 派生兼容字段：严格等于 `matches!(preview_tier, StaticPosterOnly | MetadataPlaceholderOnly)`。
    #[serde(default)]
    pub animation_limited: bool,
}

impl HistoryImageMetadata {
    /// 仅对经逐帧解码明确证实为真多帧动图的 GIF 展示动图角标并允许动画播放；
    /// 绝不对缺省/未证实的旧缓存默认返回 true。
    pub fn has_gif_animation(&self) -> bool {
        self.is_gif && self.is_animated_gif == Some(true)
    }

    /// 判断是否同时满足真多帧动图与 Level 0 实时焦点播放资格。
    pub fn allows_gif_autoplay(&self) -> bool {
        self.has_gif_animation() && self.preview_tier == GifPreviewTier::AutoPlayOnFocus
    }

    /// 使用指定的分级与原因构造并同步派生兼容布尔字段。
    pub fn with_tier(
        mut self,
        preview_tier: GifPreviewTier,
        degrade_reason: GifDegradeReason,
    ) -> Self {
        self.schema_version = HISTORY_IMAGE_METADATA_SCHEMA_VERSION;
        self.preview_tier = preview_tier;
        self.degrade_reason = degrade_reason;
        self.preview_limited = preview_tier == GifPreviewTier::MetadataPlaceholderOnly;
        self.animation_limited = matches!(
            preview_tier,
            GifPreviewTier::StaticPosterOnly | GifPreviewTier::MetadataPlaceholderOnly
        );
        self
    }

    /// 构造源文件缺失时的统一 Level 2 元数据占位（绝不落盘缓存）。
    pub fn source_missing(path: &str) -> Self {
        let is_gif = Path::new(path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"));
        Self {
            schema_version: HISTORY_IMAGE_METADATA_SCHEMA_VERSION,
            width: 0,
            height: 0,
            is_gif,
            is_animated_gif: Some(false),
            frame_count: 0,
            all_frames_verified: false,
            preview_tier: GifPreviewTier::MetadataPlaceholderOnly,
            degrade_reason: GifDegradeReason::SourceMissing,
            source_bytes: 0,
            preview_limited: true,
            animation_limited: true,
        }
    }
}

/// 磁盘 `metadata.json` 严格 schema v2 持久化视图：
/// 所有核心契约字段均严格必填（禁止 `#[serde(default)]` 兜底），缺失任一字段或与四维预算矛盾即拒绝复用并全量重算。
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CachedHistoryImageMetadataV2 {
    schema_version: u8,
    width: u32,
    height: u32,
    is_gif: bool,
    is_animated_gif: bool,
    frame_count: u32,
    all_frames_verified: bool,
    preview_tier: GifPreviewTier,
    degrade_reason: GifDegradeReason,
    source_bytes: u64,
    preview_limited: bool,
    animation_limited: bool,
    /// 最新一次读取的源字节 SHA-256 摘要，用于同长同 mtime 刷新后驱动所有尺寸卡片命中新缩略图。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_digest: Option<String>,
}

impl CachedHistoryImageMetadataV2 {
    fn from_metadata(
        metadata: HistoryImageMetadata,
        content_digest: Option<String>,
    ) -> Option<Self> {
        let is_animated_gif = metadata.is_animated_gif?;
        Some(Self {
            schema_version: HISTORY_IMAGE_METADATA_SCHEMA_VERSION,
            width: metadata.width,
            height: metadata.height,
            is_gif: metadata.is_gif,
            is_animated_gif,
            frame_count: metadata.frame_count,
            all_frames_verified: metadata.all_frames_verified,
            preview_tier: metadata.preview_tier,
            degrade_reason: metadata.degrade_reason,
            source_bytes: metadata.source_bytes,
            preview_limited: metadata.preview_limited,
            animation_limited: metadata.animation_limited,
            content_digest,
        })
    }

    /// 严格校验 schema 版本、派生布尔与四维预算自洽；任意矛盾立即返回 None 触发全量重算。
    fn into_validated(
        self,
        actual_source_bytes: u64,
    ) -> Option<(HistoryImageMetadata, Option<String>)> {
        if self.schema_version != HISTORY_IMAGE_METADATA_SCHEMA_VERSION {
            return None;
        }
        if self.source_bytes != actual_source_bytes {
            return None;
        }
        let expected_preview_limited = self.preview_tier == GifPreviewTier::MetadataPlaceholderOnly;
        let expected_animation_limited = matches!(
            self.preview_tier,
            GifPreviewTier::StaticPosterOnly | GifPreviewTier::MetadataPlaceholderOnly
        );
        if self.preview_limited != expected_preview_limited
            || self.animation_limited != expected_animation_limited
        {
            return None;
        }
        if static_level2_reason(self.width, self.height, self.source_bytes).is_some()
            && self.preview_tier != GifPreviewTier::MetadataPlaceholderOnly
        {
            return None;
        }
        // 完整分类自洽核查：拒绝任何档位、原因与数值边界矛盾的缓存记录，强制触发全量重算。
        if self.is_animated_gif && (!self.is_gif || self.frame_count < 2) {
            return None;
        }
        if !self.is_gif
            && (self.is_animated_gif
                || matches!(
                    self.preview_tier,
                    GifPreviewTier::AutoPlayOnFocus | GifPreviewTier::StaticPosterOnly
                ))
        {
            return None;
        }

        let pixels = u64::from(self.width).saturating_mul(u64::from(self.height));
        let total_pixels = pixels.saturating_mul(u64::from(self.frame_count));

        match self.preview_tier {
            GifPreviewTier::StaticImage => {
                if self.degrade_reason != GifDegradeReason::None || self.is_animated_gif {
                    return None;
                }
                if self.is_gif && self.frame_count != 1 {
                    return None;
                }
            }
            GifPreviewTier::AutoPlayOnFocus => {
                if !self.is_gif
                    || !self.is_animated_gif
                    || !self.all_frames_verified
                    || self.frame_count < 2
                    || u64::from(self.frame_count) > ANIMATION_FRAMES
                    || self.source_bytes > ANIMATED_PREVIEW_MAX_SOURCE_BYTES
                    || self.width > ANIMATION_MAX_FRAME_DIMENSION
                    || self.height > ANIMATION_MAX_FRAME_DIMENSION
                    || pixels > ANIMATION_MAX_FRAME_PIXELS
                    || total_pixels > ANIMATION_PIXELS
                    || self.degrade_reason != GifDegradeReason::None
                {
                    return None;
                }
            }
            GifPreviewTier::StaticPosterOnly => {
                if !self.is_gif {
                    return None;
                }
                let reason_valid = match self.degrade_reason {
                    GifDegradeReason::FileTooLarge => {
                        self.is_animated_gif
                            && self.source_bytes > ANIMATED_PREVIEW_MAX_SOURCE_BYTES
                    }
                    GifDegradeReason::TooManyFrames => {
                        self.is_animated_gif && u64::from(self.frame_count) > ANIMATION_FRAMES
                    }
                    GifDegradeReason::ResolutionTooLarge => {
                        self.is_animated_gif
                            && (self.width > ANIMATION_MAX_FRAME_DIMENSION
                                || self.height > ANIMATION_MAX_FRAME_DIMENSION
                                || pixels > ANIMATION_MAX_FRAME_PIXELS)
                    }
                    GifDegradeReason::DecodedMemoryTooLarge => {
                        self.is_animated_gif && total_pixels > ANIMATION_PIXELS
                    }
                    GifDegradeReason::DecodeFailed => !self.is_animated_gif,
                    GifDegradeReason::None | GifDegradeReason::SourceMissing => false,
                };
                if !reason_valid {
                    return None;
                }
            }
            GifPreviewTier::MetadataPlaceholderOnly => {
                let reason_valid = match self.degrade_reason {
                    GifDegradeReason::FileTooLarge => {
                        self.source_bytes > CARD_PREVIEW_MAX_SOURCE_BYTES
                    }
                    GifDegradeReason::ResolutionTooLarge => {
                        self.width > CARD_PREVIEW_MAX_DIMENSION
                            || self.height > CARD_PREVIEW_MAX_DIMENSION
                            || pixels > CARD_PREVIEW_MAX_PIXELS
                    }
                    GifDegradeReason::SourceMissing => self.source_bytes == 0,
                    GifDegradeReason::DecodedMemoryTooLarge | GifDegradeReason::DecodeFailed => {
                        true
                    }
                    GifDegradeReason::None | GifDegradeReason::TooManyFrames => false,
                };
                if !reason_valid {
                    return None;
                }
            }
        }

        let metadata = HistoryImageMetadata {
            schema_version: self.schema_version,
            width: self.width,
            height: self.height,
            is_gif: self.is_gif,
            is_animated_gif: Some(self.is_animated_gif),
            frame_count: self.frame_count,
            all_frames_verified: self.all_frames_verified,
            preview_tier: self.preview_tier,
            degrade_reason: self.degrade_reason,
            source_bytes: self.source_bytes,
            preview_limited: self.preview_limited,
            animation_limited: self.animation_limited,
        };
        Some((metadata, self.content_digest))
    }
}

pub(crate) fn image_dimensions_from_bytes(bytes: &[u8]) -> Result<(u32, u32), String> {
    image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|err| err.to_string())?
        .into_dimensions()
        .map_err(|err| err.to_string())
        .or_else(|image_error| {
            if let Some(dimensions) = iso_image_dimensions(bytes) {
                return Ok(dimensions);
            }
            if !is_svg_bytes(bytes) {
                return Err(image_error);
            }
            // Metadata must not resolve referenced files or nested image payloads.
            let options = resvg::usvg::Options {
                image_href_resolver: resvg::usvg::ImageHrefResolver {
                    resolve_data: Box::new(|_, _, _| None),
                    resolve_string: Box::new(|_, _| None),
                },
                ..Default::default()
            };
            let tree = resvg::usvg::Tree::from_data(bytes, &options).map_err(|_| image_error)?;
            let size = tree.size().to_int_size();
            Ok((size.width(), size.height()))
        })
}

pub(crate) fn is_svg_bytes(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes)
        .map(|text| {
            let text = text.trim_start_matches('\u{feff}').trim_start();
            text.starts_with('<') && text.contains("<svg")
        })
        .unwrap_or(false)
}

pub(crate) fn read_card_source(path: &str) -> Result<Vec<u8>, String> {
    crate::clipboard_budget::read_file_limited(path, CARD_PREVIEW_MAX_SOURCE_BYTES as usize)
}

// AVIF/HEIF spatial extents are readable without a native pixel decoder.
fn iso_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(4..8)? != b"ftyp" {
        return None;
    }
    let length = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    let brands = bytes.get(8..length)?;
    if !brands.chunks_exact(4).any(|brand| {
        matches!(
            brand,
            b"avif" | b"avis" | b"heic" | b"heix" | b"mif1" | b"msf1"
        )
    }) {
        return None;
    }
    fn walk(mut bytes: &[u8], depth: usize, properties: bool, best: &mut Option<(u32, u32)>) {
        if depth > 8 {
            return;
        }
        while bytes.len() >= 8 {
            let raw = u32::from_be_bytes(bytes[..4].try_into().unwrap());
            let (length, header) = if raw == 1 && bytes.len() >= 16 {
                let extended = u64::from_be_bytes(bytes[8..16].try_into().unwrap());
                let Ok(length) = usize::try_from(extended) else {
                    return;
                };
                (length, 16)
            } else if raw == 0 {
                (bytes.len(), 8)
            } else {
                (raw as usize, 8)
            };
            if length < header || length > bytes.len() {
                return;
            }
            let kind = &bytes[4..8];
            let payload = &bytes[header..length];
            match kind {
                b"meta" => {
                    if let Some(children) = payload.get(4..) {
                        walk(children, depth + 1, false, best);
                    }
                }
                b"iprp" => walk(payload, depth + 1, false, best),
                b"ipco" => walk(payload, depth + 1, true, best),
                b"ispe" if properties && payload.len() >= 12 => {
                    let width = u32::from_be_bytes(payload[4..8].try_into().unwrap());
                    let height = u32::from_be_bytes(payload[8..12].try_into().unwrap());
                    if width > 0 && height > 0 {
                        let oversized = width > CARD_PREVIEW_MAX_DIMENSION
                            || height > CARD_PREVIEW_MAX_DIMENSION
                            || u64::from(width) * u64::from(height) > CARD_PREVIEW_MAX_PIXELS;
                        let previous_oversized = best.is_some_and(|(w, h)| {
                            w > CARD_PREVIEW_MAX_DIMENSION
                                || h > CARD_PREVIEW_MAX_DIMENSION
                                || u64::from(w) * u64::from(h) > CARD_PREVIEW_MAX_PIXELS
                        });
                        if !previous_oversized
                            && (oversized
                                || best.is_none_or(|(w, h)| {
                                    u64::from(width) * u64::from(height)
                                        > u64::from(w) * u64::from(h)
                                }))
                        {
                            *best = Some((width, height));
                        }
                    }
                }
                _ => {}
            }
            bytes = &bytes[length..];
        }
    }
    let mut dimensions = None;
    walk(bytes, 0, false, &mut dimensions);
    dimensions
}

/// 按静态预算门槛（32 MiB / 单帧 16M 像素 / 单边 16384）判定是否必须降入 Level 2。
fn static_level2_reason(width: u32, height: u32, source_bytes: u64) -> Option<GifDegradeReason> {
    if source_bytes > CARD_PREVIEW_MAX_SOURCE_BYTES {
        return Some(GifDegradeReason::FileTooLarge);
    }
    if width == 0 || height == 0 {
        return Some(GifDegradeReason::DecodeFailed);
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if width > CARD_PREVIEW_MAX_DIMENSION
        || height > CARD_PREVIEW_MAX_DIMENSION
        || pixels > CARD_PREVIEW_MAX_PIXELS
    {
        return Some(GifDegradeReason::ResolutionTooLarge);
    }
    None
}

/// 构造普通静态非 GIF 图片（或已完成判定的基础结构）的规范化元数据。
fn finalize_static_image_metadata(
    width: u32,
    height: u32,
    source_bytes: u64,
) -> HistoryImageMetadata {
    let base = HistoryImageMetadata {
        schema_version: HISTORY_IMAGE_METADATA_SCHEMA_VERSION,
        width,
        height,
        is_gif: false,
        is_animated_gif: Some(false),
        frame_count: 1,
        all_frames_verified: false,
        preview_tier: GifPreviewTier::StaticImage,
        degrade_reason: GifDegradeReason::None,
        source_bytes,
        preview_limited: false,
        animation_limited: false,
    };
    if let Some(reason) = static_level2_reason(width, height, source_bytes) {
        base.with_tier(GifPreviewTier::MetadataPlaceholderOnly, reason)
    } else {
        base.with_tier(GifPreviewTier::StaticImage, GifDegradeReason::None)
    }
}

/// 针对 `> 32 MiB` 的超大本地文件构建 Level 2 元数据占位：
/// 仅对 GIF 调用 13 字节 O(1) 轻读头保留 `is_gif = true` 与逻辑宽高，绝不进入块扫描或像素解码；
/// 若打开或读取发生 I/O 错误直接返回 `Err`，绝不向磁盘持久化 `is_gif = false` 的假元数据。
pub fn oversized_metadata_for_path(
    path: &str,
    source_bytes: u64,
) -> Result<HistoryImageMetadata, String> {
    let gif_header = crate::gif_inspect::peek_gif_header_from_file(Path::new(path))?;
    let (is_gif, width, height) = match gif_header {
        Some((w, h)) => (true, w, h),
        None => (false, 0, 0),
    };
    Ok(HistoryImageMetadata {
        schema_version: HISTORY_IMAGE_METADATA_SCHEMA_VERSION,
        width,
        height,
        is_gif,
        is_animated_gif: Some(false),
        frame_count: 0,
        all_frames_verified: false,
        preview_tier: GifPreviewTier::MetadataPlaceholderOnly,
        degrade_reason: GifDegradeReason::FileTooLarge,
        source_bytes,
        preview_limited: true,
        animation_limited: true,
    })
}

/// 按严格四维预算 + 全帧 LZW 验真规则，对单次 `inspect_gif` 输出进行精确分级（严格大于才降级）。
fn classify_gif_metadata(
    width: u32,
    height: u32,
    source_bytes: u64,
    bytes: &[u8],
    inspection: Result<GifInspection, String>,
) -> HistoryImageMetadata {
    let base = HistoryImageMetadata {
        schema_version: HISTORY_IMAGE_METADATA_SCHEMA_VERSION,
        width,
        height,
        is_gif: true,
        is_animated_gif: Some(false),
        frame_count: 0,
        all_frames_verified: false,
        preview_tier: GifPreviewTier::MetadataPlaceholderOnly,
        degrade_reason: GifDegradeReason::DecodeFailed,
        source_bytes,
        preview_limited: true,
        animation_limited: true,
    };

    if let Some(reason) = static_level2_reason(width, height, source_bytes) {
        return base.with_tier(GifPreviewTier::MetadataPlaceholderOnly, reason);
    }

    match inspection {
        Ok(info) if info.kind == GifKind::ValidSingleFrame => {
            let meta = HistoryImageMetadata {
                width: if info.width > 0 { info.width } else { width },
                height: if info.height > 0 { info.height } else { height },
                is_animated_gif: Some(false),
                frame_count: 1,
                all_frames_verified: info.all_frames_verified,
                ..base
            };
            // 严格对齐终裁书契约表：单帧静态 GIF 只要在 Level 1 静态预算内（<= 32 MiB / 16M / 16384），
            // 统一归入 StaticImage，绝不因 > 10 MiB 被误降为 StaticPosterOnly 弹出 Still preview。
            meta.with_tier(GifPreviewTier::StaticImage, GifDegradeReason::None)
        }
        Ok(info) if info.kind == GifKind::ValidAnimated => {
            let w = if info.width > 0 { info.width } else { width };
            let h = if info.height > 0 { info.height } else { height };
            let pixels = u64::from(w).saturating_mul(u64::from(h));
            let total_pixels = pixels.saturating_mul(u64::from(info.frame_count));
            let meta = HistoryImageMetadata {
                width: w,
                height: h,
                is_animated_gif: Some(true),
                frame_count: info.frame_count,
                all_frames_verified: info.all_frames_verified,
                ..base
            };

            // Level 0（AutoPlayOnFocus）精确四维 + 全帧验真门槛：严格大于才降级至 Level 1。
            if source_bytes > ANIMATED_PREVIEW_MAX_SOURCE_BYTES {
                meta.with_tier(
                    GifPreviewTier::StaticPosterOnly,
                    GifDegradeReason::FileTooLarge,
                )
            } else if u64::from(info.frame_count) > ANIMATION_FRAMES {
                meta.with_tier(
                    GifPreviewTier::StaticPosterOnly,
                    GifDegradeReason::TooManyFrames,
                )
            } else if w > ANIMATION_MAX_FRAME_DIMENSION
                || h > ANIMATION_MAX_FRAME_DIMENSION
                || pixels > ANIMATION_MAX_FRAME_PIXELS
            {
                meta.with_tier(
                    GifPreviewTier::StaticPosterOnly,
                    GifDegradeReason::ResolutionTooLarge,
                )
            } else if total_pixels > ANIMATION_PIXELS {
                meta.with_tier(
                    GifPreviewTier::StaticPosterOnly,
                    GifDegradeReason::DecodedMemoryTooLarge,
                )
            } else if !info.all_frames_verified || info.frame_count < 2 {
                meta.with_tier(
                    GifPreviewTier::StaticPosterOnly,
                    GifDegradeReason::DecodeFailed,
                )
            } else {
                meta.with_tier(GifPreviewTier::AutoPlayOnFocus, GifDegradeReason::None)
            }
        }
        Ok(_) => {
            // 坏尾或未通过完整多帧校验的 GIF：绝不升格为 is_animated_gif = Some(true)。
            // 若第 0 帧逻辑画布可在 Automatic 预算内安全解码，则降入 Level 1 静态海报；否则降入 Level 2。
            match crate::gif_inspect::decode_gif_first_frame_rgba(bytes, ImageOperation::Automatic)
            {
                Ok(_) => base.with_tier(
                    GifPreviewTier::StaticPosterOnly,
                    GifDegradeReason::DecodeFailed,
                ),
                Err(err) if is_limit_error(&err) => base.with_tier(
                    GifPreviewTier::MetadataPlaceholderOnly,
                    GifDegradeReason::DecodedMemoryTooLarge,
                ),
                Err(_) => base.with_tier(
                    GifPreviewTier::MetadataPlaceholderOnly,
                    GifDegradeReason::DecodeFailed,
                ),
            }
        }
        Err(err) if is_limit_error(&err) => base.with_tier(
            GifPreviewTier::MetadataPlaceholderOnly,
            GifDegradeReason::DecodedMemoryTooLarge,
        ),
        Err(_) => base.with_tier(
            GifPreviewTier::MetadataPlaceholderOnly,
            GifDegradeReason::DecodeFailed,
        ),
    }
}

pub fn source_cache_key(path: &str) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();

    let mut hasher = Sha256::new();
    hasher.update(path.as_bytes());
    hasher.update(metadata.len().to_le_bytes());
    hasher.update(modified.to_le_bytes());
    Some(hex::encode(hasher.finalize()))
}

/// 根据已锁定的源指纹计算精确的 `metadata.json` 目标路径（严禁在落盘时按现行文件重新算指纹）。
pub(crate) fn metadata_cache_path_for_fingerprint(fingerprint: &str) -> PathBuf {
    PathBuf::from(app_runtime_dir(&["image_preview_cache"]))
        .join(format!("{fingerprint}.metadata.json"))
}

pub(crate) fn metadata_cache_path(path: &str) -> Option<PathBuf> {
    source_cache_key(path).map(|key| metadata_cache_path_for_fingerprint(&key))
}

fn read_metadata_cache_v2(
    path: &Path,
    actual_source_bytes: u64,
) -> Option<(HistoryImageMetadata, Option<String>)> {
    let content = fs::read_to_string(path).ok()?;
    let cached: CachedHistoryImageMetadataV2 = serde_json::from_str(&content).ok()?;
    cached.into_validated(actual_source_bytes)
}

#[cfg(test)]
fn read_metadata_cache(path: &Path) -> Option<HistoryImageMetadata> {
    fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
}

/// 真原子替换辅助函数：Windows 使用 `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`，
/// 非 Windows 使用 `fs::rename`；绝不先删旧目标，替换失败时保留原目标完好无损。
fn atomic_replace_file(tmp_path: &Path, target_path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let mut from: Vec<u16> = tmp_path.as_os_str().encode_wide().collect();
        from.push(0);
        let mut to: Vec<u16> = target_path.as_os_str().encode_wide().collect();
        to.push(0);
        unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
            .map_err(|err| std::io::Error::from_raw_os_error(err.code().0 & 0xFFFF))
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(tmp_path, target_path)
    }
}

/// 真原子替换写入 schema v2 磁盘 `metadata.json`：先写同目录唯一临时文件再原子替换目标，
/// 失败时仅清理临时文件并返回 `Err`，绝不先删除既有目标文件。
pub(crate) fn write_metadata_cache_atomic(
    path: &Path,
    metadata: HistoryImageMetadata,
    content_digest: Option<String>,
) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "metadata cache path has no parent".to_string())?;
    fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    let record = CachedHistoryImageMetadataV2::from_metadata(metadata, content_digest)
        .ok_or_else(|| "metadata record failed v2 construction".to_string())?;
    let content = serde_json::to_string(&record).map_err(|err| err.to_string())?;
    let temp_id = METADATA_CACHE_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("metadata.json");
    let temp_path = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        temp_id
    ));
    if let Err(err) = fs::write(&temp_path, content) {
        let _ = fs::remove_file(&temp_path);
        return Err(err.to_string());
    }
    if let Err(err) = atomic_replace_file(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(err.to_string());
    }
    Ok(())
}

/// 读取当前路径经严格 schema v2 与四维自洽校验通过的元数据与可选内容 SHA-256 摘要。
pub(crate) fn read_validated_metadata_and_digest(
    path: &str,
    actual_source_bytes: u64,
) -> Option<(HistoryImageMetadata, Option<String>)> {
    metadata_cache_path(path)
        .as_ref()
        .and_then(|cache| read_metadata_cache_v2(cache, actual_source_bytes))
}

/// 基于单次不可变字节快照纯计算元数据（不写磁盘，供 `media_resources` 在代次门控下发布）。
pub(crate) fn compute_metadata_from_bytes_with_gif_inspection(
    bytes: &[u8],
    precomputed: Option<Result<GifInspection, String>>,
) -> Result<HistoryImageMetadata, String> {
    let source_bytes = bytes.len() as u64;
    let is_gif = crate::gif_inspect::is_gif_header(bytes);
    if is_gif {
        let inspection = precomputed
            .unwrap_or_else(|| crate::gif_inspect::inspect_gif(bytes, ImageOperation::Automatic));
        let (width, height) = match &inspection {
            Ok(info) if info.width > 0 && info.height > 0 => (info.width, info.height),
            _ => {
                if bytes.len() >= 13 {
                    let w = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
                    let h = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
                    if w > 0 && h > 0 {
                        (w, h)
                    } else {
                        image_dimensions_from_bytes(bytes).unwrap_or((0, 0))
                    }
                } else {
                    image_dimensions_from_bytes(bytes).unwrap_or((0, 0))
                }
            }
        };
        Ok(classify_gif_metadata(
            width,
            height,
            source_bytes,
            bytes,
            inspection,
        ))
    } else {
        let (width, height) = image_dimensions_from_bytes(bytes)?;
        Ok(finalize_static_image_metadata(width, height, source_bytes))
    }
}

/// 基于单次不可变字节快照构建元数据；
/// 仅当调用方显式透传读盘前已取得的代次票据 `publish_ticket` 时才经门控原子写盘，
/// 严禁在持有字节后事后取票写盘，防止绕过刷新屏障反写旧数据。
pub(crate) fn metadata_from_bytes_with_gif_inspection_and_digest(
    path: &str,
    bytes: &[u8],
    precomputed: Option<Result<GifInspection, String>>,
    content_digest: Option<String>,
    publish_ticket: Option<(&str, u64)>,
) -> Result<HistoryImageMetadata, String> {
    let metadata = compute_metadata_from_bytes_with_gif_inspection(bytes, precomputed)?;
    if let Some((fingerprint, expected_generation)) = publish_ticket {
        crate::media_resources::publish_metadata_if_current(
            path,
            fingerprint,
            expected_generation,
            false,
            metadata,
            content_digest,
        );
    }
    Ok(metadata)
}

/// 基于内存字节纯计算元数据（无读前票不写盘），允许调用方透传采集期已完成的一次性 `GifInspection` 避免重复扫描。
pub fn metadata_from_bytes_with_gif_inspection(
    path: &str,
    bytes: &[u8],
    precomputed: Option<Result<GifInspection, String>>,
) -> Result<HistoryImageMetadata, String> {
    metadata_from_bytes_with_gif_inspection_and_digest(path, bytes, precomputed, None, None)
}

pub fn metadata_from_bytes(path: &str, bytes: &[u8]) -> Result<HistoryImageMetadata, String> {
    metadata_from_bytes_with_gif_inspection_and_digest(path, bytes, None, None, None)
}

pub fn metadata_for_path(path: &str) -> Result<HistoryImageMetadata, String> {
    // 读盘前先向统一门控取票 (fingerprint, expected_generation)，杜绝冷读取暂停后覆写新代次结果。
    let ticket = crate::media_resources::acquire_metadata_ticket(path);
    let source_bytes = history_store::file_len(path)?;
    if let Some((fingerprint, _)) = &ticket {
        let cache_path = metadata_cache_path_for_fingerprint(fingerprint);
        if let Some((cached, _)) = read_metadata_cache_v2(&cache_path, source_bytes) {
            return Ok(cached);
        }
    }

    let (metadata, content_digest) = if source_bytes > CARD_PREVIEW_MAX_SOURCE_BYTES {
        (oversized_metadata_for_path(path, source_bytes)?, None)
    } else {
        // 先做 O(1) 前 6 字节魔数识别；GIF 必须走完整单次 inspect_gif + 四维分级，
        // 非 GIF 普通格式仅读头获取尺寸而不做像素解码。若发生任何瞬态 I/O 错误直接向上返回 Err，绝不落盘假数据。
        let mut header = [0_u8; 6];
        let read = fs::File::open(path)
            .map_err(|error| error.to_string())?
            .read(&mut header)
            .map_err(|error| error.to_string())?;
        let is_gif = read == 6 && crate::gif_inspect::is_gif_header(&header);
        if is_gif {
            let bytes = read_card_source(path)?;
            let digest = hex::encode(Sha256::digest(&bytes));
            (
                compute_metadata_from_bytes_with_gif_inspection(&bytes, None)?,
                Some(digest),
            )
        } else if let Ok((width, height)) = image::image_dimensions(path) {
            (
                finalize_static_image_metadata(width, height, source_bytes),
                None,
            )
        } else {
            let bytes = read_card_source(path)?;
            let digest = hex::encode(Sha256::digest(&bytes));
            (
                compute_metadata_from_bytes_with_gif_inspection(&bytes, None)?,
                Some(digest),
            )
        }
    };

    #[cfg(test)]
    {
        let hook = TEST_METADATA_FOR_PATH_BEFORE_PUBLISH_HOOK
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        if let Some(hook) = hook {
            hook(path);
        }
    }

    if let Some((fingerprint, expected_generation)) = ticket {
        crate::media_resources::publish_metadata_if_current(
            path,
            &fingerprint,
            expected_generation,
            false,
            metadata,
            content_digest,
        );
    }
    Ok(metadata)
}

pub fn card_preview_cache_path(path: &str) -> Result<PathBuf, String> {
    let source_key = source_cache_key(path).ok_or_else(|| "image source is missing".to_string())?;
    card_preview_cache_path_for_key(&source_key)
}

pub(crate) fn card_preview_cache_path_for_key(source_key: &str) -> Result<PathBuf, String> {
    let mut hasher = Sha256::new();
    hasher.update(CARD_PREVIEW_CACHE_VERSION.as_bytes());
    hasher.update(source_key.as_bytes());
    let cache_dir = PathBuf::from(app_runtime_dir(&["image_preview_cache"]));
    fs::create_dir_all(&cache_dir).map_err(|err| err.to_string())?;
    Ok(cache_dir.join(format!("{}.png", hex::encode(hasher.finalize()))))
}

pub fn decode_lock() -> Result<MutexGuard<'static, ()>, String> {
    IMAGE_DECODE_LOCK
        .lock()
        .map_err(|_| "image preview decode lock is poisoned".to_string())
}

pub fn decode_card_image(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    crate::clipboard_budget::decode_image(bytes, ImageOperation::Automatic)
}

#[cfg(test)]
mod svg_metadata_tests {
    use super::*;

    fn gif_frames(width: u16, height: u16, count: usize) -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        gif.extend(width.to_le_bytes());
        gif.extend(height.to_le_bytes());
        gif.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        for _ in 0..count {
            gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0]);
        }
        gif.push(0x3b);
        gif
    }

    #[test]
    fn gif_four_dimension_boundaries_classify_accurately() {
        // 1. 帧数边界：200 帧 PASS Level 0，201 帧降 Level 1（TooManyFrames）。
        let ok_200 = metadata_from_bytes("", &gif_frames(1, 1, 200)).unwrap();
        assert_eq!(ok_200.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!(ok_200.degrade_reason, GifDegradeReason::None);
        assert_eq!(ok_200.frame_count, 200);
        assert!(ok_200.all_frames_verified);
        assert!(ok_200.has_gif_animation());
        assert!(!ok_200.preview_limited);
        assert!(!ok_200.animation_limited);

        let over_201 = metadata_from_bytes("", &gif_frames(1, 1, 201)).unwrap();
        assert_eq!(over_201.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(over_201.degrade_reason, GifDegradeReason::TooManyFrames);
        assert_eq!(over_201.frame_count, 201);
        assert!(!over_201.all_frames_verified);
        assert!(over_201.has_gif_animation());
        assert!(!over_201.preview_limited);
        assert!(over_201.animation_limited);

        // 2. 累计画布像素边界：1000x1000x64 PASS Level 0，1000x1000x65 降 Level 1（DecodedMemoryTooLarge）。
        let ok_64m = metadata_from_bytes("", &gif_frames(1000, 1000, 64)).unwrap();
        assert_eq!(ok_64m.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!(ok_64m.degrade_reason, GifDegradeReason::None);
        assert!(ok_64m.all_frames_verified);

        let over_65m = metadata_from_bytes("", &gif_frames(1000, 1000, 65)).unwrap();
        assert_eq!(over_65m.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(
            over_65m.degrade_reason,
            GifDegradeReason::DecodedMemoryTooLarge
        );
        assert!(!over_65m.all_frames_verified);
        assert!(over_65m.animation_limited);
        assert!(!over_65m.preview_limited);

        // 3. 单帧分辨率与单边保守门槛：1920x1080x2 PASS Level 0；
        //    2500x1000x2（超 2,073,600）与 4097x2x2（超 4096 边长）均降 Level 1（ResolutionTooLarge）。
        let ok_1080p = metadata_from_bytes("", &gif_frames(1920, 1080, 2)).unwrap();
        assert_eq!(ok_1080p.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!(ok_1080p.degrade_reason, GifDegradeReason::None);
        assert!(ok_1080p.allows_gif_autoplay());

        let over_1080p = metadata_from_bytes("", &gif_frames(2500, 1000, 2)).unwrap();
        assert_eq!(over_1080p.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(
            over_1080p.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
        assert!(over_1080p.has_gif_animation());
        assert!(!over_1080p.allows_gif_autoplay());
        assert!(over_1080p.animation_limited);
        assert!(!over_1080p.preview_limited);

        let over_4096_side = metadata_from_bytes("", &gif_frames(4097, 2, 2)).unwrap();
        assert_eq!(
            over_4096_side.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(
            over_4096_side.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
        assert!(over_4096_side.has_gif_animation());
        assert!(over_4096_side.animation_limited);
        assert!(!over_4096_side.preview_limited);

        // 4. 文件体积边界：10 MiB 恰好 PASS Level 0，10 MiB + 1 B 降 Level 1（FileTooLarge）。
        let mut exact_10mib = gif_frames(2, 2, 2);
        exact_10mib.resize(ANIMATED_PREVIEW_MAX_SOURCE_BYTES as usize, 0);
        let ok_10mib = metadata_from_bytes("", &exact_10mib).unwrap();
        assert_eq!(ok_10mib.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!(ok_10mib.degrade_reason, GifDegradeReason::None);

        let mut over_10mib = exact_10mib;
        over_10mib.push(0);
        let over_10mib_meta = metadata_from_bytes("", &over_10mib).unwrap();
        assert_eq!(
            over_10mib_meta.preview_tier,
            GifPreviewTier::StaticPosterOnly
        );
        assert_eq!(
            over_10mib_meta.degrade_reason,
            GifDegradeReason::FileTooLarge
        );
        assert!(over_10mib_meta.has_gif_animation());
        assert!(over_10mib_meta.animation_limited);
        assert!(!over_10mib_meta.preview_limited);

        // 5. 坏尾 GIF：第 0 帧安全可解时降入 Level 1（StaticPosterOnly）且绝不升格为动图。
        let mut truncated_tail = gif_frames(2, 2, 2);
        assert_eq!(truncated_tail.pop(), Some(0x3b));
        let bad_tail_meta = metadata_from_bytes("", &truncated_tail).unwrap();
        assert_eq!(bad_tail_meta.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(bad_tail_meta.degrade_reason, GifDegradeReason::DecodeFailed);
        assert_eq!(bad_tail_meta.is_animated_gif, Some(false));
        assert!(!bad_tail_meta.has_gif_animation());
    }

    #[test]
    fn oversized_local_gif_uses_13_byte_header_peek_without_full_decode() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let huge_gif = root.path().join("huge-local.gif");
        {
            let mut file = fs::File::create(&huge_gif).unwrap();
            let mut header = b"GIF89a".to_vec();
            header.extend(1920u16.to_le_bytes());
            header.extend(1080u16.to_le_bytes());
            header.extend([0x80, 0, 0]);
            std::io::Write::write_all(&mut file, &header).unwrap();
            file.set_len(CARD_PREVIEW_MAX_SOURCE_BYTES + 1).unwrap();
        }
        let meta = metadata_for_path(huge_gif.to_str().unwrap()).unwrap();
        assert_eq!(meta.schema_version, HISTORY_IMAGE_METADATA_SCHEMA_VERSION);
        assert!(meta.is_gif);
        assert_eq!(meta.is_animated_gif, Some(false));
        assert_eq!((meta.width, meta.height), (1920, 1080));
        assert_eq!(meta.source_bytes, CARD_PREVIEW_MAX_SOURCE_BYTES + 1);
        assert_eq!(meta.preview_tier, GifPreviewTier::MetadataPlaceholderOnly);
        assert_eq!(meta.degrade_reason, GifDegradeReason::FileTooLarge);
        assert!(meta.preview_limited);
        assert!(meta.animation_limited);
    }

    #[test]
    fn gif_frame_budget_survives_metadata_cache_reload() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());
        let path = root.path().join("many-frames.gif");
        fs::write(&path, gif_frames(1, 1, 201)).unwrap();
        let path = path.to_str().unwrap();
        let first = metadata_for_path(path).unwrap();
        assert_eq!(first.schema_version, HISTORY_IMAGE_METADATA_SCHEMA_VERSION);
        assert_eq!(first.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(first.degrade_reason, GifDegradeReason::TooManyFrames);
        assert!(first.animation_limited);
        assert!(!first.preview_limited);
        assert_eq!(metadata_for_path(path).unwrap(), first);
    }

    #[test]
    fn legacy_v7_201_frame_metadata_cache_recomputes_and_blocks_autoplay_escape() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let path = root.path().join("legacy-201-frames.gif");
        let bytes = gif_frames(2, 2, 201);
        fs::write(&path, &bytes).unwrap();
        let path_str = path.to_str().unwrap();

        // 模拟旧版 card-preview-v7 缓存（缺 schemaVersion / previewTier / animationLimited=false），
        // 必须触发全量重算并降为 StaticPosterOnly（TooManyFrames），绝不允许逃逸为 AutoPlayOnFocus。
        let cache_path = metadata_cache_path(path_str).unwrap();
        fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        fs::write(
            &cache_path,
            format!(
                r#"{{"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"sourceBytes":{},"previewLimited":false,"animationLimited":false}}"#,
                bytes.len()
            ),
        )
        .unwrap();

        let recomputed = metadata_for_path(path_str).unwrap();
        assert_eq!(
            recomputed.schema_version,
            HISTORY_IMAGE_METADATA_SCHEMA_VERSION
        );
        assert_eq!(recomputed.frame_count, 201);
        assert!(!recomputed.all_frames_verified);
        assert_eq!(recomputed.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(recomputed.degrade_reason, GifDegradeReason::TooManyFrames);
        assert!(recomputed.animation_limited);
        assert!(!recomputed.preview_limited);
        assert!(!recomputed.allows_gif_autoplay());

        let persisted = read_metadata_cache(&cache_path).unwrap();
        assert_eq!(persisted, recomputed);
    }

    #[test]
    fn transient_io_error_during_recompute_never_persists_false_metadata() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // 用目录路径模拟可获取 metadata 但 File::open 失败的瞬态 I/O 场景：
        // 即使预先写入旧版未升版缓存，重算遇 I/O 错误时必须直接返回 Err 且不得向磁盘覆写假 false 元数据。
        let dir_source = root.path().join("unreadable-dir.gif");
        fs::create_dir(&dir_source).unwrap();
        let dir_str = dir_source.to_str().unwrap();
        let cache_path = metadata_cache_path(dir_str).unwrap();
        fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
        let legacy_raw = r#"{"width":4,"height":4,"isGif":true}"#;
        fs::write(&cache_path, legacy_raw).unwrap();

        let err = metadata_for_path(dir_str);
        assert!(err.is_err(), "瞬态打开错误必须向上返回 Err");
        assert_eq!(
            fs::read_to_string(&cache_path).unwrap(),
            legacy_raw,
            "瞬态读错绝不可向磁盘持久化 is_animated_gif=false 或假元数据"
        );
    }

    #[test]
    fn gif_metadata_distinguishes_single_frame_from_animated_gif() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let single_path = root.path().join("single.gif");
        fs::write(&single_path, gif_frames(2, 2, 1)).unwrap();
        let single = metadata_for_path(single_path.to_str().unwrap()).unwrap();
        assert!(single.is_gif);
        assert_eq!(single.is_animated_gif, Some(false));
        assert_eq!(single.preview_tier, GifPreviewTier::StaticImage);
        assert!(!single.has_gif_animation());
        assert!(!single.animation_limited);

        let multi_path = root.path().join("animated.gif");
        fs::write(&multi_path, gif_frames(2, 2, 2)).unwrap();
        let multi = metadata_for_path(multi_path.to_str().unwrap()).unwrap();
        assert!(multi.is_gif);
        assert_eq!(multi.is_animated_gif, Some(true));
        assert_eq!(multi.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert!(multi.has_gif_animation());
        assert!(!multi.animation_limited);

        // 旧版 metadata.json（含 isGif=true 但缺 schemaVersion 与 isAnimatedGif 字段）指向单帧 GIF 时，
        // 必须全量重算并回写 schemaVersion=2 与 is_animated_gif=Some(false)，绝不默认判 true。
        let legacy_single_cache = metadata_cache_path(single_path.to_str().unwrap()).unwrap();
        fs::write(
            &legacy_single_cache,
            r#"{"width":2,"height":2,"isGif":true}"#,
        )
        .unwrap();
        let repaired_single = metadata_for_path(single_path.to_str().unwrap()).unwrap();
        assert!(repaired_single.is_gif);
        assert_eq!(repaired_single.is_animated_gif, Some(false));
        assert_eq!(repaired_single.preview_tier, GifPreviewTier::StaticImage);
        assert!(!repaired_single.has_gif_animation());
        let persisted_single = read_metadata_cache(&legacy_single_cache).unwrap();
        assert_eq!(
            persisted_single.schema_version,
            HISTORY_IMAGE_METADATA_SCHEMA_VERSION
        );
        assert_eq!(persisted_single.is_animated_gif, Some(false));

        // 旧版 metadata.json 指向真多帧动图时，自动全量重算并回写 schemaVersion=2 与 is_animated_gif=Some(true)。
        let legacy_multi_cache = metadata_cache_path(multi_path.to_str().unwrap()).unwrap();
        fs::write(
            &legacy_multi_cache,
            r#"{"width":2,"height":2,"isGif":true}"#,
        )
        .unwrap();
        let repaired_multi = metadata_for_path(multi_path.to_str().unwrap()).unwrap();
        assert!(repaired_multi.has_gif_animation());
        assert_eq!(repaired_multi.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!(
            read_metadata_cache(&legacy_multi_cache)
                .unwrap()
                .is_animated_gif,
            Some(true)
        );
    }

    #[test]
    fn svg_dimensions_participate_in_the_existing_pixel_budget() {
        let (width, height) = image_dimensions_from_bytes(br#"<svg xmlns="http://www.w3.org/2000/svg" width="12000" height="5000"><rect width="100%" height="100%"/></svg>"#).unwrap();
        let metadata = finalize_static_image_metadata(width, height, 128);
        assert_eq!((width, height), (12_000, 5_000));
        assert!(metadata.preview_limited);
        assert_eq!(
            metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            metadata.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
    }
    fn image_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        bytes.extend(kind);
        bytes.extend(body);
        bytes
    }

    fn avif_header(width: u32, height: u32) -> Vec<u8> {
        let mut spatial = vec![0; 4];
        spatial.extend(width.to_be_bytes());
        spatial.extend(height.to_be_bytes());
        let properties = image_box(b"iprp", &image_box(b"ipco", &image_box(b"ispe", &spatial)));
        let mut meta = vec![0; 4];
        meta.extend(properties);
        let mut bytes = image_box(b"ftyp", b"avif\0\0\0\0avif");
        bytes.extend(image_box(b"meta", &meta));
        bytes
    }

    #[test]
    fn browser_supported_avif_keeps_dimensions_without_a_native_pixel_decoder() {
        assert_eq!(
            image_dimensions_from_bytes(&avif_header(320, 180)).unwrap(),
            (320, 180)
        );
        assert_eq!(iso_image_dimensions(b"\0\0\0\x04ftyp"), None);
    }

    #[test]
    fn avif_spatial_properties_obey_dimension_limits() {
        let (width, height) = image_dimensions_from_bytes(&avif_header(20_000, 1)).unwrap();
        let metadata = finalize_static_image_metadata(width, height, 68);
        assert!(metadata.preview_limited);
        assert_eq!(
            metadata.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            metadata.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
    }

    #[test]
    fn strict_v2_cache_rejects_missing_fields_or_contradictory_201_frame_entries() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let path = root.path().join("strict-201.gif");
        let bytes = gif_frames(2, 2, 201);
        fs::write(&path, &bytes).unwrap();
        let path_str = path.to_str().unwrap();
        let cache_path = metadata_cache_path(path_str).unwrap();
        fs::create_dir_all(cache_path.parent().unwrap()).unwrap();

        // 情形 A：写 schemaVersion=2 但缺 previewTier（必须因严格必填字段反序列化失败而重算）。
        fs::write(
            &cache_path,
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":201,"allFramesVerified":false,"degradeReason":"none","sourceBytes":{},"previewLimited":false,"animationLimited":false}}"#,
                bytes.len()
            ),
        )
        .unwrap();
        let recomputed_a = metadata_for_path(path_str).unwrap();
        assert_eq!(recomputed_a.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(recomputed_a.degrade_reason, GifDegradeReason::TooManyFrames);
        assert!(recomputed_a.animation_limited);

        // 情形 B：写 schemaVersion=2 且字段齐全，但 201 帧伪标为 autoPlayOnFocus + animationLimited=false（必须因四维自洽校验失败而重算）。
        fs::write(
            &cache_path,
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":201,"allFramesVerified":true,"previewTier":"autoPlayOnFocus","degradeReason":"none","sourceBytes":{},"previewLimited":false,"animationLimited":false}}"#,
                bytes.len()
            ),
        )
        .unwrap();
        let recomputed_b = metadata_for_path(path_str).unwrap();
        assert_eq!(recomputed_b.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(recomputed_b.degrade_reason, GifDegradeReason::TooManyFrames);
        assert!(recomputed_b.animation_limited);
        assert!(!recomputed_b.allows_gif_autoplay());

        // 情形 C：StaticPosterOnly / MetadataPlaceholderOnly 伪造 degradeReason="none" 时必须被拒绝重算。
        for forged_tier in ["staticPosterOnly", "metadataPlaceholderOnly"] {
            let preview_limited = forged_tier == "metadataPlaceholderOnly";
            fs::write(
                &cache_path,
                format!(
                    r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":201,"allFramesVerified":false,"previewTier":"{forged_tier}","degradeReason":"none","sourceBytes":{},"previewLimited":{preview_limited},"animationLimited":true}}"#,
                    bytes.len()
                ),
            )
            .unwrap();
            assert!(
                read_validated_metadata_and_digest(path_str, bytes.len() as u64).is_none(),
                "降级档位 {forged_tier} 缺失明确 degradeReason 时必须拒绝复用"
            );
            let recomputed_c = metadata_for_path(path_str).unwrap();
            assert_eq!(recomputed_c.preview_tier, GifPreviewTier::StaticPosterOnly);
            assert_eq!(recomputed_c.degrade_reason, GifDegradeReason::TooManyFrames);
        }

        // 情形 D：数值边界与原因矛盾的组合（如 frameCount=1 却标 tooManyFrames、2x2 却标 resolutionTooLarge、
        // 小文件却标 fileTooLarge、isAnimatedGif=true 却标 decodeFailed 等）必须全部拒绝并全量重算。
        let contradictory_records = [
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":1,"allFramesVerified":false,"previewTier":"staticPosterOnly","degradeReason":"tooManyFrames","sourceBytes":{},"previewLimited":false,"animationLimited":true}}"#,
                bytes.len()
            ),
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":10,"allFramesVerified":false,"previewTier":"staticPosterOnly","degradeReason":"tooManyFrames","sourceBytes":{},"previewLimited":false,"animationLimited":true}}"#,
                bytes.len()
            ),
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":10,"allFramesVerified":false,"previewTier":"staticPosterOnly","degradeReason":"fileTooLarge","sourceBytes":{},"previewLimited":false,"animationLimited":true}}"#,
                bytes.len()
            ),
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":10,"allFramesVerified":false,"previewTier":"staticPosterOnly","degradeReason":"resolutionTooLarge","sourceBytes":{},"previewLimited":false,"animationLimited":true}}"#,
                bytes.len()
            ),
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":true,"frameCount":10,"allFramesVerified":false,"previewTier":"staticPosterOnly","degradeReason":"decodeFailed","sourceBytes":{},"previewLimited":false,"animationLimited":true}}"#,
                bytes.len()
            ),
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":false,"frameCount":0,"allFramesVerified":false,"previewTier":"metadataPlaceholderOnly","degradeReason":"fileTooLarge","sourceBytes":{},"previewLimited":true,"animationLimited":true}}"#,
                bytes.len()
            ),
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":false,"frameCount":0,"allFramesVerified":false,"previewTier":"metadataPlaceholderOnly","degradeReason":"resolutionTooLarge","sourceBytes":{},"previewLimited":true,"animationLimited":true}}"#,
                bytes.len()
            ),
            format!(
                r#"{{"schemaVersion":2,"width":2,"height":2,"isGif":true,"isAnimatedGif":false,"frameCount":0,"allFramesVerified":false,"previewTier":"metadataPlaceholderOnly","degradeReason":"sourceMissing","sourceBytes":{},"previewLimited":true,"animationLimited":true}}"#,
                bytes.len()
            ),
        ];
        for forged in contradictory_records {
            fs::write(&cache_path, &forged).unwrap();
            assert!(
                read_validated_metadata_and_digest(path_str, bytes.len() as u64).is_none(),
                "矛盾缓存记录必须被拒绝复用: {forged}"
            );
            let recomputed_d = metadata_for_path(path_str).unwrap();
            assert_eq!(recomputed_d.preview_tier, GifPreviewTier::StaticPosterOnly);
            assert_eq!(recomputed_d.degrade_reason, GifDegradeReason::TooManyFrames);
        }
    }

    #[test]
    fn cold_metadata_for_path_cannot_overwrite_newer_generation_animated_refresh() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        // 构造同长同 mtime 的 4096x4096 超限 L2 GIF A 与健康 4x4 双帧 GIF B。
        let mut oversized_a = gif_frames(4096, 4096, 2);
        let mut healthy_b = gif_frames(4, 4, 2);
        let same_len = oversized_a.len().max(healthy_b.len());
        oversized_a.resize(same_len, 0);
        healthy_b.resize(same_len, 0);

        let path = root.path().join("cold-metadata-vs-refresh.gif");
        fs::write(&path, &oversized_a).unwrap();
        let stamp = fs::metadata(&path).unwrap().modified().unwrap();
        let path_str = path.to_string_lossy().into_owned();

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *TEST_METADATA_FOR_PATH_BEFORE_PUBLISH_HOOK.lock().unwrap() = Some(Box::new(move |_| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        }));

        let cold_path = path_str.clone();
        let cold_thread = std::thread::spawn(move || metadata_for_path(&cold_path));
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("冷 metadata_for_path 应到达落盘前屏障");

        // 在冷读取暂停期间，同长同 mtime 换为健康双帧 GIF B 并完成 Animated(true) 换代落盘。
        fs::write(&path, &healthy_b).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), same_len as u64);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(stamp))
            .unwrap();

        let refreshed =
            tauri::async_runtime::block_on(crate::media_resources::resolve_for_card_width(
                path_str.clone(),
                crate::media_resources::MediaIntent::Animated,
                true,
                240,
            ))
            .unwrap();
        assert_eq!(
            refreshed.metadata.preview_tier,
            GifPreviewTier::AutoPlayOnFocus
        );

        // 放行迟到的冷 metadata_for_path：其取票代次已过期，绝不可覆盖磁盘上健康 B 的元数据。
        release_tx.send(()).unwrap();
        let _ = cold_thread.join().unwrap().unwrap();

        let (persisted, _) = read_validated_metadata_and_digest(&path_str, same_len as u64)
            .expect("磁盘应保留健康 B 的有效 v2 元数据");
        assert_eq!(persisted.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!((persisted.width, persisted.height), (4, 4));
    }

    #[test]
    fn oversized_header_peek_io_error_returns_err_and_never_persists_false_cache() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(root.path().to_string_lossy().into_owned());

        let unreadable = root.path().join("unreadable-oversized-dir.gif");
        fs::create_dir(&unreadable).unwrap();
        let path_str = unreadable.to_str().unwrap();
        let err = oversized_metadata_for_path(path_str, CARD_PREVIEW_MAX_SOURCE_BYTES + 1);
        assert!(err.is_err(), "> 32 MiB 读头遇 I/O 报错必须返回 Err");
        if let Some(cache) = metadata_cache_path(path_str) {
            assert!(
                !cache.exists(),
                "读头 I/O 错误绝不可向磁盘持久化 is_gif=false 假缓存"
            );
        }
    }

    #[test]
    fn single_frame_gif_over_10mib_stays_static_image_and_exact_static_plus_one_boundaries_hold() {
        // 1. 10 MiB + 1 B 单帧 GIF：在 Level 1 静态预算（<= 32 MiB）内，必须归入 StaticImage 而非 StaticPosterOnly。
        let mut big_single_gif = gif_frames(4, 4, 1);
        big_single_gif.resize(ANIMATED_PREVIEW_MAX_SOURCE_BYTES as usize + 1, 0);
        let single_meta = metadata_from_bytes("", &big_single_gif).unwrap();
        assert!(single_meta.is_gif);
        assert_eq!(single_meta.is_animated_gif, Some(false));
        assert_eq!(single_meta.frame_count, 1);
        assert_eq!(single_meta.preview_tier, GifPreviewTier::StaticImage);
        assert_eq!(single_meta.degrade_reason, GifDegradeReason::None);
        assert!(!single_meta.preview_limited);
        assert!(!single_meta.animation_limited);

        // 2. 4096x2x2（精确等号 PASS Level 0）vs 4097x2x2（Level 1 ResolutionTooLarge）。
        let exact_4096 = metadata_from_bytes("", &gif_frames(4096, 2, 2)).unwrap();
        assert_eq!(exact_4096.preview_tier, GifPreviewTier::AutoPlayOnFocus);
        assert_eq!(exact_4096.degrade_reason, GifDegradeReason::None);
        assert!(exact_4096.allows_gif_autoplay());

        let over_4097 = metadata_from_bytes("", &gif_frames(4097, 2, 2)).unwrap();
        assert_eq!(over_4097.preview_tier, GifPreviewTier::StaticPosterOnly);
        assert_eq!(
            over_4097.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );

        // 3. 静态精确等号与 +1 边界：32 MiB vs 32 MiB + 1 B；4000x4000 (16,000,000) vs 4001x4000；16384x1 vs 16385x1。
        let exact_32mib = finalize_static_image_metadata(100, 100, CARD_PREVIEW_MAX_SOURCE_BYTES);
        assert_eq!(exact_32mib.preview_tier, GifPreviewTier::StaticImage);
        assert!(!exact_32mib.preview_limited);

        let over_32mib =
            finalize_static_image_metadata(100, 100, CARD_PREVIEW_MAX_SOURCE_BYTES + 1);
        assert_eq!(
            over_32mib.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(over_32mib.degrade_reason, GifDegradeReason::FileTooLarge);

        let exact_16m = finalize_static_image_metadata(4000, 4000, 1024);
        assert_eq!(exact_16m.preview_tier, GifPreviewTier::StaticImage);
        assert!(!exact_16m.preview_limited);

        let over_16m = finalize_static_image_metadata(4001, 4000, 1024);
        assert_eq!(
            over_16m.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            over_16m.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );

        // 双边均 <= 16384 且总像素紧贴 16,000,000 上限的越界样本：1206 * 13267 = 16,000,002 -> L2。
        let tight_over_16m = finalize_static_image_metadata(1206, 13_267, 1024);
        assert_eq!(
            tight_over_16m.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            tight_over_16m.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
        assert!(tight_over_16m.preview_limited);

        let exact_16384 = finalize_static_image_metadata(16_384, 1, 1024);
        assert_eq!(exact_16384.preview_tier, GifPreviewTier::StaticImage);
        assert!(!exact_16384.preview_limited);

        let over_16385 = finalize_static_image_metadata(16_385, 1, 1024);
        assert_eq!(
            over_16385.preview_tier,
            GifPreviewTier::MetadataPlaceholderOnly
        );
        assert_eq!(
            over_16385.degrade_reason,
            GifDegradeReason::ResolutionTooLarge
        );
    }
}
