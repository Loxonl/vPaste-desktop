use image::{ImageFormat, Rgba, RgbaImage};

const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const BITMAPINFOHEADER_SIZE: usize = 40;
const BITMAPV5HEADER_SIZE: usize = 124;
const LCS_SRGB: u32 = 0x7352_4742;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

fn read_u16(data: &[u8], start: usize) -> Result<u16, String> {
    let bytes = data
        .get(start..start + 2)
        .ok_or_else(|| "bitmap header is truncated".to_string())?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], start: usize) -> Result<u32, String> {
    let bytes = data
        .get(start..start + 4)
        .ok_or_else(|| "bitmap header is truncated".to_string())?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_i32(data: &[u8], start: usize) -> Result<i32, String> {
    let bytes = data
        .get(start..start + 4)
        .ok_or_else(|| "bitmap header is truncated".to_string())?;
    Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn parse_bitmap_info_header(data: &[u8]) -> Result<BitmapInfoHeader, String> {
    if data.len() < BITMAPINFOHEADER_SIZE {
        return Err("bitmap data is too short".to_string());
    }

    let header = BitmapInfoHeader {
        bi_size: read_u32(data, 0)?,
        bi_width: read_i32(data, 4)?,
        bi_height: read_i32(data, 8)?,
        bi_planes: read_u16(data, 12)?,
        bi_bit_count: read_u16(data, 14)?,
        bi_compression: read_u32(data, 16)?,
        bi_size_image: read_u32(data, 20)?,
        bi_x_pels_per_meter: read_i32(data, 24)?,
        bi_y_pels_per_meter: read_i32(data, 28)?,
        bi_clr_used: read_u32(data, 32)?,
        bi_clr_important: read_u32(data, 36)?,
    };

    if header.bi_size < BITMAPINFOHEADER_SIZE as u32 {
        return Err(format!(
            "unsupported bitmap header size: {}",
            header.bi_size
        ));
    }
    if data.len() < header.bi_size as usize {
        return Err("bitmap data does not contain the full header".to_string());
    }
    if header.bi_planes != 1 {
        return Err(format!(
            "unsupported bitmap plane count: {}",
            header.bi_planes
        ));
    }
    if header.bi_width <= 0 || header.bi_height == 0 {
        return Err(format!(
            "invalid bitmap dimensions: {}x{}",
            header.bi_width, header.bi_height
        ));
    }
    if !matches!(header.bi_bit_count, 24 | 32) {
        return Err(format!(
            "unsupported bitmap bit depth: {}",
            header.bi_bit_count
        ));
    }
    if !matches!(header.bi_compression, BI_RGB | BI_BITFIELDS) {
        return Err(format!(
            "unsupported bitmap compression: {}",
            header.bi_compression
        ));
    }

    Ok(header)
}

fn color_table_size(header: BitmapInfoHeader) -> usize {
    if header.bi_bit_count > 8 {
        return 0;
    }

    let color_count = if header.bi_clr_used > 0 {
        header.bi_clr_used as usize
    } else {
        1usize << header.bi_bit_count
    };
    color_count * 4
}

fn bitfield_mask_size(header: BitmapInfoHeader) -> usize {
    if header.bi_compression != BI_BITFIELDS {
        return 0;
    }

    // The 32-bit V2/V3/V4 headers already include RGB masks, as does V5.
    if header.bi_size as usize >= BITMAPV5HEADER_SIZE
        || (header.bi_bit_count == 32 && header.bi_size >= 52)
    {
        0
    } else {
        12
    }
}

fn channel_masks(data: &[u8], header: BitmapInfoHeader) -> Result<Option<[u32; 4]>, String> {
    if header.bi_compression != BI_BITFIELDS || header.bi_bit_count != 32 {
        return Ok(None);
    }
    if !matches!(header.bi_size, 40 | 52 | 56 | 108 | 124) {
        return Err("unsupported bitmap bitfield header".into());
    }
    let alpha = if header.bi_size >= 56 {
        read_u32(data, 52)?
    } else {
        0
    };
    let masks = [
        read_u32(data, 40)?,
        read_u32(data, 44)?,
        read_u32(data, 48)?,
        alpha,
    ];
    let mut used = 0;
    for (index, mask) in masks.into_iter().enumerate() {
        if index == 3 && mask == 0 {
            break;
        }
        // A valid channel occupies one contiguous, non-overlapping run of bits.
        if mask == 0
            || used & mask != 0
            || mask.count_ones() + mask.trailing_zeros() + mask.leading_zeros() != 32
        {
            return Err("invalid bitmap channel masks".into());
        }
        used |= mask;
    }
    Ok(Some(masks))
}

fn channel(value: u32, mask: u32) -> u8 {
    let shift = mask.trailing_zeros();
    let max = (mask >> shift) as u64;
    let raw = ((value & mask) >> shift) as u64;
    ((raw * 255 + max / 2) / max) as u8
}

struct BitmapLayout {
    header: BitmapInfoHeader,
    masks: Option<[u32; 4]>,
    stride: usize,
    pixel_data_offset: usize,
}

pub(super) fn validate_capture_bitmap(data: &[u8]) -> Result<(), String> {
    bitmap_layout(data, crate::clipboard_budget::ImageOperation::Automatic).map(|_| ())
}

fn bitmap_layout(
    data: &[u8],
    operation: crate::clipboard_budget::ImageOperation,
) -> Result<BitmapLayout, String> {
    let header = parse_bitmap_info_header(data)?;
    let width = header.bi_width as u32;
    let height = header.bi_height.unsigned_abs();
    crate::clipboard_budget::validate_dimensions(width, height, operation)?;
    let byte_limit = match operation {
        crate::clipboard_budget::ImageOperation::Automatic => {
            crate::clipboard_budget::BITMAP_CAPTURE_BYTES
        }
        crate::clipboard_budget::ImageOperation::Restore => {
            operation.pixels() as usize * 4 + BITMAPV5HEADER_SIZE
        }
    };
    if data.len() > byte_limit {
        return Err(crate::clipboard_budget::limit_error());
    }
    let masks = channel_masks(data, header)?;
    let bytes_per_pixel = (header.bi_bit_count / 8) as usize;
    let row_bytes = width as usize * bytes_per_pixel;
    let stride = (row_bytes + 3) & !3;
    let pixel_data_offset =
        header.bi_size as usize + bitfield_mask_size(header) + color_table_size(header);
    let required_len = pixel_data_offset
        .checked_add(
            stride
                .checked_mul(height as usize)
                .ok_or("bitmap is too large")?,
        )
        .ok_or("bitmap is too large")?;

    if data.len() < required_len {
        return Err(format!(
            "bitmap pixel data is truncated: got {}, need {}",
            data.len(),
            required_len
        ));
    }

    Ok(BitmapLayout {
        header,
        masks,
        stride,
        pixel_data_offset,
    })
}

fn convert_bitmap_to_rgba_image(
    data: &[u8],
    operation: crate::clipboard_budget::ImageOperation,
) -> Result<RgbaImage, String> {
    let BitmapLayout {
        header,
        masks,
        stride,
        pixel_data_offset,
    } = bitmap_layout(data, operation)?;
    let width = header.bi_width as u32;
    let height = header.bi_height.unsigned_abs();
    // 仅 Restore 还原内部已存图像时保留全 0 Alpha；
    // 自动捕获外部 32-bit DIB/DIBV5 时，Windows GDI / Office 合成图常声明 bV5AlphaMask=0xFF000000
    // 但整图像素 alpha 字节全 0，若整图无任何非 0 alpha 像素，一律兜底置 255 防止隐身透明图。
    let preserve_zero_alpha = matches!(operation, crate::clipboard_budget::ImageOperation::Restore);
    let custom_masks = masks.filter(|m| !matches!(*m, [0xff0000, 0xff00, 0xff, 0 | 0xff000000]));
    let bytes_per_pixel = (header.bi_bit_count / 8) as usize;
    let top_down = header.bi_height < 0;
    let mut img = RgbaImage::new(width, height);
    let mut has_nonzero_alpha = false;

    for y in 0..height {
        let source_y = if top_down { y } else { height - y - 1 };
        let row_start = pixel_data_offset + source_y as usize * stride;

        for x in 0..width {
            let pixel_start = row_start + x as usize * bytes_per_pixel;
            let pixel = &data[pixel_start..pixel_start + bytes_per_pixel];
            let rgba = if let Some([r, g, b, a]) = custom_masks {
                let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]);
                let alpha = if a != 0 {
                    channel(value, a)
                } else if (r | g | b) & 0xff00_0000 == 0 {
                    pixel[3]
                } else {
                    255
                };
                [
                    channel(value, r),
                    channel(value, g),
                    channel(value, b),
                    alpha,
                ]
            } else {
                [
                    pixel[2],
                    pixel[1],
                    pixel[0],
                    pixel.get(3).copied().unwrap_or(255),
                ]
            };
            has_nonzero_alpha |= rgba[3] != 0;
            img.put_pixel(x, y, Rgba(rgba));
        }
    }

    if bytes_per_pixel == 4 && !preserve_zero_alpha && !has_nonzero_alpha {
        for pixel in img.pixels_mut() {
            pixel.0[3] = 255;
        }
    }

    Ok(img)
}

