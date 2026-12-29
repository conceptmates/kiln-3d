//! Transactions, typed change sets, diff, history and validation.
use crate::scene::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

/// A validation or edit problem: message plus a fix hint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub msg: String,
    pub hint: String,
}

impl Issue {
    /// New issue.
    ///
    /// ```
    /// let i = kiln_ir::Issue::new("unknown mesh 'X'", "declare it with `mesh X cube`");
    /// assert_eq!(i.to_string(), "unknown mesh 'X' (declare it with `mesh X cube`)");
    /// ```
    pub fn new(msg: impl Into<String>, hint: impl Into<String>) -> Issue {
        Issue {
            msg: msg.into(),
            hint: hint.into(),
        }
    }
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.hint.is_empty() {
            write!(f, "{}", self.msg)
        } else {
            write!(f, "{} ({})", self.msg, self.hint)
        }
    }
}

impl std::error::Error for Issue {}

/// One typed delta. `Object` means a structural change of that object (kind, parent, name,
/// mesh binding, visibility, tags): consumers rebuild it. `Transform` is a TRS-only change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    Add(Kind, Id),
    Remove(Kind, Id),
    Transform(Id),
    Object(Id),
    Light(Id),
    Camera(Id),
    Mesh(Id),
    Material(Id),
    Ramp(Id),
    Skin(Id),
    Clip(Id),
    Shot(Id),
    LineArt(Id),
    Texture(Id),
    World,
    Render,
    Timeline,
    /// Scene name or scene extras.
    Scene,
}

impl Change {
    /// The entity id this change is about, if any.
    ///
    /// ```
    /// use kiln_ir::*;
    /// assert_eq!(Change::Transform(Id(4)).id(), Some(Id(4)));
    /// assert_eq!(Change::World.id(), None);
    /// ```
    pub fn id(&self) -> Option<Id> {
        use Change::*;
        match *self {
            Add(_, i) | Remove(_, i) => Some(i),
            Transform(i) | Object(i) | Light(i) | Camera(i) | Mesh(i) | Material(i) | Ramp(i)
            | Skin(i) | Clip(i) | Shot(i) | LineArt(i) | Texture(i) => Some(i),
            World | Render | Timeline | Scene => None,
        }
    }

    fn label(&self) -> &'static str {
        use Change::*;
        match self {
            Add(..) => "+",
            Remove(..) => "-",
            Transform(_) => "xf",
            Object(_) => "obj",
            Light(_) => "light",
            Camera(_) => "cam",
            Mesh(_) => "mesh",
            Material(_) => "mat",
            Ramp(_) => "ramp",
            Skin(_) => "skin",
            Clip(_) => "clip",
            Shot(_) => "shot",
            LineArt(_) => "lineart",
            Texture(_) => "tex",
            World => "world",
            Render => "render",
            Timeline => "timeline",
            Scene => "scene",
        }
    }
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Change::Add(k, i) | Change::Remove(k, i) => {
                write!(f, "{}{}{}", self.label(), k.keyword(), i)
            }
            c => match c.id() {
                Some(i) => write!(f, "{}{}", c.label(), i),
                None => write!(f, "{}", c.label()),
            },
        }
    }
}

/// Changes between two revisions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSet {
    pub from: u64,
    pub to: u64,
    pub changes: Vec<Change>,
}

impl ChangeSet {
    /// No changes.
    ///
    /// ```
    /// assert!(kiln_ir::ChangeSet::default().is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Does any change concern `id`?
    ///
    /// ```
    /// use kiln_ir::*;
    /// let cs = ChangeSet { from: 0, to: 1, changes: vec![Change::Light(Id(2))] };
    /// assert!(cs.touches(Id(2)) && !cs.touches(Id(3)));
    /// ```
    pub fn touches(&self, id: Id) -> bool {
        self.changes.iter().any(|c| c.id() == Some(id))
    }

    /// Compact one-line summary with names, at most `cap` items.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let id = s.add_object(Object::new(Id(0), "Lamp"));
    /// let cs = ChangeSet { from: 3, to: 4, changes: vec![Change::Transform(id), Change::Render] };
    /// assert_eq!(cs.summary(&s, 8), "rev 3->4: xf Lamp, render");
    /// ```
    pub fn summary(&self, scene: &Scene, cap: usize) -> String {
        if self.changes.is_empty() {
            return format!("unchanged @rev {}", self.to);
        }
        let idx = scene.index();
        let name = |id: Id| match idx.by_id.get(&id) {
            Some(&(k, _)) => scene
                .entities(k)
                .find(|(i, _)| *i == id)
                .map(|(_, n)| n.to_string())
                .unwrap_or_default(),
            None => id.to_string(),
        };
        let mut parts: Vec<String> = self
            .changes
            .iter()
            .take(cap)
            .map(|c| match c {
                Change::Add(k, i) => format!("+{} {}", k.keyword(), name(*i)),
                Change::Remove(k, i) => format!("-{} {}", k.keyword(), i),
                c => match c.id() {
                    Some(i) => format!("{} {}", c.label(), name(i)),
                    None => c.label().to_string(),
                },
            })
            .collect();
        if self.changes.len() > cap {
            parts.push(format!("... +{} more", self.changes.len() - cap));
        }
        format!("rev {}->{}: {}", self.from, self.to, parts.join(", "))
    }

    fn merge(&mut self, other: &ChangeSet) {
        let mut seen: HashSet<Change> = self.changes.iter().copied().collect();
        for c in &other.changes {
            if seen.insert(*c) {
                self.changes.push(*c);
            }
        }
        self.to = other.to;
    }
}

