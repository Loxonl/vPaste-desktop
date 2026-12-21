//! P8-01..03: everyday text samples (blank lines, stable line dedupe, JSON layout, joining
//! the lines of one selection) on the shared harness, both engines plus replay. The packages
//! live in `packages/` (private sample area); none is added to the production catalog.
//!
//! For each package: input → output, permissions (none), a failure and a cancel example.
//! Settings take their manifest defaults; a test that needs another value uses a variant
//! of the package with a different default (the host projects the same way).
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use cs_examples_text::*;
use cs_harness::*;

fn run(pkg: &str, case: &Case) -> Outcome { on_both_engines(pkg, case, "80") }
fn copied(pkg: &str, name: &str, input: &str) -> String {
    let o = run(pkg, &Case::new(name, input));
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "copied"), "{name}: {:?}", o.error);
    o.clipboard.text
}
fn rows(o: &Outcome) -> Vec<(String, String)> { o.items.iter().map(|i| (i.label.clone(), i.text.clone())).collect() }
fn counts(o: &Outcome) -> String { encode_jcs(&o.counts_json()) }
/// The package with another default for one setting (`from` and `to` are manifest snippets).
fn variant(pkg: &str, from: &str, to: &str) -> String {
    assert!(pkg.contains(from), "{from}");
    let v = pkg.replacen(from, to, 1);
    cs_contract::package::import_text(&v, &cs_checks::Es2022Strict).expect("the variant imports");
    v
}
fn start_input(o: &Outcome) -> Json {
    let f = o.frames.iter().find(|f| f.from == 'H' && f.body.contains("\"kind\":\"start\"")).expect("a start frame");
    parse(&f.body, &ParseOptions::WIRE).unwrap().get("input").cloned().unwrap()
}

#[test]
fn every_daily_package_imports_with_no_permissions() {
    for id in ["example.blanklines", "example.dedupe", "example.join", "example.jsonfmt"] {
        let p = cs_contract::package::import_text(&package(id), &cs_checks::Es2022Strict).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        assert_eq!(p.permissions().len(), 0, "{id} asks for nothing");
        assert_eq!(p.manifest.get("tier").and_then(Json::as_str), Some("normal"));
    }
}

// ---------------------------------------------------------------- P8-01 trim (reused K5 sample)

/// Trimming reuses the published K5 `local.trim` sample rather than a new package.
#[test]
fn trim_reuses_the_k5_sample_with_edges_failure_and_cancel() {
    let pkg = k5("local.trim");
    let p = cs_contract::package::import_text(&pkg, &cs_checks::Es2022Strict).expect("K5 trim imports");
    assert_eq!(p.permissions().len(), 0);
    // Only the two ends of the whole selection; inner spaces and inner line breaks stay.
    assert_eq!(copied(&pkg, "trim-multiline", "\n  甲 乙\n\n丙\t\n"), "甲 乙\n\n丙");
    // Only whitespace: the result is empty, so it goes to the result window and the
    // clipboard keeps what it had.
    let o = run(&pkg, &Case::new("trim-blank-only", " \n\t "));
    assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref(), o.clipboard.text.as_str()), ("OK", "panel", Some(""), "old"));
    let mut c = Case::new("trim-cancel", "  a  ");
    c.during = During::Cancel;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("CANCELLED", "none", "old"));
}

// ---------------------------------------------------------------- P8-01 blank lines

#[test]
fn blank_lines_collapse_and_remove_keep_line_breaks() {
    let pkg = package("example.blanklines");
    let input = "\n \n  甲\n\n\n 乙\r\n\r\n\t\r\n丙  \n\n";
    assert_eq!(copied(&pkg, "blank-collapse", input), "  甲\n\n 乙\r\n\r\n丙  \n");
    let rm = variant(&pkg, r#""default":"合并连续空行""#, r#""default":"删除全部空行""#);
    assert_eq!(copied(&rm, "blank-remove", input), "  甲\n 乙\r\n丙  \n");
    // No final line break in, none out; a full-width space line counts as blank.
    assert_eq!(copied(&pkg, "blank-no-final-break", "a\n\u{3000}\n\nb"), "a\n\u{3000}\nb");
    assert_eq!(copied(&pkg, "blank-unchanged", "a\nb"), "a\nb");
}

#[test]
fn blank_lines_failure_and_cancel_examples() {
    let pkg = package("example.blanklines");
    // Only blank lines: the result is empty, so it goes to the result window, never
    // clearing the clipboard.
    let o = run(&pkg, &Case::new("blank-only", "\n \n\t\n"));
    assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref()), ("OK", "panel", Some("")));
    assert_eq!(o.clipboard.text, "old");
    let mut c = Case::new("blank-cancel", "a\n\n\nb");
    c.during = During::Cancel;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery, o.clipboard.text.as_str()), ("CANCELLED", "none", "old"));
    let mut c = Case::new("blank-revoked", "a\n\n\nb");
    c.during = During::Revoke;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery), ("REVOKED", "none"));
}

