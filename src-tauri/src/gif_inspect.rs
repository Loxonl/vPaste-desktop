//! 共享 GIF 限额逐帧分类与首帧画布合成模块。
//!
//! 用于 Windows/macOS 剪贴板采集、写回分流与图片预览元数据统一判定：
//! - 锁内仅使用 `validate_gif_header_budget` 执行 O(1) 魔数与逻辑画布尺寸预算预检；
//! - 超大文件降级占位使用 `peek_gif_header_from_file` 仅读取前 13 字节校验头与逻辑画布宽高；
//! - 关板后使用 `inspect_gif` 执行单次全块结构扫描至流尾 `0x3b` + 预算内逐帧 LZW 真实解码；
//! - 使用 `decode_gif_first_frame_rgba` 合成完整逻辑画布尺寸的第 1 帧（正确处理子帧偏移与透明背景）。

use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, ImageDecoder, ImageError, Limits, RgbaImage};

use crate::clipboard_budget::{
    limit_error, validate_dimensions, ImageOperation, ANIMATION_FRAMES, ANIMATION_PIXELS,
    IMAGE_SOURCE_BYTES, MAX_DIMENSION,
};

/// GIF 全块结构扫描允许的最大帧描述符数量，防止畸形输入触发无限循环。
const MAX_STRUCTURAL_FRAMES: u64 = 10_000;

/// GIF 经全块结构与逐帧 LZW 解码校验后的分类结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GifKind {
    /// 经块结构与逐帧 LZW 解码完整校验至流尾 `0x3b`，确证仅含 1 个有效帧。
    ValidSingleFrame,
    /// 经逐帧解码确证至少含 2 个有效可解码帧，且完整结构至流尾 `0x3b` 合法。
    ValidAnimated,
    /// 非有效 GIF，或存在结构截断、缺失 `0x3b`、LZW 损坏等问题。
    Invalid,
}

/// 单次有界探测 `inspect_gif` 的综合输出。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GifInspection {
    /// GIF 合法性与单帧/多帧分类。
    pub kind: GifKind,
    /// 逻辑画布宽度（像素）。
    pub width: u32,
    /// 逻辑画布高度（像素）。
    pub height: u32,
    /// 块扫描确认的总帧描述符数（无效时为 0）。
    pub frame_count: u32,
    /// 是否在播放预算内（帧数 `<= ANIMATION_FRAMES` 且累计画布像素 `<= ANIMATION_PIXELS`）
    /// 将全部帧 LZW 解码校验通过直至迭代器返回 `None`；超播放预算截断停扫时为 `false`。
    pub all_frames_verified: bool,
}

/// 快速判断字节切片是否具备 6 字节 GIF 魔数（`GIF87a` / `GIF89a`）。
pub fn is_gif_header(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a")
}

/// 从内存前 13 字节解析合法 GIF 魔数与非零逻辑画布宽高，不做任何块扫描或像素解码。
fn peek_gif_header_from_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    if !is_gif_header(bytes) || bytes.len() < 13 {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

/// O(1) 轻量文件头读取：仅打开文件读取前 13 字节校验 `GIF87a`/`GIF89a` 魔数与非零逻辑宽高。
///
/// 严格区分三类返回：
/// - `Ok(Some((w, h)))`：确证具备合法 13 字节 GIF 头且宽高非零；
/// - `Ok(None)`：确定非 GIF 文件、不足 13 字节或宽高为 0；
/// - `Err(io_err)`：打开或读取文件时发生 I/O 错误（如权限不足、句柄异常等），严禁静默伪装为非 GIF。
///
/// 绝不读取第 13 字节之后的任何内容，不进入块扫描或像素解码，专用于 `> 32 MiB` 超大本地
/// `.gif` 文件在 Level 2 元数据占位卡中准确识别格式与逻辑尺寸。
pub fn peek_gif_header_from_file(path: &Path) -> Result<Option<(u32, u32)>, String> {
    let mut file = File::open(path).map_err(|err| err.to_string())?;
    let mut header = [0_u8; 13];
    let mut filled = 0_usize;
    while filled < header.len() {
        match file.read(&mut header[filled..]) {
            Ok(0) => return Ok(None),
            Ok(n) => filled += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err.to_string()),
        }
    }
    Ok(peek_gif_header_from_bytes(&header))
}

