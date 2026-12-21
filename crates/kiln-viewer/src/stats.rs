//! Frame-time statistics: quantiles over all frames and a rolling window (the HUD timer).

use std::collections::VecDeque;

/// The `q` quantile (0..=1, nearest rank) of `v`; 0 when empty.
///
/// ```
/// assert_eq!(kiln_viewer::stats::quantile(&[3.0, 1.0, 2.0], 0.5), 2.0);
/// assert_eq!(kiln_viewer::stats::quantile(&[], 0.5), 0.0);
/// ```
pub fn quantile(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let i = ((s.len() - 1) as f64 * q.clamp(0.0, 1.0)).round() as usize;
    s[i]
}

/// The last `cap` samples.
#[derive(Clone, Debug)]
pub struct Rolling {
    buf: VecDeque<f64>,
    cap: usize,
}

impl Rolling {
    /// Keep the last `cap` samples.
    ///
    /// ```
    /// let mut r = kiln_viewer::stats::Rolling::new(2);
    /// r.push(1.0);
    /// r.push(5.0);
    /// r.push(3.0);
    /// assert_eq!((r.median(), r.len()), (5.0, 2));
    /// ```
    pub fn new(cap: usize) -> Rolling {
        Rolling {
            buf: VecDeque::with_capacity(cap.max(1)),
            cap: cap.max(1),
        }
    }

    /// Add a sample, dropping the oldest when full.
    ///
    /// ```
    /// let mut r = kiln_viewer::stats::Rolling::new(1);
    /// r.push(2.0);
    /// assert_eq!(r.median(), 2.0);
    /// ```
    pub fn push(&mut self, v: f64) {
        if self.buf.len() == self.cap {
            self.buf.pop_front();
        }
        self.buf.push_back(v);
    }

    /// Median of the window (0 when empty).
    ///
    /// ```
    /// assert_eq!(kiln_viewer::stats::Rolling::new(3).median(), 0.0);
    /// ```
    pub fn median(&self) -> f64 {
        let v: Vec<f64> = self.buf.iter().copied().collect();
        quantile(&v, 0.5)
    }

    /// Samples held.
    ///
    /// ```
    /// assert_eq!(kiln_viewer::stats::Rolling::new(3).len(), 0);
    /// ```
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// No samples yet.
    ///
    /// ```
    /// assert!(kiln_viewer::stats::Rolling::new(4).is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

/// Per-frame timings of one presented frame, in ms.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameTimes {
    pub update: f64,
    pub render: f64,
    pub readback: f64,
    /// RGBA -> 0RGB conversion and HUD drawing.
    pub blit: f64,
    pub present: f64,
    /// Wall time from the start of the frame to the end of present.
    pub total: f64,
}

/// All frame timings of a run.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub frames: Vec<FrameTimes>,
    /// `save->pixels` ms of each live edit.
    pub edits: Vec<f64>,
    /// `apply` ms of each live edit.
    pub applies: Vec<f64>,
}

impl Summary {
    /// One line: frame count, total median / p95, and component medians.
    ///
    /// ```
    /// let mut s = kiln_viewer::stats::Summary::default();
    /// s.frames.push(kiln_viewer::stats::FrameTimes { total: 10.0, ..Default::default() });
    /// assert!(s.line().starts_with("frames=1 total_med=10.00"));
    /// ```
    pub fn line(&self) -> String {
        let col = |f: fn(&FrameTimes) -> f64| -> Vec<f64> { self.frames.iter().map(f).collect() };
        let total = col(|t| t.total);
        let mut s = format!(
            "frames={} total_med={:.2} total_p95={:.2} update_med={:.2} render_med={:.2} readback_med={:.2} \
             blit_med={:.2} present_med={:.2}",
            self.frames.len(),
            quantile(&total, 0.5),
            quantile(&total, 0.95),
            quantile(&col(|t| t.update), 0.5),
            quantile(&col(|t| t.render), 0.5),
            quantile(&col(|t| t.readback), 0.5),
            quantile(&col(|t| t.blit), 0.5),
            quantile(&col(|t| t.present), 0.5),
        );
        if !self.edits.is_empty() {
            s += &format!(
                " edits={} save_to_pixels_med={:.1} save_to_pixels_max={:.1} apply_med={:.2}",
                self.edits.len(),
                quantile(&self.edits, 0.5),
                quantile(&self.edits, 1.0),
                quantile(&self.applies, 0.5)
            );
        }
        s
    }
}
