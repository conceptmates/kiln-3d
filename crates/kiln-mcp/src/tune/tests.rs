//! Whole films through the real worker, of a renderer that draws by formula: what each frame is drawn with, and what the
//! reply says about it.
use super::*;
use crate::backend::CUT;
use crate::expose::{Probe, Spots};
use crate::jobs::{render_worker, JobState, Lazy};
use kiln_oracle::Image;
use kiln_tune::places::unit;
use kiln_tune::{Row, Secs};
use std::ops::Range;
use std::sync::{Arc, Mutex};

const W: usize = 480;
const H: usize = 270;
/// Light lost with few samples, so that 16 are too dark by 1.2 of what may be seen and 24 are not.
const WANTS_24: f64 = 4.8;
/// The same for 24 and 32.
const WANTS_32: f64 = 7.8;
/// 48 samples are too dark as well.
const WANTS_64: f64 = 36.0;

/// The film, what was asked of the renderer, and what goes wrong.
#[derive(Default)]
struct Log {
    /// Frames, how far the fastest thing goes in one of them (px), the light that is lost there with few samples.
    parts: Vec<(i32, f32, f64)>,
    asked: Vec<String>,
    /// These asks end in an error, counted from 1.
    fails: Range<usize>,
    /// Frames of the film, those that were drawn before their turn, and pictures beside it.
    drawn: Vec<(i32, FrameReq)>,
    early: Vec<(i32, FrameReq)>,
    alone: Vec<(i32, FrameReq)>,
    files: usize,
    /// The job is told to stop at this frame, or at this ask.
    stop: Option<i32>,
    stop_ask: Option<usize>,
    /// So many times the scene cannot be loaded, after the first ask.
    refused: usize,
    /// What `wait` says at every ask, and at every frame.
    waits: Vec<String>,
    /// Another kind of card than `stub`.
    card: Option<&'static str>,
}

struct Stub {
    log: Arc<Mutex<Log>>,
    jobs: Arc<Jobs>,
    /// Frame, samples, seed.
    sums: Vec<(i32, u32, u32)>,
    fine: Vec<f32>,
}

