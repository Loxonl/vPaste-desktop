//! V4 pdf-order at the adapter level: approved C,A,B passes; CA, CAA, ABC, a changed
//! occurrence and another run's occurrences are refused. Page plans, verification faults,
//! and the rule that a simulation never publishes a format.

use cs_contract::errors::Code;
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_fixtures::{design_dir, find, load_vectors};
use cs_contract::sha256_hex;
use cs_document::*;

fn obj(r: &str, name: &str, size: i64) -> Json {
    Json::obj(vec![("mime", Json::str("image/png")), ("name", Json::str(name)), ("ref", Json::str(r)), ("size", Json::Int(size))])
}
fn bytes(label: &str) -> Vec<u8> { format!("png-bytes-of-{label}").into_bytes() }
/// A and B share a name (one.png) but are different occurrences with different content.
fn abc(pages: [Option<u32>; 3]) -> Order {
    let names = [("A", "one.png"), ("B", "one.png"), ("C", "three.png")];
    Order::new(names.iter().enumerate().map(|(i, (l, n))| Occurrence {
        object: obj(&format!("src-000{}", i + 1), n, bytes(l).len() as i64), digest: sha256_hex(&bytes(l)), pages: pages[i] }).collect())
}
fn refs(s: &str) -> Json { Json::Arr(s.chars().map(|c| Json::str(format!("src-000{}", c as u8 - b'A' + 1))).collect()) }
fn files(o: &Order, s: &str) -> Json {
    Json::obj(vec![("files", Json::Arr(s.chars().map(|c| o.occurrences()[(c as u8 - b'A') as usize].object.clone()).collect()))])
}
fn sim(fault: Option<Fault>, pages: [u32; 3]) -> Simulated {
    Simulated { fault, pages_of: ["A", "B", "C"].iter().zip(pages).map(|(l, n)| (sha256_hex(&bytes(l)), n)).collect() }
}
fn convert(o: &Order, seq: &[usize], c: &Simulated) -> Result<Vec<u8>, Code> {
    let b: Vec<Vec<u8>> = seq.iter().map(|&i| bytes(["A", "B", "C"][i])).collect();
    let s: Vec<SourceBytes> = b.iter().map(|x| SourceBytes { bytes: x, mime: "image/png" }).collect();
    let _ = o;
    c.convert(&s, &Limits::default())
}
fn digests(seq: &[usize]) -> Vec<String> { seq.iter().map(|&i| sha256_hex(&bytes(["A", "B", "C"][i]))).collect() }