/// 锁内 O(1) 轻量预检：仅校验 GIF 魔数、总字节预算与逻辑屏幕尺寸预算，严禁做像素/LZW 解码。
///
/// - 返回 `Ok(Some((w, h)))`：具备合法 GIF 头且在安全预算内；
/// - 返回 `Ok(None)`：非合法 GIF 头（如非 GIF 字节、长度不足 13 字节或逻辑宽高为 0）；
/// - 返回 `Err(limit_error)`：超出字节上限或像素/边长预算，必须硬拒绝不降级。
pub fn validate_gif_header_budget(
    bytes: &[u8],
    operation: ImageOperation,
) -> Result<Option<(u32, u32)>, String> {
    if !is_gif_header(bytes) || bytes.len() < 13 {
        return Ok(None);
    }
    if bytes.len() > IMAGE_SOURCE_BYTES {
        return Err(limit_error());
    }
    let Some((width, height)) = peek_gif_header_from_bytes(bytes) else {
        return Ok(None);
    };
    validate_dimensions(width, height, operation)?;
    Ok(Some((width, height)))
}

/// 跳过 GIF 数据子块链（以长度 0 终结），任一越界返回 `None`。
fn skip_sub_blocks(bytes: &[u8], offset: &mut usize) -> Option<()> {
    loop {
        let size = *bytes.get(*offset)? as usize;
        *offset += 1;
        if size == 0 {
            return Some(());
        }
        bytes.get(*offset..*offset + size)?;
        *offset += size;
    }
}

/// 从头完整扫描 GIF 块结构直至合法流尾 `0x3b`，返回校验通过的帧描述符总数。
///
/// 任何块越界、帧矩形超出逻辑画布、未知块标签或缺失流尾 `0x3b` 均返回 `None`。
fn scan_gif_structural_frames(bytes: &[u8], width: u32, height: u32) -> Option<u64> {
    let packed = *bytes.get(10)?;
    let gct_bytes = if packed & 0x80 != 0 {
        3usize << ((packed & 0x07) + 1)
    } else {
        0
    };
    let mut offset = 13usize.checked_add(gct_bytes)?;
    bytes.get(..offset)?;

    let mut frames = 0_u64;
    loop {
        match *bytes.get(offset)? {
            0x3b => return (frames > 0).then_some(frames),
            0x21 => {
                // 扩展块：0x21 + 标签字节 + 若干数据子块；
                // 对 Graphic Control Extension（0x21 0xF9）严格校验块长度为 4 且以 0x00 终结，
                // 拦截如 `21 F9 00` 等非法空 GCE 尾部污染。
                let label = *bytes.get(offset + 1)?;
                offset = offset.checked_add(2)?;
                if label == 0xf9 {
                    let gce = bytes.get(offset..offset + 6)?;
                    if gce[0] != 4 || gce[5] != 0 {
                        return None;
                    }
                    offset = offset.checked_add(6)?;
                } else {
                    skip_sub_blocks(bytes, &mut offset)?;
                }
            }
            0x2c => {
                let descriptor = bytes.get(offset + 1..offset + 10)?;
                let read_u16 = |idx: usize| {
                    u32::from(u16::from_le_bytes([descriptor[idx], descriptor[idx + 1]]))
                };
                let (left, top, frame_w, frame_h) =
                    (read_u16(0), read_u16(2), read_u16(4), read_u16(6));
                if frame_w == 0
                    || frame_h == 0
                    || left.checked_add(frame_w)? > width
                    || top.checked_add(frame_h)? > height
                {
                    return None;
                }
                frames += 1;
                if frames > MAX_STRUCTURAL_FRAMES {
                    return None;
                }
                let local_packed = descriptor[8];
                let lct_bytes = if local_packed & 0x80 != 0 {
                    3usize << ((local_packed & 0x07) + 1)
                } else {
                    0
                };
                offset = offset.checked_add(10)?.checked_add(lct_bytes)?;
                // 校验 LZW 最小码宽字节存在。
                bytes.get(offset)?;
                offset = offset.checked_add(1)?;
                skip_sub_blocks(bytes, &mut offset)?;
            }
            _ => return None,
        }
    }
}

