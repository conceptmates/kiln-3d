//! Job table (async renders, one blocking `wait`) and the backend worker threads.
use crate::backend::*;
use crate::expose::Probe;
use crate::out::ToolError;
use crate::tune::{self, Tuned};
use kiln_io::film::{self, Parts};
use kiln_ir::Scene;
use kiln_oracle::Image;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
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
    /// Seconds of the same frame with `mode=fast`, when a video edit has measured it.
    pub fast: Option<f64>,
    /// Another render takes its place: stop at the next frame.
    pub stop: bool,
    /// The film itself renders with fast (a video edit).
    pub quick: bool,
    /// Frames an earlier render of it had finished.
    pub kept: usize,
    /// Seconds that are left, when tests of its settings tell them frame by frame.
    pub rest: Option<f64>,
    /// The test before its first frame ([`crate::tune`]): `stretch 2 of 3`.
    pub tuning: Option<String>,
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
        let secs = self.secs(n)?;
        let fast = self
            .fast
            .map(|f| format!("; fast about {}", span(f * n as f64)))
            .unwrap_or_default();
        Some(format!(
            "{}, {n} frames, about {}{fast}",
            self.mode(),
            span(secs)
        ))
    }

    /// Seconds of the `n` frames that are left.
    pub fn secs(&self, n: usize) -> Option<f64> {
        self.frame.map(|(s, _)| self.rest.unwrap_or(s * n as f64))
    }

    /// `pt`, or `fast` for a [`Film::quick`] one.
    pub fn mode(&self) -> &'static str {
        if self.quick {
            "fast"
        } else {
            "pt"
        }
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

/// What pictures wait for: the graphics driver, at the first one on this machine, or a liquid that is simulated. For how
/// long already, and the words for it.
pub(crate) fn preparing() -> Option<(Duration, String)> {
    #[cfg(feature = "render")]
    if let Some((t, w)) = kiln_render::preparing() {
        return Some((t, w.into()));
    }
    kiln_io::liquid::simulating()
}

/// Times a picture: without what the graphics driver took to compile the renderer, minutes at the first one.
pub(crate) struct Clock(Instant, f64);

impl Clock {
    pub(crate) fn start() -> Clock {
        Clock(Instant::now(), Clock::driver())
    }

    fn driver() -> f64 {
        #[cfg(feature = "render")]
        return kiln_render::prepared_secs();
        #[cfg(not(feature = "render"))]
        0.0
    }

    pub(crate) fn secs(&self) -> f64 {
        (self.0.elapsed().as_secs_f64() - (Clock::driver() - self.1)).max(0.0)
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
    /// Told to stop (`wait stop=true`).
    pub stop: bool,
    /// How far work that draws no frames is ([`Jobs::note`]).
    pub note: String,
}

impl Job {
    /// One summary line.
    ///
    /// ```
    /// use kiln_mcp::jobs::*;
    /// let j = Job { id: 2, what: "pt x 2f".into(), total: 2, done: 1, state: JobState::Running, t0: std::time::Instant::now(), secs: 0.0, film: None, stop: false, note: String::new() };
    /// assert!(j.line().starts_with("job 2 running 1/2f "));
    /// ```
    pub fn line(&self) -> String {
        self.line_with(preparing().map(|p| p.1).as_deref())
    }

    /// `wait`: what the first picture waits for ([`preparing`]).
    pub(crate) fn line_with(&self, wait: Option<&str>) -> String {
        match &self.state {
            JobState::Queued => format!("job {} queued {}", self.id, self.what),
            JobState::Running if !self.note.is_empty() => format!("job {} running {:.1}s {}: {}", self.id, self.t0.elapsed().as_secs_f64(), self.what, self.note),
            JobState::Running => {
                let left = self
                    .film
                    .as_ref()
                    .and_then(|f| f.line(self.total.saturating_sub(self.done)))
                    .map(|l| format!("; left: {l}"))
                    .unwrap_or_default();
                let kept = self.film.as_ref().map_or(0, |f| f.kept);
                let tuning = self.film.as_ref().and_then(|f| f.tuning.as_ref());
                let left = match (wait.filter(|_| self.done <= kept), tuning) {
                    (Some(w), _) => format!("; {w}"),
                    (_, Some(t)) => format!("; tuning: {t}"),
                    _ => left,
                };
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
                let gap = if r.starts_with('\n') { "" } else { " " };
                format!("job {} done {:.1}s {}{gap}{r}", self.id, self.secs, self.what)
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
    /// Memory of the card, looked at while the renderer waits for work ([`Jobs::watch_card`]).
    card: Mutex<Option<Card>>,
    watch: AtomicBool,
    /// This program ends after its one job (`kiln render`): a scene can go with its last picture.
    pub once: AtomicBool,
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
            stop: false,
            note: String::new(),
        });
        id
    }

