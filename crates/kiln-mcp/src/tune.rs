//! Tuning of films as an agent meets it: what kiln-tune found stands in `film.tune` beside the scene, what a hand sets in
//! `tune` lines of the scene. A hand always wins, and trouble with a test never stops a film: it is drawn plain then.
//! See `inspect what=help sel=tune`.
use crate::backend::{BackendError, Between, FrameReq, NativeMode, RenderBackend};
use crate::jobs::{span, Jobs, NativeWork, FILM_MIN};
use crate::out::ToolError;
use kiln_ir::{Scene, Stretch};
use kiln_tune::notebook::{Block, Line, Notebook, Played};
#[cfg(any(feature = "render", test))]
use kiln_tune::places::Rect;
use kiln_tune::search::{passed, why_not, Found, From};
#[cfg(any(feature = "render", test))]
use kiln_tune::see::Picture;
use kiln_tune::steps::Run;
pub(crate) use kiln_tune::time::short;
use kiln_tune::{Ask, Bench, ByHand, Facts, Film, Got, Plan, Set, TUNE_VERSION};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// A card that fails gets this much time to come back, seconds; after that the film is drawn plain.
const PAUSES: [u64; 2] = if cfg!(test) { [0, 0] } else { [5, 30] };

/// What tuning needs to know of a `render` call.
#[derive(Clone, Debug, Default)]
pub struct Call {
    /// The scene file.
    pub file: PathBuf,
    /// The call names `spp=`.
    pub spp: bool,
    /// The camera it names; empty: none.
    pub cam: String,
    /// The tests alone, no film: `kiln tune`.
    pub only: bool,
    /// As if nothing was ever tested.
    pub again: bool,
    /// The scene of a video edit: it is on the card, and the edit shows some of its frames.
    pub edit: bool,
    /// Frames that the shutter is open, when the edit plays it faster or slower than it was made ([`played`]).
    pub open: Option<f64>,
    /// Some of its pictures are there already, from an earlier render: of an edit, or of a film that drew them plain.
    pub begun: bool,
    /// The exposure that was measured for a film of `--hosts`; a film that is drawn here has it in its scene.
    pub exposure: Option<f32>,
    /// What the edit does to its pictures afterwards that brings their noise out, see [`louder`].
    pub louder: Option<String>,
}

/// Does Kiln choose what a film of this scene is drawn with? Always, unless the scene says no.
pub(crate) fn on(s: &Scene) -> bool {
    s.render.tune != Some(false)
}

fn has([a, b]: [i32; 2], frame: i32) -> bool {
    (a..=b).contains(&frame)
}

/// The picture of a film at these settings. The only place that turns them into a request: a frame that was drawn for a test
/// is found again by it.
pub(crate) fn with(base: &FrameReq, set: &Set) -> FrameReq {
    FrameReq { spp: set.spp().max(1), poses: (100.0 * set.get("poses")).round() as u16, own_grain: true, ..*base }
}

/// Does a hand name the samples of this frame?
fn by_hand(hand: &[Stretch], frame: i32) -> bool {
    hand.iter().any(|l| has(l.frames, frame) && l.set.contains_key("spp"))
}

/// Of the pictures an edit takes of a scene (time and open shutter, in its frames): the frames, and the longest shutter.
pub fn taken(pictures: &[[f64; 2]]) -> (Vec<i32>, f64) {
    let mut frames: Vec<i32> = pictures.iter().map(|p| p[0].floor() as i32).collect();
    frames.sort_unstable();
    frames.dedup();
    (frames, pictures.iter().map(|p| p[1]).fold(0.0, f64::max))
}

/// Frames that the shutter is open, when an edit plays a scene faster or slower than it was made: more of it goes by meanwhile, or
/// less.
pub fn played(own: &Scene, open: f64) -> Option<f64> {
    let made = f64::from(own.shutter());
    ((open - made).abs() > 0.01 * made).then_some(open)
}

/// What a film of the scene `own` changes of it: drawn with this exposure, the shutter open for so many frames.
pub(crate) fn way(own: &Scene, exposure: f32, open: Option<f64>) -> Played {
    let round = |v: f64, n: f64| (v * n).round() / n;
    let made = f64::from(own.shutter());
    let speed = open.filter(|_| made > 0.0).map_or(1.0, |o| round(o / made, 1e4));
    Played { stops: round(f64::from(exposure) - f64::from(own.render.exposure), 1e3), speed }
}

/// What the lines of a hand say about a frame, over `set`; the later line wins, key by key.
fn over(hand: &[Stretch], frame: i32, set: Set) -> Set {
    let mine = hand.iter().filter(|l| has(l.frames, frame));
    mine.flat_map(|l| &l.set).fold(set, |s, (k, v)| s.with(k, *v))
}

/// A frame as the `lines` of a hand want it. No line for it: `base`.
pub fn req(lines: &[Stretch], frame: i32, base: FrameReq) -> FrameReq {
    if base.mode != NativeMode::Pt || !lines.iter().any(|l| has(l.frames, frame)) {
        return base;
    }
    let set = Set::plain().with("spp", base.spp as f32).with("poses", f32::from(base.poses) / 100.0);
    with(&base, &over(lines, frame, set))
}

/// The `tune` lines of a scene that count in this render: none with `render tune=off`, no samples when the call names them.
pub fn lines(s: &Scene, call_spp: bool) -> Vec<Stretch> {
    if s.render.tune == Some(false) {
        return vec![];
    }
    let mut all = s.tune.clone();
    if call_spp {
        all.iter_mut().for_each(|l| {
            l.set.remove("spp");
        });
    }
    all.retain(|l| !l.set.is_empty());
    all
}

/// Does Kiln choose the samples of this film? Not when something keeps it plain.
pub(crate) fn chooses(s: &Scene, call_spp: bool, frames: &[i32], req: &FrameReq, layers: bool) -> bool {
    let row = frames.len() > 1 && frames.windows(2).all(|f| f[1] == f[0] + 1);
    let facts = facts(s, call_spp, req.denoise == kiln_ir::Denoise::Oidn, layers);
    row && req.mode == NativeMode::Pt && on(s) && refusal(s, &facts, frames, [req.w, req.h], req.spp).is_none()
}

