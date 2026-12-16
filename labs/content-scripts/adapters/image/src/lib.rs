//! Work order 31: the controlled image adapter (07-sdk K3 `ui.crop` / `image.transform`,
//! 06-data I1, 08-privacy controlled conversion).
//!
//! - Only PNG and baseline JPEG are read; the format comes from the bytes, never from a
//!   name. Anything else is not decodable here and nothing is delivered.
//! - Budgets (bytes, side, pixels) are checked from the header before a full decode.
//! - Orientation is applied exactly once (EXIF tag 0x0112 in a JPEG APP1 or a PNG eXIf
//!   chunk). Projection, crop and transform all use the corrected full raster: origin top
//!   left, `[x, x+width) x [y, y+height)`, non-negative start, positive size, in bounds.
//! - Output is a fresh encode with no metadata. Dropping transparency (JPEG) or frames
//!   (any animation) needs the user's consent first. The derived bytes are decoded again
//!   and must match the requested size and type before they are handed back.
//! - No file system, network or process access: bytes in, bytes out.

use cs_contract::errors::Code;
use cs_contract::json::Json;

// ---------------------------------------------------------------- budgets

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits { pub max_input_bytes: usize, pub max_side: u32, pub max_pixels: u64, pub max_output_bytes: usize }
impl Default for Limits {
    /// Provisional engineering values (D-31-1), not product budgets.
    fn default() -> Self { Limits { max_input_bytes: 32 << 20, max_side: 16_384, max_pixels: 40_000_000, max_output_bytes: 32 << 20 } }
}

// ---------------------------------------------------------------- raster

/// RGBA, row major, top-left origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raster { pub width: u32, pub height: u32, pub px: Vec<[u8; 4]> }
impl Raster {
    pub fn new(width: u32, height: u32, px: Vec<[u8; 4]>) -> Self { assert_eq!(px.len(), width as usize * height as usize); Raster { width, height, px } }
    pub fn at(&self, x: u32, y: u32) -> [u8; 4] { self.px[y as usize * self.width as usize + x as usize] }
    pub fn has_alpha(&self) -> bool { self.px.iter().any(|p| p[3] != 255) }
}

/// EXIF orientation 1-8 applied to a raw raster, giving the display raster.
pub fn orient(raw: &Raster, o: u8) -> Raster {
    let (w, h) = (raw.width, raw.height);
    let swap = matches!(o, 5..=8);
    let (dw, dh) = if swap { (h, w) } else { (w, h) };
    let mut px = Vec::with_capacity(raw.px.len());
    for y in 0..dh {
        for x in 0..dw {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            px.push(raw.at(sx, sy));
        }
    }
    Raster::new(dw, dh, px)
}

/// A crop rectangle in corrected display coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect { pub x: u64, pub y: u64, pub width: u64, pub height: u64 }
impl Rect {
    /// Strictly `{x,y,width,height}` integers; start >= 0, size > 0, inside `w` x `h`.
    pub fn from_json(j: &Json, w: u64, h: u64) -> Option<Rect> {
        let o = j.as_obj()?;
        if o.len() != 4 { return None; }
        let g = |k: &str| j.get(k).and_then(Json::as_int).filter(|n| *n >= 0).map(|n| n as u64);
        let r = Rect { x: g("x")?, y: g("y")?, width: g("width")?, height: g("height")? };
        r.fits(w, h).then_some(r)
    }
    pub fn fits(&self, w: u64, h: u64) -> bool {
        self.width > 0 && self.height > 0 && self.x.checked_add(self.width).is_some_and(|e| e <= w) && self.y.checked_add(self.height).is_some_and(|e| e <= h)
    }
    pub fn to_json(&self) -> Json {
        Json::obj(vec![("height", Json::Int(self.height as i64)), ("width", Json::Int(self.width as i64)), ("x", Json::Int(self.x as i64)), ("y", Json::Int(self.y as i64))])
    }
}

