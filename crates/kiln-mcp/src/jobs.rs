//! Job table (async renders, one blocking `wait`) and the backend worker threads.
use crate::backend::*;
use crate::out::ToolError;
use kiln_ir::Scene;
use kiln_oracle::Image;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Job state.
#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Queued,
    Running,
    /// Result summary (`-> path`).
    Done(String),
    Failed(ToolError),
}

/// Frames a pt film needs before its first reply gives a time ([`Film`]).
pub const FILM_MIN: usize = 12;

/// A pt film: what is rendered, and the time it takes as measured on its first frames.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Film {
    /// Scene file, first and last frame.
    pub of: (PathBuf, i32, i32),
    /// Seconds per pt frame, and how many frames that is measured on.
    pub frame: Option<(f64, usize)>,
    /// Seconds of the same frame with `mode=fast`.
    pub fast: Option<f64>,
    /// Another render takes its place: stop at the next frame.
    pub stop: bool,
}

impl Film {
    /// Enough is measured for an estimate: a second frame, or a first one so long that starting
    /// up hardly counts.
    fn known(&self) -> bool {
        self.frame.is_some_and(|(s, n)| n > 1 || s > 10.0)
    }

    /// The time of `n` frames, and what fast needs for them.
    ///
    /// ```
    /// use kiln_mcp::jobs::Film;
    /// let f = Film { frame: Some((13.1, 2)), fast: Some(0.83), ..Default::default() };
    /// assert_eq!(f.line(870).unwrap(), "pt, 870 frames, about 3 h 10 min; fast about 12 min");
    /// assert_eq!(Film::default().line(870), None);
    /// ```
    pub fn line(&self, n: usize) -> Option<String> {
        let (s, _) = self.frame?;
        let fast = self
            .fast
            .map(|f| format!("; fast about {}", span(f * n as f64)))
            .unwrap_or_default();
        Some(format!(
            "pt, {n} frames, about {}{fast}",
            span(s * n as f64)
        ))
    }
}

/// A duration in the words a person plans with.
///
/// ```
/// use kiln_mcp::jobs::span;
/// assert_eq!((span(0.2), span(42.0), span(300.0)), ("1 s".into(), "42 s".into(), "5 min".into()));
/// assert_eq!((span(5400.0), span(11400.0)), ("1 h 30 min".into(), "3 h 10 min".into()));
/// assert_eq!(span(200_000.0), "56 h");
/// ```
pub fn span(secs: f64) -> String {
    let min = secs / 60.0;
    if secs < 90.0 {
        format!("{:.0} s", secs.max(1.0))
    } else if min < 59.5 {
        format!("{min:.0} min")
    } else if min < 1195.0 {
        let m = (min / 10.0).round() as u64 * 10;
        match (m / 60, m % 60) {
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        }
    } else {
        format!("{:.0} h", min / 60.0)
    }
}

/// One job.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: u32,
    /// `pt jolteon-vulkan (kiln-render) 60f 1920x1080`.
    pub what: String,
    pub total: usize,
    pub done: usize,
    pub state: JobState,
    pub t0: Instant,
    pub secs: f64,
    /// A pt film of [`FILM_MIN`] frames or more.
    pub film: Option<Film>,
}

impl Job {
    /// One summary line.
    ///
    /// ```
    /// use kiln_mcp::jobs::*;
    /// let j = Job { id: 2, what: "pt x 2f".into(), total: 2, done: 1, state: JobState::Running, t0: std::time::Instant::now(), secs: 0.0, film: None };
    /// assert!(j.line().starts_with("job 2 running 1/2f "));
    /// ```
    pub fn line(&self) -> String {
        match &self.state {
            JobState::Queued => format!("job {} queued {}", self.id, self.what),
            JobState::Running => {
                let left = self
                    .film
                    .as_ref()
                    .and_then(|f| f.line(self.total.saturating_sub(self.done)))
                    .map(|l| format!("; left: {l}"))
                    .unwrap_or_default();
                format!(
                    "job {} running {}/{}f {:.1}s {}{left}",
                    self.id,
                    self.done,
                    self.total,
                    self.t0.elapsed().as_secs_f64(),
                    self.what
                )
            }
            JobState::Done(r) => {
                format!("job {} done {:.1}s {} {r}", self.id, self.secs, self.what)
            }
            JobState::Failed(e) => format!("job {} failed {}: {e}", self.id, self.what),
        }
    }

    /// Finished (done or failed)?
    pub fn finished(&self) -> bool {
        matches!(self.state, JobState::Done(_) | JobState::Failed(_))
    }
}

