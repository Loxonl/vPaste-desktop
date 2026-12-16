#![allow(dead_code)]
//! Shared synthetic fixtures: keys, root, registry, the six K5 samples, submissions,
//! isolated-trial records and reviewed releases.

use cs_catalog::index::{publish, Notices, Release};
use cs_catalog::review::{gate, human_review, Component, History, Registry, Service, Submission, Verdict, TRIAL};
use cs_catalog::sign::{Key, Role, Root};
use cs_contract::json::Json;

pub const NOW: i64 = 1_800_000_000;
pub const SOURCE: &str = "official";

pub struct Keys { pub root: Vec<Key>, pub catalog: Vec<Key>, pub review: Vec<Key> }

pub fn keys() -> Keys {
    Keys {
        root: (0..3).map(|i| Key::synthetic(&format!("root-{i}"))).collect(),
        catalog: (0..2).map(|i| Key::synthetic(&format!("catalog-{i}"))).collect(),
        review: (0..2).map(|i| Key::synthetic(&format!("review-{i}"))).collect(),
    }
}

pub fn root(k: &Keys) -> Root {
    Root {
        version: 1,
        expires: NOW + 365 * 86400,
        root: Role { keys: k.root.iter().map(Key::public).collect(), threshold: 2 },
        catalog: Role { keys: k.catalog.iter().map(Key::public).collect(), threshold: 1 },
        review: Role { keys: k.review.iter().map(Key::public).collect(), threshold: 1 },
    }
}

pub fn registry() -> Registry {
    Registry {
        licenses: vec!["MIT".into(), "Apache-2.0".into(), "BSD-3-Clause".into()],
        components: vec![
            Component { key: "adapter.image".into(), kind: "adapter", version: "1.0.0".into(), reviewed: true },
            Component { key: "adapter.document".into(), kind: "adapter", version: "1.0.0".into(), reviewed: true },
        ],
        services: vec![
            Service { id: "translate.demo".into(), endpoint: "https://translate.invalid/v1".into(), policy: "2026-11".into(), purpose: "processing", op: "process.translate" },
            Service { id: "mail.demo".into(), endpoint: "https://mail.invalid/v1".into(), policy: "2026-11".into(), purpose: "delivery", op: "mail.send" },
        ],
    }
}

/// Host components matching the registry.
pub fn host(reg: &Registry) -> Vec<Component> { reg.components.clone() }

pub fn samples() -> Vec<String> { cs_fixtures::k5_samples(&cs_fixtures::design_dir()) }

pub fn sample(id: &str) -> String {
    samples().into_iter().find(|t| t.contains(&format!("\"id\":\"{id}\""))).unwrap_or_else(|| panic!("sample {id}"))
}

/// Replace the manifest line and/or body of a package text.
pub fn with(text: &str, edit_manifest: &dyn Fn(&str) -> String, edit_body: &dyn Fn(&str) -> String) -> String {
    let mut lines: Vec<&str> = text.splitn(3, '\n').collect();
    let m = edit_manifest(lines[1]);
    let b = edit_body(lines[2]);
    lines[1] = &m;
    lines[2] = &b;
    lines.join("\n")
}

pub fn bump(text: &str, from: &str, to: &str) -> String {
    with(text, &|m| m.replace(&format!("\"version\":\"{from}\""), &format!("\"version\":\"{to}\"")), &|b| b.to_string())
}

pub fn toolcheck() -> String {
    let m = r#"{"id":"me.toolcheck","name":"工具检查","description":"用本机已绑定的检查工具处理文字","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"high","input":["text"],"output":"panel","permissions":[{"op":"local.exec","key":"toolA"}],"settings":[],"dependencies":[{"key":"toolA","kind":"tool","platform":"both","version":"1.0.0"}],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {m}\nasync function run(ctx) {{\n  const r = await ctx.local.exec({{ key: \"toolA\", args: [\"--check\"], stdin: ctx.input.text }});\n  return {{ type: \"panel\", items: [{{ label: \"x\", text: r.stdout }}] }};\n}}\n")
}

pub fn notes() -> Vec<(&'static str, String)> {
    cs_catalog::review::NOTE_KEYS.iter().map(|k| (*k, format!("synthetic {k}"))).collect()
}

pub fn submission(text: &str) -> Submission {
    Submission {
        source: SOURCE.into(), author: "author-a".into(), raw: text.as_bytes().to_vec(), source_revision: "rev-0001".into(),
        public_source: text.as_bytes().to_vec(), license: "MIT".into(), notes: notes(),
    }
}

/// An isolated-trial record covering every required category (plus compat).
pub fn trial(unit_digest: &str) -> Json {
    let mut cats: Vec<&str> = TRIAL.to_vec();
    cats.push("compat");
    Json::obj([
        ("unit", Json::str(unit_digest)),
        ("environment", Json::obj([("network", Json::Bool(false)), ("realClipboard", Json::Bool(false)), ("secrets", Json::Bool(false))])),
        ("cases", Json::Arr(cats.iter().map(|c| Json::obj([("category", Json::str(*c)), ("recorded", Json::Bool(true))])).collect())),
    ])
}

/// Run the gate twice: once to learn the unit, once with its trial record.
pub fn run_gate(sub: &Submission, reg: &Registry, published: &[(String, String)]) -> Verdict {
    let h = History { published };
    let first = gate(sub, reg, &h, &Json::Null, "gate-1");
    match &first {
        Verdict::Rejected(f) if f.len() == 1 && f[0].check == cs_catalog::review::Check::Trial => {}
        _ => return first,
    }
    let pkg = cs_contract::package::import_bytes(&sub.raw, &cs_checks::Es2022Strict).unwrap();
    let u = cs_catalog::review::unit(sub, &pkg, reg);
    gate(sub, reg, &h, &trial(&cs_catalog::review::unit_digest(&u)), "gate-1")
}

pub fn release(k: &Keys, sub: &Submission, reg: &Registry, published: &[(String, String)]) -> Release {
    match run_gate(sub, reg, published) {
        Verdict::Passed { unit, record, package } => {
            let human = human_review(&unit, "reviewer-b", "2026-12-14", true, &k.review[0]);
            Release { unit, auto: record, human, author: sub.author.clone(), manifest: package.manifest, reviewed_at: "2026-12-14".into() }
        }
        v => panic!("gate did not pass: {v:?}"),
    }
}

pub fn sign_catalog(k: &Keys, rev: u64, releases: &[Release], notices: &Notices) -> Json {
    publish(&root(k), &[&k.catalog[0]], rev, rev - 1, NOW - 60, NOW + 7 * 86400, releases, notices).unwrap()
}