// ---------------------------------------------------------------- P8-01 dedupe

#[test]
fn dedupe_is_stable_and_keeps_the_first_occurrence_as_written() {
    let pkg = package("example.dedupe");
    assert_eq!(copied(&pkg, "dedupe-basic", "苹果\n香蕉\n苹果\n橙子\n香蕉\n"), "苹果\n香蕉\n橙子\n");
    // Case and width are different lines; blank lines stay by default.
    assert_eq!(copied(&pkg, "dedupe-case", "b\na\nb\n\nA\na \n\na"), "b\na\n\nA\na \n");
    let edge = variant(&pkg, r#""key":"ignoreEdgeSpace","label":"比较时忽略行首行尾空白","type":"boolean","required":true,"default":false"#,
        r#""key":"ignoreEdgeSpace","label":"比较时忽略行首行尾空白","type":"boolean","required":true,"default":true"#);
    assert_eq!(copied(&edge, "dedupe-edge-space", "a\n a\u{3000}\nb\na "), "a\nb");
    // The input had no final break, so neither does the result.
    let blanks = variant(&pkg, r#""key":"keepBlank","label":"保留所有空行","type":"boolean","required":true,"default":true"#,
        r#""key":"keepBlank","label":"保留所有空行","type":"boolean","required":true,"default":false"#);
    assert_eq!(copied(&blanks, "dedupe-blanks", "a\n\nb\n\na\n"), "a\n\nb\n");
    // Mixed line breaks are kept line by line.
    assert_eq!(copied(&pkg, "dedupe-crlf", "x\r\ny\nx\r\nz\r"), "x\r\ny\nz\r");
}

#[test]
fn dedupe_failure_and_cancel_examples() {
    let pkg = package("example.dedupe");
    // A run that does not finish in its time limit writes nothing.
    let mut c = Case::new("dedupe-timeout", &"行\n".repeat(50));
    c.run_ms = 0;
    let o = run(&pkg, &c);
    assert_eq!((o.delivery, o.clipboard.text.as_str()), ("none", "old"), "{}", o.end);
    let mut c = Case::new("dedupe-cancel", "a\na");
    c.during = During::Cancel;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery), ("CANCELLED", "none"));
    // Used once on a paused source: the result window only, nothing kept.
    let mut c = Case::new("dedupe-use-once", "a\na");
    c.source = Source::UseOnce;
    c.paused = true;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery, o.panel.as_deref(), counts(&o).as_str()), ("OK", "panel", Some("a"), "[1,1,0,0,0,0,0]"));
}

// ---------------------------------------------------------------- P8-03 join

