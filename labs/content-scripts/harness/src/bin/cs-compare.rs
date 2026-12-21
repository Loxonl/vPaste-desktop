//! P13-04 entry: `cs-compare [--probes DIR] [--expect SHA256] [--design SHA256] [--gate windows|macos] REPORT.tsv...`
//! P28-04: `cs-compare --design-digest DIR` prints the design digest that reports must carry.
//!
//! Prints the side-by-side class table (未测 / 模拟 / 失败 / 环境阻塞 / 不适用 / 平台限定 / 真实通过)
//! and every problem found. Exit status: 0 no problem, 3 problems found, 2 unusable input.
//! With `--gate PLATFORM` (P13-05) it also decides whether real selection write-back may be tried
//! on that platform (exit 4 when the gate stays closed).
use cs_harness::compare::*;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut dir, mut expect, mut gate, mut files) = (PathBuf::from("harness/handover/probes"), None, None::<String>, Vec::new());
    let mut design = None::<String>;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--probes" => dir = PathBuf::from(args.next().unwrap_or_default()),
            "--expect" => expect = args.next(),
            "--gate" => gate = args.next(),
            "--design" => design = args.next(),
            "--design-digest" => {
                let d = PathBuf::from(args.next().unwrap_or_default());
                match design_digest(&d) {
                    Ok((sum, n)) => { println!("{sum}\t{n} 份\t{}", d.display()); return; }
                    Err(e) => { eprintln!("cs-compare: {e}"); std::process::exit(2) }
                }
            }
            "-h" | "--help" => {
                println!("用法：cs-compare [--probes 目录] [--expect 包摘要] [--design 设计摘要] [--gate windows|macos] 报告.tsv...\n      cs-compare --design-digest 设计目录\n写回门槛只在同时给出 --expect 与 --design 时才可能满足。\n退出码：0 无问题，3 发现问题，4 写回门槛未满足，2 输入不可用");
                return;
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    let die = |m: String| -> ! { eprintln!("cs-compare: {m}"); std::process::exit(2) };
    if files.is_empty() { die("至少给一份报告".into()); }
    let read = |p: &PathBuf| std::fs::read_to_string(p).unwrap_or_else(|e| die(format!("{}: {e}", p.display())));
    let probes = probes(&read(&dir.join("probes.tsv"))).unwrap_or_else(|e| die(e));
    let sums = sums(&read(&dir.join("inputs").join("SHA256SUMS")));
    let mut reports = Vec::new();
    for f in &files {
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        reports.push((name.clone(), report(&name, &read(f)).unwrap_or_else(|e| die(e))));
    }
    let o = compare_with(&probes, &sums, &reports, Expect { package: expect.as_deref(), design: design.as_deref() });
    print!("{}", table(&o));
    if let Some(p) = gate.as_deref() {
        match writeback_gate(&o, p) {
            Ok(scoped) if scoped.is_empty() => println!("写回门槛\t{p}\t满足"),
            Ok(scoped) => println!("写回门槛\t{p}\t满足，但仅限已知限制所述范围：{}", scoped.join("、")),
            Err(why) => {
                println!("写回门槛\t{p}\t未满足");
                for w in &why { println!("- {w}"); }
                std::process::exit(4);
            }
        }
    }
    if o.problems.is_empty() {
        println!("问题\t0");
    } else {
        println!("问题\t{}", o.problems.len());
        for p in &o.problems { println!("- {p}"); }
        std::process::exit(3);
    }
}
