//! The window: winit events, softbuffer present (CPU blit of the renderer's readback), HUD and scrub bar.

use crate::cli::Args;
use crate::hud;
use crate::run::{opened_line, save_png, screen_capture, Log};
use crate::runner::{Runner, Tick};
use crate::script::{self, Step};
use crate::stats::{FrameTimes, Rolling, Summary};
use crate::viewer::{ViewError, Viewer};
use kiln_render::{Frame, Mode};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

/// Radians of orbit per pixel of drag.
const ROT_PER_PX: f64 = 0.005;

/// Wakes the event loop from the file watcher thread.
#[derive(Clone, Copy, Debug)]
struct Wake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drag {
    None,
    Orbit,
    Pan,
    Scrub,
}

type Surface = softbuffer::Surface<Rc<Window>, Rc<Window>>;

struct App {
    v: Viewer,
    hud_in_png: bool,
    out: Option<PathBuf>,
    window: Option<Rc<Window>>,
    surface: Option<Surface>,
    ctx: Option<softbuffer::Context<Rc<Window>>>,
    last: Option<Frame>,
    mods: ModifiersState,
    cursor: Option<(f64, f64)>,
    drag: Drag,
    playing: Option<(Instant, i64)>,
    hud_on: bool,
    runner: Option<Runner>,
    exit_after: bool,
    frame_ms: Rolling,
    interval_ms: Rolling,
    last_present: Option<Instant>,
    summary: Summary,
    log: Log,
    error: Option<ViewError>,
    dirty: bool,
    shots: u32,
    rendered: u64,
    bench: bool,
}

fn win_err(e: impl std::fmt::Display) -> ViewError {
    ViewError::new("E_WINDOW", e.to_string())
}

fn nz(v: u32) -> NonZeroU32 {
    NonZeroU32::new(v.max(1)).unwrap_or(NonZeroU32::MIN)
}

/// Open the window and run until it closes (or the script / bench ends with `--exit` / `--bench`).
pub fn run(args: &Args) -> Result<Summary, ViewError> {
    let event_loop = EventLoop::<Wake>::with_user_event()
        .build()
        .map_err(win_err)?;
    let mut v = Viewer::open(&args.scene, &args.options())?;
    println!("{}", opened_line(&v));
    let proxy = event_loop.create_proxy();
    v.watch(Some(Box::new(move || {
        let _ = proxy.send_event(Wake);
    })));
    let runner = match (&args.script, args.bench) {
        (Some(p), _) => {
            let txt = std::fs::read_to_string(p)
                .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", p.display())))?;
            Some(Runner::new(
                script::parse(&txt).map_err(|e| ViewError::new("E_SCRIPT", e))?,
            ))
        }
        (None, Some(n)) => Some(Runner::new(
            script::parse(&format!("wait 500\nspin 360 {}\n", n.max(1)))
                .map_err(|e| ViewError::new("E_SCRIPT", e))?,
        )),
        (None, None) => None,
    };
    if let Some(o) = &args.out {
        std::fs::create_dir_all(o)
            .map_err(|e| ViewError::new("E_IO", format!("{}: {e}", o.display())))?;
    }
    let mut app = App {
        v,
        hud_in_png: args.hud,
        out: args.out.clone(),
        window: None,
        surface: None,
        ctx: None,
        last: None,
        mods: ModifiersState::empty(),
        cursor: None,
        drag: Drag::None,
        playing: None,
        hud_on: true,
        runner,
        exit_after: args.exit || args.bench.is_some(),
        frame_ms: Rolling::new(60),
        interval_ms: Rolling::new(60),
        last_present: None,
        summary: Summary::default(),
        log: Log::open(args.log.as_deref())?,
        error: None,
        dirty: true,
        shots: 0,
        rendered: 0,
        bench: args.bench.is_some(),
    };
    event_loop.run_app(&mut app).map_err(win_err)?;
    // Drop the surface before the window and the context (softbuffer holds handles to both).
    app.surface = None;
    app.ctx = None;
    app.window = None;
    match app.error {
        Some(e) => Err(e),
        None => Ok(app.summary),
    }
}

impl App {
    fn fail(&mut self, el: &ActiveEventLoop, e: ViewError) {
        eprintln!("{e}");
        self.error = Some(e);
        el.exit();
    }

    fn play_frame(&self, now: Instant) -> Option<i64> {
        let (t0, f0) = self.playing?;
        let tl = self.v.timeline();
        let n = (tl.end - tl.start + 1).max(1);
        let k = (now.duration_since(t0).as_secs_f64() * tl.fps).floor() as i64;
        Some(tl.start + (f0 - tl.start + k).rem_euclid(n))
    }

