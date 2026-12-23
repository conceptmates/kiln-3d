//! Script playback against a [`Viewer`]: one call to [`Runner::tick`] per rendered frame.

use crate::script::{CamSel, Line, Step};
use crate::viewer::{edit_file, ViewError, Viewer};
use kiln_render::Mode;
use std::time::{Duration, Instant};

/// How long an `edit` step waits for the live reload.
pub const RELOAD_TIMEOUT: Duration = Duration::from_secs(5);

/// What the front end does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tick {
    /// Render a frame; dump it as `<name>.png` when a name is given.
    Render(Option<String>),
    /// Nothing to render until this time (`None`: poll the file again soon).
    Wait(Option<Instant>),
    /// Present a frame, then grab the screen into this file (headless: save the frame there).
    Capture(String),
    /// The script ended.
    Done,
}

#[derive(Clone, Copy, Debug)]
enum Sub {
    Fresh,
    Spin { left: u32, per: f64 },
    Play { left: u32 },
    Wait(Instant),
    Reload { edits: u64, deadline: Instant },
}

/// Plays a parsed script.
#[derive(Clone, Debug)]
pub struct Runner {
    lines: Vec<Line>,
    i: usize,
    sub: Sub,
}

impl Runner {
    /// A runner at the first step.
    ///
    /// ```
    /// let r = kiln_viewer::Runner::new(kiln_viewer::script::parse("frame 3").unwrap());
    /// assert!(!r.done());
    /// ```
    pub fn new(lines: Vec<Line>) -> Runner {
        Runner {
            lines,
            i: 0,
            sub: Sub::Fresh,
        }
    }

    /// Every step ran.
    ///
    /// ```
    /// assert!(kiln_viewer::Runner::new(vec![]).done());
    /// ```
    pub fn done(&self) -> bool {
        self.i >= self.lines.len()
    }

    /// When the runner next needs a frame: `None` = now (or soon, while an edit waits for its reload).
    ///
    /// ```
    /// assert_eq!(kiln_viewer::Runner::new(vec![]).wake_at(), None);
    /// ```
    pub fn wake_at(&self) -> Option<Instant> {
        match self.sub {
            Sub::Wait(t) => Some(t),
            _ => None,
        }
    }

    /// An `edit` step waits for its live reload.
    ///
    /// ```
    /// assert!(!kiln_viewer::Runner::new(vec![]).waiting_reload());
    /// ```
    pub fn waiting_reload(&self) -> bool {
        matches!(self.sub, Sub::Reload { .. })
    }

    /// The step running now (`None` when done).
    ///
    /// ```
    /// let r = kiln_viewer::Runner::new(kiln_viewer::script::parse("zoom 2").unwrap());
    /// assert_eq!(r.current().map(|s| s.name()), Some("zoom"));
    /// ```
    pub fn current(&self) -> Option<&Step> {
        self.lines.get(self.i).map(|l| &l.step)
    }

    fn next(&mut self) {
        self.i += 1;
        self.sub = Sub::Fresh;
    }

    fn finish(&mut self, tag: String) -> Result<Tick, ViewError> {
        self.next();
        Ok(Tick::Render(Some(tag)))
    }