/// Noise with a deviation of 1, a little soft.
fn pattern(key: u64) -> Vec<f32> {
    let n = W + 1;
    let die = |i: u64| {
        let mut z = key.wrapping_add((i + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (0..4).map(|k| ((z >> (16 * k)) & 0xffff) as f32 / 65536.0 - 0.5).sum::<f32>() * 3f32.sqrt()
    };
    let raw: Vec<f32> = (0..(n * (H + 1)) as u64).map(die).collect();
    (0..W * H).map(|i| i / W * n + i % W).map(|i| (raw[i] + raw[i + 1] + raw[i + n] + raw[i + n + 1]) / 2.0).collect()
}

/// sRGB of a grey with this L.
fn grey(l: f32) -> u8 {
    let y = ((l + 16.0) / 116.0).powi(3);
    (255.0 * (1.055 * y.powf(1.0 / 2.4) - 0.055)).round() as u8
}

impl Stub {
    fn part(&self, frame: i32) -> (i32, f32, f64) {
        let mut end = 0;
        *self.log.lock().unwrap().parts.iter().find(|p| {
            end += p.0;
            frame <= end
        }).expect("a frame of the film")
    }

    fn picture(&self, frame: i32, sums: &[(i32, u32, u32)]) -> Vec<u8> {
        assert!(!sums.is_empty() && sums.iter().all(|s| s.0 == frame), "sums of another frame");
        let n = f64::from(sums.iter().map(|s| s.1).sum::<u32>());
        let light = 50.0 - self.part(frame).2 * (n.powf(-0.5) - 64f64.powf(-0.5));
        let amp = 0.4 * n.powf(-0.235) as f32;
        let own = pattern(sums.iter().fold(7, |k, s| k * 31 + (u64::from(s.2) << 12) + s.0 as u64));
        self.fine.iter().zip(&own).flat_map(|(f, o)| {
            let v = grey(light as f32 + 3.0 * f + amp * o);
            [v, v, v, 255]
        }).collect()
    }

    /// What `wait` says now, without what other tests of this program simulate.
    fn line(&self) -> Option<String> {
        self.jobs.get(&[]).last().map(|j| j.line_with(None))
    }

    fn asks(&mut self, what: &str) -> Result<(), BackendError> {
        let line = self.line();
        let mut log = self.log.lock().unwrap();
        log.asked.push(what.into());
        log.waits.extend(line);
        let n = log.asked.len();
        if log.stop_ask == Some(n) {
            self.jobs.stop(&self.jobs.open());
        }
        match log.fails.contains(&n) {
            true => Err(BackendError::new("E_GPU", "the card is gone", "")),
            false => Ok(()),
        }
    }

    fn sum(&mut self, frame: i32, spp: u32, seed: u32, share: f64) -> Got {
        self.sums.push((frame, spp, seed));
        let trace = 0.2 * f64::from(spp) * share;
        Got::Sum(self.sums.len() - 1, Secs { wall: trace + 0.1, trace, denoise: 0.0 })
    }
}

impl RenderBackend for Stub {
    fn backend(&self) -> String {
        "stub".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "stub".into()
    }
    fn sync(&mut self, _: &Scene, _: &Path) -> Result<(), BackendError> {
        let mut log = self.log.lock().unwrap();
        // a scene that is loaded stays loaded until the card fails
        if log.refused == 0 || log.asked.len() < log.fails.start {
            return Ok(());
        }
        log.refused -= 1;
        Err(BackendError::new("E_GPU", "the card is full", ""))
    }
    fn frame(&mut self, frame: i32, r: &FrameReq) -> Result<Image, BackendError> {
        self.log.lock().unwrap().alone.push((frame, *r));
        Ok(Image { w: 2, h: 2, rgba: vec![99; 16] })
    }
    fn film_frame(&mut self, frame: i32, r: &FrameReq) -> Result<Image, BackendError> {
        let line = self.line();
        let mut log = self.log.lock().unwrap();
        log.waits.extend(line);
        log.drawn.push((frame, *r));
        if log.stop == Some(frame) {
            self.jobs.stop(&self.jobs.open());
        }
        Ok(Image { w: 2, h: 2, rgba: vec![99; 16] })
    }
    /// The file says what each of its frames was drawn with.
    fn video(
        &mut self,
        frames: &[i32],
        _: f32,
        req: &dyn Fn(i32) -> FrameReq,
        out: &Path,
        each: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        between: &mut Between,
    ) -> Result<(), BackendError> {
        self.log.lock().unwrap().files += 1;
        let mut text = String::new();
        for f in frames {
            let r = req(*f);
            let img = self.film_frame(*f, &r)?;
            each(*f, &img)?;
            text += &format!("{f} {} {} {}\n", r.spp, r.poses, r.own_grain);
            match between(self) {
                Err(e) if e.code == CUT => break,
                r => r?,
            };
        }
        std::fs::write(out, text).unwrap();
        Ok(())
    }
    fn can_test(&self) -> bool {
        true
    }
    fn rows(&mut self, frames: &[i32], _: &FrameReq) -> Result<Vec<Row>, BackendError> {
        self.asks("Rows")?;
        let row = |f: &i32| {
            let way = self.part(*f).1;
            Row { frame: *f, way, open: way / 2.0, poses: (way / 2.0).clamp(1.0, 64.0) as u32, camera_moves: way > 0.0, things_move: true, lamps_change: false, goes: [0.1, 0.02 * way] }
        };
        Ok(frames.iter().map(row).collect())
    }
    fn test(&mut self, ask: &Ask, req: &FrameReq) -> Result<Got, BackendError> {
        let name = format!("{ask:?}");
        self.asks(name.split([' ', '(']).next().unwrap())?;
        assert_eq!([req.w as usize, req.h as usize], [W, H]);
        Ok(match ask {
            Ask::Rows => unreachable!("they have a call of their own"),
            Ask::Scout(f) => Got::Scout(Some(self.part(*f).1)),
            Ask::Trace { frame, set, seed, area } => self.sum(*frame, set.spp(), *seed, if area.is_empty() { 1.0 } else { 0.28 }),
            // the first one of all takes ten seconds more
            Ask::Film { frame, set } => {
                self.log.lock().unwrap().early.push((*frame, with(req, set)));
                let slow = if self.sums.is_empty() && self.log.lock().unwrap().drawn.is_empty() { 10.0 } else { 0.0 };
                let Got::Sum(i, t) = self.sum(*frame, set.spp(), *frame as u32, 1.0) else { unreachable!() };
                Got::Sum(i, Secs { wall: t.wall + 0.4 + slow, ..t })
            }
            Ask::Finish { frame, ground, add, with_ground, crop } => {
                let own = with_ground.then_some(ground);
                let sums: Vec<_> = add.iter().chain(own).map(|i| self.sums[*i]).collect();
                Got::Pics(cut(W, &self.picture(*frame, &sums), crop), Secs { wall: 0.4, trace: 0.0, denoise: 0.3 })
            }
            Ask::Map { frame, sum } => {
                assert_eq!(self.sums[*sum].0, *frame);
                let u = unit([W as u32, H as u32]) as usize;
                let n = W / u * (H / u);
                Got::Map { fine: vec![1.0; n], way: vec![0.0; n] }
            }
            Ask::Forget => {
                self.sums.clear();
                Got::Done
            }
        })
    }
    fn machine(&self) -> [String; 2] {
        [self.log.lock().unwrap().card.unwrap_or("stub").into(), "stub build=1".into()]
    }
}

struct Test {
    dir: PathBuf,
    jobs: Arc<Jobs>,
    worker: Lazy<NativeWork>,
    log: Arc<Mutex<Log>>,
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A film of these parts: frames, way in px, light lost.
fn film(name: &str, parts: &[(i32, f32, f64)]) -> Test {
    let dir = std::env::temp_dir().join(format!("kiln-tuned-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let jobs = Arc::new(Jobs::default());
    let log = Arc::new(Mutex::new(Log { parts: parts.to_vec(), ..Log::default() }));
    let (theirs, all) = (log.clone(), jobs.clone());
    let make = move || Ok(Box::new(Stub { log: theirs.clone(), jobs: all.clone(), sums: vec![], fine: pattern(1) }) as Box<dyn RenderBackend>);
    let worker = render_worker(Box::new(make), jobs.clone());
    Test { dir, jobs, worker, log }
}

type Drawn = Vec<(Range<i32>, u32, u16, bool)>;

/// Frames that are drawn alike, as one.
fn alike(all: impl Iterator<Item = (i32, u32, u16, bool)>) -> Drawn {
    let mut out: Drawn = vec![];
    for (f, spp, poses, own) in all {
        match out.last_mut().filter(|l| (l.1, l.2, l.3) == (spp, poses, own) && l.0.end == f) {
            Some(l) => l.0.end += 1,
            None => out.push((f..f + 1, spp, poses, own)),
        }
    }
    out
}

impl Test {
    /// What `render mode=pt` of a scene with these lines sends, without its job.
    fn work(&self, lines: &str, [a, b]: [i32; 2], out: &str) -> NativeWork {
        let scene = kiln_lang::parse(lines).unwrap();
        NativeWork {
            dir: self.dir.clone(),
            frames: (a..=b).collect(),
            fps: 30.0,
            req: FrameReq::new(NativeMode::Pt, [W as u32, H as u32], scene.render.spp, scene.render.denoise),
            out: Some(self.dir.join(out)),
            video: out.ends_with(".mp4"),
            keep_image: false,
            inline: false,
            stills: vec![],
            layers: None,
            job: None,
            reply: None,
            review: None,
            probe: None,
            tune: Some(Call { file: self.dir.join("film.kiln"), ..Call::default() }),
            scene: Arc::new(scene),
        }
    }

    /// `render mode=pt` of a scene with these lines.
    fn try_it(&mut self, lines: &str, [a, b]: [i32; 2], out: &str, call: impl FnOnce(&mut NativeWork)) -> Result<String, ToolError> {
        let mut w = self.work(lines, [a, b], out);
        let by = samples(&w.scene, false, &w.frames, &w.req, w.video, false);
        let id = self.jobs.add(format!("pt stub {by}"), w.frames.len());
        if w.video && w.frames.len() >= FILM_MIN {
            self.jobs.film(id, (self.dir.join("film.kiln"), a, b));
        }
        w.job = Some(id);
        call(&mut w);
        self.worker.send(w);
        match self.jobs.wait(&[id], Duration::from_secs(300)).remove(0).state {
            JobState::Done(t) => Ok(t),
            JobState::Failed(e) => Err(e),
            s => panic!("{s:?}"),
        }
    }

    fn render(&mut self, lines: &str, frames: [i32; 2], out: &str) -> String {
        self.try_it(lines, frames, out, |_| ()).unwrap()
    }

    /// The line of the last job.
    fn last(&self) -> String {
        self.jobs.get(&[]).last().unwrap().line_with(None)
    }

    /// What the frames of a film were drawn with.
    fn made(&self, out: &str) -> Drawn {
        let text = std::fs::read_to_string(self.dir.join(out)).unwrap();
        alike(text.lines().map(|l| {
            let w: Vec<&str> = l.split(' ').collect();
            (w[0].parse().unwrap(), w[1].parse().unwrap(), w[2].parse().unwrap(), w[3] == "true")
        }))
    }

    fn log<T>(&self, f: impl FnOnce(&mut Log) -> T) -> T {
        f(&mut self.log.lock().unwrap())
    }

    /// Start to count anew; what was asked until now.
    fn asked(&self) -> Vec<String> {
        self.log(|l| std::mem::take(&mut l.asked))
    }
}

const AUTO_ON: &str = "render tune=auto\n";

/// Every film is tuned, whether it says so or not; the help has the word that switches it off.
#[test]
fn a_film_need_not_ask_for_it() {
    assert!(crate::topics::find("tune").unwrap().about.contains("`render tune=off` ends it all"));
    let mut t = film("silent", &[(300, 40.0, WANTS_24)]);
    assert!(t.render("", [1, 300], "a.mp4").contains("\ntuned: "));
    assert_eq!(t.made("a.mp4"), [(1..301, 24, 100, true)]);
    // the word makes no other scene of it
    assert!(t.render(AUTO_ON, [1, 300], "b.mp4").contains("\ntuned earlier: "));
}

/// The tests cost seconds of the card once; what they found is used for every later film of these files.
#[test]
fn a_film_is_tested_once() {
    let mut t = film("once", &[(300, 40.0, WANTS_24)]);
    let said = t.render(AUTO_ON, [1, 300], "a.mp4");
    let first: Vec<&str> = said.lines().collect();
    assert!(first.len() == 3 && first[0].starts_with("-> a.mp4"), "{said}");
    assert!(first[1].starts_with("tuned: 5.3 s a frame, plain about 13; 1 stretch, seen 0.") && first[1].ends_with(" of 1; inspect what=tune"), "{said}");
    assert!(first[2].starts_with("checked f") && first[2].contains(" against plain: seen 0."), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..301, 24, 100, true)]);
    // the frame that was checked is one of the film: asked for in the same words, so it is not drawn twice
    t.log(|l| assert!(l.early.len() == 1 && l.early.iter().all(|e| l.drawn.contains(e)), "{:?}", l.early));
    // whoever waits reads what is going on, and later how long it takes: what the tests thought, not the time of this stub
    t.log(|l| {
        let has = |w: &str| l.waits.iter().any(|x| x.contains(w));
        assert!(has("; tuning: stretch 1 of 1") && has("; tuning: check of f") && has("; left: pt, 101 frames, about 9 min"), "{:?}", l.waits);
        assert!(!l.waits.iter().any(|x| x.contains("tuning") && x.contains("left")));
    });
    t.asked();
    let said = t.render(AUTO_ON, [1, 300], "b.mp4");
    assert!(said.ends_with("\ntuned earlier: 5.3 s a frame, plain about 13; inspect what=tune"), "{said}");
    assert_eq!((t.asked().join(" ").as_str(), t.made("b.mp4")), ("Rows Forget", t.made("a.mp4")));
    // some of its frames, as a film and as pictures
    assert!(t.render(AUTO_ON, [101, 160], "c.mp4").contains("\ntuned earlier: "));
    assert_eq!(t.made("c.mp4"), [(101..161, 24, 100, true)]);
    t.log(|l| l.drawn.clear());
    assert!(t.render(AUTO_ON, [20, 40], "p_####.png").contains("\ntuned earlier; inspect what=tune"));
    t.log(|l| assert_eq!(alike(l.drawn.iter().map(|(f, r)| (*f, r.spp, r.poses, r.own_grain))), [(20..41, 24, 100, true)]));
    assert!(!t.asked().iter().any(|a| a == "Trace" || a == "Film"));
    // no film was compared with plain on this card: nothing would say whether the pictures are good
    let file = t.dir.join("film.tune");
    let mut book = Notebook::read(&file).unwrap();
    book.blocks[0].lines[0].checks.iter_mut().for_each(|c| c.on = "another".into());
    std::fs::write(&file, book.text()).unwrap();
    assert!(t.render(AUTO_ON, [20, 40], "q_####.png").contains("\nnot tuned: pictures are not tested"));
}

/// A film that another program renders is not tested first.
#[test]
fn a_film_that_somebody_else_renders() {
    let mut t = film("busy", &[(300, 40.0, WANTS_24)]);
    let held = kiln_io::film::Hold::new(&t.dir.join("a.mp4")).unwrap();
    let e = t.try_it(AUTO_ON, [1, 300], "a.mp4", |_| ()).unwrap_err();
    assert!(e.code == "E_BUSY" && !t.asked().iter().any(|a| a == "Rows" || a == "Trace"), "{e:?}");
    drop(held);
    assert!(t.render(AUTO_ON, [1, 300], "a.mp4").contains("\ntuned: "));
}

/// An edit draws the far world with rays, a film with `far=` takes one picture of it. The poses of a hand change what is tested, its
/// samples do not.
#[test]
fn what_a_result_is_of() {
    let of = |lines: &str, edit| key(&kiln_lang::parse(lines).unwrap(), Path::new("/nowhere"), Path::new("a.kiln"), [480, 270], 30.0, edit);
    let far = "render tune=auto far=auto\n";
    assert_ne!(of(far, false), of(far, true));
    assert_eq!([of(far, true), of(AUTO_ON, true)], [of(AUTO_ON, false); 2]);
    let hand = |set: &str| of(&format!("{AUTO_ON}tune B frames=1..9 {set}\n"), false);
    assert!(hand("spp=24") == of(AUTO_ON, false) && hand("spp=24 poses=2") == hand("poses=2") && hand("poses=2") != hand("poses=0.5"));
}

#[test]
fn what_keeps_a_film_plain() {
    let mut t = film("plain", &[(300, 40.0, WANTS_64)]);
    let made = |spp| -> Drawn { vec![(1..301, spp, 100, false)] };
    let said = t.render("render tune=off\ntune B frames=1..150 spp=32\n", [1, 300], "a.mp4");
    assert!(said.ends_with("\nrender tune=off: the tune lines of the scene are not used"), "{said}");
    assert_eq!(t.made("a.mp4"), made(64));
    let named = |w: &mut NativeWork| {
        w.req.spp = 16;
        w.tune.as_mut().unwrap().spp = true;
    };
    let said = t.try_it(AUTO_ON, [1, 300], "a.mp4", named).unwrap();
    assert!(said.ends_with("\nnot tuned: this call names spp=16; Kiln chooses when neither the call nor the scene does"), "{said}");
    assert_eq!(t.made("a.mp4"), made(16));
    // 64 is what a scene has that names none; written down it counts all the same
    for n in [48, 64] {
        let said = t.render(&format!("render spp={n} tune=auto\n"), [1, 300], "a.mp4");
        assert!(said.ends_with(&format!("\nnot tuned: spp={n} is written in the scene; `render spp=auto` lets Kiln choose")), "{said}");
        assert_eq!(t.made("a.mp4"), made(n));
    }
    let said = t.render("render denoise=off tune=auto\n", [1, 300], "a.mp4");
    assert!(said.ends_with("\nnot tuned: only films with denoise=oidn are tested, where it is installed; drawn with spp=64"), "{said}");
    let fog = "render tune=auto\ncomp far map_range in=depth from_min=5 from_max=40\ncomp fog mix in=render b=0.6,0.7,0.8,1 fac=far\n";
    let said = t.render(fog, [1, 300], "a.mp4");
    assert!(said.ends_with("\nnot tuned: pictures with layers are not tested; drawn with spp=64"), "{said}");
    let said = t.render("render tune=auto\ncam Two stereo=offaxis\n", [1, 300], "a.mp4");
    assert!(said.ends_with("\nnot tuned: a stereo camera draws two pictures; drawn with spp=64"), "{said}");
    let said = t.render(AUTO_ON, [1, 300], "p_####.png");
    assert!(said.ends_with("\nnot tuned: pictures are not tested, out=film.mp4 is; drawn with spp=64"), "{said}");
    // no film at all, or no word of it
    assert!(!t.render(AUTO_ON, [1, 11], "a.mp4").contains("tune"));
    assert!(!t.render("render tune=off\n", [1, 300], "a.mp4").contains("tune") && t.made("a.mp4") == made(64));
    assert_eq!(t.asked(), Vec::<String>::new());
    // tested, and nothing cheaper will do
    let said = t.render(AUTO_ON, [1, 300], "a.mp4");
    assert!(said.contains("\nnot tuned: plain is needed here, seen 1.") && said.ends_with(" of 1 with spp=48"), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..301, 64, 100, true)]);
}

#[test]
fn the_job_names_the_samples_it_draws() {
    let all: Vec<i32> = (1..=300).collect();
    let ask = |lines: &str, call, frames: &[i32], size, film, layers| {
        let s = kiln_lang::parse(lines).unwrap();
        let req = FrameReq::new(NativeMode::Pt, size, 64, s.render.denoise);
        samples(&s, call, frames, &req, film, layers)
    };
    let big = [W as u32, H as u32];
    let say = |lines: &str, call, frames: &[i32]| ask(lines, call, frames, big, true, false);
    let own = "tune D frames=1..150 spp=128\ntune E frames=301..400 spp=96\n";
    let named = format!("render spp=64\n{own}");
    assert_eq!((say("render tune=off\n", false, &all), say(&named, false, &all)), ("64spp".into(), "64spp, D spp=128".into()));
    assert_eq!((say(own, true, &all), say(own, false, &[5])), ("64spp".into(), "64spp".into()));
    assert_eq!([say("", false, &all), say(AUTO_ON, false, &all)], ["spp by tune"; 2]);
    assert_eq!(say(&format!("{AUTO_ON}{own}"), false, &all), "spp by tune, D spp=128");
    // only when Kiln really chooses
    for more in [" spp=48", " denoise=off", " transparent=true", "\ncam Two stereo=offaxis"] {
        assert_eq!(say(&format!("render tune=auto{more}\n"), false, &all), "64spp", "{more}");
    }
    assert_eq!(say(&format!("{AUTO_ON}tune D frames=1..300 spp=128\n"), false, &all), "64spp, D spp=128");
    let few = ask(AUTO_ON, false, &all[..11], big, true, false);
    let small = ask(AUTO_ON, false, &all, [480, 80], true, false);
    let (pictures, layers) = (ask(AUTO_ON, false, &all, big, false, false), ask(AUTO_ON, false, &all, big, true, true));
    assert_eq!([few, small, pictures, layers], ["64spp"; 4]);
}

/// A film too short for a search takes 24 samples and one look at them.
#[test]
fn a_check_that_fails_is_cured_before_the_film() {
    let mut t = film("cured", &[(120, 40.0, WANTS_32)]);
    let said = t.render(AUTO_ON, [1, 120], "a.mp4");
    let lines: Vec<&str> = said.lines().collect();
    assert!(lines.len() == 3 && lines[1].starts_with("tuned: 6."), "{said}");
    assert!(lines[2].starts_with("! f") && lines[2].contains(" seen 1.") && lines[2].ends_with(" of 1, bright: A draws spp=32 now"), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..121, 32, 100, true)]);
    // the next film of these files begins with it
    t.asked();
    t.render(AUTO_ON, [1, 120], "b.mp4");
    assert_eq!((t.asked().join(" ").as_str(), t.made("b.mp4")), ("Rows Forget", t.made("a.mp4")));
}

