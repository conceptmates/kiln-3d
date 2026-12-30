//! Is the client of a server on stdin/stdout still there? The server reads its next line only between two calls, so a
//! client that dies during one would not be noticed for as long as that call takes. This looks from the side, and it
//! ends the program when it cannot end by itself: in a long calculation, or in a graphics driver that hangs at the end.
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static GONE: AtomicBool = AtomicBool::new(false);
static SERVED: AtomicBool = AtomicBool::new(false);

/// How often it looks.
const LOOK: Duration = Duration::from_secs(1);
/// How long the program may take to end: five seconds for the job before it ([`crate::Server::leave`]), for its two
/// workers [`crate::jobs::SHUTDOWN`] each, and ten to spare.
const LIMIT: Duration = Duration::from_secs(5 + 2 * crate::jobs::SHUTDOWN.as_secs() + 10);

/// Nobody reads the answers any more. A closed stdin alone does not say so: `printf .. | kiln mcp` still wants them.
pub(crate) fn gone() -> bool {
    GONE.load(Ordering::Relaxed)
}

/// The last call is answered: from now on the time of the program runs out.
pub(crate) fn served() {
    SERVED.store(true, Ordering::Relaxed);
}

/// Look after the client from a thread of its own.
pub(crate) fn watch() {
    let look = || {
        while !SERVED.load(Ordering::Relaxed) {
            if sys::closed(&std::io::stdout()) {
                GONE.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(LOOK);
        }
        std::thread::sleep(LIMIT);
        let mut e = std::io::stderr();
        // a full pipe that nobody empties would hold this up as well
        if sys::takes(&e) {
            let _ = writeln!(
                e,
                "kiln-mcp: still not ended {} s after its last client left: killed",
                LIMIT.as_secs()
            );
        }
        // not `exit`: that runs the driver's own cleanup, which is what may hang
        sys::kill();
    };
    let _ = std::thread::Builder::new()
        .name("kiln-client".into())
        .spawn(look);
}

#[cfg(unix)]
mod sys {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    use std::os::fd::AsFd;

    /// What can be done with `f` right now. Asked for writing, because macOS tells of a closed end only then.
    fn state(f: &impl AsFd) -> PollFlags {
        let mut p = [PollFd::new(f, PollFlags::OUT)];
        match poll(&mut p, Some(&Timespec::default())) {
            Ok(_) => p[0].revents(),
            Err(_) => PollFlags::empty(),
        }
    }

    /// The other end of `f` is closed.
    pub(super) fn closed(f: &impl AsFd) -> bool {
        state(f).intersects(PollFlags::ERR | PollFlags::HUP)
    }

    /// A line can be written to `f` without waiting for a reader.
    pub(super) fn takes(f: &impl AsFd) -> bool {
        state(f) == PollFlags::OUT
    }

    pub(super) fn kill() {
        let _ =
            rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::KILL);
    }
}

#[cfg(windows)]
mod sys {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    /// `FILE_PIPE_LOCAL_INFORMATION`: ten numbers of 32 bits.
    type Info = [u32; 10];
    /// `FilePipeLocalInformation`
    const LOCAL: u32 = 24;
    /// Its field `WriteQuotaAvailable`: so many bytes go in before a writer has to wait.
    const ROOM: usize = 7;
    /// Its field `NamedPipeState`, 3 while both ends are there.
    const STATE: usize = 8;
    const CONNECTED: u32 = 3;

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationFile(
            file: *mut c_void,
            status: *mut [usize; 2],
            info: *mut Info,
            size: u32,
            class: u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn TerminateProcess(process: *mut c_void, code: u32) -> i32;
    }

    /// The pipe behind `f`; `None` for a file, a console and `NUL`, which have no reader to lose. Windows has no `poll`
    /// for pipes, and a write of nothing, the other way to ask, looks like the end of the file to some readers.
    fn pipe(f: &impl AsRawHandle) -> Option<Info> {
        let (mut status, mut info) = ([0; 2], Info::default());
        // SAFETY: both results are ours and as large as said; a handle that is no pipe is answered with an error
        let r = unsafe {
            NtQueryInformationFile(
                f.as_raw_handle(),
                &mut status,
                &mut info,
                size_of::<Info>() as u32,
                LOCAL,
            )
        };
        (r >= 0).then_some(info)
    }

    /// The other end of `f` is closed.
    pub(super) fn closed(f: &impl AsRawHandle) -> bool {
        pipe(f).is_some_and(|p| p[STATE] != CONNECTED)
    }

    /// A line can be written to `f` without waiting for a reader.
    pub(super) fn takes(f: &impl AsRawHandle) -> bool {
        pipe(f).is_none_or(|p| p[STATE] == CONNECTED && p[ROOM] >= 200)
    }

    pub(super) fn kill() {
        // SAFETY: ends this program, nothing of it runs afterwards
        unsafe { TerminateProcess(GetCurrentProcess(), 1) };
    }
}

#[cfg(test)]
mod tests {
    use super::sys::{closed, takes};

    #[test]
    fn a_closed_end_is_seen_on_pipes() {
        let (r, w) = std::io::pipe().unwrap();
        assert!(!closed(&w) && takes(&w));
        drop(r);
        assert!(closed(&w) && !takes(&w));
        let f = std::fs::OpenOptions::new()
            .write(true)
            .open(if cfg!(windows) { "NUL" } else { "/dev/null" })
            .unwrap();
        assert!(!closed(&f), "a file has no reader to lose");
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_end_is_seen_on_sockets() {
        let (a, b) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(!closed(&a));
        drop(b);
        assert!(closed(&a));
    }
}
