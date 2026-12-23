//! The exposure of a scene that sets none and whose light does not fit: the camera measures it, one value for the
//! whole film, on small pictures of the scene itself, because light levels say nothing about dark walls and lamps in
//! view. It is in the picture and named in the reply; the scene file is never touched ([`Probe`]).
//!
//! A dark room stays a dark room: the search stops as soon as the picture, or its subject, can be read, and before
//! anything but the lamps burns out. A low-key picture whose subject can be read is not touched at all.
use kiln_ir::{LightKind, ObjKind, Scene};
use kiln_oracle::{exposure, CamView, Geo, Image};
use std::sync::{Arc, Mutex};

/// Median luma (display values, 0..1) from which a dark picture can be read: a room by one lamp at night.
pub const READ: f64 = 0.05;
/// % of the pixels that may burn out, lamps not counted.
pub const BURNT: f64 = 1.0;
/// A channel from here on is burnt out: the AgX view hardly ever reaches 255.
const WHITE: u8 = 250;
/// Exposure steps per stop.
const STEPS: f32 = 2.0;
/// Stops beyond the estimate that the search may go: it knows nothing of dark walls.
const MORE: f32 = 2.0;

/// What one picture says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// Median luma of the frame or of the subject, whichever is higher.
    pub read: f64,
    /// % of the frame burnt out outside the lamps.
    pub burnt: f64,
}

impl Reading {
    /// The picture can be read and nothing much burns out.
    ///
    /// ```
    /// use kiln_mcp::expose::Reading;
    /// assert!(Reading { read: 0.1, burnt: 0.0 }.fine());
    /// assert!(!Reading { read: 0.01, burnt: 0.0 }.fine() && !Reading { read: 0.9, burnt: 30.0 }.fine());
    /// ```
    pub fn fine(&self) -> bool {
        self.read >= READ && self.burnt <= BURNT
    }
}

/// What the search came to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Found {
    /// Exposure, in stops.
    pub ev: f32,
    /// The picture can be read at it. `false` with `ev` 0: no exposure helps, or something burns out first.
    pub read: bool,
}

/// Where to look: visible points of the subject, and of each lamp with its share of the frame in %.
#[derive(Clone, Debug, Default)]
pub struct Spots {
    pub subject: Vec<(f64, f64)>,
    pub lamps: Vec<(f64, Vec<(f64, f64)>)>,
}

fn white(img: &Image, u: f64, v: f64) -> bool {
    let at = |x: f64, n: u32| ((x * n as f64) as usize).min(n.max(1) as usize - 1);
    let k = (at(v, img.h) * img.w as usize + at(u, img.w)) * 4;
    img.rgba
        .get(k..k + 3)
        .is_some_and(|p| p.iter().any(|c| *c >= WHITE))
}

impl Spots {
    /// The subject and the lamps `cam` sees: things that glow or have a flat unlit colour (a title card), and things
    /// up to 1 m with a lamp inside (a shade).
    pub fn new(s: &Scene, geo: &Geo, cam: &CamView) -> Spots {
        let lights: Vec<[f32; 3]> = s
            .objects
            .iter()
            .filter(|o| matches!(&o.kind, ObjKind::Light(l) if l.kind != LightKind::Sun))
            .filter_map(|o| {
                geo.world
                    .get(&o.id)
                    .map(|m| [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32])
            })
            .collect();
        let names = kiln_oracle::subject(geo, cam)
            .map(|x| x.names)
            .unwrap_or_default();
        let mut out = Spots::default();
        for (i, x) in geo.insts.iter().enumerate() {
            let glows = s.object(x.id).is_some_and(|o| {
                s.obj_mats(o)
                    .iter()
                    .filter_map(|m| s.material(*m))
                    .any(|m| m.unlit || (m.emit_strength > 0.0 && m.emit != [0.0; 3]))
            });
            let small = (0..3).all(|a| x.bb.max[a] - x.bb.min[a] <= 1.0);
            let holds = |p: &[f32; 3]| {
                (0..3).all(|a| p[a] >= x.bb.min[a] - 0.02 && p[a] <= x.bb.max[a] + 0.02)
            };
            let lamp = glows || (small && lights.iter().any(holds));
            if !lamp && !names.contains(&x.name) {
                continue;
            }
            let f = kiln_oracle::framing(geo, cam, i);
            if lamp {
                out.lamps.push((f.frame_pct, f.samples));
            } else {
                out.subject.extend(f.samples);
            }
        }
        out
    }