fn diff_list<T: PartialEq>(
    kind: Kind,
    a: &[T],
    b: &[T],
    id: impl Fn(&T) -> Id,
    out: &mut Vec<Change>,
    mut changed: impl FnMut(&T, &T, &mut Vec<Change>),
) {
    let am: HashMap<Id, &T> = a.iter().map(|e| (id(e), e)).collect();
    let bs: HashSet<Id> = b.iter().map(&id).collect();
    for e in a {
        if !bs.contains(&id(e)) {
            out.push(Change::Remove(kind, id(e)));
        }
    }
    for e in b {
        match am.get(&id(e)) {
            None => out.push(Change::Add(kind, id(e))),
            Some(old) if *old != e => changed(old, e, out),
            _ => {}
        }
    }
}

/// Typed delta from `a` to `b`, matching entities by id.
///
/// ```
/// use kiln_ir::*;
/// let mut a = Scene::new("s");
/// let id = a.add_object(Object::new(Id(0), "A"));
/// let mut b = a.clone();
/// b.object_mut(id).unwrap().xf.pos = [1.0, 0.0, 0.0];
/// assert_eq!(diff(&a, &b).changes, vec![Change::Transform(id)]);
/// ```
pub fn diff(a: &Scene, b: &Scene) -> ChangeSet {
    let mut out = vec![];
    // every field by name, so that a new one cannot be forgotten here
    let Scene {
        name,
        rev: _,
        next_id: _,
        timeline:
            crate::Timeline {
                fps,
                start,
                end,
                shots,
            },
        render,
        world,
        ramps,
        materials,
        meshes,
        objects,
        skins,
        clips,
        lineart,
        textures,
        physics,
        code,
        tune,
        extras,
        mat_defs,
    } = a;
    if (name, extras, code, mat_defs) != (&b.name, &b.extras, &b.code, &b.mat_defs) {
        out.push(Change::Scene);
    }
    if (fps, start, end) != (&b.timeline.fps, &b.timeline.start, &b.timeline.end) {
        out.push(Change::Timeline);
    }
    if (render, tune) != (&b.render, &b.tune) {
        out.push(Change::Render);
    }
    if *world != b.world || *physics != b.physics {
        out.push(Change::World);
    }
    diff_list(
        Kind::Ramp,
        ramps,
        &b.ramps,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::Ramp(n.id)),
    );
    diff_list(
        Kind::Material,
        materials,
        &b.materials,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::Material(n.id)),
    );
    diff_list(
        Kind::Mesh,
        meshes,
        &b.meshes,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::Mesh(n.id)),
    );
    diff_list(
        Kind::Object,
        objects,
        &b.objects,
        |e| e.id,
        &mut out,
        |p, n, o| {
            if p.xf != n.xf {
                o.push(Change::Transform(n.id));
            }
            // anything but the place and the light or camera itself, whatever fields an object has
            let mut q = p.clone();
            q.xf = n.xf;
            q.kind = n.kind.clone();
            if matches!(n.kind, ObjKind::Camera(_)) {
                q.moves = n.moves.clone(); // the moves of a camera are told as a camera change below
            }
            let structural = q != *n;
            match (&p.kind, &n.kind) {
                (ObjKind::Light(x), ObjKind::Light(y)) if x != y => o.push(Change::Light(n.id)),
                (ObjKind::Camera(x), ObjKind::Camera(y)) if x != y || p.moves != n.moves => o.push(Change::Camera(n.id)),
                (x, y) if x != y || structural => o.push(Change::Object(n.id)),
                _ => {}
            }
            if structural && matches!(o.last(), Some(Change::Light(_) | Change::Camera(_))) {
                o.push(Change::Object(n.id));
            }
        },
    );
    diff_list(
        Kind::Skin,
        skins,
        &b.skins,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::Skin(n.id)),
    );
    diff_list(
        Kind::Clip,
        clips,
        &b.clips,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::Clip(n.id)),
    );
    diff_list(
        Kind::Shot,
        shots,
        &b.timeline.shots,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::Shot(n.id)),
    );
    diff_list(
        Kind::LineArt,
        lineart,
        &b.lineart,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::LineArt(n.id)),
    );
    diff_list(
        Kind::Texture,
        textures,
        &b.textures,
        |e| e.id,
        &mut out,
        |_, n, o| o.push(Change::Texture(n.id)),
    );
    ChangeSet {
        from: a.rev,
        to: b.rev,
        changes: out,
    }
}

/// Recent change sets, for `diff(rev_a, rev_b)` and `unchanged @rev N` answers.
///
/// # Undo (caller side)
/// `Scene` keeps no undo stack: undo belongs to whoever owns the edit loop (kiln-mcp's project,
/// a plugin host). The pattern is a ring of snapshots taken before each commit and
/// [`Tx::restore`] to go back, so an undo is itself a normal revision with a [`ChangeSet`]
/// (renderers apply it like any edit, and ids are never reused):
///
/// ```
/// use kiln_ir::*;
/// let mut s = Scene::new("s");
/// let mut undo: Vec<Scene> = vec![];
/// let mut hist = History::new(64);
/// undo.push(s.clone());
/// let mut tx = s.begin();
/// tx.add_object(Object::new(Id(0), "Cube")).unwrap();
/// hist.push(tx.commit().unwrap());
/// // undo: back to the snapshot, as revision 2
/// let snap = undo.pop().unwrap();
/// let mut tx = s.begin();
/// tx.restore(&snap);
/// let cs = tx.commit().unwrap();
/// assert_eq!((s.rev, s.objects.len(), cs.changes.len()), (2, 0, 1));
/// hist.push(cs);
/// assert!(hist.since(0).is_some());
/// ```
#[derive(Clone, Debug, Default)]
pub struct History {
    sets: VecDeque<ChangeSet>,
    cap: usize,
}