/// 构造应用了安全像素与内存上限的 `GifDecoder`。
fn bounded_gif_decoder(
    bytes: &[u8],
    operation: ImageOperation,
) -> Result<GifDecoder<Cursor<&[u8]>>, ImageError> {
    let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(operation.allocation());
    decoder.set_limits(limits)?;
    Ok(decoder)
}

/// 单次有界探测 GIF：一次全块结构扫描 + 播放预算内逐帧 LZW 解码，
/// 同时输出分类、逻辑画布宽高、总帧数与全帧验真标志（严禁仅靠魔数或扩展块推断动画）。
pub fn inspect_gif(bytes: &[u8], operation: ImageOperation) -> Result<GifInspection, String> {
    let invalid = |width, height| GifInspection {
        kind: GifKind::Invalid,
        width,
        height,
        frame_count: 0,
        all_frames_verified: false,
    };

    let Some((width, height)) = validate_gif_header_budget(bytes, operation)? else {
        return Ok(invalid(0, 0));
    };
    let Some(structural_frames) = scan_gif_structural_frames(bytes, width, height) else {
        return Ok(invalid(width, height));
    };
    let frame_count = u32::try_from(structural_frames).unwrap_or(u32::MAX);

    let decoder = match bounded_gif_decoder(bytes, operation) {
        Ok(decoder) => decoder,
        Err(ImageError::Limits(_)) => return Err(limit_error()),
        Err(_) => return Ok(invalid(width, height)),
    };

    let mut frames = decoder.into_frames();
    if structural_frames == 1 {
        match frames.next() {
            Some(Ok(_)) => {}
            Some(Err(ImageError::Limits(_))) => return Err(limit_error()),
            Some(Err(_)) | None => return Ok(invalid(width, height)),
        }
        return match frames.next() {
            None => Ok(GifInspection {
                kind: GifKind::ValidSingleFrame,
                width,
                height,
                frame_count: 1,
                all_frames_verified: true,
            }),
            Some(Err(ImageError::Limits(_))) => Err(limit_error()),
            Some(_) => Ok(invalid(width, height)),
        };
    }

    // 多帧动图在播放预算内（帧数 <= ANIMATION_FRAMES 且累计画布像素 <= ANIMATION_PIXELS）
    // 逐帧校验全部 LZW 帧直至迭代器返回 None；超过播放预算的合法长动图仅完整解码前段
    // （至少 2 帧）并标记 all_frames_verified = false，供上层降级为静态海报。
    let pixels_per_frame = u64::from(width).saturating_mul(u64::from(height)).max(1);
    let total_animation_pixels = structural_frames.saturating_mul(pixels_per_frame);
    let within_animation_budget =
        structural_frames <= ANIMATION_FRAMES && total_animation_pixels <= ANIMATION_PIXELS;
    let budget_frames = ANIMATION_FRAMES.min((ANIMATION_PIXELS / pixels_per_frame).max(2));
    let check_limit = structural_frames.min(budget_frames).max(2);

    let mut decoded = 0_u64;
    while decoded < check_limit {
        match frames.next() {
            Some(Ok(_)) => decoded += 1,
            Some(Err(ImageError::Limits(_))) => return Err(limit_error()),
            Some(Err(_)) | None => return Ok(invalid(width, height)),
        }
    }

    let mut exhausted_cleanly = false;
    if structural_frames <= check_limit {
        // 未触发播放截断时必须消费帧迭代器直至 None，严禁忽略尾部异常扩展导致的 Err。
        loop {
            match frames.next() {
                None => {
                    exhausted_cleanly = true;
                    break;
                }
                Some(Err(ImageError::Limits(_))) => return Err(limit_error()),
                Some(Err(_)) | Some(Ok(_)) => return Ok(invalid(width, height)),
            }
        }
    }

    Ok(GifInspection {
        kind: GifKind::ValidAnimated,
        width,
        height,
        frame_count,
        all_frames_verified: within_animation_budget && exhausted_cleanly,
    })
}