#[test]
fn a_hand_wins() {
    let mut t = film("hand", &[(300, 40.0, WANTS_24)]);
    let said = t.render("render tune=auto\ntune B frames=1..300 spp=32 poses=1.5\n", [1, 300], "a.mp4");
    assert!(!said.contains("tuned") && t.asked().is_empty(), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..301, 32, 150, true)]);
    // also in a film that Kiln does not tune
    t.render("render spp=64\ntune B frames=1..150 spp=32\n", [1, 300], "a.mp4");
    assert_eq!(t.made("a.mp4"), [(1..151, 32, 100, true), (151..301, 64, 100, false)]);
    // beside what Kiln finds
    let said = t.render("render tune=auto\ntune B frames=1..150 spp=48\n", [1, 300], "a.mp4");
    assert!(said.contains("\ntuned: "), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..151, 48, 100, true), (151..301, 24, 100, true)]);
    // samples of the call win over those of a line, the rest of the line stays; a still beside the film is a picture of its own
    let call = |w: &mut NativeWork| {
        w.req.spp = 16;
        w.tune.as_mut().unwrap().spp = true;
        w.stills = vec![(5, w.dir.join("s.png"))];
    };
    t.log(|l| l.alone.clear());
    t.try_it("tune B frames=1..150 spp=48 poses=1.5\n", [1, 300], "a.mp4", call).unwrap();
    assert_eq!(t.made("a.mp4"), [(1..151, 16, 150, true), (151..301, 16, 100, false)]);
    t.log(|l| assert_eq!(l.alone, [(5, FrameReq::new(NativeMode::Pt, [W as u32, H as u32], 256, kiln_ir::Denoise::Oidn))]));
}