pub fn convert_bitmap_to_png(data: &[u8]) -> Result<Vec<u8>, String> {
    let img =
        convert_bitmap_to_rgba_image(data, crate::clipboard_budget::ImageOperation::Automatic)?;

    let mut image_buffer = crate::clipboard_budget::ImageWriter(Vec::new());
    img.write_to(&mut image_buffer, ImageFormat::Png)
        .map_err(|err| format!("encode png failed: {}", err))?;

    Ok(image_buffer.0)
}

pub fn convert_bitmap_to_dibv5(data: &[u8]) -> Result<Vec<u8>, String> {
    let rgba =
        convert_bitmap_to_rgba_image(data, crate::clipboard_budget::ImageOperation::Restore)?;
    convert_rgba_image_to_dibv5(&rgba)
}

pub fn legacy_dib_is_compatible(data: &[u8]) -> Result<bool, String> {
    let header = parse_bitmap_info_header(data)?;
    crate::clipboard_budget::validate_dimensions(
        header.bi_width as u32,
        header.bi_height.unsigned_abs(),
        crate::clipboard_budget::ImageOperation::Restore,
    )?;
    if header.bi_bit_count != 32 {
        return Ok(true);
    }

    let width = header.bi_width as usize;
    let height = header.bi_height.unsigned_abs() as usize;
    let stride = (width * 4 + 3) & !3;
    let pixel_data_offset =
        header.bi_size as usize + bitfield_mask_size(header) + color_table_size(header);
    let required_len = pixel_data_offset
        .checked_add(stride.checked_mul(height).ok_or("bitmap is too large")?)
        .ok_or("bitmap is too large")?;
    if data.len() < required_len {
        return Err(format!(
            "bitmap pixel data is truncated: got {}, need {}",
            data.len(),
            required_len
        ));
    }

    for row in 0..height {
        let row_start = pixel_data_offset + row * stride;
        for pixel in data[row_start..row_start + width * 4].chunks_exact(4) {
            if pixel[3] != 255 {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn append_u16(buffer: &mut Vec<u8>, value: u16) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn append_u32(buffer: &mut Vec<u8>, value: u32) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

fn append_i32(buffer: &mut Vec<u8>, value: i32) {
    buffer.extend_from_slice(&value.to_le_bytes());
}

pub(crate) fn convert_rgba_image_to_dibv5(rgba: &RgbaImage) -> Result<Vec<u8>, String> {
    let width = rgba.width();
    let height = rgba.height();
    let pixel_size = width
        .checked_mul(height)
        .and_then(|size| size.checked_mul(4))
        .ok_or_else(|| "image is too large".to_string())?;

    if width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err("image dimensions are too large".to_string());
    }

    let mut dib = Vec::with_capacity(BITMAPV5HEADER_SIZE + pixel_size as usize);
    append_u32(&mut dib, BITMAPV5HEADER_SIZE as u32);
    append_i32(&mut dib, width as i32);
    append_i32(&mut dib, -(height as i32));
    append_u16(&mut dib, 1);
    append_u16(&mut dib, 32);
    append_u32(&mut dib, BI_BITFIELDS);
    append_u32(&mut dib, pixel_size);
    append_i32(&mut dib, 0);
    append_i32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0x00ff_0000);
    append_u32(&mut dib, 0x0000_ff00);
    append_u32(&mut dib, 0x0000_00ff);
    append_u32(&mut dib, 0xff00_0000);
    append_u32(&mut dib, LCS_SRGB);
    for _ in 0..9 {
        append_i32(&mut dib, 0);
    }
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);
    debug_assert_eq!(dib.len(), BITMAPV5HEADER_SIZE);

    for pixel in rgba.pixels() {
        dib.push(pixel[2]);
        dib.push(pixel[1]);
        dib.push(pixel[0]);
        dib.push(pixel[3]);
    }

    Ok(dib)
}

#[allow(dead_code)]
pub fn convert_image_file_to_dib(path: &str) -> Result<Vec<u8>, String> {
    let bytes = crate::clipboard_budget::read_file_limited(
        path,
        crate::clipboard_budget::IMAGE_SOURCE_BYTES,
    )?;
    convert_image_bytes_to_dib(&bytes)
}

pub fn convert_image_bytes_to_dib(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = crate::clipboard_budget::decode_image(
        bytes,
        crate::clipboard_budget::ImageOperation::Restore,
    )?;
    convert_dynamic_image_to_dib(img)
}

fn convert_dynamic_image_to_dib(img: image::DynamicImage) -> Result<Vec<u8>, String> {
    convert_rgba_image_to_dib(&img.into_rgba8())
}

/// 将已解码的 RGBA 图像直接编码为 32 位 top-down `CF_DIB` 载荷（供 GIF 首帧合成与静态图复用）。
pub fn convert_rgba_image_to_dib(rgba: &image::RgbaImage) -> Result<Vec<u8>, String> {
    crate::clipboard_budget::validate_dimensions(
        rgba.width(),
        rgba.height(),
        crate::clipboard_budget::ImageOperation::Restore,
    )?;
    let width = rgba.width();
    let height = rgba.height();
    let pixel_size = width
        .checked_mul(height)
        .and_then(|size| size.checked_mul(4))
        .ok_or_else(|| "image is too large".to_string())?;

    if width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err("image dimensions are too large".to_string());
    }

    let mut dib = Vec::with_capacity(BITMAPINFOHEADER_SIZE + pixel_size as usize);
    append_u32(&mut dib, BITMAPINFOHEADER_SIZE as u32);
    append_i32(&mut dib, width as i32);
    append_i32(&mut dib, -(height as i32));
    append_u16(&mut dib, 1);
    append_u16(&mut dib, 32);
    append_u32(&mut dib, BI_RGB);
    append_u32(&mut dib, pixel_size);
    append_i32(&mut dib, 0);
    append_i32(&mut dib, 0);
    append_u32(&mut dib, 0);
    append_u32(&mut dib, 0);

    for pixel in rgba.pixels() {
        dib.push(pixel[2]);
        dib.push(pixel[1]);
        dib.push(pixel[0]);
        dib.push(pixel[3]);
    }

    Ok(dib)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v5_pixel(masks: [u32; 4], pixel: [u8; 4]) -> Vec<u8> {
        let mut dib = vec![0; 124];
        dib[..4].copy_from_slice(&124u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
        for (chunk, mask) in dib[40..56].chunks_exact_mut(4).zip(masks) {
            chunk.copy_from_slice(&mask.to_le_bytes());
        }
        dib.extend(pixel);
        dib
    }

    const BGRA: [u32; 4] = [0xff0000, 0xff00, 0xff, 0xff000000];

    fn captured_pixel(dib: &[u8]) -> [u8; 4] {
        let png = convert_bitmap_to_png(dib).unwrap();
        image::load_from_memory(&png)
            .unwrap()
            .to_rgba8()
            .get_pixel(0, 0)
            .0
    }

    fn v5_pixels(masks: [u32; 4], pixels: &[[u8; 4]]) -> Vec<u8> {
        let mut dib = vec![0; 124];
        dib[..4].copy_from_slice(&124u32.to_le_bytes());
        dib[4..8].copy_from_slice(&(pixels.len() as i32).to_le_bytes());
        dib[8..12].copy_from_slice(&1i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
        for (chunk, mask) in dib[40..56].chunks_exact_mut(4).zip(masks) {
            chunk.copy_from_slice(&mask.to_le_bytes());
        }
        for pixel in pixels {
            dib.extend(pixel);
        }
        dib
    }

    #[test]
    fn gdi_dibv5_with_alpha_mask_and_all_zero_alpha_falls_back_to_opaque() {
        // GDI / Office 合成的 32-bit DIBV5 虽带 bV5AlphaMask=0xFF000000，但全图 alpha 为 0 时必须兜底不透明。
        let dib = v5_pixel(BGRA, [5, 10, 250, 0]);
        assert_eq!(captured_pixel(&dib), [250, 10, 5, 255]);
    }

    #[test]
    fn dibv5_with_mixed_transparent_and_opaque_pixels_preserves_zero_alpha() {
        // 只要存在任意非 0 Alpha 像素，其余 alpha==0 透明像素与半透明像素必须完整保留。
        let dib = v5_pixels(BGRA, &[[5, 10, 250, 0], [30, 20, 10, 128]]);
        let png = convert_bitmap_to_png(&dib).unwrap();
        let rgba = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(rgba.get_pixel(0, 0).0, [250, 10, 5, 0]);
        assert_eq!(rgba.get_pixel(1, 0).0, [10, 20, 30, 128]);
    }

    #[test]
    fn bitfields_select_color_channels() {
        let masks = [0xff, 0xff00, 0xff0000, 0xff000000];
        for alpha in [128, 255] {
            let pixel = [250, 10, 5, alpha];
            assert_eq!(captured_pixel(&v5_pixel(masks, pixel)), pixel);
        }
    }

    #[test]
    fn undeclared_zero_alpha_keeps_legacy_opaque_fallback() {
        let mut masks = BGRA;
        masks[3] = 0;
        let dib = v5_pixel(masks, [5, 10, 250, 0]);
        assert_eq!(captured_pixel(&dib), [250, 10, 5, 255]);
        for alpha in [128, 255] {
            assert_eq!(
                captured_pixel(&v5_pixel(BGRA, [5, 10, 250, alpha])),
                [250, 10, 5, alpha]
            );
        }
    }

    #[test]
    fn transparent_png_restore_preserves_raw_alpha_and_round_trip() {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(1, 1, Rgba([250, 10, 5, 0]))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let dib = convert_image_bytes_to_dib(png.get_ref()).unwrap();
        assert_eq!(&dib[40..], &[5, 10, 250, 0]);
        assert_eq!(captured_pixel(&dib), [250, 10, 5, 255]);
        let v5 = convert_bitmap_to_dibv5(&dib).unwrap();
        assert_eq!(read_u32_at(&v5, 52), 0xff000000);
        assert_eq!(&v5[124..], &[5, 10, 250, 0]);
        // Restore 通道必须完整保留内部已存全透明图的 0 Alpha；Automatic 捕获则兜底不透明。
        let restored =
            convert_bitmap_to_rgba_image(&v5, crate::clipboard_budget::ImageOperation::Restore)
                .unwrap();
        assert_eq!(restored.get_pixel(0, 0).0, [250, 10, 5, 0]);
        assert_eq!(captured_pixel(&v5), [250, 10, 5, 255]);
    }

    #[test]
    fn external_and_embedded_masks_use_the_correct_pixel_offset() {
        let v5 = v5_pixel([0xff, 0xff00, 0xff0000, 0xff000000], [250, 10, 5, 128]);
        for size in [40u32, 52, 56, 108] {
            let mut dib = v5[..size.max(52) as usize].to_vec();
            dib[..4].copy_from_slice(&size.to_le_bytes());
            dib.extend_from_slice(&v5[124..]);
            assert_eq!(captured_pixel(&dib), [250, 10, 5, 128]);
        }
    }

    #[test]
    fn packed_masks_scale_channels_and_respect_nonstandard_alpha() {
        let dib = v5_pixel(
            [0x3ff, 0xffc00, 0x3ff00000, 0xc0000000],
            (0x800003ffu32).to_le_bytes(),
        );
        assert_eq!(captured_pixel(&dib), [255, 0, 0, 170]);
    }

    #[test]
    fn malformed_masks_and_truncated_pixels_are_rejected() {
        for (index, mask) in [(0, 0), (1, 0xff), (2, 0x55), (3, 0x00ff0000)] {
            let mut masks = BGRA;
            masks[index] = mask;
            assert!(convert_bitmap_to_png(&v5_pixel(masks, [0; 4])).is_err());
        }
        let dib = v5_pixel(BGRA, [0; 4]);
        for len in 0..dib.len() {
            assert!(convert_bitmap_to_png(&dib[..len]).is_err());
        }
    }

    #[test]
    fn automatic_bitmap_rejects_dimensions_before_allocating_or_reading_pixels() {
        let mut header = vec![0; BITMAPINFOHEADER_SIZE];
        header[0..4].copy_from_slice(&(BITMAPINFOHEADER_SIZE as u32).to_le_bytes());
        header[4..8].copy_from_slice(&5000_i32.to_le_bytes());
        header[8..12].copy_from_slice(&5000_i32.to_le_bytes());
        header[12..14].copy_from_slice(&1_u16.to_le_bytes());
        header[14..16].copy_from_slice(&32_u16.to_le_bytes());
        assert_eq!(
            convert_bitmap_to_png(&header).unwrap_err(),
            crate::clipboard_budget::limit_error()
        );
        header[4..8].copy_from_slice(&8001_i32.to_le_bytes());
        header[8..12].copy_from_slice(&4000_i32.to_le_bytes());
        assert_eq!(
            convert_bitmap_to_dibv5(&header).unwrap_err(),
            crate::clipboard_budget::limit_error()
        );
    }

    fn read_u32_at(data: &[u8], start: usize) -> u32 {
        u32::from_le_bytes([
            data[start],
            data[start + 1],
            data[start + 2],
            data[start + 3],
        ])
    }

    #[test]
    fn converts_dib_to_dibv5_with_alpha_masks() {
        let rgba = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 128]));
        let dib = convert_dynamic_image_to_dib(image::DynamicImage::ImageRgba8(rgba)).unwrap();
        let dibv5 = convert_bitmap_to_dibv5(&dib).unwrap();

        assert_eq!(read_u32_at(&dibv5, 0), BITMAPV5HEADER_SIZE as u32);
        assert_eq!(read_u32_at(&dibv5, 16), BI_BITFIELDS);
        assert_eq!(read_u32_at(&dibv5, 40), 0x00ff_0000);
        assert_eq!(read_u32_at(&dibv5, 44), 0x0000_ff00);
        assert_eq!(read_u32_at(&dibv5, 48), 0x0000_00ff);
        assert_eq!(read_u32_at(&dibv5, 52), 0xff00_0000);
        assert_eq!(dibv5.len(), BITMAPV5HEADER_SIZE + 8);

        let png = convert_bitmap_to_png(&dibv5).unwrap();
        let restored = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(restored.get_pixel(0, 0).0, [10, 20, 30, 128]);
    }

    #[test]
    fn legacy_dib_is_only_compatible_with_fully_opaque_images() {
        let transparent = RgbaImage::from_pixel(2, 1, Rgba([0, 0, 0, 0]));
        let transparent_dib =
            convert_dynamic_image_to_dib(image::DynamicImage::ImageRgba8(transparent)).unwrap();
        assert!(!legacy_dib_is_compatible(&transparent_dib).unwrap());

        let opaque = RgbaImage::from_pixel(2, 1, Rgba([10, 20, 30, 255]));
        let opaque_dib =
            convert_dynamic_image_to_dib(image::DynamicImage::ImageRgba8(opaque)).unwrap();
        assert!(legacy_dib_is_compatible(&opaque_dib).unwrap());
    }
}