impl History {
    /// History keeping at most `cap` change sets.
    ///
    /// ```
    /// assert!(kiln_ir::History::new(64).since(0).is_some());
    /// ```
    pub fn new(cap: usize) -> History {
        History {
            sets: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    /// Record a committed change set (empty sets are ignored).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut h = History::new(4);
    /// h.push(ChangeSet { from: 0, to: 1, changes: vec![Change::World] });
    /// assert_eq!(h.since(0).unwrap().changes, vec![Change::World]);
    /// ```
    pub fn push(&mut self, cs: ChangeSet) {
        if cs.is_empty() {
            return;
        }
        if self.sets.len() == self.cap {
            self.sets.pop_front();
        }
        self.sets.push_back(cs);
    }

    /// Merged changes from `a` to `b` (`a <= b`); `None` if that span is no longer retained.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut h = History::new(4);
    /// h.push(ChangeSet { from: 0, to: 1, changes: vec![Change::World] });
    /// h.push(ChangeSet { from: 1, to: 2, changes: vec![Change::Render] });
    /// assert_eq!(h.diff(0, 2).unwrap().changes, vec![Change::World, Change::Render]);
    /// assert_eq!(h.diff(1, 2).unwrap().changes, vec![Change::Render]);
    /// ```
    pub fn diff(&self, a: u64, b: u64) -> Option<ChangeSet> {
        let mut cs = ChangeSet {
            from: a,
            to: a,
            changes: vec![],
        };
        if a == b {
            return Some(cs);
        }
        if a > b {
            return None;
        }
        let mut sets = self
            .sets
            .iter()
            .filter(|s| s.from >= a && s.to <= b)
            .peekable();
        if sets.peek().map(|s| s.from) != Some(a) {
            return None;
        }
        for s in sets {
            cs.merge(s);
        }
        (cs.to == b).then_some(cs)
    }

    /// Merged changes since `rev` up to the latest recorded revision.
    ///
    /// ```
    /// assert!(kiln_ir::History::new(4).since(5).unwrap().is_empty());
    /// ```
    pub fn since(&self, rev: u64) -> Option<ChangeSet> {
        let last = self.sets.back().map(|s| s.to).unwrap_or(rev).max(rev);
        self.diff(rev, last)
    }

    /// Has `id` changed since `rev`? `None` when unknown (history pruned).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut h = History::new(4);
    /// h.push(ChangeSet { from: 0, to: 1, changes: vec![Change::Transform(Id(3))] });
    /// assert_eq!(h.changed_since(0, Id(3)), Some(true));
    /// assert_eq!(h.changed_since(1, Id(3)), Some(false));
    /// ```
    pub fn changed_since(&self, rev: u64, id: Id) -> Option<bool> {
        self.since(rev).map(|cs| cs.touches(id))
    }
}

/// An open edit. Every change goes through one; `commit` validates, bumps `rev` and returns the
/// typed [`ChangeSet`]. Dropping without commit (or a failed commit) restores the scene.
pub struct Tx<'a> {
    scene: &'a mut Scene,
    before: Option<Scene>,
}

impl Scene {
    /// Start a transaction.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// tx.add_object(Object::new(Id(0), "Cube")).unwrap();
    /// let cs = tx.commit().unwrap();
    /// assert_eq!((cs.from, cs.to, s.rev), (0, 1, 1));
    /// ```
    pub fn begin(&mut self) -> Tx<'_> {
        let before = self.clone();
        Tx {
            scene: self,
            before: Some(before),
        }
    }

