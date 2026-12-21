//! P9-03 offline author check: `cs-check [--json | --prompt] FILE...`.
//! Runs the real import validator and the SDK compatibility stage on each file and
//! explains the result. It never runs a script (this crate has no engine).
//! Exit: 0 every file can be imported and run, 1 otherwise, 2 usage or unreadable file.
use cs_checks::author::check_bytes;
use cs_contract::json::{encode_jcs, Json};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut mode = "text";
    let mut files = Vec::new();
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--json" => mode = "json",
            "--prompt" => mode = "prompt",
            "-h" | "--help" => { files.clear(); break; }
            _ => files.push(a),
        }
    }
    if files.is_empty() {
        eprintln!("用法：cs-check [--json | --prompt] 脚本文件...\n  只检查，不运行脚本。退出码 0 全部可导入可运行，1 有问题，2 用法错误。");
        return ExitCode::from(2);
    }
    let mut all_ok = true;
    let mut out = Vec::new();
    let many = files.len() > 1;
    for (i, f) in files.iter().enumerate() {
        let raw = match std::fs::read(f) {
            Ok(r) => r,
            Err(e) => { eprintln!("{f}：无法读取（{}）", e.kind()); return ExitCode::from(2); }
        };
        let name = std::path::Path::new(f).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let r = check_bytes(&raw);
        all_ok &= r.accepted && r.runnable;
        match mode {
            "json" => out.push(r.to_json(&name)),
            "prompt" => match r.repair_prompt() {
                // A file name is the author's text: number the prompts instead of naming them.
                Some(p) if many => println!("（第 {} 个文件）\n{p}\n", i + 1),
                Some(p) => println!("{p}\n"),
                None if many => println!("（第 {} 个文件：{}）\n", i + 1, r.verdict()),
                None => println!("（{}）\n", r.verdict()),
            },
            _ => print!("{}", r.to_text(&name)),
        }
    }
    if mode == "json" { println!("{}", encode_jcs(&Json::Arr(out))); }
    ExitCode::from(if all_ok { 0 } else { 1 })
}
