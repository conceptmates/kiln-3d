//! What each output frame shows: the visible strips bottom to top, with their source frame,
//! opacity and transition state. Pure and CPU-cheap (a few numbers per strip); the pixels are
//! composited on the GPU ([`crate::gpu`]).
use kiln_ir::seq::*;

/// Wipe mask along an axis: a pixel shows when `lo <= u < hi`, `u` in 0..1 along the wipe
/// direction (Right: x/W, Left: 1 - x/W, Down: y/H, Up: 1 - y/H).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wipe {
    pub dir: WipeDir,
    pub lo: f32,
    pub hi: f32,
}

/// One visible strip on one frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// Index into `Sequence::strips`.
    pub strip: usize,
    /// Source frame (0 = the source's first frame).
    pub src: f64,
    /// Source frames per timeline frame here (0 = held, below 0 = backwards): scales the motion blur.
    pub rate: f64,
    /// Opacity × crossfades, 0..1.
    pub alpha: f32,
    /// Colour multiplier for fades to/from black, 0..1.
    pub black: f32,
    pub wipe: Option<Wipe>,
}

/// Progress 0..1 of a head transition at frame `f` (0 on the strip's first frame, 1 after
/// `n` frames).
///
/// ```
/// assert_eq!(kiln_seq::timeline::ramp_in(10, 10, 4), 0.0);
/// assert_eq!(kiln_seq::timeline::ramp_in(12, 10, 4), 0.5);
/// assert_eq!(kiln_seq::timeline::ramp_in(20, 10, 4), 1.0);
/// ```
pub fn ramp_in(f: i32, start: i32, n: u32) -> f32 {
    if n == 0 {
        return 1.0;
    }
    ((f - start) as f32 / n as f32).clamp(0.0, 1.0)
}

/// Progress 1..0 of a tail transition (0 on the strip's last frame).
pub fn ramp_out(f: i32, end: i32, n: u32) -> f32 {
    ramp_in(end, f, n)
}

fn apply(t: Transition, k: f32, head: bool, l: &mut Layer) {
    if t.is_cut() {
        return;
    }
    match t.kind {
        TransKind::Cut => {}
        TransKind::Cross => l.alpha *= k,
        TransKind::Black => l.black *= k,
        TransKind::Wipe(_) if k >= 1.0 => {}
        TransKind::Wipe(dir) => {
            let w = l.wipe.get_or_insert(Wipe {
                dir,
                lo: 0.0,
                hi: 1.0,
            });
            // a head wipe reveals [0, k); a tail wipe keeps [1 - k, 1]
            if head {
                w.hi = w.hi.min(k);
            } else {
                w.lo = w.lo.max(1.0 - k);
            }
            w.dir = dir;
        }
    }
}