    /// Every reference in the scene as `(owner, target, field)`; the world is owner 0.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let a = s.add_object(Object::new(Id(0), "A"));
    /// let mut b = Object::new(Id(0), "B");
    /// b.parent = Some(a);
    /// let b = s.add_object(b);
    /// assert_eq!(s.refs(), vec![(b, a, "parent")]);
    /// ```
    pub fn refs(&self) -> Vec<(Id, Id, &'static str)> {
        let mut r = vec![];
        for m in &self.materials {
            if let Some(t) = m.toon {
                r.push((m.id, t, "toon"));
            }
        }
        for m in &self.meshes {
            r.extend(m.mats.iter().map(|&t| (m.id, t, "mat")));
        }
        for o in &self.objects {
            if let Some(p) = o.parent {
                r.push((o.id, p, "parent"));
            }
            if let Some(a) = o.armature {
                r.push((o.id, a, "armature"));
            }
            if let Some(p) = &o.phys {
                r.extend(
                    p.joints
                        .iter()
                        .filter_map(|j| Some((o.id, j.to?, "joint to"))),
                );
                if let Some(x) = &p.smoke {
                    r.extend(x.of().map(|t| (o.id, t, "smoke from")));
                }
                if let Some(x) = &p.liquid {
                    r.extend(x.of().map(|t| (o.id, t, "liquid in")));
                    r.extend(x.mat.map(|t| (o.id, t, "liquid mat")));
                }
                if let Some(x) = &p.water {
                    r.extend(x.floats.iter().map(|f| (o.id, f.obj, "float")));
                }
                if let Some(p) = &p.particles {
                    r.extend(p.from.of().map(|t| (o.id, t, "particles from")));
                    r.extend(p.inst.iter().map(|t| (o.id, *t, "particles inst")));
                    r.extend(p.mat.map(|t| (o.id, t, "particles mat")));
                    r.extend(
                        p.forces
                            .iter()
                            .filter_map(|f| Some((o.id, f.to?, "force to"))),
                    );
                }
            }
            r.extend(o.strands.iter().filter_map(|s| Some((o.id, s.mat?, "mat"))));
            r.extend(o.mats.iter().map(|&t| (o.id, t, "mat")));
            for m in &o.moves {
                r.extend(m.of.map(|f| (o.id, f, "move of")));
                r.extend(m.via.iter().filter_map(|v| match v {
                    crate::moves::Via::Obj(f) => Some((o.id, *f, "move via")),
                    _ => None,
                }));
            }
            match &o.kind {
                ObjKind::Mesh(mi) => {
                    r.push((o.id, mi.mesh, "mesh"));
                    if let Some(s) = mi.skin {
                        r.push((o.id, s, "skin"));
                    }
                    if let Some(ink) = mi.outline.as_ref().and_then(|ol| ol.ink) {
                        r.push((o.id, ink, "ink"));
                    }
                }
                ObjKind::Light(l) => r.extend(l.only.iter().map(|&t| (o.id, t, "only"))),
                ObjKind::Camera(c) => {
                    if let Some(f) = c.dof.as_ref().and_then(|d| d.focus_obj) {
                        r.push((o.id, f, "focus_obj"));
                    }
                    if let Some(crate::shot::Sharp::On(f)) = c.sharp {
                        r.push((o.id, f, "sharp"));
                    }
                    if let Some(t) = &c.shot {
                        r.extend(t.of.iter().map(|f| (o.id, *f, "shot of")));
                        r.extend(t.over.map(|f| (o.id, f, "shot over")));
                    }
                }
                _ => {}
            }
        }
        for s in &self.skins {
            r.extend(s.joints.iter().map(|&j| (s.id, j, "joints")));
            if let Some(root) = s.root {
                r.push((s.id, root, "root"));
            }
        }
        for c in &self.clips {
            r.extend(c.bind.iter().map(|(_, t)| (c.id, *t, "bind")));
            r.extend(c.tracks.iter().map(|t| (c.id, t.target, "track")));
        }
        for s in &self.timeline.shots {
            if let Some(c) = s.camera {
                r.push((s.id, c, "cam"));
            }
        }
        r.extend(self.world.fog_over.iter().map(|t| (Id(0), *t, "fog_over")));
        r
    }

    /// Check every IR invariant: unique ids and names, resolvable references of the right kind,
    /// no parent cycles, consistent tracks and frame ranges.
    ///
    /// ```
    /// let s = kiln_ir::Scene::new("s");
    /// assert!(s.validate().is_empty());
    /// ```
    pub fn validate(&self) -> Vec<Issue> {
        let mut out = vec![];
        let idx = self.index();
        let total: usize = Kind::ALL.iter().map(|&k| self.entities(k).count()).sum();
        if idx.by_id.len() != total {
            let mut seen = HashSet::new();
            for k in Kind::ALL {
                for (id, n) in self.entities(k) {
                    if !seen.insert(id) {
                        out.push(Issue::new(
                            format!("duplicate id {id} on {} '{n}'", k.keyword()),
                            "call canonical_ids()",
                        ));
                    }
                }
            }
        }
        for k in Kind::ALL {
            let mut names = HashSet::new();
            for (id, n) in self.entities(k) {
                if n.is_empty() {
                    out.push(Issue::new(
                        format!("{} {id} has an empty name", k.keyword()),
                        "give every entity a name",
                    ));
                } else if !names.insert(n) {
                    out.push(Issue::new(
                        format!("duplicate {} name '{n}'", k.keyword()),
                        format!("rename one, e.g. '{n}.001'"),
                    ));
                }
                if id.0 >= self.next_id {
                    out.push(Issue::new(
                        format!("id {id} >= next_id {}", self.next_id),
                        "allocate ids with alloc_id()",
                    ));
                }
            }
        }
        let want = |field: &str| match field {
            "toon" => Kind::Ramp,
            "mat" | "ink" | "particles mat" | "liquid mat" => Kind::Material,
            "mesh" => Kind::Mesh,
            "skin" => Kind::Skin,
            _ => Kind::Object,
        };
        for (owner, target, field) in self.refs() {
            let on = || match idx.by_id.get(&owner) {
                Some(&(k, _)) => format!(
                    "{} {}",
                    k.keyword(),
                    self.entities(k)
                        .find(|e| e.0 == owner)
                        .map(|e| e.1)
                        .unwrap_or("?")
                ),
                None => "world".into(),
            };
            match idx.by_id.get(&target) {
                None => out.push(Issue::new(
                    format!("{}: {field} refers to missing {target}", on()),
                    "fix or remove the reference",
                )),
                Some(&(k, _)) if k != want(field) => out.push(Issue::new(
                    format!(
                        "{}: {field} refers to a {}, not a {}",
                        on(),
                        k.keyword(),
                        want(field).keyword()
                    ),
                    "point it at the right kind of entity",
                )),
                Some(&(_, i))
                    if field == "cam" && !matches!(self.objects[i].kind, ObjKind::Camera(_)) =>
                {
                    out.push(Issue::new(
                        format!("{}: cam '{}' is not a camera", on(), self.objects[i].name),
                        "use a `cam` object",
                    ))
                }
                _ => {}
            }
        }
        let parent: HashMap<Id, Id> = self
            .objects
            .iter()
            .filter_map(|o| o.parent.map(|p| (o.id, p)))
            .collect();
        for o in &self.objects {
            let (mut cur, mut n) = (o.id, 0);
            while let Some(&p) = parent.get(&cur) {
                cur = p;
                n += 1;
                if p == o.id || n > parent.len() {
                    out.push(Issue::new(
                        format!("obj {}: parent cycle", o.name),
                        "break the cycle with parent=none",
                    ));
                    break;
                }
            }
        }
        for c in &self.clips {
            for t in &c.tracks {
                let per = if t.interp == Interp::Cubic { 3 } else { 1 };
                let w = t.width();
                let ok = !t.times.is_empty()
                    && t.values.len() == t.times.len() * w * per
                    && t.prop.width().is_none_or(|pw| pw == w)
                    && t.times.windows(2).all(|p| p[0] <= p[1]);
                if !ok {
                    out.push(Issue::new(
                        format!("clip {}: track {} has {} times / {} values", c.name, t.prop.key(), t.times.len(), t.values.len()),
                        "give each key `frame:v,..` with the property's width, in increasing frame order",
                    ));
                }
            }
        }
        let tl = &self.timeline;
        if tl.fps <= 0.0 || tl.start > tl.end {
            out.push(Issue::new(
                format!("timeline fps={} frames={}..{}", tl.fps, tl.start, tl.end),
                "fps > 0 and start <= end",
            ));
        }
        for s in &tl.shots {
            if s.start > s.end {
                out.push(Issue::new(
                    format!("shot {}: frames {}..{}", s.name, s.start, s.end),
                    "start <= end",
                ));
            }
        }
        out
    }
}

