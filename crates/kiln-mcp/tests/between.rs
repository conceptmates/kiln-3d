//! A check asked for while a film renders is answered between two of its frames, and the film does not notice.
use kiln_mcp::backend::{BackendError, Between, FrameReq, NativeMode, RenderBackend, CUT};
use kiln_mcp::jobs::{render_worker, JobState, Jobs, Lazy, NativeDone, NativeWork};
use kiln_mcp::layerfile::Ask;
use kiln_oracle::Image;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

const FRAMES: i32 = 14;
const LONG: Duration = Duration::from_secs(60);

/// Draws the scene it was synced to. A film tells `drawn` each frame, then waits for a word on `go`; so do the pictures
/// of the scene `pictures`. The scene `large` is drawn picture by picture: each is told with the scene's exposure, and minus
/// one of them when the scene went with it. 10000 and so many frames: only these are drawn of the scene that comes next.
struct Slow {
    at: f32,
    waits: bool,
    large: bool,
    layers: bool,
    drawn: Sender<i32>,
    go: Receiver<()>,
}

impl RenderBackend for Slow {
    fn backend(&self) -> String {
        "test".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "test".into()
    }
    fn only(&mut self, frames: Vec<i32>, _: &FrameReq) {
        self.drawn.send(10_000 + frames.len() as i32).unwrap();
    }
    fn sync(&mut self, s: &kiln_ir::Scene, dir: &Path) -> Result<(), BackendError> {
        if s.name == "broken" {
            self.at = -1.0;
            return Err(BackendError::new("E_TEST", "broken", ""));
        }
        if s.has_phys() {
            // as the real one does: its liquids are simulated here
            let mut a = kiln_io::glb::Assets::new(dir);
            kiln_io::phys::lowered(s, &mut a).map_err(|e| BackendError::new("E_PHYS", e.to_string(), ""))?;
        }
        self.at = s.render.exposure;
        self.waits = s.name == "pictures";
        self.large = s.name == "large";
        Ok(())
    }
    fn layers(&mut self, ask: Option<&Ask>) -> Result<(), BackendError> {
        self.layers = ask.is_some();
        Ok(())
    }
    fn save_layers(&self, _: [u32; 2], out: &Path, _: &Ask) -> Result<Vec<PathBuf>, BackendError> {
        Ok(self.layers.then(|| out.with_extension("exr")).into_iter().collect())
    }
    fn one_by_one(&mut self, _: &FrameReq) -> bool {
        self.large
    }
    fn last_frame(&mut self, frame: i32, r: &FrameReq) -> Result<Image, BackendError> {
        let img = self.frame(frame, r);
        self.at = 0.0;
        self.drawn.send(-frame).unwrap();
        img
    }
    fn frame(&mut self, frame: i32, r: &FrameReq) -> Result<Image, BackendError> {
        if self.large {
            self.drawn.send(100 * self.at as i32 + frame).unwrap();
        }
        if self.waits {
            self.drawn.send(frame).unwrap();
            self.go.recv_timeout(LONG).unwrap();
        }
        let v = [self.at as u8, frame as u8, r.w as u8, 255];
        Ok(Image {
            w: r.w,
            h: r.h,
            rgba: v.repeat((r.w * r.h) as usize),
        })
    }
    fn video(
        &mut self,
        frames: &[i32],
        _: f32,
        req: &FrameReq,
        out: &Path,
        each: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        between: &mut Between,
    ) -> Result<(), BackendError> {
        let mut all = vec![];
        std::fs::write(out, b"begun").unwrap();
        for f in frames {
            let img = self.frame(*f, req)?;
            self.drawn.send(*f).unwrap();
            self.go.recv_timeout(LONG).unwrap();
            each(*f, &img)?;
            all.extend(img.rgba);
            match between(self) {
                Err(e) if e.code == CUT => break,
                r => r?,
            };
        }
        std::fs::write(out, all).unwrap();
        Ok(())
    }
}

struct Test {
    dir: PathBuf,
    jobs: Arc<Jobs>,
    worker: Lazy<NativeWork>,
    drawn: Receiver<i32>,
    go: Sender<()>,
}