    /// Read a picture.
    ///
    /// ```
    /// use kiln_mcp::expose::{Reading, Spots};
    /// // black, with one white pixel of four: a lamp or not
    /// let img = kiln_oracle::Image { w: 4, h: 1, rgba: [[255; 4], [0, 0, 0, 255], [0, 0, 0, 255], [0, 0, 0, 255]].concat() };
    /// let s = Spots::default();
    /// assert_eq!(s.read(&img), Reading { read: 0.0, burnt: 25.0 });
    /// let s = Spots { lamps: vec![(25.0, vec![(0.1, 0.5)])], ..s };
    /// assert_eq!(s.read(&img).burnt, 0.0);
    /// ```
    pub fn read(&self, img: &Image) -> Reading {
        let all = img.rgba.chunks(4);
        let n = all.len().max(1) as f64;
        let burnt = all.filter(|p| p[..3].iter().any(|c| *c >= WHITE)).count() as f64 / n * 100.0;
        let lamps: f64 = self
            .lamps
            .iter()
            .filter(|l| !l.1.is_empty())
            .map(|(pct, at)| {
                pct * at.iter().filter(|p| white(img, p.0, p.1)).count() as f64 / at.len() as f64
            })
            .sum();
        let mut read = exposure(img, None).p50;
        if !self.subject.is_empty() {
            read = read.max(exposure(img, Some(&self.subject)).p50);
        }
        Reading {
            read,
            burnt: (burnt - lamps).max(0.0),
        }
    }
}

/// The exposure for a scene at exposure 0 whose light is about `to` stops off. `at` reads a picture at an exposure.
/// `None`: no pictures, or no such estimate.
///
/// ```
/// use kiln_mcp::expose::{search, Found, Reading};
/// // twice as bright per stop; the wall by the lamp burns out from `burns` on
/// let room = |dark: f64, burns: f32| move |ev: f32| {
///     let read = dark * 2f64.powf(ev as f64);
///     Some(Reading { read, burnt: if ev >= burns { 3.0 } else { 0.0 } })
/// };
/// let found = |ev, read| Some(Found { ev, read });
/// assert_eq!(search(6.6, &mut room(0.003, 9.0)), found(4.5, true)); // up to the limit, not to the estimate
/// assert_eq!(search(6.6, &mut room(0.003, 3.0)), found(2.5, false)); // not into the white
/// assert_eq!(search(6.6, &mut room(0.06, 9.0)), found(0.0, true)); // low key, and it can be read
/// assert_eq!(search(-3.0, &mut room(2.0, -1.0)), found(-1.5, true)); // too bright: until nothing burns
/// assert_eq!(search(-3.0, &mut room(0.1, -3.0)), found(-1.0, false)); // not into the dark
/// // no light at this frame, something white beside the dark, no estimate: nothing to write
/// assert_eq!(search(1.8, &mut room(0.0, 9.0)), found(0.0, false));
/// assert_eq!(search(6.6, &mut room(0.003, 0.0)), found(0.0, false));
/// assert_eq!(search(0.0, &mut room(0.06, 0.0)), None);
/// assert_eq!(search(f32::NAN, &mut room(0.06, 0.0)), None);
/// assert_eq!(search(6.6, &mut |_| None), None);
/// ```
pub fn search(to: f32, at: &mut dyn FnMut(f32) -> Option<Reading>) -> Option<Found> {
    if to == 0.0 || !to.is_finite() {
        return None;
    }
    let up = to > 0.0;
    let fine = |r: &Reading| {
        if up {
            r.read >= READ || r.burnt > BURNT
        } else {
            r.burnt <= BURNT || r.read < READ
        }
    };
    let found = |ev, r: &Reading| {
        Some(Found {
            ev,
            read: r.read >= READ && (up || r.burnt <= BURNT),
        })
    };
    let now = at(0.0)?;
    if fine(&now) {
        return found(0.0, &now);
    }
    let ev = |k: u32| k as f32 / STEPS * to.signum();
    let (mut lo, mut hi) = (0, ((to.abs() + MORE) * STEPS).ceil() as u32);
    let mut best = at(ev(hi))?;
    if !fine(&best) {
        // black stays black, and what still burns is no matter of exposure
        return Some(Found {
            ev: 0.0,
            read: false,
        });
    }
    let mut under = now;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        let r = at(ev(mid))?;
        if fine(&r) {
            (hi, best) = (mid, r);
        } else {
            (lo, under) = (mid, r);
        }
    }
    let over = if up {
        best.burnt > BURNT
    } else {
        best.read < READ
    };
    if over {
        found(ev(lo), &under)
    } else {
        found(ev(hi), &best)
    }
}