/// Colour management of a render ([`crate::look::view_key`]).
pub type ViewKey = Vec<(&'static str, String)>;

/// All jobs of the session.
#[derive(Debug, Default)]
pub struct Jobs {
    m: Mutex<Vec<Job>>,
    cv: Condvar,
    /// Inline JPEGs of finished jobs (`inline=true`), handed out once by `wait`.
    imgs: Mutex<Vec<(u32, Vec<u8>)>>,
    /// Colour management of the last Blender render: (job, [`crate::look::view_key`]).
    view: Mutex<Option<(u32, ViewKey)>>,
}

impl Jobs {
    /// `!` note when a render's colour management (view, look, exposure, gamma) differs from the
    /// previous render's: brightness then moves with the look, not with size or engine. Agent
    /// test v5 product r2 set `render look=contrast` (:186) between a 50% preview (mean 181) and
    /// the full render (mean 232), blamed the preview size (:196) and chased exposure. Measured:
    /// 50% and 100%, standalone and bridge give the same mean (181.1, 179.4).
    ///
    /// ```
    /// let j = kiln_mcp::jobs::Jobs::default();
    /// let k = |l: &str| vec![("view", "AgX".to_string()), ("look", l.to_string())];
    /// assert_eq!(j.view_change(1, &k("None")), "");
    /// assert_eq!(j.view_change(2, &k("None")), "");
    /// let t = j.view_change(3, &k("AgX - Punchy"));
    /// assert!(t.contains("since job 2 (look None -> AgX - Punchy)"), "{t}");
    /// ```
    pub fn view_change(&self, job: u32, key: &[(&'static str, String)]) -> String {
        let mut g = self.view.lock().unwrap_or_else(|e| e.into_inner());
        let t = match &*g {
            Some((j, old)) if old.as_slice() != key => {
                let d: Vec<String> = key
                    .iter()
                    .zip(old)
                    .filter(|(a, b)| a.1 != b.1)
                    .map(|(a, b)| format!("{} {} -> {}", a.0, b.1, a.1))
                    .collect();
                format!(
                    "\n! colour management changed since job {j} ({}): brightness and colour differ from that render by the view, not by size or engine",
                    d.join(", ")
                )
            }
            _ => String::new(),
        };
        *g = Some((job, key.to_vec()));
        t
    }

    /// Register a job; returns its id (1, 2, ...).
    ///
    /// ```
    /// let j = kiln_mcp::jobs::Jobs::default();
    /// assert_eq!(j.add("x".into(), 1), 1);
    /// assert_eq!(j.add("y".into(), 1), 2);
    /// ```
    pub fn add(&self, what: String, total: usize) -> u32 {
        let mut v = self.m.lock().unwrap();
        let id = v.len() as u32 + 1;
        v.push(Job {
            id,
            what,
            total,
            done: 0,
            state: JobState::Queued,
            t0: Instant::now(),
            secs: 0.0,
            film: None,
        });
        id
    }

    fn with(&self, id: u32, f: impl FnOnce(&mut Job)) {
        let mut v = self.m.lock().unwrap();
        if let Some(j) = v.iter_mut().find(|j| j.id == id) {
            f(j);
        }
        drop(v);
        self.cv.notify_all();
    }

    /// Mark running.
    pub fn start(&self, id: u32) {
        self.with(id, |j| {
            j.state = JobState::Running;
            j.t0 = Instant::now();
        });
    }

    /// Job `id` is a pt film: scene file, first and last frame.
    pub fn film(&self, id: u32, of: (PathBuf, i32, i32)) {
        self.with(id, |j| {
            j.film = Some(Film {
                of,
                ..Default::default()
            })
        });
    }

    fn with_film(&self, id: u32, f: impl FnOnce(&mut Film)) {
        self.with(id, |j| {
            if let Some(x) = &mut j.film {
                f(x);
            }
        });
    }

    /// Wait (up to `timeout`) until the film `id` has measured itself or is finished.
    ///
    /// ```
    /// let j = kiln_mcp::jobs::Jobs::default();
    /// let id = j.add("pt".into(), 20);
    /// j.film(id, ("a.kiln".into(), 0, 19));
    /// j.finish(id, Ok("-> a.mp4".into()));
    /// assert!(j.first_frames(id, std::time::Duration::from_secs(9)).unwrap().finished());
    /// ```
    pub fn first_frames(&self, id: u32, timeout: Duration) -> Option<Job> {
        let end = Instant::now() + timeout;
        let mut v = self.m.lock().unwrap();
        loop {
            let j = v.iter().find(|j| j.id == id)?.clone();
            let now = Instant::now();
            if j.finished() || now >= end || j.film.as_ref().is_none_or(|f| f.known()) {
                return Some(j);
            }
            v = self.cv.wait_timeout(v, end - now).unwrap().0;
        }
    }

    /// Stop the unfinished pt films of the same scene file and frames (a fast render of them was
    /// asked for); returns their ids.
    ///
    /// ```
    /// let j = kiln_mcp::jobs::Jobs::default();
    /// let id = j.add("pt".into(), 20);
    /// j.film(id, ("a.kiln".into(), 0, 19));
    /// assert!(j.replace(&("a.kiln".into(), 0, 9)).is_empty());
    /// assert_eq!(j.replace(&("a.kiln".into(), 0, 19)), vec![id]);
    /// ```
    pub fn replace(&self, of: &(PathBuf, i32, i32)) -> Vec<u32> {
        let mut v = self.m.lock().unwrap();
        let mut ids = vec![];
        for j in v.iter_mut().filter(|j| !j.finished()) {
            if let Some(f) = j.film.as_mut().filter(|f| f.of == *of && !f.stop) {
                f.stop = true;
                ids.push(j.id);
            }
        }
        ids
    }

    /// Was the film `id` told to stop?
    fn stopped(&self, id: Option<u32>) -> Result<(), BackendError> {
        let v = self.m.lock().unwrap();
        let stop = v
            .iter()
            .any(|j| Some(j.id) == id && j.film.as_ref().is_some_and(|f| f.stop));
        if stop {
            return Err(BackendError::new(
                "E_STOPPED",
                "a fast render of the same frames took its place",
                "",
            ));
        }
        Ok(())
    }

    /// Frames done so far.
    pub fn progress(&self, id: u32, done: usize) {
        self.with(id, |j| j.done = done);
    }

    /// Finish with a result summary or an error.
    pub fn finish(&self, id: u32, r: Result<String, ToolError>) {
        self.with(id, |j| {
            j.secs = j.t0.elapsed().as_secs_f64();
            j.state = match r {
                Ok(s) => {
                    j.done = j.total;
                    JobState::Done(s)
                }
                Err(e) => JobState::Failed(e),
            };
        });
    }

    /// Keep an inline JPEG for job `id` (set before `finish`).
    pub fn set_image(&self, id: u32, jpeg: Vec<u8>) {
        self.imgs.lock().unwrap().push((id, jpeg));
    }

    /// Take the inline JPEGs of the jobs in `ids` (each is returned once).
    ///
    /// ```
    /// let j = kiln_mcp::jobs::Jobs::default();
    /// let id = j.add("x".into(), 1);
    /// j.set_image(id, vec![1, 2]);
    /// assert_eq!(j.take_images(&[id]), vec![vec![1, 2]]);
    /// assert!(j.take_images(&[id]).is_empty());
    /// ```
    pub fn take_images(&self, ids: &[u32]) -> Vec<Vec<u8>> {
        let mut v = self.imgs.lock().unwrap();
        let (take, keep): (Vec<_>, Vec<_>) = v.drain(..).partition(|(i, _)| ids.contains(i));
        *v = keep;
        take.into_iter().map(|x| x.1).collect()
    }

    /// Snapshot of jobs (all when `ids` is empty).
    pub fn get(&self, ids: &[u32]) -> Vec<Job> {
        let v = self.m.lock().unwrap();
        v.iter()
            .filter(|j| ids.is_empty() || ids.contains(&j.id))
            .cloned()
            .collect()
    }

    /// Ids of unfinished jobs.
    pub fn open(&self) -> Vec<u32> {
        let v = self.m.lock().unwrap();
        v.iter().filter(|j| !j.finished()).map(|j| j.id).collect()
    }

    /// Block until every job in `ids` is finished or `timeout` passes; returns their states.
    ///
    /// ```
    /// let j = kiln_mcp::jobs::Jobs::default();
    /// let id = j.add("x".into(), 1);
    /// j.finish(id, Ok("-> a.png".into()));
    /// assert!(j.wait(&[id], std::time::Duration::from_secs(1))[0].finished());
    /// ```
    pub fn wait(&self, ids: &[u32], timeout: Duration) -> Vec<Job> {
        let end = Instant::now() + timeout;
        let mut v = self.m.lock().unwrap();
        loop {
            let pending = v.iter().any(|j| ids.contains(&j.id) && !j.finished());
            let now = Instant::now();
            if !pending || now >= end {
                break;
            }
            v = self.cv.wait_timeout(v, end - now).unwrap().0;
        }
        v.iter().filter(|j| ids.contains(&j.id)).cloned().collect()
    }
}

/// Result of a native render.
#[derive(Clone, Debug)]
pub struct NativeDone {
    pub backend: String,
    pub engine: String,
    /// How the frames were denoised ([`crate::backend::denoise_txt`]).
    pub denoised: String,
    pub files: Vec<PathBuf>,
    pub ms: f64,
    pub image: Option<Image>,
    /// Inline JPEG of the first frame (stills with `inline`).
    pub jpeg: Option<Vec<u8>>,
}

/// Work for the native render thread.
pub struct NativeWork {
    pub scene: Arc<Scene>,
    pub dir: PathBuf,
    pub frames: Vec<i32>,
    pub fps: f32,
    pub req: FrameReq,
    /// Output file (PNG, `#` pattern or MP4); `None` = keep the first frame in memory only.
    pub out: Option<PathBuf>,
    pub video: bool,
    pub keep_image: bool,
    /// Make an inline JPEG of the first frame.
    pub inline: bool,
    /// With `video`: also write these frames as PNGs (frame, path) from the same pass.
    pub stills: Vec<(i32, PathBuf)>,
    pub job: Option<u32>,
    pub reply: Option<Sender<Result<NativeDone, BackendError>>>,
    /// The review a final or check carries (as a Blender render's): read on the rendered frame.
    pub review: Option<crate::review::Review>,
}

/// Frame-tone lines on the written stills plus the review read on the frame it names: the tail
/// of a Blender render's reply, and of a pt/fast one (no Blender: the native final gets the
/// same review).
pub(crate) fn review_tail(
    scene: &Scene,
    files: &[PathBuf],
    frames: &[i32],
    video: bool,
    stills: &[(i32, PathBuf)],
    review: &crate::review::Review,
) -> String {
    let pngs: Vec<PathBuf> = if video {
        stills.iter().map(|s| s.1.clone()).collect()
    } else {
        files.to_vec()
    };
    let png = if video {
        stills
            .iter()
            .find(|s| s.0 == review.frame)
            .map(|s| s.1.clone())
    } else {
        frames
            .iter()
            .position(|f| *f == review.frame)
            .and_then(|i| files.get(i).cloned())
    };
    let img = png
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| crate::preview::decode_png(&b).ok());
    crate::look::frame_lines(&pngs, !scene.lineart.is_empty())
        + &crate::review::text(img.as_ref(), review)
}

/// Work for the bridge thread.
pub enum BridgeWork {
    Render {
        scene: Arc<Scene>,
        dir: PathBuf,
        req: BlenderReq,
        job: u32,
        /// What the reply reviews ([`crate::review`]).
        review: crate::review::Review,
    },
    Run {
        scene: Arc<Scene>,
        dir: PathBuf,
        code: String,
        reply: Sender<Result<String, BackendError>>,
    },
    /// One still rendered and read back (`inspect what=color`): the image and the backend note.
    Frame {
        scene: Arc<Scene>,
        dir: PathBuf,
        req: BlenderReq,
        reply: Sender<Result<(Image, String), BackendError>>,
    },
}

/// A worker thread started on first use. Dropping it closes the queue and waits (up to
/// [`SHUTDOWN`]) for the thread to finish, so backends shut down cleanly (Blender quits).
pub struct Lazy<W> {
    tx: Option<Sender<W>>,
    done: Option<Receiver<()>>,
    #[allow(clippy::type_complexity)]
    start: Option<Box<dyn FnOnce() -> (Sender<W>, Receiver<()>) + Send>>,
}

/// How long dropping a [`Lazy`] waits for its worker (a running render is not interrupted).
pub const SHUTDOWN: Duration = Duration::from_secs(10);

impl<W: Send + 'static> Lazy<W> {
    /// Send work, starting the thread first if needed.
    pub fn send(&mut self, w: W) {
        if self.tx.is_none() {
            if let Some(s) = self.start.take() {
                let (tx, done) = s();
                self.tx = Some(tx);
                self.done = Some(done);
            }
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(w);
        }
    }

    /// Whether the worker thread was started.
    pub fn started(&self) -> bool {
        self.tx.is_some()
    }
}

impl<W> Drop for Lazy<W> {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(d) = self.done.take() {
            let _ = d.recv_timeout(SHUTDOWN);
        }
    }
}

