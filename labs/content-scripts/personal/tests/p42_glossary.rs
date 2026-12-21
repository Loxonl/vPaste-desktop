//! P42: literal longest-match glossaries, limits, bindings, freezing, checkpoint C.
use cs_personal::glossary::*;
use cs_personal::{Experiments, Personal};

fn lib(tag: &str) -> (std::path::PathBuf, Personal) {
    let d = std::env::temp_dir().join(format!("cs-p42-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let p = Personal::open(&d.join("history.sqlite"), Experiments::all()).unwrap();
    (d, p)
}
fn r(es: &[Entry], t: &str) -> String { replace(es, t).unwrap().0 }

#[test]
fn p42_matching_rules() {
    // Longest at the same position, left to right, case-sensitive.
    let es = [e("云", "Cloud"), e("云端", "Cloud Side"), e("vpaste", "错"), e("vPaste", "vPaste（剪贴板）")];
    assert_eq!(r(&es, "云端和云，vPaste 不是 VPASTE"), "Cloud Side和Cloud，vPaste（剪贴板） 不是 VPASTE");
    // One pass: a replacement is not matched again (no recursion, no chains).
    let es = [e("甲", "乙"), e("乙", "丙")];
    assert_eq!(r(&es, "甲乙"), "乙丙");
    assert_eq!(r(&[e("a", "aa")], "aaa"), "aaaaaa", "growth stays linear");
    // Overlap: leftmost wins.
    assert_eq!(r(&[e("ab", "X"), e("bc", "Y")], "abc"), "Xc");
    // Line ends are literal.
    assert_eq!(r(&[e("\r\n", "\n")], "a\r\nb\r\n"), "a\nb\n");
    assert_eq!(r(&[e("周会\n", "")], "周会\n周报\n"), "周报\n", "explicit empty value deletes");
    assert_eq!(validate(&[e("周会\n", "")]).unwrap(), ["周会\n"]);
    // No regular expressions: special characters are just text.
    assert_eq!(r(&[e(".*", "全部")], "a.*b"), "a全部b");
    assert_eq!(replace(&[e("x", "y")], "").unwrap(), (String::new(), 0));
}

#[test]
fn p42_limits_refuse_the_whole_operation() {
    assert_eq!(validate(&[e("", "x")]), Err(GlossaryError::EmptyKey(0)));
    assert_eq!(validate(&[e("a", "1"), e("a", "2")]), Err(GlossaryError::DuplicateKey("a".into())));
    assert_eq!(validate(&[e(&"长".repeat(KEY_MAX + 1), "x")]), Err(GlossaryError::KeyTooLong(0)));
    assert_eq!(validate(&[e("k", &"v".repeat(VALUE_MAX + 1))]), Err(GlossaryError::ValueTooLong(0)));
    let many: Vec<Entry> = (0..=MAX_ENTRIES).map(|i| e(&format!("k{i}"), "v")).collect();
    assert_eq!(validate(&many), Err(GlossaryError::TooManyEntries));
    let big: Vec<Entry> = (0..100).map(|i| e(&format!("{i:03}{}", "键".repeat(150)), &"值".repeat(150))).collect();
    assert_eq!(validate(&big), Err(GlossaryError::TooLarge));
    let grow = [e("a", &"很长的替换".repeat(150))];
    let input = "a".repeat(200);
    assert!(matches!(replace(&grow, &input), Err(GlossaryError::Growth { .. })), "nothing returned, nothing partial");
}

#[test]
fn p42_crud_search_and_stale_edits() {
    let (d, mut p) = lib("crud");
    let a = p.glossary_create("合成术语", &[e("上下文窗口", "context window"), e("令牌", "token")]).unwrap();
    assert_eq!(p.glossary_create("合成术语", &[]), Err(GlossaryError::DuplicateName));
    assert_eq!(p.glossary_create("坏表", &[e("", "x")]), Err(GlossaryError::EmptyKey(0)));
    let b = p.glossary_copy(a, "合成术语（副本）").unwrap();
    let g = p.glossary(b).unwrap();
    p.glossary_edit(b, g.revision, "品牌名称", &[e("vpaste", "vPaste")]).unwrap();
    assert_eq!(p.glossary_edit(b, g.revision, "又改", &[]), Err(GlossaryError::Stale));
    assert_eq!(p.glossary_search("token").unwrap().iter().map(|g| g.id).collect::<Vec<_>>(), [a]);
    assert_eq!(p.glossary_search("品牌").unwrap().len(), 1);
    let off = Personal::open(&d.join("history.sqlite"), Experiments::none());
    assert_eq!(off.unwrap().glossary_create("x", &[]), Err(GlossaryError::Off));
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn p42_checkpoint_c_shared_glossary_unbind_and_delete_impact() {
    let (d, mut p) = lib("ckc");
    let g = p.glossary_create("固定替换", &[e("周会", "周例会"), e("发周报", "提交周报")]).unwrap();
    let (tidy, dedupe) = (Target::Tool("i-tidy".into()), Target::Tool("i-dedupe".into()));
    p.glossary_bind(g, &tidy).unwrap();
    p.glossary_bind(g, &dedupe).unwrap();
    p.glossary_bind(g, &Target::Preset(7)).unwrap();
    assert_eq!(p.glossary_freeze("i-tidy", None).unwrap().glossaries.len(), 1);
    assert_eq!(p.glossary_freeze("i-dedupe", None).unwrap().glossaries.len(), 1, "two tools share one glossary");
    // A run freezes the revision; an edit during it changes nothing for that run.
    let frozen = p.glossary_freeze("i-tidy", None).unwrap();
    let rev = p.glossary(g).unwrap().revision;
    p.glossary_edit(g, rev, "固定替换", &[e("周会", "全员会")]).unwrap();
    assert_eq!(frozen.apply("周会，发周报").unwrap().0, "周例会，提交周报");
    assert_eq!(p.glossary_freeze("i-tidy", None).unwrap().apply("周会").unwrap().0, "全员会", "the next run uses the new revision");
    // Unbinding one keeps the others.
    p.glossary_unbind(g, &dedupe).unwrap();
    assert!(p.glossary_freeze("i-dedupe", None).unwrap().glossaries.is_empty());
    assert_eq!(p.glossary_bindings(g).unwrap(), vec![Target::Preset(7), tidy.clone()]);
    // Delete shows its impact first; a binding added since makes the delete stale.
    let shown = p.glossary_bindings(g).unwrap();
    p.glossary_bind(g, &dedupe).unwrap();
    assert_eq!(p.glossary_delete(g, &shown), Err(GlossaryError::Stale));
    let shown = p.glossary_bindings(g).unwrap();
    assert_eq!(shown.len(), 3);
    p.glossary_delete(g, &shown).unwrap();
    assert!(p.glossary_freeze("i-tidy", Some(7)).unwrap().glossaries.is_empty());
    assert!(p.glossary_bindings(g).unwrap().is_empty());
    drop(p);
    std::fs::remove_dir_all(&d).unwrap();
}