/// 关板后受限逐帧完整校验 GIF 分类（内部复用单次 `inspect_gif` 保持平滑兼容）。
pub fn classify_gif(bytes: &[u8], operation: ImageOperation) -> Result<GifKind, String> {
    inspect_gif(bytes, operation).map(|inspection| inspection.kind)
}

/// 解码并合成完整逻辑画布尺寸的 GIF 第 1 帧 RGBA 图像（正确处理子帧偏移与透明背景）。
pub fn decode_gif_first_frame_rgba(
    bytes: &[u8],
    operation: ImageOperation,
) -> Result<RgbaImage, String> {
    let Some((width, height)) = validate_gif_header_budget(bytes, operation)? else {
        return Err("Invalid GIF header".to_string());
    };
    let decoder = bounded_gif_decoder(bytes, operation).map_err(|err| match err {
        ImageError::Limits(_) => limit_error(),
        other => other.to_string(),
    })?;
    let mut frames = decoder.into_frames();
    let first = frames
        .next()
        .ok_or_else(|| "GIF contains no decodable frames".to_string())?
        .map_err(|err| match err {
            ImageError::Limits(_) => limit_error(),
            other => other.to_string(),
        })?;
    let rgba = first.into_buffer();
    if rgba.width() != width || rgba.height() != height {
        return Err("GIF first frame dimensions do not match logical screen".to_string());
    }
    Ok(rgba)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_budget::is_limit_error;
    use image::Rgba;

    fn encode_gif_frames(width: u32, height: u32, colors: &[[u8; 4]]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
            for &color in colors {
                encoder
                    .encode_frame(image::Frame::new(RgbaImage::from_pixel(
                        width,
                        height,
                        Rgba(color),
                    )))
                    .unwrap();
            }
        }
        out
    }

    /// 构造带 GCE（0x21 0xf9）与 NETSCAPE2.0 循环扩展、但仅含 1 帧的单帧 GIF89a。
    fn single_frame_gif89a_with_gce_and_netscape() -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        // 逻辑屏幕 1x1 + 2 色全局色表（黑/白）。
        gif.extend([1, 0, 1, 0, 0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        // NETSCAPE2.0 循环扩展块。
        gif.extend([0x21, 0xff, 11]);
        gif.extend(b"NETSCAPE2.0");
        gif.extend([3, 1, 0, 0, 0]);
        // 图形控制扩展块（0x21 0xf9）。
        gif.extend([0x21, 0xf9, 4, 0x04, 10, 0, 0, 0]);
        // 单个合法 1x1 帧。
        gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
        // 合法流尾。
        gif.push(0x3b);
        gif
    }

    /// 构造 2x2 逻辑画布但第 1 帧为 1x1 偏移至 (1, 1) 的单帧 GIF，背景为透明色。
    fn offset_subframe_gif() -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        // 逻辑屏幕 2x2，全局色表：索引 0 = 透明背景(0,0,0)，索引 1 = 红色(255,0,0)。
        gif.extend([2, 0, 2, 0, 0x80, 0, 0, 0, 0, 0, 255, 0, 0]);
        // GCE：启用透明色索引 0。
        gif.extend([0x21, 0xf9, 4, 0x01, 0, 0, 0, 0]);
        // 1x1 子帧偏移在 (left=1, top=1)，像素值索引 1（红色）。
        gif.extend([0x2c, 1, 0, 1, 0, 1, 0, 1, 0, 0, 2, 2, 0x4c, 0x01, 0]);
        gif.push(0x3b);
        gif
    }

    #[test]
    fn classify_gif_distinguishes_single_frame_with_extensions_from_animated() {
        let single = single_frame_gif89a_with_gce_and_netscape();
        assert_eq!(
            classify_gif(&single, ImageOperation::Automatic).unwrap(),
            GifKind::ValidSingleFrame
        );

        let two_frames = encode_gif_frames(2, 2, &[[255, 0, 0, 255], [0, 0, 255, 255]]);
        assert_eq!(
            classify_gif(&two_frames, ImageOperation::Automatic).unwrap(),
            GifKind::ValidAnimated
        );
    }

    #[test]
    fn classify_gif_keeps_valid_205_frame_animation_as_animated() {
        let colors = vec![[10, 20, 30, 255]; 205];
        let long_gif = encode_gif_frames(1, 1, &colors);
        assert_eq!(
            classify_gif(&long_gif, ImageOperation::Automatic).unwrap(),
            GifKind::ValidAnimated
        );
    }

    #[test]
    fn classify_gif_rejects_missing_trailer_and_corrupt_second_frame_lzw() {
        let valid_two = encode_gif_frames(2, 2, &[[255, 0, 0, 255], [0, 255, 0, 255]]);

        // 缺失流尾 0x3b 的截断 GIF 必须判 Invalid。
        let mut missing_trailer = valid_two.clone();
        assert_eq!(missing_trailer.pop(), Some(0x3b));
        assert_eq!(
            classify_gif(&missing_trailer, ImageOperation::Automatic).unwrap(),
            GifKind::Invalid
        );

        // 第 2 帧 LZW 损坏（保留完整块结构与 0x3b 流尾）绝不能误判为 ValidAnimated。
        let mut corrupt_second = b"GIF89a".to_vec();
        corrupt_second.extend([1, 0, 1, 0, 0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        // 第 1 帧合法。
        corrupt_second.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
        // 第 2 帧最小码宽设为非法值 12（超出 GIF 规范上限 8），LZW 解码必失败。
        corrupt_second.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 12, 2, 0xff, 0xff, 0]);
        corrupt_second.push(0x3b);
        assert_eq!(
            classify_gif(&corrupt_second, ImageOperation::Automatic).unwrap(),
            GifKind::Invalid
        );

        // 双合法帧后在 0x3b 前夹杂非法空 GCE（21 F9 00）必须判 Invalid，绝不误判为动图。
        let mut trailing_bad_gce = valid_two.clone();
        assert_eq!(trailing_bad_gce.pop(), Some(0x3b));
        trailing_bad_gce.extend([0x21, 0xf9, 0x00, 0x3b]);
        assert_eq!(
            classify_gif(&trailing_bad_gce, ImageOperation::Automatic).unwrap(),
            GifKind::Invalid
        );
    }

    #[test]
    fn classify_gif_returns_limit_error_for_oversized_dimensions() {
        let mut oversized = b"GIF89a".to_vec();
        // 逻辑屏幕 4096x4096（16,777,216 像素 > Automatic 16,000,000 上限）。
        oversized.extend(4096u16.to_le_bytes());
        oversized.extend(4096u16.to_le_bytes());
        oversized.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        oversized.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3b]);

        let err = classify_gif(&oversized, ImageOperation::Automatic).unwrap_err();
        assert!(is_limit_error(&err), "unexpected error: {err}");
        let header_err =
            validate_gif_header_budget(&oversized, ImageOperation::Automatic).unwrap_err();
        assert!(
            is_limit_error(&header_err),
            "unexpected error: {header_err}"
        );
    }

    #[test]
    fn decode_gif_first_frame_rgba_composites_offset_subframe_onto_logical_canvas() {
        let gif = offset_subframe_gif();
        assert_eq!(
            classify_gif(&gif, ImageOperation::Restore).unwrap(),
            GifKind::ValidSingleFrame
        );
        let rgba = decode_gif_first_frame_rgba(&gif, ImageOperation::Restore).unwrap();
        assert_eq!(rgba.dimensions(), (2, 2));
        // 画布未绘制区域保持透明，偏移至 (1, 1) 的子帧像素为不透明红色。
        assert_eq!(rgba.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(rgba.get_pixel(1, 0).0, [0, 0, 0, 0]);
        assert_eq!(rgba.get_pixel(0, 1).0, [0, 0, 0, 0]);
        assert_eq!(rgba.get_pixel(1, 1).0, [255, 0, 0, 255]);
    }

    /// 构造指定逻辑画布尺寸与帧数的合法轻量 GIF89a（每帧 1x1 像素），用于快速边界测试。
    fn canvas_gif_frames(width: u16, height: u16, count: usize) -> Vec<u8> {
        let mut gif = b"GIF89a".to_vec();
        gif.extend(width.to_le_bytes());
        gif.extend(height.to_le_bytes());
        gif.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
        for _ in 0..count {
            gif.extend([0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0]);
        }
        gif.push(0x3b);
        gif
    }

    #[test]
    fn inspect_gif_reports_dimensions_frame_count_and_all_frames_verified_boundaries() {
        // 200 帧在播放预算内，全部帧解码通过直至 None。
        let ok_200 = inspect_gif(&canvas_gif_frames(4, 3, 200), ImageOperation::Automatic).unwrap();
        assert_eq!(
            ok_200,
            GifInspection {
                kind: GifKind::ValidAnimated,
                width: 4,
                height: 3,
                frame_count: 200,
                all_frames_verified: true,
            }
        );

        // 201 帧超 ANIMATION_FRAMES（200），仍识别为合法动图但 all_frames_verified 必须为 false。
        let over_201 =
            inspect_gif(&canvas_gif_frames(4, 3, 201), ImageOperation::Automatic).unwrap();
        assert_eq!(over_201.kind, GifKind::ValidAnimated);
        assert_eq!((over_201.width, over_201.height), (4, 3));
        assert_eq!(over_201.frame_count, 201);
        assert!(!over_201.all_frames_verified);

        // 1000x1000x64 = 64,000,000（恰好等于 ANIMATION_PIXELS）全帧验真；65 帧截断且 false。
        let ok_64m = inspect_gif(
            &canvas_gif_frames(1000, 1000, 64),
            ImageOperation::Automatic,
        )
        .unwrap();
        assert_eq!(ok_64m.kind, GifKind::ValidAnimated);
        assert_eq!(ok_64m.frame_count, 64);
        assert!(ok_64m.all_frames_verified);

        let over_65m = inspect_gif(
            &canvas_gif_frames(1000, 1000, 65),
            ImageOperation::Automatic,
        )
        .unwrap();
        assert_eq!(over_65m.kind, GifKind::ValidAnimated);
        assert_eq!(over_65m.frame_count, 65);
        assert!(!over_65m.all_frames_verified);
    }

    #[test]
    fn peek_gif_header_from_file_reads_only_13_bytes_even_for_oversized_files() {
        let root = tempfile::tempdir().unwrap();
        let huge_gif = root.path().join("huge.gif");
        {
            let mut file = File::create(&huge_gif).unwrap();
            let mut header = b"GIF89a".to_vec();
            header.extend(2560u16.to_le_bytes());
            header.extend(1440u16.to_le_bytes());
            header.extend([0x80, 0, 0]);
            std::io::Write::write_all(&mut file, &header).unwrap();
            // 扩展为 32 MiB + 1 B 稀疏大文件，验证 O(1) 轻读头直接返回逻辑宽高而不做整文件读取。
            file.set_len(IMAGE_SOURCE_BYTES as u64 + 1).unwrap();
        }
        assert_eq!(
            peek_gif_header_from_file(&huge_gif).unwrap(),
            Some((2560, 1440))
        );

        // 非 GIF、不足 13 字节或宽高为 0 必须返回 Ok(None)。
        let zero_dim = root.path().join("zero.gif");
        std::fs::write(&zero_dim, b"GIF89a\x00\x00\x10\x00\x00\x00\x00").unwrap();
        assert_eq!(peek_gif_header_from_file(&zero_dim).unwrap(), None);

        let short_file = root.path().join("short.gif");
        std::fs::write(&short_file, b"GIF89a\x01\x00").unwrap();
        assert_eq!(peek_gif_header_from_file(&short_file).unwrap(), None);

        let png_file = root.path().join("not-gif.png");
        std::fs::write(&png_file, b"\x89PNG\r\n\x1a\n1234567890").unwrap();
        assert_eq!(peek_gif_header_from_file(&png_file).unwrap(), None);

        // 打开/读取遇 I/O 错误（如目录或不存在路径）必须返回 Err，绝不伪装为 Ok(None)。
        let dir_path = root.path().join("unreadable-dir");
        std::fs::create_dir(&dir_path).unwrap();
        assert!(peek_gif_header_from_file(&dir_path).is_err());
        assert!(peek_gif_header_from_file(&root.path().join("missing.gif")).is_err());
    }
}
