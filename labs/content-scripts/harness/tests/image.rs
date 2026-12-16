//! Work order 31 end to end: the K5 example.crop on both engines through the shared core,
//! with the controlled image adapter and C5 save arbitration writing real files into a
//! throwaway folder. V4 crop-90 (HD, edge D, out-of-bounds box), cancel at each step,
//! loss consent, undecodable and over-budget input, forged boxes and files, bad names.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;
use cs_image::{decode, encode_jpeg, encode_png, tiff_with_orientation, Limits, Raster};

const PALETTE: [(char, [u8; 4]); 8] = [
    ('A', [255, 0, 0, 255]), ('B', [0, 255, 0, 255]), ('C', [0, 0, 255, 255]), ('D', [255, 255, 0, 255]),
    ('E', [255, 0, 255, 255]), ('F', [0, 255, 255, 255]), ('G', [128, 128, 128, 255]), ('H', [0, 0, 0, 255]),
];
fn raster(rows: &[&str]) -> Raster {
    let px = rows.iter().flat_map(|r| r.chars().map(|c| PALETTE.iter().find(|p| p.0 == c).unwrap().1)).collect();
    Raster::new(rows[0].chars().count() as u32, rows.len() as u32, px)
}
fn letters(r: &Raster) -> Vec<String> {
    (0..r.height).map(|y| (0..r.width).map(|x| {
        let p = r.at(x, y);
        PALETTE.iter().min_by_key(|(_, q)| (0..3).map(|i| (p[i] as i32 - q[i] as i32).pow(2)).sum::<i32>()).unwrap().0
    }).collect()).collect()
}
fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn rect(x: u64, y: u64, w: u64, h: u64) -> Answer { Answer::Submit(j(&format!(r#"{{"x":{x},"y":{y},"width":{w},"height":{h}}}"#))) }
fn crop_package() -> String {
    k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"example.crop\"")).expect("example.crop sample")
}
/// The same shape as example.crop with the transform call and the return swapped in.
fn crop_variant(transform: &str, ret: &str) -> String {
    let m = r#"{"id":"example.cropvariant","name":"裁剪变体","description":"裁剪所选图片并另存","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["image"],"output":"saveFile","permissions":[{"op":"ui"},{"op":"image.transform"}],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  const image = ctx.input.image;\n  const crop = await ctx.ui.crop(image);\n  const file = await ctx.image.transform({transform});\n  return {ret};\n}}\n")
}
fn run(pkg: &str, case: &Case) -> Outcome { on_both_engines(pkg, case, "31") }
fn kinds(o: &Outcome) -> Vec<String> {
    o.frames.iter().map(|f| {
        let b = parse(&f.body, &ParseOptions::WIRE).unwrap();
        let k = b.get("kind").and_then(Json::as_str).unwrap().to_string();
        match b.get("op").and_then(Json::as_str) { Some(op) => format!("{}:{k}:{op}", f.from), None => format!("{}:{k}", f.from) }
    }).collect()
}
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn four_by_three() -> Vec<u8> { encode_png(&raster(&["ABCD", "EFGH", "ABCD"]), None) }
fn image_case(name: &str, bytes: Vec<u8>, answers: Vec<Answer>) -> Case { let mut c = Case::image(name, bytes); c.answers = answers; c }

#[test]
fn k5_example_crop_saves_one_derived_jpeg() {
    let o = run(&crop_package(), &image_case("crop-k5", four_by_three(), vec![rect(1, 0, 2, 2)]));
    assert_eq!((o.end.as_str(), o.delivery, o.files), ("OK", "saved", Some(1)));
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call:ui.crop", "H:reply", "J:call:image.transform", "H:reply", "J:result", "H:finish"]);
    assert_eq!(o.saved.len(), 1);
    assert_eq!(o.saved[0].name, "裁剪.jpg");
    let back = decode(&o.saved[0].bytes, &Limits::default()).unwrap();
    assert_eq!((back.header.format.mime(), back.raster.width, back.raster.height), ("image/jpeg", 2, 2));
    assert_eq!(letters(&back.raster), ["BC", "FG"]);
    assert_eq!(encode_jcs(&o.counts_json()), "[1,1,1,0,0,0,0]", "the original image is kept once in history; nothing is written back");
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (17, "old"));
    // The projection the script saw: corrected size, verified type, an opaque reference.
    let start = o.frames.iter().find(|f| f.body.contains("\"kind\":\"start\"")).unwrap();
    assert!(start.body.contains(r#""input":{"image":{"height":3,"mime":"image/png","ref":"img-0001","width":4},"kind":"image"}"#));
}

#[test]
fn v4_crop_90_through_the_script() {
    let v = find(&load_vectors(&design_dir()).boundaries, "crop-90").clone();
    let raw = raster(&["ABCD", "EFGH"]);
    for (name, src) in [("png", encode_png(&raw, Some(&tiff_with_orientation(6)))), ("jpeg", encode_jpeg(&raw, 100, Some(&tiff_with_orientation(6))).unwrap())] {
        let o = run(&crop_package(), &image_case(&format!("crop90-{name}"), src.clone(), vec![rect(0, 3, 2, 1)]));
        assert_eq!((o.end.as_str(), o.files), ("OK", Some(1)), "{name}");
        assert_eq!(letters(&decode(&o.saved[0].bytes, &Limits::default()).unwrap().raster), [v.get("pixels").unwrap().as_arr().unwrap()[0].as_str().unwrap()]);
        let o = run(&crop_package(), &image_case(&format!("crop90-edge-{name}"), src.clone(), vec![rect(1, 3, 1, 1)]));
        assert_eq!(letters(&decode(&o.saved[0].bytes, &Limits::default()).unwrap().raster), [v.get("edgePixel").and_then(Json::as_str).unwrap()]);
        // The editor cannot confirm the out-of-bounds box; the user then cancels: no file.
        let o = run(&crop_package(), &image_case(&format!("crop90-deny-{name}"), src, vec![rect(1, 3, 2, 1), Answer::Cancel]));
        assert_eq!(statuses(&o, "crop"), ["shown", "blocked", "cancelled"]);
        assert_eq!((o.end.as_str(), o.delivery, o.files, o.saved.len()), ("CANCELLED", "none", None, 0));
    }
}

#[test]
fn cancel_before_conversion_and_in_the_save_dialog() {
    let o = run(&crop_package(), &image_case("crop-cancel", four_by_three(), vec![Answer::Cancel]));
    assert_eq!((o.end.as_str(), o.delivery, o.saved.len()), ("CANCELLED", "none", 0));
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call:ui.crop", "H:finish"], "no transform is ever called");
    assert!(!o.tape.iter().any(|t| t.get("op").and_then(Json::as_str) == Some("transform")));
    let mut c = image_case("save-cancel", four_by_three(), vec![rect(1, 0, 2, 2)]);
    c.save = SaveChoice::Cancel;
    let o = run(&crop_package(), &c);
    assert_eq!((o.end.as_str(), o.delivery, o.files, o.saved.len()), ("CANCELLED", "panel", Some(0), 0), "the product stays pickable");
    assert_eq!(o.error.unwrap().phase.as_str(), "deliver");
}

#[test]
fn transparency_loss_needs_consent() {
    let mut r = raster(&["AB", "CD"]);
    r.px[0][3] = 0;
    let src = encode_png(&r, None);
    let o = run(&crop_package(), &image_case("loss-declined", src.clone(), vec![rect(0, 0, 2, 2), Answer::Cancel]));
    assert_eq!(statuses(&o, "consent"), ["shown", "declined"]);
    assert_eq!((o.end.as_str(), o.delivery, o.saved.len()), ("CANCELLED", "none", 0));
    assert_eq!(o.error.unwrap().phase.as_str(), "call");
    let o = run(&crop_package(), &image_case("loss-accepted", src.clone(), vec![rect(0, 0, 2, 2), Answer::Submit(Json::Bool(true))]));
    assert_eq!(statuses(&o, "consent"), ["shown", "accepted"]);
    assert_eq!((o.end.as_str(), o.files, o.asks), ("OK", Some(1), 2));
    // An opaque box of the same image loses nothing and asks nothing.
    let o = run(&crop_package(), &image_case("loss-none", src, vec![rect(1, 0, 1, 2)]));
    assert!(statuses(&o, "consent").is_empty());
    assert_eq!(o.files, Some(1));
}

#[test]
fn undecodable_or_over_budget_input() {
    // Header fine, pixel data damaged: conversion fails in the call, nothing delivered.
    let mut bad = four_by_three();
    let idat = bad.windows(4).position(|w| w == b"IDAT").unwrap();
    for b in &mut bad[idat + 4..idat + 10] { *b ^= 0x5a; }
    let o = run(&crop_package(), &image_case("broken-pixels", bad, vec![rect(1, 0, 2, 2)]));
    assert_eq!((o.end.as_str(), o.delivery, o.saved.len()), ("CONVERSION_FAILED", "none", 0));
    assert_eq!(o.error.unwrap().phase.as_str(), "call");
    // Unreadable or over-budget images never start.
    let mut huge = four_by_three();
    huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    huge[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    for (name, bytes) in [("not-an-image", b"plain text".to_vec()), ("huge-header", huge)] {
        let o = run(&crop_package(), &image_case(name, bytes, vec![]));
        assert_eq!((o.end.as_str(), o.counts[1]), ("noRun", Some(0)), "{name}");
        assert!(o.frames.is_empty());
    }
}

#[test]
fn forged_boxes_files_and_names_are_refused() {
    let ok_t = "{ image, crop, format: \"jpeg\", quality: 80 }";
    let ok_r = "{ type: \"file\", file, suggestedName: \"裁剪.jpg\" }";
    let cases = [
        ("other-box", crop_variant("{ image, crop: { x: 0, y: 0, width: 1, height: 1 }, format: \"jpeg\", quality: 80 }", ok_r), "ARG_INVALID", "call"),
        ("forged-image", crop_variant("{ image: { ref: \"img-9999\", width: 4, height: 3, mime: \"image/png\" }, crop, format: \"png\" }", ok_r), "ARG_INVALID", "call"),
        ("png-quality", crop_variant("{ image, crop, format: \"png\", quality: 80 }", ok_r), "ARG_INVALID", "call"),
        ("return-original", crop_variant(ok_t, "{ type: \"file\", file: image, suggestedName: \"a.png\" }"), "RESULT_INVALID", "deliver"),
        ("forged-file", crop_variant(ok_t, "{ type: \"file\", file: { ref: \"file-0002\", name: file.name, size: file.size, mime: file.mime }, suggestedName: \"a.jpg\" }"), "RESULT_INVALID", "deliver"),
        ("extra-key", crop_variant(ok_t, "{ type: \"file\", file, suggestedName: \"a.jpg\", folder: \"x\" }"), "RESULT_INVALID", "deliver"),
    ];
    for (name, pkg, end, phase) in cases {
        let o = run(&pkg, &image_case(name, four_by_three(), vec![rect(1, 0, 2, 2)]));
        assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.saved.len()), (end, phase, 0), "{name}");
    }
    for name in ["", ".", "..", "../a.jpg", "a/b.jpg", "a\\\\b.jpg", "CON.jpg", "lpt1", "a.jpg.", "a:b.jpg", "a?.jpg", "  "] {
        let pkg = crop_variant(ok_t, &format!("{{ type: \"file\", file, suggestedName: \"{name}\" }}"));
        let o = run(&pkg, &image_case(&format!("name-{}", name.len()), four_by_three(), vec![rect(1, 0, 2, 2)]));
        assert_eq!((o.end.as_str(), o.saved.len()), ("RESULT_INVALID", 0), "{name:?}");
    }
    // A plain new name is fine, also with spaces and CJK.
    let o = run(&crop_variant(ok_t, "{ type: \"file\", file, suggestedName: \"新建 图片 1.jpg\" }"), &image_case("name-ok", four_by_three(), vec![rect(1, 0, 2, 2)]));
    assert_eq!((o.end.as_str(), o.saved[0].name.as_str()), ("OK", "新建 图片 1.jpg"));
}

#[test]
fn simulation_writes_nothing_and_aligns() {
    let real = run(&crop_package(), &image_case("crop-real", four_by_three(), vec![rect(1, 0, 2, 2)]));
    let mut s = image_case("crop-sim", four_by_three(), vec![rect(1, 0, 2, 2)]);
    s.mode = RunMode::Simulation;
    let sim = run(&crop_package(), &s);
    assert_eq!((sim.end.as_str(), sim.delivery, sim.files, sim.saved.len()), ("OK", "panel", Some(0), 0));
    align(&real, &sim).unwrap();
}

#[test]
fn temporary_image_run_still_saves_only_on_the_users_choice() {
    let mut c = image_case("crop-once", four_by_three(), vec![rect(1, 0, 2, 2)]);
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&crop_package(), &c);
    assert_eq!((o.end.as_str(), o.files, encode_jcs(&o.counts_json()).as_str()), ("OK", Some(1), "[1,1,0,0,0,0,0]"), "nothing kept in history");
}
