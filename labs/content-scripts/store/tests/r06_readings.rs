//! R06 (S13): the recovery wording comes from store/src/readings.tsv only. Every reading and
//! every prompt key the reader uses resolves there; the UI module is generated from the same
//! file (ui/test/r06-readings.test.js checks that side).
use cs_store::journal::{text, Reading, READINGS_TSV};

#[test]
fn every_reading_and_prompt_has_one_text() {
    for r in [Reading::OriginalOnly, Reading::Prepared, Reading::ToConfirm, Reading::Succeeded, Reading::Failed, Reading::Uncertain] {
        assert!(!r.as_str().is_empty());
    }
    for k in ["taskOkUnsaved", "taskOk", "taskOriginalOnlyCode", "taskStoreFailed", "taskEnded", "taskOriginalOnly", "taskUncertain",
              "actPrepared", "actPending", "actUnknown", "actAccepted", "actFailed"] {
        assert!(!text("prompt", k).is_empty(), "{k}");
    }
    // One line per key: no duplicate (group, key).
    let mut seen = std::collections::BTreeSet::new();
    for l in READINGS_TSV.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let mut c = l.splitn(3, '\t');
        let key = (c.next().unwrap(), c.next().unwrap());
        assert!(c.next().is_some(), "{l}");
        assert!(seen.insert(key), "duplicate {key:?}");
    }
    // The source holds no recovery literal of its own any more.
    let src = include_str!("../src/journal.rs");
    for t in ["仅保存原文\"", "运行被中断", "已准备，未交出", "已确认受理"] { assert!(!src.contains(t), "journal.rs still has {t}"); }
}