/// Without frames= it would be one picture, and no MP4.
#[test]
fn the_call_it_names_is_a_film() {
    let told = |l: &str| told(&kiln_lang::parse(l).unwrap(), Path::new("/none"), Path::new("/none/film.kiln"), None);
    let now = told("timeline fps=24 frames=1..300\nrender tune=auto\n");
    assert!(now.ends_with("`render mode=pt frames=1..300 out=film.mp4` tests before it draws"), "{now}");
    // nothing is promised that the next film does not do
    for (frames, render, says) in [
        ("1..300", "spp=48 tune=auto", "not tuned: spp=48 is written in the scene; `render spp=auto` lets Kiln choose"),
        ("1..5", "tune=auto", "not tuned: fewer than 12 frames; drawn with spp=64"),
        ("1..300", "tune=auto res=480x80", "not tuned: the picture is too small to be tested; drawn with spp=64"),
        ("1..300", "tune=auto\ncam Two stereo=offaxis", "not tuned: a stereo camera draws two pictures; drawn with spp=64"),
        ("1..300", "spp=48", "not tuned: spp=48 is written in the scene; `render spp=auto` lets Kiln choose"),
        ("1..300", "spp=48 tune=off", "render tune=off: films are drawn plain"),
    ] {
        assert_eq!(told(&format!("timeline fps=24 frames={frames}\nrender {render}\n")), says);
    }
}

/// Trouble with a test is told, and the film is drawn.
#[test]
fn a_card_that_fails() {
    let mut t = film("fails", &[(300, 40.0, WANTS_24)]);
    let book = t.dir.join("film.tune");
    let good = t.render(AUTO_ON, [1, 300], "a.mp4");
    let (asks, kept) = (t.asked(), std::fs::read_to_string(&book).unwrap());
    let at = |what: &str| asks.iter().position(|a| a == what).unwrap() + 1;
    let mut again = |fails: Range<usize>| {
        std::fs::remove_file(&book).unwrap_or_default();
        t.asked();
        t.log(|l| l.fails = fails);
        let said = t.render(AUTO_ON, [1, 300], "a.mp4");
        (said, t.made("a.mp4"), std::fs::read_to_string(&book).unwrap_or_default())
    };
    // once: as if nothing had been
    for n in [1, at("Scout"), at("Trace"), at("Finish"), at("Film")] {
        assert_eq!(again(n..n + 1), (good.clone(), vec![(1..301, 24, 100, true)], kept.clone()), "error at ask {n}");
    }
    let (said, made, book) = again(at("Trace")..usize::MAX);
    assert!(said.ends_with("\n! not tuned: E_GPU the card is gone; the film is drawn plain"), "{said}");
    assert_eq!((made, book.as_str()), (vec![(1..301, 64, 100, false)], ""));
    // the tests were good, the check cannot be made
    let (said, made, _) = again(at("Film")..usize::MAX);
    assert!(said.contains("\ntuned: ") && said.ends_with("\n! A could not be compared with plain (E_GPU the card is gone): drawn with spp=24"), "{said}");
    assert_eq!(made, [(1..301, 24, 100, true)]);
    // what is known of these files needs no card
    t.asked();
    t.log(|l| l.fails = 1..usize::MAX);
    let said = t.render(AUTO_ON, [1, 300], "a.mp4");
    assert!(said.ends_with("\n! tuned earlier, not compared again: E_GPU the card is gone; inspect what=tune"), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..301, 24, 100, true)]);
}

/// Nor does the scene always come back at once.
#[test]
fn a_card_that_is_full_for_a_while() {
    let mut t = film("full", &[(300, 40.0, WANTS_24)]);
    t.render(AUTO_ON, [1, 300], "a.mp4");
    let at = t.asked().iter().position(|a| a == "Film").unwrap() + 1;
    for (fails, refused, end) in [(1..2, 1, " of 1"), (at..at + 3, 2, ": drawn with spp=24")] {
        std::fs::remove_file(t.dir.join("film.tune")).unwrap();
        t.asked();
        t.log(|l| (l.fails, l.refused) = (fails, refused));
        let said = t.render(AUTO_ON, [1, 300], "a.mp4");
        assert!(said.contains("\ntuned: ") && said.ends_with(end), "{said}");
        assert_eq!(t.made("a.mp4"), [(1..301, 24, 100, true)]);
    }
}

/// Nothing of a short film was ever compared when its one check fails for good.
#[test]
fn a_short_film_nobody_could_check_is_plain() {
    let mut t = film("unchecked", &[(120, 40.0, 0.0)]);
    t.log(|l| l.fails = 2..usize::MAX);
    let said = t.render(AUTO_ON, [1, 120], "a.mp4");
    let lines: Vec<&str> = said.lines().skip(1).collect();
    assert_eq!(lines, ["! A could not be compared with plain (E_GPU the card is gone): drawn with spp=64"]);
    assert_eq!(t.made("a.mp4"), [(1..121, 64, 100, true)]);
    // that was no result: the next film is checked
    t.log(|l| l.fails = 0..0);
    t.render(AUTO_ON, [1, 120], "a.mp4");
    assert_eq!(t.made("a.mp4"), [(1..121, 24, 100, true)]);
}

