//! Work order 32 end to end: the K5 example.pdf on both engines through the shared core,
//! with the document adapter's order lock, page plan and independent verification, and C5
//! save arbitration writing into a throwaway folder. The converter is a simulation: its
//! product is a page manifest, typed as such, and no format is published from it.
//! V4 pdf-order (CAB passes; CA, CAA, ABC, changed and other-run refused), source
//! replacement before conversion and in the save dialog, unknown page counts, converter
//! faults, a missing converter, forged scripts and simulation alignment.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn pdf_package() -> String {
    k5_samples(&design_dir()).into_iter().find(|s| s.contains("\"id\":\"example.pdf\"")).expect("example.pdf sample")
}
/// The same manifest as example.pdf with the body swapped in.
fn pdf_variant(body: &str) -> String {
    let m = r#"{"id":"example.pdfvariant","name":"合成变体","description":"调整所选文件的顺序，另存一个新文件","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["files"],"output":"saveFile","permissions":[{"op":"ui"},{"op":"document.toPdf"}],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n{body}\n}}\n")
}
fn run(pkg: &str, case: &Case) -> Outcome { on_both_engines(pkg, case, "32") }
fn kinds(o: &Outcome) -> Vec<String> {
    o.frames.iter().map(|f| {
        let b = j(&f.body);
        let k = b.get("kind").and_then(Json::as_str).unwrap().to_string();
        match b.get("op").and_then(Json::as_str) { Some(op) => format!("{}:{k}:{op}", f.from), None => format!("{}:{k}", f.from) }
    }).collect()
}
fn statuses(o: &Outcome, name: &str) -> Vec<&'static str> { o.stages.iter().filter(|s| s.stage == name).map(|s| s.status).collect() }
fn detail<'a>(o: &'a Outcome, name: &str, status: &str) -> &'a Json { &o.stages.iter().find(|s| s.stage == name && s.status == status).unwrap().detail }
fn converted(o: &Outcome) -> bool { o.tape.iter().any(|t| t.get("op").and_then(Json::as_str) == Some("toPdf")) }

/// V4 pdf-order input: A and B are both one.png (different content), C is three.png.
fn abc(pages: [Option<u32>; 3], actual: [u32; 3]) -> Vec<CaseFile> {
    [("A", "one.png"), ("B", "one.png"), ("C", "three.png")].iter().enumerate().map(|(i, (l, n))| CaseFile {
        name: n.to_string(), mime: "image/png".into(), bytes: format!("png-bytes-of-{l}").into_bytes(), pages: pages[i], actual: actual[i] }).collect()
}
fn order(s: &str) -> Answer { Answer::Submit(Json::Arr(s.chars().map(|c| Json::str(source_ref((c as u8 - b'A') as usize))).collect())) }
fn case(name: &str, answers: Vec<Answer>) -> Case { let mut c = Case::files(name, abc([Some(1); 3], [1; 3])); c.answers = answers; c }
fn manifest_order(o: &Outcome) -> Vec<String> {
    String::from_utf8(o.saved[0].bytes.clone()).unwrap().lines().skip(2).map(|l| l.split(' ').nth(3).unwrap().to_string()).collect()
}