/// What the camera makes of a scene whose light does not fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Auto {
    /// The pictures can be read as they are.
    Fine,
    /// Stops it opens, or closes: the scene sets none itself.
    Ev(f32),
    /// The light of the film changes by more than a stop, or some of it has none: no single exposure fits.
    Differs,
    /// No exposure helps.
    No,
    /// The scene sets its exposure itself, and the pictures can't be read at it.
    Own,
}

impl Auto {
    /// One answer for the frames measured.
    ///
    /// ```
    /// use kiln_mcp::expose::{Auto, Found};
    /// let of = |v: &[(f32, bool)]| Auto::of(&v.iter().map(|x| Found { ev: x.0, read: x.1 }).collect::<Vec<_>>());
    /// assert_eq!([of(&[(0.0, true); 3]), of(&[(3.0, true), (2.5, true)])], [Auto::Fine, Auto::Ev(2.5)]);
    /// assert_eq!([of(&[(4.0, true), (0.0, true)]), of(&[(0.0, false)])], [Auto::Differs, Auto::No]);
    /// ```
    pub fn of(found: &[Found]) -> Auto {
        let evs: Vec<Option<f32>> = found.iter().map(|x| Some(x.ev)).collect();
        let least = found.iter().map(|x| x.ev);
        let least = least.min_by(|a, b| a.abs().total_cmp(&b.abs()));
        match (least, spread(&evs)) {
            (Some(ev), Some(d)) if d <= 1.0 => match ev {
                0.0 if found.iter().all(|x| x.read || x.ev != 0.0) => Auto::Fine,
                0.0 => Auto::No,
                _ => Auto::Ev(ev),
            },
            _ => Auto::Differs,
        }
    }

    /// The reply line, empty when there is nothing to say.
    ///
    /// ```
    /// use kiln_mcp::expose::Auto;
    /// assert_eq!(Auto::Ev(2.5).line(), "\nexposure 2.5 set by the camera, the scene sets none: edit `render exposure=2.5` keeps it, exposure=0 stops it, fix=light-level fits the lamps instead");
    /// assert_eq!(Auto::Fine.line(), "");
    /// ```
    pub fn line(&self) -> String {
        let t = match self {
            Auto::Fine => return String::new(),
            Auto::Ev(ev) => format!("exposure {ev} set by the camera, the scene sets none: edit `render exposure={ev}` keeps it, exposure=0 stops it, fix=light-level fits the lamps instead"),
            Auto::Differs => "no exposure set by the camera: the light changes by more than a stop over the film; edit `render exposure=N`, or fix=light-level".into(),
            Auto::No => "too dark or too bright, and no exposure helps: edit fix=light-level".into(),
            Auto::Own => "hard to read at the scene's own exposure: edit fix=light-level".into(),
        };
        format!("\n{t}")
    }
}