/// The samples of a pt render for the line of its job: one number is not true of a film with stretches of its own. `film`: an MP4.
pub(crate) fn samples(s: &Scene, call_spp: bool, frames: &[i32], req: &FrameReq, film: bool, layers: bool) -> String {
    let row = frames.len() > 1 && frames.windows(2).all(|f| f[1] == f[0] + 1);
    let kiln = film && chooses(s, call_spp, frames, req, layers);
    let all = if kiln { "spp by tune".to_string() } else { format!("{}spp", req.spp) };
    let hand = lines(s, call_spp).into_iter().filter(|l| row && frames.iter().any(|f| has(l.frames, *f)));
    hand.fold(all, |t, l| format!("{t}, {} {}", l.name, words(&l)))
}

/// The squares `crop` of a picture, or all of it.
#[cfg(any(feature = "render", test))]
pub(crate) fn cut(width: usize, rgba: &[u8], crop: &[Rect]) -> Vec<Picture> {
    let rgb = |row: &[u8]| row.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<u8>>();
    if crop.is_empty() {
        return vec![Picture { width, rgb: rgb(rgba) }];
    }
    let square = |r: &Rect| {
        let (x, y, n) = (r.x as usize, r.y as usize, r.side as usize);
        let rows = (y..y + n).filter_map(|y| rgba.get(4 * (y * width + x)..4 * (y * width + x + n)));
        Picture { width: n, rgb: rows.flat_map(rgb).collect() }
    };
    crop.iter().map(square).collect()
}

/// The scene and its files, as the notebook knows them, wherever they lie. `s` as the user wrote it: before an exposure is measured.
/// `edit`: a video edit shows it, and that draws the far world with rays, whatever `far=` says.
fn key(s: &Scene, dir: &Path, file: &Path, size: [u32; 2], fps: f32, edit: bool) -> u64 {
    let mut s = s.clone();
    (s.render.spp, s.render.spp_set, s.render.tune, s.rev) = (0, false, None, 0);
    // what a hand names besides the samples counts in the tests
    s.tune = lines(&s, true);
    if edit {
        (s.render.far, s.render.far_fog) = (None, None);
    }
    let name = file.file_name().map_or("scene.kiln".into(), PathBuf::from);
    let text = kiln_lang::print(&s);
    // the text is in it, with the names its files have in a copy
    let all = match crate::carry::collect(&dir.join(name), &text) {
        Ok(f) => f.content(),
        Err(_) => kiln_tune::hash(text.as_bytes()),
    };
    kiln_tune::hash(format!("{TUNE_VERSION} {size:?} {fps} {all:x}").as_bytes())
}

fn book_of(file: &Path) -> PathBuf {
    file.with_extension("tune")
}

fn name_of(file: &Path) -> String {
    file.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Puts a result into the notebook `book`. An error says why it cannot be written.
fn keep(book: &Path, new: &Block) -> Result<(), String> {
    let name = name_of(book);
    // another film of the same scene may write at the same time
    for _ in 0..5 {
        let seen = std::fs::read_to_string(book).unwrap_or_default();
        let mut all = Notebook::parse(&seen);
        all.film = name_of(&book.with_extension("kiln"));
        all.put(new.clone());
        match kiln_lang::filetext::replace(book, &seen, &all.text()) {
            Err(kiln_lang::filetext::Denied::Changed) => {}
            r => return r.map_err(|d| d.says(&name).1),
        }
    }
    Err(format!("{name} is being written all the time"))
}

/// Where the picture is another one all at once: at a cut of the scene, and after a part that an edit leaves out.
fn cuts(own: &Scene, frames: &[i32], fps: f32) -> Vec<i32> {
    let far = kiln_tune::stretch::far(frames, f64::from(fps));
    let pairs = frames.windows(2).filter(|f| f[1] - f[0] > far || own.active_camera(f[0]) != own.active_camera(f[1]));
    pairs.map(|f| f[1]).collect()
}

/// The renderer as the search sees it.
struct Stand<'a, 'b> {
    b: &'a mut dyn RenderBackend,
    w: &'a NativeWork,
    jobs: &'a Jobs,
    /// Answers small pictures the agent asks for meanwhile.
    next: &'a mut Between<'b>,
    hand: &'a [Stretch],
    kind: String,
}

impl Bench for Stand<'_, '_> {
    fn film(&self) -> Film {
        let f = &self.w.frames;
        let frames = [f.first().copied().unwrap_or(0), f.last().copied().unwrap_or(0)];
        Film { frames, fps: f64::from(self.w.fps), size: [self.w.req.w, self.w.req.h] }
    }

    fn kind(&self) -> String {
        self.kind.clone()
    }

    fn ask(&mut self, a: &Ask) -> Result<Got, String> {
        // what a hand names besides the samples counts for both sides
        let mine = |frame: i32, set: Set| over(self.hand, frame, set).with("spp", set.get("spp"));
        let a = match a.clone() {
            Ask::Trace { frame, set, seed, area } => Ask::Trace { frame, set: mine(frame, set), seed, area },
            Ask::Film { frame, set } => Ask::Film { frame, set: mine(frame, set) },
            a => a,
        };
        let r = self.jobs.stopped(self.w.job).and_then(|()| (self.next)(self.b)).and_then(|_| match &a {
            Ask::Rows => self.b.rows(&self.w.frames, &self.w.req).map(Got::Rows),
            a => self.b.test(a, &self.w.req),
        });
        r.map_err(|e| format!("{} {}", e.code, e.msg))
    }

    fn says(&mut self, what: &str) {
        let Some(j) = self.w.job else { return };
        // later the time that is left says more
        self.jobs.with_film(j, |f| f.tuning = f.frame.is_none().then(|| what.to_string()));
    }
}

/// What each frame of a film is drawn with, and how that was found.
#[derive(Default)]
pub(crate) struct Tuned {
    /// `tune` lines of the scene.
    hand: Vec<Stretch>,
    /// Kiln's own choice.
    runs: Vec<Run>,
    plan: Option<Plan>,
    book: PathBuf,
    /// The camera that the call names.
    cam: String,
    /// How it is played, against the scene as it was written.
    played: Played,
    /// What the notebook had for these frames.
    old: Option<Block>,
    /// Card and program, as [`RenderBackend::machine`] says it.
    machine: [String; 2],
    checked: Vec<Found>,
    said: Vec<String>,
    /// Why the notebook could not be written.
    unkept: Option<String>,
    /// What the last test that failed said.
    fault: String,
}

/// A film before any test.
struct Wish<'a> {
    /// Its scene as the user wrote it, and the folder of its files.
    own: &'a Scene,
    dir: &'a Path,
    frames: &'a [i32],
    fps: f32,
    req: &'a FrameReq,
    call: &'a Call,
    /// The renderer makes test pictures.
    can: bool,
    layers: bool,
    played: Played,
}