pub fn crop(r: &Raster, rect: Rect) -> Option<Raster> {
    if !rect.fits(r.width as u64, r.height as u64) { return None; }
    let mut px = Vec::with_capacity((rect.width * rect.height) as usize);
    for y in rect.y..rect.y + rect.height { for x in rect.x..rect.x + rect.width { px.push(r.at(x as u32, y as u32)); } }
    Some(Raster::new(rect.width as u32, rect.height as u32, px))
}

// ---------------------------------------------------------------- reading

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format { Png, Jpeg }
impl Format {
    pub fn mime(self) -> &'static str { match self { Format::Png => "image/png", Format::Jpeg => "image/jpeg" } }
    pub fn sniff(b: &[u8]) -> Option<Format> {
        if b.starts_with(b"\x89PNG\r\n\x1a\n") { Some(Format::Png) } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) { Some(Format::Jpeg) } else { None }
    }
}

/// What the header says, before any pixel is decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header { pub format: Format, pub raw_width: u32, pub raw_height: u32, pub orientation: u8, pub frames: u32 }
impl Header {
    /// Width and height after orientation (the projection's numbers).
    pub fn display(&self) -> (u32, u32) { if self.orientation >= 5 { (self.raw_height, self.raw_width) } else { (self.raw_width, self.raw_height) } }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decoded { pub header: Header, pub raster: Raster }

/// Header and budgets only. `Err` is the stable code: LIMIT_EXCEEDED for budgets,
/// CONVERSION_FAILED for anything that cannot be read with certainty.
pub fn probe(bytes: &[u8], lim: &Limits) -> Result<Header, Code> {
    if bytes.len() > lim.max_input_bytes { return Err(Code::LimitExceeded); }
    let h = match Format::sniff(bytes).ok_or(Code::ConversionFailed)? {
        Format::Png => png_header(bytes)?,
        Format::Jpeg => jpeg_header(bytes)?,
    };
    if h.raw_width == 0 || h.raw_height == 0 { return Err(Code::ConversionFailed); }
    if h.raw_width > lim.max_side || h.raw_height > lim.max_side || h.raw_width as u64 * h.raw_height as u64 > lim.max_pixels {
        return Err(Code::LimitExceeded);
    }
    Ok(h)
}

/// Full decode of the first frame, orientation applied once.
pub fn decode(bytes: &[u8], lim: &Limits) -> Result<Decoded, Code> {
    let header = probe(bytes, lim)?;
    let raw = match header.format { Format::Png => png_pixels(bytes)?, Format::Jpeg => jpeg_pixels(bytes)? };
    if (raw.width, raw.height) != (header.raw_width, header.raw_height) { return Err(Code::ConversionFailed); }
    Ok(Decoded { raster: orient(&raw, header.orientation), header })
}

fn png_chunks(b: &[u8]) -> Result<Vec<([u8; 4], &[u8])>, Code> {
    let mut out = Vec::new();
    let mut i = 8;
    while i + 12 <= b.len() {
        let len = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let ty: [u8; 4] = b[i + 4..i + 8].try_into().unwrap();
        let end = i.checked_add(12 + len).ok_or(Code::ConversionFailed)?;
        if end > b.len() { return Err(Code::ConversionFailed); }
        out.push((ty, &b[i + 8..i + 8 + len]));
        i = end;
        if &ty == b"IEND" { return Ok(out); }
    }
    Err(Code::ConversionFailed)
}

fn png_header(b: &[u8]) -> Result<Header, Code> {
    let chunks = png_chunks(b)?;
    let (ty, ihdr) = chunks.first().ok_or(Code::ConversionFailed)?;
    if ty != b"IHDR" || ihdr.len() != 13 { return Err(Code::ConversionFailed); }
    let w = u32::from_be_bytes(ihdr[0..4].try_into().unwrap());
    let h = u32::from_be_bytes(ihdr[4..8].try_into().unwrap());
    let mut orientation = 1;
    let mut frames = 1;
    let mut seen_idat = false;
    for (ty, data) in &chunks {
        match ty {
            b"IDAT" => seen_idat = true,
            // eXIf after IDAT is ignored by the spec's readers; take it only before.
            b"eXIf" if !seen_idat => orientation = tiff_orientation(data).unwrap_or(1),
            b"acTL" if data.len() == 8 => frames = u32::from_be_bytes(data[0..4].try_into().unwrap()).max(1),
            _ => {}
        }
    }
    Ok(Header { format: Format::Png, raw_width: w, raw_height: h, orientation, frames })
}

fn png_pixels(b: &[u8]) -> Result<Raster, Code> {
    let mut dec = png::Decoder::new(b);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().map_err(|_| Code::ConversionFailed)?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|_| Code::ConversionFailed)?;
    let (w, h) = (info.width, info.height);
    let data = &buf[..info.buffer_size()];
    let px: Vec<[u8; 4]> = match info.color_type {
        png::ColorType::Rgba => data.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
        png::ColorType::Rgb => data.chunks_exact(3).map(|c| [c[0], c[1], c[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => data.chunks_exact(2).map(|c| [c[0], c[0], c[0], c[1]]).collect(),
        png::ColorType::Grayscale => data.iter().map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err(Code::ConversionFailed),
    };
    if px.len() != w as usize * h as usize { return Err(Code::ConversionFailed); }
    Ok(Raster::new(w, h, px))
}

fn jpeg_segments(b: &[u8]) -> Result<Vec<(u8, &[u8])>, Code> {
    let mut out = Vec::new();
    let mut i = 2;
    loop {
        if i + 4 > b.len() || b[i] != 0xFF { return Err(Code::ConversionFailed); }
        let m = b[i + 1];
        if m == 0xD8 || (0xD0..=0xD7).contains(&m) || m == 0x01 { i += 2; continue; }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if len < 2 || i + 2 + len > b.len() { return Err(Code::ConversionFailed); }
        out.push((m, &b[i + 4..i + 2 + len]));
        if m == 0xDA { return Ok(out); }
        i += 2 + len;
    }
}

fn jpeg_header(b: &[u8]) -> Result<Header, Code> {
    let segs = jpeg_segments(b)?;
    let mut orientation = 1;
    let mut size = None;
    for (m, d) in &segs {
        match m {
            0xE1 if d.starts_with(b"Exif\0\0") && orientation == 1 => orientation = tiff_orientation(&d[6..]).unwrap_or(1),
            // Baseline and progressive frame headers; others (lossless, arithmetic) are not read.
            0xC0 | 0xC1 | 0xC2 if d.len() >= 6 => size = Some((u16::from_be_bytes([d[3], d[4]]) as u32, u16::from_be_bytes([d[1], d[2]]) as u32)),
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return Err(Code::ConversionFailed),
            _ => {}
        }
    }
    let (w, h) = size.ok_or(Code::ConversionFailed)?;
    Ok(Header { format: Format::Jpeg, raw_width: w, raw_height: h, orientation, frames: 1 })
}

fn jpeg_pixels(b: &[u8]) -> Result<Raster, Code> {
    let mut d = jpeg_decoder::Decoder::new(b);
    let data = d.decode().map_err(|_| Code::ConversionFailed)?;
    let info = d.info().ok_or(Code::ConversionFailed)?;
    let (w, h) = (info.width as u32, info.height as u32);
    let px: Vec<[u8; 4]> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => data.chunks_exact(3).map(|c| [c[0], c[1], c[2], 255]).collect(),
        jpeg_decoder::PixelFormat::L8 => data.iter().map(|&g| [g, g, g, 255]).collect(),
        _ => return Err(Code::ConversionFailed),
    };
    if px.len() != w as usize * h as usize { return Err(Code::ConversionFailed); }
    Ok(Raster::new(w, h, px))
}

/// Orientation from a TIFF block (EXIF without its "Exif\0\0" prefix): IFD0 tag 0x0112,
/// SHORT, count 1, value 1-8. Anything else means "not stated".
pub fn tiff_orientation(t: &[u8]) -> Option<u8> {
    if t.len() < 8 { return None; }
    let be = match &t[0..2] { b"MM" => true, b"II" => false, _ => return None };
    let u16_at = |i: usize| t.get(i..i + 2).map(|s| if be { u16::from_be_bytes([s[0], s[1]]) } else { u16::from_le_bytes([s[0], s[1]]) });
    let u32_at = |i: usize| t.get(i..i + 4).map(|s| { let a = [s[0], s[1], s[2], s[3]]; if be { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) } });
    if u16_at(2)? != 42 { return None; }
    let ifd = u32_at(4)? as usize;
    let n = u16_at(ifd)? as usize;
    for k in 0..n {
        let e = ifd + 2 + 12 * k;
        if u16_at(e)? == 0x0112 && u16_at(e + 2)? == 3 && u32_at(e + 4)? == 1 {
            let v = u16_at(e + 8)?;
            return (1..=8).contains(&v).then_some(v as u8);
        }
    }
    None
}

/// A minimal big-endian TIFF block that states only the orientation (for synthetic inputs).
pub fn tiff_with_orientation(o: u8) -> Vec<u8> {
    let mut t = b"MM\0\x2a\0\0\0\x08".to_vec();
    t.extend_from_slice(&1u16.to_be_bytes());
    t.extend_from_slice(&0x0112u16.to_be_bytes());
    t.extend_from_slice(&3u16.to_be_bytes());
    t.extend_from_slice(&1u32.to_be_bytes());
    t.extend_from_slice(&(o as u16).to_be_bytes());
    t.extend_from_slice(&[0, 0]);
    t.extend_from_slice(&0u32.to_be_bytes());
    t
}

// ---------------------------------------------------------------- writing

/// Encode RGBA as PNG; `exif` adds an eXIf chunk before the image data (synthetic inputs only).
pub fn encode_png(r: &Raster, exif: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, r.width, r.height);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        let mut w = e.write_header().expect("png header");
        if let Some(x) = exif { w.write_chunk(png::chunk::ChunkType(*b"eXIf"), x).expect("eXIf"); }
        let data: Vec<u8> = r.px.iter().flatten().copied().collect();
        w.write_image_data(&data).expect("png data");
    }
    out
}

