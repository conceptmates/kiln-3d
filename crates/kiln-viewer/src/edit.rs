//! Click and move: pick an object under the cursor, move, turn or size it with the mouse, and write the result as one
//! `.kiln` line. The file is only written by [`kiln_mcp::project::Project::apply`], the writer of the MCP `edit`: hand edits,
//! comments and the edits of agents stay. No GPU here; [`crate::Viewer`] shows the result.

use crate::orbit::Orbit;
use crate::sliders::Slider;
use crate::viewer::ViewError;
use kiln_ir::math::{self, Mat4};
use kiln_ir::{Id, ObjKind, Object, Prop, Scene, Transform};
use kiln_mcp::project::Project;
use kiln_mcp::text;
use kiln_oracle::geo::RayOpts;
use kiln_oracle::{Anim, CamView, Geo};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Steps `undo` keeps.
const KEEP: usize = 200;

/// What a drag on the selected object does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    /// Along the ground; up and down with the `up` flag.
    #[default]
    Move,
    /// Around the vertical axis.
    Turn,
    /// All sides alike.
    Size,
}

impl Tool {
    /// Word for the HUD.
    ///
    /// ```
    /// assert_eq!(kiln_viewer::edit::Tool::Turn.name(), "turn");
    /// ```
    pub fn name(self) -> &'static str {
        match self {
            Tool::Move => "move",
            Tool::Turn => "turn",
            Tool::Size => "size",
        }
    }
}

/// The selected object as it stands at `frame`.
#[derive(Clone, Debug)]
pub struct Sel {
    pub name: String,
    pub xf: Transform,
    pub frame: i64,
    /// Transform and world matrix when it was selected.
    rest: (Transform, Mat4),
    word: &'static str,
    parent: Mat4,
    /// Object space box; `None` for lights, cameras and empties.
    bb: Option<([f64; 3], [f64; 3])>,
    /// Props with keys: changing these sets a key at `frame`.
    keyed: Vec<Prop>,
    /// Frames of the keys.
    pub keys: Vec<f32>,
    /// `move` lines or a camera's `shot=` place it, not its own `pos=`.
    moves: bool,
}

/// One change, before and after.
#[derive(Clone, Debug)]
enum Step {
    Xf {
        name: String,
        from: Transform,
        to: Transform,
    },
    /// The slider at the value it had, and the new one.
    Val(Slider, f64),
    /// A `key` line, the revision before it, and what the scene was before and after ([`mark`]).
    Key {
        line: String,
        rev: u64,
        was: u64,
        is: u64,
    },
}

#[derive(Clone, Debug)]
struct Grab {
    tool: Tool,
    /// World point under the cursor when the drag began.
    hit: [f64; 3],
    at: [f64; 2],
    from: Transform,
}

/// Selection, drag and undo on one scene file.
pub struct Editor {
    project: Project,
    pub tool: Tool,
    sel: Option<Sel>,
    grab: Option<Grab>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// What the last change brought up (a contact, a key that does nothing): one line for the HUD.
    pub told: Option<String>,
}

fn v64(v: [f32; 3]) -> [f64; 3] {
    v.map(f64::from)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn at(o: [f64; 3], d: [f64; 3], t: f64) -> [f64; 3] {
    [o[0] + d[0] * t, o[1] + d[1] * t, o[2] + d[2] * t]
}

/// Where the ray meets the plane through `p` with normal `n`.
fn plane(o: [f64; 3], d: [f64; 3], p: [f64; 3], n: [f64; 3]) -> Option<[f64; 3]> {
    let k = dot(d, n);
    let t = dot(sub(p, o), n) / k;
    (k.abs() > 1e-9 && t.is_finite() && t > 0.0).then(|| at(o, d, t))
}

/// One line for the HUD: the first of them, and how many more there are.
fn first(notes: &[String], findings: &[String]) -> Option<String> {
    let more = (notes.len() + findings.len()).saturating_sub(1);
    let l = notes.iter().chain(findings).next()?.lines().next()?;
    let l = l.trim_start_matches(['!', ' ']);
    Some(match more {
        0 => format!("! {l}"),
        n => format!("! {l} (+{n} more)"),
    })
}

/// Tells whether a scene is what it was, whatever its revision.
fn mark(s: &Scene) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    let same = Scene {
        rev: 0,
        ..s.clone()
    };
    std::hash::Hash::hash(&kiln_lang::print(&same), &mut h);
    std::hash::Hasher::finish(&h)
}

fn failed(e: &[kiln_mcp::out::ToolError]) -> ViewError {
    let code = e.first().map_or("E_EDIT", |x| x.code);
    let msg = kiln_mcp::out::errors(e);
    ViewError::new(code, msg.strip_prefix(&format!("{code}: ")).unwrap_or(&msg))
}

fn no(msg: impl Into<String>) -> ViewError {
    ViewError::new("E_SELECT", msg)
}

