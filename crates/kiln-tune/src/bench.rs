//! What the search asks of whoever draws. Frames and their speed are always those of the finished film.
use crate::knobs::Set;
use crate::places::Rect;
use crate::people::{lost_in, Waves};
use crate::see::{Picture, View};
use crate::stretch::Row;

/// The finished film.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Film {
    pub frames: [i32; 2],
    pub fps: f64,
    pub size: [u32; 2],
}

/// What a drawing took, seconds. `wall` holds the other two; without a clock on the card `trace` is `wall`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Secs {
    pub wall: f64,
    pub trace: f64,
    pub denoise: f64,
}

#[derive(Clone, Debug)]
pub enum Ask<'a> {
    /// One row per frame, in the order of the film: [`Got::Rows`].
    Rows,
    /// A small quick picture of a frame: [`Got::Scout`].
    Scout(i32),
    /// Trace and keep it; an empty `area` is the whole picture: [`Got::Sum`].
    Trace { frame: i32, set: Set, seed: u32, area: &'a [Rect] },
    /// The whole picture `ground`, with the sums `add` in the pieces they have (together with the ground's own samples there or
    /// instead of them), denoised, with the grade of the film, as people will see it: a grade made later may show more of the
    /// noise. `crop` cut out of it, or all of it when empty: [`Got::Pics`].
    Finish { frame: i32, ground: usize, add: &'a [usize], with_ground: bool, crop: &'a [Rect] },
    /// Of a kept whole picture, for each square of [`crate::places::unit`] px: [`Got::Map`].
    Map { frame: i32, sum: usize },
    /// The film's own frame at this setting, kept for the film and as a sum: [`Got::Sum`].
    Film { frame: i32, set: Set },
    /// Drop all sums: [`Got::Done`].
    Forget,
}

#[derive(Clone, Debug)]
pub enum Got {
    Rows(Vec<Row>),
    /// How noisy it is; `None` = black nearly everywhere.
    Scout(Option<f32>),
    Sum(usize, Secs),
    Pics(Vec<Picture>, Secs),
    /// Fine contrast of the denoiser's helper pictures, which have next to no noise; the way of the fastest thing.
    Map { fine: Vec<f32>, way: Vec<f32> },
    Done,
}

/// Samples of one side at one frame, before they are finished.
#[derive(Clone, Copy, Debug)]
pub struct Shot<'a> {
    pub frame: i32,
    pub ground: usize,
    pub add: &'a [usize],
    pub with_ground: bool,
}

pub trait Bench {
    fn film(&self) -> Film;

    /// The kind of card and program, for the notebook, in one word.
    fn kind(&self) -> String;

    fn ask(&mut self, a: &Ask) -> Result<Got, String>;

    /// What is tested now, for whoever waits: `stretch 2 of 3`.
    fn says(&mut self, _what: &str) {}

    /// A side, finished and ready to be compared.
    fn view(&mut self, s: Shot, area: &[Rect]) -> Result<(View, Secs), String> {
        let long = self.long();
        match self.ask(&Ask::Finish { frame: s.frame, ground: s.ground, add: s.add, with_ground: s.with_ground, crop: area })? {
            Got::Pics(p, t) if p.len() == area.len() => Ok((View::of(&p, long), t)),
            o => Err(odd(&o)),
        }
    }

    /// The longer side of the film, px.
    fn long(&self) -> usize {
        let [w, h] = self.film().size;
        w.max(h) as usize
    }

    /// Where few samples lose most: how much two whole pictures that differ by nothing but their noise are apart for people, for
    /// each square of [`crate::places::unit`] px. And what finishing one took.
    fn noise(&mut self, frame: i32, sums: [usize; 2]) -> Result<(Vec<f32>, Secs), String> {
        let (unit, long) = (crate::places::unit(self.film().size) as usize, self.long());
        let mut whole = |sum| match self.ask(&Ask::Finish { frame, ground: sum, add: &[], with_ground: true, crop: &[] })? {
            Got::Pics(mut p, t) if p.len() == 1 => Ok((p.remove(0), t)),
            o => Err(odd(&o)),
        };
        let ((a, s), (b, t)) = (whole(sums[0])?, whole(sums[1])?);
        let [a, b] = [a, b].map(|p| Waves::of(&p.rgb, p.width, long));
        Ok((lost_in(&a, &b, unit).into_iter().map(|v| v as f32).collect(), if s.wall < t.wall { s } else { t }))
    }
}

pub(crate) fn odd(g: &Got) -> String {
    let what = match g {
        Got::Rows(_) => "rows",
        Got::Scout(_) => "a scout",
        Got::Sum(..) => "a sum",
        Got::Pics(p, _) => return format!("the renderer gave {} pictures, not as many as asked for", p.len()),
        Got::Map { .. } => "a map",
        Got::Done => "nothing",
    };
    format!("the renderer gave {what}, not what was asked for")
}