/// What was measured in this session, by scene text and camera, and whether a reply has named a fault of the light.
#[derive(Default)]
pub struct Known {
    of: Vec<(u64, Auto)>,
    told: bool,
}

/// A measurement for the render thread. Every copy shares what is known.
#[derive(Clone)]
pub struct Probe {
    /// Scene text and camera.
    pub key: u64,
    /// Stops the light is about off; `None`: the scene has an exposure of its own, which is only read.
    pub to: Option<f32>,
    /// Frames that stand for the film, and where to look in them.
    pub at: Vec<(i32, Spots)>,
    pub req: crate::backend::FrameReq,
    pub known: Arc<Mutex<Known>>,
}

impl Probe {
    /// The answer, if it was measured.
    pub fn known(&self) -> Option<Auto> {
        let k = self.known.lock().unwrap_or_else(|e| e.into_inner());
        k.of.iter().find(|x| x.0 == self.key).map(|x| x.1)
    }

    pub(crate) fn keep(&self, a: Auto) {
        let mut k = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if k.of.len() > 63 {
            k.of.remove(0);
        }
        k.of.push((self.key, a));
    }

    /// Measures `s` unless that was done. `shot` takes a small picture at a frame; when one is missing nothing is known.
    pub fn run(&self, s: &Scene, shot: &mut dyn FnMut(&Scene, i32) -> Option<Image>) {
        if self.known().is_some() {
            return;
        }
        let (mut s, own) = (s.clone(), s.render.exposure);
        let mut found = vec![];
        for (f, spots) in &self.at {
            let mut at = |ev: f32| {
                s.render.exposure = ev;
                shot(&s, *f).map(|i| spots.read(&i))
            };
            let one = match self.to {
                Some(to) => search(to, &mut at),
                None => at(own).map(|r| Found {
                    ev: 0.0,
                    read: r.fine(),
                }),
            };
            let Some(one) = one else { return };
            found.push(one);
        }
        self.keep(match Auto::of(&found) {
            Auto::No if self.to.is_none() => Auto::Own,
            a => a,
        });
    }

    /// Puts the measured exposure into the scene that is rendered, and says so. Faults of the light are said once.
    pub fn apply(&self, s: &mut Arc<Scene>) -> String {
        let Some(a) = self.known() else {
            return String::new();
        };
        if let Auto::Ev(ev) = a {
            Arc::make_mut(s).render.exposure = ev;
            return a.line();
        }
        let mut k = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if a == Auto::Fine || std::mem::replace(&mut k.told, true) {
            return String::new();
        }
        a.line()
    }
}

/// Frames that stand for the whole film: its start, middle and end, and the middle of every shot.
pub fn moments(s: &Scene, moves: bool) -> Vec<i32> {
    let t = &s.timeline;
    if t.end <= t.start || !(moves || !t.shots.is_empty()) {
        return vec![t.start];
    }
    let mut at = vec![t.start, (t.start + t.end) / 2, t.end];
    at.extend(t.shots.iter().take(8).map(|x| (x.start + x.end) / 2));
    at.sort();
    at.dedup();
    at
}

/// Difference between the highest and the lowest; `None` when one is missing.
pub fn spread(v: &[Option<f32>]) -> Option<f32> {
    let v: Vec<f32> = v.iter().copied().collect::<Option<_>>()?;
    let of = |f: fn(f32, f32) -> f32| v.iter().copied().reduce(f);
    Some(of(f32::max)? - of(f32::min)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_is_measured_at_three_frames_or_more() {
        let s = |t: &str| kiln_lang::parse(&format!("kiln 1\nscene s\n{t}\n")).unwrap();
        let s = s("timeline fps=24 frames=1..97");
        assert_eq!(moments(&s, false), [1]);
        assert_eq!(moments(&s, true), [1, 49, 97]);
        assert_eq!(spread(&[Some(1.0), Some(-0.5)]), Some(1.5));
        assert_eq!(spread(&[Some(1.0), None]), None);
    }
}
