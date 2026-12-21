//! P12-05: where a large result's time goes in the default engine. Locates the cost of a
//! 1 MB result in the trusted prelude's transfer check (one interpreted loop per UTF-16 unit),
//! not in reading the input, the script's own work or the JSON parse on the Rust side.
//! Ignored timing runs: cargo test --release -p cs-engine --test transfer_cost -- --ignored --nocapture
//! The ordinary test checks the transfer rules the faster check must keep.
#![cfg(feature = "quickjs")]
use cs_contract::json::Json;
use cs_engine::{quickjs::QuickJs, Limits, Runner};
use std::time::Instant;
fn body(inner: &str) -> String { format!("async function run(ctx) {{\n{inner}\n}}\n") }
fn input(s: &str) -> Json { Json::obj(vec![("kind", Json::str("text")), ("text", Json::str(s))]) }
fn empty() -> Json { Json::obj(Vec::<(&str, Json)>::new()) }
#[test]
#[ignore]
fn where_time_goes() {
    let big = format!("  {}  ", "a".repeat(1_000_000));
    let big_cjk = format!("  {}  ", "文".repeat(333_333));
    for (name, inp) in [("ascii 1MB", &big), ("cjk 1MB", &big_cjk), ("16B", &"  short text  ".to_string())] {
        for (what, b) in [("return-const", "  return { type: \"text\", text: \"x\" };"),
                          ("read-length", "  return { type: \"text\", text: String(ctx.input.text.length) };"),
                          ("return-input", "  return { type: \"text\", text: ctx.input.text };"),
                          ("trim-length", "  return { type: \"text\", text: String(ctx.input.text.trim().length) };"),
                          ("trim", "  return { type: \"text\", text: ctx.input.text.trim() };")] {
            let mut t = vec![];
            for _ in 0..7 { let a = Instant::now(); let _ = Runner::new(QuickJs::new(Limits::default()), 20_000).start(&body(b), &input(inp), &empty(), "windows", &[]); t.push(a.elapsed().as_micros()); }
            t.sort(); println!("{name}\t{what}\t{}", t[3]);
        }
    }
}
#[test]
#[ignore]
fn parse_cost() {
    for (name, s) in [("ascii", "a".repeat(1_000_000)), ("cjk", "文".repeat(333_333))] {
        let txt = cs_contract::json::encode_jcs(&Json::obj(vec![("text", Json::str(&s))]));
        let a = Instant::now(); let j = cs_contract::json::parse(&txt, &cs_contract::json::ParseOptions::WIRE); let p = a.elapsed().as_micros();
        let a = Instant::now(); let back = j.as_ref().map(cs_contract::json::encode_jcs); let w = a.elapsed().as_micros();
        println!("{name}\tparse\t{p}\twrite\t{w}\t{}", back.map(|b| b.len()).unwrap_or(0));
    }
}

/// The transfer check refuses exactly the strings with an unpaired surrogate, wherever it is,
/// and passes every well-formed string unchanged (P12-05 replaced the per-unit loop).
#[test]
fn transfer_refuses_exactly_the_unpaired_surrogates() {
    let run = |lit: &str| Runner::new(QuickJs::new(Limits::default()), 2000)
        .start(&body(&format!("  return {{ type: \"text\", text: {lit} }};")), &input(" a "), &empty(), "windows", &[]);
    let refused = |lit: &str| matches!(run(lit).as_slice(), [cs_engine::Step::Fail(..)]);
    for bad in ["\"\\uD800\"", "\"a\\uD800\"", "\"\\uDC00a\"", "\"\\uD800\\uD800\\uDC00\"", "\"\\uD83D\\uDE00\\uDE00\"", "\"x\".repeat(1000) + \"\\uDBFF\""] {
        assert!(refused(bad), "{bad} must be refused: {:?}", run(bad));
    }
    for (good, want) in [("\"\\uD83D\\uDE00\"", "😀"), ("\"文字\"", "文字"), ("\"\"", ""), ("\"\\u0000\\n\\\"\"", "\u{0}\n\"")] {
        assert_eq!(run(good), vec![cs_engine::Step::Result(Json::obj(vec![("text", Json::str(want)), ("type", Json::str("text"))]))], "{good}");
    }
    // A script cannot switch the check off by replacing the method after the prelude ran.
    let r = Runner::new(QuickJs::new(Limits::default()), 2000).start(&body("  try { String.prototype.isWellFormed = () => true; } catch (e) {}\n  return { type: \"text\", text: \"\\uD800\" };"), &input(" a "), &empty(), "windows", &[]);
    assert!(matches!(r.as_slice(), [cs_engine::Step::Fail(..)]), "{r:?}");
}
