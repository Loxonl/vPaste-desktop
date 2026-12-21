//! Work order 10: read the single design source of truth (17-vectors.md, 07-sdk.md K5,
//! and the stand-alone AI spec) from a directory *outside* the repository. Nothing from
//! the design package is copied into the lab tree; only digests are pinned here.

use cs_contract::json::{self, Json, ParseOptions};
use cs_contract::sha256_hex;
use std::path::{Path, PathBuf};

pub const VECTORS_VERSION: &str = "0.2.1";
pub const SETS: [&str; 4] = ["samples", "frames", "traces", "boundaries"];

/// Location of the read-only design package (CS-0.2-r1, kept outside the repository).
/// Set `CS_DESIGN_DIR` to the restored `handoff/design` directory; see RERUN.md.
pub fn design_dir() -> PathBuf {
    // P4: no built-in machine path; the private design copy is wherever the restorer put it.
    std::env::var_os("CS_DESIGN_DIR").map(PathBuf::from).expect("CS_DESIGN_DIR is not set: point it at the private design copy (handoff/design, see RERUN.md)")
}

/// Reads one design file. A missing design package fails with what to set, not a bare
/// "No such file" (review F-05).
pub fn read(dir: &Path, name: &str) -> String {
    let p = dir.join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| {
        if !dir.is_dir() {
            panic!("design package not found at {} ({e}). Restore the private handoff/design directory and set CS_DESIGN_DIR to it; see labs/content-scripts/RERUN.md", dir.display())
        }
        panic!("cannot read {} ({e}); CS_DESIGN_DIR={} does not hold the expected CS-0.2-r1 design files (RERUN.md)", p.display(), dir.display())
    })
}

/// Fenced blocks whose opening line is exactly "```<lang>" and closing line exactly "```".
/// The content is returned byte-for-byte, including the final LF before the closing fence.
pub fn fences(markdown: &str, lang: &str) -> Vec<String> {
    let open = format!("```{lang}");
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for line in markdown.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        match &mut cur {
            None if bare == open => cur = Some(String::new()),
            None => {}
            Some(_) if bare == "```" => out.push(cur.take().unwrap()),
            Some(buf) => buf.push_str(line),
        }
    }
    assert!(cur.is_none(), "unterminated fence");
    out
}

pub struct VectorSets { pub samples: Json, pub frames: Json, pub traces: Json, pub boundaries: Json }

#[derive(Debug)]
pub struct Mismatch { pub what: String, pub first_diff: Option<usize>, pub expected: String, pub actual: String }

/// First differing byte offset (or the shorter length) of two byte strings.
pub fn first_diff(a: &[u8], b: &[u8]) -> Option<usize> {
    if a == b { return None; }
    Some(a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len())))
}

pub fn load_vectors(dir: &Path) -> VectorSets {
    let md = read(dir, "17-vectors.md");
    let blocks = fences(&md, "json");
    assert_eq!(blocks.len(), 4, "17-vectors.md must hold exactly four json fences");
    let mut parsed = Vec::new();
    for (i, b) in blocks.iter().enumerate() {
        let v = json::parse(b, &ParseOptions::WIRE).unwrap_or_else(|e| panic!("block {i}: {e}"));
        assert_eq!(v.get("set").and_then(Json::as_str), Some(SETS[i]), "set order");
        assert_eq!(v.get("version").and_then(Json::as_str), Some(VECTORS_VERSION), "version");
        parsed.push(v);
    }
    let mut it = parsed.into_iter();
    VectorSets { samples: it.next().unwrap(), frames: it.next().unwrap(), traces: it.next().unwrap(), boundaries: it.next().unwrap() }
}

pub fn items(set: &Json) -> &[Json] { set.get("items").and_then(Json::as_arr).expect("items") }

pub fn find<'a>(set: &'a Json, id: &str) -> &'a Json {
    items(set).iter().find(|x| x.get("id").and_then(Json::as_str) == Some(id)).unwrap_or_else(|| panic!("no item {id}"))
}

/// The six K5 samples, in order, as raw text.
pub fn k5_samples(dir: &Path) -> Vec<String> {
    let md = read(dir, "07-sdk.md");
    let k5 = &md[md.find("## K5").expect("K5 heading")..];
    let end = k5.find("\n## K6").unwrap_or(k5.len());
    fences(&k5[..end], "javascript")
}

pub fn ai_spec_samples(dir: &Path) -> Vec<String> {
    fences(&read(dir, "vPaste脚本生成规范.md"), "javascript")
}

/// Frame bytes per V2: hex head followed by the body string (already unescaped once).
pub fn frame_bytes(item: &Json) -> Vec<u8> {
    let head = item.get("head").and_then(Json::as_str).unwrap();
    let mut out: Vec<u8> = (0..4).map(|i| u8::from_str_radix(&head[i * 2..i * 2 + 2], 16).unwrap()).collect();
    out.extend_from_slice(item.get("body").and_then(Json::as_str).unwrap().as_bytes());
    out
}

pub fn digest(b: &[u8]) -> String { sha256_hex(b) }

/// P14-01: a test scratch directory that is removed when the test's thread ends (libtest runs
/// each test on its own thread), pass or fail. Before, eight store and catalog helpers left
/// about 80 directories in the temp folder on every full run.
pub fn remove_at_end(dir: &Path) {
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    thread_local!(static GONE: std::cell::RefCell<Vec<Gone>> = const { std::cell::RefCell::new(Vec::new()) });
    GONE.with(|g| g.borrow_mut().push(Gone(dir.to_path_buf())));
}