/// Advisory locks held around each backend work item: `KILN_MCP_LOCKS=/a.lock:/b.lock` (taken in
/// order, released after the item). For shared GPU boxes: the server starts and answers at once,
/// and only renders / bridge calls wait for the GPU. Queued jobs wait as long as it takes; calls
/// answered inline (checks, `inspect what=color`, bpy `run`) give up after
/// `KILN_MCP_LOCK_WAIT` seconds (default 120) with `E_BUSY`, so a tool call never hangs on
/// another process's long render.
#[derive(Clone, Debug, Default)]
pub struct GpuLocks(pub Vec<PathBuf>);

/// The locks of [`GpuLocks::acquire`], released on drop.
#[derive(Debug)]
pub struct Held(Vec<std::fs::File>);

impl Drop for Held {
    fn drop(&mut self) {
        for l in &self.0 {
            let _ = l.unlock();
        }
    }
}

/// Default for `KILN_MCP_LOCK_WAIT`.
pub const LOCK_WAIT: Duration = Duration::from_secs(120);

impl GpuLocks {
    /// From `KILN_MCP_LOCKS` (empty when unset).
    pub fn from_env() -> GpuLocks {
        GpuLocks(
            std::env::var_os("KILN_MCP_LOCKS")
                .map(|v| std::env::split_paths(&v).collect())
                .unwrap_or_default(),
        )
    }

