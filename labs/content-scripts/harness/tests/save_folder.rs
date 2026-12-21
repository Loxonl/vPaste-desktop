//! P8-04: image crop and save-as around the edges of the folder and the box, on the K5
//! example.crop through the shared core, both engines plus replay, with real files in a
//! throwaway "chosen folder".
//! - Box edges: whole image, last pixel, first pixel; boxes the editor cannot confirm.
//! - Invalid region values in the editor's reply.
//! - Ownership: only the run's own derived product reaches the folder; files already
//!   there never change; the source image is never written.
//! - Name already taken: the dialog opens again (C5 "冲突重选"), never an overwrite.
//! - Cancel at each step and failure leave the folder as it was (no temporary leftovers).
//! - Closing the result window after a cancelled save ends the pickup.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_contract::sha256_hex;
use cs_fixtures::*;
use cs_harness::*;
use cs_image::{decode, encode_png, Limits, Raster};

const PALETTE: [(char, [u8; 4]); 8] = [
    ('A', [255, 0, 0, 255]), ('B', [0, 255, 0, 255]), ('C', [0, 0, 255, 255]), ('D', [255, 255, 0, 255]),
    ('E', [255, 0, 255, 255]), ('F', [0, 255, 255, 255]), ('G', [128, 128, 128, 255]), ('H', [0, 0, 0, 255]),
];
fn raster(rows: &[&str]) -> Raster {
    let px = rows.iter().flat_map(|r| r.chars().map(|c| PALETTE.iter().find(|p| p.0 == c).unwrap().1)).collect();
    Raster::new(rows[0].chars().count() as u32, rows.len() as u32, px)
}
fn letters(bytes: &[u8]) -> Vec<String> {
    let r = decode(bytes, &Limits::default()).unwrap().raster;
    (0..r.height).map(|y| (0..r.width).map(|x| {
        let p = r.at(x, y);
        PALETTE.iter().min_by_key(|(_, q)| (0..3).map(|i| (p[i] as i32 - q[i] as i32).pow(2)).sum::<i32>()).unwrap().0
    }).collect()).collect()
}
fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn rect(x: u64, y: u64, w: u64, h: u64) -> Answer { Answer::Submit(j(&format!(r#"{{"x":{x},"y":{y},"width":{w},"height":{h}}}"#))) }
fn crop() -> String { k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"example.crop\"")).expect("example.crop") }
fn image() -> Vec<u8> { encode_png(&raster(&["ABCD", "EFGH", "ABCD"]), None) }
fn case(name: &str, answers: Vec<Answer>) -> Case { let mut c = Case::image(name, image()); c.answers = answers; c }
fn run(c: &Case) -> Outcome { on_both_engines(&crop(), c, "81") }
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn names(o: &Outcome) -> Vec<&str> { o.folder.iter().map(|(n, _)| n.as_str()).collect() }
fn existing_sha() -> String { sha256_hex(EXISTING_BYTES) }

#[test]
fn box_edges_whole_last_and_first_pixel() {
    for (name, r, want) in [
        ("edge-whole", rect(0, 0, 4, 3), vec!["ABCD", "EFGH", "ABCD"]),
        ("edge-last-pixel", rect(3, 2, 1, 1), vec!["D"]),
        ("edge-first-pixel", rect(0, 0, 1, 1), vec!["A"]),
        ("edge-right-column", rect(3, 0, 1, 3), vec!["D", "H", "D"]),
    ] {
        let o = run(&case(name, vec![r]));
        assert_eq!((o.end.as_str(), o.delivery, o.files), ("OK", "saved", Some(1)), "{name}");
        assert_eq!(letters(&o.saved[0].bytes), want, "{name}");
        assert_eq!(names(&o), ["裁剪.jpg"], "{name}: only the product, nothing temporary");
    }
}

#[test]
fn boxes_the_editor_cannot_confirm_end_in_a_cancel_with_nothing_written() {
    for (name, r) in [
        ("box-one-past-right", rect(3, 0, 2, 1)),
        ("box-one-past-bottom", rect(0, 2, 1, 2)),
        ("box-zero-width", rect(1, 1, 0, 1)),
        ("box-zero-height", rect(1, 1, 1, 0)),
        ("box-outside", rect(4, 3, 1, 1)),
        // (A fraction cannot even be written: the wire format has integers only.)
        ("box-negative", Answer::Submit(j(r#"{"x":-1,"y":0,"width":2,"height":2}"#))),
        ("box-missing", Answer::Submit(j(r#"{"x":0,"y":0,"width":2}"#))),
        ("box-extra", Answer::Submit(j(r#"{"x":0,"y":0,"width":2,"height":2,"angle":90}"#))),
        ("box-string", Answer::Submit(j(r#"{"x":"0","y":0,"width":2,"height":2}"#))),
    ] {
        let o = run(&case(name, vec![r, Answer::Cancel]));
        assert_eq!(statuses(&o, "crop"), ["shown", "blocked", "cancelled"], "{name}");
        assert_eq!((o.end.as_str(), o.delivery, o.saved.len()), ("CANCELLED", "none", 0), "{name}");
        assert!(o.folder.is_empty(), "{name}: {:?}", o.folder);
    }
    // The editor keeps the form open after a refused box: a valid box then still works.
    let o = run(&case("box-fixed-after-refusal", vec![rect(3, 0, 2, 1), rect(2, 0, 2, 1)]));
    assert_eq!(statuses(&o, "crop"), ["shown", "blocked", "answered"]);
    assert_eq!(letters(&o.saved[0].bytes), ["CD"]);
}

#[test]
fn only_the_runs_own_product_reaches_the_folder_and_existing_files_never_change() {
    let mut c = case("own-product", vec![rect(1, 0, 2, 2)]);
    c.existing = vec!["别的.jpg".into(), "照片.png".into()];
    let o = run(&c);
    assert_eq!((o.end.as_str(), o.files), ("OK", Some(1)));
    // What the adapter derived is what was written, byte for byte.
    let derived = o.tape.iter().find(|t| t.get("op").and_then(Json::as_str) == Some("save")).expect("a save record");
    assert_eq!(derived.get("answer").and_then(|v| v.get("sha256")).and_then(Json::as_str), Some(o.saved[0].sha256.as_str()));
    let ex = existing_sha();
    assert_eq!(o.folder, vec![("别的.jpg".into(), ex.clone()), ("照片.png".into(), ex), ("裁剪.jpg".into(), o.saved[0].sha256.clone())]);
    assert!(!o.folder.iter().any(|(_, s)| *s == sha256_hex(&image())), "the source image is never written");
}

#[test]
fn a_taken_name_opens_the_dialog_again_and_never_overwrites() {
    let mut c = case("name-taken-then-new", vec![rect(1, 0, 2, 2)]);
    c.existing = vec!["裁剪.jpg".into()];
    c.save = SaveChoice::Pick(vec![Some("裁剪.jpg".into()), Some("裁剪 2.jpg".into())]);
    let o = run(&c);
    assert_eq!(statuses(&o, "dialog"), ["conflict"]);
    assert_eq!((o.end.as_str(), o.delivery, o.files), ("OK", "saved", Some(1)));
    assert_eq!(names(&o), ["裁剪 2.jpg", "裁剪.jpg"]);
    assert_eq!(o.folder[1].1, existing_sha(), "the file that was there is untouched");
    // Taken twice, then the user gives up: the product stays pickable, nothing written.
    let mut c = case("name-taken-then-cancel", vec![rect(1, 0, 2, 2)]);
    c.existing = vec!["裁剪.jpg".into(), "裁剪 2.jpg".into()];
    c.save = SaveChoice::Pick(vec![Some("裁剪.jpg".into()), Some("裁剪 2.jpg".into()), None]);
    let o = run(&c);
    assert_eq!(statuses(&o, "dialog"), ["conflict", "conflict"]);
    assert_eq!((o.end.as_str(), o.delivery, o.files, o.saved.len()), ("CANCELLED", "panel", Some(0), 0));
    assert!(o.folder.iter().all(|(_, s)| *s == existing_sha()));
    assert_eq!(o.folder.len(), 2);
}

#[test]
fn cancel_and_failure_at_each_step_leave_the_folder_as_it_was() {
    let mut runs = Vec::new();
    let mut c = case("clean-cancel-crop", vec![Answer::Cancel]);
    c.existing = vec!["a.jpg".into()];
    runs.push(("CANCELLED", "none", run(&c)));
    let mut c = case("clean-cancel-dialog", vec![rect(1, 0, 2, 2)]);
    c.existing = vec!["a.jpg".into()];
    c.save = SaveChoice::Cancel;
    runs.push(("CANCELLED", "panel", run(&c)));
    let mut c = case("clean-cancel-during", vec![rect(1, 0, 2, 2)]);
    c.existing = vec!["a.jpg".into()];
    c.during = During::Cancel;
    runs.push(("CANCELLED", "none", run(&c)));
    let mut bad = image();
    let idat = bad.windows(4).position(|w| w == b"IDAT").unwrap();
    for b in &mut bad[idat + 4..idat + 10] { *b ^= 0x5a; }
    let mut c = Case::image("clean-broken", bad);
    c.answers = vec![rect(1, 0, 2, 2)];
    c.existing = vec!["a.jpg".into()];
    runs.push(("CONVERSION_FAILED", "none", run(&c)));
    for (end, delivery, o) in runs {
        assert_eq!((o.end.as_str(), o.delivery, o.saved.len()), (end, delivery, 0), "{end}");
        assert_eq!(o.folder, vec![("a.jpg".into(), existing_sha())], "{end}");
    }
}

#[test]
fn closing_the_result_window_after_a_cancelled_save_ends_the_pickup() {
    let mut c = case("result-closed", vec![rect(1, 0, 2, 2)]);
    c.save = SaveChoice::Cancel;
    c.close_result = true;
    let o = run(&c);
    // The end and delivery that were decided stay; only the pickup entry goes.
    assert_eq!((o.end.as_str(), o.delivery, o.files), ("CANCELLED", "panel", Some(0)));
    let closed = o.stages.iter().find(|s| s.stage == "result" && s.status == "closed").expect("a closed stage");
    assert_eq!(closed.detail.get("pickup"), Some(&Json::Bool(false)));
    assert!(o.folder.is_empty());
    // Without the close the pickup stays offered.
    let mut c = case("result-open", vec![rect(1, 0, 2, 2)]);
    c.save = SaveChoice::Cancel;
    let o = run(&c);
    assert!(!o.stages.iter().any(|s| s.status == "closed"));
}