#[test]
fn k5_example_pdf_saves_one_verified_product_in_cab_order() {
    let o = run(&pdf_package(), &case("pdf-k5", vec![order("CAB")]));
    assert_eq!((o.end.as_str(), o.delivery, o.files), ("OK", "saved", Some(1)));
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call:ui.order", "H:reply", "J:call:document.toPdf", "H:reply", "J:result", "H:finish"]);
    // The script saw names, types, sizes and opaque references only, in input order.
    let start = o.frames.iter().find(|f| f.body.contains("\"kind\":\"start\"")).unwrap();
    assert!(start.body.contains(r#""input":{"files":[{"mime":"image/png","name":"one.png","ref":"src-0001","size":14},{"mime":"image/png","name":"one.png","ref":"src-0002","size":14},{"mime":"image/png","name":"three.png","ref":"src-0003","size":14}],"kind":"files"}"#));
    assert!(!start.body.contains("sha256") && !start.body.contains("png-bytes"));
    // The reply to ui.order is the same objects rearranged: C, A, B.
    let reply = &o.frames.iter().filter(|f| f.from == 'H' && f.body.contains("\"kind\":\"reply\"")).next().unwrap().body;
    let refs: Vec<&str> = ["src-0003", "src-0001", "src-0002"].to_vec();
    let at: Vec<usize> = refs.iter().map(|r| reply.find(r).unwrap()).collect();
    assert!(at[0] < at[1] && at[1] < at[2], "reply order C,A,B: {reply}");
    // Pages planned from the input and verified on the product, before any delivery.
    assert_eq!(encode_jcs(detail(&o, "pages", "planned")), r#"{"spans":[{"first":1,"last":1,"ref":"src-0003"},{"first":2,"last":2,"ref":"src-0001"},{"first":3,"last":3,"ref":"src-0002"}],"total":3}"#);
    assert_eq!(encode_jcs(detail(&o, "pdf", "verified").get("preview").unwrap()), r#"{"pages":["src-0003#1","src-0001#1","src-0002#1"],"total":3}"#);
    // The default real run converts with the test-only stand-in (F-03): it takes the real
    // path, yet no library is chosen (G-32-1), so nothing claims format support.
    assert_eq!(detail(&o, "pdf", "accepted").get("converter").and_then(Json::as_str), Some("stand-in"));
    assert_eq!(detail(&o, "pdf", "accepted").get("formatSupport"), Some(&Json::Bool(false)), "no library chosen, no format support");
    // One file written, under the user's name, holding the pages in C, A, B order.
    assert_eq!(o.saved.len(), 1);
    assert_eq!(o.saved[0].name, "合并.pdf");
    assert_eq!(manifest_order(&o), ["0", "1", "2"], "submission positions in order");
    let body = String::from_utf8(o.saved[0].bytes.clone()).unwrap();
    assert!(body.starts_with("%VPASTE-SIMULATED-PDF 1\npages 3\n"), "the product says what it is");
    let src_digest = |l: &str| cs_contract::sha256_hex(format!("png-bytes-of-{l}").as_bytes());
    let digests: Vec<&str> = body.lines().skip(2).map(|l| l.rsplit(' ').next().unwrap()).collect();
    assert_eq!(digests, [src_digest("C"), src_digest("A"), src_digest("B")]);
    // On the real path the derived File is typed as a PDF; the bytes above still say they are
    // the stand-in's. A simulation run types it as a simulation (see the alignment test).
    assert_eq!(detail(&o, "pdf", "verified").get("file").unwrap().get("mime").and_then(Json::as_str), Some("application/pdf"));
    // Counts: one read, one start, the files kept once, no host prompt, nothing written back.
    assert_eq!(encode_jcs(&o.counts_json()), "[1,1,1,0,0,0,0]");
    assert_eq!((o.clipboard.epoch, o.clipboard.text.as_str()), (17, "old"));
}

#[test]
fn v4_pdf_order_denials_through_the_script() {
    let v = find(&load_vectors(&design_dir()).boundaries, "pdf-order").clone();
    assert_eq!(encode_jcs(v.get("deny").unwrap()), r#"["CA","CAA","ABC","CAB_changed","CAB_other_run"]"#);
    let pre = "  const f = await ctx.ui.order(ctx.input.files);\n  const [a, b, c] = ctx.input.files;";
    let ret = "  return { type: \"file\", file, suggestedName: \"合并.pdf\" };";
    let denials = [
        ("CA", "[f[0], f[1]]", "Missing"),
        ("CAA", "[f[0], f[1], f[1]]", "Repeated"),
        ("ABC", "[a, b, c]", "OldOrder"),
        ("CAB_changed", "[{ ...f[0], size: 99 }, f[1], f[2]]", "Altered"),
        ("CAB_other_run", "[{ ref: \"src-9003\", name: \"three.png\", size: 14, mime: \"image/png\" }, { ref: \"src-9001\", name: \"one.png\", size: 14, mime: \"image/png\" }, { ref: \"src-9002\", name: \"one.png\", size: 14, mime: \"image/png\" }]", "Foreign"),
    ];
    for (id, list, deny) in denials {
        let pkg = pdf_variant(&format!("{pre}\n  const file = await ctx.document.toPdf({{ files: {list} }});\n{ret}"));
        let o = run(&pkg, &case(&format!("deny-{id}"), vec![order("CAB")]));
        assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.delivery, o.saved.len()), ("ARG_INVALID", "call", "none", 0), "{id}");
        assert_eq!(detail(&o, "pdf", "refused").get("deny").and_then(Json::as_str), Some(deny), "{id}");
        assert!(!converted(&o), "{id}: the converter is never reached");
    }
    // Extra arguments (a command line, a path) are refused the same way.
    let pkg = pdf_variant(&format!("{pre}\n  const file = await ctx.document.toPdf({{ files: f, args: \"--macro\" }});\n{ret}"));
    let o = run(&pkg, &case("deny-extra-arg", vec![order("CAB")]));
    assert_eq!((o.end.as_str(), converted(&o)), ("ARG_INVALID", false));
    // Without any ui.order the order shown before start is the one accepted: A, B, C.
    let pkg = pdf_variant(&format!("  const file = await ctx.document.toPdf({{ files: ctx.input.files }});\n{ret}"));
    let o = run(&pkg, &case("unordered-abc", vec![]));
    assert_eq!((o.end.as_str(), o.files), ("OK", Some(1)));
    assert_eq!(encode_jcs(detail(&o, "pdf", "verified").get("preview").unwrap()), r#"{"pages":["src-0001#1","src-0002#1","src-0003#1"],"total":3}"#);
    // ui.order only takes this run's own list as shown.
    let pkg = pdf_variant(&format!("  const f = await ctx.ui.order([ctx.input.files[2], ctx.input.files[0], ctx.input.files[1]]);\n  const file = await ctx.document.toPdf({{ files: f }});\n{ret}"));
    let o = run(&pkg, &case("order-forged", vec![]));
    assert_eq!((o.end.as_str(), statuses(&o, "order").as_slice()), ("ARG_INVALID", &["refused"][..]));
}

#[test]
fn the_order_editor_blocks_non_permutations_and_keeps_the_last_approval() {
    // A missing or repeated arrangement cannot be confirmed; the form stays until it is.
    let o = run(&pdf_package(), &case("order-blocked", vec![order("CA"), order("CAA"), order("CAB")]));
    assert_eq!(statuses(&o, "order"), ["shown", "blocked", "blocked", "answered"]);
    assert_eq!((o.end.as_str(), o.files), ("OK", Some(1)));
    // Cancel in the order editor: no conversion, no file.
    let o = run(&pdf_package(), &case("order-cancel", vec![Answer::Cancel]));
    assert_eq!((o.end.as_str(), o.delivery, o.saved.len(), converted(&o)), ("CANCELLED", "none", 0, false));
    assert_eq!(kinds(&o), ["H:hello", "J:ready", "H:start", "J:call:ui.order", "H:finish"]);
    // Ordered twice: only the last approval is accepted.
    let body = "  await ctx.ui.order(ctx.input.files);\n  const f = await ctx.ui.order(ctx.input.files);\n  const file = await ctx.document.toPdf({ files: f });\n  return { type: \"file\", file, suggestedName: \"合并.pdf\" };";
    let o = run(&pdf_variant(body), &case("order-twice", vec![order("CAB"), order("BCA")]));
    assert_eq!(encode_jcs(detail(&o, "pdf", "verified").get("preview").unwrap()), r#"{"pages":["src-0002#1","src-0003#1","src-0001#1"],"total":3}"#);
    let body = "  const f = await ctx.ui.order(ctx.input.files);\n  await ctx.ui.order(ctx.input.files);\n  const file = await ctx.document.toPdf({ files: f });\n  return { type: \"file\", file, suggestedName: \"合并.pdf\" };";
    let o = run(&pdf_variant(body), &case("order-stale", vec![order("CAB"), order("BCA")]));
    assert_eq!((o.end.as_str(), detail(&o, "pdf", "refused").get("deny").and_then(Json::as_str)), ("ARG_INVALID", Some("OldOrder")));
}

#[test]
fn a_replaced_source_stops_conversion_or_the_save() {
    // Same name, different content, after the order and before conversion.
    let mut c = case("replace-before-pdf", vec![order("CAB")]);
    c.replace = Some(Replace { at: ReplaceAt::BeforePdf, index: 0 });
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.delivery, o.saved.len(), converted(&o)), ("INPUT_CHANGED", "call", "none", 0, false));
    // Replaced while the save dialog is open: the recheck stops the handover (C5 save-changed).
    let mut c = case("replace-in-dialog", vec![order("CAB")]);
    c.replace = Some(Replace { at: ReplaceAt::InSaveDialog, index: 2 });
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.delivery, o.files, o.saved.len()), ("INPUT_CHANGED", "deliver", "none", Some(0), 0));
    // Save dialog cancelled: the product stays pickable, nothing written.
    let mut c = case("pdf-save-cancel", vec![order("CAB")]);
    c.save = SaveChoice::Cancel;
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.delivery, o.files, o.saved.len()), ("CANCELLED", "panel", Some(0), 0));
}