    /// How long inline calls wait for the locks: `KILN_MCP_LOCK_WAIT` seconds, else [`LOCK_WAIT`].
    ///
    /// ```
    /// assert!(kiln_mcp::jobs::GpuLocks::wait_from_env().as_secs() > 0);
    /// ```
    pub fn wait_from_env() -> Duration {
        std::env::var("KILN_MCP_LOCK_WAIT")
            .ok()
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s >= 0.0)
            .map(Duration::from_secs_f64)
            .unwrap_or(LOCK_WAIT)
    }

    /// Run `f` while holding every lock (missing lock files are created; unopenable ones skipped).
    ///
    /// ```
    /// let p = std::env::temp_dir().join(format!("kiln-lock-{}", std::process::id()));
    /// let l = kiln_mcp::jobs::GpuLocks(vec![p.clone()]);
    /// assert_eq!(l.hold(|| 7), 7);
    /// std::fs::remove_file(&p).unwrap();
    /// ```
    pub fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let _held = self.acquire(None);
        f()
    }

    /// Take every lock, in order. `wait: None` blocks until they are free; `Some(d)` polls and
    /// gives up after `d` (`None` back), releasing any lock it took.
    ///
    /// ```
    /// use std::time::Duration;
    /// let p = std::env::temp_dir().join(format!("kiln-acq-{}", std::process::id()));
    /// let l = kiln_mcp::jobs::GpuLocks(vec![p.clone()]);
    /// let other = std::fs::OpenOptions::new().append(true).create(true).open(&p).unwrap();
    /// other.lock().unwrap(); // another holder
    /// assert!(l.acquire(Some(Duration::from_millis(50))).is_none());
    /// other.unlock().unwrap();
    /// assert!(l.acquire(Some(Duration::ZERO)).is_some());
    /// std::fs::remove_file(&p).unwrap();
    /// ```
    pub fn acquire(&self, wait: Option<Duration>) -> Option<Held> {
        let files: Vec<std::fs::File> = self
            .0
            .iter()
            .filter_map(|p| {
                std::fs::File::open(p)
                    .or_else(|_| {
                        std::fs::OpenOptions::new()
                            .append(true)
                            .create(true)
                            .open(p)
                    })
                    .ok()
            })
            .collect();
        let Some(wait) = wait else {
            for l in &files {
                let _ = l.lock();
            }
            return Some(Held(files));
        };
        let end = Instant::now() + wait;
        loop {
            let got = files
                .iter()
                .take_while(|l| !matches!(l.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
                .count();
            if got == files.len() {
                return Some(Held(files));
            }
            for l in &files[..got] {
                let _ = l.unlock();
            }
            let now = Instant::now();
            if now >= end {
                return None;
            }
            std::thread::sleep((end - now).min(Duration::from_millis(200)));
        }
    }

    /// The `E_BUSY` error for an inline call that waited `wait` in vain.
    ///
    /// ```
    /// let l = kiln_mcp::jobs::GpuLocks(vec!["/x/.render.lock".into()]);
    /// let e = l.busy(std::time::Duration::from_secs(120));
    /// assert_eq!(e.code, "E_BUSY");
    /// assert!(e.msg.contains(".render.lock") && e.msg.contains("120 s"));
    /// ```
    pub fn busy(&self, wait: Duration) -> BackendError {
        let names: Vec<String> = self
            .0
            .iter()
            .map(|p| {
                p.file_name()
                    .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into())
            })
            .collect();
        BackendError::new(
            "E_BUSY",
            format!(
                "GPU busy: another process holds {} (waited {} s)",
                names.join(","),
                report_secs(wait)
            ),
            "scene saved; retry later, or queue render mode=pt/blender (waits for the GPU)",
        )
    }
}

