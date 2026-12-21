//! P34: bounded local recognition, the capability map and zero extra reads.
use cs_personal::detect::*;
use std::time::{Duration, Instant};

const ON: Gate = Gate { paused: false, excluded: false, password: false, temporary: false, may_read_body: true };
fn b() -> Budget { Budget { time: Duration::from_secs(1), ..Budget::default() } }
fn cats(t: &str) -> Vec<&'static str> {
    match detect(&Probe::Text { text: Some(t), complete: true }, ON, b()) {
        Features::Found { cats, .. } => cats.iter().map(|c| c.key()).collect(),
        Features::Quiet(q) => panic!("{t:?}: {q:?}"),
    }
}

#[test]
fn p34_text_judgements_and_look_alikes() {
    assert_eq!(cats("https://example.test/a?id=1"), ["url"]);
    assert_eq!(cats("  http://example.test:8080/x  "), ["url"]);
    for t in ["hxxps://example.test/a", "https:/example.test", "https://", "https://exa mple.test", "https://例子.测试/a", "example.test/a",
              "https://user@example.test/", "https://example", "看这个 https://example.test/a", "https://-bad-.test/", "https://example.test/\nhttps://example.test/b"] {
        assert!(!cats(t).contains(&"url"), "{t:?}");
    }
    assert_eq!(cats("{\"a\": 1, \"b\": [1, 2]}"), ["json"]);
    assert_eq!(cats("[1, 2, 3]"), ["json"]);
    assert_eq!(cats("{\n  \"a\": \"}\"\n}"), ["json", "multiline"], "overlap kept, json first");
    for t in ["{\"a\": 1, \"b\": [1, 2", "{a: 1}", "[1, 2,]", "} {", "{\"a\": \"x}", "{} {}"] { assert!(!cats(t).contains(&"json"), "{t:?}"); }
    assert_eq!(cats("周会改到周四下午三点，请大家提前准备。"), Vec::<&str>::new());
    assert_eq!(cats("fn main() {\n    println!(\"hi\");\n}\n"), ["multiline"]);
    assert_eq!(cats("一行\n\n\n"), Vec::<&str>::new(), "one non-empty line is not multi-line");
    assert_eq!(cats("  \n\t\n"), Vec::<&str>::new());
    assert_eq!(cats(""), Vec::<&str>::new());
}

#[test]
fn p34_files_use_metadata_only() {
    let f = |t: &[&str]| detect(&Probe::Files { file_types: t, complete: true }, ON, b());
    let found = |cs: &[Cat]| Features::Found { cats: cs.iter().copied().collect(), metadata_only: true };
    assert_eq!(f(&["image/png", "image/jpeg"]), found(&[Cat::Images]));
    assert_eq!(f(&["image/png"]), found(&[]), "one image is not several");
    assert_eq!(f(&["image/png", "application/pdf"]), found(&[]), "mixed files: plain list");
    assert_eq!(detect(&Probe::Files { file_types: &["image/png"; 300], complete: true }, ON, b()), Features::Quiet(Quiet::Degraded("tooMany")));
    assert_eq!(detect(&Probe::Files { file_types: &["image/png", "image/png"], complete: false }, ON, b()), Features::Quiet(Quiet::Degraded("incomplete")));
}

#[test]
fn p34_policy_wins_and_without_read_permission_only_metadata() {
    let t = Probe::Text { text: Some("https://example.test/"), complete: true };
    for (g, w) in [(Gate { password: true, ..ON }, "password"), (Gate { paused: true, ..ON }, "paused"), (Gate { excluded: true, ..ON }, "excluded"), (Gate { temporary: true, ..ON }, "temporary")] {
        assert_eq!(detect(&t, g, b()), Features::Quiet(Quiet::Policy(w)));
    }
    assert_eq!(detect(&t, Gate { may_read_body: false, ..ON }, b()), Features::Found { cats: Default::default(), metadata_only: true });
}

#[test]
fn p34_budgets_degrade_to_the_plain_list() {
    let big = "a\n".repeat(40_000);
    assert_eq!(detect(&Probe::Text { text: Some(&big), complete: true }, ON, b()), Features::Quiet(Quiet::Degraded("tooLarge")));
    let mid = "{\"k\": [".to_string() + &"1, ".repeat(10_000) + "1]}";
    assert_eq!(detect(&Probe::Text { text: Some(&mid), complete: true }, ON, Budget { time: Duration::ZERO, ..b() }), Features::Quiet(Quiet::Degraded("timeout")));
    assert_eq!(detect(&Probe::Text { text: Some("https://example.test/"), complete: false }, ON, b()), Features::Quiet(Quiet::Degraded("incomplete")));
    assert_eq!(detect(&Probe::Text { text: None, complete: true }, ON, b()), Features::Quiet(Quiet::Degraded("noText")));
}

