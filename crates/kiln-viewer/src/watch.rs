//! Watch one file for saves: a `notify` watcher on its directory (inotify / FSEvents; catches atomic
//! rename-saves) plus an mtime/size poll as a fallback when no watcher could be set up.

use notify::event::{AccessKind, AccessMode};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

/// Callback run on the watcher thread when the file changes (the window wakes its event loop with it).
pub type Wake = Box<dyn Fn() + Send + 'static>;

/// A watched file.
pub struct FileWatch {
    path: PathBuf,
    rx: mpsc::Receiver<()>,
    watcher: Option<notify::RecommendedWatcher>,
    last_meta: Option<(SystemTime, u64)>,
    last_poll: Instant,
    poll_every: Duration,
}

fn meta(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl FileWatch {
    /// Watch `path`; `wake` runs on every relevant event. Polls mtime/size every `poll` as a fallback.
    ///
    /// ```no_run
    /// let mut w = kiln_viewer::watch::FileWatch::new("scene.kiln".as_ref(), None, std::time::Duration::from_millis(250));
    /// if w.poll() { /* re-read scene.kiln */ }
    /// ```
    pub fn new(path: &Path, wake: Option<Wake>, poll: Duration) -> FileWatch {
        let (tx, rx) = mpsc::channel();
        let name = path.file_name().map(|n| n.to_os_string());
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        let handler = move |res: notify::Result<Event>| {
            let Ok(ev) = res else { return };
            if let EventKind::Access(a) = ev.kind {
                if a != AccessKind::Close(AccessMode::Write) {
                    return;
                }
            }
            if ev.paths.is_empty() || ev.paths.iter().any(|p| p.file_name() == name.as_deref()) {
                let _ = tx.send(());
                if let Some(w) = &wake {
                    w();
                }
            }
        };
        let watcher = notify::recommended_watcher(handler)
            .and_then(|mut w| w.watch(&dir, RecursiveMode::NonRecursive).map(|()| w))
            .ok();
        FileWatch {
            path: path.to_path_buf(),
            rx,
            watcher,
            last_meta: meta(path),
            last_poll: Instant::now(),
            poll_every: poll,
        }
    }

    /// A native watcher is running (otherwise only the poll works).
    pub fn native(&self) -> bool {
        self.watcher.is_some()
    }

    /// The file may have changed since the last call (a watcher event, or a changed mtime/size on the poll).
    pub fn poll(&mut self) -> bool {
        let mut hit = false;
        while self.rx.try_recv().is_ok() {
            hit = true;
        }
        if !hit && self.last_poll.elapsed() >= self.poll_every {
            self.last_poll = Instant::now();
            hit = meta(&self.path) != self.last_meta;
        }
        if hit {
            self.last_meta = meta(&self.path);
        }
        hit
    }
}