fn report_secs(d: Duration) -> String {
    let s = d.as_secs_f64();
    if s.fract() == 0.0 {
        format!("{s:.0}")
    } else {
        format!("{s:.1}")
    }
}

/// Spawn a named worker that runs `body(rx)` and signals when it returns (backend dropped).
fn spawn_worker<W: Send + 'static>(
    name: &str,
    body: impl FnOnce(Receiver<W>) + Send + 'static,
) -> (Sender<W>, Receiver<()>) {
    let (tx, rx) = channel::<W>();
    let (dtx, drx) = channel::<()>();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            body(rx);
            let _ = dtx.send(());
        })
        .expect("spawn worker thread");
    (tx, drx)
}

/// The native render worker.
pub fn render_worker(factory: RenderFactory, jobs: Arc<Jobs>) -> Lazy<NativeWork> {
    Lazy {
        tx: None,
        done: None,
        start: Some(Box::new(move || {
            spawn_worker("kiln-render", move |rx: Receiver<NativeWork>| {
                let locks = GpuLocks::from_env();
                let wait = GpuLocks::wait_from_env();
                let mut factory = Some(factory);
                let mut be = None;
                for w in rx {
                    // inline calls (a reply waiting) give up on a busy GPU; queued jobs wait
                    let r = match locks.acquire(w.reply.is_some().then_some(wait)) {
                        None => Err(locks.busy(wait)),
                        Some(_held) => {
                            if let Some(j) = w.job {
                                jobs.start(j);
                            }
                            let t0 = Instant::now();
                            let b = be.get_or_insert_with(|| match factory.take() {
                                Some(f) => f(),
                                None => Err(BackendError::new("E_RENDER", "no backend", "")),
                            });
                            match b.as_mut() {
                                Err(e) => Err(e.clone()),
                                Ok(b) => run_native(b.as_mut(), &w, &jobs, t0),
                            }
                        }
                    };
                    if let Some(j) = w.job {
                        if let Ok(Some(jp)) = r.as_ref().map(|d| d.jpeg.clone()) {
                            jobs.set_image(j, jp);
                        }
                        jobs.finish(
                            j,
                            r.as_ref()
                                .map(|d| {
                                    let tail = w.review.as_ref().map(|rv| {
                                        review_tail(
                                            &w.scene, &d.files, &w.frames, w.video, &w.stills, rv,
                                        )
                                    });
                                    done_txt(&w.dir, &d.files, &w.stills)
                                        + &d.denoised
                                        + &tail.unwrap_or_default()
                                })
                                .map_err(|e| e.clone().into()),
                        );
                    }
                    if let Some(tx) = w.reply {
                        let _ = tx.send(r);
                    }
                }
            })
        })),
    }
}

