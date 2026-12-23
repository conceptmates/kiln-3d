//! What is drawn over the picture: the HUD's lines, the selection's box, its sliders, and the time bar with its keys.

use crate::hud;
use crate::sliders::{Panel, Slider};

/// Everything over one picture; empty parts are not drawn.
#[derive(Clone, Debug, Default)]
pub struct Over {
    pub lines: Vec<String>,
    /// The selection's box, in parts of the picture.
    pub marks: Vec<[[f64; 2]; 2]>,
    pub rows: Vec<Slider>,
    /// The place in time and the selection's keys, 0..1 of the timeline.
    pub bar: Option<(f64, Vec<f64>)>,
}

impl Over {
    /// Nothing to draw.
    ///
    /// ```
    /// assert!(kiln_viewer::over::Over::default().is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.marks.is_empty() && self.rows.is_empty() && self.bar.is_none()
    }

    /// Draw it on `w` x `h` pixels.
    pub fn draw(&self, px: &mut [u32], w: usize, h: usize) {
        let scale = hud::scale_for(h);
        hud::lines(px, w, h, scale, &self.marks, hud::PICKED);
        hud::panel(px, w, h, scale, &self.lines);
        Panel::new(w, h).draw(px, w, h, &self.rows);
        if let Some((at, keys)) = &self.bar {
            hud::scrub_bar(px, w, h, scale, *at);
            let (tall, wide) = (hud::bar_height(scale), 2 * scale);
            for k in keys {
                let x = (k.clamp(0.0, 1.0) * w as f64) as usize;
                let x = x.min(w.saturating_sub(wide));
                hud::fill(px, w, h, x, h.saturating_sub(tall), wide, tall, 0xf0f0f0);
            }
        }
    }
}
