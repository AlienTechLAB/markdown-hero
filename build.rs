//! Records the git commit and build time for the About dialog.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    // Rerun when the code or the commit changes, so both values stay current
    // without forcing a rebuild every time.
    for path in [
        "build.rs",
        "src",
        "Cargo.toml",
        "Cargo.lock",
        ".git/HEAD",
        ".git/index",
        ".git/logs/HEAD",
    ] {
        // Cargo would rerun this on every build for a missing path.
        if Path::new(path).exists() {
            println!("cargo::rerun-if-changed={path}");
        }
    }

    let commit = match git(&["rev-parse", "--short", "HEAD"]) {
        Some(hash) => match git(&["status", "--porcelain"]) {
            Some(changes) if !changes.is_empty() => format!("{hash} (modified)"),
            _ => hash,
        },
        None => "unknown".into(),
    };
    println!("cargo::rustc-env=MARKDOWN_VIEWER_COMMIT={commit}");

    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let seconds = now.expect("clock is set after 1970").as_secs();
    println!("cargo::rustc-env=MARKDOWN_VIEWER_BUILD_TIME={seconds}");
}

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}