/// [`files_txt`] plus the stills written with a video: `-> out.mp4 +3 stills frames/frame_0000.png ..`.
///
/// ```
/// use std::path::PathBuf;
/// let d = PathBuf::from("/p");
/// let s = vec![(0, d.join("frames/frame_0000.png")), (30, d.join("frames/frame_0030.png"))];
/// assert_eq!(kiln_mcp::jobs::done_txt(&d, &[d.join("out.mp4")], &s), "-> out.mp4 +2 stills frames/frame_0000.png frames/frame_0030.png");
/// ```
pub fn done_txt(dir: &std::path::Path, files: &[PathBuf], stills: &[(i32, PathBuf)]) -> String {
    let mut f = files_txt(dir, files);
    // what the video actually holds, read back from the file (no ffprobe round trip)
    if let [v] = files {
        if let Some(i) = v
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
            .then(|| crate::mp4::info(v))
            .flatten()
        {
            f = format!("{f} ({})", i.short());
        }
    }
    // every still by name: a range (`a .. b`) left agents listing the folder to check the middle
    let names: Vec<String> = stills
        .iter()
        .map(|x| {
            x.1.strip_prefix(dir)
                .unwrap_or(&x.1)
                .to_string_lossy()
                .to_string()
        })
        .collect();
    match names.len() {
        0 => f,
        n => format!(
            "{f} +{n} still{} {}",
            if n > 1 { "s" } else { "" },
            names.join(" ")
        ),
    }
}