/// What stands in the scene and in its notebook. A key of all its files: Kiln is to choose what the film is drawn with.
fn before(w: &Wish) -> (Tuned, Option<u64>) {
    let (own, call) = (w.own, w.call);
    let mut t = Tuned { hand: lines(own, call.spp), played: w.played, ..Tuned::default() };
    let named = w.frames.iter().all(|f| by_hand(&t.hand, *f));
    // tests that somebody asks for say why there are none
    if !call.only && (named || w.frames.len() < FILM_MIN || !on(own)) {
        if own.render.tune == Some(false) && !own.tune.is_empty() {
            t.said.push("render tune=off: the tune lines of the scene are not used".into());
        }
        return (t, None);
    }
    let size = [w.req.w, w.req.h];
    let facts = facts(own, call.spp, w.req.denoise == kiln_ir::Denoise::Oidn && w.can, w.layers);
    let loud = || call.louder.as_ref().map(|l| louder(l, w.req.spp));
    if let Some(why) = refusal(own, &facts, w.frames, size, w.req.spp).or_else(loud) {
        t.said.push(why);
        return (t, None);
    }
    let key = key(own, w.dir, &call.file, size, w.fps, call.edit);
    (t.book, t.cam) = (book_of(&call.file), call.cam.clone());
    let book = Notebook::read(&t.book).unwrap_or_default();
    t.old = book.known(w.frames, size, key, &t.cam, &t.played).filter(|_| !call.again).cloned();
    if book.unread > 0 && !book.old && !t.same(key) {
        let (name, film) = (name_of(&t.book), name_of(&call.file));
        t.said.push(format!("{name} was changed by hand and is not read; to overrule it: kiln edit '{film}' 'tune B spp=24'"));
    }
    (t, Some(key))
}

/// Finds out what the film `w` is drawn with. `own` is its scene as the user wrote it. Single pictures stay plain.
pub(crate) fn tuned(b: &mut dyn RenderBackend, w: &NativeWork, own: &Scene, jobs: &Jobs, next: &mut Between) -> Result<Tuned, BackendError> {
    let film = w.frames.len() > 1 && w.frames.windows(2).all(|f| f[1] == f[0] + 1);
    let call = w.tune.as_ref().filter(|c| (film || c.only || c.edit) && w.req.mode == NativeMode::Pt);
    let Some(call) = call else { return Ok(Tuned::default()) };
    let (can, played) = (b.can_test(), way(own, w.scene.render.exposure, call.open));
    let wish = Wish { own, dir: &w.dir, frames: &w.frames, fps: w.fps, req: &w.req, call, can, layers: w.layers.is_some(), played };
    let (mut t, open) = before(&wish);
    let Some(key) = open else { return Ok(t) };
    let same = t.same(key);
    if !w.video {
        // nothing compares them: they take what a film was compared with on this card
        let on = &b.machine()[0];
        let old = t.old.iter().filter(|_| same).flat_map(|o| &o.lines).filter(|l| passed(&l.checks, on));
        t.runs = old.map(run).collect();
        t.said.push(match t.runs.is_empty() {
            true => format!("not tuned: pictures are not tested, out=film.mp4 is; drawn with spp={}", w.req.spp),
            false => "tuned earlier; inspect what=tune".into(),
        });
        return Ok(t);
    }
    // a change in the middle of a shot would be seen
    if call.begun && !same {
        t.said.push("not tuned: no result is known for the frames that are kept, so the rest is drawn plain; another out= begins tuned".into());
        return Ok(t);
    }
    t.machine = b.machine();
    if !call.edit {
        load(b, w, jobs)?;
        b.layers(None)?;
    }
    let cuts = cuts(own, &w.frames, w.fps);
    let hand: Vec<ByHand> = own.tune.iter().map(|l| ByHand { name: l.name.clone(), frames: l.frames, spp: l.set.contains_key("spp") }).collect();
    let mut pauses = PAUSES.iter();
    let mut ready: Result<(), String> = Ok(());
    let mut plan = loop {
        let from = match &t.old {
            Some(o) if same => From::Same(o),
            Some(o) => From::Old(o),
            None => From::Nothing,
        };
        let mut stand = Stand { b: &mut *b, w, jobs, next: &mut *next, hand: &t.hand, kind: t.machine[0].clone() };
        let e = match ready.and_then(|()| Plan::make(&mut stand, key, &cuts, &hand, from)) {
            Ok(p) => break p,
            Err(e) => e,
        };
        jobs.stopped(w.job)?;
        b.tested();
        // only a card comes back by itself
        let Some(secs) = pauses.next().filter(|_| e.starts_with("E_GPU")) else {
            // what was found for these very files needs no test
            let old = t.old.as_ref().filter(|_| same);
            if call.only && old.is_none() {
                return Err(trouble(&e));
            }
            t.said = vec![match old {
                Some(_) => format!("! tuned earlier, not compared again: {e}; inspect what=tune"),
                None => format!("! not tuned: {e}; the film is drawn plain"),
            }];
            t.runs = old.map(known).unwrap_or_default();
            return Ok(t);
        };
        pause(*secs, w, jobs)?;
        ready = load(b, w, jobs).map_err(|e| format!("{} {}", e.code, e.msg));
    };
    // the seconds of this very machine and program are known already
    if let Some(o) = t.old.as_ref().filter(|o| same && o.machine.starts_with(&t.machine[1])) {
        plan.timed(o);
    }
    // any stretch of an edit that goes on may have pictures already
    if call.edit && call.begun {
        (0..plan.parts.len()).for_each(|i| plan.leave(i));
    }
    let tested = plan.spent > 0.0;
    t.runs = plan.runs();
    t.plan = Some(plan);
    if tested {
        t.write();
    }
    Ok(t)
}