/// Rounded to `k` parts per unit, without `-0`.
fn round(v: f32, k: f64) -> f64 {
    (f64::from(v) * k).round() / k + 0.0
}

fn list(v: [f32; 3], k: f64) -> String {
    let [a, b, c] = v.map(|x| round(x, k));
    format!("{a},{b},{c}")
}

fn degrees(r: [f32; 3]) -> [f32; 3] {
    r.map(f32::to_degrees)
}

/// The keys that differ, as `.kiln` text (0.1 mm, 0.01 degrees, 0.001 of the size); empty when nothing does.
///
/// ```
/// use kiln_ir::Transform;
/// let a = Transform::default();
/// let b = Transform { pos: [1.0, 0.0, 0.25], ..a };
/// assert_eq!(kiln_viewer::edit::keys(&a, &b), " pos=1,0,0.25");
/// assert_eq!(kiln_viewer::edit::keys(&a, &a), "");
/// ```
pub fn keys(from: &Transform, to: &Transform) -> String {
    let (a, b) = (parts(from), parts(to));
    (0..3)
        .filter(|i| a[*i] != b[*i])
        .map(|i| format!(" {}", b[i]))
        .collect()
}

fn parts(x: &Transform) -> [String; 3] {
    [
        format!("pos={}", list(x.pos, 1e4)),
        format!("rot={}", list(degrees(x.rot), 1e2)),
        format!("scale={}", list(x.scale, 1e3)),
    ]
}

/// What the tool changes still is as it was at `from`.
fn still(from: &Transform, to: &Transform, now: &Transform) -> bool {
    let (a, b, c) = (parts(from), parts(to), parts(now));
    (0..3).all(|i| a[i] == b[i] || a[i] == c[i])
}

fn word(o: &Object) -> &'static str {
    match o.kind {
        ObjKind::Light(_) => "light",
        ObjKind::Camera(_) => "cam",
        _ => "obj",
    }
}

impl Editor {
    /// Open the scene file for editing. Nothing is written until the first change.
    pub fn open(path: &Path) -> Result<Editor, ViewError> {
        let (project, _) = Project::open(path).map_err(|e| failed(&[e]))?;
        Ok(Editor {
            project,
            tool: Tool::Move,
            sel: None,
            grab: None,
            undo: vec![],
            redo: vec![],
            told: None,
        })
    }

    /// The selection.
    pub fn sel(&self) -> Option<&Sel> {
        self.sel.as_ref()
    }

    /// A drag is going on.
    pub fn grabbed(&self) -> bool {
        self.grab.is_some()
    }

    /// Select nothing.
    pub fn clear(&mut self) {
        self.sel = None;
        self.grab = None;
    }

    /// The scene camera at `frame`, for a renderer that took its field of view from a picture of `res`.
    pub fn camera(&mut self, frame: i64, res: [u32; 2]) -> Result<Option<CamView>, ViewError> {
        let (mut s, g) = self.geo(frame)?;
        let anim = self.project.anim(&s);
        (s.render.res, s.render.pct) = (res, 100);
        Ok(CamView::active(&s, &anim, &g.world, frame as i32))
    }

    fn geo(&mut self, frame: i64) -> Result<(Scene, Arc<Geo>), ViewError> {
        self.project.refresh().map_err(|e| failed(&[e]))?;
        let s = self.project.scene.clone();
        let f = frame as i32;
        let g = match s.has_phys() {
            true => {
                let b = self.project.baked(&s, Duration::from_secs(3)).map_err(|e| failed(&[e]))?;
                Arc::new(b.0.geo(f))
            }
            false => self.project.geo(&s, f),
        };
        Ok((s, g))
    }

    /// What is at `(u, v)` of the picture (0..1 from the top left): the nearest surface, or a light, camera or empty whose
    /// centre is within 2 % of the picture's height and not behind something.
    fn hit(
        &mut self,
        cam: &CamView,
        uv: [f64; 2],
        frame: i64,
    ) -> Result<Option<(String, [f64; 3])>, ViewError> {
        let (s, g) = self.geo(frame)?;
        let (o, d) = cam.ray_in(uv[0], uv[1]);
        if d == [0.0; 3] {
            return Ok(None);
        }
        // only what the picture shows: not the card of a lamp's pattern, not things with camera=off
        let mesh = g.ray(o, d, f32::MAX, RayOpts::SEEN);
        let surface = mesh.map(|(i, t)| (i, at(v64(o), v64(d), f64::from(t))));
        let depth = surface
            .and_then(|(_, p)| cam.project(p.map(|x| x as f32)))
            .map_or(f64::MAX, |p| p.2);
        let aspect = cam.half[0] / cam.half[1];
        let mut best: Option<(f64, &Object, [f64; 3])> = None;
        for x in &s.objects {
            if matches!(x.kind, ObjKind::Mesh(_)) || x.id == cam.id {
                continue;
            }
            let Some(m) = g.world.get(&x.id) else {
                continue;
            };
            let p = [m[0][3], m[1][3], m[2][3]];
            let Some((u, v, z)) = cam.project(p.map(|x| x as f32)) else {
                continue;
            };
            let r = ((u - uv[0]) * aspect).hypot(v - uv[1]);
            if r < 0.02 && z <= depth && best.as_ref().is_none_or(|b| r < b.0) {
                best = Some((r, x, p));
            }
        }
        if let Some((_, x, p)) = best {
            return Ok(Some((x.name.clone(), p)));
        }
        let Some((i, p)) = surface else {
            return Ok(None);
        };
        let inst = &g.insts[i];
        match s.object(inst.id) {
            Some(x) if x.name == inst.name => Ok(Some((x.name.clone(), p))),
            _ => Err(no(format!(
                "{} is made by a code, geo or parts line; change that line",
                inst.name
            ))),
        }
    }

