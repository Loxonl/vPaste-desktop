//! P23-03: text to text through example.jsonfmt, on both engines plus replay. Numbers keep the
//! exact characters the user wrote (no conversion to binary floating point), including the
//! ones a parser would silently change; anything that is not strict JSON is refused with a
//! place and the original untouched. wire 1 is not changed: the script only re-lays out text.
use cs_examples_text::*;
use cs_harness::*;

fn rows(input: &str) -> Vec<(String, String)> {
    // One case name per input: on_engines keeps each case in its own folder.
    let name = format!("p23-json-{}", cs_contract::sha256_hex(input.as_bytes()).get(..12).unwrap().to_string());
    let o = on_both_engines(&package("example.jsonfmt"), &Case::new(&name, input), "80");
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("OK", "panel", "old"), "{input}: {:?}", o.error);
    o.items.iter().map(|i| (i.label.clone(), i.text.clone())).collect()
}

#[test]
fn p23_numbers_keep_their_literal_or_are_refused() {
    // Each literal is one a JSON.parse round trip would change.
    for lit in ["9007199254740993", "-9223372036854775809", "0.1000000000000000055511151231257827", "1e400", "-1E-400",
                "-0.0", "1.0", "2.50", "1E+2", "123456789012345678901234567890.000000000000000000001"] {
        let r = rows(&format!("[{lit}]"));
        assert_eq!(r[0], ("整理结果".to_string(), format!("[\n  {lit}\n]")), "{lit} kept as written");
    }
    // The long or very precise ones are named in a note, so the user knows nothing was rounded.
    let r = rows("[9007199254740993]");
    assert!(r.iter().any(|(_, t)| t.contains("9007199254740993")), "{r:?}");
    // Not strict JSON: refused with a place, never "fixed".
    for (bad, at) in [("[+1]", "第 1 行第 2 列"), ("[.5]", "第 1 行第 2 列"), ("[1.]", "第 1 行第 2 列"), ("[0x10]", "第 1 行第 2 列"),
                      ("[Infinity]", "第 1 行第 2 列"), ("[1e]", "第 1 行第 2 列"), ("[-]", "第 1 行第 2 列")] {
        let r = rows(bad);
        assert_eq!(r.len(), 1, "{bad}: {r:?}");
        assert_eq!(r[0].0, "无法整理", "{bad}");
        assert!(r[0].1.starts_with(at) && r[0].1.ends_with("原文未改动。"), "{bad}: {}", r[0].1);
    }
}

#[test]
fn p23_repeated_keys_and_order_survive_a_second_pass() {
    let input = r#"{"b":1,"a":2,"b":3,"嵌套":{"x":1,"x":1}}"#;
    let first = rows(input);
    let again = rows(&first[0].1);
    assert_eq!(again[0], first[0], "a second pass is identical");
    assert!(first[0].1.find("\"b\": 1").unwrap() < first[0].1.find("\"a\": 2").unwrap(), "key order as written");
    assert_eq!(first.iter().filter(|(_, t)| t.contains("未合并")).count(), 2, "one note per object with a repeated key: {first:?}");
}
