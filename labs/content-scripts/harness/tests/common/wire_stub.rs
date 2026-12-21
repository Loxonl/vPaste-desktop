// Windows equivalent of the Unix stand-in scripts. Compile the configuration
// into each test binary so replacing its bytes invalidates the pairing.
fn main() {
    let mut args = std::env::args_os().skip(1);
    let mut child = std::process::Command::new(env!("CS_STUB_EXECUTOR"));
    while let Some(arg) = args.next() {
        if arg == "--wire-versions" {
            if env!("CS_STUB_VERSIONS") == "-" {
                eprintln!("usage: --run-id <id> --build <id>");
                std::process::exit(64);
            }
            println!("{}", env!("CS_STUB_VERSIONS"));
            return;
        }
        if arg == "--wire" && env!("CS_STUB_KEEP") == "false" {
            args.next();
        } else {
            child.arg(arg);
        }
    }
    if !env!("CS_STUB_FAULT").is_empty() {
        child.args(["--fault", env!("CS_STUB_FAULT")]);
    }
    std::process::exit(child.status().expect("launch test executor").code().expect("executor exit code"));
}