fn start(name: &str) -> Test {
    let dir = std::env::temp_dir().join(format!("kiln-mcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let jobs = Arc::new(Jobs::default());
    let ((drawn_tx, drawn), (go, go_rx)) = (channel(), channel());
    let mut ends = Some((drawn_tx, go_rx));
    let worker = render_worker(
        Box::new(move || {
            let (drawn, go) = ends.take().expect("opened once");
            Ok(Box::new(Slow {
                at: 0.0,
                waits: false,
                large: false,
                layers: false,
                drawn,
                go,
            }) as _)
        }),
        jobs.clone(),
    );
    Test {
        dir,
        jobs,
        worker,
        drawn,
        go,
    }
}

impl Test {
    fn work(&self, name: &str, exposure: f32, frames: Vec<i32>, out: Option<&str>) -> NativeWork {
        let mut scene = kiln_ir::Scene::new(name);
        scene.render.exposure = exposure;
        NativeWork {
            scene: Arc::new(scene),
            dir: self.dir.clone(),
            video: frames.len() > 1,
            frames,
            fps: 24.0,
            req: FrameReq {
                mode: NativeMode::Pt,
                w: 8,
                h: 4,
                spp: 1,
                denoise: kiln_ir::Denoise::Oidn,
            },
            out: out.map(|n| self.dir.join(n)),
            keep_image: true,
            inline: false,
            stills: vec![],
            layers: None,
            job: None,
            reply: None,
            review: None,
            probe: None,
        }
    }

    fn job(&mut self, mut w: NativeWork) -> u32 {
        let id = self.jobs.add("pt".into(), w.frames.len());
        let of = (self.dir.join("s.kiln"), 1, FRAMES);
        if w.video {
            self.jobs.film(id, of);
        }
        w.job = Some(id);
        self.worker.send(w);
        id
    }

    fn film(&mut self) -> u32 {
        let w = self.work("film", 7.0, (1..=FRAMES).collect(), Some("film.mp4"));
        self.job(w)
    }

    fn check(&mut self, name: &str) -> Receiver<Result<NativeDone, BackendError>> {
        let (tx, rx) = channel();
        let mut w = self.work(name, 99.0, vec![3], None);
        w.reply = Some(tx);
        self.worker.send(w);
        rx
    }

    /// Wait until the film has drawn its next frame.
    fn next(&self) -> i32 {
        self.drawn.recv_timeout(LONG).unwrap()
    }

    fn state(&self, id: u32) -> JobState {
        self.jobs.wait(&[id], LONG)[0].state.clone()
    }
}

/// The scene goes with every picture and is there again for the next, but only in a program that ends after its job.
#[test]
fn a_large_scene_is_loaded_for_every_picture() {
    for (once, want) in [
        (
            true,
            vec![10_003, 701, -1, 10_001, 702, -2, 10_001, 703, -3],
        ),
        (false, vec![701, 702, 703]),
    ] {
        let mut t = start(if once { "large" } else { "kept" });
        t.jobs
            .once
            .store(once, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = channel();
        let mut w = t.work("large", 7.0, vec![1, 2, 3], Some("p.png"));
        w.scene = Arc::new({
            let mut s = (*w.scene).clone();
            s.render.shutter = 0.5;
            s
        });
        (w.video, w.reply) = (false, Some(tx));
        t.worker.send(w);
        let done = rx.recv_timeout(LONG).unwrap().unwrap();
        assert_eq!(done.files.len(), 3);
        assert_eq!(t.drawn.try_iter().collect::<Vec<_>>(), want);
    }
}

#[test]
fn a_check_waits_for_one_film_frame_and_the_film_stays_the_same() {
    let mut films = vec![];
    for checks in [false, true] {
        let mut t = start(&format!("between-{checks}"));
        let id = t.film();
        for f in 1..=FRAMES {
            assert_eq!(t.next(), f);
            // both are asked for while frame f is drawn: the film goes on for no more than that frame
            let asked = (checks && f % 3 == 1).then(|| (t.check("other"), t.check("broken")));
            t.go.send(()).unwrap();
            if let Some((good, bad)) = asked {
                let r = good
                    .recv_timeout(LONG)
                    .expect("an answer before the next frame");
                let img = r.unwrap().image.unwrap();
                assert_eq!(img.rgba[..2], [99, 3], "the check shows its own scene");
                let e = bad.recv_timeout(LONG).unwrap().unwrap_err();
                assert_eq!(e.code, "E_TEST", "its error is its own");
                assert!(!t.jobs.get(&[id])[0].finished());
            }
        }
        assert!(matches!(t.state(id), JobState::Done(_)));
        films.push(std::fs::read(t.dir.join("film.mp4")).unwrap());
        std::fs::remove_dir_all(&t.dir).unwrap();
    }
    assert_eq!(films[0].len(), FRAMES as usize * 8 * 4 * 4);
    assert!(
        films[0] == films[1],
        "the same bytes with and without checks"
    );
}

#[test]
fn a_check_between_two_pictures_leaves_their_layers_on() {
    let mut t = start("between-layers");
    let mut w = t.work("pictures", 7.0, vec![1, 2, 3], Some("p.png"));
    let (tx, rx) = channel();
    w.video = false;
    w.layers = Ask::parse(Some("depth"), None, None).unwrap();
    w.reply = Some(tx);
    t.job(w);
    for f in 1..=3 {
        assert_eq!(t.next(), f);
        let c = (f == 1).then(|| t.check("other"));
        t.go.send(()).unwrap();
        if let Some(c) = c {
            assert!(c.recv_timeout(LONG).unwrap().unwrap().layers.is_empty());
        }
    }
    let files = rx.recv_timeout(LONG).unwrap().unwrap().layers;
    assert_eq!(files.len(), 3, "{files:?}");
    std::fs::remove_dir_all(&t.dir).unwrap();
}

#[test]
fn a_film_still_stops_and_queued_jobs_keep_their_order() {
    let mut t = start("between-stop");
    let id = t.film();
    t.next();
    let c = t.check("other");
    let (a, b) = (
        t.work("a", 1.0, vec![1], Some("a.png")),
        t.work("b", 2.0, vec![1], Some("b.png")),
    );
    let (a, b) = (t.job(a), t.job(b));
    t.go.send(()).unwrap();
    c.recv_timeout(LONG).unwrap().unwrap();
    t.next();
    // jobs wait for the film; it is told to stop
    assert_eq!(t.jobs.open(), [id, a, b]);
    let of = (t.dir.join("s.kiln"), 1, FRAMES);
    assert_eq!(t.jobs.replace(&of), [id]);
    t.go.send(()).unwrap();
    match t.state(id) {
        JobState::Failed(e) => assert_eq!(e.code, "E_STOPPED"),
        s => panic!("{s:?}"),
    }
    assert!(!t.dir.join("film.mp4").exists());
    assert!(matches!(t.state(b), JobState::Done(_)));
    assert!(matches!(t.state(a), JobState::Done(_)));
    std::fs::remove_dir_all(&t.dir).unwrap();
}

/// A film has its name only when it is whole: while it is drawn, and when it breaks off, the one that was there stays.
#[test]
fn a_fast_film_has_its_name_only_when_it_is_whole() {
    let mut t = start("whole");
    let out = t.dir.join("film.mp4");
    std::fs::write(&out, "old").unwrap();
    for whole in [false, true] {
        let mut w = t.work("film", 7.0, vec![1, 2, 3], Some("film.mp4"));
        w.req.mode = NativeMode::Fast;
        let id = t.job(w);
        for f in 1..=if whole { 3 } else { 1 } {
            assert_eq!(t.next(), f);
            assert_eq!(std::fs::read(&out).unwrap(), b"old", "frame {f}");
            if !whole {
                assert_eq!(t.jobs.replace(&(t.dir.join("s.kiln"), 1, FRAMES)), [id]);
            }
            t.go.send(()).unwrap();
        }
        assert_eq!(matches!(t.state(id), JobState::Done(_)), whole);
        let want = if whole { 3 * 8 * 4 * 4 } else { 3 };
        assert_eq!(std::fs::read(&out).unwrap().len(), want);
        assert_eq!(std::fs::read_dir(&t.dir).unwrap().count(), 1, "nothing else is left");
    }
    std::fs::remove_dir_all(&t.dir).unwrap();
}

/// A film whose liquid is simulated says so, and stops there when it is told to; the next job has its turn.
#[test]
fn a_stop_ends_a_simulation() {
    let mut t = start("simulates");
    let mut w = t.work("film", 7.0, (1..=FRAMES).collect(), Some("film.mp4"));
    // minutes, if nothing stops it
    let s = kiln_lang::parse("kiln 1\nscene film\ntimeline fps=24 frames=0..2000\nobj Tub\ngeo Tub lathe path=\"0,0 0.3,0 0.3,0.3 0.28,0.3 0.28,0.01 0,0.01\"\nliquid Bath pour=50 time=0,60 drops=20000\n").unwrap();
    w.scene = Arc::new(s);
    let id = t.job(w);
    let end = std::time::Instant::now() + LONG;
    let line = loop {
        let line = t.jobs.get(&[id])[0].line();
        if line.contains("simulating liquid Bath, frame ") || std::time::Instant::now() > end {
            break line;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(line.contains("simulating liquid Bath, frame ") && line.contains(" of 2001"), "{line}");
    t.jobs.stop(&[id]);
    let j = t.jobs.wait(&[id], LONG);
    assert!(j[0].finished() && j[0].line().contains("E_STOPPED"), "{}", j[0].line());
    let other = t.check("after");
    assert!(other.recv_timeout(LONG).unwrap().is_ok());
    let _ = std::fs::remove_dir_all(&t.dir);
}
