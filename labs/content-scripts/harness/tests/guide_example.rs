//! P9-04: the complete example in the short generation guide (vPaste脚本生成说明-简版.md)
//! runs in the lab host on both engines, live and replayed: a choice setting with its
//! default, ui.progress, and a panel result. The guide's example is read from the private
//! design copy, so the guide cannot drift from what actually runs.
use cs_harness::*;

fn example() -> String {
    let g = cs_fixtures::read(&cs_fixtures::design_dir(), "vPaste脚本生成说明-简版.md");
    let s = &g[g.find("## 完整示例").unwrap()..];
    let s = &s[s.find("```javascript\n").unwrap() + 14..];
    s[..s.find("```").unwrap()].to_string()
}
fn run(c: &Case) -> Outcome { on_both_engines(&example(), c, "85") }
fn items(o: &Outcome) -> Vec<(String, String)> { o.items.iter().map(|i| (i.label.clone(), i.text.clone())).collect() }

#[test]
fn the_guide_example_splits_numbers_and_shows_panel_rows() {
    let o = run(&Case::new("guide-split", "甲\n 乙 \n\n丙"));
    assert_eq!(o.end, "OK");
    assert_eq!(items(&o), [("第 1 项", "甲"), ("第 2 项", "乙"), ("第 3 项", "丙")].map(|(a, b)| (a.to_string(), b.to_string())));
    assert_eq!(o.stages.iter().filter(|s| s.stage == "progress" && s.status == "shown").count(), 4);
    assert_eq!(o.clipboard.text, "old", "a panel never writes the clipboard by itself");
}

#[test]
fn the_guide_example_with_nothing_to_split_shows_one_empty_row() {
    let o = run(&Case::new("guide-empty", "\n \n"));
    assert_eq!(o.end, "OK");
    assert_eq!(items(&o), [("结果".to_string(), String::new())]);
}