impl<'a> Tx<'a> {
    /// Read access to the scene being edited.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// assert_eq!(s.begin().get().name, "s");
    /// ```
    pub fn get(&self) -> &Scene {
        self.scene
    }

    /// Raw mutable access (validated at commit).
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let mut tx = s.begin();
    /// tx.scene().render.spp = 128;
    /// assert_eq!(tx.commit().unwrap().changes, vec![kiln_ir::Change::Render]);
    /// ```
    pub fn scene(&mut self) -> &mut Scene {
        self.scene
    }

    fn free_name(&self, kind: Kind, name: &str) -> Result<(), Issue> {
        if name.is_empty() {
            return Err(Issue::new(
                format!("empty {} name", kind.keyword()),
                "give it a name",
            ));
        }
        match self.scene.find(kind, name) {
            Some(_) => Err(Issue::new(
                format!("{} '{name}' already exists", kind.keyword()),
                format!("pick another name, e.g. '{name}.001'"),
            )),
            None => Ok(()),
        }
    }

    fn need(&self, id: Id, kind: Kind) -> Result<(), Issue> {
        match self.scene.index().by_id.get(&id) {
            Some(&(k, _)) if k == kind => Ok(()),
            _ => Err(Issue::new(
                format!("no {} with id {id}", kind.keyword()),
                "select it first",
            )),
        }
    }

    /// Add an object (fresh id; parent must exist).
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let mut tx = s.begin();
    /// assert!(tx.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A")).is_ok());
    /// assert!(tx.add_object(kiln_ir::Object::new(kiln_ir::Id(0), "A")).is_err());
    /// ```
    pub fn add_object(&mut self, o: Object) -> Result<Id, Issue> {
        self.free_name(Kind::Object, &o.name)?;
        if let Some(p) = o.parent {
            self.need(p, Kind::Object)?;
        }
        Ok(self.scene.add_object(o))
    }

    /// Add a material (fresh id).
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let mut tx = s.begin();
    /// tx.add_material(kiln_ir::Material::new(kiln_ir::Id(0), "wood")).unwrap();
    /// ```
    pub fn add_material(&mut self, mut m: Material) -> Result<Id, Issue> {
        self.free_name(Kind::Material, &m.name)?;
        m.id = self.scene.alloc_id();
        self.scene.materials.push(m);
        Ok(self.scene.materials.last().unwrap().id)
    }

    /// Add a mesh (fresh id).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// let m = Mesh { id: Id(0), name: "box".into(), src: MeshSrc::Prim(Prim::default_of("cube").unwrap()), mats: vec![], targets: vec![], extras: Extras::new() };
    /// tx.add_mesh(m).unwrap();
    /// ```
    pub fn add_mesh(&mut self, mut m: Mesh) -> Result<Id, Issue> {
        self.free_name(Kind::Mesh, &m.name)?;
        m.id = self.scene.alloc_id();
        self.scene.meshes.push(m);
        Ok(self.scene.meshes.last().unwrap().id)
    }

    /// Add a colour ramp (fresh id).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// tx.add_ramp(Ramp { id: Id(0), name: "bands".into(), interp: RampInterp::Constant, stops: vec![] }).unwrap();
    /// ```
    pub fn add_ramp(&mut self, mut r: Ramp) -> Result<Id, Issue> {
        self.free_name(Kind::Ramp, &r.name)?;
        r.id = self.scene.alloc_id();
        self.scene.ramps.push(r);
        Ok(self.scene.ramps.last().unwrap().id)
    }

    /// Add an animation clip (fresh id).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// tx.add_clip(Clip { id: Id(0), name: "move".into(), src: None, bind: vec![], tracks: vec![], extras: Extras::new() }).unwrap();
    /// ```
    pub fn add_clip(&mut self, mut c: Clip) -> Result<Id, Issue> {
        self.free_name(Kind::Clip, &c.name)?;
        c.id = self.scene.alloc_id();
        self.scene.clips.push(c);
        Ok(self.scene.clips.last().unwrap().id)
    }

