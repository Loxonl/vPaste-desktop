//! P24-01: what each script can read, field by field, at selection, start, confirmation and
//! delegation, against what its manifest asks for. Read from the host's own frames to the
//! script (H→J) on both engines: a field the script never receives cannot leak from it.
//! Writes p24-fields.tsv to CS_P24_OUT.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;
use cs_services::Behavior;
use cs_tool::{Binding, ToolScript};
use std::collections::BTreeSet;

fn j(s: &str) -> Json { parse(s, &ParseOptions::WIRE).unwrap() }
fn sample(id: &str) -> String { k5_samples(&design_dir()).into_iter().find(|s| s.contains(&format!("\"id\":\"{id}\""))).unwrap() }
fn manifest(pkg: &str) -> Json { j(pkg.lines().find_map(|l| l.strip_prefix("// @manifest ")).unwrap()) }

fn paths(v: &Json, at: &str, out: &mut BTreeSet<String>) {
    match v {
        Json::Obj(o) => for (k, x) in o { paths(x, &if at.is_empty() { k.clone() } else { format!("{at}.{k}") }, out) },
        Json::Arr(a) => { if a.is_empty() { out.insert(format!("{at}[]")); } for x in a { paths(x, &format!("{at}[]"), out) } }
        _ => { out.insert(at.to_string()); }
    }
}

const SECRETS: [&str; 4] = ["synthetic-token", "synthetic-account", "synthetic-tool-A", "f1f1f1f1"];

fn row(rows: &mut Vec<String>, id: &str, pkg: &str, o: &Outcome) {
    let m = manifest(pkg);
    let inputs: Vec<&str> = m.get("input").unwrap().as_arr().unwrap().iter().filter_map(Json::as_str).collect();
    let perms: Vec<String> = m.get("permissions").unwrap().as_arr().unwrap().iter().map(|p| {
        let op = p.get("op").and_then(Json::as_str).unwrap();
        match p.get("types").and_then(Json::as_arr) { Some(t) => format!("{op}[{}]", t.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(",")), None => op.to_string() }
    }).collect();
    let secret_keys: Vec<String> = m.get("settings").unwrap().as_arr().unwrap().iter()
        .filter(|s| s.get("type").and_then(Json::as_str) == Some("secret")).map(|s| s.get("key").and_then(Json::as_str).unwrap().to_string()).collect();
    let (mut start, mut reply, mut hello) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut calls: Vec<String> = vec![];
    let mut before_start = 0;
    let mut seen_start = false;
    for f in &o.frames {
        let b = j(&f.body);
        let kind = b.get("kind").and_then(Json::as_str).unwrap_or("").to_string();
        if f.from == 'J' { if kind == "call" { calls.push(b.get("op").and_then(Json::as_str).unwrap().to_string()); } continue; }
        for s in SECRETS { assert!(!f.body.contains(s), "{id}: {s} in a host frame to the script"); }
        match kind.as_str() {
            "hello" => { if !seen_start { before_start += 1; } paths(&b, "", &mut hello); }
            "start" => {
                seen_start = true;
                let input = b.get("input").unwrap();
                let k = input.get("kind").and_then(Json::as_str).unwrap();
                assert!(inputs.contains(&k), "{id}: start input {k} not in manifest {inputs:?}");
                paths(input, "input", &mut start);
                let settings = b.get("settings").unwrap();
                for (key, _) in settings.as_obj().unwrap() { assert!(!secret_keys.contains(key), "{id}: secret setting {key} reached the script"); }
                paths(settings, "settings", &mut start);
            }
            "reply" => { if let Some(v) = b.get("value") { paths(v, "value", &mut reply); } else { paths(&b, "", &mut reply); } }
            _ => {}
        }
    }
    assert_eq!(before_start, 1, "{id}: only hello before start (selection gives the script nothing)");
    let confirm: Vec<String> = o.stages.iter().filter(|s| ["grant", "preview", "trust"].contains(&s.stage)).map(|s| format!("{} {}", s.stage, s.status)).collect();
    let fmt = |s: &BTreeSet<String>| if s.is_empty() { "-".to_string() } else { s.iter().cloned().collect::<Vec<_>>().join(" ") };
    rows.push(format!("{id}\t{}\t{}\t无（宿主选择，脚本未启动）\t{}\t{}\t{}\t{}\t{}\t{}",
        inputs.join(","), perms.join(" "), fmt(&start),
        if confirm.is_empty() { "-".into() } else { format!("宿主页面：{}；脚本无新字段", confirm.join(", ")) },
        if calls.is_empty() { "-".into() } else { calls.join(",") }, fmt(&reply),
        if secret_keys.is_empty() { "-".into() } else { format!("{} 仅宿主持有", secret_keys.join(",")) }, o.end));
}

