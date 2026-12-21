#![cfg(target_os = "macos")]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
#[ignore = "Requires VPASTE_OCR_TEST_ROOT containing the verified runtime and models"]
fn repeated_inference_exits_cleanly_on_eof_and_idle() {
    let root = std::env::var_os("VPASTE_OCR_TEST_ROOT").unwrap();
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/image_ocr/fixtures/chinese-and-english.png"
    );
    for idle in [false, true] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_vPaste"))
            .args(["--vpaste-image-ocr-worker", "--persistent"])
            .arg(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut replies = BufReader::new(child.stdout.take().unwrap()).lines();
        for _ in 0..3 {
            writeln!(input, "{}", serde_json::to_string(fixture).unwrap()).unwrap();
            let result: Result<String, String> =
                serde_json::from_str(&replies.next().unwrap().unwrap()).unwrap();
            let text = result.unwrap();
            assert!(text.contains("图片") && text.contains("2048"), "{text}");
        }
        let start = Instant::now();
        if !idle {
            drop(input);
        }
        assert!(child.wait().unwrap().success());
        assert!(if idle {
            start.elapsed() >= Duration::from_secs(44)
        } else {
            start.elapsed() < Duration::from_secs(3)
        });
    }
}