#[test]
fn unknown_page_counts_are_told_first() {
    let mut c = Case::files("pages-unknown", abc([Some(1), None, Some(1)], [1, 3, 1]));
    c.answers = vec![order("CAB"), Answer::Submit(Json::Bool(true))];
    let o = run(&pdf_package(), &c);
    assert_eq!(statuses(&o, "pages"), ["unknown", "accepted"]);
    assert_eq!(encode_jcs(detail(&o, "pages", "unknown")), r#"["src-0002"]"#);
    assert_eq!((o.end.as_str(), o.files, encode_jcs(&o.counts_json()).as_str()), ("OK", Some(1), "[1,1,1,1,0,0,0]"), "the notice is a host prompt");
    assert_eq!(encode_jcs(detail(&o, "pdf", "verified").get("preview").unwrap()), r#"{"pages":["src-0003#1","src-0001#1","src-0002#1","src-0002#2","src-0002#3"],"total":5}"#);
    let mut c = Case::files("pages-unknown-declined", abc([Some(1), None, Some(1)], [1, 3, 1]));
    c.answers = vec![order("CAB"), Answer::Cancel];
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.saved.len(), converted(&o)), ("CANCELLED", "call", 0, false));
    // Known counts that disagree with the product: verification refuses, nothing delivered.
    let mut c = Case::files("pages-disagree", abc([Some(2), Some(1), Some(1)], [1, 1, 1]));
    c.answers = vec![order("CAB")];
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.saved.len()), ("CONVERSION_FAILED", "call", 0));
    // Over the page budget: refused before converting.
    let mut c = Case::files("pages-budget", abc([Some(300), Some(300), Some(1)], [300, 300, 1]));
    c.answers = vec![order("CAB")];
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), converted(&o)), ("LIMIT_EXCEEDED", false));
}