#[test]
fn join_keeps_order_duplicates_and_reports_empty_items_by_setting() {
    let pkg = package("example.join");
    let input = "甲\n乙\n\n甲\n 丙 \n";
    let o = run(&pkg, &Case::new("join-default", input));
    assert_eq!((o.end.as_str(), o.clipboard.text.as_str()), ("OK", "甲, 乙, 甲,  丙 "));
    // Exactly this selection reached the script: no other record, no history.
    assert_eq!(start_input(&o).get("text").and_then(Json::as_str), Some(input));
    assert_eq!(counts(&o), "[1,1,1,0,0,0,1]", "one read, one start, one saved original, one write");
    let dedupe = variant(&pkg, r#""key":"dedupe","label":"去掉重复项","type":"boolean","required":true,"default":false"#, r#""key":"dedupe","label":"去掉重复项","type":"boolean","required":true,"default":true"#);
    assert_eq!(copied(&dedupe, "join-dedupe", input), "甲, 乙,  丙 ");
    let keep_empty = variant(&pkg, r#""key":"skipEmpty","label":"跳过空项","type":"boolean","required":true,"default":true"#, r#""key":"skipEmpty","label":"跳过空项","type":"boolean","required":true,"default":false"#);
    assert_eq!(copied(&keep_empty, "join-keep-empty", input), "甲, 乙, , 甲,  丙 ");
    for (opt, want) in [("顿号", "甲、乙、甲、 丙 "), ("制表符", "甲\t乙\t甲\t 丙 "), ("竖线", "甲 | 乙 | 甲 |  丙 ")] {
        let v = variant(&pkg, r#""default":"逗号""#, &format!(r#""default":"{opt}""#));
        assert_eq!(copied(&v, &format!("join-{opt}"), input), want);
    }
}

#[test]
fn join_from_a_history_card_reads_only_that_card() {
    let pkg = package("example.join");
    let mut c = Case::new("join-card", "一\n二");
    c.source = Source::Card;
    let o = run(&pkg, &c);
    assert_eq!(o.end, "OK");
    assert_eq!(start_input(&o).get("text").and_then(Json::as_str), Some("一\n二"));
    assert_eq!(o.counts[0], Some(1), "one read");
    let mut c = Case::new("join-card-edited", "一\n二");
    c.source = Source::Card;
    c.during = During::CardEdited;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery), ("INPUT_CHANGED", "none"), "an edited card is never swapped for another");
}

// ---------------------------------------------------------------- P8-02 JSON

fn json_rows(pkg: &str, name: &str, input: &str) -> Vec<(String, String)> {
    let o = run(pkg, &Case::new(name, input));
    assert_eq!((o.end.as_str(), o.delivery), ("OK", "panel"), "{name}: {:?}", o.error);
    assert_eq!(o.clipboard.text, "old", "a panel never writes the clipboard by itself");
    rows(&o)
}
fn json_ok(pkg: &str, name: &str, input: &str) -> String {
    let r = json_rows(pkg, name, input);
    assert_eq!(r[0].0, "整理结果", "{name}: {r:?}");
    r[0].1.clone()
}
fn json_err(pkg: &str, name: &str, input: &str) -> String {
    let r = json_rows(pkg, name, input);
    assert_eq!((r.len(), r[0].0.as_str()), (1, "无法整理"), "{name}: {r:?}");
    r[0].1.clone()
}

#[test]
fn json_layout_keeps_strings_escapes_numbers_and_key_order() {
    let pkg = package("example.jsonfmt");
    let input = r#"{"名":"张三","z":[1,2.50,{"b":null,"c":true}],"esc":"\u4e2d\n\"","big":12345678901234567890,"neg":-0,"exp":1E+2,"empty":{},"list":[]}"#;
    let want = "{\n  \"名\": \"张三\",\n  \"z\": [\n    1,\n    2.50,\n    {\n      \"b\": null,\n      \"c\": true\n    }\n  ],\n  \"esc\": \"\\u4e2d\\n\\\"\",\n  \"big\": 12345678901234567890,\n  \"neg\": -0,\n  \"exp\": 1E+2,\n  \"empty\": {},\n  \"list\": []\n}";
    let r = json_rows(&pkg, "json-basic", input);
    assert_eq!(r[0], ("整理结果".to_string(), want.to_string()));
    assert_eq!(r.len(), 2, "one note for the long number: {r:?}");
    assert!(r[1].1.contains("12345678901234567890") && r[1].1.contains("按原文保留"), "{r:?}");
    // Re-laying out the result again changes nothing (idempotent), with tabs too.
    assert_eq!(json_ok(&pkg, "json-again", want), want);
    let tab = variant(&pkg, r#""default":"2 个空格""#, r#""default":"制表符""#);
    assert_eq!(json_ok(&tab, "json-tab", r#"[{"a":[1]}]"#), "[\n\t{\n\t\t\"a\": [\n\t\t\t1\n\t\t]\n\t}\n]");
    // A bare scalar is valid JSON; surrounding whitespace is dropped (layout only).
    assert_eq!(json_ok(&pkg, "json-scalar", " \"中\" \n"), "\"中\"");
}

#[test]
fn json_duplicate_keys_are_kept_and_named() {
    let pkg = package("example.jsonfmt");
    let r = json_rows(&pkg, "json-dup", r#"{"a":1,"a":2,"b":{"a":3},"a":4}"#);
    assert_eq!(r[0].1, "{\n  \"a\": 1,\n  \"a\": 2,\n  \"b\": {\n    \"a\": 3\n  },\n  \"a\": 4\n}");
    assert_eq!(r.len(), 2, "one note per repeated key per object: {r:?}");
    assert!(r[1].1.contains("\"a\"") && r[1].1.contains("未合并"));
}

#[test]
fn json_invalid_input_says_where_and_changes_nothing() {
    let pkg = package("example.jsonfmt");
    let cases = [
        ("json-trailing-comma", r#"{"a":1,}"#, "第 1 行第 8 列：最后一项后面多了逗号。原文未改动。"),
        ("json-single-quote", "{'a':1}", "第 1 行第 2 列：对象的键必须是双引号字符串。原文未改动。"),
        ("json-missing-colon", "{\n  \"键\" 1\n}", "第 2 行第 7 列：键后面缺少冒号。原文未改动。"),
        ("json-unclosed", "[1, 2", "第 1 行第 6 列：缺少 ]。原文未改动。"),
        ("json-raw-newline", "\"a\nb\"", "第 1 行第 3 列：字符串里有未转义的控制字符（例如直接换行），应写成 \\n 等转义。原文未改动。"),
        ("json-bad-escape", r#""\x41""#, "第 1 行第 2 列：无效的转义 \\x。原文未改动。"),
        ("json-nan", "[NaN]", "第 1 行第 2 列：无法识别的内容“NaN]”。原文未改动。"),
        ("json-leading-zero", "[01]", "第 1 行第 2 列：数字写法无效（例如前导零、缺少小数位或多余字母）。原文未改动。"),
        ("json-extra", "{} {}", "第 1 行第 4 列：JSON 值后面还有多余内容。原文未改动。"),
        ("json-empty", "  \n ", "第 2 行第 2 列：没有内容。原文未改动。"),
        ("json-bom", "\u{feff}{}", "第 1 行第 1 列：开头有字节顺序标记（BOM），严格 JSON 不允许；删除后再试。原文未改动。"),
        // Columns count characters, not bytes: the full-width comma is the 11th character.
        ("json-chinese-columns", "{\"名字\":\"张三\"，\"年龄\":3}", "第 1 行第 11 列：这里应是逗号或 }。原文未改动。"),
    ];
    for (name, input, want) in cases { assert_eq!(json_err(&pkg, name, input), want, "{name}"); }
    // Delimiters in escaped strings do not count. Keep the first syntax error.
    let quoted = r#""\"[{}]\\\u005b""#;
    for depth in [511, 512] {
        let input = format!("{}{quoted}{}", "[".repeat(depth), "]".repeat(depth));
        let out = json_ok(&pkg, &format!("json-depth-{depth}"), &input);
        assert_eq!(out.lines().count(), 2 * depth + 1);
        assert_eq!(out.lines().nth(depth).unwrap().trim(), quoted);
    }
    let over = format!("[{quoted},\r\n  {}0{}", "[".repeat(512), "]".repeat(513));
    assert_eq!(json_err(&pkg, "json-depth-513", &over), "第 2 行第 514 列：嵌套超过 512 层，不做处理。原文未改动。");
    let malformed = format!("[1,,{}", "[".repeat(600));
    assert_eq!(json_err(&pkg, "json-first-error", &malformed), "第 1 行第 4 列：无法识别的内容“,[[[[[[[”。原文未改动。");
    let deep = format!("{}{}", "[".repeat(600), "]".repeat(600));
    assert_eq!(json_err(&pkg, "json-deep", &deep), "第 1 行第 513 列：嵌套超过 512 层，不做处理。原文未改动。");
}

#[test]
fn json_long_text_and_cancel() {
    let pkg = package("example.jsonfmt");
    // About 200 KB: 4000 objects with Chinese strings.
    let items: Vec<String> = (0..4000).map(|i| format!(r#"{{"序号":{i},"名称":"第{i}项","值":[{i}.5,true,null]}}"#)).collect();
    let input = format!("[{}]", items.join(","));
    let out = json_ok(&pkg, "json-long", &input);
    assert_eq!(out.lines().count(), 2 + 4000 * 9);
    assert!(out.contains("\"名称\": \"第3999项\""));
    let mut c = Case::new("json-cancel", "[1]");
    c.during = During::Cancel;
    let o = run(&pkg, &c);
    assert_eq!((o.end.as_str(), o.delivery, o.items.len()), ("CANCELLED", "none", 0));
}

/// The two authoring mistakes the first drafts of these samples made, kept as failing
/// samples: a helper declared beside `run`, and `Set`/`Map`, which are not among the
/// globals both platforms guarantee. Both are refused at import with a line and column.
#[test]
fn first_draft_mistakes_are_refused_at_import_with_a_place() {
    let good = package("example.dedupe");
    let mut lines: Vec<&str> = good.lines().collect();
    let head = format!("{}\n{}\n", lines[0], lines[1]);
    lines.drain(..2);
    let helper_outside = format!("{head}function blank(s) {{ return !s.trim(); }}\n{}", lines.join("\n"));
    let e = cs_contract::package::import_text(&helper_outside, &cs_checks::Es2022Strict).unwrap_err();
    assert_eq!((e.code.as_str(), e.line, e.column), ("FORMAT_INVALID", Some(3), Some(1)));
    let with_set = good.replacen("Object.create(null)", "new Set()", 1);
    let e = cs_contract::package::import_text(&with_set, &cs_checks::Es2022Strict).unwrap_err();
    let at = with_set.lines().position(|l| l.contains("new Set()")).unwrap() + 1;
    let col = with_set.lines().nth(at - 1).unwrap().chars().take_while(|c| *c != 'S').count() + 1;
    assert_eq!((e.code.as_str(), e.line, e.column), ("FORMAT_INVALID", Some(at), Some(col)));
}
