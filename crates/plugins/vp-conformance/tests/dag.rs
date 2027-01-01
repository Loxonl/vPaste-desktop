use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

// Direct internal edges. Every edge of the resolved graph is checked, including
// external -> external and external -> internal, across all targets and features.
const EDGES: &[(&str, &str)] = &[
    ("contract", ""),
    ("package", "contract"),
    ("policy", "contract"),
    ("ports", "contract"),
    ("store", "contract policy"),
    ("provider", "contract ports policy"),
    ("image", "contract"),
    ("view", "contract"),
    ("runtime", "contract package"),
    ("worker-js", "runtime contract"),
    ("worker-image", "image contract"),
    ("host", "contract package policy ports store provider view"),
    ("platform-win", "contract ports"),
    ("platform-mac", "contract ports"),
    ("conformance", ""),
];

// Fail closed on new transitive crates, renamed imports and path/git substitutes.
const EXTERNAL: &str = "serde serde_core serde_derive serde_json itoa memchr zmij \
                        proc-macro2 quote syn unicode-ident static_assertions \
                        rusqlite libsqlite3-sys cc find-msvc-tools shlex pkg-config vcpkg \
                        bitflags fallible-iterator fallible-streaming-iterator hashlink smallvec \
                        hashbrown ahash cfg-if once_cell version_check zerocopy zerocopy-derive";

fn metadata() -> Value {
    // Cargo runs tests in the package directory, even when reusing a test binary.
    let output = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version=1",
            "--all-features",
            "--locked",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check(meta: &Value) -> Result<(), String> {
    let members = meta["workspace_members"].as_array().unwrap();
    let allowed: BTreeMap<_, _> = EDGES.iter().copied().collect();
    let mut names = BTreeMap::new();
    let mut internal = BTreeSet::new();
    for pkg in meta["packages"].as_array().unwrap() {
        let name = pkg["name"].as_str().unwrap();
        names.insert(pkg["id"].as_str().unwrap(), name);
        if members.contains(&pkg["id"]) {
            let short = name.strip_prefix("vp-").ok_or(name)?;
            if !internal.insert(short) || !allowed.contains_key(short) {
                return Err(format!("unexpected member {name}"));
            }
            let targets = pkg["targets"].as_array().unwrap();
            if short == "conformance" && targets.iter().any(|t| t["kind"] != json!(["test"])) {
                return Err("conformance must be test-only".into());
            }
            if short.starts_with("worker-") && !targets.iter().any(|t| t["kind"] == json!(["bin"]))
            {
                return Err(format!("{name} must be a binary"));
            }
        } else if pkg["source"] != "registry+https://github.com/rust-lang/crates.io-index"
            || !EXTERNAL.split_whitespace().any(|n| n == name)
        {
            return Err(format!("unapproved dependency {name}"));
        }
    }
    if internal.len() != allowed.len() {
        return Err("missing workspace member".into());
    }

    let nodes = meta["resolve"]["nodes"].as_array().unwrap();
    let mut graph = BTreeMap::new();
    for node in nodes {
        let id = node["id"].as_str().unwrap();
        let from = names[id];
        let mut next = vec![];
        for dep in node["deps"].as_array().unwrap() {
            // Cargo's pkg ID identifies the actual crate even for renamed imports.
            let target_id = dep["pkg"].as_str().unwrap();
            let to = names[target_id];
            next.push(target_id);
            if (to == "rusqlite" && !matches!(from, "vp-store" | "vp-conformance"))
                || (to == "libsqlite3-sys" && from != "rusqlite")
            {
                return Err(format!("forbidden edge {from} -> {to}"));
            }
            if from == "vp-conformance" {
                if dep["dep_kinds"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|k| k["kind"] != "dev")
                {
                    return Err(format!("non-test edge {from} -> {to}"));
                }
            } else if let Some(target) = to.strip_prefix("vp-") {
                let permitted = from.strip_prefix("vp-").and_then(|n| allowed.get(n));
                if !permitted.is_some_and(|list| list.split_whitespace().any(|n| n == target)) {
                    return Err(format!("forbidden edge {from} -> {to}"));
                }
            }
        }
        graph.insert(id, next);
    }
    // Guard the binary closures independently of future changes to EDGES.
    for (worker, safe) in [
        (
            "vp-worker-js",
            &["vp-runtime", "vp-package", "vp-contract"][..],
        ),
        ("vp-worker-image", &["vp-image", "vp-contract"][..]),
    ] {
        let worker_id = names.iter().find(|(_, name)| **name == worker).unwrap().0;
        let mut pending = graph[worker_id].clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            let name = names[id];
            if name.starts_with("vp-") && !safe.contains(&name) {
                return Err(format!("{worker} reaches {name}"));
            }
            if seen.insert(id) {
                pending.extend_from_slice(&graph[id]);
            }
        }
    }
    Ok(())
}

#[test]
fn workspace_dag() {
    check(&metadata()).unwrap();
}

#[test]
fn rejects_forbidden_edges_even_behind_worker_dependencies() {
    let original = metadata();
    for (from, to) in [
        ("vp-contract", "vp-policy"),
        ("vp-worker-js", "vp-image"),
        ("vp-worker-image", "vp-runtime"),
        ("vp-runtime", "vp-store"),
        ("vp-image", "vp-provider"),
        ("vp-package", "vp-ports"),
        ("vp-host", "vp-conformance"),
        ("serde_core", "vp-provider"),
        ("vp-runtime", "rusqlite"),
        ("vp-worker-image", "libsqlite3-sys"),
        ("serde_core", "rusqlite"),
    ] {
        let mut meta = original.clone();
        let id = |name: &str| {
            original["packages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == name)
                .unwrap()["id"]
                .clone()
        };
        let node = meta["resolve"]["nodes"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|n| n["id"] == id(from))
            .unwrap();
        node["deps"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"alias", "pkg":id(to)}));
        assert_eq!(check(&meta), Err(format!("forbidden edge {from} -> {to}")));
    }
}

#[test]
fn rejects_unreviewed_transitive_crates() {
    let original = metadata();
    for name in [
        "tauri", "windows", "objc2", "reqwest", "socket2", "keyring", "harness",
    ] {
        let mut meta = original.clone();
        let pkg = meta["packages"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["name"] == "serde_core")
            .unwrap();
        pkg["name"] = json!(name);
        assert_eq!(check(&meta), Err(format!("unapproved dependency {name}")));
    }
}
