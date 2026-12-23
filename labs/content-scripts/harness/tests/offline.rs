#[path = "../../catalog/tests/common/mod.rs"]
mod common;
use common::*;
use cs_catalog::library::{preview_file, Library, Origin};
use cs_checks::author;
use cs_contract::json::{parse, ParseOptions};
use cs_harness::{boundary, Case, During};
use std::path::Path;

#[test]
fn offline_author_to_saved_preview() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/text/offline");
    let data = parse(
        include_str!("../../examples/text/offline/vectors.json"),
        &ParseOptions::WIRE,
    )
    .unwrap();
    let mut files = std::fs::read_dir(&base)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "vps"))
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(files.len(), 26);
    for row in data.as_arr().unwrap() {
        let id = row.as_arr().unwrap()[0].as_str().unwrap();
        assert!(files.remove(&base.join(format!("{id}.vps"))), "{id}");
    }
    assert!(files.is_empty(), "missing vectors: {files:?}");
    let k = keys();
    for platform in ["windows", "macos"] {
        let dir = std::env::temp_dir().join(format!("offline-{}-{platform}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        cs_fixtures::remove_at_end(&dir);
        let mut lib = Library::new(&dir, platform, host(&registry()), root(&k));
        for row in data.as_arr().unwrap() {
            let row = row.as_arr().unwrap();
            let id = row[0].as_str().unwrap();
            let text = std::fs::read_to_string(base.join(format!("{id}.vps"))).unwrap();
            let check = author::check_text(&text);
            assert!(check.accepted && check.runnable, "{}", check.to_text(id));
            let preview = preview_file(text.as_bytes(), Origin::Private).unwrap();
            assert_eq!(preview.id, format!("local.{id}"));
            assert!(preview.runnable && preview.capabilities.is_empty());
            assert_eq!(preview.output, "copyText");
            let inst = lib.install(&preview).unwrap();
            lib = Library::recover(&dir, platform, host(&registry()), root(&k));
            for (n, pair) in row[2].as_arr().unwrap().iter().enumerate() {
                let pair = pair.as_arr().unwrap();
                let digest = lib.start(&inst, NOW).unwrap();
                assert_eq!(digest, preview.digest);
                let pkg = lib.read_package(&digest).unwrap();
                let mut c = Case::new(&format!("{platform}-{id}-{n}"), pair[0].as_str().unwrap());
                c.platform = platform;
                c.during = During::UserCopy("sentinel".into());
                let r = boundary::run_in_child(
                    Path::new(env!("CARGO_BIN_EXE_cs-executor")),
                    &pkg,
                    &c,
                    "offline",
                );
                let o = r.o;
                assert!(
                    boundary::real_child_problems(&r.ev).is_empty() && o.clean_eof,
                    "{:?}",
                    r.ev
                );
                if pair[1] == cs_contract::json::Json::Null {
                    assert_eq!(pair[0].as_str(), Some(""));
                    assert_eq!((o.end.as_str(), o.delivery), ("noRun", "none"));
                    assert!(o.panel.is_none());
                    lib.finish(&inst, &digest).unwrap();
                    continue;
                }
                assert_eq!(
                    (o.end.as_str(), o.delivery),
                    ("OK", "panel"),
                    "{platform}/{id}/{n}"
                );
                assert_eq!(o.panel.as_deref(), pair[1].as_str(), "{platform}/{id}/{n}");
                assert_eq!(o.clipboard.text, "sentinel");
                assert_eq!(o.received, [0, 0]);
                lib.finish(&inst, &digest).unwrap();
                println!("{platform} {id} {n} {:?}", r.ev.get("childPid"));
            }
        }
    }
}

#[test]
fn offline_permission_change_is_visible_before_install() {
    let text = include_str!("../../examples/text/offline/tasks.vps");
    let wider = text.replace(r#""permissions":[]"#, r#""permissions":[{"op":"ui"}]"#);
    let preview = preview_file(wider.as_bytes(), Origin::Private).unwrap();
    assert_eq!(preview.capabilities, ["ui"]);
    let bad = text.replace(r#""permissions":[]"#, r#""permissions":[{"op":"network"}]"#);
    assert!(!author::check_text(&bad).accepted);
    assert!(preview_file(bad.as_bytes(), Origin::Private).is_err());
}

#[test]
fn mask_long_plain_word() {
    let word = "a".repeat(24000);
    let c = Case::new("long-word", &word);
    let r = boundary::run_in_child(
        Path::new(env!("CARGO_BIN_EXE_cs-executor")),
        include_str!("../../examples/text/offline/mask.vps"),
        &c,
        "offline",
    );
    assert_eq!(r.o.end, "OK");
    assert_eq!(r.o.clipboard.text, word);
}