#[test]
fn a_stopped_film_goes_on_with_what_it_had() {
    let mut t = film("stopped", &[(300, 40.0, WANTS_24)]);
    let cut = |t: &mut Test, out: &str| {
        t.log(|l| l.stop = Some(40));
        let e = t.try_it(AUTO_ON, [1, 300], out, |_| ()).unwrap_err();
        assert!(e.code == "E_STOPPED" && e.msg.contains("40 of 300 frames are kept"), "{e}");
        t.log(|l| (l.stop, l.drawn) = (None, vec![]));
        t.asked();
    };
    let first = |t: &Test| t.log(|l| l.drawn[0].0);
    cut(&mut t, "a.mp4");
    let said = t.render(AUTO_ON, [1, 300], "a.mp4");
    assert!(said.contains("\ntuned earlier: ") && !t.asked().iter().any(|a| a == "Trace" || a == "Film"), "{said}");
    assert_eq!((first(&t), t.made("a.mp4")), (41, vec![(1..301, 24, 100, true)]));
    // a line of a hand for frames to come
    cut(&mut t, "b.mp4");
    t.render("render tune=auto\ntune B frames=100..300 spp=48\n", [1, 300], "b.mp4");
    assert_eq!((first(&t), t.made("b.mp4")), (41, vec![(1..100, 24, 100, true), (100..301, 48, 100, true)]));
    // one for frames that are there: they are not what is wanted now
    cut(&mut t, "c.mp4");
    let said = t.render("render tune=auto\ntune B frames=20..30 spp=48\n", [1, 300], "c.mp4");
    assert!(said.contains("\n! 40 of 40 kept frames are drawn again: their samples are others now"), "{said}");
    assert_eq!((first(&t), t.made("c.mp4")), (1, vec![(1..20, 24, 100, true), (20..31, 48, 100, true), (31..301, 24, 100, true)]));
    // in the middle of the tests
    std::fs::remove_file(t.dir.join("film.tune")).unwrap();
    t.log(|l| (l.stop_ask, l.drawn) = (Some(6), vec![]));
    let e = t.try_it(AUTO_ON, [1, 300], "d.mp4", |_| ()).unwrap_err();
    assert_eq!((e.code, t.asked().len(), t.log(|l| l.drawn.len())), ("E_STOPPED", 6, 0));
    assert!(!t.dir.join("film.tune").exists() && !t.dir.join("d.mp4").exists());
}

#[test]
fn a_film_goes_on_after_a_check_that_nobody_wrote_down() {
    let mut t = film("closed", &[(120, 40.0, WANTS_32)]);
    t.log(|l| l.stop = Some(40));
    let e = t.try_it(AUTO_ON, [1, 120], "a.mp4", |_| ()).unwrap_err();
    assert!(e.msg.contains("40 of 120 frames are kept"), "{e}");
    t.log(|l| (l.stop, l.drawn) = (None, vec![]));
    std::fs::remove_file(t.dir.join("film.tune")).unwrap();
    // stopped while it is tested again: the frames are still there, and it says so
    for n in [2, 3] {
        t.asked();
        t.log(|l| l.stop_ask = Some(n));
        let e = t.try_it(AUTO_ON, [1, 120], "a.mp4", |_| ()).unwrap_err();
        assert!(e.code == "E_STOPPED" && e.msg.contains("40 of 120 frames are kept"), "{e}");
    }
    t.log(|l| l.stop_ask = None);
    // it begins with 24 samples again, finds the 32 again, and keeps what was drawn with them
    t.render(AUTO_ON, [1, 120], "a.mp4");
    assert_eq!((t.log(|l| l.drawn[0].0), t.made("a.mp4")), (41, vec![(1..121, 32, 100, true)]));
}

/// Some frames of a film that is known: where a check raises the samples of a stretch, the steps down in the next one are others
/// than those of the whole film. They are kept as well.
#[test]
fn a_part_of_a_known_film_goes_on_with_its_own_steps() {
    let mut t = film("part", &[(400, 40.0, WANTS_24), (800, 4.0, 0.3)]);
    t.render("", [1, 1200], "a.mp4");
    let next = |t: &Test, out: &str| t.made(out).into_iter().find(|d| d.0.contains(&401)).unwrap().1;
    let was = next(&t, "a.mp4");
    // another kind of card needs all samples for the first stretch
    t.log(|l| (l.card, l.parts[0].2, l.stop, l.drawn) = (Some("other"), WANTS_64, Some(500), vec![]));
    let e = t.try_it("", [1, 900], "b.mp4", |_| ()).unwrap_err();
    assert!(e.msg.contains("500 of 900 frames are kept"), "{e}");
    t.log(|l| (l.stop, l.drawn) = (None, vec![]));
    let said = t.render("", [1, 900], "b.mp4");
    let (made, first) = (t.made("b.mp4"), t.log(|l| l.drawn[0].0));
    assert!(!said.contains("drawn again") && first == 501, "{first} {said} {made:?}");
    assert!(made[0].1 == 64 && next(&t, "b.mp4") > was && made.last().unwrap().1 == was, "{was} {made:?}");
    // the result of the whole film is there too
    let book = std::fs::read_to_string(t.dir.join("film.tune")).unwrap();
    assert!(book.contains(" frames=1..900 ") && book.contains(" frames=1..1200 "), "{book}");
}

/// Eight stretches, five checks: a stretch that was begun without one is not compared after a stop, or its frames would go.
#[test]
fn what_was_drawn_without_a_comparison_stays() {
    let parts: Vec<(i32, f32, f64)> = (0..8).map(|i| (120, if i % 2 == 0 { 40.0 } else { 4.0 }, WANTS_24)).collect();
    let mut t = film("bare", &parts);
    t.log(|l| l.stop = Some(700));
    let e = t.try_it("", [1, 960], "a.mp4", |_| ()).unwrap_err();
    assert!(e.msg.contains("700 of 960 frames are kept"), "{e}");
    // a comparison there would find it too dark now
    t.log(|l| (l.stop, l.parts[5].2, l.drawn) = (None, WANTS_64, vec![]));
    let said = t.render("", [1, 960], "a.mp4");
    assert_eq!((t.log(|l| l.drawn[0].0), t.made("a.mp4")), (701, vec![(1..961, 24, 100, true)]), "{said}");
}