#[test]
fn converter_faults_and_a_missing_converter_deliver_nothing() {
    use cs_document::Fault::*;
    for f in [DropLastPage, SwapFirstTwo, ForeignPage, ExtraPage, FailMidway] {
        let mut c = case(&format!("fault-{f:?}"), vec![order("CAB")]);
        c.converter = ConverterChoice::StandIn(Some(f));
        let o = run(&pdf_package(), &c);
        assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.delivery, o.saved.len()), ("CONVERSION_FAILED", "call", "none", 0), "{f:?}");
        assert!(statuses(&o, "pdf").contains(&"refused") && !statuses(&o, "pdf").contains(&"verified"), "{f:?}");
    }
    // No registered converter: nothing is published and the call is refused.
    let mut c = case("no-converter", vec![order("CAB")]);
    c.converter = ConverterChoice::None;
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.saved.len(), converted(&o)), ("CAPABILITY_MISSING", 0, false));
    let s = cs_document::Simulated { fault: None, pages_of: vec![] };
    assert!(cs_document::published_formats(&[&s]).is_empty());
}

#[test]
fn only_the_derived_product_may_be_saved() {
    let pre = "  const f = await ctx.ui.order(ctx.input.files);\n  const file = await ctx.document.toPdf({ files: f });";
    for (name, ret) in [
        ("return-original", "{ type: \"file\", file: f[0], suggestedName: \"one.png\" }"),
        ("forged-file", "{ type: \"file\", file: { ...file, ref: \"file-0002\" }, suggestedName: \"合并.pdf\" }"),
        ("bad-name", "{ type: \"file\", file, suggestedName: \"../合并.pdf\" }"),
    ] {
        let o = run(&pdf_variant(&format!("{pre}\n  return {ret};")), &case(name, vec![order("CAB")]));
        assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.saved.len()), ("RESULT_INVALID", "deliver", 0), "{name}");
    }
}