/// `kiln tune`: all tests of the film `w`, and what the notebook says then. Nothing is drawn. An error when a test failed and no
/// result is there.
pub(crate) fn alone(b: &mut dyn RenderBackend, w: &NativeWork, own: &Scene, jobs: &Jobs, next: &mut Between) -> Result<String, BackendError> {
    let mut t = tuned(b, w, own, jobs, next)?;
    t.all(b, w, jobs, next)?;
    if let Some(e) = t.failed() {
        return Err(e);
    }
    let (file, cam) = w.tune.as_ref().map_or((Path::new(""), ""), |c| (c.file.as_path(), c.cam.as_str()));
    let lost = t.lost(&name_of(file));
    let of = ([w.req.w, w.req.h], cam, t.played, &w.frames[..]);
    let told = if lost.is_empty() { told(own, &w.dir, file, Some(of)) } else { lost.join("\n") };
    let said = t.said(&w.frames).replace("; inspect what=tune", "");
    let new = said.lines().filter(|l| !l.is_empty() && !told.lines().any(|t| t == *l));
    // why nothing was tested is said already
    Ok(new.chain(told.lines().filter(|l| !l.starts_with("nothing tested yet"))).map(|l| format!("\n{l}")).collect())
}

/// What the notebook says, frame by frame.
fn known(b: &Block) -> Vec<Run> {
    b.lines.iter().map(run).collect()
}

fn run(l: &Line) -> Run {
    Run { frames: l.frames, set: l.set, of: 0 }
}

fn facts(s: &Scene, call_spp: bool, denoised: bool, layers: bool) -> Facts {
    Facts {
        // `spp_set` is only there for a value that is the usual one
        spp_in_scene: s.render.spp_set || s.render.spp != kiln_ir::Render::default().spp,
        spp_in_call: call_spp,
        denoised,
        transparent: s.render.transparent,
        // its `comp` lines may use some
        layers: layers || kiln_lang::comp::graph(&s.render).is_ok_and(|g| !g.layers().is_empty()),
        audit: false,
    }
}

/// The scene of the film on the card, as [`crate::jobs`] loads it: another way would load all of it anew.
fn load(b: &mut dyn RenderBackend, w: &NativeWork, jobs: &Jobs) -> Result<(), BackendError> {
    if jobs.once.load(Ordering::Relaxed) {
        b.only(w.wanted(), &w.req);
    }
    b.sync(&w.scene, &w.dir)
}

fn pause(secs: u64, w: &NativeWork, jobs: &Jobs) -> Result<(), BackendError> {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(200));
        jobs.stopped(w.job)?;
    }
    Ok(())
}

/// Why a film is not tested, as its reply says it. One answer for the film, the line of its job and `inspect what=tune`. `call`: the
/// samples of the call.
fn refusal(s: &Scene, facts: &Facts, frames: &[i32], size: [u32; 2], call: u32) -> Option<String> {
    let (hand, spp) = (lines(s, facts.spp_in_call), s.render.spp);
    let camera = |f: &i32| s.active_camera(*f).and_then(|c| s.object(c));
    let two = |f: &i32| camera(f).is_some_and(|o| matches!(&o.kind, kiln_ir::ObjKind::Camera(c) if c.stereo.is_some()));
    let small = kiln_tune::places::choose(size, &[], &[], &[], 0, None).is_empty();
    let why = if s.render.tune == Some(false) {
        "`render tune=off` is written in the scene".to_string()
    } else if facts.spp_in_call {
        format!("this call names spp={call}; Kiln chooses when neither the call nor the scene does")
    } else if !frames.is_empty() && frames.iter().all(|f| by_hand(&hand, *f)) {
        "the tune lines of the scene name the samples of every frame".into()
    } else if facts.spp_in_scene {
        format!("spp={spp} is written in the scene; `render spp=auto` lets Kiln choose")
    } else {
        let why = why_not(facts, frames.len()).or(small.then_some("the picture is too small to be tested"));
        let why = why.or_else(|| frames.iter().any(two).then_some("a stereo camera draws two pictures"))?;
        format!("{why}; drawn with spp={spp}")
    };
    Some(format!("not tuned: {why}"))
}

/// Why the scene of an edit is not tested, `l` as in [`Call::louder`].
pub(crate) fn louder(l: &str, spp: u32) -> String {
    format!("not tuned: {l}, which shows noise that tests of the scene do not see; drawn with spp={spp}")
}

/// `kiln tune` ends with this when a test failed.
fn trouble(e: &str) -> BackendError {
    let (code, e) = e.strip_prefix("E_GPU ").map_or(("E_TUNE", e), |e| ("E_GPU", e));
    BackendError::new(code, format!("not tuned: {e}"), "")
}

impl Tuned {
    /// Before any test: what a hand has in the scene.
    pub(crate) fn of(s: &Scene, call_spp: bool) -> Tuned {
        Tuned { hand: lines(s, call_spp), ..Tuned::default() }
    }

    /// Is the notebook's result one for exactly these files, played like this?
    fn same(&self, key: u64) -> bool {
        self.old.as_ref().is_some_and(|o| o.is(key, &self.played))
    }

    /// Nothing is Kiln's choice: the scene or the call says what its frames are drawn with.
    pub(crate) fn plain(&self) -> bool {
        self.runs.is_empty()
    }

