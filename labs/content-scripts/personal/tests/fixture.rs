//! P31-05: the one offline demo data file. The Rust side writes ui/test/fixtures/personal.json
//! (CS_FIXTURES_WRITE=1) and otherwise checks it is current; ui/tools/personal-data.js turns it
//! into the preview module, and a UI test checks that module against this file.
use cs_contract::json::{encode_jcs, Json};
use cs_personal::demo;

pub fn build() -> Json {
    Json::obj(vec![
        ("five", Json::Arr(demo::five())),
        ("thirty", Json::Arr(demo::thirty())),
        ("inputs", demo::inputs()),
        ("recommend", Json::obj(vec![("five", per(&demo::five())), ("thirty", per(&demo::thirty()))])),
    ])
}

fn per(tools: &[Json]) -> Json {
    let inputs = demo::inputs();
    Json::Obj(inputs.as_obj().unwrap().iter().map(|(k, v)| (k.clone(), demo::recommendation(tools, v))).collect())
}

#[test]
fn personal_fixture_is_current() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/test/fixtures/personal.json");
    let text = encode_jcs(&build()) + "\n";
    if std::env::var_os("CS_FIXTURES_WRITE").is_some() { std::fs::write(&path, &text).unwrap(); }
    assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), text, "ui/test/fixtures/personal.json drifted: rerun with CS_FIXTURES_WRITE=1 after checking");
}

#[test]
fn thirty_has_the_cases_the_stages_need() {
    let t = demo::thirty();
    let s = |v: &Json, k: &str| v.get(k).and_then(Json::as_str).unwrap_or("").to_string();
    let tidy: Vec<&Json> = t.iter().filter(|v| s(v, "id") == "example.tidy").collect();
    assert_eq!(tidy.len(), 2, "same name and id, two sources");
    assert_ne!(s(tidy[0], "source"), s(tidy[1], "source"));
    assert_ne!(s(tidy[0], "install"), s(tidy[1], "install"));
    assert!(t.iter().any(|v| v.get("update").is_some()), "a second version offered");
    assert!(t.iter().any(|v| v.get("missing").and_then(Json::as_arr).map(|a| !a.is_empty()).unwrap_or(false)), "a missing service");
    for k in ["text", "files", "image"] { assert!(t.iter().any(|v| encode_jcs(v.get("input").unwrap()).contains(k)), "{k}"); }
    let installs: std::collections::BTreeSet<String> = t.iter().map(|v| s(v, "install")).collect();
    assert_eq!(installs.len(), 30, "install identities are unique");
}
