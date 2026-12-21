//! P9-04: the short generation guide for external AI (vPaste脚本生成说明-简版.md in the
//! private design copy): a copyable instruction part, a complete example and the revision
//! prompt. Checked against the code, never against a model:
//! - every hard fact of the importer and SDK is in the short part (constants read from code);
//! - the example imports with no finding at all (it runs in cs-harness tests/guide_example.rs);
//! - the revision template is byte for byte what `cs-check --prompt` prints;
//! - synthetic requests with hand-written replies that stand in for an external AI (labelled
//!   simulated in ai-guide/SAMPLES.tsv; no online model is called) end as expected, and every
//!   rejected or hinted reply is followed by a revision that passes cleanly.
use cs_checks::author::{calls, check_text, outputs, Kind, Level};
use cs_checks::ALLOWED_GLOBALS;
use cs_contract::json::{parse, ParseOptions};
use cs_contract::package::{BODY_PREFIX, LINE1, LINE2_PREFIX, TOP};

fn guide() -> String { cs_fixtures::read(&cs_fixtures::design_dir(), "vPaste脚本生成说明-简版.md") }
fn section<'a>(g: &'a str, head: &str) -> &'a str {
    let a = g.find(&format!("\n## {head}\n")).unwrap_or_else(|| panic!("section {head}"));
    let rest = &g[a + 4 + head.len()..];
    &rest[..rest.find("\n## ").unwrap_or(rest.len())]
}
fn short(g: &str) -> &str { section(g, "复制给 AI 的说明") }
fn fence<'a>(s: &'a str, lang: &str) -> &'a str {
    let a = s.find(&format!("```{lang}\n")).unwrap() + 4 + lang.len();
    &s[a..a + s[a..].find("```").unwrap()]
}

#[test]
fn the_short_part_is_short_and_has_every_hard_fact() {
    let g = guide();
    let s = short(&g);
    assert!(s.chars().count() <= 2400, "the copyable part stays short: {}", s.chars().count());
    for t in [LINE1, LINE2_PREFIX.trim_end(), BODY_PREFIX, "\"sdk\":\"1.0\"", "LF", "Markdown 围栏", "ECMAScript 2022", "Object.create(null)"] {
        assert!(s.contains(t), "{t}");
    }
    // The manifest template has exactly the importer's 13 top-level fields.
    let tpl = s.lines().find(|l| l.starts_with("`{\"id\"")).unwrap().trim_matches('`');
    let m = parse(tpl, &ParseOptions::MANIFEST).unwrap();
    let mut keys: Vec<&str> = m.as_obj().unwrap().iter().map(|(k, _)| k.as_str()).collect();
    let mut top = TOP.to_vec();
    keys.sort(); top.sort();
    assert_eq!(keys, top);
    // ... and it imports as written with a trivial body.
    let r = check_text(&format!("{LINE1}\n{LINE2_PREFIX}{tpl}\n{BODY_PREFIX}\n  return {{ type: \"text\", text: ctx.input.text }};\n}}\n"));
    assert!(r.accepted && r.runnable && r.findings.is_empty(), "{:?}", r.findings);
    for (o, ty) in outputs() { assert!(s.contains(o) && s.contains(&format!("type: \"{ty}\"")), "{o}"); }
    for k in ["text", "boolean", "choice", "secret", "ctx.input.text", "ctx.input.image", "ctx.input.files", "ctx.input.kind", "ctx.settings"] { assert!(s.contains(k), "{k}"); }
    for gname in ALLOWED_GLOBALS.iter().filter(|g| !g.ends_with("Error") && !["undefined", "NaN", "Infinity"].contains(g)) { assert!(s.contains(gname), "{gname}"); }
    assert!(s.contains("Error 系列") && s.contains("random"));
    for m in ["toLocale", "localeCompare", "constructor", "__proto__", "eval", "import", "Set", "Map", "Date", "fetch", "require"] { assert!(s.contains(m), "{m}"); }
    // Every call the SDK has and its argument keys, as the host checks them.
    for (call, op, keys) in calls() {
        assert!(s.contains(&format!("\"op\":\"{op}\"")) || ["process.translate", "mail.send", "local.exec"].contains(&op), "{op}");
        match call {
            "ui.order" => assert!(s.contains("ctx.ui.order(files)")),
            "ui.crop" => assert!(s.contains("ctx.ui.crop(image)")),
            "process.translate" | "mail.send" | "local.exec" => {}
            _ => {
                let at = s.find(&format!("ctx.{call}({{")).unwrap_or_else(|| panic!("{call}")) + call.len() + 6;
                let mut have: Vec<&str> = s[at..at + s[at..].find('}').unwrap()].split(',').collect();
                let mut want = keys.clone();
                have.sort(); want.sort();
                assert_eq!(have, want, "{call}");
            }
        }
    }
    assert!(s.contains("翻译") && s.contains("发信") && s.contains("公开卡") && s.contains("不要自己编服务 ID"));
}

