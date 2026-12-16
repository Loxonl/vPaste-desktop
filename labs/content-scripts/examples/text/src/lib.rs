//! Work order 30: text examples. The package files live in `packages/`; the K5 samples
//! (local.trim, local.compare) are read from the design, never copied.

use cs_contract::json::{self, Json};
use std::path::PathBuf;

pub fn packages_dir() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("packages") }

/// A lab package by id, as stored (LF, trailing LF).
pub fn package(id: &str) -> String {
    std::fs::read_to_string(packages_dir().join(format!("{id}.vps"))).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The K5 sample with this id, from 07-sdk's fences.
pub fn k5(id: &str) -> String {
    cs_fixtures::k5_samples(&cs_fixtures::design_dir()).into_iter().find(|s| s.contains(&format!("\"id\":\"{id}\""))).unwrap_or_else(|| panic!("K5 {id}"))
}

/// A one-off package that asks with exactly these `fields` (JSON) under `title`, then
/// returns the input unchanged. Used for host-side K3 refusals the importer cannot see,
/// since the fields are only known when the call arrives.
pub fn ask_with(title: &str, fields: &Json) -> String {
    let manifest = r#"{"id":"example.askraw","name":"问答参数","description":"以给定字段提问","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"copyText","permissions":[{"op":"ui"}],"settings":[],"dependencies":[],"assets":[]}"#;
    format!("// @vpaste-script 1\n// @manifest {manifest}\nasync function run(ctx) {{\n  await ctx.ui.ask({{ title: {}, fields: {} }});\n  return {{ type: \"text\", text: ctx.input.text }};\n}}\n",
        json::encode_jcs(&Json::str(title)), json::encode_jcs(fields))
}

/// A one-off package with the given output that returns the JavaScript expression `expr`
/// (which may use `ctx`). Used for K4 shape refusals.
pub fn returning(output: &str, expr: &str) -> String {
    let manifest = format!(r#"{{"id":"example.returns","name":"固定返回","description":"返回给定结构","version":"1.0.0","sdk":"1.0","platforms":["windows","macos"],"tier":"normal","input":["text"],"output":"{output}","permissions":[],"settings":[],"dependencies":[],"assets":[]}}"#);
    format!("// @vpaste-script 1\n// @manifest {manifest}\nasync function run(ctx) {{\n  return {expr};\n}}\n")
}