#[test]
fn p24_fields_each_script_reads_per_phase() {
    let mut rows = vec!["脚本\t声明输入\t声明权限\t选择时\t开始时(H:start)\t确认时\t委托(J:call)\t委托回复(H:reply)\t凭据\t结束".to_string()];
    // Text, local only.
    let trim = sample("local.trim");
    row(&mut rows, "local.trim", &trim, &on_both_engines(&trim, &Case::new("p24f-trim", "  周报  "), "p24f"));
    // Translate, real, one grant; the token is bound by the host.
    let tr = sample("example.translate");
    let mut c = Case::new("p24f-translate", "周五交付");
    c.mode = RunMode::Real; c.translate = Some(Behavior::Answer); c.answers = vec![Answer::Submit(Json::str("once"))]; c.bind = vec!["token".into()];
    row(&mut rows, "example.translate", &tr, &on_both_engines(&tr, &c, "p24f"));
    // Mail, real, ask then preview.
    let mail = sample("example.mail");
    let mut c = Case::new("p24f-mail", "周报");
    c.mode = RunMode::Real; c.mail = Some(Behavior::Answer); c.bind = vec!["account".into()];
    c.answers = vec![Answer::Submit(j(r#"{"recipient":"a@example.invalid"}"#))]; c.previews = vec![PreviewAct::Confirm];
    row(&mut rows, "example.mail", &mail, &on_both_engines(&mail, &c, "p24f"));
    // PDF (simulated converter), files.
    let pdf = sample("example.pdf");
    let mut c = Case::files("p24f-pdf", ["A", "B"].iter().map(|l| CaseFile { name: format!("{l}.png"), mime: "image/png".into(), bytes: format!("png-bytes-of-{l}").into_bytes(), pages: Some(1), actual: 1 }).collect());
    c.mode = RunMode::Simulation; c.answers = vec![Answer::Submit(Json::Arr((0..2).map(|i| Json::str(source_ref(i))).collect()))];
    row(&mut rows, "example.pdf", &pdf, &on_both_engines(&pdf, &c, "p24f"));
    // Local tool, trusted, synthetic exit.
    let m = r#"{"id":"me.toolcheck","name":"工具检查","description":"用本机已绑定的检查工具处理文字","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"high","input":["text"],"output":"panel","permissions":[{"op":"local.exec","key":"toolA"}],"settings":[],"dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}],"assets":[]}"#;
    let tool = format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  const r = await ctx.local.exec({{ key: \"toolA\", args: [], stdin: ctx.input.text }});\n  return {{ type: \"panel\", items: [{{ label: \"工具输出\", text: r.stdout }}] }};\n}}\n");
    let mut c = Case::new("p24f-tool", "第一行");
    c.tool = Some(ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: vec![] });
    c.bindings = vec![Binding { key: "toolA".into(), platform: "windows".into(), publisher: "Synthetic Ltd".into(), version: "1.0.0".into(), fingerprint: "f1".repeat(32), object: "synthetic-tool-A".into() }];
    c.trust = TrustAct::Trust;
    row(&mut rows, "me.toolcheck", &tool, &on_both_engines(&tool, &c, "p24f"));
    let txt = rows.join("\n") + "\n";
    println!("{txt}");
    if let Ok(d) = std::env::var("CS_P24_OUT") { std::fs::write(std::path::Path::new(&d).join("p24-fields.tsv"), &txt).unwrap(); }
}