    /// Add a shot (fresh id).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// tx.add_shot(Shot { id: Id(0), name: "a".into(), start: 0, end: 10, camera: None, ext: None, extras: Extras::new() }).unwrap();
    /// ```
    pub fn add_shot(&mut self, mut sh: Shot) -> Result<Id, Issue> {
        self.free_name(Kind::Shot, &sh.name)?;
        sh.id = self.scene.alloc_id();
        self.scene.timeline.shots.push(sh);
        Ok(self.scene.timeline.shots.last().unwrap().id)
    }

    /// Remove an entity nothing refers to. Objects with children: use [`Tx::remove_tree`].
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let id = s.add_object(Object::new(Id(0), "A"));
    /// let mut tx = s.begin();
    /// assert_eq!(tx.remove(id).unwrap(), Kind::Object);
    /// ```
    pub fn remove(&mut self, id: Id) -> Result<Kind, Issue> {
        let (kind, i) = *self
            .scene
            .index()
            .by_id
            .get(&id)
            .ok_or_else(|| Issue::new(format!("no entity {id}"), "check the id"))?;
        let users: Vec<String> = self
            .scene
            .refs()
            .into_iter()
            .filter(|r| r.1 == id && r.0 != id)
            .map(|r| {
                format!(
                    "{} ({})",
                    self.scene.name_of(r.0).map(|x| x.1).unwrap_or("world"),
                    r.2
                )
            })
            .collect();
        if !users.is_empty() {
            return Err(Issue::new(
                format!("{} is still used by {}", id, users.join(", ")),
                "remove or repoint those references first",
            ));
        }
        let s = &mut *self.scene;
        match kind {
            Kind::Ramp => drop(s.ramps.remove(i)),
            Kind::Material => drop(s.materials.remove(i)),
            Kind::Mesh => drop(s.meshes.remove(i)),
            Kind::Object => drop(s.objects.remove(i)),
            Kind::Skin => drop(s.skins.remove(i)),
            Kind::Clip => drop(s.clips.remove(i)),
            Kind::Shot => drop(s.timeline.shots.remove(i)),
            Kind::LineArt => drop(s.lineart.remove(i)),
            Kind::Texture => drop(s.textures.remove(i)),
        }
        Ok(kind)
    }

    /// Remove an object and all its descendants; returns how many objects went.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let a = s.add_object(Object::new(Id(0), "A"));
    /// let mut b = Object::new(Id(0), "B");
    /// b.parent = Some(a);
    /// s.add_object(b);
    /// let mut tx = s.begin();
    /// assert_eq!(tx.remove_tree(a).unwrap(), 2);
    /// ```
    pub fn remove_tree(&mut self, id: Id) -> Result<usize, Issue> {
        self.need(id, Kind::Object)?;
        let mut doomed = HashSet::from([id]);
        loop {
            let before = doomed.len();
            for o in &self.scene.objects {
                if o.parent.is_some_and(|p| doomed.contains(&p)) {
                    doomed.insert(o.id);
                }
            }
            if doomed.len() == before {
                break;
            }
        }
        self.scene.objects.retain(|o| !doomed.contains(&o.id));
        Ok(doomed.len())
    }

    /// Rename an entity (names are unique per kind). Renaming an object keeps glTF animation
    /// channels bound: clips that reference an asset get a `bind` entry from the old name.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let id = s.add_object(Object::new(Id(0), "A"));
    /// let mut tx = s.begin();
    /// tx.rename(id, "B").unwrap();
    /// assert_eq!(tx.commit().unwrap().changes, vec![Change::Object(id)]);
    ///
    /// let cid = s.alloc_id();
    /// let src = Some(AssetRef::parse("a.glb#anim:Walk"));
    /// s.clips.push(Clip { id: cid, name: "walk".into(), src, bind: vec![], tracks: vec![], extras: Extras::new() });
    /// let mut tx = s.begin();
    /// tx.rename(id, "C").unwrap();
    /// tx.commit().unwrap();
    /// assert_eq!(s.clips[0].bind, vec![("B".to_string(), id)]);
    /// ```
    pub fn rename(&mut self, id: Id, name: &str) -> Result<(), Issue> {
        let (kind, i) = *self
            .scene
            .index()
            .by_id
            .get(&id)
            .ok_or_else(|| Issue::new(format!("no entity {id}"), "check the id"))?;
        self.free_name(kind, name)?;
        let s = &mut *self.scene;
        let slot = match kind {
            Kind::Ramp => &mut s.ramps[i].name,
            Kind::Material => &mut s.materials[i].name,
            Kind::Mesh => &mut s.meshes[i].name,
            Kind::Object => &mut s.objects[i].name,
            Kind::Skin => &mut s.skins[i].name,
            Kind::Clip => &mut s.clips[i].name,
            Kind::Shot => &mut s.timeline.shots[i].name,
            Kind::LineArt => &mut s.lineart[i].name,
            Kind::Texture => &mut s.textures[i].name,
        };
        let old = std::mem::replace(slot, name.into());
        if kind == Kind::Object {
            for c in s.clips.iter_mut().filter(|c| c.src.is_some()) {
                if !c.bind.iter().any(|b| b.1 == id) {
                    c.bind.push((old.clone(), id));
                }
            }
        }
        Ok(())
    }