    /// What `frame` is drawn with.
    pub(crate) fn req(&self, frame: i32, base: FrameReq) -> FrameReq {
        match self.runs.iter().find(|r| has(r.frames, frame)).filter(|_| base.mode == NativeMode::Pt) {
            Some(r) => with(&base, &over(&self.hand, frame, r.set)),
            None => req(&self.hand, frame, base),
        }
    }

    /// Changes when one of these frames is drawn with something else.
    pub(crate) fn mark(&self, frames: &[i32], base: FrameReq) -> u32 {
        let one = |f: &i32| {
            let r = self.req(*f, base);
            format!("{} {} {}\n", r.spp, r.poses, r.own_grain)
        };
        let h = kiln_tune::hash(frames.iter().map(one).collect::<String>().as_bytes());
        (h ^ (h >> 32)) as u32
    }

    /// Before `frame` is drawn, and all that came before it is: its stretch is compared with plain, if it was not yet.
    pub(crate) fn begin(&mut self, b: &mut dyn RenderBackend, w: &NativeWork, jobs: &Jobs, frame: i32, next: &mut Between) -> Result<(), BackendError> {
        if let Some(p) = &mut self.plan {
            p.drawn_to(frame);
        }
        self.check(b, w, jobs, frame, next)
    }

    /// All stretches are compared with plain now, for a film that has none of its frames yet.
    pub(crate) fn all(&mut self, b: &mut dyn RenderBackend, w: &NativeWork, jobs: &Jobs, next: &mut Between) -> Result<(), BackendError> {
        while let Some(first) = self.border(i32::MIN) {
            self.check(b, w, jobs, first, next)?;
        }
        Ok(())
    }

    fn check(&mut self, b: &mut dyn RenderBackend, w: &NativeWork, jobs: &Jobs, frame: i32, next: &mut Between) -> Result<(), BackendError> {
        let Some(p) = &mut self.plan else { return Ok(()) };
        let mut any = false;
        // a check can move a border, so that another stretch begins here
        while let Some(part) = self.runs.iter().find(|r| has(r.frames, frame)).map(|r| r.of).filter(|i| p.due(*i)) {
            let mut stand = Stand { b: &mut *b, w, jobs, next: &mut *next, hand: &self.hand, kind: self.machine[0].clone() };
            let (found, end) = p.check(&mut stand, part);
            jobs.stopped(w.job)?;
            self.checked.extend(found);
            if let Err(e) = end {
                self.fault = e.clone();
                b.tested();
                let mut back = load(b, w, jobs);
                for secs in PAUSES {
                    if back.as_ref().is_err_and(|e| e.code == "E_GPU") {
                        pause(secs, w, jobs)?;
                        back = load(b, w, jobs);
                    }
                }
                back?;
                let (name, set) = (&p.parts[part].name, p.parts[part].set.text());
                self.said.push(format!("! {name} could not be compared with plain ({e}): drawn with {set}"));
            }
            self.runs = p.runs();
            any = true;
        }
        if any {
            self.write();
        }
        Ok(())
    }

    /// Before a film goes on whose frames `there` are drawn: the stretches they belong to are compared now, if they were not
    /// yet. Afterwards it would be a change in the middle of a stretch.
    pub(crate) fn again(&mut self, b: &mut dyn RenderBackend, w: &NativeWork, jobs: &Jobs, there: &[i32], next: &mut Between) -> Result<(), BackendError> {
        let Some(last) = there.last() else { return Ok(()) };
        // what this kind of card drew without a comparison stays: the stop said that it is kept
        if let Some(p) = &mut self.plan {
            let compared = |i: &usize| p.parts[*i].checks.iter().any(|c| c.on == p.kind);
            let (done, rest): (Vec<usize>, Vec<usize>) = (0..p.parts.len()).partition(compared);
            let begun: Vec<usize> = rest.into_iter().filter(|i| !done.is_empty() && p.parts[*i].stretch.frames[0] <= *last).collect();
            begun.into_iter().for_each(|i| p.leave(i));
        }
        loop {
            let waits = self.plan.as_ref().and_then(|p| self.runs.iter().find(|r| r.frames[0] <= *last && p.due(r.of)));
            let Some(first) = waits.map(|r| r.frames[0]) else { return Ok(()) };
            self.begin(b, w, jobs, first, next)?;
        }
    }

    /// The first frame after `frame` that must not be drawn before something is checked.
    pub(crate) fn border(&self, frame: i32) -> Option<i32> {
        let p = self.plan.as_ref()?;
        self.runs.iter().filter(|r| r.frames[0] > frame && p.due(r.of)).map(|r| r.frames[0]).min()
    }

    /// The knobs of a frame, for its time.
    fn set(&self, frame: i32) -> Set {
        let own = self.runs.iter().find(|r| has(r.frames, frame)).map_or(Set::plain(), |r| r.set);
        over(&self.hand, frame, own)
    }

    /// Seconds these frames take as far as is known; 0 when nothing is.
    pub(crate) fn takes(&self, frames: &[i32]) -> f64 {
        self.plan.as_ref().map_or(0.0, |p| p.takes(frames, &|f| self.set(f)))
    }

    /// The result as the notebook takes it; nothing when a test is missing.
    fn block(&self) -> Option<Block> {
        let p = self.plan.as_ref().filter(|p| !p.guessed)?;
        let mut new = p.block(&self.machine[1]);
        (new.cam, new.played) = (self.cam.clone(), self.played);
        let holds = |b: &Block| b.lines.iter().map(|l| l.frames[1] - l.frames[0] + 1).sum::<i32>();
        if let Some(o) = self.old.as_ref().filter(|o| o.is(new.key, &new.played)) {
            if holds(o) == holds(&new) {
                new.early |= o.early;
            } else if let Some(all) = p.onto(o) {
                new = all;
            }
        }
        Some(new)
    }