/// `-> a.png` / `-> a_0000.png .. a_0059.png (60 files)`, relative to `dir`.
pub fn files_txt(dir: &std::path::Path, files: &[PathBuf]) -> String {
    let rel = |p: &PathBuf| {
        p.strip_prefix(dir)
            .unwrap_or(p)
            .to_string_lossy()
            .to_string()
    };
    match files {
        [] => "-> (memory)".into(),
        [a] => format!("-> {}", rel(a)),
        [a, .., b] => format!("-> {} .. {} ({} files)", rel(a), rel(b), files.len()),
    }
}

/// Samples of the PNG stills of a `pt` video (`render stills=`).
pub const STILL_SPP: u32 = 256;

fn run_native(
    b: &mut dyn RenderBackend,
    w: &NativeWork,
    jobs: &Jobs,
    t0: Instant,
) -> Result<NativeDone, BackendError> {
    jobs.stopped(w.job)?;
    b.sync(&w.scene, &w.dir)?;
    let mut files = vec![];
    let mut image = None;
    let mut jpeg = None;
    let job = w.job;
    let prog = |n: usize| {
        if let Some(j) = job {
            jobs.progress(j, n);
        }
    };
    match (&w.out, w.video) {
        (Some(out), true) => {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| io_err(p, e))?;
            }
            let mut n = 0;
            let mut first = None;
            let mut stills: Vec<Image> = vec![];
            let film = w
                .job
                .filter(|_| w.req.mode == NativeMode::Pt && w.frames.len() >= FILM_MIN);
            // what fast would take, on this scene and machine: the second frame (the first one
            // builds pipelines)
            if let (Some(j), Some(f)) = (film, w.frames.first()) {
                let req = FrameReq {
                    mode: NativeMode::Fast,
                    spp: crate::tools::FAST_FINAL_SPP,
                    ..w.req
                };
                if b.frame(*f, &req).is_ok() {
                    let t = Instant::now();
                    if b.frame(*f, &req).is_ok() {
                        let s = t.elapsed().as_secs_f64();
                        jobs.with_film(j, |x| x.fast = Some(s));
                    }
                }
            }
            let start = Instant::now();
            let mut one = start;
            let r = b.video(&w.frames, w.fps, &w.req, out, &mut |f, img| {
                jobs.stopped(film)?;
                if let Some((_, p)) = w.stills.iter().find(|s| s.0 == f) {
                    crate::backend::write_file(p, &crate::backend::png_bytes(img))?;
                    if w.inline {
                        stills.push(img.clone());
                    }
                }
                if n == 0 && w.inline {
                    first = crate::preview::jpeg(img).ok();
                }
                n += 1;
                if let Some(j) = film {
                    let s = if n == 1 {
                        one = Instant::now();
                        (one - start).as_secs_f64()
                    } else {
                        one.elapsed().as_secs_f64() / (n - 1) as f64
                    };
                    jobs.with_film(j, |x| x.frame = Some((s, n)));
                }
                prog(n);
                Ok(())
            });
            if r.as_ref().is_err_and(|e| e.code == "E_STOPPED") {
                let _ = std::fs::remove_file(out);
            }
            r?;
            jpeg = first;
            files.push(out.clone());
            // pt stills are hero frames: rendered again at 256+ spp (rm6 spent 6 calls setting
            // samples and re-rendering its hero frame after the video)
            if w.req.mode == NativeMode::Pt && w.req.spp < STILL_SPP {
                let mut imgs = vec![];
                for (f, p) in &w.stills {
                    let img = b.frame(
                        *f,
                        &FrameReq {
                            spp: STILL_SPP,
                            ..w.req
                        },
                    )?;
                    crate::backend::write_file(p, &crate::backend::png_bytes(&img))?;
                    imgs.push(img);
                }
                stills = imgs;
            }
            // inline: the stills (several: one sheet) say more than the first video frame
            if w.inline && !stills.is_empty() {
                jpeg = crate::preview::sheet_jpeg(&stills).ok();
            }
        }
        (out, _) => {
            let many = w.frames.len() > 1;
            for (i, f) in w.frames.iter().enumerate() {
                let img = b.frame(*f, &w.req)?;
                if let Some(out) = out {
                    let p = frame_path(out, *f, many);
                    if let Some(d) = p.parent() {
                        std::fs::create_dir_all(d).map_err(|e| io_err(d, e))?;
                    }
                    std::fs::write(&p, b.png(&img)).map_err(|e| io_err(&p, e))?;
                    files.push(p);
                }
                if i == 0 && w.inline {
                    jpeg = crate::preview::jpeg(&img).ok();
                }
                if i == 0 && w.keep_image {
                    image = Some(img);
                }
                prog(i + 1);
            }
        }
    }
    Ok(NativeDone {
        backend: b.backend(),
        engine: b.engine(w.req.mode),
        denoised: b.denoised(&w.req),
        files,
        ms: t0.elapsed().as_secs_f64() * 1000.0,
        image,
        jpeg,
    })
}

