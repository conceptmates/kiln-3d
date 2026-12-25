//! Is the client of a server on stdin/stdout still there? The server reads its next line only between two calls, so a
//! client that dies during one would not be noticed for as long as that call takes. This looks from the side, and it
//! ends the program when it cannot end by itself: in a long calculation, or in a graphics driver that hangs at the end.
use std::sync::atomic::{AtomicBool, Ordering};

static GONE: AtomicBool = AtomicBool::new(false);
static SERVED: AtomicBool = AtomicBool::new(false);

/// Nobody reads the answers any more. A closed stdin alone does not say so: `printf .. | kiln mcp` still wants them.
pub(crate) fn gone() -> bool {
    GONE.load(Ordering::Relaxed)
}

/// The last call is answered: from now on the time of the program runs out.
pub(crate) fn served() {
    SERVED.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
pub(crate) use unix::watch;

/// Only Unix is asked: a client that dies is noticed when its next line is read, or not written.
#[cfg(not(unix))]
pub(crate) fn watch() {}

#[cfg(unix)]
mod unix {
    use super::{GONE, SERVED};
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    use std::io::Write;
    use std::os::fd::AsFd;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    /// How often it looks.
    const LOOK: Duration = Duration::from_secs(1);
    /// How long the program may take to end: five seconds for the job before it ([`crate::Server::leave`]), for its two
    /// workers [`crate::jobs::SHUTDOWN`] each, and ten to spare.
    const LIMIT: Duration = Duration::from_secs(5 + 2 * crate::jobs::SHUTDOWN.as_secs() + 10);

    /// What can be done with `f` right now. Asked for writing, because macOS tells of a closed end only then.
    fn state(f: &impl AsFd) -> PollFlags {
        let mut p = [PollFd::new(f, PollFlags::OUT)];
        match poll(&mut p, Some(&Timespec::default())) {
            Ok(_) => p[0].revents(),
            Err(_) => PollFlags::empty(),
        }
    }

    /// The other end of `f` is closed.
    fn closed(f: &impl AsFd) -> bool {
        state(f).intersects(PollFlags::ERR | PollFlags::HUP)
    }

    /// Look after the client from a thread of its own.
    pub(crate) fn watch() {
        let look = || {
            while !SERVED.load(Ordering::Relaxed) {
                if closed(&std::io::stdout()) {
                    GONE.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::sleep(LOOK);
            }
            std::thread::sleep(LIMIT);
            let mut e = std::io::stderr();
            // a full pipe that nobody empties would hold this up as well
            if state(&e) == PollFlags::OUT {
                let _ = writeln!(e, "kiln-mcp: still not ended {} s after its last client left: killed", LIMIT.as_secs());
            }
            // not `exit`: that runs the driver's own cleanup, which is what may hang
            let _ = rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::KILL);
        };
        let _ = std::thread::Builder::new().name("kiln-client".into()).spawn(look);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_closed_end_is_seen_on_pipes_and_sockets() {
            let (r, w) = std::io::pipe().unwrap();
            assert!(!closed(&w));
            drop(r);
            assert!(closed(&w));
            let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
            assert!(!closed(&a));
            drop(b);
            assert!(closed(&a));
            let f = std::fs::File::open("/dev/null").unwrap();
            assert!(!closed(&f), "a file has no reader to lose");
        }
    }
}