    /// Linked duplicate of an object: same data (mesh, light, camera, skin, outline), parent, tags
    /// and local transform, under a new unique `name`; returns its id. Children stay with the
    /// original and clip tracks are not copied (the copy does not animate).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let a = s.add_object(Object::new(Id(0), "A"));
    /// let mut tx = s.begin();
    /// let b = tx.duplicate(a, "A.001").unwrap();
    /// assert!(tx.duplicate(a, "A.001").is_err());
    /// assert_eq!(tx.commit().unwrap().changes, vec![Change::Add(Kind::Object, b)]);
    /// assert_eq!(s.object(b).unwrap().xf, s.object(a).unwrap().xf);
    /// ```
    pub fn duplicate(&mut self, id: Id, name: &str) -> Result<Id, Issue> {
        self.need(id, Kind::Object)?;
        self.free_name(Kind::Object, name)?;
        let mut o = self.scene.object(id).cloned().expect("checked");
        o.name = name.to_string();
        Ok(self.scene.add_object(o))
    }

    /// Place an object so its world position is `pos` (local rotation and scale kept; the
    /// parent's world matrix is inverted).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut p = Object::new(Id(0), "P");
    /// p.xf.pos = [1.0, 0.0, 0.0];
    /// p.xf.scale = [2.0, 2.0, 2.0];
    /// let p = s.add_object(p);
    /// let mut c = Object::new(Id(0), "C");
    /// c.parent = Some(p);
    /// let c = s.add_object(c);
    /// let mut tx = s.begin();
    /// tx.set_world_pos(c, [3.0, 0.0, 1.0]).unwrap();
    /// tx.commit().unwrap();
    /// assert_eq!(s.object(c).unwrap().xf.pos, [1.0, 0.0, 0.5]);
    /// assert_eq!(s.world_matrices()[&c][0][3], 3.0);
    /// ```
    pub fn set_world_pos(&mut self, id: Id, pos: [f64; 3]) -> Result<(), Issue> {
        let local = self.to_local(id)?;
        let p = crate::math::mat4_point(&local, pos);
        self.object(id)?.xf.pos = [p[0] as f32, p[1] as f32, p[2] as f32];
        Ok(())
    }

    /// Set an object's world transform (decomposed into the local TRS under its parent; shear
    /// from a non-uniformly scaled, rotated parent is lost).
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut p = Object::new(Id(0), "P");
    /// p.xf.rot = [0.0, 0.0, std::f32::consts::FRAC_PI_2];
    /// let p = s.add_object(p);
    /// let mut c = Object::new(Id(0), "C");
    /// c.parent = Some(p);
    /// let c = s.add_object(c);
    /// let w = Transform { pos: [0.0, 2.0, 0.0], ..Default::default() };
    /// let mut tx = s.begin();
    /// tx.set_world_xf(c, &w).unwrap();
    /// tx.commit().unwrap();
    /// let m = s.world_matrices()[&c];
    /// assert!((m[1][3] - 2.0).abs() < 1e-6 && (m[0][0] - 1.0).abs() < 1e-6);
    /// ```
    pub fn set_world_xf(&mut self, id: Id, world: &Transform) -> Result<(), Issue> {
        use crate::math::*;
        let local = mat4_mul(&self.to_local(id)?, &world.matrix());
        let (t, q, sc) = mat4_decompose(&local);
        let e = quat_to_euler(q);
        let f = |v: [f64; 3]| [v[0] as f32, v[1] as f32, v[2] as f32];
        self.object(id)?.xf = Transform {
            pos: f(t),
            rot: f(e),
            scale: f(sc),
        };
        Ok(())
    }

    /// World -> parent-local matrix of an object (identity without a parent).
    fn to_local(&self, id: Id) -> Result<crate::math::Mat4, Issue> {
        self.need(id, Kind::Object)?;
        let Some(p) = self.scene.object(id).and_then(|o| o.parent) else {
            return Ok(crate::math::IDENTITY);
        };
        let pw = self
            .scene
            .world_matrices()
            .get(&p)
            .copied()
            .unwrap_or(crate::math::IDENTITY);
        crate::math::mat4_affine_inverse(&pw).ok_or_else(|| {
            Issue::new(
                format!("parent of {id} has a zero scale"),
                "give the parent a non-zero scale first",
            )
        })
    }

    /// Replace the scene's content with `snap` (an earlier clone): undo. `rev` stays this
    /// transaction's, and `next_id` never goes back, so ids are not reused. See [`History`].
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let snap = s.clone();
    /// s.add_object(Object::new(Id(0), "A"));
    /// let mut tx = s.begin();
    /// tx.restore(&snap);
    /// tx.commit().unwrap();
    /// assert!(s.objects.is_empty() && s.next_id == 2);
    /// ```
    pub fn restore(&mut self, snap: &Scene) {
        let (rev, next) = (self.scene.rev, self.scene.next_id);
        *self.scene = snap.clone();
        self.scene.rev = rev;
        self.scene.next_id = next.max(snap.next_id);
    }

    /// Set an object's local transform.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let id = s.add_object(Object::new(Id(0), "A"));
    /// let mut tx = s.begin();
    /// tx.set_xf(id, Transform { pos: [0.0, 0.0, 1.0], ..Default::default() }).unwrap();
    /// assert_eq!(tx.commit().unwrap().changes, vec![Change::Transform(id)]);
    /// ```
    pub fn set_xf(&mut self, id: Id, xf: Transform) -> Result<(), Issue> {
        self.object(id)?.xf = xf;
        Ok(())
    }

    /// Mutable object.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let id = s.add_object(Object::new(Id(0), "A"));
    /// s.begin().object(id).unwrap().visible = false; // dropped: rolled back
    /// assert!(s.objects[0].visible);
    /// ```
    pub fn object(&mut self, id: Id) -> Result<&mut Object, Issue> {
        self.scene
            .object_mut(id)
            .ok_or_else(|| Issue::new(format!("no obj with id {id}"), "select it first"))
    }