/// The call that goes on with a stopped film names its samples, unless Kiln chooses them.
#[test]
fn a_stopped_film_says_how_it_goes_on() {
    let mut t = film("call", &[(300, 40.0, WANTS_24)]);
    let mut call = |lines: &str, out: &str| {
        t.log(|l| l.stop = Some(40));
        t.try_it(lines, [1, 300], out, |_| ()).unwrap_err();
        // the worker may still hold the frames for a moment
        let named = || kiln_io::film::open_films(&t.dir).into_iter().find(|o| o.2.ends_with(out)).map(|o| o.2);
        let mut left = 250;
        loop {
            match named() {
                Some(line) => break line,
                None => assert!(left > 0, "an unfinished film"),
            }
            left -= 1;
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    assert_eq!(call("", "a.mp4"), "render mode=pt frames=1..300 res=480x270 out=a.mp4");
    // the scene may say something else by then
    assert_eq!(call("render spp=48\n", "b.mp4"), "render mode=pt frames=1..300 res=480x270 spp=48 out=b.mp4");
    assert_eq!(call("render tune=off\n", "c.mp4"), "render mode=pt frames=1..300 res=480x270 spp=64 out=c.mp4");
}

/// Plain frames that are there stay when nothing is known, and the rest is like them: a change within a shot would be seen.
#[test]
fn a_film_that_began_plain_goes_on_plain() {
    let mut t = film("began", &[(300, 40.0, WANTS_24)]);
    let cut = |t: &mut Test, lines: &str, out: &str, fails: Range<usize>| {
        t.log(|l| (l.fails, l.stop) = (fails, Some(40)));
        let e = t.try_it(lines, [1, 300], out, |_| ()).unwrap_err();
        assert!(e.msg.contains("40 of 300 frames are kept"), "{e}");
        t.log(|l| (l.fails, l.stop, l.drawn) = (0..0, None, vec![]));
        t.asked();
    };
    // the card failed in the tests, later it is there again
    cut(&mut t, AUTO_ON, "a.mp4", 2..usize::MAX);
    let said = t.render(AUTO_ON, [1, 300], "a.mp4");
    let why = "\nnot tuned: no result is known for the frames that are kept, so the rest is drawn plain; another out= begins tuned";
    assert!(said.ends_with(why), "{said}");
    assert_eq!((t.log(|l| l.drawn[0].0), t.made("a.mp4"), t.asked().len()), (41, vec![(1..301, 64, 100, false)], 0));
    assert!(t.last().contains(" pt stub 64spp "), "{}", t.last());
    assert!(t.render(AUTO_ON, [1, 300], "b.mp4").contains("\ntuned: ") && t.last().contains(" pt stub spp by tune "), "{}", t.last());
    // a result that is known counts more than plain frames, and the reply says how many are drawn again
    cut(&mut t, "render tune=off\n", "c.mp4", 0..0);
    let said = t.render(AUTO_ON, [1, 300], "c.mp4");
    assert!(said.contains("\ntuned earlier: ") && said.contains("\n! 40 of 40 kept frames are drawn again: "), "{said}");
    assert_eq!((t.log(|l| l.drawn[0].0), t.made("c.mp4")), (1, vec![(1..301, 24, 100, true)]));
}

#[test]
fn each_stretch_is_checked_before_it_is_drawn() {
    let mut t = film("two", &[(400, 40.0, WANTS_32), (400, 4.0, WANTS_24)]);
    let cut = "render tune=auto\ncam A\ncam B\nshot one frames=1..400 cam=A\nshot two frames=401..800 cam=B\n";
    let said = t.render(cut, [1, 800], "a.mp4");
    assert!(said.contains("; 2 stretches, seen "), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..401, 32, 100, true), (401..801, 24, 100, true)]);
    t.log(|l| {
        assert!(l.drawn.iter().map(|d| d.0).eq(1..=800) && l.files >= 2, "{}", l.files);
        assert!(l.early.len() >= 2 && l.early.iter().all(|e| l.drawn.contains(e)), "{:?}", l.early);
        // the second one was looked at when the first was done
        assert!(l.waits.iter().any(|w| w.contains(" running 4") && w.contains("/800f")));
    });
    let told = |t: &Test, lines: &str| told(&kiln_lang::parse(lines).unwrap(), &t.dir, &t.dir.join("film.kiln"), None);
    let now = told(&t, "render res=480x270 tune=auto\n");
    let lines: Vec<&str> = now.lines().collect();
    // the stub needs 0.5 s and 0.2 s a sample: the picture that comes first costs more and says nothing about the others
    assert!(lines[1] == "plain spp=64: about 13 s a frame" && lines[2].starts_with("A 1..400 spp=32: 6.9 s; "), "{now}");
    assert!(lines[2].contains("; spp=24 was 1.") && lines[2].contains("; check f") && lines[3].starts_with("B 401..800 spp=24: "), "{now}");
    assert!(lines[4].starts_with("saves about ") && lines.len() == 5, "{now}");
    // without the cut the second one would be brighter from one frame to the next: it stays with the samples of the first
    let said = t.render(AUTO_ON, [1, 800], "a.mp4");
    assert!(said.contains("; 2 stretches, seen "), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..801, 32, 100, true)]);
}

#[test]
fn a_notebook_is_not_a_place_to_write() {
    let mut t = film("written", &[(300, 40.0, WANTS_24)]);
    let lines = "render res=480x270 tune=auto\n";
    t.render(lines, [1, 300], "a.mp4");
    let book = t.dir.join("film.tune");
    let good = std::fs::read_to_string(&book).unwrap();
    std::fs::write(&book, good.replacen("frames=1..300 spp=24", "frames=1..300 spp=12", 1)).unwrap();
    let scene = kiln_lang::parse(lines).unwrap();
    let now = told(&scene, &t.dir, &t.dir.join("film.kiln"), None);
    assert!(now.contains("film.tune: 1 not read, changed by hand"), "{now}");
    let said = t.render(lines, [1, 300], "a.mp4");
    let how = "\nfilm.tune was changed by hand and is not read; to overrule it: kiln edit 'film.kiln' 'tune B spp=24'";
    assert!(said.contains("\ntuned: ") && said.ends_with(how), "{said}");
    assert_eq!((t.made("a.mp4"), std::fs::read_to_string(&book).unwrap()), (vec![(1..301, 24, 100, true)], good));
    // the scene as it is now, a scene that changed, and what a hand has in it
    let now = told(&scene, &t.dir, &t.dir.join("film.kiln"), None);
    assert!(now.starts_with("tune film.kiln 480x270, by Kiln\nplain spp=64: about 13 s a frame\nA 1..300 spp=24: 5.3 s; seen 0."), "{now}");
    let other = kiln_lang::parse("render res=480x270 tune=auto exposure=1\ntune A frames=1..300 spp=32\ntune M frames=5..9 poses=2\n").unwrap();
    let now = told(&other, &t.dir, &t.dir.join("film.kiln"), None);
    assert!(now.starts_with("not tuned: the tune lines of the scene name the samples of every frame\n"), "{now}");
    assert!(now.contains("by Kiln; the scene or its camera is another now\n"), "{now}");
    // the time is that of Kiln's setting, and nothing of it is saved
    assert!(now.contains("\nA 1..300 spp=32 yours; Kiln took spp=24: 5.3 s") && !now.contains("saves about"), "{now}");
    assert!(now.ends_with("\nM 5..9 poses=2 yours"), "{now}");
    let now = |lines: &str| told(&kiln_lang::parse(&format!("render res=480x270{lines}\n")).unwrap(), &t.dir, &t.dir.join("film.kiln"), None);
    let next = now(" tune=auto exposure=1\ntune M frames=5..9 poses=2");
    assert!(next.contains("by Kiln; the scene or its camera is another now: the next film checks it again\n"), "{next}");
    let mine = now("\ntune A frames=1..200 spp=32");
    assert!(mine.starts_with("tune film.kiln 480x270, by Kiln\n") && mine.ends_with("\nA 1..200 spp=32 yours"), "{mine}");
    let off = now(" tune=off\ntune A frames=1..300 spp=32");
    assert!(off.contains("\nA 1..300 spp=24: 5.3 s") && off.ends_with("\nA 1..300 spp=32 not used"), "{off}");
}

/// What `kiln tune` asks for.
fn only(again: bool) -> impl FnOnce(&mut NativeWork) {
    move |w| {
        let c = w.tune.as_mut().unwrap();
        (c.only, c.again, w.out) = (true, again, None);
    }
}

/// `kiln tune`: what a film would do before its first frame, and the film has it later.
#[test]
fn tests_without_a_film() {
    let mut t = film("only", &[(300, 40.0, WANTS_24)]);
    let ask = |t: &mut Test, lines: &str, frames, again| t.try_it(lines, frames, "a.mp4", only(again)).unwrap().strip_prefix('\n').unwrap().to_string();
    let said = ask(&mut t, "render res=480x270\n", [1, 300], false);
    assert!(said.starts_with("tuned: 5.3 s a frame, plain about 13; 1 stretch, seen 0."), "{said}");
    assert!(said.contains("\ntune film.kiln 480x270, by Kiln\nplain spp=64: ") && said.contains("\nA 1..300 spp=24: 5.3 s; seen 0."), "{said}");
    assert!(!said.contains("inspect") && !t.dir.join("a.mp4").exists(), "{said}");
    t.log(|l| assert!(l.drawn.is_empty() && l.alone.is_empty() && l.files == 0 && l.early.len() == 1));
    t.asked();
    let lines = "render res=480x270 tune=auto\n";
    let film = t.render(lines, [1, 300], "a.mp4");
    assert!(film.ends_with("\ntuned earlier: 5.3 s a frame, plain about 13; inspect what=tune"), "{film}");
    assert_eq!((t.asked().join(" ").as_str(), t.made("a.mp4")), ("Rows Forget", vec![(1..301, 24, 100, true)]));
    // it is known, and tested anew when somebody says so
    let known = ask(&mut t, lines, [1, 300], false);
    assert!(known.starts_with("tuned earlier: 5.3 s a frame, plain about 13\ntune film.kiln 480x270, by Kiln\n"), "{known}");
    assert_eq!(t.asked().join(" "), "Rows Forget");
    let anew = ask(&mut t, lines, [1, 300], true);
    assert!(anew.starts_with("tuned: 5.3 s a frame, ") && t.asked().iter().any(|a| a == "Trace"), "{anew}");
    // why there are no tests is said, once
    for (lines, frames, why) in [
        ("render spp=48\n", [1, 300], "not tuned: spp=48 is written in the scene; `render spp=auto` lets Kiln choose"),
        ("render tune=off\n", [1, 300], "not tuned: `render tune=off` is written in the scene"),
        ("tune B frames=1..300 spp=32\n", [1, 300], "not tuned: the tune lines of the scene name the samples of every frame"),
        (lines, [1, 5], "not tuned: fewer than 12 frames"),
    ] {
        let said = ask(&mut t, lines, frames, true);
        assert!(said.starts_with(why) && said.matches("not tuned: ").count() == 1, "{said}");
        assert!(t.asked().is_empty(), "{why}");
    }
}

