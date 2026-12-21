//! P42 with the real child: the host's replace action after a bound tool's run, frozen at the
//! start; the script sees no glossary at all.
mod common;
use common::*;
use cs_contract::json::{encode_jcs, Json};
use cs_harness::samples::*;
use cs_personal::glossary::*;
use cs_personal::{Experiments, Personal};

fn tidy() -> String { std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/text/packages/example.tidy.vps")).unwrap() }
const INPUT: &str = "  周会  \n\n\n  行动项：发周报  \nvpaste 上下文窗口\n";

fn out(r: SampleRun) -> String { match r { SampleRun::Output(o) => o, x => panic!("{x:?}") } }

#[test]
fn p42_bound_glossary_applies_after_the_run_and_the_script_sees_nothing() {
    let d = fresh("p42-run");
    let mut p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    let terms = p.glossary_create("合成术语", &[e("上下文窗口", "context window")]).unwrap();
    let brand = p.glossary_create("品牌名称", &[e("vpaste", "vPaste")]).unwrap();
    let fixed = p.glossary_create("固定替换", &[e("周会", "周例会"), e("发周报", "提交周报")]).unwrap();
    for g in [terms, brand, fixed] { p.glossary_bind(g, &Target::Tool("i-tidy".into())).unwrap(); }
    // Frozen at the start; an edit during the run does not reach it.
    let frozen = p.glossary_freeze("i-tidy", None).unwrap();
    let rev = p.glossary(fixed).unwrap().revision;
    p.glossary_edit(fixed, rev, "固定替换", &[e("周会", "全员会")]).unwrap();
    let raw = out(run_sample(&exe(), &d, "g1", &SampleCase { package: &tidy(), input: INPUT, settings: None, run_ms: 5000 }));
    assert_eq!(raw, "周会\n\n行动项：发周报\nvpaste 上下文窗口\n", "the script's own output, untouched by glossaries");
    let (fin, n) = frozen.apply(&raw).unwrap();
    assert_eq!(fin, "周例会\n\n行动项：提交周报\nvPaste context window\n");
    assert_eq!(n, 4);
    // The script has no way to see a glossary, a path or the store.
    let probe = tidy().replace("const text = ctx.input.text;", "const text = [typeof ctx.glossary, typeof ctx.storage, Object.keys(ctx).sort().join(',')].join('|') + '\\n'; return { type: 'text', text };");
    let seen = out(run_sample(&exe(), &d, "g2", &SampleCase { package: &probe, input: "x", settings: None, run_ms: 5000 }));
    assert!(seen.starts_with("undefined|undefined|"), "{seen}");
    assert!(!seen.contains("glossar"), "{seen}");
    // Fixture for the offline glossary page.
    let fx = Json::obj(vec![
        ("input", Json::str(INPUT)), ("scriptOutput", Json::str(&raw)), ("final", Json::str(&fin)), ("count", Json::Int(n as i64)), ("ctxKeys", Json::str(seen.trim())),
    ]);
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/glossary.json");
    let text = encode_jcs(&fx) + "\n";
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "glossary.json drifted");
}
