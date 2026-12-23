//! `kiln render --keep` leaves a program behind that holds the loaded scene for the next one. Here: where it listens, and how
//! every other Kiln program that opens the card asks it to let go first. The program itself is kiln-cli's `keep.rs`.
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

static BESIDE: AtomicBool = AtomicBool::new(false);

/// `$KILN_HOME`, else `~/.kiln`.
pub fn home() -> Option<PathBuf> {
    let own = std::env::var_os("KILN_HOME").filter(|v| !v.is_empty()).map(PathBuf::from);
    own.or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".kiln")))
}

/// Its socket, in the user's own folder.
pub fn socket() -> Option<PathBuf> {
    Some(home()?.join("keep.sock"))
}

/// This program is the keeper, or works beside it: [`let_go`] does nothing from now on.
pub fn beside() {
    BESIDE.store(true, Ordering::Relaxed);
}

/// Asks the keeper to let go of the card and waits until it has. One that is at work goes when it is done; that is not
/// waited for. Without a keeper this costs one look at the folder.
///
/// ```
/// kiln_io::keep::beside(); // the keeper of whoever runs this test stays
/// kiln_io::keep::let_go();
/// ```
#[cfg(unix)]
pub fn let_go() {
    use std::io::{Read, Write};
    if BESIDE.load(Ordering::Relaxed) {
        return;
    }
    let Some(mut c) = socket().and_then(|p| std::os::unix::net::UnixStream::connect(p).ok()) else {
        return;
    };
    let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(12)));
    // an answer means "busy"; else the line ends when the program does
    if c.write_all(b"go\n").is_ok() {
        let _ = c.read(&mut [0u8]);
    }
}

#[cfg(not(unix))]
pub fn let_go() {}
