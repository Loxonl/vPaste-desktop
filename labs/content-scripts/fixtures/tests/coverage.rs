//! Pre-review guard: every item of the four V3/V4 vector sets is named by at least one test
//! (as the string literal "id" in a Rust test file or a UI test). A structure check alone
//! (vectors.rs) does not count as a binding. Exemptions carry their reason and owner.
use cs_fixtures::*;
use std::path::{Path, PathBuf};

/// Items no lab test can run, with why and who owns them.
const EXEMPT: &[(&str, &str)] = &[
    ("link-ordinary", "2.0 链接预览队列，没有内容脚本参与；归 2.0 集成方（G-PR-1）"),
];

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if p.is_dir() {
            if name != "target" && name != "node_modules" && !(name == "fixtures" && dir.ends_with("test")) { files(&p, out); }
        } else if (p.extension().is_some_and(|x| x == "rs") && p.parent().is_some_and(|d| d.ends_with("tests")) && name != "coverage.rs")
            || (name.ends_with(".test.js")) {
            out.push(p);
        }
    }
}

#[test]
fn every_vector_item_is_named_by_a_test() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut paths = Vec::new();
    files(root, &mut paths);
    assert!(paths.len() > 20, "test files found: {}", paths.len());
    let text: String = paths.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect::<Vec<_>>().join("\n");
    let v = load_vectors(&design_dir());
    let mut missing = Vec::new();
    for (set, s) in [("samples", &v.samples), ("frames", &v.frames), ("traces", &v.traces), ("boundaries", &v.boundaries)] {
        for item in items(s) {
            let id = item.get("id").and_then(cs_contract::json::Json::as_str).unwrap();
            let named = text.contains(&format!("\"{id}\"")) || text.contains(&format!("'{id}'"));
            if !named && !EXEMPT.iter().any(|(e, _)| *e == id) { missing.push(format!("{set}/{id}")); }
        }
    }
    assert!(missing.is_empty(), "vector items with no test naming them: {missing:?}");
    for (id, why) in EXEMPT {
        assert!(!why.is_empty());
        assert!(!text.contains(&format!("\"{id}\"")), "{id} is exempt but now named by a test; drop the exemption");
    }
}
