//! P25-06: nothing the author tools hand back for an external model carries the user's content.
//! Synthetic markers are put where real content would be: string literals, comments, an
//! identifier, the manifest's name and description, a setting's label and default, a
//! credential-looking literal, the file's name and its directory. For a spread of mistakes the
//! repair prompt (library and `cs-check --prompt`) and the fact the author screen builds its
//! own prompt from hold none of them. The guides ask for fictional examples, and the copyable
//! feedback sample in the practice set is exactly what the checker prints for its mistake.
use cs_checks::author::{check_text, host_import_fact};
use cs_contract::json::{encode_jcs, Json};
use std::path::Path;

const MARKS: [&str; 8] = ["P25BODYMARK正文", "P25COMMENTMARK", "p25IdentMark", "P25NAMEMARK", "P25DESCMARK", "P25LABELMARK", "sk-P25SYNTHETICKEY0000", "P25DIRMARK"];

fn base() -> String {
    let t = cs_fixtures::k5_samples(&cs_fixtures::design_dir()).into_iter().find(|x| x.contains("\"id\":\"local.trim\"")).unwrap();
    t.replace("去掉首尾空白", "P25NAMEMARK").replace("保留正文内部的空格和换行", "P25DESCMARK")
        .replace("\"settings\":[]", "\"settings\":[{\"key\":\"note\",\"label\":\"P25LABELMARK\",\"type\":\"text\",\"default\":\"sk-P25SYNTHETICKEY0000\"}]")
        .replace("async function run(ctx) {\n", "async function run(ctx) {\n  // P25COMMENTMARK\n  const sample = \"P25BODYMARK正文\";\n")
}

fn variants() -> Vec<(&'static str, String)> {
    let b = base();
    vec![
        ("global", b.replace("  const sample", "  const x = new p25IdentMark();\n  const sample")),
        ("set", b.replace("  const sample", "  const seen = new Set();\n  const sample")),
        ("random", b.replace("  const sample", "  const r = Math.random();\n  const sample")),
        ("output", b.replace("\"output\":\"copyText\"", "\"output\":\"p25IdentMark\"")),
        ("result", b.replace("\"output\":\"copyText\"", "\"output\":\"panel\"")),
        ("capability", b.replace("  const sample", "  await ctx.ui.ask({ title: \"P25BODYMARK正文\", fields: [] });\n  const sample")),
        ("extra-top", format!("{b}p25IdentMark();\n")),
        ("unknown-field", b.replace("\"assets\":[]", "\"assets\":[],\"P25DESCMARK\":true")),
    ]
}

#[test]
fn p25_repair_prompts_and_screen_facts_carry_no_content() {
    let dir = std::env::temp_dir().join(format!("cs-p25-P25DIRMARK-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut prompts = 0;
    let mut facts = vec![];
    for (name, t) in variants() {
        let r = check_text(&t);
        assert!(!r.findings.is_empty(), "{name}: the variant has a finding");
        let mut out = vec![r.repair_prompt().unwrap()];
        // The fact stays on this device (the author's own screen may name the field they
        // wrote); the prompt the screen builds from it is checked in ui/test/prompt-p25.test.js.
        let fact = host_import_fact(&t);
        let mut shown = fact.clone();
        if let Json::Obj(kv) = &mut shown { kv.retain(|(k, _)| k != "field"); }
        out.push(encode_jcs(&shown));
        facts.push(Json::obj([("name", Json::str(name)), ("fact", fact), ("text", Json::str(t.clone()))]));
        let p = dir.join(format!("P25DIRMARK-{name}.vps"));
        std::fs::write(&p, &t).unwrap();
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_cs-check")).arg("--prompt").arg(&p).output().unwrap();
        let cli = String::from_utf8(o.stdout).unwrap();
        assert!(cli.contains("请依照 vPaste 脚本格式 1"), "{name}: {cli}");
        out.push(cli);
        for x in &out { for m in MARKS { assert!(!x.contains(m), "{name}: {m} in {x}"); } }
        prompts += 1;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(prompts, 8);
    let fixture = Json::obj([("marks", Json::Arr(MARKS.iter().map(|m| Json::str(*m)).collect())), ("cases", Json::Arr(facts))]);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/prompt.json");
    let text = encode_jcs(&fixture) + "\n";
    if std::env::var("CS_UI_FIXTURES").as_deref() == Ok("write") { std::fs::write(&path, &text).unwrap(); }
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "ui/test/fixtures/prompt.json is stale: rerun with CS_UI_FIXTURES=write");
}

#[test]
fn p25_guides_ask_for_fictional_examples_and_the_feedback_sample_is_current() {
    let d = cs_fixtures::design_dir();
    let short = cs_fixtures::read(&d, "vPaste脚本生成说明-简版.md");
    assert!(short.contains("使用虚构例子"), "the short guide tells the model the user gives fictional examples");
    assert!(short.contains("不含脚本内容、文件名或路径"), "the short guide says what the revision prompt leaves out");
    for g in [&short, &cs_fixtures::read(&d, "vPaste脚本生成规范.md")] {
        // A phrase may appear only as something the guide tells the model NOT to ask for.
        for bad in ["粘贴真实", "提供密钥", "发送密钥", "附上日志", "完整路径发给"] {
            for (i, _) in g.match_indices(bad) {
                let before: String = g[..i].chars().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect();
                assert!(before.contains('不'), "{bad} without a negation: …{before}{bad}");
            }
        }
    }
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/author-practice");
    let sample = std::fs::read_to_string(dir.join("FEEDBACK-SAMPLE.md")).unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_cs-check")).arg("--prompt").arg(dir.join("p01-error.vps")).output().unwrap();
    let prompt = String::from_utf8(o.stdout).unwrap();
    assert!(sample.contains(prompt.trim_end()), "FEEDBACK-SAMPLE.md holds what cs-check --prompt prints now");
    for m in MARKS { assert!(!sample.contains(m)); }
    assert!(sample.contains("虚构") && sample.contains("不要粘贴真实正文"));
}
