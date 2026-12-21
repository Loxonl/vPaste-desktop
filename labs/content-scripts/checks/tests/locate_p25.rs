//! P25-05: where the offline checker and the author screen point. Each case puts one known
//! mistake after content that is easy to miscount: Chinese text, CRLF line breaks, a leading
//! BOM, an emoji (outside the BMP), a combining accent, tabs and a very long line. The expected
//! line and column are found independently (the mistake's own text, counted in characters on
//! the line as the person sees it, BOM and CR not counted). The checker library, the
//! `cs-check --json` command run on a file under a Chinese directory with a space, and the fact
//! the author screen receives must all agree with it. The cases are written to
//! ui/test/fixtures/locate.json for the screen's own test (`CS_UI_FIXTURES=write` rewrites it;
//! otherwise the committed file must match byte for byte).
use cs_checks::author::{check_text, host_import_fact, Level};
use cs_contract::json::{encode_jcs, parse, Json, ParseOptions};
use std::path::Path;

fn trim() -> String { cs_fixtures::k5_samples(&cs_fixtures::design_dir()).into_iter().find(|x| x.contains("\"id\":\"local.trim\"")).unwrap() }

struct Case { name: &'static str, text: String, needle: &'static str, line: usize }

fn cases() -> Vec<Case> {
    let t = trim();
    let bad_out = |desc: &str| t.replace("保留正文内部的空格和换行", desc).replace("\"output\":\"copyText\"", "\"output\":\"clipboardAll\"");
    let body = |pre: &str| t.replace("async function run(ctx) {\n", &format!("async function run(ctx) {{\n{pre}const seen = new Set();\n"));
    vec![
        Case { name: "chinese", text: bad_out("把选中的中文段落去掉首尾空白，保留正文内部的空格和换行"), needle: "\"clipboardAll\"", line: 2 },
        Case { name: "crlf", text: bad_out("中文说明").replace('\n', "\r\n"), needle: "\"clipboardAll\"", line: 2 },
        Case { name: "bom", text: format!("\u{feff}{}", bad_out("中文说明")), needle: "\"clipboardAll\"", line: 2 },
        Case { name: "bom-crlf", text: format!("\u{feff}{}", bad_out("中文说明").replace('\n', "\r\n")), needle: "\"clipboardAll\"", line: 2 },
        Case { name: "emoji", text: bad_out("整理文字😀和𠀀"), needle: "\"clipboardAll\"", line: 2 },
        Case { name: "combining", text: bad_out("cafe\u{301} 与 café"), needle: "\"clipboardAll\"", line: 2 },
        Case { name: "body-chinese-tab", text: body("  // 去重：注释里的中文和制表符\t\t\n  "), needle: "Set", line: 5 },
        Case { name: "body-long-line", text: body(&format!("  const pad = \"{}\"; ", "长".repeat(3000))), needle: "Set", line: 4 },
        Case { name: "body-emoji-crlf", text: body("  const tag = \"😀😀😀\"; ").replace('\n', "\r\n"), needle: "Set", line: 4 },
    ]
}

/// What the person sees: one leading BOM and the CR of CRLF are not characters on the line.
fn expected(c: &Case) -> (usize, usize) {
    let n = c.text.strip_prefix('\u{feff}').unwrap_or(&c.text).replace("\r\n", "\n");
    let l = n.lines().nth(c.line - 1).unwrap();
    let at = l.find(c.needle).unwrap_or_else(|| panic!("{}: needle not on line {}", c.name, c.line));
    (c.line, l[..at].chars().count() + 1)
}

fn cli() -> std::path::PathBuf { std::path::PathBuf::from(env!("CARGO_BIN_EXE_cs-check")) }