    /// Mutable material.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let mut tx = s.begin();
    /// let id = tx.add_material(Material::new(Id(0), "m")).unwrap();
    /// tx.material(id).unwrap().rough = 0.2;
    /// ```
    pub fn material(&mut self, id: Id) -> Result<&mut Material, Issue> {
        self.scene
            .materials
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or_else(|| Issue::new(format!("no mat with id {id}"), "select it first"))
    }

    /// Validate, bump `rev` (if anything changed) and return the change set.
    /// On failure the scene is restored and the issues are returned.
    ///
    /// ```
    /// let mut s = kiln_ir::Scene::new("s");
    /// let cs = s.begin().commit().unwrap();
    /// assert!(cs.is_empty() && s.rev == 0);
    /// ```
    pub fn commit(mut self) -> Result<ChangeSet, Vec<Issue>> {
        let issues = self.scene.validate();
        if !issues.is_empty() {
            return Err(issues);
        }
        let before = self.before.take().expect("open transaction");
        let mut cs = diff(&before, self.scene);
        self.scene.rev = if cs.is_empty() {
            before.rev
        } else {
            before.rev + 1
        };
        cs.from = before.rev;
        cs.to = self.scene.rev;
        Ok(cs)
    }
}

impl Drop for Tx<'_> {
    fn drop(&mut self) {
        if let Some(b) = self.before.take() {
            *self.scene = b;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene() -> (Scene, Id, Id) {
        let mut s = Scene::new("t");
        let mut tx = s.begin();
        let m = tx.add_material(Material::new(Id(0), "wood")).unwrap();
        let mesh = tx
            .add_mesh(Mesh {
                id: Id(0),
                name: "box".into(),
                src: MeshSrc::Prim(Prim::default_of("cube").unwrap()),
                mats: vec![m],
                targets: vec![],
                extras: Extras::new(),
            })
            .unwrap();
        let mut o = Object::new(Id(0), "Box");
        o.kind = ObjKind::Mesh(MeshInst {
            mesh,
            skin: None,
            morph: vec![],
            outline: None,
        });
        let o = tx.add_object(o).unwrap();
        tx.commit().unwrap();
        (s, m, o)
    }

    #[test]
    fn commit_and_history() {
        let (mut s, m, o) = scene();
        assert_eq!(s.rev, 1);
        let mut h = History::new(8);
        let mut tx = s.begin();
        tx.material(m).unwrap().base = [1.0, 0.0, 0.0, 1.0];
        tx.set_xf(
            o,
            Transform {
                pos: [0.0, 0.0, 1.0],
                ..Default::default()
            },
        )
        .unwrap();
        let cs = tx.commit().unwrap();
        assert_eq!(cs.changes, vec![Change::Material(m), Change::Transform(o)]);
        h.push(cs);
        assert_eq!(h.changed_since(1, o), Some(true));
        assert_eq!(h.changed_since(2, o), Some(false));
        assert_eq!(h.diff(0, 2), None);
    }

    #[test]
    fn a_particle_system_may_name_a_material() {
        let (mut s, m, o) = scene();
        let set = |id: Id| {
            let p = crate::particles::Particles {
                mat: Some(id),
                ..Default::default()
            };
            Some(Box::new(crate::phys::Phys {
                particles: Some(Box::new(p)),
                ..Default::default()
            }))
        };
        s.object_mut(o).unwrap().phys = set(m);
        assert!(s.validate().is_empty(), "{:?}", s.validate());
        s.object_mut(o).unwrap().phys = set(o);
        assert!(s.validate()[0]
            .msg
            .contains("particles mat refers to a obj"));
    }

    #[test]
    fn invalid_commit_rolls_back() {
        let (mut s, m, o) = scene();
        let before = s.clone();
        let mut tx = s.begin();
        tx.object(o).unwrap().parent = Some(m);
        let err = tx.commit().unwrap_err();
        assert!(err[0].msg.contains("parent refers to a mat"), "{err:?}");
        assert_eq!(s, before);
    }

    #[test]
    fn remove_checks_users() {
        let (mut s, m, o) = scene();
        let mut tx = s.begin();
        assert!(tx.remove(m).unwrap_err().msg.contains("still used by box"));
        tx.remove(o).unwrap();
        let cs = tx.commit().unwrap();
        assert_eq!(cs.changes, vec![Change::Remove(Kind::Object, o)]);
    }

    #[test]
    fn a_material_or_pose_of_its_own_is_a_change() {
        let mut s = Scene::new("t");
        let id = s.add_object(Object::new(Id(0), "Mug"));
        let mut b = s.clone();
        b.objects[0].mats = vec![Id(9)];
        assert_eq!(diff(&s, &b).changes, vec![Change::Object(id)]);
        let mut b = s.clone();
        b.objects[0].pose = Some(Transform::default());
        assert_eq!(diff(&s, &b).changes, vec![Change::Object(id)]);
    }

    #[test]
    fn light_and_structural_changes() {
        let mut s = Scene::new("t");
        let mut o = Object::new(Id(0), "Sun");
        o.kind = ObjKind::Light(Light::new(LightKind::Sun));
        let id = s.add_object(o);
        let mut b = s.clone();
        if let ObjKind::Light(l) = &mut b.objects[0].kind {
            l.power = 2000.0;
        }
        b.objects[0].visible = false;
        assert_eq!(
            diff(&s, &b).changes,
            vec![Change::Light(id), Change::Object(id)]
        );
    }
}