/// The bridge worker. Its backend (one warm Blender) is dropped, and Blender quits, when the
/// server drops the [`Lazy`].
pub fn bridge_worker(factory: BridgeFactory, jobs: Arc<Jobs>) -> Lazy<BridgeWork> {
    Lazy {
        tx: None,
        done: None,
        start: Some(Box::new(move || {
            spawn_worker("kiln-bridge", move |rx: Receiver<BridgeWork>| {
                let locks = GpuLocks::from_env();
                let wait = GpuLocks::wait_from_env();
                let mut be = factory();
                for w in rx {
                    // inline calls (Run, Frame) give up on a busy GPU; queued renders wait
                    let inline = !matches!(w, BridgeWork::Render { .. });
                    let Some(_held) = locks.acquire(inline.then_some(wait)) else {
                        let e = locks.busy(wait);
                        match w {
                            BridgeWork::Run { reply, .. } => {
                                let _ = reply.send(Err(e));
                            }
                            BridgeWork::Frame { reply, .. } => {
                                let _ = reply.send(Err(e));
                            }
                            BridgeWork::Render { .. } => {}
                        }
                        continue;
                    };
                    match w {
                        BridgeWork::Render {
                            scene,
                            dir,
                            req,
                            job,
                            review,
                        } => {
                            jobs.start(job);
                            let r = match be.as_mut() {
                                Err(e) => Err(e.clone()),
                                Ok(b) => {
                                    if let Some(p) = req.out.parent() {
                                        let _ = std::fs::create_dir_all(p);
                                    }
                                    b.render(&scene, &dir, &req, &mut |n| jobs.progress(job, n))
                                }
                            };
                            let files: Vec<PathBuf> = if req.video {
                                vec![req.out.clone()]
                            } else {
                                req.frames
                                    .iter()
                                    .map(|f| frame_path(&req.out, *f, req.frames.len() > 1))
                                    .collect()
                            };
                            let r = r.map(|d| {
                                if let Some(j) = d.jpeg {
                                    jobs.set_image(job, j);
                                }
                                let f = done_txt(&dir, &files, &req.stills);
                                let f = if d.note.is_empty() {
                                    f
                                } else {
                                    format!("{f}; {}", d.note)
                                };
                                // a black / blown / flat frame, said before a final
                                f + &jobs.view_change(job, &crate::look::view_key(&scene))
                                    + &review_tail(
                                        &scene,
                                        &files,
                                        &req.frames,
                                        req.video,
                                        &req.stills,
                                        &review,
                                    )
                            });
                            jobs.finish(job, r.map_err(|e| e.into()));
                        }
                        BridgeWork::Frame {
                            scene,
                            dir,
                            req,
                            reply,
                        } => {
                            if let Some(p) = req.out.parent() {
                                let _ = std::fs::create_dir_all(p);
                            }
                            let r = match be.as_mut() {
                                Err(e) => Err(e.clone()),
                                Ok(b) => b.render(&scene, &dir, &req, &mut |_| {}).and_then(|d| {
                                    let bytes = std::fs::read(&req.out)
                                        .map_err(|e| crate::backend::io_err(&req.out, e))?;
                                    let img = crate::preview::decode_png(&bytes)
                                        .map_err(|m| BackendError::new("E_RENDER", m, "retry"))?;
                                    Ok((img, d.note))
                                }),
                            };
                            let _ = reply.send(r);
                        }
                        BridgeWork::Run {
                            scene,
                            dir,
                            code,
                            reply,
                        } => {
                            let r = match be.as_mut() {
                                Err(e) => Err(e.clone()),
                                Ok(b) => b.run(&scene, &dir, &code),
                            };
                            let _ = reply.send(r);
                        }
                    }
                }
                // quit Blender while holding the locks too
                locks.hold(move || drop(be));
            })
        })),
    }
}