    /// Writes the notebook. When its folder is closed the result serves this film alone.
    fn write(&mut self) {
        let Some(new) = self.block() else { return };
        // some frames of a known film: when a check changed more than its own stretch, this film goes on with what it found itself
        let other = |r: &Run| (r.frames[0]..=r.frames[1]).any(|f| new.at(f).is_some_and(|l| l.set != r.set));
        let own = self.plan.as_ref().filter(|_| self.runs.iter().any(other));
        let own = own.map(|p| Block { cam: self.cam.clone(), played: self.played, ..p.block(&self.machine[1]) });
        // the large one last: the newest is the one that is shown
        self.unkept = own.iter().chain([&new]).try_for_each(|b| keep(&self.book, b)).err();
    }

    /// What the reply says when the notebook could not be written.
    pub(crate) fn closed(&self) -> Option<String> {
        self.unkept.as_ref().map(|e| format!("! {e}: the result is not kept"))
    }

    /// A test failed, and there is no result without it.
    pub(crate) fn failed(&self) -> Option<BackendError> {
        self.plan.as_ref().filter(|p| p.guessed).map(|_| trouble(&self.fault))
    }

    /// The result as `inspect` would show it, when the notebook could not be written.
    pub(crate) fn lost(&self, name: &str) -> Vec<String> {
        self.block().filter(|_| self.unkept.is_some()).map_or(vec![], |b| page(name, &b, &self.hand, ""))
    }

    /// What the reply of a finished film says about it: two lines at most.
    pub(crate) fn said(&self, frames: &[i32]) -> String {
        let p = self.plan.as_ref();
        let found = p.and_then(|p| self.result(p, frames)).into_iter().chain(self.closed());
        let out = found.chain(self.said.clone()).chain(p.and_then(|p| checks(p, &self.checked, self.unkept.is_none())));
        out.take(2).map(|l| format!("\n{l}")).collect()
    }

    /// What an edit says about one of its scenes: seconds of a picture as it is drawn and of a plain one, if they differ; what
    /// went wrong, or why its samples are not Kiln's choice.
    #[cfg(feature = "render")]
    pub(crate) fn brief(&self, frames: &[i32]) -> (Option<[f64; 2]>, Vec<String>) {
        let secs = self.plan.as_ref().and_then(|p| self.secs(p, frames));
        let plain = self.plan.as_ref().filter(|_| secs.is_none()).and_then(|p| self.result(p, frames));
        (secs, plain.into_iter().chain(self.closed()).chain(self.said.clone()).collect())
    }

    /// The samples of these frames, for a line that stands for all of them: `spp=64, B spp=24`, `spp=8..12 by tune`. No frames:
    /// nobody said which.
    pub(crate) fn label(&self, frames: &[i32], base: FrameReq) -> String {
        let all = || frames.iter().map(|f| self.req(*f, base).spp);
        match (all().min(), all().max()) {
            (Some(a), Some(z)) if !self.runs.is_empty() && a < z => format!("spp={a}..{z} by tune"),
            (Some(a), _) if !self.runs.is_empty() => format!("spp={a} by tune"),
            _ => {
                let used = self.hand.iter().filter(|l| frames.is_empty() || frames.iter().any(|f| has(l.frames, *f)));
                used.fold(format!("spp={}", base.spp), |t, l| format!("{t}, {} {}", l.name, words(l)))
            }
        }
    }

    /// Mean seconds of these frames and of the same drawn plain; nothing when all of them are, or when no test told the time.
    fn secs(&self, p: &Plan, frames: &[i32]) -> Option<[f64; 2]> {
        let n = frames.len().max(1) as f64;
        let (own, all) = (self.takes(frames) / n, p.takes(frames, &|_| Set::plain()) / n);
        (own > 0.0 && p.parts.iter().any(|a| a.set != Set::plain())).then_some([own, all])
    }

    fn result(&self, p: &Plan, frames: &[i32]) -> Option<String> {
        let plain = |s: &Set| *s == Set::plain();
        if p.parts.iter().all(|a| plain(&a.set)) {
            // the one that came nearest: the last cheaper setting that was tried
            let tried = p.parts.iter().filter_map(|a| a.not.as_ref()).map(|n| (n.0, n.1));
            let failed = self.checked.iter().filter(|c| c.seen > 1.0).map(|c| (c.was.spp(), c.seen));
            return match tried.chain(failed).max_by_key(|n| n.0) {
                Some((spp, seen)) => Some(format!("not tuned: plain is needed here, seen {seen:.1} of 1 with spp={spp}")),
                None if self.said.is_empty() => Some("not tuned: plain is needed here".into()),
                // what went wrong is said already
                None => None,
            };
        }
        let secs = self.secs(p, frames).map_or_else(|| least(p), |[own, all]| format!("{} s a frame, plain about {}", short(own), short(all)));
        let tests = p.parts.iter().filter_map(|a| a.seen.as_ref()).map(|s| s.seen);
        let seen = tests.chain(p.parts.iter().flat_map(|a| a.checks.iter().filter(|c| c.on == p.kind).map(|c| c.seen))).filter(|s| *s <= 1.0);
        let seen = seen.reduce(f64::max).map_or(String::new(), |s| format!(", seen {s:.1} of 1"));
        if p.spent == 0.0 {
            return Some(format!("tuned earlier: {secs}; inspect what=tune"));
        }
        let (n, early) = (p.parts.len(), if p.early { "; the tests were cut short" } else { "" });
        let look = if self.unkept.is_none() { "; inspect what=tune" } else { "" };
        Some(format!("tuned: {secs}; {n} stretch{}{seen}{early}{look}", if n == 1 { "" } else { "es" }))
    }
}

/// A film that several machines draw (`kiln render --hosts`). The one that hands out its frames decides what each of them is drawn
/// with, once and before the first: two machines that test find two answers.
pub struct Shared {
    t: Tuned,
    frames: Vec<i32>,
    base: FrameReq,
    /// The key of its files, while nothing is known.
    open: Option<u64>,
    /// The scene's own `tune` lines.
    names: Vec<String>,
}

