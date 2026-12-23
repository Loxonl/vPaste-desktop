use cs_harness::{
    ids::{OsIds, RunIds},
    run_case, Case, Child, During, Live, Source, BUILD,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub const INPUT: &str = "  a  b  ";
const PACKAGE: &str = r#"// @vpaste-script 1
// @manifest {"id":"local.trim","name":"Trim","description":"Trim outer spaces","version":"1.0.0","sdk":"1.0","platforms":["windows"],"tier":"normal","input":["text"],"output":"copyText","permissions":[],"settings":[],"dependencies":[],"assets":[]}
async function run(ctx) {
  return { type: "text", text: ctx.input.text.trim() };
}
"#;

pub struct Reply {
    pub text: String,
    pub pid: u32,
    pub records: i64,
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

pub fn execute(exe: &Path, temporary: bool) -> Result<Reply, String> {
    run(exe, temporary, INPUT, PACKAGE)
}

pub fn tool(exe: &Path, card: usize, tool: usize) -> Result<Reply, String> {
    use crate::cards::*;
    if !applicable(card, tool) {
        return Err("此工具不适用于当前内容".into());
    }
    frozen(exe, CARDS[card], tool, false)
}
pub fn frozen(exe: &Path, text: &str, tool: usize, temporary: bool) -> Result<Reply, String> {
    let packages = [
        PACKAGE,
        include_str!("../../../../labs/content-scripts/examples/text/packages/example.dedupe.vps"),
        include_str!(
            "../../../../labs/content-scripts/examples/text/packages/example.blanklines.vps"
        ),
        include_str!("../../../../labs/content-scripts/examples/text/offline/numbers.vps"),
        include_str!("../../../../labs/content-scripts/examples/text/offline/quote.vps"),
    ];
    run(exe, temporary, text, packages.get(tool).ok_or("unknown tool")?)
}

fn run(exe: &Path, temporary: bool, input: &str, package: &str) -> Result<Reply, String> {
    let ids = RunIds::mint(&mut OsIds::default()).map_err(|_| "run id")?;
    let path = std::env::temp_dir().join(format!("vpaste-content-{}", ids.run_id));
    fs::create_dir(&path).map_err(|_| "scratch")?;
    let mut dir = Scratch(path);
    let mut case = Case::new("windows-trim", input);
    case.during = During::ReviewCopy;
    if temporary {
        case.source = Source::UseOnce;
        case.paused = true;
    }
    let started = std::time::Instant::now();
    let child = Child::spawn(exe, &ids.run_id, BUILD, None);
    let pid = child.child_pid.ok_or("executor unavailable")?;
    let mut live = Live::with_ids(child, &dir.0, &case, ids);
    let out = run_case(&mut live, package, &case);
    let elapsed = started.elapsed();
    let records = live.store.count("records");
    let engine = format!("cs-executor pid={pid} start engine=quickjs-ng fault=None wire=");
    let diagnostics = live.exec.diagnostics();
    let start = diagnostics
        .iter()
        .find(|line| line.starts_with(&engine))
        .ok_or("missing QuickJS startup diagnostic")?;
    if std::env::var_os("VPASTE_TRIM_EVIDENCE").is_some() {
        eprintln!("{} {start} liveMs={:.3}", exe.display(), elapsed.as_secs_f64() * 1000.0);
    }
    if out.end != "OK"
        || out.delivery != "panel"
        || out.counts[6] != Some(0)
        || !out.clean_eof
        || !live.exec.status.is_some_and(|s| s.success())
        || records != i64::from(!temporary)
        || out.received != [0, 0]
    {
        return Err(format!(
            "{} / {} / records {}",
            out.end, out.delivery, records
        ));
    }
    drop(live);
    fs::remove_dir_all(&dir.0).map_err(|_| "scratch cleanup")?;
    dir.0.clear();
    Ok(Reply {
        text: out.panel.ok_or("missing result")?,
        pid,
        records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dedicated_quickjs_and_storage() {
        let exe = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("cs-executor.exe");
        assert!(execute(&exe.with_file_name("missing-executor.exe"), false).is_err());
        assert_eq!(tool(&exe, 0, 0).unwrap().text, "Hello  vPaste");
        assert_eq!(tool(&exe, 1, 1).unwrap().text, "Apple\nPear\nKiwi\n");
        assert_eq!(tool(&exe, 2, 2).unwrap().text, "春天\n\n夏天\n\n秋天  ");
        assert!(tool(&exe, 0, 1).is_err());
        for temporary in [false, true] {
            let reply = execute(&exe, temporary).unwrap();
            assert_eq!(reply.text, "a  b");
            assert_ne!(reply.pid, std::process::id());
        }
    }
}
