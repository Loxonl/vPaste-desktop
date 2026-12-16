//! cs-regress snapshot <dir> <out.tsv> | compare <baseline.tsv> <dir> | selftest <baseline.tsv> <dir> | totals <log>
use cs_regress::*;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        if e.file_type().unwrap().is_file() { fs::copy(e.path(), to.join(e.file_name())).unwrap(); }
    }
}

fn main() {
    let a: Vec<String> = env::args().collect();
    let arg = |i: usize| a.get(i).cloned().unwrap_or_else(|| { eprintln!("usage: cs-regress snapshot|compare|selftest|totals ..."); process::exit(2) });
    match arg(1).as_str() {
        "snapshot" => {
            let s = snapshot(Path::new(&arg(2))).unwrap();
            fs::write(arg(3), to_tsv(&s)).unwrap();
            println!("{} 个证据文件：{:?}", s.len(), counts(&s));
        }
        "compare" => {
            let base = from_tsv(&fs::read_to_string(arg(2)).unwrap());
            let fresh = snapshot(Path::new(&arg(3))).unwrap();
            let d = compare(&base, &fresh);
            println!("基线 {} 个，本次 {} 个，按前缀：{:?}", base.len(), fresh.len(), counts(&fresh));
            for x in &d { println!("{x}"); }
            if !d.is_empty() { println!("不一致 {} 处", d.len()); process::exit(1); }
            println!("全部一致");
        }
        "selftest" => {
            let base = from_tsv(&fs::read_to_string(arg(2)).unwrap());
            let src = PathBuf::from(arg(3));
            let mut missed = 0;
            for (i, (name, f)) in mutations().into_iter().enumerate() {
                let tmp = env::temp_dir().join(format!("cs-regress-mut-{}-{i}", process::id()));
                let _ = fs::remove_dir_all(&tmp);
                copy_dir(&src, &tmp);
                let changed = f(&tmp);
                let d = compare(&base, &snapshot(&tmp).unwrap());
                let _ = fs::remove_dir_all(&tmp);
                match changed {
                    None => { println!("未找到可改的文件\t{name}"); missed += 1; }
                    Some(file) if d.is_empty() => { println!("没被发现\t{name}\t{file}"); missed += 1; }
                    Some(file) => println!("已发现\t{name}\t{file}\t{}", d[0]),
                }
            }
            if missed > 0 { process::exit(1); }
        }
        "totals" => {
            let (p, f) = test_totals(&fs::read_to_string(arg(2)).unwrap());
            println!("{p}\t{f}");
        }
        _ => { eprintln!("unknown command"); process::exit(2); }
    }
}
