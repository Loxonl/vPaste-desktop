//! 共享 GIF 限额逐帧分类与首帧画布合成模块。
//!
//! 用于 Windows/macOS 剪贴板采集、写回分流与图片预览元数据统一判定：
//! - 锁内仅使用 `validate_gif_header_budget` 执行 O(1) 魔数与逻辑画布尺寸预算预检；
//! - 关板后使用 `classify_gif` 执行全块结构扫描至流尾 `0x3b` + 预算内逐帧 LZW 真实解码；
//! - 使用 `decode_gif_first_frame_rgba` 合成完整逻辑画布尺寸的第 1 帧（正确处理子帧偏移与透明背景）。

use std::io::Cursor;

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

/// 快速判断字节切片是否具备 6 字节 GIF 魔数（`GIF87a` / `GIF89a`）。
pub fn is_gif_header(bytes: &[u8]) -> bool {
    bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a")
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
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    if width == 0 || height == 0 {
        return Ok(None);
    }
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

/// 关板后受限逐帧完整校验 GIF 分类（严禁仅靠 `GIF89a` / `0x21 0xf9` / `NETSCAPE2.0` 推断动画）。
pub fn classify_gif(bytes: &[u8], operation: ImageOperation) -> Result<GifKind, String> {
    let Some((width, height)) = validate_gif_header_budget(bytes, operation)? else {
        return Ok(GifKind::Invalid);
    };
    let Some(structural_frames) = scan_gif_structural_frames(bytes, width, height) else {
        return Ok(GifKind::Invalid);
    };

    let decoder = match bounded_gif_decoder(bytes, operation) {
        Ok(decoder) => decoder,
        Err(ImageError::Limits(_)) => return Err(limit_error()),
        Err(_) => return Ok(GifKind::Invalid),
    };

    let mut frames = decoder.into_frames();
    if structural_frames == 1 {
        match frames.next() {
            Some(Ok(_)) => {}
            Some(Err(ImageError::Limits(_))) => return Err(limit_error()),
            Some(Err(_)) | None => return Ok(GifKind::Invalid),
        }
        return match frames.next() {
            None => Ok(GifKind::ValidSingleFrame),
            Some(Err(ImageError::Limits(_))) => Err(limit_error()),
            Some(_) => Ok(GifKind::Invalid),
        };
    }

    // 多帧动图在预览预算内逐帧校验 LZW 解码无误；超过预览预算的合法长动图
    // 需完整无错解码前段（至少 2 帧）且全块结构已验证至 0x3b 才判 ValidAnimated。
    let pixels_per_frame = u64::from(width).saturating_mul(u64::from(height)).max(1);
    let budget_frames = ANIMATION_FRAMES.min((ANIMATION_PIXELS / pixels_per_frame).max(2));
    let check_limit = structural_frames.min(budget_frames).max(2);

    let mut decoded = 0_u64;
    while decoded < check_limit {
        match frames.next() {
            Some(Ok(_)) => decoded += 1,
            Some(Err(ImageError::Limits(_))) => return Err(limit_error()),
            Some(Err(_)) | None => return Ok(GifKind::Invalid),
        }
    }

    if structural_frames <= check_limit {
        // 未达预览帧数上限时，必须消费帧迭代器直至 None，严禁忽略尾部异常扩展导致的 Err。
        loop {
            match frames.next() {
                None => break,
                Some(Err(ImageError::Limits(_))) => return Err(limit_error()),
                Some(Err(_)) | Some(Ok(_)) => return Ok(GifKind::Invalid),
            }
        }
    }

    Ok(GifKind::ValidAnimated)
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
}