    fn next_play_tick(&self, now: Instant) -> Option<Instant> {
        let (t0, _) = self.playing?;
        let fps = self.v.timeline().fps.max(1e-3);
        let k = (now.duration_since(t0).as_secs_f64() * fps).floor() + 1.0;
        Some(t0 + Duration::from_secs_f64(k / fps))
    }

    fn toggle_play(&mut self) {
        self.playing = match self.playing {
            Some(_) => None,
            None => Some((Instant::now(), self.v.frame())),
        };
        self.dirty = true;
    }

    fn scrub(&mut self, x: f64) {
        let w = self.v.size().0 as usize;
        let tl = self.v.timeline();
        let f = tl.start as f64 + hud::bar_frac(x, w) * (tl.end - tl.start) as f64;
        self.playing = None;
        self.v.set_frame(f.round() as i64);
    }

    fn scale(&self) -> usize {
        hud::scale_for(self.v.size().1 as usize)
    }

    fn screenshot(&mut self) {
        let Some(f) = &self.last else { return };
        let dir = self.out.clone().unwrap_or_else(|| PathBuf::from("."));
        self.shots += 1;
        let p = dir.join(format!(
            "kiln-view-{:03}-f{}.png",
            self.shots,
            self.v.frame()
        ));
        match save_png(f, &p, &[]) {
            Ok(()) => println!("saved {}", p.display()),
            Err(e) => eprintln!("{e}"),
        }
    }

    fn key(&mut self, el: &ActiveEventLoop, key: Key) {
        let shift = self.mods.shift_key();
        let big = if shift { 10 } else { 1 };
        match key.as_ref() {
            Key::Named(NamedKey::Space) => self.toggle_play(),
            Key::Named(NamedKey::ArrowRight) => {
                self.playing = None;
                self.v.step(big);
            }
            Key::Named(NamedKey::ArrowLeft) => {
                self.playing = None;
                self.v.step(-big);
            }
            Key::Named(NamedKey::Home) => self.v.set_frame(self.v.timeline().start),
            Key::Named(NamedKey::End) => self.v.set_frame(self.v.timeline().end),
            Key::Named(NamedKey::Escape) => el.exit(),
            Key::Character(c) => match c.to_ascii_lowercase().as_str() {
                "c" => self.v.set_viewer_cam(!self.v.viewer_cam()),
                "f" => self.v.home(),
                "1" => self.v.set_mode(Mode::Fast, None),
                "2" => self.v.set_mode(Mode::Pt, None),
                "m" => {
                    let m = if self.v.mode() == Mode::Fast {
                        Mode::Pt
                    } else {
                        Mode::Fast
                    };
                    self.v.set_mode(m, None);
                }
                "h" => self.hud_on = !self.hud_on,
                "r" => match self.v.reload(true) {
                    Ok(Some(r)) => {
                        println!("{}", r.line());
                    }
                    Ok(None) => {}
                    Err(e) => self.fail(el, e),
                },
                "s" => self.screenshot(),
                "q" => el.exit(),
                _ => {}
            },
            _ => {}
        }
        self.dirty = true;
    }