#[test]
fn simulation_writes_nothing_and_aligns() {
    let real = run(&pdf_package(), &case("pdf-real", vec![order("CAB")]));
    let mut s = case("pdf-sim", vec![order("CAB")]);
    s.mode = RunMode::Simulation;
    let sim = run(&pdf_package(), &s);
    assert_eq!((sim.end.as_str(), sim.delivery, sim.files, sim.saved.len()), ("OK", "panel", Some(0), 0));
    align(&real, &sim).unwrap();
    assert_eq!(detail(&sim, "pdf", "verified").get("file").unwrap().get("mime").and_then(Json::as_str), Some("text/x-vpaste-simulated-pdf"));
    assert_eq!(detail(&sim, "pdf", "accepted").get("converter").and_then(Json::as_str), Some("simulated"));
}

#[test]
fn temporary_files_run_keeps_nothing_and_saves_on_choice() {
    let mut c = case("pdf-once", vec![order("CAB")]);
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.files, encode_jcs(&o.counts_json()).as_str()), ("OK", Some(1), "[1,1,0,0,0,0,0]"));
}

/// V3 "files-repeat": CAA (a file repeated) is refused in the call phase before any
/// conversion, nothing is saved. The trace starts from a history card; the lab has no
/// history record for a multi-file selection yet (gap G-PR-2), so this runs from the
/// external selection and checks everything except the origin.
#[test]
fn v3_files_repeat() {
    let t = find(&load_vectors(&design_dir()).traces, "files-repeat").clone();
    let ev: Vec<&str> = t.get("events").unwrap().as_arr().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
    assert_eq!(ev, ["read", "start", "order:CAB", "inject:pdf:CAA"]);
    let pre = "  const f = await ctx.ui.order(ctx.input.files);";
    let pkg = pdf_variant(&format!("{pre}\n  const file = await ctx.document.toPdf({{ files: [f[0], f[1], f[1]] }});\n  return {{ type: \"file\", file, suggestedName: \"合并.pdf\" }};"));
    let o = run(&pkg, &case("files-repeat", vec![order("CAB")]));
    let exp = t.get("expect").unwrap();
    // Every column but `saved` matches; the selection is stored once (saved 1) where the
    // trace's history card is already stored (saved 0).
    let mut want = exp.get("counts").unwrap().as_arr().unwrap().to_vec();
    assert_eq!(want[2], Json::Int(0));
    want[2] = Json::Int(1);
    assert_eq!(o.counts_json(), Json::Arr(want));
    assert_eq!((o.end.as_str(), o.delivery), (exp.get("end").and_then(Json::as_str).unwrap(), exp.get("delivery").and_then(Json::as_str).unwrap()));
    assert_eq!(encode_jcs(&Json::Arr(o.effects.iter().map(|e| Json::str(e)).collect())), encode_jcs(exp.get("effects").unwrap()));
    assert!(!converted(&o) && o.saved.is_empty());
}