#[test]
fn v4_pdf_order() {
    let pdf = find(&load_vectors(&design_dir()).boundaries, "pdf-order").clone();
    assert_eq!(encode_jcs(pdf.get("approved").unwrap()), r#"["C","A","B"]"#);
    let mut o = abc([Some(1); 3]);
    // ui.order only takes this run's list as shown.
    assert_eq!(o.ask(&o.shown()), Ok(()));
    assert_eq!(o.ask(&files(&o, "CAB").get("files").unwrap().clone()), Err(Code::ArgInvalid));
    // Before any order is approved, the shown order is the one accepted.
    assert_eq!(o.check_submit(&files(&o, "ABC")), Ok(vec![0, 1, 2]));
    let reply = o.answer(&refs("CAB")).unwrap();
    assert_eq!(encode_jcs(&reply), encode_jcs(files(&o, "CAB").get("files").unwrap()));
    assert_eq!(o.check_submit(&files(&o, "CAB")), Ok(vec![2, 0, 1]));
    // deny: CA, CAA, ABC, CAB_changed, CAB_other_run
    assert_eq!(o.check_submit(&files(&o, "CA")), Err(Deny::Missing));
    assert_eq!(o.check_submit(&files(&o, "CAA")), Err(Deny::Repeated));
    assert_eq!(o.check_submit(&files(&o, "ABC")), Err(Deny::OldOrder));
    let mut changed = files(&o, "CAB");
    if let Json::Obj(kv) = &mut changed { if let Json::Arr(a) = &mut kv[0].1 { a[0] = obj("src-0003", "three.png", 999); } }
    assert_eq!(o.check_submit(&changed), Err(Deny::Altered));
    let other = Json::obj(vec![("files", Json::Arr(vec![obj("src-9003", "three.png", 19), obj("src-9001", "one.png", 19), obj("src-9002", "one.png", 19)]))]);
    assert_eq!(o.check_submit(&other), Err(Deny::Foreign));
    // Shape: an extra key or a bare array is refused.
    let mut extra = files(&o, "CAB");
    if let Json::Obj(kv) = &mut extra { kv.push(("quality".into(), Json::Int(1))); }
    assert_eq!(o.check_submit(&extra), Err(Deny::Shape));
    assert_eq!(o.check_submit(files(&o, "CAB").get("files").unwrap()), Err(Deny::Shape));
    // Pages follow the approval: C, A, B.
    let p = plan(&o, &[2, 0, 1], &Limits::default()).unwrap();
    assert_eq!(encode_jcs(&p.to_json(&o)), r#"{"spans":[{"first":1,"last":1,"ref":"src-0003"},{"first":2,"last":2,"ref":"src-0001"},{"first":3,"last":3,"ref":"src-0002"}],"total":3}"#);
    let product = convert(&o, &[2, 0, 1], &sim(None, [1, 1, 1])).unwrap();
    let pv = verify(&product, &o, &[2, 0, 1], &digests(&[2, 0, 1]), Some(&p)).unwrap();
    assert_eq!(encode_jcs(&pv.to_json()), r#"{"pages":["src-0003#1","src-0001#1","src-0002#1"],"total":3}"#);
    // mailSubset B is a services rule (33); recorded here only as the vector's field.
    assert_eq!(encode_jcs(pdf.get("mailSubset").unwrap()), r#"["B"]"#);
}

#[test]
fn order_editor_only_produces_permutations() {
    let mut o = abc([Some(1); 3]);
    assert_eq!(o.answer(&refs("CA")), Err(Deny::Missing));
    assert_eq!(o.answer(&refs("CAA")), Err(Deny::Repeated));
    assert_eq!(o.answer(&parse(r#"["src-0003","src-0001","src-9"]"#, &ParseOptions::WIRE).unwrap()), Err(Deny::Foreign));
    assert_eq!(o.answer(&Json::Int(1)), Err(Deny::Shape));
    assert!(o.approved().is_none(), "a blocked arrangement approves nothing");
    // A later approval replaces the earlier one; only the last counts.
    o.answer(&refs("CAB")).unwrap();
    o.answer(&refs("BCA")).unwrap();
    assert_eq!(o.check_submit(&files(&o, "CAB")), Err(Deny::OldOrder));
    assert_eq!(o.check_submit(&files(&o, "BCA")), Ok(vec![1, 2, 0]));
}

#[test]
fn page_plans_spans_and_unknown_counts() {
    let o = abc([Some(2), Some(1), Some(3)]);
    let p = plan(&o, &[2, 0, 1], &Limits::default()).unwrap();
    assert_eq!(p.spans, vec![Span { occurrence: 2, first: 1, last: 3 }, Span { occurrence: 0, first: 4, last: 5 }, Span { occurrence: 1, first: 6, last: 6 }]);
    assert_eq!(p.total, 6);
    let product = convert(&o, &[2, 0, 1], &sim(None, [2, 1, 3])).unwrap();
    assert_eq!(verify(&product, &o, &[2, 0, 1], &digests(&[2, 0, 1]), Some(&p)).unwrap().total, 6);
    // The input says 2 pages for A but the product has 1: the plan check refuses it.
    let short = convert(&o, &[2, 0, 1], &sim(None, [1, 1, 3])).unwrap();
    assert_eq!(verify(&short, &o, &[2, 0, 1], &digests(&[2, 0, 1]), Some(&p)), Err(Code::ConversionFailed));
    // Unknown counts are named before conversion; verification still checks order and runs.
    let u = abc([None, Some(1), Some(1)]);
    assert_eq!(plan(&u, &[2, 0, 1], &Limits::default()), Err(PlanGap::Unknown(vec![0])));
    let pv = verify(&product, &u, &[2, 0, 1], &digests(&[2, 0, 1]), None).unwrap();
    assert_eq!(pv.spans[1], Span { occurrence: 0, first: 4, last: 5 });
    // Budgets: a zero-page input and an over-budget total.
    assert_eq!(plan(&abc([Some(0), Some(1), Some(1)]), &[0, 1, 2], &Limits::default()), Err(PlanGap::Empty(0)));
    assert_eq!(plan(&abc([Some(300), Some(300), Some(1)]), &[0, 1, 2], &Limits::default()), Err(PlanGap::TooMany));
    assert_eq!(convert(&o, &[0, 1, 2], &sim(None, [300, 300, 1])), Err(Code::LimitExceeded));
}

#[test]
fn verification_catches_every_fault() {
    let o = abc([Some(2), Some(1), Some(1)]);
    let seq = [2, 0, 1];
    let p = plan(&o, &seq, &Limits::default()).unwrap();
    for f in [Fault::DropLastPage, Fault::SwapFirstTwo, Fault::ForeignPage, Fault::ExtraPage] {
        let product = convert(&o, &seq, &sim(Some(f), [2, 1, 1])).unwrap();
        assert_eq!(verify(&product, &o, &seq, &digests(&seq), Some(&p)), Err(Code::ConversionFailed), "{f:?} with plan");
        assert_eq!(verify(&product, &o, &seq, &digests(&seq), None), Err(Code::ConversionFailed), "{f:?} without plan");
    }
    assert_eq!(convert(&o, &seq, &sim(Some(Fault::FailMidway), [2, 1, 1])), Err(Code::ConversionFailed), "no partial product");
    // A source replaced after locking: its pages no longer carry the locked digest.
    let product = convert(&o, &seq, &sim(None, [2, 1, 1])).unwrap();
    let mut now = digests(&seq);
    now[1] = sha256_hex(b"replaced");
    assert_eq!(verify(&product, &o, &seq, &now, Some(&p)), Err(Code::ConversionFailed));
    // Anything that is not the readable manifest cannot be verified here and is refused.
    assert_eq!(verify(b"%PDF-1.7\n...", &o, &seq, &digests(&seq), Some(&p)), Err(Code::ConversionFailed));
    assert_eq!(verify(&[0xff, 0xfe], &o, &seq, &digests(&seq), Some(&p)), Err(Code::ConversionFailed));
}

#[test]
fn simulation_never_counts_as_format_support() {
    let s = sim(None, [1, 1, 1]);
    assert!(s.simulated() && !s.approved());
    assert!(published_formats(&[&s]).is_empty(), "no format is published from a simulation");
    assert!(published_formats(&[]).is_empty());
    let d = derived_object("file-0001", b"x", true);
    assert_eq!(d.get("mime").and_then(Json::as_str), Some("text/x-vpaste-simulated-pdf"));
    assert_ne!(d.get("name").and_then(Json::as_str), Some("document.pdf"));
}
