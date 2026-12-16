//! Work order 31: the image adapter on synthetic oriented images. V4 crop-90 (HD, edge D,
//! deny), all eight orientations, the K5 example.crop shape, budgets checked before
//! decode, undecodable input, transparency and animation consent, transform args.
use cs_contract::errors::Code;
use cs_contract::json::{parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_image::*;

const PALETTE: [(char, [u8; 4]); 8] = [
    ('A', [255, 0, 0, 255]), ('B', [0, 255, 0, 255]), ('C', [0, 0, 255, 255]), ('D', [255, 255, 0, 255]),
    ('E', [255, 0, 255, 255]), ('F', [0, 255, 255, 255]), ('G', [128, 128, 128, 255]), ('H', [0, 0, 0, 255]),
];
fn raster(rows: &[&str]) -> Raster {
    let px = rows.iter().flat_map(|r| r.chars().map(|c| PALETTE.iter().find(|p| p.0 == c).unwrap().1)).collect();
    Raster::new(rows[0].chars().count() as u32, rows.len() as u32, px)
}
/// Nearest palette letter (JPEG is lossy).
fn letters(r: &Raster) -> Vec<String> {
    (0..r.height).map(|y| (0..r.width).map(|x| {
        let p = r.at(x, y);
        PALETTE.iter().min_by_key(|(_, q)| (0..3).map(|i| (p[i] as i32 - q[i] as i32).pow(2)).sum::<i32>()).unwrap().0
    }).collect()).collect()
}
fn strs(j: &Json) -> Vec<String> { j.as_arr().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect() }
fn ints(j: &Json) -> Vec<u64> { j.as_arr().unwrap().iter().map(|s| s.as_int().unwrap() as u64).collect() }
fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn lim() -> Limits { Limits::default() }
fn image_obj(w: u32, h: u32, mime: &str) -> Json { j(&format!(r#"{{"height":{h},"mime":"{mime}","ref":"img-1","width":{w}}}"#)) }
fn req(crop: Option<Rect>, format: Format, quality: Option<u8>) -> Request { Request { crop, format, quality } }

fn crop_vector() -> Json { find(&load_vectors(&design_dir()).boundaries, "crop-90").clone() }

#[test]
fn v4_crop_90_png_and_jpeg_sources() {
    let v = crop_vector();
    assert_eq!(v.get("clockwise").and_then(Json::as_int), Some(90), "EXIF 6 is a 90 degree clockwise turn");
    let raw = raster(&strs(v.get("raw").unwrap()).iter().map(String::as_str).collect::<Vec<_>>());
    let sources = [
        ("png", encode_png(&raw, Some(&tiff_with_orientation(6)))),
        ("jpeg", encode_jpeg(&raw, 100, Some(&tiff_with_orientation(6))).unwrap()),
    ];
    for (name, src) in sources {
        let d = decode(&src, &lim()).unwrap();
        assert_eq!(d.header.orientation, 6, "{name}");
        assert_eq!(letters(&d.raster), strs(v.get("display").unwrap()), "{name}: display raster");
        assert_eq!(d.header.display(), (2, 4));
        let (w, h) = (d.raster.width as u64, d.raster.height as u64);
        let rect = Rect::from_json(v.get("rect").unwrap(), w, h).unwrap();
        for fmt in [Format::Png, Format::Jpeg] {
            let out = transform(&src, &req(Some(rect), fmt, (fmt == Format::Jpeg).then_some(100)), &lim(), None).unwrap();
            let back = decode(&out.bytes, &lim()).unwrap();
            assert_eq!(letters(&back.raster), strs(v.get("pixels").unwrap()), "{name}->{fmt:?}");
            assert_eq!((back.header.orientation, out.width, out.height), (1, 2, 1), "orientation applied once, not again");
        }
        let e = ints(v.get("edge").unwrap());
        let edge = Rect { x: e[0], y: e[1], width: e[2], height: e[3] };
        assert!(edge.fits(w, h));
        let out = transform(&src, &req(Some(edge), Format::Png, None), &lim(), None).unwrap();
        assert_eq!(letters(&decode(&out.bytes, &lim()).unwrap().raster), [v.get("edgePixel").and_then(Json::as_str).unwrap().to_string()]);
        let dn = ints(v.get("deny").unwrap());
        let deny = j(&format!(r#"{{"x":{},"y":{},"width":{},"height":{}}}"#, dn[0], dn[1], dn[2], dn[3]));
        assert_eq!(Rect::from_json(&deny, w, h), None, "{name}: out of bounds");
        let args = j(&format!(r#"{{"image":{},"crop":{},"format":"png"}}"#, cs_contract::json::encode_jcs(&image_obj(2, 4, "image/png")), cs_contract::json::encode_jcs(&deny)));
        assert_eq!(parse_request(&args, &image_obj(2, 4, "image/png"), None), Err(Code::ArgInvalid));
    }
}

#[test]
fn all_eight_orientations() {
    let raw = raster(&["ABC", "DEF"]);
    let expect: [(u8, &[&str]); 8] = [
        (1, &["ABC", "DEF"]), (2, &["CBA", "FED"]), (3, &["FED", "CBA"]), (4, &["DEF", "ABC"]),
        (5, &["AD", "BE", "CF"]), (6, &["DA", "EB", "FC"]), (7, &["FC", "EB", "DA"]), (8, &["CF", "BE", "AD"]),
    ];
    for (o, rows) in expect {
        let src = encode_png(&raw, Some(&tiff_with_orientation(o)));
        let d = decode(&src, &lim()).unwrap();
        assert_eq!(letters(&d.raster), rows.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "orientation {o}");
        assert_eq!((d.raster.width, d.raster.height), d.header.display());
    }
    // Little-endian TIFF reads the same; a value outside 1-8 counts as not stated.
    let mut le = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
    assert_eq!(tiff_orientation(&le), Some(6));
    le[18] = 9;
    assert_eq!(tiff_orientation(&le), None);
    assert_eq!(tiff_orientation(b"MM\0\x2b"), None);
}

#[test]
fn k5_example_crop_shape() {
    // 4x3 opaque still, box (1,0,2,2), JPEG 80, a 2x2 derived file.
    let src = encode_png(&raster(&["ABCD", "EFGH", "ABCD"]), None);
    let image = image_obj(4, 3, "image/png");
    let args = j(&format!(r#"{{"image":{},"crop":{{"x":1,"y":0,"width":2,"height":2}},"format":"jpeg","quality":80}}"#, cs_contract::json::encode_jcs(&image)));
    let confirmed = Rect { x: 1, y: 0, width: 2, height: 2 };
    let r = parse_request(&args, &image, Some(confirmed)).unwrap();
    let out = transform(&src, &r, &lim(), None).unwrap();
    assert_eq!((out.format.mime(), out.width, out.height), ("image/jpeg", 2, 2));
    assert_eq!(letters(&decode(&out.bytes, &lim()).unwrap().raster), ["BC", "FG"]);
    assert!(!out.bytes.windows(6).any(|w| w == b"Exif\0\0"), "no metadata carried into the derived file");
    // A different box than the one the user confirmed is refused.
    assert_eq!(parse_request(&args, &image, Some(Rect { x: 0, y: 0, width: 2, height: 2 })), Err(Code::ArgInvalid));
    // Not cropping at all is a fixed legal parameter set.
    let whole = j(&format!(r#"{{"image":{},"format":"png"}}"#, cs_contract::json::encode_jcs(&image)));
    assert_eq!(parse_request(&whole, &image, None).unwrap(), req(None, Format::Png, None));
}

#[test]
fn transform_args_are_checked_by_the_host() {
    let image = image_obj(4, 3, "image/png");
    let im = cs_contract::json::encode_jcs(&image);
    for bad in [
        format!(r#"{{"image":{im},"format":"png","quality":80}}"#),
        format!(r#"{{"image":{im},"format":"jpeg"}}"#),
        format!(r#"{{"image":{im},"format":"jpeg","quality":0}}"#),
        format!(r#"{{"image":{im},"format":"jpeg","quality":101}}"#),
        format!(r#"{{"image":{im},"format":"jpeg","quality":"80"}}"#),
        format!(r#"{{"image":{im},"format":"gif"}}"#),
        format!(r#"{{"image":{im},"format":"png","name":"x.png"}}"#),
        format!(r#"{{"image":{im},"format":"png","crop":{{"x":0,"y":0,"width":0,"height":1}}}}"#),
        format!(r#"{{"image":{im},"format":"png","crop":{{"x":-1,"y":0,"width":1,"height":1}}}}"#),
        format!(r#"{{"image":{im},"format":"png","crop":{{"x":0,"y":0,"width":1,"height":1,"z":0}}}}"#),
        r#"{"image":{"height":3,"mime":"image/png","ref":"img-2","width":4},"format":"png"}"#.to_string(),
        r#"{"format":"png"}"#.to_string(),
    ] {
        assert_eq!(parse_request(&j(&bad), &image, None), Err(Code::ArgInvalid), "{bad}");
    }
}

#[test]
fn budgets_are_checked_before_decoding() {
    let src = encode_png(&raster(&["ABCD", "EFGH"]), None);
    assert_eq!(probe(&src, &Limits { max_side: 3, ..lim() }), Err(Code::LimitExceeded));
    assert_eq!(probe(&src, &Limits { max_pixels: 7, ..lim() }), Err(Code::LimitExceeded));
    assert_eq!(probe(&src, &Limits { max_input_bytes: src.len() - 1, ..lim() }), Err(Code::LimitExceeded));
    // A header that claims 100000 x 100000 is refused from the header alone.
    let mut bomb = src.clone();
    bomb[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    bomb[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    assert_eq!(decode(&bomb, &lim()), Err(Code::LimitExceeded));
    // An output larger than its budget is not delivered.
    let r = req(None, Format::Png, None);
    assert_eq!(transform(&src, &r, &Limits { max_output_bytes: 10, ..lim() }, None), Err(Refusal::Code(Code::LimitExceeded)));
    // JPEG frame headers cap sides at 65535; a larger crop cannot be written as JPEG.
    assert!(encode_jpeg(&Raster::new(70_000, 1, vec![[0, 0, 0, 255]; 70_000]), 80, None).is_err());
}

#[test]
fn undecodable_input_delivers_nothing() {
    let src = encode_png(&raster(&["AB"]), None);
    let r = req(None, Format::Png, None);
    for (name, bytes) in [
        ("empty", Vec::new()),
        ("noise", b"not an image at all".to_vec()),
        ("gif", b"GIF89a\x01\0\x01\0\0\0\0;".to_vec()),
        ("truncated-png", src[..src.len() - 20].to_vec()),
        ("jpeg-header-only", vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0]),
    ] {
        assert_eq!(transform(&bytes, &r, &lim(), None), Err(Refusal::Code(Code::ConversionFailed)), "{name}");
    }
    // Damaged pixel data behind a valid header.
    let mut bad = src.clone();
    let idat = bad.windows(4).position(|w| w == b"IDAT").unwrap();
    for b in &mut bad[idat + 4..idat + 10] { *b ^= 0x5a; }
    assert_eq!(transform(&bad, &r, &lim(), None), Err(Refusal::Code(Code::ConversionFailed)));
}

#[test]
fn transparency_needs_consent_for_jpeg() {
    let mut r = raster(&["AB", "CD"]);
    r.px[0][3] = 0; // A fully transparent
    let src = encode_png(&r, None);
    let jpeg = req(None, Format::Jpeg, Some(90));
    let want = Loss { transparency: true, animation: false };
    assert_eq!(transform(&src, &jpeg, &lim(), None), Err(Refusal::NeedsConsent(want)));
    assert_eq!(transform(&src, &jpeg, &lim(), Some(Loss { transparency: false, animation: true })), Err(Refusal::NeedsConsent(want)));
    let out = transform(&src, &jpeg, &lim(), Some(want)).unwrap();
    let p = decode(&out.bytes, &lim()).unwrap().raster.at(0, 0);
    assert!(p.iter().take(3).all(|c| *c > 240), "composited over white: {p:?}");
    // PNG keeps alpha; an opaque crop region of a transparent image loses nothing.
    let png = transform(&src, &req(None, Format::Png, None), &lim(), None).unwrap();
    assert_eq!(decode(&png.bytes, &lim()).unwrap().raster.at(0, 0)[3], 0);
    assert!(transform(&src, &req(Some(Rect { x: 1, y: 0, width: 1, height: 2 }), Format::Jpeg, Some(90)), &lim(), None).is_ok());
}

#[test]
fn animation_needs_consent() {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 2, 1);
        e.set_color(png::ColorType::Rgba);
        e.set_animated(2, 0).unwrap();
        let mut w = e.write_header().unwrap();
        w.write_image_data(&[255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        w.write_image_data(&[0, 0, 255, 255, 0, 0, 0, 255]).unwrap();
    }
    assert_eq!(probe(&out, &lim()).unwrap().frames, 2);
    let r = req(None, Format::Png, None);
    let want = Loss { transparency: false, animation: true };
    assert_eq!(transform(&out, &r, &lim(), None), Err(Refusal::NeedsConsent(want)));
    let first = transform(&out, &r, &lim(), Some(want)).unwrap();
    assert_eq!(letters(&decode(&first.bytes, &lim()).unwrap().raster), ["AB"], "first frame only");
    assert_eq!(probe(&first.bytes, &lim()).unwrap().frames, 1);
}
