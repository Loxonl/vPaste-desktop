//! P23-04: the crop result is derived from the image that was committed at the start, even if
//! the user copies something else while the run is in flight; saving stays the user's choice in
//! a synthetic folder; a taken name and a cancel never touch existing files; closing the result
//! window after a cancelled save releases the pickup. Real executor child, shared host.
mod common;
use common::*;
use cs_contract::json::{parse, Json, ParseOptions};
use cs_contract::sha256_hex;
use cs_harness::*;
use cs_image::{decode, encode_png, Raster};

fn raster(rows: &[&str]) -> Raster {
    let px = |c: char| { let v = (c as u8 - b'A') * 16; [v, 255 - v, v / 2, 255] };
    Raster::new(rows[0].len() as u32, rows.len() as u32, rows.iter().flat_map(|r| r.chars().map(px)).collect())
}
fn rect(x: u64, y: u64, w: u64, h: u64) -> Answer { Answer::Submit(parse(&format!(r#"{{"x":{x},"y":{y},"width":{w},"height":{h}}}"#), &ParseOptions::WIRE).unwrap()) }
fn go(name: &str, mut c: Case) -> Outcome {
    let dir = fresh(&format!("p23-img-{name}"));
    c.name = name.into();
    let (mut l, _) = live_fresh(&dir, &Combo { pkg: crop(), case: c.clone(), fault: None, store: StoreFirst::Nothing });
    let o = run_case(&mut l, &crop(), &c);
    drop(l);
    let left = std::fs::read_dir(&dir).map(|d| d.count()).unwrap_or(0);
    assert!(left > 0);
    std::fs::remove_dir_all(&dir).unwrap();
    o
}

#[test]
fn p23_crop_uses_the_committed_original_and_saves_only_on_choice() {
    let a = encode_png(&raster(&["ABCD", "EFGH", "ABCD"]), None);
    // 1. The user copies other text while the crop runs: the product is still cut from A.
    let mut c = Case::image("x", a.clone());
    c.answers = vec![rect(1, 0, 2, 2)];
    c.during = During::UserCopy("另一段文字".into());
    let o = go("copy-during", c);
    assert_eq!((o.end.as_str(), o.delivery, o.files), ("OK", "saved", Some(1)), "{:?}", o.error);
    let got = decode(&o.saved[0].bytes, &cs_image::Limits::default()).unwrap();
    assert_eq!((got.raster.width, got.raster.height), (2, 2), "cut from the committed original");
    assert_eq!(o.clipboard.text, "另一段文字", "the user's own copy is left alone");
    assert!(!o.folder.iter().any(|(_, s)| *s == sha256_hex(&a)), "the source image is never written to the folder");
    // 2. A taken name: the dialog opens again; the existing file keeps its bytes.
    let mut c = Case::image("x", a.clone());
    c.answers = vec![rect(0, 0, 1, 1)];
    c.existing = vec!["裁剪.jpg".into()];
    c.save = SaveChoice::Pick(vec![Some("裁剪.jpg".into()), Some("裁剪-2.jpg".into())]);
    let o = go("taken-name", c);
    assert_eq!((o.end.as_str(), o.files), ("OK", Some(1)), "{:?}", o.stages.iter().map(|s| format!("{} {}", s.stage, s.status)).collect::<Vec<_>>());
    assert_eq!(o.folder.iter().find(|(n, _)| n == "裁剪.jpg").unwrap().1, sha256_hex(EXISTING_BYTES), "never overwritten");
    assert!(o.folder.iter().any(|(n, _)| n == "裁剪-2.jpg"));
    // 3. Cancel in the save dialog, then close the result window: nothing written, pickup ended.
    let mut c = Case::image("x", a.clone());
    c.answers = vec![rect(0, 0, 2, 2)];
    c.save = SaveChoice::Cancel;
    c.close_result = true;
    let o = go("cancel-close", c);
    assert_eq!((o.end.as_str(), o.delivery), ("CANCELLED", "panel"));
    assert!(o.folder.is_empty(), "{:?}", o.folder);
    let _ = Json::Null;
}