impl Shared {
    /// `own`: the scene as the user wrote it, its files in `dir`. The machines have the denoiser that a pt film wants.
    pub fn new(own: &Scene, dir: &Path, call: &Call, frames: &[i32], base: FrameReq) -> Shared {
        let played = way(own, call.exposure.unwrap_or(own.render.exposure), call.open);
        let (mut t, mut open) = before(&Wish { own, dir, frames, fps: own.timeline.fps, req: &base, call, can: true, layers: false, played });
        if let Some(o) = t.old.as_ref().filter(|o| open.is_some_and(|k| o.is(k, &t.played))) {
            t.runs = known(o);
            t.said.push("tuned earlier; inspect what=tune".into());
            open = None;
        }
        Shared { t, frames: frames.to_vec(), base, open, names: own.tune.iter().map(|l| l.name.clone()).collect() }
    }

    /// The key of its files while tests would tell something: run `kiln tune` on a copy of the scene, then [`Shared::take`].
    pub fn open(&self) -> Option<u64> {
        self.open
    }

    /// Takes what the notebook `from` says, which a test has just written beside a copy of the scene. It stands beside the scene then too.
    pub fn take(&mut self, from: &Path) {
        let Some(key) = self.open else { return };
        let book = Notebook::read(from).unwrap_or_default();
        // the copy had none before: whatever stands there is of these files
        let Some(b) = book.known(&self.frames, [self.base.w, self.base.h], key, &self.t.cam, &self.t.played) else { return };
        let b = Block { key, ..b.clone() };
        if let Err(e) = keep(&self.t.book, &b) {
            self.t.said.push(format!("! {e}: the result is not kept"));
        }
        (self.t.runs, self.open) = (known(&b), None);
    }

    /// Why its samples are what they are, when there is something to say.
    pub fn said(&self) -> &[String] {
        &self.t.said
    }

    /// `spp=8..12 by tune`; `spp=64, B spp=24`.
    pub fn label(&self) -> String {
        self.t.label(&self.frames, self.base)
    }

    /// `tune` lines at the end of a copy of the scene: a program that reads nothing else draws every frame as these films have it. One
    /// scene seen through two cameras is two films, and a frame of both gets the more of each. Empty: the scene's own lines say it all.
    pub fn lines(films: &[&Shared]) -> String {
        if films.iter().all(|f| f.t.runs.is_empty()) {
            return String::new();
        }
        let mut all = std::collections::BTreeMap::<i32, [u32; 2]>::new();
        for f in films {
            for n in &f.frames {
                let (r, had) = (f.t.req(*n, f.base), all.entry(*n).or_default());
                *had = [had[0].max(r.spp), had[1].max(u32::from(r.poses))];
            }
        }
        let mut runs: Vec<([i32; 2], [u32; 2])> = vec![];
        for (n, set) in all {
            match runs.last_mut() {
                Some((r, s)) if *s == set => r[1] = n,
                _ => runs.push(([n, n], set)),
            }
        }
        let mut name = "hosts".to_string();
        while films.iter().flat_map(|f| &f.names).any(|n| n.starts_with(&name)) {
            name.push('_');
        }
        let line = |(i, ([a, z], [spp, poses])): (usize, &([i32; 2], [u32; 2]))| {
            format!("tune {name}{i} frames={a}..{z} spp={spp} poses={}\n", f64::from(*poses) / 100.0)
        };
        runs.iter().enumerate().map(line).collect()
    }
}

fn least(p: &Plan) -> String {
    let all = p.parts.iter().map(|a| a.set.spp());
    format!("spp={}", all.min().unwrap_or(64))
}

/// A line about the frames that were compared with plain. `book`: the notebook has them too.
fn checks(p: &Plan, all: &[Found], book: bool) -> Option<String> {
    let failed: Vec<&Found> = all.iter().filter(|c| c.now != c.was && c.seen > 1.0).collect();
    if !failed.is_empty() {
        let name = |f: &Found| p.parts.iter().find(|a| a.stretch.has(f.frame)).map_or("it", |a| a.name.as_str());
        let one = |f: &&Found| format!("f{} seen {:.1} of 1, {}: {} draws {} now", f.frame, f.seen, f.by.word(), name(f), f.now.text());
        let more = match (failed.len().saturating_sub(2), book) {
            (0, _) => String::new(),
            (n, true) => format!("; {n} more in inspect what=tune"),
            (n, false) => format!("; {n} more"),
        };
        return Some(format!("! {}{more}", failed.iter().take(2).map(one).collect::<Vec<_>>().join("; ")));
    }
    if all.is_empty() {
        return None;
    }
    let frames: Vec<String> = all.iter().map(|c| format!("f{}", c.frame)).collect();
    let seen: Vec<String> = all.iter().map(|c| format!("{:.1}", c.seen)).collect();
    Some(format!("checked {} against plain: seen {} of 1", frames.join(" "), seen.join(" ")))
}

/// `1920x1080 exposure=+4 speed=2 cam=Close`.
fn drawn(b: &Block) -> String {
    let cam = if b.cam.is_empty() { String::new() } else { format!(" cam={}", b.cam) };
    format!("{}x{}{}{cam}", b.size[0], b.size[1], b.played.text())
}

/// A result for people: what it is of, what a plain frame takes, its stretches, and what it saves.
fn page(name: &str, b: &Block, hand: &[Stretch], old: &str) -> Vec<String> {
    let mut out = vec![
        format!("tune {name} {}, by Kiln{old}", drawn(b)),
        format!("plain {}: about {} s a frame", Set::plain().text(), short(b.plain_secs)),
    ];
    out.extend(b.lines.iter().map(|l| line(l, hand)));
    // the seconds are those of Kiln's setting
    let its = |l: &Line| (l.frames[0]..=l.frames[1]).filter(|f| !by_hand(hand, *f)).count() as f64;
    let saved: f64 = b.lines.iter().map(|l| (b.plain_secs - l.secs) * its(l)).sum();
    if saved > 0.0 {
        out.push(format!("saves about {}", span(saved)));
    }
    out
}