    /// Select what is at `(u, v)`; nothing there selects nothing.
    pub fn pick(
        &mut self,
        cam: &CamView,
        uv: [f64; 2],
        frame: i64,
    ) -> Result<Option<&Sel>, ViewError> {
        self.clear();
        match self.hit(cam, uv, frame)? {
            Some((n, _)) => self.select(&n, frame).map(Some),
            None => Ok(None),
        }
    }

    /// Select by name.
    pub fn select(&mut self, name: &str, frame: i64) -> Result<&Sel, ViewError> {
        self.clear();
        let (s, g) = self.geo(frame)?;
        let o = s
            .objects
            .iter()
            .find(|o| o.name == name)
            .ok_or_else(|| no(format!("no object {name}")))?;
        let bb = g
            .inst(o.id)
            .map(|i| &g.insts[i].mesh.bb)
            .map(|b| (v64(b.min), v64(b.max)));
        let parent = o
            .parent
            .and_then(|p| g.world.get(&p))
            .copied()
            .unwrap_or(math::IDENTITY);
        let anim: Arc<Anim> = self.project.anim(&s);
        let tracks = anim
            .tracks
            .get(&o.id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let mut xf = o.xf;
        let mut times: Vec<f32> = vec![];
        for t in tracks {
            times.extend(&t.times);
            let v = kiln_io::extras::sample(t, frame as f32);
            match (t.prop, v.as_slice()) {
                (Prop::Pos, [x, y, z]) => xf.pos = [*x, *y, *z],
                (Prop::Rot, [x, y, z]) => xf.rot = [*x, *y, *z],
                (Prop::Scale, [x, y, z]) => xf.scale = [*x, *y, *z],
                (Prop::Quat, [x, y, z, w]) => {
                    xf.rot = math::quat_to_euler([*x, *y, *z, *w].map(f64::from)).map(|x| x as f32);
                }
                _ => {}
            }
        }
        times.sort_by(f32::total_cmp);
        times.dedup();
        Ok(self.sel.insert(Sel {
            name: o.name.clone(),
            xf,
            frame,
            rest: (xf, g.world.get(&o.id).copied().unwrap_or(math::IDENTITY)),
            word: word(o),
            parent,
            bb,
            keyed: tracks.iter().map(|t| t.prop).collect(),
            keys: times,
            moves: !o.moves.is_empty()
                || matches!(&o.kind, ObjKind::Camera(c) if c.shot.is_some()),
        }))
    }

    /// Read the selection again, after the file or the frame changed.
    pub fn renew(&mut self, frame: i64) {
        if self.grab.is_none() {
            if let Some(n) = self.sel.as_ref().map(|s| s.name.clone()) {
                let _ = self.select(&n, frame);
            }
        }
    }

    fn free(&self) -> Result<&Sel, ViewError> {
        let s = self.sel.as_ref().ok_or_else(|| no("nothing is selected"))?;
        match s.moves {
            true => Err(no(format!("{} is placed by its moves or its shot; change those", s.name))),
            false => Ok(s),
        }
    }

    /// Begin a drag when the selected object is at `(u, v)`; `false` when it is not.
    pub fn begin(&mut self, cam: &CamView, uv: [f64; 2], frame: i64) -> Result<bool, ViewError> {
        let Some(name) = self.sel.as_ref().map(|s| s.name.clone()) else {
            return Ok(false);
        };
        let hit = match self.hit(cam, uv, frame) {
            Ok(Some((n, p))) if n == name => p,
            _ => return Ok(false),
        };
        let tool = self.tool;
        let from = self.free()?.xf;
        self.grab = Some(Grab {
            tool,
            hit,
            at: uv,
            from,
        });
        Ok(true)
    }

    /// The mouse is at `(u, v)` now: the object's new transform. `up` moves it up and down.
    pub fn drag(&mut self, cam: &CamView, uv: [f64; 2], up: bool) -> Option<Transform> {
        let g = self.grab.as_ref()?;
        let s = self.sel.as_mut()?;
        let from = Transform { ..g.from };
        let next = match g.tool {
            Tool::Move => shift(from, &s.parent, slide(cam, g.hit, uv, up)?),
            Tool::Turn => turn(from, &s.parent, (uv[0] - g.at[0]) * std::f64::consts::TAU),
            Tool::Size => size(from, ((g.at[1] - uv[1]) * 3.0).exp()),
        };
        s.xf = next;
        Some(next)
    }

    /// End the drag without a change; returns where the object was.
    pub fn cancel(&mut self) -> Option<Transform> {
        let g = self.grab.take()?;
        if let Some(s) = self.sel.as_mut() {
            s.xf = g.from;
        }
        Some(g.from)
    }

    /// End the drag and write the line. `None` when nothing moved.
    pub fn drop(&mut self) -> Result<Option<String>, ViewError> {
        let (Some(g), Some(s)) = (self.grab.take(), self.sel.as_ref()) else {
            return Ok(None);
        };
        let step = s.step(g.tool, g.from, s.xf);
        self.write(step)
    }

    /// Move the selection by metres in the world, turn it by degrees around the vertical axis, or size it by a factor.
    pub fn nudge(&mut self, tool: Tool, v: [f64; 3]) -> Result<Option<String>, ViewError> {
        let s = self.free()?;
        let from = s.xf;
        let to = match tool {
            Tool::Move => shift(from, &s.parent, v),
            Tool::Turn => turn(from, &s.parent, v[0].to_radians()),
            Tool::Size => size(from, v[0]),
        };
        let step = s.step(tool, from, to);
        self.write(step)
    }

    /// Set a key at the selection's frame: where it is, how it is turned or how big it is, by tool.
    pub fn key(&mut self, tool: Tool) -> Result<Option<String>, ViewError> {
        let s = self.free()?;
        let step = s.key(&format!(" {}", parts(&s.xf)[tool as usize]));
        self.write(step)
    }

    /// Write a slider's new value.
    pub fn set(&mut self, slider: &Slider, to: f64) -> Result<Option<String>, ViewError> {
        self.write(Step::Val(slider.clone(), to))
    }

    /// Change the scene and its file.
    fn apply(&mut self, line: &str) -> Result<(), ViewError> {
        self.told = None;
        let done = self.project.apply(text::statements(line), &[]);
        self.told = done.map_err(|e| failed(&e))?.and_then(|c| first(&c.notes, &c.findings));
        Ok(())
    }

    fn make(&mut self, s: &Step, back: bool) -> Result<Option<String>, ViewError> {
        match (s, back) {
            (Step::Xf { name, from, to }, false) => self.put(name, from, to),
            (Step::Xf { name, from, to }, true) => self.put(name, to, from),
            (Step::Val(r, to), false) => self.put_value(r, r.value, *to),
            (Step::Val(r, to), true) => self.put_value(r, *to, r.value),
            // a key can replace another one, or be the first of its track: the file before it comes back
            (Step::Key { line, rev, was, is }, _) => {
                self.project.refresh().map_err(|e| failed(&[e]))?;
                let now = mark(&self.project.scene);
                if now != if back { *is } else { *was } {
                    let m = "the scene was changed since; nothing written";
                    return Err(ViewError::new("E_CHANGED", m));
                }
                // looked at just now: nothing of others is on top
                self.project.take_said();
                let l = match back {
                    true => format!("undo {}", self.project.scene.rev.saturating_sub(*rev)),
                    false => line.clone(),
                };
                self.apply(&l)?;
                Ok(Some(if back { format!("undo {line}") } else { l }))
            }
        }
    }

    /// Write a step forward; a key remembers the scene around it.
    fn go(&mut self, step: &mut Step) -> Result<Option<String>, ViewError> {
        if let Step::Key { rev, was, .. } = step {
            self.project.refresh().map_err(|e| failed(&[e]))?;
            *rev = self.project.scene.rev;
            *was = mark(&self.project.scene);
        }
        let line = self.make(step, false)?;
        if let Step::Key { is, .. } = step {
            *is = mark(&self.project.scene);
        }
        Ok(line)
    }

    fn write(&mut self, mut step: Step) -> Result<Option<String>, ViewError> {
        let line = self.go(&mut step)?;
        if line.is_some() {
            self.redo.clear();
            self.undo.push(step);
            if self.undo.len() > KEEP {
                self.undo.remove(0);
            }
        }
        Ok(line)
    }

    /// Write `to` when the object still is at `from`: what somebody else did to it since then stays.
    fn put(
        &mut self,
        name: &str,
        from: &Transform,
        to: &Transform,
    ) -> Result<Option<String>, ViewError> {
        let new = keys(from, to);
        if new.is_empty() {
            return Ok(None);
        }
        self.project.refresh().map_err(|e| failed(&[e]))?;
        let o = self.project.scene.objects.iter().find(|o| o.name == name);
        let o = o.ok_or_else(|| no(format!("{name} is gone")))?;
        if !still(from, to, &o.xf) {
            return Err(ViewError::new(
                "E_CHANGED",
                format!("{name} was changed by somebody else; nothing written"),
            ));
        }
        let line = format!("{} {}{new}", word(o), text::quote(name));
        self.apply(&line)?;
        Ok(Some(line))
    }

    fn put_value(&mut self, r: &Slider, from: f64, to: f64) -> Result<Option<String>, ViewError> {
        if from == to {
            return Ok(None);
        }
        self.project.refresh().map_err(|e| failed(&[e]))?;
        if r.read(&mut self.project.scene).is_none() {
            return Err(no(format!("{} is gone", r.name)));
        }
        if !r.same(&mut self.project.scene, from) {
            let m = format!(
                "{} of {} was changed by somebody else; nothing written",
                r.label, r.name
            );
            return Err(ViewError::new("E_CHANGED", m));
        }
        let s = self.project.scene.clone();
        let id = s
            .objects
            .iter()
            .find(|o| r.word != "mat" && o.name == r.name)
            .map(|o| o.id);
        let keyed = id
            .and_then(|i| self.project.anim(&s).keys(i))
            .map(|k| k.3)
            .unwrap_or_default();
        if r.prop().is_some_and(|p| keyed.contains(&p)) {
            return Err(no(format!(
                "{} of {} has keys (a track); change those",
                r.label, r.name
            )));
        }
        let Some(line) = r.line(&s, to) else {
            return Ok(None);
        };
        self.apply(&line)?;
        Ok(Some(line))
    }

    fn now(&mut self) -> Result<u64, ViewError> {
        self.project.refresh().map_err(|e| failed(&[e]))?;
        Ok(mark(&self.project.scene))
    }

    /// Take back the last change made here, or make it again (`again`). Changes of others are not touched.
    pub fn undo(&mut self, again: bool) -> Result<Option<String>, ViewError> {
        self.cancel();
        let Some(mut s) = (match again {
            true => self.redo.pop(),
            false => self.undo.pop(),
        }) else {
            return Ok(None);
        };
        let line = match (&s, again) {
            // the scene has to be what the key was set on
            (Step::Key { was, .. }, true) if *was != self.now()? => {
                return Err(ViewError::new(
                    "E_CHANGED",
                    "the scene was changed since; nothing written",
                ));
            }
            (_, true) => self.go(&mut s)?,
            (_, false) => self.make(&s, true)?,
        };
        match again {
            true => self.undo.push(s),
            false => self.redo.push(s),
        }
        Ok(line)
    }
}

/// How far a point grabbed at `hit` goes when the cursor is at `(u, v)`: on its level, or straight up and down.
fn slide(cam: &CamView, hit: [f64; 3], uv: [f64; 2], up: bool) -> Option<[f64; 3]> {
    let (o, d) = cam.ray(uv[0], uv[1]);
    let (o, d) = (v64(o), v64(d));
    let look = sub(hit, v64(cam.pos()));
    let side = [look[0], look[1], 0.0];
    let level = look[2].abs() < 0.12 * dot(look, look).sqrt();
    let v = match (up, level) {
        (true, _) => [0.0, 0.0, sub(plane(o, d, hit, side)?, hit)[2]],
        // seen from the side the ground is a line: only left and right
        (false, true) => {
            let v = sub(plane(o, d, hit, side)?, hit);
            [v[0], v[1], 0.0]
        }
        (false, false) => sub(plane(o, d, hit, [0.0, 0.0, 1.0])?, hit),
    };
    // near the horizon the ground is endless
    (dot(v, v) < 25.0 * dot(look, look)).then_some(v)
}

fn shift(from: Transform, parent: &Mat4, v: [f64; 3]) -> Transform {
    let Some(inv) = math::mat4_affine_inverse(parent) else {
        return from;
    };
    let w = at(math::mat4_point(parent, v64(from.pos)), v, 1.0);
    Transform {
        pos: math::mat4_point(&inv, w).map(|x| x as f32),
        ..from
    }
}

fn turn(from: Transform, parent: &Mat4, a: f64) -> Transform {
    let p = math::mat4_decompose(parent).1;
    let back = [-p[0], -p[1], -p[2], p[3]];
    let z = math::euler_to_quat([0.0, 0.0, a]);
    let q = math::quat_mul(
        math::quat_mul(back, math::quat_mul(z, p)),
        math::euler_to_quat(v64(from.rot)),
    );
    Transform {
        rot: near(math::quat_to_euler(math::quat_normalize(q)), from.rot),
        ..from
    }
}

/// The same angles, by whole turns as near to `old` as they get: a spin keeps its turns.
fn near(new: [f64; 3], old: [f32; 3]) -> [f32; 3] {
    let t = std::f64::consts::TAU;
    [0, 1, 2].map(|k| (new[k] + ((f64::from(old[k]) - new[k]) / t).round() * t) as f32)
}

fn size(from: Transform, k: f64) -> Transform {
    let k = k.clamp(0.01, 100.0);
    Transform {
        scale: from.scale.map(|x| (f64::from(x) * k) as f32),
        ..from
    }
}

/// The viewer camera as the oracle's camera, for a picture `aspect` wide per height.
pub fn orbit_view(o: &Orbit, aspect: f64) -> CamView {
    let (r, u, f, e) = (o.right(), o.up(), o.forward(), o.eye());
    let row = |k: usize| [r[k], u[k], -f[k], e[k]];
    let m = [row(0), row(1), row(2), [0.0, 0.0, 0.0, 1.0]];
    let t = (o.fov_y * 0.5).tan();
    CamView {
        id: Id(u64::MAX),
        name: String::new(),
        m,
        inv: math::mat4_affine_inverse(&m).unwrap_or(math::IDENTITY),
        ortho: false,
        half: [t * aspect, t],
        shift: [0.0; 2],
        pano: None,
        clip: [0.0, f32::MAX],
        res: [1, 1],
        lens: 50.0,
        focus: None,
    }
}

impl Sel {
    /// The step from one place to another: a line of the object, or a key when what the tool changes has keys.
    fn step(&self, tool: Tool, from: Transform, to: Transform) -> Step {
        let props: &[Prop] = match tool {
            Tool::Move => &[Prop::Pos],
            Tool::Turn => &[Prop::Rot, Prop::Quat],
            Tool::Size => &[Prop::Scale],
        };
        match self.keyed.iter().any(|p| props.contains(p)) && !keys(&from, &to).is_empty() {
            true => self.key(&keys(&from, &to)),
            false => Step::Xf {
                name: self.name.clone(),
                from,
                to,
            },
        }
    }

