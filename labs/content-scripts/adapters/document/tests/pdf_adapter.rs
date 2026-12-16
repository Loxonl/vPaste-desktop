//! Phase 2 D4: the internal adaptation point for a future PDF library (decision P2-3: the
//! public call stays `ctx.document.toPdf({files})`, returning one PDF File; no options).
//! Uses a candidate stand-in converter and reader; no PDF library is linked (G-32-1 待选库).

use cs_contract::errors::Code;
use cs_contract::json::Json;
use cs_contract::sha256_hex;
use cs_document::*;

fn bytes(label: &str) -> Vec<u8> { format!("png-bytes-of-{label}").into_bytes() }
fn order() -> Order {
    Order::new(["A", "B", "C"].iter().enumerate().map(|(i, l)| Occurrence {
        object: Json::obj(vec![("mime", Json::str("image/png")), ("name", Json::str("same.png")), ("ref", Json::str(format!("src-000{}", i + 1))), ("size", Json::Int(1))]),
        digest: sha256_hex(&bytes(l)), pages: Some(1) }).collect())
}

/// A stand-in for an approved real converter: emits its own per-page provenance format.
struct Candidate { approved: bool }
impl Converter for Candidate {
    fn id(&self) -> &'static str { "candidate" }
    fn approved(&self) -> bool { self.approved }
    fn formats(&self) -> &'static [&'static str] { &["image/png", "image/jpeg"] }
    fn simulated(&self) -> bool { false }
    fn convert(&self, sources: &[SourceBytes<'_>], _lim: &Limits) -> Result<Vec<u8>, Code> {
        let mut out = b"%PDF-candidate\n".to_vec();
        for (i, s) in sources.iter().enumerate() { out.extend(format!("{i} {}\n", sha256_hex(s.bytes)).into_bytes()); }
        Ok(out)
    }
}
struct CandidateReader;
impl ProductReader for CandidateReader {
    fn id(&self) -> &'static str { "candidate-reader" }
    fn reads(&self, c: &str) -> bool { c == "candidate" }
    fn pages(&self, p: &[u8]) -> Result<Vec<PageOrigin>, Code> {
        let t = std::str::from_utf8(p).map_err(|_| Code::ConversionFailed)?;
        let mut l = t.lines();
        if l.next() != Some("%PDF-candidate") { return Err(Code::ConversionFailed); }
        l.map(|x| { let (i, d) = x.split_once(' ').ok_or(Code::ConversionFailed)?; Ok(PageOrigin { source: i.parse().map_err(|_| Code::ConversionFailed)?, part: 1, of: 1, digest: d.into() }) }).collect()
    }
}

fn run(c: &dyn Converter, r: &dyn ProductReader, o: &Order, seq: &[usize]) -> Result<Preview, Code> {
    let b: Vec<Vec<u8>> = seq.iter().map(|&i| bytes(["A", "B", "C"][i])).collect();
    let s: Vec<SourceBytes> = b.iter().map(|x| SourceBytes { bytes: x, mime: "image/png" }).collect();
    let product = c.convert(&s, &Limits::default())?;
    let now: Vec<String> = b.iter().map(|x| sha256_hex(x)).collect();
    verify_with(r, &product, o, seq, &now, None)
}

#[test]
fn a_real_library_plugs_in_behind_the_same_rules() {
    let o = order();
    // Approved C, A, B, with a repeat of A: order and duplicates are kept.
    let seq = [2, 0, 1, 0];
    let p = run(&Candidate { approved: true }, &CandidateReader, &o, &seq).unwrap();
    assert_eq!(p.pages.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(), vec!["src-0003", "src-0001", "src-0002", "src-0001"]);
    assert_eq!(p.total, 4);
}

#[test]
fn the_reader_rules_do_not_depend_on_the_format() {
    let o = order();
    let seq = [2, 0, 1];
    // A converter that reorders or drops a page is caught by the same checks.
    struct Bad;
    impl Converter for Bad {
        fn id(&self) -> &'static str { "candidate" }
        fn approved(&self) -> bool { true }
        fn formats(&self) -> &'static [&'static str] { &["image/png"] }
        fn simulated(&self) -> bool { false }
        fn convert(&self, s: &[SourceBytes<'_>], _l: &Limits) -> Result<Vec<u8>, Code> {
            Ok(format!("%PDF-candidate\n1 {}\n0 {}\n", sha256_hex(s[1].bytes), sha256_hex(s[0].bytes)).into_bytes())
        }
    }
    assert_eq!(run(&Bad, &CandidateReader, &o, &seq), Err(Code::ConversionFailed));
}

#[test]
fn only_an_approved_converter_with_a_reader_is_real_support() {
    let sim = Simulated { fault: None, pages_of: vec![] };
    let unapproved = Candidate { approved: false };
    let approved = Candidate { approved: true };
    let readers: [&dyn ProductReader; 2] = [&SimulatedReader, &CandidateReader];
    // Today: only the simulation exists. A real run has no converter (CAPABILITY_MISSING).
    assert!(pick(&[&sim], &readers, false).is_none());
    assert_eq!(pick(&[&sim], &readers, true).map(|(c, r)| (c.id(), r.id())), Some(("simulated", "simulated-reader")));
    // An unregistered library publishes nothing and is never used.
    assert!(pick(&[&sim, &unapproved], &readers, false).is_none());
    assert!(published_formats(&[&sim, &unapproved]).is_empty());
    // Approved but no independent reader: still no delivery.
    assert!(pick(&[&approved], &[&SimulatedReader], false).is_none());
    // Approved with a reader: used for real runs; a simulation still uses the simulation.
    assert_eq!(pick(&[&sim, &approved], &readers, false).map(|(c, _)| c.id()), Some("candidate"));
    assert_eq!(pick(&[&sim, &approved], &readers, true).map(|(c, _)| c.id()), Some("simulated"));
    assert_eq!(published_formats(&[&sim, &approved]), vec!["image/jpeg", "image/png"]);
}

#[test]
fn the_simulation_reader_reads_nothing_else() {
    assert_eq!(SimulatedReader.pages(b"%PDF-1.7\n"), Err(Code::ConversionFailed));
    assert_eq!(CandidateReader.pages(b"%VPASTE-SIMULATED-PDF 1\npages 0\n"), Err(Code::ConversionFailed));
    let d = derived_object("file-0001", b"%PDF-candidate\n", false);
    assert_eq!((d.get("mime").and_then(Json::as_str), d.get("name").and_then(Json::as_str)), (Some("application/pdf"), Some("document.pdf")));
}