/// `inspect what=tune`: what Kiln's notebook and the scene say, and what a film would be drawn with now. `of`: a film of another
/// size, through this camera, played like this and of these frames, not the one the scene describes.
pub(crate) fn told(s: &Scene, dir: &Path, file: &Path, of: Option<([u32; 2], &str, Played, &[i32])>) -> String {
    let name = name_of(file);
    let (size, cam) = of.map_or((s.render.res.map(|v| v * s.render.pct / 100), ""), |o| (o.0, o.1));
    let book = Notebook::read(&book_of(file)).unwrap_or_default();
    // of the scene alone: its own film, in whatever light that was drawn, not an edit that plays it faster
    let like = |b: &Block| of.map_or(b.played.speed == 1.0, |o| b.played.like(&o.2));
    // the last of the best: the newest
    let block = book.blocks.iter().max_by_key(|b| (b.cam == cam, b.size == size, like(b)));
    let ends = block.map_or([s.timeline.start, s.timeline.end], |b| b.frames);
    let frames: Vec<i32> = of.map_or_else(|| (ends[0]..=ends[1]).collect(), |o| o.3.to_vec());
    let facts = facts(s, false, s.render.denoise == kiln_ir::Denoise::Oidn, false);
    let why = refusal(s, &facts, &frames, size, s.render.spp);
    let (off, tests, hand) = (!on(s), why.is_none(), lines(s, false));
    let mut out: Vec<String> = why.map(|w| if off { "render tune=off: films are drawn plain".into() } else { w }).into_iter().collect();
    match block {
        Some(b) => {
            // whether the picture of another camera is still the same is not looked at
            let is = |edit| key(s, dir, file, b.size, s.timeline.fps, edit) == b.key;
            let now = !b.cam.is_empty() || is(false) || s.render.far.is_some() && is(true);
            let old = match (now, tests) {
                (true, _) => "",
                (_, true) => "; the scene or its camera is another now: the next film checks it again",
                _ => "; the scene or its camera is another now",
            };
            out.extend(page(&name, b, &hand, old));
            let others = book.blocks.iter().rev().filter(|o| *o != b);
            let others: Vec<String> = others.map(|o| format!("{} {}..{}", drawn(o), o.frames[0], o.frames[1])).collect();
            if !others.is_empty() {
                out.push(format!("known too: {}", others.join(", ")));
            }
        }
        None if tests => {
            let film = format!("`render mode=pt frames={}..{} out=film.mp4`", ends[0], ends[1]);
            let next = if of.is_some() { "the next pt film of the edit" } else { film.as_str() };
            out.push(format!("nothing tested yet: {next} tests before it draws"));
        }
        None => {}
    }
    if book.unread > 0 {
        let why = if book.old { "from another version of Kiln" } else { "changed by hand" };
        out.push(format!("{}: {} not read, {why}", book_of(Path::new(&name)).display(), book.unread));
    }
    let named = |l: &&Stretch| off || !book.blocks.iter().any(|b| b.lines.iter().any(|k| k.name == l.name && k.frames == l.frames));
    let whose = if off { "not used" } else { "yours" };
    out.extend(s.tune.iter().filter(named).map(|l| format!("{} {}..{} {} {whose}", l.name, l.frames[0], l.frames[1], words(l))));
    out.join("\n")
}

pub(crate) fn words(l: &Stretch) -> String {
    l.set.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")
}

/// A line of the notebook for people.
fn line(l: &Line, hand: &[Stretch]) -> String {
    let yours = hand.iter().rev().find(|h| h.name == l.name && h.frames == l.frames);
    let set = match (yours, &l.like) {
        (Some(h), _) => format!("{} yours", words(h)),
        (None, Some(o)) => format!("{} as {o}", l.set.text()),
        _ => l.set.text(),
    };
    let (head, secs) = (format!("{} {}..{} {set}", l.name, l.frames[0], l.frames[1]), short(l.secs));
    let mut parts = match yours {
        Some(_) => vec![head, format!("Kiln took {}: {secs} s", l.set.text())],
        None => vec![format!("{head}: {secs} s")],
    };
    if let Some(s) = &l.seen {
        parts.push(format!("seen {:.1} {} f{}", s.seen, s.by, s.frame));
    }
    if let Some((spp, seen, by)) = &l.not {
        parts.push(format!("spp={spp} was {seen:.1} {by}"));
    }
    // the last word about each frame; what did not pass stands with the samples it was drawn with
    let last = l.checks.iter().enumerate().filter(|(i, c)| c.seen <= 1.0 && !l.checks[i + 1..].iter().any(|o| o.frame == c.frame));
    let all: Vec<String> = last.map(|(_, c)| format!("f{} {:.1}", c.frame, c.seen)).collect();
    if !all.is_empty() {
        parts.push(format!("check {}", all.join(", ")));
    }
    parts.join("; ")
}

/// `tune B spp=24` for a stretch the scene does not name yet, with the frames Kiln's notebook has for B. The scene then
/// holds all it needs and never depends on that file.
pub(crate) fn whole(st: &str, name: &str, s: &Scene, file: &Path) -> Result<String, ToolError> {
    let book = Notebook::read(&book_of(file)).unwrap_or_default();
    let size = s.render.res.map(|v| v * s.render.pct / 100);
    // the newest result, of this size and through the scene's own camera if there is one, not one of an edit that plays it faster
    let block = book.blocks.iter().max_by_key(|b| (b.cam.is_empty(), b.size == size, b.played.speed == 1.0));
    let found: &[Line] = block.map_or(&[], |b| &b.lines);
    let quoted = kiln_lang::edit::name(name);
    if let Some(l) = found.iter().find(|l| l.name == name) {
        return Ok(format!("{st} frames={}..{}", l.frames[0], l.frames[1]));
    }
    let own = s.tune.iter().map(|t| (&t.name, t.frames));
    let all = found.iter().map(|l| (&l.name, l.frames)).chain(own);
    let all: Vec<String> = all.map(|(n, f)| format!("{n} {}..{}", f[0], f[1])).collect();
    let new = format!("tune {quoted} frames=a..b");
    let hint = if all.is_empty() { new } else { format!("{}; or {new}", all.join(", ")) };
    Err(ToolError::new("E_EDIT", format!("no stretch {name}"), hint))
}

#[cfg(test)]
mod tests;
