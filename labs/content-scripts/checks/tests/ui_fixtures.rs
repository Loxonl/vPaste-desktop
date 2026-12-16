//! Work order 42: the import outcomes the author UI shows, produced by the real import
//! boundary (contract + ES2022 strict pre-parse), so the UI tests never re-implement it.
//! `CS_UI_FIXTURES=write cargo test -p cs-checks --test ui_fixtures` rewrites the file;
//! otherwise the committed file must match byte for byte.

use cs_checks::Es2022Strict;
use cs_contract::json::{encode_jcs, Json};
use cs_contract::package::{check_sdk, import_text};

fn k5() -> Vec<String> {
    let dir = std::path::PathBuf::from(std::env::var("CS_DESIGN_DIR").unwrap_or("/mnt/project-files/content-scripts/handoff/design".into()));
    let md = std::fs::read_to_string(dir.join("07-sdk.md")).unwrap();
    let k5 = &md[md.find("## K5").unwrap()..];
    let k5 = &k5[..k5.find("\n## K6").unwrap()];
    k5.split("```javascript\n").skip(1).map(|p| p[..p.find("```").unwrap()].to_string()).collect()
}

fn outcome(text: &str) -> Json {
    match import_text(text, &Es2022Strict) {
        Ok(p) => {
            let sdk = match check_sdk(&p) { Ok(()) => Json::Null, Err(c) => Json::str(c.as_str()) };
            Json::obj([("ok", Json::Bool(true)), ("manifest", p.manifest.clone()), ("digest", Json::str(p.digest.clone())),
                ("canonical", Json::str(p.canonical.clone())), ("sdkProblem", sdk)])
        }
        Err(d) => Json::obj([("ok", Json::Bool(false)), ("code", Json::str(d.code.as_str())),
            ("field", d.field.map(Json::str).unwrap_or(Json::Null)),
            ("line", d.line.map(|l| Json::Int(l as i64)).unwrap_or(Json::Null)),
            ("column", d.column.map(|c| Json::Int(c as i64)).unwrap_or(Json::Null))]),
    }
}

#[test]
fn author_ui_import_fixtures() {
    let s = k5();
    let trim = s.iter().find(|x| x.contains("\"id\":\"local.trim\"")).unwrap().clone();
    let mut cases: Vec<(&str, String)> = Vec::new();
    for x in &s {
        let id = x.split("\"id\":\"").nth(1).unwrap().split('"').next().unwrap();
        cases.push((Box::leak(format!("k5:{id}").into_boxed_str()), x.clone()));
    }
    cases.push(("trim-v2", trim.replace("\"version\":\"1.0.0\"", "\"version\":\"1.1.0\"").replace("trim()", "trim() ")));
    cases.push(("bad-output", trim.replace("\"output\":\"copyText\"", "\"output\":\"clipboardAll\"")));
    cases.push(("dup-key", trim.replace("\"tier\":\"normal\"", "\"tier\":\"normal\",\"tier\":\"normal\"")));
    cases.push(("unknown-field", trim.replace("\"assets\":[]", "\"assets\":[],\"autorun\":true")));
    cases.push(("extra-top-level", format!("{trim}run({{}});\n")));
    cases.push(("eval-in-body", trim.replace("async function run(ctx) {\n", "async function run(ctx) {\n  eval(\"1\");\n")));
    cases.push(("sdk-1.9", trim.replace("\"sdk\":\"1.0\"", "\"sdk\":\"1.9\"")));
    let mut out = Vec::new();
    for (name, text) in &cases {
        out.push(Json::obj([("name", Json::str(*name)), ("text", Json::str(text.clone())), ("result", outcome(text))]));
    }
    let json = encode_jcs(&Json::Arr(out)) + "\n";
    // Runtime value first: a shared target directory can hold a binary built for another clone.
    let root = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| env!("CARGO_MANIFEST_DIR").to_string());
    let path = std::path::Path::new(&root).join("../ui/test/fixtures/import.json");
    if std::env::var("CS_UI_FIXTURES").as_deref() == Ok("write") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &json).unwrap();
    }
    let have = std::fs::read_to_string(&path).expect("ui/test/fixtures/import.json (write with CS_UI_FIXTURES=write)");
    assert_eq!(have, json, "the author UI fixture is out of date");
}

/// P3-06 F-08: the author UI echoes a field path only when every segment is a manifest key
/// (author.js TOP/SUB). Those tables must be exactly the keys the import contract accepts,
/// read from both sources, so neither side can drift alone.
#[test]
fn author_field_table_matches_the_import_contract() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let js = std::fs::read_to_string(root.join("ui/src/author.js")).unwrap();
    let rs = std::fs::read_to_string(root.join("contract/src/package.rs")).unwrap();
    let strings = |s: &str| -> std::collections::BTreeSet<String> { s.split('"').skip(1).step_by(2).map(String::from).collect() };
    let js_list = |name: &str| { let i = js.find(&format!("const {name} = [")).unwrap(); let t = &js[i..]; strings(&t[..t.find("];").unwrap()]) };
    let rs_top = { let i = rs.find("const TOP: [&str; ").unwrap(); let t = &rs[i..]; let t = &t[t.find("= [").unwrap()..]; strings(&t[..t.find("];").unwrap()]) };
    // Every nested key: the slices passed to exact_keys and the per-type optional keys.
    let mut rs_sub = std::collections::BTreeSet::new();
    for (i, _) in rs.match_indices("exact_keys(") { let t = &rs[i..]; rs_sub.extend(strings(&t[t.find("&[").unwrap()..t.find(")?").unwrap()])); }
    let opt = { let i = rs.find("let optional: &[&str] = match ty").unwrap(); let t = &rs[i..]; &t[..t.find(";\n").unwrap()] };
    rs_sub.extend(strings(opt).into_iter().filter(|k| k != "choice" && k != "secret"));
    assert_eq!(js_list("TOP"), rs_top, "author.js TOP");
    assert_eq!(js_list("SUB"), rs_sub, "author.js SUB vs the contract's nested keys");
}