    /// Advance the script by one frame's worth of work on `v`.
    pub fn tick(&mut self, v: &mut Viewer) -> Result<Tick, ViewError> {
        loop {
            let Some(l) = self.lines.get(self.i) else {
                return Ok(Tick::Done);
            };
            let (line, step) = (l.line, l.step.clone());
            let tag = format!("{line:02}_{}", step.name());
            let now = Instant::now();
            let at = |e: ViewError| {
                ViewError::new(&e.code, format!("script line {line}: {}", e.message))
            };
            match self.sub {
                Sub::Fresh => {}
                Sub::Spin { left, per } => {
                    v.rotate(per, 0.0);
                    if left <= 1 {
                        return self.finish(tag);
                    }
                    self.sub = Sub::Spin {
                        left: left - 1,
                        per,
                    };
                    return Ok(Tick::Render(None));
                }
                Sub::Play { left } => {
                    v.advance();
                    if left <= 1 {
                        return self.finish(tag);
                    }
                    self.sub = Sub::Play { left: left - 1 };
                    return Ok(Tick::Render(None));
                }
                Sub::Wait(t) => {
                    if now >= t {
                        self.next();
                        continue;
                    }
                    return Ok(Tick::Wait(Some(t)));
                }
                Sub::Reload { edits, deadline } => {
                    if v.edits() > edits {
                        return self.finish(tag);
                    }
                    if now > deadline {
                        return Err(ViewError::new(
                            "E_RELOAD",
                            format!("script line {line}: no live reload within 5 s"),
                        ));
                    }
                    return Ok(Tick::Wait(None));
                }
            }
            match step {
                Step::Size(w, h) => {
                    v.set_size(w, h);
                    self.next();
                }
                Step::Orbit { yaw, pitch } => {
                    v.rotate(yaw.to_radians(), pitch.to_radians());
                    return self.finish(tag);
                }
                Step::Spin { yaw, frames } => {
                    self.sub = Sub::Spin {
                        left: frames,
                        per: yaw.to_radians() / f64::from(frames.max(1)),
                    };
                }
                Step::Pan { dx, dy } => {
                    v.pan(dx, dy);
                    return self.finish(tag);
                }
                Step::Zoom(f) => {
                    v.zoom(1.0 / f);
                    return self.finish(tag);
                }
                Step::Frame(f) => {
                    v.set_frame(f);
                    return self.finish(tag);
                }
                Step::Step(n) => {
                    v.step(n);
                    return self.finish(tag);
                }
                Step::Play(n) => self.sub = Sub::Play { left: n },
                Step::Cam(c) => {
                    match c {
                        CamSel::Scene => v.set_viewer_cam(false),
                        CamSel::Viewer => v.set_viewer_cam(true),
                        CamSel::Home => v.home(),
                    }
                    return self.finish(tag);
                }
                Step::Mode(m) => {
                    match m {
                        None => v.set_mode(Mode::Fast, None),
                        Some(spp) => v.set_mode(Mode::Pt, Some(spp)),
                    }
                    return self.finish(tag);
                }
                Step::Edit { old, new } => {
                    let edits = v.edits();
                    edit_file(v.path(), &old, &new).map_err(at)?;
                    self.sub = Sub::Reload {
                        edits,
                        deadline: now + RELOAD_TIMEOUT,
                    };
                    return Ok(Tick::Wait(None));
                }
                Step::Click(p) => {
                    let hit = v.click(p).map_err(at)?;
                    println!("selected: {}", hit.as_deref().unwrap_or("nothing"));
                    return self.finish(tag);
                }
                Step::Select(n) => {
                    v.select(&n).map_err(at)?;
                    return self.finish(tag);
                }
                Step::Tool(t) => {
                    v.set_tool(t);
                    self.next();
                }
                Step::Nudge(t, by) => {
                    v.nudge(t, by).map_err(at)?;
                    return self.finish(tag);
                }
                Step::Drag { from, to, up } => {
                    if !v.grab(from).map_err(at)? {
                        return Err(at(ViewError::new(
                            "E_SELECT",
                            "the selected object is not at that pixel",
                        )));
                    }
                    v.drag_to(to, up).map_err(at)?;
                    v.release(true).map_err(at)?;
                    return self.finish(tag);
                }
                Step::Set(label, to) => {
                    v.slide(&label, to).map_err(at)?;
                    v.slid(true).map_err(at)?;
                    return self.finish(tag);
                }
                Step::Key => {
                    v.key().map_err(at)?;
                    return self.finish(tag);
                }
                Step::Undo(again) => {
                    v.undo(again).map_err(at)?;
                    return self.finish(tag);
                }
                Step::Wait(ms) => self.sub = Sub::Wait(now + Duration::from_millis(ms)),
                Step::Shot(name) => {
                    self.next();
                    return Ok(Tick::Render(Some(name.unwrap_or(tag))));
                }
                Step::Capture(file) => {
                    self.next();
                    return Ok(Tick::Capture(file));
                }
            }
        }
    }
}
