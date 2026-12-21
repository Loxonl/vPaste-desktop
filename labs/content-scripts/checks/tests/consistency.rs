//! P9-01: the stand-alone generation spec, the SDK definition (07-sdk), the real import
//! validator and host checks, and the author UI must say the same thing about fields,
//! limits, output and input kinds, return shapes, display caps, interfaces and error codes.
//! Every value is read from its own source (the two private design files, the Rust
//! sources, author.js), never restated here, so any one side drifting alone fails.
//! The inventory is written to checks/CONSISTENCY.tsv (`CS_CONSISTENCY_WRITE=1` rewrites
//! it; otherwise the committed file must match).
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn design(name: &str) -> String {
    let dir = PathBuf::from(std::env::var("CS_DESIGN_DIR").expect("CS_DESIGN_DIR is not set: point it at the private design copy (see RERUN.md)"));
    std::fs::read_to_string(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}
fn lab(rel: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    std::fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}
/// The text from `start` up to (not including) the first `end` after it.
fn between<'a>(s: &'a str, start: &str, end: &str) -> &'a str {
    let i = s.find(start).unwrap_or_else(|| panic!("missing {start:?}"));
    let t = &s[i + start.len()..];
    &t[..t.find(end).unwrap_or_else(|| panic!("missing {end:?} after {start:?}"))]
}
/// Like `between`, but a missing phrase reads as "未写明" so a gap is listed, not a panic.
fn opt(s: &str, start: &str, end: &str) -> String {
    s.find(start).and_then(|i| { let t = &s[i + start.len()..]; t.find(end).map(|j| t[..j].to_string()) }).unwrap_or_else(|| "未写明".into())
}
fn optnum(s: &str, start: &str, end: &str) -> String { let v = opt(s, start, end); if v == "未写明" { v } else { num(&v) } }
fn quoted(s: &str, q: char) -> BTreeSet<String> { s.split(q).skip(1).step_by(2).map(String::from).collect() }
fn show(s: &BTreeSet<String>) -> String { s.iter().cloned().collect::<Vec<_>>().join(",") }
/// Keys of a JS object literal written as `key: "..."` or `key: { ... }`.
fn js_keys(s: &str) -> BTreeSet<String> {
    s.split(|c: char| c == '{' || c == ',' || c == '\n').filter_map(|p| { let p = p.trim(); let k = p.split(':').next()?.trim(); (p.contains(':') && !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')).then(|| k.to_string()) }).collect()
}
fn num(s: &str) -> String { s.chars().filter(|c| c.is_ascii_digit()).collect() }
/// Rust `pub const NAME: T = value;` in a source text.
fn rconst(src: &str, name: &str) -> String { num(between(src, &format!("const {name}: "), ";").split('=').nth(1).unwrap()) }

struct Row { item: &'static str, values: Vec<(&'static str, String)>, fixed: &'static str }

fn rows() -> Vec<Row> {
    let spec = design("vPaste脚本生成规范.md");
    let sdk = design("07-sdk.md");
    let pkg = lab("contract/src/package.rs");
    let k4 = lab("core/src/k4.rs");
    let js = lab("ui/src/author.js");
    let engine = lab("engine/src/lib.rs");
    let harness = lab("harness/src/lib.rs");
    let mut out = Vec::new();
    let mut row = |item, values: Vec<(&'static str, String)>, fixed| out.push(Row { item, values, fixed });

    // Byte limits and depth. The SDK writes them as MiB/KiB (1 MiB = 1048576, stated in 07-sdk).
    let mib = |s: &str| (num(s).parse::<u64>().unwrap() * if s.contains("MiB") { 1_048_576 } else { 1024 }).to_string();
    row("传输上限（字节）", vec![
        ("SDK", mib(between(&sdk, "先拒绝不配对代理项、超过 ", " 的传输"))),
        ("导入器", rconst(&pkg, "LIMIT_RAW")),
        ("作者界面", num(between(&js, "export const LIMIT_RAW = ", ";"))),
    ], "");
    row("规范化全文上限（字节）", vec![
        ("生成规范", num(between(&spec, "全文含前缀与 LF 按 UTF-8 不超过 ", " 字节"))),
        ("SDK", mib(between(&sdk, "全部 LF）≤", "。"))),
        ("导入器", rconst(&pkg, "LIMIT_NORMALIZED")),
    ], "");
    row("清单 JSON 上限（字节）", vec![
        ("生成规范", num(between(&spec, "含内部空白不含前缀与 LF，不超过 ", " 字节"))),
        ("SDK", mib(between(&sdk, "仅计算该 JSON 原串 UTF-8 ≤", "，"))),
        ("导入器", rconst(&pkg, "LIMIT_MANIFEST")),
    ], "");
    row("清单深度", vec![
        ("生成规范", num(between(&spec, "根为 1，最大 ", "。"))),
        ("SDK", num(between(&sdk, "深度 ≤", "。"))),
        ("导入器", rconst(&pkg, "MAX_DEPTH")),
    ], "");
    row("随附物解码合计（字节）", vec![
        ("SDK", mib(between(&sdk, "随附物解码合计 ≤", "。"))),
        ("导入器", rconst(&pkg, "LIMIT_DECODED_ASSETS")),
    ], "");

    // Output kinds and their return shapes.
    let spec_out: BTreeSet<String> = between(&spec, "| 清单 output | 返回对象 |", "\n\n").lines().filter_map(|l| l.strip_prefix("| `")).map(|l| l[..l.find('`').unwrap()].to_string()).collect();
    let sdk_out: BTreeSet<String> = between(&sdk, "## K4", "\n## ").lines().filter(|l| l.starts_with("| `")).flat_map(|l| quoted(l.split(" | ").next().unwrap(), '`')).collect();
    let pkg_out = quoted(between(&pkg, "let output = s(\"output\").as_str().filter(|o| [", "]"), '"');
    row("输出种类", vec![("生成规范", show(&spec_out)), ("SDK", show(&sdk_out)), ("导入器", show(&pkg_out)),
        ("作者界面", show(&quoted(between(&js, "export const OUTPUTS = [", "]"), '"'))),
        ("作者界面说明", show(&js_keys(between(&js, "export const OUTPUT_TEXT = /** @type {Record<string, string>} */ ({", "})"))))], "");
    let spec_ret: BTreeSet<String> = between(&spec, "| 清单 output | 返回对象 |", "\n\n").lines().filter_map(|l| l.split("{type:\"").nth(1)).map(|t| t[..t.find('"').unwrap()].to_string()).collect();
    let sdk_ret: BTreeSet<String> = between(&sdk, "## K4", "\n## ").lines().filter(|l| l.starts_with("| `")).filter_map(|l| l.split("{type:\"").nth(1)).map(|t| t[..t.find('"').unwrap()].to_string()).collect();
    let k4_ret: BTreeSet<String> = k4.match_indices("Some(\"").map(|(i, _)| { let t = &k4[i + 6..]; t[..t.find('"').unwrap()].to_string() }).collect();
    let receipts = lab("adapters/services/src/lib.rs");
    let receipt_ret = quoted(between(&receipts, "pub fn check_result(", "let Some(r)"), '"');
    let harness_ret: BTreeSet<String> = k4_ret.iter().chain(receipt_ret.iter()).filter(|t| ["text", "panel", "file", "receipt"].contains(&t.as_str())).cloned().collect();
    row("返回对象 type", vec![("生成规范", show(&spec_ret)), ("SDK", show(&sdk_ret)), ("宿主结果检查", show(&harness_ret))], "");

    // Input kinds and setting types.
    let spec_in: BTreeSet<String> = between(&spec, "| kind | 可读字段 |", "\n\n").lines().filter_map(|l| l.strip_prefix("| `")).map(|l| l[..l.find('`').unwrap()].to_string()).collect();
    row("输入种类", vec![("生成规范", show(&spec_in)), ("SDK", show(&quoted(between(&sdk, "| `input` | 非空去重的 ", " "), '`'))),
        ("导入器", show(&quoted(between(&pkg, "enum_set(s(\"input\"), \"/input\", &[", "]"), '"'))),
        ("作者界面", show(&js_keys(between(&js, "const INPUT_TEXT = /** @type {Record<string, string>} */ ({", "})"))))], "");
    let spec_types = quoted(between(&spec, "type 为 ", "。"), '`');
    let sdk_types: BTreeSet<String> = between(&sdk, "类型 `", "`").split(" / ").map(String::from).collect();
    let vf = between(&pkg, "pub fn validate_field(", "\n}\n");
    let pkg_types = quoted(between(vf, "    match ty {", "_ => return Err"), '"');
    row("设置项类型", vec![("生成规范", show(&spec_types)), ("SDK", show(&sdk_types)), ("导入器", show(&pkg_types))], "");

    // Display caps, in Unicode scalars unless stated. The host values are what is enforced.
    let cap = |s: &str, before: &str| optnum(s, before, "个");
    row("名称上限（标量）", vec![("生成规范", num(between(&spec, "分别不超过 ", " 和"))), ("导入器", num(between(&pkg, "plain_text(s(\"name\"), ", ")")))], "");
    row("说明上限（标量）", vec![("生成规范", num(between(&spec, "分别不超过 40 和 ", " 个"))), ("导入器", num(between(&pkg, "plain_text(s(\"description\"), ", ")")))], "");
    row("设置项 label 上限（标量）", vec![("生成规范", cap(&spec, "label 是不超过 ")), ("SDK", optnum(&sdk, "label 为不超过 ", " 个标量")),
        ("导入器", num(between(&pkg, "plain_text(f.get(\"label\").unwrap(), ", ")")))], "生成规范与 SDK 补写 40 标量上限");
    row("ui.ask title 上限（标量）", vec![("生成规范", cap(&spec, "title 为不超过 ")), ("SDK", optnum(&sdk, "均为不超过 ", " 个标量")),
        ("宿主 K3", rconst(&k4, "TITLE_MAX"))], "生成规范与 SDK 补写 40 标量上限（D-30-1）");
    row("ui.progress label 上限（标量）", vec![("生成规范", cap(&spec, "label 为不超过 ")), ("SDK", optnum(&sdk, "均为不超过 ", " 个标量")),
        ("宿主 K3", if opt(&k4, "pub fn progress(", "\n}\n").contains("plain_text(label, TITLE_MAX)") { rconst(&k4, "TITLE_MAX") } else { "未检查".into() })],
        "宿主补实现 progress 校验（D-P9-1）");
    row("另存建议名上限（UTF-8 字节）", vec![("生成规范", optnum(&spec, "目标平台非法名称，UTF-8 不超过 ", " 字节")), ("SDK", optnum(&sdk, "目标平台非法名称，UTF-8 ≤", " 字节")),
        ("宿主 K4", num(between(&k4, "s.len() > ", ")")))], "生成规范与 SDK 补写 255 字节、结尾规则");
    row("panel 行 label 规则", vec![("生成规范", opt(&spec, "非空列表，", "，宿主独立展示")), ("SDK", opt(&sdk, "至少一项，", "（D-30-2）")),
        ("宿主 K4", if k4.contains("!s.trim().is_empty() && !s.chars().any(|c| (c as u32) < 0x20") { "label 为非空单行文本，text 可为空串".into() } else { "?".into() })],
        "生成规范与 SDK 补写 label 非空单行、text 可空（D-30-2）");

    // Interfaces: every call the engine exposes is answered by the host, and the author
    // preview names every permission the importer accepts.
    let ops_src = between(&engine, "pub fn ops_for(", "\n}\n");
    let exposed: BTreeSet<String> = ops_src.lines().filter(|l| l.contains("=>")).flat_map(|l| quoted(l.split("=>").nth(1).unwrap(), '"')).collect();
    let call_loop = between(&harness, "Terminal::Call { seq, op, args } => match op.as_str() {", "Terminal::Silent =>");
    let answered: BTreeSet<String> = call_loop.lines().filter_map(|l| { let t = l.trim_start(); if l.len() - t.len() == 16 && t.starts_with('"') && t.ends_with("=> {") { Some(t[1..t[1..].find('"').unwrap() + 1].to_string()) } else { None } }).collect();
    let unanswered: BTreeSet<String> = exposed.difference(&answered).cloned().collect();
    row("执行器暴露的调用均由宿主处理", vec![("执行器暴露", show(&exposed)), ("宿主处理", show(&exposed.intersection(&answered).cloned().collect()))],
        if unanswered.is_empty() { "宿主补 ui.progress（原先回 CAPABILITY_MISSING）" } else { "" });
    let pkg_ops: BTreeSet<String> = between(&pkg, "let uniq = match op {", "_ =>").lines().filter(|l| l.trim_start().starts_with('"')).flat_map(|l| quoted(l.split("=>").next().unwrap(), '"')).collect();
    let js_ops: BTreeSet<String> = between(&js, "switch (p.op) {", "default:").lines().filter_map(|l| l.trim().strip_prefix("case \"")).map(|l| l[..l.find('"').unwrap()].to_string()).collect();
    row("权限种类", vec![("导入器", show(&pkg_ops)), ("作者预览", show(&js_ops)),
        ("生成规范", show(&pkg_ops.iter().filter(|o| spec.contains(&format!("\"op\":\"{o}\""))).cloned().collect()))], "");

    // Error codes: every code the contract defines has an owner in the author UI.
    let codes: BTreeSet<String> = cs_contract::errors::ALL_CODES.iter().map(|c| c.as_str().to_string()).collect();
    let js_codes: BTreeSet<String> = opt(&js, "export const CODE_OWNER = {", "\n};").lines().filter_map(|l| l.trim().split(':').next()).filter(|k| !k.is_empty()).map(String::from).collect();
    row("错误码", vec![("契约", show(&codes)), ("作者界面归属表", show(&js_codes))], "作者界面按全部 23 码区分脚本问题与本机处理，并补列号");
    out
}

#[test]
fn spec_sdk_importer_host_and_author_ui_agree() {
    let rows = rows();
    let mut bad = Vec::new();
    let mut tsv = String::from("项目\t来源与取值\t结论\tP9-01 处理\n");
    for r in &rows {
        let first = &r.values[0].1;
        let same = r.values.iter().all(|(_, v)| v == first) && !first.is_empty();
        if !same { bad.push(format!("{}：{}", r.item, r.values.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("；"))); }
        let vals = r.values.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("；");
        tsv.push_str(&format!("{}\t{}\t{}\t{}\n", r.item, vals, if same { "一致" } else { "不一致" }, if r.fixed.is_empty() { "—" } else { r.fixed }));
    }
    assert!(bad.is_empty(), "{} 项不一致：\n{}", bad.len(), bad.join("\n"));
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("CONSISTENCY.tsv");
    if std::env::var("CS_CONSISTENCY_WRITE").as_deref() == Ok("1") { std::fs::write(&path, &tsv).unwrap(); }
    let have = std::fs::read_to_string(&path).expect("checks/CONSISTENCY.tsv (write with CS_CONSISTENCY_WRITE=1)");
    assert_eq!(have, tsv, "CONSISTENCY.tsv is out of date");
}