#[test]
fn p34_capabilities_bind_identity_and_version_never_names() {
    let map = capabilities();
    let id = |install: &'static str, origin: &'static str, id: &'static str, version: &'static str, digest: &'static str| Ident { install, origin, id, version, digest };
    assert_eq!(fits(&map, &id("a", "curated:官方精选", "example.link", "1.4.2", "x")), [Cat::Url]);
    assert!(fits(&map, &id("a", "curated:官方精选", "example.link", "2.0.0", "x")).is_empty(), "incompatible version");
    assert!(fits(&map, &id("a", "curated:别的来源", "example.link", "1.0.0", "x")).is_empty(), "other source");
    assert!(fits(&map, &id("a", "private", "example.tidy", "1.0.0", "demo:example.tidy@1.0.0")).is_empty(), "unverified source, same id and digest");
    assert!(fits(&map, &id("a", "local", "example.tidy", "1.0.0", "demo:changed")).is_empty(), "local tool with other code");
    assert_eq!(fits(&map, &id("a", "local", "example.tidy", "1.0.0", "demo:example.tidy@1.0.0")), [Cat::Multiline]);
    assert!(fits(&map, &id("a", "curated:官方精选", "example.unknown", "1.0.0", "x")).is_empty(), "unknown tool keeps the plain list");
    // The map holds identities only: no name or description field.
    let raw = CAPABILITIES_JSON;
    assert!(!raw.contains("\"name\"") && !raw.contains("\"description\""));
}

#[test]
fn p34_reasons_never_echo_the_input() {
    let map = capabilities();
    let tools = [Ident { install: "i-url", origin: "curated:官方精选", id: "example.link", version: "1.0.0", digest: "x" }];
    let secret = "https://example.test/reset?token=abcdef0123456789";
    let f = detect(&Probe::Text { text: Some(secret), complete: true }, ON, b());
    let r = recommend(&map, &f, &tools);
    assert_eq!(r, [("i-url".to_string(), "像一个网址")]);
    let j = cs_contract::json::encode_jcs(&to_json(&f, &r));
    assert!(!j.contains("example.test") && !j.contains("token"), "{j}");
}

struct Counted(usize);
impl Source for Counted { fn read(&mut self) -> Option<String> { self.0 += 1; Some("{\"a\": 1}".into()) } }

#[test]
fn p34_zero_extra_reads_and_off_is_the_old_behaviour() {
    for on in [false, true] {
        let mut s = Counted(0);
        let (text, f) = host_open(&mut s, ON, on, b());
        assert_eq!(s.0, 1, "one read, the one the selector always did (on = {on})");
        assert_eq!(text.as_deref(), Some("{\"a\": 1}"));
        assert_eq!(matches!(f, Features::Quiet(Quiet::Off)), !on);
    }
    for g in [Gate { paused: true, ..ON }, Gate { excluded: true, ..ON }, Gate { password: true, ..ON }] {
        let mut s = Counted(0);
        let (text, f) = host_open(&mut s, g, true, b());
        assert_eq!((s.0, text), (0, None), "policy: nothing read");
        assert!(matches!(f, Features::Quiet(Quiet::Policy(_))));
    }
}

#[test]
fn p34_latency_stays_small() {
    let cases = [("paragraph", "周会改到周四下午三点，请大家提前准备。".to_string()), ("url", "https://example.test/a?id=1".into()),
        ("json", "{\"a\": 1, \"b\": [1, 2]}".into()), ("json-60k", format!("[{}1]", "1, ".repeat(20_000))), ("lines-60k", "一行文字\n".repeat(4_500))];
    let mut out = String::from("case\tbytes\tresult\tmicros(max of 20)\n");
    for (n, t) in &cases {
        let mut worst = Duration::ZERO; let mut last = None;
        for _ in 0..20 { let s = Instant::now(); let f = detect(&Probe::Text { text: Some(t), complete: true }, ON, Budget::default()); worst = worst.max(s.elapsed()); last = Some(f); }
        out += &format!("{n}\t{}\t{:?}\t{}\n", t.len(), last.unwrap(), worst.as_micros());
        assert!(worst < Duration::from_millis(50), "{n}");
    }
    if let Some(p) = std::env::var_os("CS_P34_LATENCY") { std::fs::write(p, out).unwrap(); }
}
