use cs_checks::*;

const HEAD: &str = "async function run(ctx) {\n";

fn body(inner: &str) -> String { format!("{HEAD}{inner}\n}}\n") }

#[test]
fn k5_samples_pass_static_check() {
    let dir = std::path::PathBuf::from(std::env::var("CS_DESIGN_DIR").expect("CS_DESIGN_DIR is not set: point it at the private design copy (see RERUN.md)"));
    let md = std::fs::read_to_string(dir.join("07-sdk.md")).unwrap();
    let k5 = &md[md.find("## K5").unwrap()..];
    let k5 = &k5[..k5.find("\n## K6").unwrap()];
    let mut n = 0;
    for part in k5.split("```javascript\n").skip(1) {
        let src = &part[..part.find("```").unwrap()];
        let b = src.splitn(3, '\n').nth(2).unwrap();
        assert_eq!(check(b), Ok(()), "{}", &src[..80]);
        let p = cs_contract::package::import_text(src, &Es2022Strict).unwrap();
        assert!(!p.digest.is_empty());
        n += 1;
    }
    assert_eq!(n, 6);
}

#[test]
fn allowed_constructs() {
    for ok in [
        "const a = [1,2].map(x => x * 2); return { type: 'text', text: JSON.stringify(a) };",
        "function f(x) { return x + 1; } const r = await Promise.resolve(f(1)); return { type: 'text', text: String(r) };",
        "try { throw new TypeError('x'); } catch (e) { return { type: 'text', text: e.message }; }",
        "const re = /\\s+/g; return { type: 'text', text: ctx.input.text.replace(re, ' ') };",
        "let s = 0; for (const k of Object.keys(ctx.settings)) s++; return { type: 'text', text: `${s}` };",
        "return { type: 'text', text: String(Math.max(1, 2) + Number.parseInt('3', 10) + (undefined ?? 0)) };",
        "function g() { return arguments.length; } return { type: 'text', text: String(g(1)) };",
    ] {
        assert_eq!(check(&body(ok)), Ok(()), "{ok}");
    }
}

#[test]
fn refused_constructs() {
    for (bad, rule) in [
        ("return eval('1');", "global"),
        ("return new Function('return 1')();", "global"),
        ("return (function(){}).constructor('return 1')();", "member"),
        ("return Date.now();", "global"),
        ("return Math.random();", "Math.random"),
        ("return Math['random']();", "member"),
        ("return 'a'.localeCompare('b');", "member"),
        ("return (1).toLocaleString();", "member"),
        ("return Intl.DateTimeFormat;", "global"),
        ("return new SharedArrayBuffer(8);", "global"),
        ("return Atomics;", "global"),
        ("return globalThis;", "global"),
        ("return require('fs');", "global"),
        ("return fetch('x');", "global"),
        ("setTimeout(() => 0, 1);", "global"),
        ("return import('x');", "import"),
        // import.meta is already an early error in a script; the visitor's own check is a backstop.
        ("return import.meta;", "early-error"),
        ("return window;", "global"),
        ("return parseInt('1');", "global"),
        ("x = 1;", "global"),
    ] {
        let r = check(&body(bad));
        assert_eq!(r.as_ref().map_err(|v| v.rule), Err(rule), "{bad}");
        // Offset points inside the inner line.
        let off = r.unwrap_err().offset;
        assert!(off >= HEAD.len() && off < HEAD.len() + bad.len(), "{bad} at {off}");
    }
}

#[test]
fn shape_and_syntax() {
    let cases: &[(&str, &str)] = &[
        ("async function run(ctx) {\n}\nrun();\n", "single-declaration"),
        ("async function run(ctx) {\n}\nasync function run2(ctx) {\n}\n", "single-declaration"),
        ("function run(ctx) {\n}\n", "entry-shape"),
        ("async function run(ctx, x) {\n}\n", "entry-shape"),
        ("async function run(ctx) {\n with (ctx) {}\n}\n", "syntax"),
        ("async function run(ctx) {\n let 010;\n}\n", "syntax"),
        ("async function run(ctx) {\n return 010;\n}\n", "syntax"),
        ("async function run(ctx) {\n return (\n}\n", "syntax"),
        ("async function run(ctx) {\n import x from 'y';\n}\n", "syntax"),
    ];
    for (src, rule) in cases {
        let r = check(src);
        assert!(r.is_err(), "{src}");
        let got = r.unwrap_err().rule;
        assert!(got == *rule || (*rule == "syntax" && got == "early-error"), "{src}: {got}");
    }
}

#[test]
fn import_boundary_reports_line_column() {
    let pkg = "// @vpaste-script 1\n// @manifest {\"id\":\"local.trim\",\"name\":\"去掉首尾空白\",\"description\":\"保留正文内部的空格和换行\",\"version\":\"1.0.0\",\"sdk\":\"1.0\",\"platforms\":[\"windows\",\"macos\"],\"tier\":\"normal\",\"input\":[\"text\"],\"output\":\"copyText\",\"permissions\":[],\"settings\":[],\"dependencies\":[],\"assets\":[]}\nasync function run(ctx) {\n  return { type: \"text\", text: 中文 + Date.now() };\n}\n";
    let d = cs_contract::package::import_text(pkg, &Es2022Strict).unwrap_err();
    assert_eq!(d.code, cs_contract::errors::Code::FormatInvalid);
    assert_eq!((d.line, d.column), (Some(4), Some(32)), "{d:?}");
}
