//! P23-05: every simulated service is marked as simulated where the user and the record see
//! it, and a missing capability ends in CAPABILITY_MISSING with nothing handed over, for PDF,
//! translate, mail and the local tool, through the real script and the shared host on both
//! engines. A simulation never stands in for a local tool. Writes p23-marks.tsv to CS_P23_OUT.
use cs_contract::json::{parse, Json, ParseOptions};
use cs_fixtures::*;
use cs_harness::*;
use cs_tool::{Binding, ToolScript};

fn sample(id: &str) -> String { k5_samples(&design_dir()).into_iter().find(|s| s.contains(&format!("\"id\":\"{id}\""))).unwrap() }
fn sim_stages(o: &Outcome) -> Vec<String> { o.stages.iter().filter(|s| s.status == "simulated").map(|s| s.stage.to_string()).collect() }
fn conv(o: &Outcome) -> Option<String> {
    o.stages.iter().find(|s| s.stage == "pdf" && s.status == "accepted").and_then(|s| s.detail.get("converter")).and_then(Json::as_str).map(String::from)
}
fn files(name: &str) -> Case {
    let mut c = Case::files(name, ["A", "B", "C"].iter().map(|l| CaseFile { name: format!("{l}.png"), mime: "image/png".into(), bytes: format!("png-bytes-of-{l}").into_bytes(), pages: Some(1), actual: 1 }).collect());
    c.answers = vec![Answer::Submit(Json::Arr((0..3).map(|i| Json::str(source_ref(i))).collect()))];
    c
}
fn tool_pkg() -> String {
    let m = r#"{"id":"me.toolcheck","name":"工具检查","description":"用本机已绑定的检查工具处理文字","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"high","input":["text"],"output":"panel","permissions":[{"op":"local.exec","key":"toolA"}],"settings":[],"dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  const r = await ctx.local.exec({{ key: \"toolA\", args: [], stdin: ctx.input.text }});\n  return {{ type: \"panel\", items: [{{ label: \"工具输出\", text: r.stdout }}] }};\n}}\n")
}
fn tool_case(name: &str) -> Case {
    let mut c = Case::new(name, "第一行");
    c.tool = Some(ToolScript::Exit { code: 0, stdout: b"ok".to_vec(), stderr: vec![] });
    c.bindings = vec![Binding { key: "toolA".into(), platform: "windows".into(), publisher: "Synthetic Ltd".into(), version: "1.0.0".into(), fingerprint: "f1".repeat(32), object: "synthetic-tool-A".into() }];
    c.trust = TrustAct::Trust;
    c
}

#[test]
fn p23_simulation_marks_and_missing_capabilities() {
    let mut rows = vec!["能力\t路径\t结束\t交付\t模拟标记\t交出\t写入".to_string()];
    let mut row = |cap: &str, path: &str, o: &Outcome, mark: String| {
        rows.push(format!("{cap}\t{path}\t{}\t{}\t{mark}\t{:?}\t{}", o.end, o.delivery, o.received, o.saved.len()));
    };
    // PDF: the simulation is marked on the converter and the product; missing → nothing saved.
    let mut c = files("p23-pdf-sim"); c.mode = RunMode::Simulation;
    let o = on_both_engines(&sample("example.pdf"), &c, "p23m");
    assert_eq!((o.end.as_str(), conv(&o).as_deref(), o.saved.len()), ("OK", Some("simulated"), 0));
    row("PDF", "模拟", &o, format!("converter={}", conv(&o).unwrap()));
    let mut c = files("p23-pdf-none"); c.converter = ConverterChoice::None;
    let o = on_both_engines(&sample("example.pdf"), &c, "p23m");
    assert_eq!((o.end.as_str(), o.delivery, o.saved.len()), ("CAPABILITY_MISSING", "none", 0));
    row("PDF", "缺转换器", &o, "-".into());
    // Translate.
    let mut c = Case::new("p23-tr-sim", "周五交付"); c.mode = RunMode::Simulation; c.answers = vec![Answer::Submit(Json::str("once"))];
    let o = on_both_engines(&sample("example.translate"), &c, "p23m");
    assert_eq!((o.end.as_str(), o.received), ("OK", [0, 0]));
    let m = sim_stages(&o);
    row("翻译", "模拟", &o, m.join(","));
    assert!(m.contains(&"service".to_string()) && m.contains(&"deliver".to_string()), "{m:?}");
    let mut c = Case::new("p23-tr-none", "周五交付"); c.bind = vec!["token".into()]; c.translate = None;
    let o = on_both_engines(&sample("example.translate"), &c, "p23m");
    assert_eq!((o.end.as_str(), o.delivery, o.received), ("CAPABILITY_MISSING", "none", [0, 0]));
    row("翻译", "缺服务", &o, "-".into());
    // Mail.
    let mut c = Case::new("p23-mail-sim", "周报"); c.mode = RunMode::Simulation;
    c.answers = vec![Answer::Submit(parse(r#"{"recipient":"a@example.invalid"}"#, &ParseOptions::WIRE).unwrap())]; c.previews = vec![PreviewAct::Confirm];
    let o = on_both_engines(&sample("example.mail"), &c, "p23m");
    assert_eq!((o.end.as_str(), o.received), ("OK", [0, 0]));
    assert!(sim_stages(&o).contains(&"send".to_string()) && sim_stages(&o).contains(&"deliver".to_string()));
    row("邮件", "模拟", &o, sim_stages(&o).join(","));
    let mut c = Case::new("p23-mail-none", "周报"); c.mode = RunMode::Simulation; c.mail = None;
    c.answers = vec![Answer::Submit(parse(r#"{"recipient":"a@example.invalid"}"#, &ParseOptions::WIRE).unwrap())];
    let o = on_both_engines(&sample("example.mail"), &c, "p23m");
    assert_eq!((o.end.as_str(), o.delivery, o.received), ("CAPABILITY_MISSING", "none", [0, 0]));
    row("邮件", "缺适配器", &o, "-".into());
    // Tool: no simulation stands in; missing proxy → nothing runs.
    let o = on_both_engines(&tool_pkg(), &tool_case("p23-tool-real"), "p23m");
    assert_eq!(o.end, "OK");
    row("工具", "合成工具", &o, "-".into());
    let mut c = tool_case("p23-tool-sim"); c.mode = RunMode::Simulation;
    let o = on_both_engines(&tool_pkg(), &c, "p23m");
    assert_eq!((o.end.as_str(), o.effects.len()), ("CAPABILITY_MISSING", 0));
    row("工具", "模拟（不替身）", &o, "-".into());
    let mut c = tool_case("p23-tool-none"); c.tool = None;
    let o = on_both_engines(&tool_pkg(), &c, "p23m");
    assert_eq!(o.end, "CAPABILITY_MISSING");
    row("工具", "缺代理", &o, "-".into());
    if let Ok(d) = std::env::var("CS_P23_OUT") { std::fs::write(format!("{d}/p23-marks.tsv"), rows.join("\n") + "\n").unwrap(); }
    eprintln!("{}", rows.join("\n"));
}