#[test]
fn the_full_example_imports_with_no_finding() {
    let g = guide();
    let ex = fence(section(&g, "完整示例"), "javascript");
    let r = check_text(ex);
    assert!(r.accepted && r.runnable, "{:?}", r.findings);
    assert!(r.findings.is_empty(), "no hint either: {:?}", r.findings);
}

#[test]
fn the_revision_template_is_what_the_checker_prints() {
    let g = guide();
    let tpl = fence(section(&g, "修订提示"), "text");
    // The same synthetic file as ev/p9-03/samples/02-output.vps.
    let m = r#"{"id":"local.sample","name":"样例","description":"作者检查样例","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"clipboardAll","permissions":[],"settings":[],"dependencies":[],"assets":[]}"#;
    let t = format!("{LINE1}\n{LINE2_PREFIX}{m}\n{BODY_PREFIX}\n  return {{ type: \"text\", text: ctx.input.text.trim() }};\n}}\n");
    assert_eq!(check_text(&t).repair_prompt().unwrap() + "\n", tpl);
}

#[test]
fn simulated_replies_end_as_expected_and_revisions_pass() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ai-guide");
    let tsv = std::fs::read_to_string(dir.join("SAMPLES.tsv")).unwrap();
    let rows: Vec<Vec<&str>> = tsv.lines().skip(1).map(|l| l.split('\t').collect()).collect();
    assert!(rows.iter().all(|r| r[4].starts_with("人工模拟")), "every reply is labelled as a hand-written stand-in");
    let mut pending: Option<(&str, String, String)> = None; // case, id, version awaiting a revision
    for r in &rows {
        let (case, reply, expect) = (r[0], r[2], r[3]);
        let text = std::fs::read_to_string(dir.join(reply)).unwrap();
        let rep = check_text(&text);
        let id = rep.manifest.as_ref().and_then(|m| m.get("id")).and_then(|v| v.as_str()).map(String::from);
        let ver = rep.manifest.as_ref().and_then(|m| m.get("version")).and_then(|v| v.as_str()).map(String::from);
        if let Some((c, pid, pver)) = pending.take() {
            assert_eq!(c, case, "a revision follows its own case");
            assert_eq!(expect, "runnable", "{reply}");
            if !pid.is_empty() { assert_eq!(id.as_deref(), Some(pid.as_str()), "{reply}: same id"); }
            assert!(ver.as_deref().map(|v| v > pver.as_str()).unwrap_or(false), "{reply}: version goes up");
        }
        match expect {
            "runnable" => assert!(rep.accepted && rep.runnable && rep.findings.is_empty(), "{reply}: {:?}", rep.findings),
            "explanation" => {
                assert!(!rep.accepted && !text.contains("// @vpaste-script") && !text.contains("```"), "{reply}");
                let f = &rep.findings[0];
                assert_eq!((f.kind, f.line), (Kind::Header, Some(1)));
            }
            e if e.starts_with("rejected:") => {
                assert!(!rep.accepted, "{reply}");
                assert_eq!(rep.findings[0].kind.as_str(), &e[9..], "{reply}");
                let p = rep.repair_prompt().unwrap();
                assert!(p.contains("必须修改") && !p.contains("@manifest"), "{p}");
                // A fenced reply never parsed: take id/version from the inner script, if any.
                let inner = text.lines().find(|l| l.starts_with(LINE2_PREFIX)).and_then(|l| parse(&l[LINE2_PREFIX.len()..], &ParseOptions::MANIFEST).ok());
                let iv = |k: &str| inner.as_ref().and_then(|m| m.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_string();
                pending = Some((case, iv("id"), iv("version")));
            }
            e if e.starts_with("hint:") => {
                assert!(rep.accepted && rep.runnable, "{reply}");
                assert!(rep.findings.iter().all(|f| f.level == Level::Hint), "{reply}");
                assert!(rep.findings.iter().any(|f| f.kind.as_str() == &e[5..]), "{reply}: {:?}", rep.findings);
                assert!(rep.repair_prompt().unwrap().contains("建议检查"));
                pending = Some((case, id.clone().unwrap(), ver.clone().unwrap()));
            }
            other => panic!("unknown expectation {other}"),
        }
    }
    assert!(pending.is_none(), "every rejected or hinted reply has a revision");
}