    /// How far job `id` is, in words.
    ///
    /// ```
    /// let j = kiln_mcp::jobs::Jobs::default();
    /// let id = j.add("ref real.mp4".into(), 1);
    /// j.start(id);
    /// j.note(id, "read 24 frames");
    /// let t = j.get(&[id])[0].line();
    /// assert!(t.starts_with("job 1 running ") && t.ends_with("s ref real.mp4: read 24 frames"), "{t}");
    /// ```
    pub fn note(&self, id: u32, t: &str) {
        self.with(id, |j| j.note = t.into());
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
            if !j.finished() {
                j.state = JobState::Running;
                j.t0 = Instant::now();
            }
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

    pub(crate) fn with_film(&self, id: u32, f: impl FnOnce(&mut Film)) {
        self.with(id, |j| {
            if let Some(x) = &mut j.film {
                f(x);
            }
        });
    }

    /// Who chose the samples of job `id` is known now: the line of it says so. `kiln`: tuning, not `spp`.
    pub(crate) fn by_tune(&self, id: u32, kiln: bool, spp: u32) {
        let (auto, number) = ("spp by tune".to_string(), format!("{spp}spp"));
        let (from, to) = if kiln { (number, auto) } else { (auto, number) };
        self.with(id, |j| j.what = j.what.replacen(&from, &to, 1));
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
            if j.finished() || now >= end || j.film.as_ref().is_none_or(|f| f.known() || f.tuning.is_some()) {
                return Some(j);
            }
            // the driver compiles, or a liquid is simulated: that takes minutes, so the reply says it instead of waiting
            if j.film.as_ref().is_some_and(|f| f.frame.is_none())
                && preparing().is_some_and(|p| p.0 > Duration::from_secs(5))
            {
                return Some(j);
            }
            let look = (end - now).min(Duration::from_millis(500));
            v = self.cv.wait_timeout(v, look).unwrap().0;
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

    /// Stop the jobs `ids` that are not finished: one that did not begin ends at once, a running one after the frame it
    /// is at.
    ///
    /// ```
    /// use kiln_mcp::jobs::*;
    /// let j = Jobs::default();
    /// let id = j.add("pt".into(), 20);
    /// j.stop(&[id]);
    /// assert!(j.get(&[id])[0].line().contains("E_STOPPED: stopped before it began"));
    /// j.start(id); // its turn comes: it stays stopped
    /// assert!(j.get(&[id])[0].finished());
    /// ```
    pub fn stop(&self, ids: &[u32]) {
        let mut v = self.m.lock().unwrap();
        for j in v
            .iter_mut()
            .filter(|j| ids.contains(&j.id) && !j.finished())
        {
            j.stop = true;
            if j.state == JobState::Queued {
                j.state =
                    JobState::Failed(ToolError::new("E_STOPPED", "stopped before it began", ""));
            }
        }
        drop(v);
        self.cv.notify_all();
    }

    /// Was the job `id` told to stop?
    pub(crate) fn stopped(&self, id: Option<u32>) -> Result<(), BackendError> {
        let v = self.m.lock().unwrap();
        let why = v.iter().find(|j| Some(j.id) == id).and_then(|j| {
            let fast = j.film.as_ref().is_some_and(|f| f.stop);
            match (j.stop, fast) {
                (true, _) => Some("stopped"),
                (_, true) => Some("a fast render of the same frames took its place"),
                _ => None,
            }
        });
        why.map_or(Ok(()), |w| Err(BackendError::new("E_STOPPED", w, "")))
    }

    /// End the job that stopped with `e` before its turn came.
    fn ended(&self, id: Option<u32>, e: BackendError) -> bool {
        if let Some(id) = id {
            self.finish(id, Err(e.into()));
        }
        true
    }

    /// Frames done so far.
    pub fn progress(&self, id: u32, done: usize) {
        self.with(id, |j| j.done = done);
    }

    /// Finish with a result summary or an error.
    pub fn finish(&self, id: u32, r: Result<String, ToolError>) {
        self.with(id, |j| {
            let over = j.finished();
            if !over || j.secs == 0.0 {
                j.secs = j.t0.elapsed().as_secs_f64().max(1e-9);
            }
            if over {
                // stopped in the queue: now the renderer has passed it ([`Jobs::forget`])
                return;
            }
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

    /// From now on the renderer looks at the memory of the card while it waits for work.
    pub fn watch_card(&self) {
        self.watch.store(true, Ordering::Relaxed);
    }

    /// The memory of the card as it was two seconds ago at most ([`Jobs::watch_card`]).
    pub fn card(&self) -> Option<Card> {
        *self.card.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forgets all jobs, the next one is number 1 again. `false`: the renderer still has one of them before it after
    /// `wait`.
    pub(crate) fn forget(&self, wait: Duration) -> bool {
        // one that was stopped in the queue is over at once, and stays there until its turn
        let before = |v: &mut Vec<Job>| v.iter().any(|j| !j.finished() || (j.stop && j.secs == 0.0));
        let (mut v, late) = self.cv.wait_timeout_while(self.m.lock().unwrap(), wait, before).unwrap();
        if late.timed_out() {
            return false;
        }
        v.clear();
        self.imgs.lock().unwrap().clear();
        *self.view.lock().unwrap_or_else(|e| e.into_inner()) = None;
        true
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
    /// Files and folders of picture layers.
    pub layers: Vec<PathBuf>,
    pub ms: f64,
    pub image: Option<Image>,
    /// Inline JPEG of the first frame (stills with `inline`).
    pub jpeg: Option<Vec<u8>>,
    /// What the camera made of the light ([`NativeWork::probe`]) and what was simulated for it, as reply lines.
    pub said: String,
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
    /// Picture layers beside every PNG; with an EXR as `out`, instead of it.
    pub layers: Option<crate::layerfile::Ask>,
    pub job: Option<u32>,
    pub reply: Option<Sender<Result<NativeDone, BackendError>>>,
    /// The review a final or check carries (as a Blender render's): read on the rendered frame.
    pub review: Option<crate::review::Review>,
    /// Measured before the first frame: the exposure of a scene that sets none. Without `frames` it is all there is to do.
    pub probe: Option<Probe>,
    /// A `render` somebody asked for, no look and no check: its film may be tuned.
    pub tune: Option<tune::Call>,
}

impl NativeWork {
    /// All frames it draws.
    pub(crate) fn wanted(&self) -> Vec<i32> {
        self.frames.iter().copied().chain(self.stills.iter().map(|s| s.0)).collect()
    }

    /// `kiln tune`: nothing is drawn but tests.
    fn only_tests(&self) -> bool {
        self.tune.as_ref().is_some_and(|c| c.only)
    }
}

/// Measures the exposure of the scene of `w` and puts it in; what to say about it. A film that Kiln tunes would wait for a full card
/// and then be drawn in the wrong light: it ends here, as others do at their first frame.
fn settle(
    b: &mut dyn RenderBackend,
    w: &mut NativeWork,
    jobs: &Jobs,
    between: &mut dyn FnMut(&mut dyn RenderBackend, &NativeWork) -> Result<bool, BackendError>,
) -> Result<String, BackendError> {
    let Some(p) = w.probe.take() else {
        return Ok(String::new());
    };
    let _ = b.layers(None);
    let mut lost = None;
    p.run(&w.scene, &mut |s, f| {
        jobs.stopped(w.job).ok()?;
        between(b, w).ok()?;
        b.sync(s, &w.dir).and_then(|()| b.frame(f, &p.req)).map_err(|e| lost = Some(e)).ok()
    });
    let chosen = |c: &tune::Call| c.only || w.video && tune::chooses(&w.scene, c.spp, &w.frames, &w.req, w.layers.is_some());
    let tuned = w.tune.as_ref().is_some_and(chosen);
    match lost.filter(|e: &BackendError| tuned && e.code == "E_GPU" && p.known().is_none()) {
        Some(e) => Err(e),
        None => Ok(p.apply(&mut w.scene)),
    }
}

/// `render far=`: puts the picture of the far world into the scene of `w`; what to say about it.
fn distant(b: &mut dyn RenderBackend, w: &mut NativeWork, jobs: &Jobs) -> Result<String, BackendError> {
    let (job, layers) = (w.job, w.layers.is_some());
    let done = crate::far::run(b, &w.scene, &w.dir, &w.frames, &w.req, layers, &mut || jobs.stopped(job))?;
    Ok(done.map_or(String::new(), |d| {
        w.scene = d.scene;
        d.said
    }))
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
        /// The exposure, and the native render thread's word that it is measured.
        probe: Option<(Probe, Receiver<Result<NativeDone, BackendError>>)>,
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

/// The end of a program that drew, with what its renderer still holds: everything it drew and said is written by now. On
/// Linux the card gets its memory back with the process and not piece by piece: NVIDIA's driver takes seconds to take a
/// scene apart, and now and then it does not come back from it.
pub fn end<T>(held: T, code: u8) -> ! {
    use std::io::Write;
    let _ = (std::io::stdout().flush(), std::io::stderr().flush());
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn _exit(code: std::ffi::c_int) -> !;
        }
        std::mem::forget(held);
        // SAFETY: libc's `_exit` runs no destructor and no exit handler
        unsafe { _exit(code.into()) }
    }
    #[cfg(not(target_os = "linux"))]
    {
        drop(held);
        std::process::exit(code.into())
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
    /// let other = std::fs::OpenOptions::new().read(true).append(true).create(true).open(&p).unwrap();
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
                            .read(true) // Windows locks no file that is open for appending only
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
            // twice within the moment in which a long run lets go of them (`kiln farm-part`)
            std::thread::sleep((end - now).min(Duration::from_millis(40)));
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

/// The next work, or `None` when there will be none. Looks at the card meanwhile, when somebody wants to know.
fn next_work(rx: &Receiver<NativeWork>, jobs: &Jobs, be: Option<&dyn RenderBackend>) -> Option<NativeWork> {
    while jobs.watch.load(Ordering::Relaxed) {
        *jobs.card.lock().unwrap_or_else(|e| e.into_inner()) = be.and_then(|b| b.card());
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(w) => return Some(w),
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    rx.recv().ok()
}

/// `f`; a panic in it is an error like any other. A worker that ended with one would leave its job open, and whoever waits
/// for that job would wait for ever.
pub(crate) fn caught<T>(f: impl FnOnce() -> Result<T, BackendError>) -> Result<T, BackendError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|e| {
        let why = e.downcast_ref::<String>().map(String::as_str).or(e.downcast_ref::<&str>().copied());
        let why = format!("the renderer broke off: {}", why.unwrap_or("no reason given").trim());
        Err(BackendError::new(BROKE, why, "a fault in Kiln: start the program again, and please report it"))
    })
}

/// The code of [`caught`].
const BROKE: &str = "E_CRASH";

/// The native render worker.
pub fn render_worker(mut factory: RenderFactory, jobs: Arc<Jobs>) -> Lazy<NativeWork> {
    Lazy {
        tx: None,
        done: None,
        start: Some(Box::new(move || {
            spawn_worker("kiln-render", move |rx: Receiver<NativeWork>| {
                let locks = GpuLocks::from_env();
                let wait = GpuLocks::wait_from_env();
                let mut be: Option<Box<dyn RenderBackend>> = None;
                // it may have stopped halfway through a change of what it holds: no job after that one uses it
                let mut broke: Option<BackendError> = None;
                // jobs that came in while a film ran, in their order
                let mut later = VecDeque::new();
                while let Some(mut w) = later.pop_front().or_else(|| {
                    if broke.is_some() && be.is_some() {
                        // taken apart when nobody waits, and on Linux with the program (`end`): NVIDIA's driver does not always
                        // come back from it, and all later jobs would wait for ever instead of being told
                        if let Ok(w) = rx.try_recv() {
                            return Some(w);
                        }
                        let old = be.take();
                        if cfg!(target_os = "linux") {
                            std::mem::forget(old);
                        } else {
                            let _ = caught(|| {
                                drop(old);
                                Ok(())
                            });
                        }
                    }
                    next_work(&rx, &jobs, be.as_deref())
                }) {
                    if jobs.stopped(w.job).is_err_and(|e| jobs.ended(w.job, e)) {
                        continue;
                    }
                    // inline calls (a reply waiting) give up on a busy GPU; queued jobs wait, and what is measured for one
                    let inline = w.reply.is_some() && !w.frames.is_empty();
                    let r = match locks.acquire(inline.then_some(wait)) {
                        None => Err(locks.busy(wait)),
                        Some(_held) => {
                            if let Some(j) = w.job {
                                jobs.start(j);
                            }
                            let t0 = Instant::now();
                            // a liquid of its scene stops with it
                            let (all, id) = (jobs.clone(), w.job);
                            let draw = || {
                                if let Some(e) = &broke {
                                    return Err(e.clone());
                                }
                                // one that could not be opened (a full card) is asked for again by the next job
                                let b = match &mut be {
                                    Some(b) => b,
                                    None => be.insert(factory()?),
                                };
                                let mut next = |b: &mut dyn RenderBackend, w: &NativeWork| {
                                    checks(b, w, &rx, &mut later, &jobs)
                                };
                                // what tuning finds belongs to the scene as it was written
                                let own = w.scene.clone();
                                let mut said = settle(b.as_mut(), &mut w, &jobs, &mut next)?;
                                let whole = w.scene.clone();
                                let far = distant(b.as_mut(), &mut w, &jobs);
                                let r = far.and_then(|t| {
                                    said += &t;
                                    // the tests take minutes: what is kept is said before them
                                    let (there, plain) = began(&w, &own);
                                    if let Some(c) = &mut w.tune {
                                        c.begun = plain;
                                    }
                                    if let Some(j) = w.job.filter(|_| there > 0) {
                                        jobs.with_film(j, |x| x.kept = there);
                                        jobs.progress(j, there);
                                    }
                                    let mut between = |b: &mut dyn RenderBackend| next(b, &w);
                                    if w.only_tests() {
                                        let said = tune::alone(b.as_mut(), &w, &own, &jobs, &mut between)?;
                                        return Ok(NativeDone {
                                            backend: b.backend(),
                                            engine: b.engine(w.req.mode),
                                            denoised: String::new(),
                                            files: vec![],
                                            layers: vec![],
                                            ms: t0.elapsed().as_secs_f64() * 1000.0,
                                            image: None,
                                            jpeg: None,
                                            said: b.told() + &said,
                                        });
                                    }
                                    let held = hold(&w, &own)?;
                                    let tune = tune::tuned(b.as_mut(), &w, &own, &jobs, &mut between);
                                    drop(held);
                                    // the stop may have come with the last test
                                    let tune = tune.and_then(|t| jobs.stopped(w.job).map(|()| t));
                                    let tune = tune.map_err(|e| with_kept(e, there, w.frames.len()))?;
                                    if let Some(j) = w.job.filter(|_| w.tune.is_some()) {
                                        jobs.by_tune(j, !tune.plain(), w.req.spp);
                                    }
                                    let tune = RefCell::new(tune);
                                    let r = run_native(b.as_mut(), &w, &tune, &jobs, t0, &mut between);
                                    said += &tune.borrow().said(&w.frames);
                                    r
                                });
                                b.tested();
                                // what is said about the scene is about all of it
                                w.scene = whole;
                                r.map(|d| NativeDone { said: said + &d.said, ..d })
                            };
                            let r = caught(|| kiln_io::liquid::stoppable(move || all.stopped(id).is_err(), draw));
                            if let Some(e) = r.as_ref().err().filter(|e| e.code == BROKE) {
                                broke = Some(e.clone());
                            }
                            r.map_err(|e| if e.code == "E_STOPPED" { e } else { jobs.stopped(id).err().unwrap_or(e) })
                        }
                    };
                    if let Some(j) = w.job {
                        if let Ok(Some(jp)) = r.as_ref().map(|d| d.jpeg.clone()) {
                            jobs.set_image(j, jp);
                        }
                        let said = caught(|| {
                            r.as_ref()
                                .map(|d| {
                                    if w.only_tests() {
                                        return format!("\n{}", d.said.trim_start());
                                    }
                                    let faster = crate::far::hint(&w.scene, &w.dir, &w.frames, &w.req, w.layers.is_some());
                                    let tail = w.review.as_ref().map(|rv| {
                                        review_tail(
                                            &w.scene, &d.files, &w.frames, w.video, &w.stills, rv,
                                        )
                                    });
                                    done_txt(&w.dir, &d.files, &w.stills)
                                        + &crate::layerfile::txt(&w.dir, &d.layers)
                                        + &d.denoised
                                        + &d.said
                                        + &tail.unwrap_or_default()
                                        + &faster
                                })
                                .map_err(Clone::clone)
                        });
                        jobs.finish(j, said.map_err(Into::into));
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
            kiln_io::glb::slashes(x.1.strip_prefix(dir).unwrap_or(&x.1))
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
    let rel = |p: &PathBuf| kiln_io::glb::slashes(p.strip_prefix(dir).unwrap_or(p));
    match files {
        [] => "-> (memory)".into(),
        [a] => format!("-> {}", rel(a)),
        [a, .., b] => format!("-> {} .. {} ({} files)", rel(a), rel(b), files.len()),
    }
}

/// Samples of the PNG stills of a `pt` video (`render stills=`).
pub const STILL_SPP: u32 = 256;

/// Between two frames of the film `w`: answer the checks that wait (a caller blocks on them) and put the scene of the
/// film back; every other job goes to `later`. `true`: a check was answered.
fn checks(
    b: &mut dyn RenderBackend,
    w: &NativeWork,
    rx: &Receiver<NativeWork>,
    later: &mut VecDeque<NativeWork>,
    jobs: &Jobs,
) -> Result<bool, BackendError> {
    let mut any = false;
    while let Ok(mut x) = rx.try_recv() {
        if x.reply.is_none() || x.video || x.job.is_some() {
            later.push_back(x);
            continue;
        }
        let t0 = Instant::now();
        let said = settle(b, &mut x, jobs, &mut |_, _| Ok(false)).unwrap_or_default();
        let r = run_native(b, &x, &RefCell::default(), jobs, t0, &mut |_| Ok(false));
        if let Some(tx) = &x.reply {
            let _ = tx.send(r.map(|d| NativeDone { said: said + &d.said, ..d }));
        }
        any = true;
    }
    if any {
        b.sync(&w.scene, &w.dir)?;
        b.layers(w.layers.as_ref())?;
    }
    Ok(any)
}

/// What the pictures of the film `w` depend on.
fn film_key(w: &NativeWork) -> u64 {
    // samples and size count as this render takes them, not as the scene or the call says them; a part that is drawn with
    // others says so in its mark
    let mut s = (*w.scene).clone();
    (s.render.spp, s.render.spp_set, s.render.tune, s.rev) = (0, false, None, 0);
    s.tune.clear();
    let text = format!(
        "{}\n{:?} {} {:?}",
        kiln_lang::print(&s),
        w.req,
        w.fps,
        (w.frames.first(), w.frames.last())
    );
    film::key(&text, &w.dir)
}

/// The file and the call of the film `w`, when it keeps its parts and Kiln tunes it. `own`: its scene as it was written.
fn tested<'a>(w: &'a NativeWork, own: &Scene) -> Option<(&'a PathBuf, &'a tune::Call)> {
    let film = w.job.is_some() && w.video && w.req.mode == NativeMode::Pt && w.frames.len() >= FILM_MIN && tune::on(own);
    w.out.as_ref().zip(w.tune.as_ref()).filter(|_| film)
}

/// Another program that renders the film `w`, or a folder that cannot be made, ends it before its tests: they take minutes.
fn hold(w: &NativeWork, own: &Scene) -> Result<Option<film::Hold>, BackendError> {
    tested(w, own).map(|(out, _)| film::Hold::new(out).map_err(|e| parts_err(out, e))).transpose()
}

/// Frames that an earlier render of the film `w` left, when Kiln tunes it. `true`: the first of them are plain. `own`: its scene as
/// it was written.
fn began(w: &NativeWork, own: &Scene) -> (usize, bool) {
    let Some((out, call)) = tested(w, own) else {
        return (0, false);
    };
    let (key, total) = (film_key(w), w.frames.len());
    let plain = |(n, mark): (usize, u32)| Tuned::of(own, call.spp).mark(&w.frames[..n], w.req) == mark;
    (Parts::there(out, key, total), Parts::first(out, key, total).is_some_and(plain))
}

/// The parts of the film `w`, with the call that asks for it again, and how many frames were there. `first` is told that number
/// before `mark` decides which of them are kept.
fn film_parts(
    w: &NativeWork,
    out: &std::path::Path,
    mark: &dyn Fn(usize, usize) -> u32,
    first: impl FnOnce(usize) -> Result<(), BackendError>,
) -> Result<(Parts, usize), BackendError> {
    let (a, b) = (
        w.frames.first().unwrap_or(&0),
        w.frames.last().unwrap_or(&0),
    );
    let to = kiln_io::glb::slashes(out.strip_prefix(&w.dir).unwrap_or(out));
    let r = &w.req;
    // named here they would keep Kiln from choosing them
    let kiln = w.tune.as_ref().is_some_and(|t| tune::chooses(&w.scene, t.spp, &w.frames, r, w.layers.is_some()));
    let spp = if kiln { String::new() } else { format!(" spp={}", r.spp) };
    let call = format!("render mode=pt frames={a}..{b} res={}x{}{spp} out={to}", r.w, r.h);
    let (key, total) = (film_key(w), w.frames.len());
    let there = Parts::there(out, key, total);
    first(there).map_err(|e| with_kept(e, there, total))?;
    let parts = Parts::open(out, key, &call, total, mark).map_err(|e| parts_err(out, e))?;
    Ok((parts, there))
}

/// The last ten real frames of a tuned film and their seconds, to compare with what its tests think now: a check changes that.
#[derive(Default)]
struct Pace(VecDeque<(i32, f64)>);

impl Pace {
    /// Seconds for the frames that are `left`, now that `frame` is there and took so many; `None` when no test has told any.
    fn rest(&mut self, t: &Tuned, frame: i32, left: &[i32], took: f64) -> Option<f64> {
        let thought = t.takes(&[frame]);
        if thought <= 0.0 {
            return None;
        }
        // one that was drawn before its turn, to check it, takes no time
        if took > 0.2 * thought {
            self.0.push_back((frame, took));
            self.0.drain(..self.0.len().saturating_sub(10));
        }
        let real: f64 = self.0.iter().map(|p| p.1).sum();
        let thought = t.takes(&self.0.iter().map(|p| p.0).collect::<Vec<_>>());
        Some(t.takes(left) * if thought > 0.0 { real / thought } else { 1.0 })
    }
}

/// An error of the folder that keeps the parts of `out`.
pub(crate) fn parts_err(out: &std::path::Path, e: std::io::Error) -> BackendError {
    if e.kind() == std::io::ErrorKind::WouldBlock {
        return BackendError::new(
            "E_BUSY",
            e.to_string(),
            "wait for that render, or give this one another out=",
        );
    }
    io_err(out, e)
}

/// `e` ended a film: say what is kept.
fn with_kept(mut e: BackendError, done: usize, total: usize) -> BackendError {
    if done > 0 {
        e.msg = format!("{}; {done} of {total} frames are kept: the same render goes on there", e.msg);
    }
    e
}

/// `tune`: what each frame is drawn with.
fn run_native(
    b: &mut dyn RenderBackend,
    w: &NativeWork,
    tune: &RefCell<Tuned>,
    jobs: &Jobs,
    t0: Instant,
    between: &mut Between,
) -> Result<NativeDone, BackendError> {
    jobs.stopped(w.job)?;
    let _all = kiln_io::times::step("job");
    if jobs.once.load(std::sync::atomic::Ordering::Relaxed) {
        b.only(w.wanted(), &w.req);
    }
    b.sync(&w.scene, &w.dir)?;
    // for every job: the one before may have asked for some
    b.layers(w.layers.as_ref())?;
    let (mut files, mut layers) = (vec![], vec![]);
    let mut image = None;
    let mut jpeg = None;
    let mut again = String::new();
    let job = w.job;
    let prog = |n: usize| {
        if let Some(j) = job {
            jobs.progress(j, n);
        }
    };
    let req = |f: i32| tune.borrow().req(f, w.req);
    match (&w.out, w.video) {
        (Some(out), true) => {
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| io_err(p, e))?;
            }
            let n = Cell::new(0);
            let mut first = None;
            let mut stills: Vec<Image> = vec![];
            let film = w
                .job
                .filter(|_| w.req.mode == NativeMode::Pt && w.frames.len() >= FILM_MIN);
            let mark = |first: usize, n: usize| tune.borrow().mark(&w.frames[first..first + n], w.req);
            let mut parts = match film {
                Some(_) => Some(film_parts(w, out, &mark, |n| tune.borrow_mut().again(b, w, jobs, &w.frames[..n], between))?),
                None => None,
            };
            let (kept, there) = parts.as_ref().map_or((0, 0), |p| (p.0.done(), p.1));
            if there > kept {
                again = format!("\n! {} of {there} kept frames are drawn again: their samples are others now", there - kept);
            }
            n.set(kept);
            if let Some(j) = film {
                jobs.with_film(j, |x| x.kept = kept);
                prog(kept);
            }
            let mut one = Clock::start();
            // seconds of checks between the frames, and when the last frame was there
            let checking = Cell::new(0.0);
            let (mut last, mut pace) = (0.0, Pace::default());
            let mut each = |f: i32, img: &Image| {
                // a film keeps this frame: it stops after it
                if film.is_none() {
                    jobs.stopped(w.job)?;
                }
                if let Some((_, p)) = w.stills.iter().find(|s| s.0 == f) {
                    crate::backend::write_file(p, &crate::backend::png_bytes(img))?;
                    if w.inline {
                        stills.push(img.clone());
                    }
                }
                if n.get() == 0 && w.inline {
                    first = crate::preview::jpeg(img).ok();
                }
                n.set(n.get() + 1);
                let new = n.get() - kept;
                if let Some(j) = film {
                    let now = one.secs() - checking.get();
                    let s = now / (new.max(2) - 1) as f64;
                    // the first one starts everything up: its time tells nothing about the others
                    let took = if new == 1 { 0.0 } else { now - last };
                    // with `still=auto` most frames take far less than one that was tested
                    let rest = (!w.scene.render.still).then(|| pace.rest(&tune.borrow(), f, &w.frames[n.get()..], took)).flatten();
                    last = now;
                    if new == 1 {
                        one = Clock::start();
                        checking.set(0.0);
                        last = 0.0;
                    }
                    jobs.with_film(j, |x| (x.frame, x.rest, x.tuning) = (Some((s, new)), rest, None));
                }
                prog(n.get());
                Ok(())
            };
            match parts.take() {
                None => {
                    // its name comes when it is whole: the program ends in the middle when its client is gone
                    let name = out.file_name().unwrap_or_default().to_string_lossy();
                    let part = out.with_file_name(format!(".part.{name}"));
                    let r = b.video(&w.frames, w.fps, &req, &part, &mut each, between);
                    if r.is_err() {
                        let _ = std::fs::remove_file(&part);
                    }
                    r?;
                    std::fs::rename(&part, out).map_err(|e| {
                        let mut e = io_err(out, e);
                        e.msg = format!("{}; the film is in {}", e.msg, part.display());
                        e
                    })?;
                }
                Some((mut parts, _)) => {
                    while n.get() < w.frames.len() {
                        jobs.stopped(film).map_err(|e| with_kept(e, parts.done(), parts.total()))?;
                        let (from, t) = (n.get(), Clock::start());
                        let first = w.frames[from];
                        let checked = tune.borrow_mut().begin(b, w, jobs, first, between);
                        checked.map_err(|e| with_kept(e, parts.done(), parts.total()))?;
                        checking.set(checking.get() + t.secs());
                        // the next frame that waits for a check begins a part
                        let border = tune.borrow().border(first);
                        let t = Instant::now();
                        let mut cut = |b: &mut dyn RenderBackend| {
                            let r = between(b)?;
                            if jobs.stopped(film).is_err()
                                || w.frames.get(n.get()).zip(border).is_some_and(|(f, b)| *f >= b)
                                || Parts::full(n.get() - from, t.elapsed())
                            {
                                return Err(BackendError::new(CUT, "", ""));
                            }
                            Ok(r)
                        };
                        b.video(
                            &w.frames[from..],
                            w.fps,
                            &req,
                            &parts.next(),
                            &mut each,
                            &mut cut,
                        )
                        .map_err(|e| with_kept(e, parts.done(), parts.total()))?;
                        let drawn = n.get() - from;
                        parts.add(drawn, mark(from, drawn)).map_err(|e| parts_err(out, e))?;
                    }
                    parts
                        .finish(out, |p, to| b.join(p, f64::from(w.fps), to))
                        .map_err(|e| parts_err(out, e))?;
                }
            }
            // pictures the reply shows, from frames an earlier render made
            if kept > 0 && w.inline && w.stills.is_empty() {
                first = crate::preview::jpeg(&b.frame(w.frames[0], &req(w.frames[0]))?).ok();
            }
            // the frames of the film are good enough for its stills
            let fine = w.req.spp >= STILL_SPP && w.stills.iter().all(|s| req(s.0) == w.req);
            if kept > 0 && fine {
                let mut early = vec![];
                for (f, p) in w.stills.iter().filter(|s| w.frames[..kept].contains(&s.0)) {
                    let img = b.frame(*f, &w.req)?;
                    crate::backend::write_file(p, &crate::backend::png_bytes(&img))?;
                    early.push(img);
                }
                if w.inline {
                    early.append(&mut stills);
                    stills = early;
                }
            }
            jpeg = first;
            files.push(out.clone());
            // pt stills are hero frames: rendered again at 256+ spp (rm6 spent 6 calls setting
            // samples and re-rendering its hero frame after the video)
            if w.req.mode == NativeMode::Pt && !fine {
                let mut imgs = vec![];
                for (f, p) in &w.stills {
                    let img = b.frame(
                        *f,
                        &FrameReq {
                            spp: w.req.spp.max(STILL_SPP),
                            ..w.req
                        },
                    )?;
                    crate::backend::write_file(p, &crate::backend::png_bytes(&img))?;
                    imgs.push(img);
                    between(b)?;
                }
                stills = imgs;
            }
            // inline: the stills (several: one sheet) say more than the first video frame
            if w.inline && !stills.is_empty() {
                jpeg = crate::preview::sheet_jpeg(&stills).ok();
            }
        }
        (out, _) => {
            let once = w.layers.is_none() && jobs.once.load(std::sync::atomic::Ordering::Relaxed);
            let many = w.frames.len() > 1;
            let alone = once && (!many || (w.scene.render.shutter > 0.0 && b.one_by_one(&w.req)));
            let mut all = || -> Result<(), BackendError> {
                if many && !alone {
                    b.film_start(&w.frames, &w.req)?;
                }
                for (i, f) in w.frames.iter().enumerate() {
                    jobs.stopped(w.job)?;
                    if alone && i > 0 {
                        b.only(vec![*f], &w.req);
                        b.sync(&w.scene, &w.dir)?; // the picture before took it along
                    }
                    let r = req(*f);
                    let img = match (alone, many) {
                        (true, _) => b.last_frame(*f, &r),
                        (_, true) => b.film_frame(*f, &r),
                        _ => b.frame(*f, &r),
                    }?;
                    if let Some(out) = out {
                        let p = frame_path(out, *f, many);
                        if let Some(d) = p.parent() {
                            std::fs::create_dir_all(d).map_err(|e| io_err(d, e))?;
                        }
                        if let Some(ask) = &w.layers {
                            layers.extend(b.save_layers([img.w, img.h], &p, ask)?);
                        }
                        if !crate::layerfile::is(&p) {
                            let _t = kiln_io::times::step("write the PNG");
                            std::fs::write(&p, b.png(&img)).map_err(|e| io_err(&p, e))?;
                            files.push(p);
                        }
                    }
                    if i == 0 && w.inline {
                        jpeg = crate::preview::jpeg(&img).ok();
                    }
                    if i == 0 && w.keep_image {
                        image = Some(img);
                    }
                    prog(i + 1);
                    if many {
                        between(b)?;
                    }
                }
                Ok(())
            };
            let r = all();
            if many && !alone {
                b.film_end(r.is_ok());
            }
            r?;
        }
    }
    Ok(NativeDone {
        backend: b.backend(),
        engine: b.engine(w.req.mode),
        denoised: b.denoised(&w.req),
        files,
        layers,
        ms: t0.elapsed().as_secs_f64() * 1000.0,
        image,
        jpeg,
        said: b.told() + &again,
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
                let mut be = caught(factory);
                for mut w in rx {
                    let mut said = String::new();
                    if let BridgeWork::Render {
                        scene, probe, job, ..
                    } = &mut w
                    {
                        if jobs
                            .stopped(Some(*job))
                            .is_err_and(|e| jobs.ended(Some(*job), e))
                        {
                            continue;
                        }
                        // before the locks: the thread that measures takes them too
                        if let Some((p, measured)) = probe {
                            let _ = measured.recv();
                            said = p.apply(scene);
                        }
                    }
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
                            probe: _,
                        } => {
                            jobs.start(job);
                            let r = match be.as_mut() {
                                Err(e) => Err(e.clone()),
                                Ok(b) => {
                                    if let Some(p) = req.out.parent() {
                                        let _ = std::fs::create_dir_all(p);
                                    }
                                    caught(|| b.render(&scene, &dir, &req, &mut |n| jobs.progress(job, n)))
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
                                let exr: Vec<PathBuf> =
                                    files.iter().filter(|_| !req.layers.is_empty()).map(|f| f.with_extension("exr")).collect();
                                let f = done_txt(&dir, &files, &req.stills) + &crate::layerfile::txt(&dir, &exr);
                                let f = if d.note.is_empty() {
                                    f
                                } else {
                                    format!("{f}; {}", d.note)
                                };
                                // a black / blown / flat frame, said before a final
                                f + &said
                                    + &jobs.view_change(job, &crate::look::view_key(&scene))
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
                                Ok(b) => caught(|| b.render(&scene, &dir, &req, &mut |_| {})).and_then(|d| {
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
                                Ok(b) => caught(|| b.run(&scene, &dir, &code)),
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

#[cfg(test)]
mod first_picture {
    use super::*;

    #[test]
    fn a_job_says_what_its_first_picture_waits_for() {
        let jobs = Jobs::default();
        let id = jobs.add("pt".into(), 20);
        let line = |w| jobs.get(&[id])[0].line_with(w);
        jobs.start(id);
        assert!(line(Some("preparing")).ends_with("pt; preparing"));
        assert!(line(None).ends_with("pt"));
        jobs.progress(id, 1);
        assert!(line(Some("preparing")).ends_with("pt"));
    }
}