    fn redraw(&mut self, el: &ActiveEventLoop) -> Result<(), ViewError> {
        let t0 = Instant::now();
        let mut dump = None;
        let mut capture = None;
        if let Some(r) = self.runner.as_mut() {
            match r.tick(&mut self.v)? {
                Tick::Render(d) => dump = d,
                Tick::Capture(f) => capture = Some(f),
                Tick::Wait(_) => {}
                Tick::Done => {
                    self.runner = None;
                    println!("script done");
                    if self.exit_after {
                        el.exit();
                        return Ok(());
                    }
                }
            }
        }
        if let Some(f) = self.play_frame(t0) {
            self.v.set_frame(f);
        }
        let render = if self.playing.is_some() {
            self.v.changed()
        } else {
            self.v.needs_render()
        } || self.last.is_none()
            || dump.is_some();
        let mut t = FrameTimes::default();
        if render {
            let f = self.v.render()?;
            t.update = f.timing.update_ms;
            t.render = f.timing.render_ms;
            t.readback = f.timing.readback_ms;
            self.last = Some(f);
        }
        let (Some(win), Some(surface), Some(f)) = (&self.window, self.surface.as_mut(), &self.last)
        else {
            return Ok(());
        };
        let size = win.inner_size();
        let (sw, sh) = (size.width.max(1) as usize, size.height.max(1) as usize);
        let tb = Instant::now();
        let mut buf = surface.buffer_mut().map_err(win_err)?;
        if buf.len() != sw * sh {
            // The surface is resized on the next Resized event; skip this present.
            return Ok(());
        }
        hud::blit_rgba(
            &f.rgba,
            f.width as usize,
            f.height as usize,
            &mut buf,
            sw,
            sh,
        );
        let scale = hud::scale_for(sh);
        if self.hud_on {
            let fps = if self.interval_ms.is_empty() {
                0.0
            } else {
                1e3 / self.interval_ms.median().max(1e-3)
            };
            let lines = self
                .v
                .hud(self.frame_ms.median(), fps, self.playing.is_some());
            hud::panel(&mut buf, sw, sh, scale, &lines);
            let tl = self.v.timeline();
            let span = (tl.end - tl.start).max(1) as f64;
            hud::scrub_bar(
                &mut buf,
                sw,
                sh,
                scale,
                (self.v.frame() - tl.start) as f64 / span,
            );
        }
        t.blit = tb.elapsed().as_secs_f64() * 1e3;
        // Keep what goes on screen when a capture follows (fallback if the OS grab is refused).
        let presented = capture.as_ref().map(|_| (buf.to_vec(), sw, sh));
        let tp = Instant::now();
        buf.present().map_err(win_err)?;
        let now = Instant::now();
        t.present = now.duration_since(tp).as_secs_f64() * 1e3;
        t.total = now.duration_since(t0).as_secs_f64() * 1e3;
        // `--bench` statistics cover the orbit frames only (not the warm-up / settle frames before them).
        let counted = render
            && (!self.bench
                || matches!(
                    self.runner.as_ref().and_then(|r| r.current()),
                    Some(Step::Spin { .. })
                )
                || dump.is_some());
        if counted {
            if let Some(lp) = self.last_present {
                self.interval_ms
                    .push(now.duration_since(lp).as_secs_f64() * 1e3);
            }
            self.last_present = Some(now);
            self.frame_ms.push(t.total);
            self.summary.frames.push(t);
            self.log.frame(self.rendered, self.v.frame(), &t);
            self.rendered += 1;
        }
        if let Some(e) = self.v.shown() {
            println!("{}", e.line());
            self.summary.edits.extend(e.save_to_pixels_ms);
            self.summary.applies.push(e.apply_ms);
            self.log.edit(&e);
        }
        if let (Some(name), Some(dir), Some(f)) = (dump, &self.out, &self.last) {
            let p = dir.join(format!("{name}.png"));
            let lines = if self.hud_in_png {
                self.v.hud(self.frame_ms.median(), 0.0, false)
            } else {
                vec![]
            };
            save_png(f, &p, &lines)?;
            println!("{} frame={} {:.1} ms", p.display(), self.v.frame(), t.total);
        }
        if let Some(file) = capture {
            let p = self.out.clone().unwrap_or_default().join(&file);
            match screen_capture(&p) {
                Ok(how) => println!("captured {} ({how})", p.display()),
                Err(e) => {
                    // e.g. macOS without Screen Recording permission for this session: save the presented
                    // framebuffer (window contents incl. HUD, no title bar) under a different name.
                    let stem = file.trim_end_matches(".png");
                    let fb = self
                        .out
                        .clone()
                        .unwrap_or_default()
                        .join(format!("{stem}_framebuffer.png"));
                    if let Some((px, w, h)) = presented {
                        let png = kiln_render::encode_png(w as u32, h as u32, &hud::to_rgba(&px))?;
                        std::fs::write(&fb, png).map_err(|e| {
                            ViewError::new("E_IO", format!("{}: {e}", fb.display()))
                        })?;
                    }
                    println!("{e}; saved the presented framebuffer to {}", fb.display());
                }
            }
        }
        self.dirty = false;
        Ok(())
    }
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (w, h) = self.v.size();
        let title = format!(
            "kiln-view - {}",
            self.v
                .path()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        );
        let attrs = Window::default_attributes()
            .with_title(title)
            .with_inner_size(PhysicalSize::new(w, h));
        let made = el.create_window(attrs).map_err(win_err).and_then(|win| {
            let win = Rc::new(win);
            let ctx = softbuffer::Context::new(win.clone()).map_err(win_err)?;
            let mut surface = softbuffer::Surface::new(&ctx, win.clone()).map_err(win_err)?;
            let s = win.inner_size();
            surface.resize(nz(s.width), nz(s.height)).map_err(win_err)?;
            Ok((win, ctx, surface))
        });
        match made {
            Ok((win, ctx, surface)) => {
                let s = win.inner_size();
                self.v.set_size(s.width, s.height);
                println!(
                    "window {}x{} px (scale {:.2})",
                    s.width,
                    s.height,
                    win.scale_factor()
                );
                win.request_redraw();
                self.window = Some(win);
                self.ctx = Some(ctx);
                self.surface = Some(surface);
            }
            Err(e) => self.fail(el, e),
        }
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, _e: Wake) {}

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::Resized(s) => {
                if s.width > 0 && s.height > 0 {
                    if let Some(surface) = self.surface.as_mut() {
                        if let Err(e) = surface.resize(nz(s.width), nz(s.height)) {
                            self.fail(el, win_err(e));
                            return;
                        }
                    }
                    self.v.set_size(s.width, s.height);
                    self.dirty = true;
                }
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                self.key(el, event.logical_key);
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (x, y) = (position.x, position.y);
                if let Some((lx, ly)) = self.cursor {
                    let (dx, dy) = (x - lx, y - ly);
                    match self.drag {
                        Drag::Orbit => self.v.rotate(-dx * ROT_PER_PX, dy * ROT_PER_PX),
                        Drag::Pan => self.v.pan(dx, dy),
                        Drag::Scrub => self.scrub(x),
                        Drag::None => {}
                    }
                }
                self.cursor = Some((x, y));
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == ElementState::Released {
                    self.drag = Drag::None;
                    return;
                }
                let (x, y) = self.cursor.unwrap_or((0.0, 0.0));
                let h = f64::from(self.v.size().1);
                let in_bar = self.hud_on && y >= h - hud::bar_height(self.scale()) as f64;
                self.drag = match button {
                    MouseButton::Left if in_bar => Drag::Scrub,
                    MouseButton::Left if !self.mods.shift_key() => Drag::Orbit,
                    MouseButton::Left | MouseButton::Right | MouseButton::Middle => Drag::Pan,
                    _ => Drag::None,
                };
                if self.drag == Drag::Scrub {
                    self.scrub(x);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => match delta {
                MouseScrollDelta::LineDelta(_, y) => self.v.zoom(0.85f64.powf(f64::from(y))),
                MouseScrollDelta::PixelDelta(p) => {
                    if self.mods.control_key() || self.mods.super_key() {
                        self.v.zoom((-p.y * 0.005).exp());
                    } else if self.mods.shift_key() {
                        self.v.pan(p.x, p.y);
                    } else {
                        self.v.rotate(p.x * ROT_PER_PX, p.y * ROT_PER_PX);
                    }
                }
            },
            WindowEvent::PinchGesture { delta, .. } => self.v.zoom((-delta).exp()),
            WindowEvent::RedrawRequested => {
                if let Err(e) = self.redraw(el) {
                    self.fail(el, e);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        match self.v.poll_file() {
            Ok(Some(r)) => {
                self.dirty = true;
                if r.error.is_some() || r.count == 0 {
                    println!("{}", r.line());
                    self.log.edit(&r);
                } else if self.window.is_some() {
                    // Show the edit now instead of waiting for the platform's next redraw callback
                    // (on macOS that is the next display cycle, ~10-25 ms later).
                    if let Err(e) = self.redraw(el) {
                        return self.fail(el, e);
                    }
                }
            }
            Ok(None) => {}
            Err(e) => return self.fail(el, e),
        }
        let now = Instant::now();
        // While playing, render on frame changes only (no still-frame refinement between frame ticks).
        let refine = if self.playing.is_some() {
            self.v.changed()
        } else {
            self.v.needs_render()
        };
        let mut redraw = self.dirty || refine;
        let mut until = now + Duration::from_millis(250);
        if let Some(r) = &self.runner {
            match r.wake_at() {
                Some(t) if t > now => until = until.min(t),
                _ if r.waiting_reload() => until = until.min(now + Duration::from_millis(1)),
                _ => redraw = true,
            }
        }
        if let Some(f) = self.play_frame(now) {
            if f != self.v.frame() {
                redraw = true;
            } else if let Some(t) = self.next_play_tick(now) {
                until = until.min(t);
            }
        }
        if redraw {
            if let Some(w) = &self.window {
                w.request_redraw();
            }
            el.set_control_flow(ControlFlow::Poll);
        } else {
            el.set_control_flow(ControlFlow::WaitUntil(until));
        }
    }
}
