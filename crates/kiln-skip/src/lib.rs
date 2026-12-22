//! Test helper (a dev-dependency only). A test that can't run here returns early, and the test runner counts it as `ok`
//! and swallows what it printed. [`skip`] writes past the runner, so a check can count the tests that did not run:
//! `cargo test ... 2>&1 | grep -c "^SKIPPED "`.

use std::fmt::Display;
use std::io::Write;
use std::panic::Location;

/// Print `SKIPPED <test>: <reason>` to the process's own stderr, past the capture of the test runner. Call it on the
/// test's own thread, before it returns. With `--test-threads=1` the test has no thread of its own: then `<test>` is the
/// place of the call.
///
/// ```
/// if std::env::var("KILN_NO_SUCH_SCENES").is_err() {
///     return kiln_skip::skip("KILN_NO_SUCH_SCENES not set");
/// }
/// ```
#[track_caller]
pub fn skip(reason: impl Display) {
    let line = line(std::thread::current().name(), Location::caller(), &reason.to_string());
    // One write, so lines of parallel tests don't mix. `eprintln!` would be captured.
    let _ = std::io::stderr().write_all(line.as_bytes());
}

fn line(thread: Option<&str>, at: &Location, reason: &str) -> String {
    let test = match thread {
        Some(t) if t != "main" => t.to_string(),
        _ => format!("{}:{}", at.file(), at.line()),
    };
    // The runner may be in the middle of a line ("test x ... "): start a new one.
    format!("\nSKIPPED {test}: {}\n", reason.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_per_skip() {
        let at = Location::caller();
        assert_eq!(line(Some("gpu::bloom"), at, "no GPU:\n  none"), "\nSKIPPED gpu::bloom: no GPU: none\n");
        let main = line(Some("main"), at, "x");
        assert!(main.starts_with("\nSKIPPED ") && main.contains("lib.rs:"), "{main}");
    }
}