/// A video edit shows some frames of a scene, maybe through another camera: each has a result of its own.
#[test]
fn some_frames_of_a_scene() {
    let mut t = film("some", &[(400, 40.0, WANTS_32), (600, 4.0, WANTS_24)]);
    let lines = "render res=480x270 tune=auto\n";
    let some = |t: &mut Test, cam: &str| {
        let call = |w: &mut NativeWork| {
            only(false)(w);
            w.frames.retain(|f| *f <= 400 || *f > 600);
            w.tune.as_mut().unwrap().cam = cam.into();
        };
        (t.try_it(lines, [1, 1000], "a.mp4", call).unwrap(), t.asked())
    };
    let tested = |asked: &[String]| asked.iter().any(|a| a == "Trace");
    let (said, asked) = some(&mut t, "");
    assert!(tested(&asked) && said.contains("; 2 stretches, seen "), "{said}");
    assert!(said.contains("\nA 1..400 spp=32: ") && said.contains("\nB 601..1000 spp=24: "), "{said}");
    let (said, asked) = some(&mut t, "");
    assert!(!tested(&asked) && said.starts_with("\ntuned earlier: "), "{said}");
    let (said, asked) = some(&mut t, "Close");
    assert!(tested(&asked) && said.contains("\ntune film.kiln 480x270 cam=Close, by Kiln\n"), "{said}");
    assert!(said.ends_with("\nknown too: 480x270 1..1000"), "{said}");
    // the frames between them were never tested
    let said = t.render(lines, [1, 1000], "a.mp4");
    assert!(tested(&t.asked()) && said.contains("\ntuned: "), "{said}");
    assert_eq!(t.made("a.mp4").first().map(|p| (p.0.start, p.1)), Some((1, 32)));
}

/// An edit may play a scene faster than it was made: more goes by while the shutter is open, and that is a result of its own.
#[test]
fn played_faster_is_another_film() {
    let mut t = film("played", &[(300, 40.0, WANTS_24)]);
    let lines = "render res=480x270 tune=auto shutter=0.5\n";
    let scene = kiln_lang::parse(lines).unwrap();
    assert_eq!([0.5, 0.504, 1.0, 0.25].map(|o| played(&scene, o)), [None, None, Some(1.0), Some(0.25)]);
    let mut ask = |open: Option<f64>| {
        let call = |w: &mut NativeWork| {
            only(false)(w);
            w.tune.as_mut().unwrap().open = open;
        };
        (t.try_it(lines, [1, 300], "a.mp4", call).unwrap(), t.asked().iter().any(|a| a == "Trace"))
    };
    let (own, tested) = ask(None);
    assert!(tested && own.contains("\ntune film.kiln 480x270, by Kiln\n"), "{own}");
    let (fast, tested) = ask(Some(1.0));
    assert!(tested && fast.contains("\ntune film.kiln 480x270 speed=2, by Kiln\n") && fast.ends_with("\nknown too: 480x270 1..300"), "{fast}");
    // both are known from now on, and of the scene alone its own film is shown
    assert!(!ask(None).1 && !ask(Some(1.0)).1);
    let now = told(&scene, &t.dir, &t.dir.join("film.kiln"), None);
    assert!(now.starts_with("tune film.kiln 480x270, by Kiln\n") && now.ends_with("\nknown too: 480x270 speed=2 1..300"), "{now}");
}

/// An edit that goes on may have pictures of any stretch: none is compared any more, and without a result they stay plain.
#[test]
fn an_edit_that_goes_on() {
    let t = film("edit", &[(300, 40.0, WANTS_24)]);
    let go = |begun| {
        let mut w = t.work(AUTO_ON, [1, 300], "a.mp4");
        let c = w.tune.as_mut().unwrap();
        (c.edit, c.begun) = (true, begun);
        let mut b = Stub { log: t.log.clone(), jobs: t.jobs.clone(), sums: vec![], fine: pattern(1) };
        let mut found = tuned(&mut b, &w, &w.scene, &t.jobs, &mut |_| Ok(false)).unwrap();
        found.all(&mut b, &w, &t.jobs, &mut |_| Ok(false)).unwrap();
        (found.req(5, w.req).spp, found.said(&w.frames), t.asked())
    };
    let tests = |asked: &[String]| asked.iter().any(|a| a == "Trace" || a == "Film");
    let (spp, said, asked) = go(true);
    assert!(spp == 64 && asked.is_empty() && said.ends_with("; another out= begins tuned"), "{said}");
    let (spp, said, asked) = go(false);
    assert!(spp == 24 && tests(&asked) && said.starts_with("\ntuned: "), "{said}");
    // a result nobody has compared on this kind of card
    let book = t.dir.join("film.tune");
    let mut all = Notebook::read(&book).unwrap();
    all.blocks[0].lines[0].checks.clear();
    std::fs::write(&book, all.text()).unwrap();
    let (spp, said, asked) = go(true);
    assert!(spp == 24 && !tests(&asked) && said.starts_with("\ntuned earlier: "), "{said}");
    assert!(tests(&go(false).2));
}

/// The result serves its film when the notebook cannot be written, and `kiln tune` shows all of it.
#[test]
fn a_notebook_that_cannot_be_written() {
    let mut t = film("shut", &[(300, 40.0, WANTS_24)]);
    std::fs::create_dir(t.dir.join("film.tune")).unwrap();
    let said = t.render(AUTO_ON, [1, 300], "a.mp4");
    let lines: Vec<&str> = said.lines().skip(1).collect();
    assert!(lines.len() == 2 && lines[0].starts_with("tuned: 5.3 s a frame") && lines[0].ends_with(" of 1"), "{said}");
    assert!(lines[1].starts_with("! ") && lines[1].contains("film.tune: ") && lines[1].ends_with(": the result is not kept"), "{said}");
    assert_eq!(t.made("a.mp4"), [(1..301, 24, 100, true)]);
    let said = t.try_it("render res=480x270\n", [1, 300], "a.mp4", only(false)).unwrap();
    assert!(said.contains(": the result is not kept\ntune film.kiln 480x270, by Kiln\nplain spp=64: ") && said.contains("\nA 1..300 spp=24: 5.3 s; "), "{said}");
}

/// Tests that failed are no result: `kiln tune` ends with an error, of a long film and of one that is only checked.
#[test]
fn tests_that_fail_without_a_film() {
    for (frames, fails) in [(300, 1..usize::MAX), (120, 2..usize::MAX)] {
        let mut t = film("broke", &[(frames, 40.0, WANTS_24)]);
        t.log(|l| l.fails = fails);
        let e = t.try_it("render res=480x270\n", [1, frames], "a.mp4", only(false)).unwrap_err();
        assert_eq!((e.code, e.msg.as_str()), ("E_GPU", "not tuned: the card is gone"));
        assert!(!t.dir.join("film.tune").exists());
        t.log(|l| l.fails = 0..0);
        let said = t.try_it("render res=480x270\n", [1, frames], "a.mp4", only(false)).unwrap();
        assert!(said.contains("\ntune film.kiln 480x270, by Kiln\n"), "{said}");
    }
}