#[test]
fn p25_line_and_column_agree_across_checker_command_and_screen() {
    let dir = std::env::temp_dir().join(format!("cs-p25 作者 练习-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut out = vec![];
    for c in cases() {
        let (line, col) = expected(&c);
        // Library.
        let r = check_text(&c.text);
        let f = r.findings.iter().find(|f| f.level == Level::Error).unwrap_or_else(|| panic!("{}: no error", c.name));
        assert_eq!((f.line, f.column), (Some(line), Some(col)), "{}: library", c.name);
        // The command, on a file under a Chinese directory with a space.
        let p = dir.join(format!("脚本 {}.vps", c.name));
        std::fs::write(&p, c.text.as_bytes()).unwrap();
        let o = std::process::Command::new(cli()).arg("--json").arg(&p).output().unwrap();
        assert_eq!(o.status.code(), Some(1), "{}: exit", c.name);
        let j = parse(String::from_utf8(o.stdout).unwrap().trim(), &ParseOptions::WIRE).unwrap();
        let all = encode_jcs(&j);
        assert!(all.contains(&format!("\"line\":{line}")) && all.contains(&format!("\"column\":{col}")), "{}: command said {all}", c.name);
        let txt = std::process::Command::new(cli()).arg(&p).output().unwrap();
        let s = String::from_utf8(txt.stdout).unwrap() + &String::from_utf8(txt.stderr).unwrap();
        assert!(s.contains(&format!("第 {line} 行")) && s.contains(&format!("第 {col} 列")), "{}: text report {s}", c.name);
        assert!(s.contains(&format!("脚本 {}.vps", c.name)), "{}: the file is named as given: {s}", c.name);
        // The fact the author screen receives.
        let fact = host_import_fact(&c.text);
        assert_eq!((fact.get("line").and_then(Json::as_int), fact.get("column").and_then(Json::as_int)), (Some(line as i64), Some(col as i64)), "{}: screen fact {}", c.name, encode_jcs(&fact));
        let utf16 = { let n = c.text.strip_prefix('\u{feff}').unwrap_or(&c.text).replace("\r\n", "\n"); let l = n.lines().nth(line - 1).unwrap(); l[..l.find(c.needle).unwrap()].encode_utf16().count() + 1 };
        out.push(Json::obj([("name", Json::str(c.name)), ("text", Json::str(c.text.clone())), ("needle", Json::str(c.needle)),
            ("line", Json::Int(line as i64)), ("column", Json::Int(col as i64)), ("utf16Column", Json::Int(utf16 as i64)), ("fact", fact)]));
    }
    let _ = std::fs::remove_dir_all(&dir);
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/locate.json");
    let text = encode_jcs(&Json::Arr(out)) + "\n";
    if std::env::var("CS_UI_FIXTURES").as_deref() == Ok("write") { std::fs::write(&file, &text).unwrap(); }
    assert_eq!(std::fs::read_to_string(&file).unwrap_or_default(), text, "ui/test/fixtures/locate.json is out of date");
}

/// X-P25-1: a text that stops after line 1 crashed the shared importer (an `unwrap` on the
/// missing line 2), so `cs-check` exited 101 and any host path calling the importer would
/// panic. It is a format error at line 2, column 1, on every path.
#[test]
fn x_p25_1_a_text_with_only_line_one_is_a_format_error_not_a_crash() {
    for (name, text) in [("lf", "// @vpaste-script 1\n"), ("bare", "// @vpaste-script 1"), ("crlf", "// @vpaste-script 1\r\n"), ("bom", "\u{feff}// @vpaste-script 1")] {
        let d = cs_contract::package::import_text(text, &cs_checks::Es2022Strict).expect_err(name);
        assert_eq!(d.code, cs_contract::errors::Code::FormatInvalid, "{name}");
        assert_eq!((d.line, d.column), (Some(2), Some(1)), "{name}");
        let r = check_text(text);
        assert!(!r.accepted && r.findings[0].line == Some(2), "{name}: {:?}", r.findings);
        let dir = std::env::temp_dir().join(format!("cs-p25-x1-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("只有第一行.vps");
        std::fs::write(&f, text).unwrap();
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_cs-check")).arg(&f).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out.status.code(), Some(1), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        assert!(String::from_utf8_lossy(&out.stdout).contains("第 2 行"), "{name}");
    }
}