/// V4 "output-scope", the pdf row: an ordinary run saves through the dialog and writes
/// nothing automatically. Origin as in v3_files_repeat (G-PR-2).
#[test]
fn v4_output_scope_pdf_row() {
    let v = find(&load_vectors(&design_dir()).boundaries, "output-scope").clone();
    let row = v.get("cases").unwrap().as_arr().unwrap().iter().find(|c| c.get("sample").and_then(Json::as_str) == Some("example.pdf")).unwrap().clone();
    assert_eq!(row.get("mode").and_then(Json::as_str), Some("ordinary"));
    let o = run(&pdf_package(), &case("pdf-output-scope", vec![order("CAB")]));
    assert_eq!(o.delivery, row.get("delivery").and_then(Json::as_str).unwrap());
    assert_eq!(o.counts[6].map(i64::from), row.get("automaticWrites").and_then(Json::as_int));
}

/// Review P2-D6 F-03: with only the simulator registered, a real run is refused before
/// anything is converted or saved (cs_document::pick); the same case as a simulation runs on
/// the simulator. Real-mode coverage elsewhere uses the test-only stand-in, named so in stages.
#[test]
fn a_real_run_never_uses_the_simulated_converter() {
    let mut c = case("sim-only-real", vec![order("CAB")]);
    c.converter = ConverterChoice::Simulated(None);
    let o = run(&pdf_package(), &c);
    assert_eq!((o.end.as_str(), o.error.unwrap().phase.as_str(), o.delivery, o.saved.len(), converted(&o)), ("CAPABILITY_MISSING", "call", "none", 0, false));
    let mut s = case("sim-only-sim", vec![order("CAB")]);
    s.converter = ConverterChoice::Simulated(None);
    s.mode = RunMode::Simulation;
    let o = run(&pdf_package(), &s);
    assert_eq!((o.end.as_str(), o.saved.len()), ("OK", 0));
    assert_eq!(detail(&o, "pdf", "accepted").get("converter").and_then(Json::as_str), Some("simulated"));
    let real = run(&pdf_package(), &case("stand-in-real", vec![order("CAB")]));
    assert_eq!(detail(&real, "pdf", "accepted").get("converter").and_then(Json::as_str), Some("stand-in"));
}

/// Review F-02: the user taking longer than runMs to answer ui.order does not time the run
/// out when it resumes. J counts only the script's own running time; the host ledger pauses
/// runMs while the user decision is queued (Q2/C5). Without the fix J interrupts at once and
/// the host records TIMEOUT.
#[test]
fn a_slow_user_answer_does_not_time_the_script_out() {
    let body = "  const f = await ctx.ui.order(ctx.input.files);\n  let n = 0; for (let i = 0; i < 200000; i++) n += i;\n  const file = await ctx.document.toPdf({ files: f });\n  return { type: \"file\", file, suggestedName: \"合并.pdf\" };";
    let mut c = case("slow-user", vec![order("CAB")]);
    c.run_ms = 300;
    c.user_wait_ms = 450;
    let o = run(&pdf_variant(body), &c);
    assert_eq!((o.end.as_str(), o.delivery, o.files), ("OK", "saved", Some(1)), "{:?}", o.error);
    assert_eq!(manifest_order(&o), ["0", "1", "2"]);
}
