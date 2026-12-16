//! Work order 30: host-side K3 ask checks and K4 text/panel shapes, without an engine.
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_contract::settings::Resolve;
use cs_core::k4;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }

#[test]
fn ask_form_and_submit() {
    let f = k4::ask_form(&j(r#"{"title":"添加前缀","fields":[{"key":"tone","label":"语气","type":"choice","required":true,"options":["自然","正式"],"default":"自然"},{"key":"note","label":"备注","type":"text","required":false}]}"#)).unwrap();
    assert_eq!(f.title, "添加前缀");
    assert_eq!(encode_jcs(&f.submit(&j("{}")).unwrap()), r#"{"tone":"自然"}"#);
    assert_eq!(encode_jcs(&f.submit(&j(r#"{"note":""}"#)).unwrap()), r#"{"note":"","tone":"自然"}"#);
    assert_eq!(f.submit(&j(r#"{"tone":"随意"}"#)), Err(Resolve::Reselect("tone".into())));
    assert_eq!(f.submit(&j(r#"{"tone":1}"#)), Err(Resolve::Invalid("tone".into())));
    assert_eq!(f.submit(&j(r#"{"x":"1"}"#)), Err(Resolve::Invalid("x".into())));
    assert_eq!(f.submit(&j("[]")), Err(Resolve::Invalid(String::new())));
}

#[test]
fn ask_form_refusals_name_a_pointer() {
    let field = r#"{"key":"p","label":"前缀","type":"text","required":true}"#;
    for (args, ptr) in [
        (format!(r#"{{"title":"t","fields":[{field}],"x":1}}"#), "/"),
        (format!(r#"{{"fields":[{field}]}}"#), "/"),
        (format!(r#"{{"title":"","fields":[{field}]}}"#), "/title"),
        (format!(r#"{{"title":"{}","fields":[{field}]}}"#, "长".repeat(41)), "/title"),
        (r#"{"title":"t","fields":[]}"#.to_string(), "/fields"),
        (r#"{"title":"t","fields":{}}"#.to_string(), "/fields"),
        (format!(r#"{{"title":"t","fields":[{field},{field}]}}"#), "/fields/1/key"),
        (r#"{"title":"t","fields":[{"key":"s","label":"凭据","type":"secret","required":true}]}"#.to_string(), "/fields/0"),
        (r#"{"title":"t","fields":[{"key":"c","label":"选","type":"choice","required":true,"options":["a","a"]}]}"#.to_string(), "/fields/0"),
    ] {
        assert_eq!(k4::ask_form(&j(&args)), Err(ptr.to_string()), "{args}");
    }
    assert!(k4::ask_form(&j(&format!(r#"{{"title":"{}","fields":[{field}]}}"#, "长".repeat(40)))).is_ok());
}

#[test]
fn k4_shapes() {
    assert_eq!(k4::text(&j(r#"{"type":"text","text":""}"#)), Some(String::new()));
    assert_eq!(k4::text(&j(r#"{"type":"text","text":"a","x":1}"#)), None);
    assert_eq!(k4::text(&j(r#"{"type":"panel","items":[{"label":"A","text":"a"}]}"#)), None);
    let rows = k4::panel(&j(r#"{"type":"panel","items":[{"label":"大写","text":"AB"},{"label":"空","text":""}]}"#)).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[1].label.as_str(), rows[1].text.as_str()), ("空", ""));
    for bad in [
        r#"{"type":"panel","items":[]}"#, r#"{"type":"panel"}"#, r#"{"type":"panel","items":{}}"#,
        r#"{"type":"panel","items":[{"label":" ","text":"a"}]}"#, r#"{"type":"panel","items":[{"label":"a\tb","text":"a"}]}"#,
        r#"{"type":"panel","items":[{"label":"A","text":null}]}"#, r#"{"type":"panel","items":["A"]}"#,
        r#"{"type":"text","text":"a"}"#,
    ] {
        assert_eq!(k4::panel(&j(bad)), None, "{bad}");
    }
}

#[test]
fn file_result_and_leaf_names() {
    let derived = vec![j(r#"{"mime":"image/jpeg","name":"image.jpg","ref":"file-0001","size":10}"#)];
    let ok = j(r#"{"type":"file","file":{"ref":"file-0001","name":"image.jpg","size":10,"mime":"image/jpeg"},"suggestedName":"裁剪.jpg"}"#);
    assert_eq!(k4::file(&ok, &derived).map(|(_, n)| n), Some("裁剪.jpg".into()));
    for bad in [
        r#"{"type":"file","file":{"ref":"file-0002","name":"image.jpg","size":10,"mime":"image/jpeg"},"suggestedName":"a.jpg"}"#,
        r#"{"type":"file","file":{"ref":"file-0001","name":"image.jpg","size":11,"mime":"image/jpeg"},"suggestedName":"a.jpg"}"#,
        r#"{"type":"file","file":{"ref":"file-0001","name":"image.jpg","size":10,"mime":"image/jpeg"}}"#,
        r#"{"type":"file","file":{"ref":"file-0001","name":"image.jpg","size":10,"mime":"image/jpeg"},"suggestedName":"a.jpg","x":1}"#,
    ] {
        assert_eq!(k4::file(&j(bad), &derived), None, "{bad}");
    }
    for name in ["a.jpg", "新建 图片.png", ".hidden", "COM0.txt", "CONSOLE.txt", "a..b"] { assert!(k4::leaf_name_ok(name), "{name}"); }
    let long = "a".repeat(256);
    for name in ["", ".", "..", "a/b", "a\\b", "a:b", "a*b", "a|b", "a\"b", "a<b", "a>b", "a?b", "a\u{1}b", "a.", "a ", "   ", "CON", "con.txt", "Nul.jpg", "COM1", "lpt9.png", "aux .txt", long.as_str()] {
        assert!(!k4::leaf_name_ok(name), "{name:?}");
    }
}