/// Encode as baseline JPEG, 4:4:4, the given quality; `exif` adds an APP1 Exif segment.
/// Transparent pixels must already have been composited.
pub fn encode_jpeg(r: &Raster, quality: u8, exif: Option<&[u8]>) -> Result<Vec<u8>, Code> {
    let mut out = Vec::new();
    let mut e = jpeg_encoder::Encoder::new(&mut out, quality);
    e.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    if let Some(x) = exif {
        let mut seg = b"Exif\0\0".to_vec();
        seg.extend_from_slice(x);
        e.add_app_segment(1, &seg).map_err(|_| Code::ConversionFailed)?;
    }
    let w = u16::try_from(r.width).map_err(|_| Code::LimitExceeded)?;
    let h = u16::try_from(r.height).map_err(|_| Code::LimitExceeded)?;
    let rgb: Vec<u8> = r.px.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    e.encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb).map_err(|_| Code::ConversionFailed)?;
    Ok(out)
}

/// Composite over white (what a JPEG conversion does once the user accepted the loss).
pub fn flatten(r: &Raster) -> Raster {
    let px = r.px.iter().map(|p| {
        let a = p[3] as u32;
        let c = |v: u8| ((v as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        [c(p[0]), c(p[1]), c(p[2]), 255]
    }).collect();
    Raster::new(r.width, r.height, px)
}

// ---------------------------------------------------------------- the operation

/// `ctx.image.transform({image, crop, format, quality})` after the host's K3 check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request { pub crop: Option<Rect>, pub format: Format, pub quality: Option<u8> }

/// Host check of transform args against this run's image object. `crop` is optional,
/// `format` is png or jpeg, `quality` is an integer 1-100, required for jpeg and refused
/// for png. Once the user confirmed a crop box, only that box may be passed back.
pub fn parse_request(args: &Json, image: &Json, confirmed: Option<Rect>) -> Result<Request, Code> {
    let o = args.as_obj().ok_or(Code::ArgInvalid)?;
    for (k, _) in o { if !["image", "crop", "format", "quality"].contains(&k.as_str()) { return Err(Code::ArgInvalid); } }
    // The very image object of this run, nothing forged or swapped.
    if args.get("image").map(cs_contract::json::encode_jcs) != Some(cs_contract::json::encode_jcs(image)) { return Err(Code::ArgInvalid); }
    let (w, h) = (image.get("width").and_then(Json::as_int).unwrap_or(0) as u64, image.get("height").and_then(Json::as_int).unwrap_or(0) as u64);
    let crop = match args.get("crop") {
        None => None,
        Some(c) => Some(Rect::from_json(c, w, h).ok_or(Code::ArgInvalid)?),
    };
    if let (Some(c), Some(k)) = (crop, confirmed) { if c != k { return Err(Code::ArgInvalid); } }
    let format = match args.get("format").and_then(Json::as_str) { Some("png") => Format::Png, Some("jpeg") => Format::Jpeg, _ => return Err(Code::ArgInvalid) };
    let quality = match (format, args.get("quality")) {
        (Format::Png, None) => None,
        (Format::Jpeg, Some(q)) => Some(q.as_int().filter(|q| (1..=100).contains(q)).ok_or(Code::ArgInvalid)? as u8),
        _ => return Err(Code::ArgInvalid),
    };
    Ok(Request { crop, format, quality })
}

/// What a conversion would lose; the user must accept it before anything is produced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Loss { pub transparency: bool, pub animation: bool }
impl Loss { pub fn any(&self) -> bool { self.transparency || self.animation } }

pub fn loss(d: &Decoded, req: &Request) -> Loss {
    let region = req.crop.and_then(|c| crop(&d.raster, c)).unwrap_or_else(|| d.raster.clone());
    Loss { transparency: req.format == Format::Jpeg && region.has_alpha(), animation: d.header.frames > 1 }
}

/// The derived file's bytes and facts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Derived { pub bytes: Vec<u8>, pub format: Format, pub width: u32, pub height: u32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal { Code(Code), NeedsConsent(Loss) }

/// Crop and convert. `accepted` is the loss the user agreed to (or `None`). Produces
/// nothing unless the derived bytes decode back to the requested type and size.
pub fn transform(src: &[u8], req: &Request, lim: &Limits, accepted: Option<Loss>) -> Result<Derived, Refusal> {
    let d = decode(src, lim).map_err(Refusal::Code)?;
    let l = loss(&d, req);
    if l.any() && accepted != Some(l) { return Err(Refusal::NeedsConsent(l)); }
    let r = match req.crop { Some(c) => crop(&d.raster, c).ok_or(Refusal::Code(Code::ArgInvalid))?, None => d.raster };
    let bytes = match req.format {
        Format::Png => encode_png(&r, None),
        Format::Jpeg => encode_jpeg(&flatten(&r), req.quality.expect("checked"), None).map_err(Refusal::Code)?,
    };
    if bytes.len() > lim.max_output_bytes { return Err(Refusal::Code(Code::LimitExceeded)); }
    let back = decode(&bytes, lim).map_err(|_| Refusal::Code(Code::ConversionFailed))?;
    if back.header.format != req.format || back.header.orientation != 1 || (back.raster.width, back.raster.height) != (r.width, r.height) {
        return Err(Refusal::Code(Code::ConversionFailed));
    }
    Ok(Derived { bytes, format: req.format, width: r.width, height: r.height })
}
