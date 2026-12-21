//! P14-01: scratch directories registered with remove_at_end are gone once the test's
//! thread ends, whether the test passed or panicked.
use cs_fixtures::remove_at_end;

fn scratch(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cs-scratch-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("inner")).unwrap();
    std::fs::write(d.join("inner/t.db"), b"x").unwrap();
    d
}

#[test]
fn a_registered_dir_is_removed_when_its_thread_ends() {
    let d = scratch("ok");
    let d2 = d.clone();
    std::thread::spawn(move || remove_at_end(&d2)).join().unwrap();
    assert!(!d.exists(), "left behind: {}", d.display());
}

#[test]
fn a_registered_dir_is_removed_after_a_panic_too() {
    let d = scratch("panic");
    let d2 = d.clone();
    let r = std::thread::spawn(move || { remove_at_end(&d2); panic!("test failure"); }).join();
    assert!(r.is_err());
    assert!(!d.exists(), "left behind after a panic: {}", d.display());
}

#[test]
fn a_dir_is_kept_until_its_thread_ends() {
    let d = scratch("alive");
    let d2 = d.clone();
    std::thread::spawn(move || { remove_at_end(&d2); assert!(d2.exists()); }).join().unwrap();
    assert!(!d.exists());
}