    fn key(&self, values: &str) -> Step {
        let line = format!(
            "key {} frame={}{values}",
            text::quote(&self.name),
            self.frame
        );
        Step::Key {
            line,
            rev: 0,
            was: 0,
            is: 0,
        }
    }

    /// The box around the object as lines in the picture (0..1 from the top left); a cross for a light, camera or empty.
    pub fn lines(&self, cam: &CamView) -> Vec<[[f64; 2]; 2]> {
        // where it stood, keys and physics included, until it is dragged
        let m = match self.xf == self.rest.0 {
            true => self.rest.1,
            false => math::mat4_mul(&self.parent, &self.xf.matrix()),
        };
        let to = |p: [f64; 3]| {
            cam.project(math::mat4_point(&m, p).map(|x| x as f32))
                .map(|p| [p.0, p.1])
        };
        let Some((lo, hi)) = self.bb else {
            let Some([u, v]) = to([0.0; 3]) else {
                return vec![];
            };
            let (a, b) = (0.02 * cam.half[1] / cam.half[0], 0.02);
            return vec![[[u - a, v], [u + a, v]], [[u, v - b], [u, v + b]]];
        };
        let corner = |i: usize| to([0, 1, 2].map(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] }));
        let c: Vec<_> = (0..8).map(corner).collect();
        let edge = |a: usize, k: usize| {
            (a >> k & 1 == 0)
                .then(|| Some([c[a]?, c[a | 1 << k]?]))
                .flatten()
        };
        (0..8)
            .flat_map(|a| (0..3).filter_map(move |k| edge(a, k)).collect::<Vec<_>>())
            .collect()
    }

    /// HUD text.
    pub fn text(&self) -> String {
        let k = keys(
            &Transform {
                pos: [f32::MAX; 3],
                rot: [f32::MAX; 3],
                scale: [f32::MAX; 3],
            },
            &self.xf,
        );
        format!("{} {}{k}", self.word, self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = "kiln 1\n# my room\nscene t\nmesh box cube size=1\nobj Table mesh=box pos=0,0,0.5 # oak\n\
        obj Arm rot=0,0,90 pos=3,0,0\nobj Hand mesh=box pos=0,0,0.5 parent=Arm\nlight Lamp point power=50 pos=0,0,3\n\
        obj Fan mesh=box pos=-3,0,0.5\nclip Spin\ntrack Spin Fan.rot linear 0:0,0,0 10:0,0,90\ncam C lens=35 pos=0,-8,4 rot=65,0,0\n";

    fn open(name: &str) -> (Editor, std::path::PathBuf, CamView) {
        let d = std::env::temp_dir().join(format!("kiln-edit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("t.kiln");
        std::fs::write(&p, SCENE).unwrap();
        let mut e = Editor::open(&p).unwrap();
        let (s, g) = e.geo(0).unwrap();
        let cam = CamView::active(&s, &Anim::default(), &g.world, 0).unwrap();
        (e, p, cam)
    }

    fn uv(cam: &CamView, p: [f32; 3]) -> [f64; 2] {
        let (u, v, _) = cam.project(p).unwrap();
        [u, v]
    }

    /// A thing with `move` lines and a camera with `shot=` do not stand where their own `pos=` says.
    #[test]
    fn what_moves_place_is_not_dragged() {
        let (_, p, _) = open("moves");
        let text = format!("{SCENE}timeline fps=24 frames=1..48\nmove Table dolly by=2\ncam Hero shot=portrait of=Fan\n");
        std::fs::write(&p, &text).unwrap();
        let mut e = Editor::open(&p).unwrap();
        for n in ["Table", "Hero"] {
            assert!(e.select(n, 10).is_ok(), "{n}");
            let no = e.nudge(Tool::Move, [1.0, 0.0, 0.0]).unwrap_err().to_string();
            assert!(no.contains(n) && no.contains("its moves or its shot"), "{no}");
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
    }

    /// A click goes through what the camera does not see (`camera=off`, as the card of a lamp's `pattern=`).
    #[test]
    fn a_click_hits_what_the_picture_shows() {
        let (_, p, cam) = open("seen");
        std::fs::write(&p, format!("{SCENE}obj Card mesh=box pos=0,0,1.5 scale=2 camera=off\n")).unwrap();
        let mut e = Editor::open(&p).unwrap();
        let top = uv(&cam, [0.0, 0.0, 1.0]);
        assert_eq!(e.pick(&cam, top, 0).unwrap().unwrap().name, "Table");
    }

    #[test]
    fn a_drag_writes_one_line_and_keeps_the_rest() {
        let (mut e, p, cam) = open("drag");
        let top = uv(&cam, [0.0, 0.0, 1.0]);
        assert_eq!(e.pick(&cam, top, 0).unwrap().unwrap().name, "Table");
        assert!(e.begin(&cam, top, 0).unwrap());
        e.drag(&cam, uv(&cam, [1.0, 0.5, 1.0]), false).unwrap();
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            SCENE,
            "nothing is written during the drag"
        );
        assert_eq!(e.drop().unwrap().unwrap(), "obj Table pos=1,0.5,0.5");
        let now = std::fs::read_to_string(&p).unwrap();
        assert!(
            now.contains("# my room") && now.contains("# oak") && now.contains("pos=1,0.5,0.5"),
            "{now}"
        );
        assert_eq!(e.undo(false).unwrap().unwrap(), "obj Table pos=0,0,0.5");
        assert_eq!(e.undo(false).unwrap(), None);
        assert_eq!(e.undo(true).unwrap().unwrap(), "obj Table pos=1,0.5,0.5");
    }

    #[test]
    fn up_turn_size_and_cancel() {
        let (mut e, p, cam) = open("tools");
        let top = uv(&cam, [0.0, 0.0, 1.0]);
        e.pick(&cam, top, 0).unwrap();
        e.begin(&cam, top, 0).unwrap();
        let x = e.drag(&cam, uv(&cam, [0.0, 0.0, 2.0]), true).unwrap();
        assert!(
            (x.pos[2] - 1.5).abs() < 1e-3 && x.pos[0].abs() < 1e-4,
            "{x:?}"
        );
        assert_eq!(e.cancel().unwrap().pos, [0.0, 0.0, 0.5]);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), SCENE);
        assert_eq!(
            e.nudge(Tool::Turn, [30.0, 0.0, 0.0]).unwrap().unwrap(),
            "obj Table rot=0,0,30"
        );
        e.renew(0);
        assert_eq!(
            e.nudge(Tool::Size, [2.0, 0.0, 0.0]).unwrap().unwrap(),
            "obj Table scale=2,2,2"
        );
    }

    #[test]
    fn a_child_moves_in_the_world_and_a_light_is_picked() {
        let (mut e, _, cam) = open("child");
        e.select("Hand", 0).unwrap();
        // the parent is turned by 90 degrees: world x is its -y
        assert_eq!(
            e.nudge(Tool::Move, [1.0, 0.0, 0.0]).unwrap().unwrap(),
            "obj Hand pos=0,-1,0.5"
        );
        assert_eq!(
            e.pick(&cam, uv(&cam, [0.0, 0.0, 3.0]), 0)
                .unwrap()
                .unwrap()
                .name,
            "Lamp"
        );
        assert_eq!(
            e.nudge(Tool::Move, [0.0, 0.0, -1.0]).unwrap().unwrap(),
            "light Lamp pos=0,0,2"
        );
        assert!(e.pick(&cam, [0.5, 0.01], 0).unwrap().is_none());
    }

    #[test]
    fn what_others_did_stays() {
        let (mut e, p, _) = open("others");
        e.select("Table", 0).unwrap();
        e.nudge(Tool::Move, [1.0, 0.0, 0.0]).unwrap();
        let t = std::fs::read_to_string(&p)
            .unwrap()
            .replace("power=50", "power=80");
        std::fs::write(&p, &t).unwrap();
        assert_eq!(e.undo(false).unwrap().unwrap(), "obj Table pos=0,0,0.5");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("power=80"), "{t}");
        // somebody moved the same thing: neither redo nor a stale selection writes over it
        std::fs::write(&p, t.replace("pos=0,0,0.5 # oak", "pos=7,0,0.5 # oak")).unwrap();
        assert_eq!(e.undo(true).unwrap_err().code, "E_CHANGED");
        assert!(std::fs::read_to_string(&p).unwrap().contains("pos=7,0,0.5"));
    }

    #[test]
    fn the_orbit_camera_sees_its_target_in_the_middle() {
        let o = Orbit::framing([-1.0; 3], [1.0; 3], 0.7);
        let c = orbit_view(&o, 2.0);
        let (u, v, d) = c.project([0.0; 3]).unwrap();
        assert!((u - 0.5).abs() < 1e-5 && (v - 0.5).abs() < 1e-5 && (d - o.dist).abs() < 1e-4);
        assert!(c.project([0.0, 0.0, 0.5]).unwrap().1 < 0.5, "up is up");
        let r = o.right().map(|x| x as f32 * 0.5);
        assert!(c.project(r).unwrap().0 > 0.5, "right is right");
    }

    #[test]
    fn a_slider_writes_one_number() {
        let (mut e, p, _) = open("slider");
        let at = |e: &Editor, n: &str, l: &str| {
            let rows = crate::sliders::of(&e.project.scene, n);
            rows.into_iter().find(|r| r.label == l).unwrap()
        };
        let r = at(&e, "Lamp", "power");
        assert_eq!(e.set(&r, 80.0).unwrap().unwrap(), "light Lamp power=80");
        // a material keeps what the line does not name
        let t = std::fs::read_to_string(&p).unwrap();
        let t = t.replace(
            "mesh box cube size=1",
            "mat Red base=0.7,0.1,0.1 clearcoat=1 # paint\nmesh box cube size=1 mat=Red",
        );
        std::fs::write(&p, &t).unwrap();
        e.select("Table", 0).unwrap();
        let r = at(&e, "Table", "green");
        assert_eq!(e.set(&r, 0.5).unwrap().unwrap(), "mat Red base=0.7,0.5,0.1");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(
            t.contains("clearcoat=1") && t.contains("# paint") && t.contains("power=80"),
            "{t}"
        );
        assert_eq!(e.undo(false).unwrap().unwrap(), "mat Red base=0.7,0.1,0.1");
        std::fs::write(
            &p,
            std::fs::read_to_string(&p)
                .unwrap()
                .replace("power=80", "power=81"),
        )
        .unwrap();
        assert_eq!(e.undo(false).unwrap_err().code, "E_CHANGED");
    }

    #[test]
    fn keyed_things_get_a_key() {
        let (mut e, p, _) = open("keys");
        e.select("Fan", 10).unwrap();
        assert_eq!(e.sel().unwrap().keys, [0.0, 10.0]);
        assert_eq!(
            e.nudge(Tool::Turn, [15.0, 0.0, 0.0]).unwrap().unwrap(),
            "key Fan frame=10 rot=0,0,105"
        );
        // half way it stands at half of that
        e.select("Fan", 5).unwrap();
        assert!((e.sel().unwrap().xf.rot[2].to_degrees() - 52.5).abs() < 1e-3);
        // what has no keys is changed as ever
        assert_eq!(
            e.nudge(Tool::Move, [1.0, 0.0, 0.0]).unwrap().unwrap(),
            "obj Fan pos=-2,0,0.5"
        );
        e.select("Table", 3).unwrap();
        assert_eq!(
            e.key(Tool::Move).unwrap().unwrap(),
            "key Table frame=3 pos=0,0,0.5"
        );
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(
            t.contains("# oak") && t.contains("Table.pos linear 3:0,0,0.5"),
            "{t}"
        );
        // back to the first text, and forward again
        for _ in 0..3 {
            assert!(e.undo(false).unwrap().is_some());
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), SCENE);
        for _ in 0..3 {
            assert!(e.undo(true).unwrap().is_some());
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), t);
        // a key is not taken back over somebody else's work
        std::fs::write(&p, t.replace("power=50", "power=80")).unwrap();
        assert_eq!(e.undo(false).unwrap_err().code, "E_CHANGED");
        assert!(std::fs::read_to_string(&p).unwrap().contains("power=80"));
        assert!(e.select("Nobody", 0).is_err());
    }

    #[test]
    fn one_line_says_what_came_up() {
        let l = |s: &str| vec![s.to_string()];
        assert_eq!(first(&[], &[]), None);
        assert_eq!(first(&[], &l("! A floats 0.2 m")).unwrap(), "! A floats 0.2 m");
        assert_eq!(first(&l("note\nmore"), &l("x")).unwrap(), "! note (+1 more)");
    }
}