/// A full card may be all right again when the film begins, which would then be drawn in the wrong light: one that Kiln tunes ends.
#[test]
fn a_card_that_is_full_while_the_light_is_measured() {
    let mut t = film("light", &[(300, 40.0, WANTS_24)]);
    let dark = |w: &mut NativeWork| {
        w.probe = Some(Probe { key: 1, to: None, at: vec![(1, Spots::default())], req: w.req, known: Arc::default() });
    };
    t.log(|l| l.refused = 1);
    let e = t.try_it(AUTO_ON, [1, 300], "a.mp4", dark).unwrap_err();
    assert_eq!((e.code, e.msg.as_str(), t.asked().len()), ("E_GPU", "the card is full", 0));
    // others go on, as they always did
    t.log(|l| l.refused = 1);
    t.try_it("render tune=off\n", [1, 300], "a.mp4", dark).unwrap();
    assert_eq!(t.made("a.mp4"), [(1..301, 64, 100, false)]);
}

/// A film on several machines: one of them tests a copy of the scene, and all of them draw each frame as one machine would.
#[test]
fn a_film_on_several_machines() {
    let mut t = film("hosts", &[(400, 40.0, WANTS_32), (600, 4.0, WANTS_24)]);
    let own = "render res=480x270 tune=auto\ncam A\ncam B\nshot one frames=1..400 cam=A\nshot two frames=401..1000 cam=B\n\
               tune M frames=20..29 poses=2\n";
    let (scene, here) = (kiln_lang::parse(own).unwrap(), t.dir.join("here"));
    std::fs::create_dir_all(&here).unwrap();
    let file = here.join("film.kiln");
    let base = FrameReq::new(NativeMode::Pt, [W as u32, H as u32], 64, scene.render.denoise);
    let frames: Vec<i32> = (1..=1000).collect();
    let call = Call { file: file.clone(), ..Call::default() };
    let mut mine = Shared::new(&scene, &here, &call, &frames, base);
    let key = mine.open().unwrap();
    assert!(Shared::lines(&[&mine]).is_empty() && mine.said().is_empty());
    // the copy has a line more: what its notebook says is of these files all the same
    let copy = format!("{own}cam C\n");
    t.try_it(&copy, [1, 1000], "a.mp4", only(false)).unwrap();
    mine.take(&t.dir.join("film.tune"));
    let book = Notebook::read(&file.with_extension("tune")).unwrap();
    assert_eq!((mine.open(), book.film.as_str(), book.blocks.len(), book.blocks[0].key), (None, "film.kiln", 1, key));
    let told = Shared::lines(&[&mine]);
    let want = ["1..19 spp=32 poses=1", "20..29 spp=32 poses=2", "30..400 spp=32 poses=1", "401..1000 spp=24 poses=1"];
    assert!(told.lines().eq(want.iter().enumerate().map(|(i, l)| format!("tune hosts{i} frames={l}"))), "{told}");
    // a program that knows nothing but the text draws what one machine draws
    let far = lines(&kiln_lang::parse(&format!("{own}{told}")).unwrap(), false);
    let made = alike(frames.iter().map(|f| (*f, req(&far, *f, base))).map(|(f, r)| (f, r.spp, r.poses, r.own_grain)));
    t.render(&copy, [1, 1000], "a.mp4");
    assert_eq!(made, t.made("a.mp4"));

    // known from now on; a call that names the samples has them
    let again = Shared::new(&scene, &here, &call, &frames, base);
    assert_eq!((again.open(), again.said().join(" ").as_str()), (None, "tuned earlier; inspect what=tune"));
    assert!(Shared::lines(&[&again]) == told && again.label() == "spp=24..32 by tune", "{}", again.label());
    // measured four stops brighter it is another film
    assert!(Shared::new(&scene, &here, &Call { exposure: Some(4.0), ..call.clone() }, &frames, base).open().is_some());
    // a notebook that a hand changed is not read, and that is said here too
    let book = file.with_extension("tune");
    std::fs::write(&book, std::fs::read_to_string(&book).unwrap().replacen("spp=32", "spp=12", 1)).unwrap();
    let hand = Shared::new(&scene, &here, &call, &frames, base);
    assert!(hand.open() == Some(key) && hand.said()[0].starts_with("film.tune was changed by hand and is not read; "), "{:?}", hand.said());
    let named = Shared::new(&scene, &here, &Call { spp: true, ..call }, &frames, base);
    assert!(named.open().is_none() && Shared::lines(&[&named]).is_empty() && named.said()[0].starts_with("not tuned: this call names spp=64"));

    // tests of the scene do not see what an edit makes of its pictures
    let loud = Call { file: file.clone(), edit: true, louder: Some("strip Lift brightens it".into()), ..Call::default() };
    let loud = Shared::new(&scene, &here, &loud, &frames, base);
    let why = "not tuned: strip Lift brightens it, which shows noise that tests of the scene do not see; drawn with spp=64";
    assert!(loud.open().is_none() && Shared::lines(&[&loud]).is_empty() && loud.said() == [why], "{:?}", loud.said());

    // one scene through two cameras: a frame of both has the more of each, and no line of the scene loses its name
    let of = |frames: [i32; 2], spp, poses| {
        let runs = vec![Run { frames, set: Set::plain().with("spp", spp).with("poses", poses), of: 0 }];
        Shared { t: Tuned { runs, ..Tuned::default() }, frames: (frames[0]..=frames[1]).collect(), base, open: None, names: vec!["hosts".into()] }
    };
    let both = Shared::lines(&[&of([1, 40], 24.0, 1.0), &of([31, 60], 16.0, 1.5)]);
    let want = ["_0 frames=1..30 spp=24 poses=1", "_1 frames=31..40 spp=24 poses=1.5", "_2 frames=41..60 spp=16 poses=1.5"];
    assert!(both.lines().eq(want.iter().map(|l| format!("tune hosts{l}"))), "{both}");
}

/// Not a test but the tool the limits of `kiln_tune::see` are set with: whole frames as a tuned film has them, each with
/// random numbers of its own. `KILN_LOOK="film.kiln out 50,175 12,16,24,64 2 1280x720"`: frames, samples, sides, size.
#[test]
#[ignore = "draws pictures to look at, see KILN_LOOK"]
fn pictures_to_look_at() {
    let Ok(want) = std::env::var("KILN_LOOK") else { return println!("nothing to draw: KILN_LOOK is not set") };
    let [file, out, frames, counts, sides, size] = want.split_whitespace().collect::<Vec<_>>()[..] else { panic!("six words, not {want}") };
    let list = |s: &str| s.split(',').map(|n| n.parse::<i32>().unwrap()).collect::<Vec<_>>();
    let (frames, out) = (list(frames), Path::new(out));
    let (p, _) = crate::project::Project::open(&std::fs::canonicalize(file).unwrap()).unwrap();
    let size = crate::tools::resolution(&p.scene, Some(size)).unwrap();
    let req = FrameReq::new(NativeMode::Pt, size, 64, kiln_ir::Denoise::Oidn);
    let mut b = (crate::Config::from_env().render)().unwrap();
    std::fs::create_dir_all(out).unwrap();
    b.only(frames.clone(), &req);
    b.sync(&p.scene, &p.dir).unwrap();
    b.layers(None).unwrap();
    for f in &frames {
        println!("{:?}", b.rows(&[*f, f + 1], &req).unwrap()[0]);
        for (n, side) in list(counts).into_iter().flat_map(|n| (0..list(sides)[0]).map(move |s| (n, s))) {
            let file = out.join(format!("f{f}_n{n}_s{side}.png"));
            if file.exists() {
                continue;
            }
            let seed = 1 << 31 | kiln_tune::hash(format!("{f} {n} {side}").as_bytes()) as u32;
            let Got::Sum(sum, t) = b.test(&Ask::Trace { frame: *f, set: Set::plain().with("spp", n as f32), seed, area: &[] }, &req).unwrap() else { panic!() };
            let Got::Pics(pic, d) = b.test(&Ask::Finish { frame: *f, ground: sum, add: &[], with_ground: true, crop: &[] }, &req).unwrap() else { panic!() };
            b.test(&Ask::Forget, &req).unwrap();
            let rgba: Vec<u8> = pic[0].rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
            std::fs::write(file, crate::backend::png_bytes(&kiln_oracle::Image { w: size[0], h: size[1], rgba })).unwrap();
            println!("f{f} n{n} s{side}: {:.2} s, finished in {:.2} s", t.wall, d.wall);
        }
    }
}