/// Layers visible on frame `f`, channel order (bottom first). Fully transparent strips are
/// dropped.
///
/// ```
/// use kiln_ir::seq::*;
/// let mut q = Sequence::default();
/// q.strips.push(Strip::new("a", StripKind::Color { color: [1.0; 4] }, [1, 10]));
/// assert_eq!(kiln_seq::timeline::layers(&q, 5).len(), 1);
/// assert!(kiln_seq::timeline::layers(&q, 11).is_empty());
/// ```
pub fn layers(q: &Sequence, f: i32) -> Vec<Layer> {
    let mut idx: Vec<usize> = (0..q.strips.len())
        .filter(|i| q.strips[*i].covers(f))
        .collect();
    idx.sort_by_key(|i| q.strips[*i].ch);
    idx.into_iter()
        .filter_map(|i| {
            let s = &q.strips[i];
            let mut l = Layer {
                strip: i,
                src: s.source_frame(f),
                rate: s.clock().rate(f as f64),
                alpha: s.opacity.at(f as f64).clamp(0.0, 1.0),
                black: 1.0,
                wipe: None,
            };
            apply(s.tin, ramp_in(f, s.frames[0], s.tin.frames), true, &mut l);
            apply(
                s.tout,
                ramp_out(f, s.frames[1], s.tout.frames),
                false,
                &mut l,
            );
            let hidden = l.alpha <= 0.0 || l.wipe.is_some_and(|w| w.lo >= w.hi);
            (!hidden).then_some(l)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn color(name: &str, frames: [i32; 2], ch: u32) -> Strip {
        let mut s = Strip::new(
            name,
            StripKind::Color {
                color: [1.0, 0.0, 0.0, 1.0],
            },
            frames,
        );
        s.ch = ch;
        s
    }

    #[test]
    fn order_and_coverage() {
        let mut q = Sequence::default();
        q.strips.push(color("top", [5, 20], 3));
        q.strips.push(color("bottom", [1, 30], 1));
        q.strips.push(color("mid", [10, 12], 2));
        let names = |f| {
            layers(&q, f)
                .iter()
                .map(|l| q.strips[l.strip].name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(1), ["bottom"]);
        assert_eq!(names(11), ["bottom", "mid", "top"]);
        assert_eq!(names(20), ["bottom", "top"]);
        assert_eq!(names(21), ["bottom"]);
        assert!(names(31).is_empty());
    }

    #[test]
    fn source_frames_trim_speed() {
        let mut s = color("m", [10, 30], 1);
        s.trim = 4;
        s.speed = 0.5;
        let mut q = Sequence::default();
        q.strips.push(s);
        assert_eq!(layers(&q, 10)[0].src, 4.0);
        assert_eq!(layers(&q, 13)[0].src, 5.5);
        assert_eq!(layers(&q, 30)[0].src, 14.0);
    }

    #[test]
    fn crossfade_and_fade() {
        let mut q = Sequence::default();
        let a = color("a", [1, 60], 1);
        let mut b = color("b", [51, 100], 2);
        b.tin = Transition::new(TransKind::Cross, 10);
        b.tout = Transition::new(TransKind::Cross, 10);
        q.strips.extend([a, b]);
        // frame 51: b invisible (dropped); 56: half; 61: full
        assert_eq!(layers(&q, 51).len(), 1);
        assert_eq!(layers(&q, 56)[1].alpha, 0.5);
        assert_eq!(layers(&q, 61)[0].alpha, 1.0);
        assert_eq!(layers(&q, 95)[0].alpha, 0.5);
        assert!(layers(&q, 100).is_empty());
    }

    #[test]
    fn black_and_opacity_keys() {
        let mut s = color("a", [0, 19], 1);
        s.tin = Transition::new(TransKind::Black, 4);
        s.tout = Transition::new(TransKind::Black, 4);
        s.opacity = Keyed::Keys(vec![(0, 0.5), (10, 1.0)]);
        let mut q = Sequence::default();
        q.strips.push(s);
        let l = &layers(&q, 0)[0];
        assert_eq!((l.black, l.alpha), (0.0, 0.5));
        let l = &layers(&q, 2)[0];
        assert_eq!((l.black, l.alpha), (0.5, 0.6));
        assert_eq!(layers(&q, 10)[0].black, 1.0);
        assert_eq!(layers(&q, 17)[0].black, 0.5);
        assert_eq!(layers(&q, 19)[0].black, 0.0);
    }

    #[test]
    fn wipes() {
        let mut s = color("a", [0, 19], 1);
        s.tin = Transition::new(TransKind::Wipe(WipeDir::Right), 4);
        s.tout = Transition::new(TransKind::Wipe(WipeDir::Up), 4);
        let mut q = Sequence::default();
        q.strips.push(s);
        assert!(layers(&q, 0).is_empty(), "nothing revealed yet");
        let w = layers(&q, 1)[0].wipe.unwrap();
        assert_eq!((w.dir, w.lo, w.hi), (WipeDir::Right, 0.0, 0.25));
        assert_eq!(layers(&q, 10)[0].wipe, None);
        let w = layers(&q, 17)[0].wipe.unwrap();
        assert_eq!((w.dir, w.lo, w.hi), (WipeDir::Up, 0.5, 1.0));
        assert!(layers(&q, 19).is_empty(), "fully wiped out");
    }
}
