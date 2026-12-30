//! A project: one `.kiln` scene file, its IR + history and snapshots, oracle caches, and the
//! `PROJECT.kiln.md` state file written on every commit.
use crate::filetext;
use crate::out::{self, ToolError};
use crate::text::{self, Key, Stmt};
use crate::view::View;
use kiln_ir::*;
use kiln_lang::keys::Shape;
use kiln_oracle::{self as oracle, report, Anim, CamView, Geo, MeshCache, Support};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Snapshots kept for `since` and `undo`.
pub const KEEP: usize = 64;
/// State file name (next to the scene file).
pub const STATE: &str = "PROJECT.kiln.md";
/// Lint lines an `edit` may add (the last one says how many were cut).
pub const LINT_LINES: usize = 6;
/// Objects made by `code` blocks that one edit checks, spread evenly over all of them.
const LINT_MADE: usize = 64;

/// What [`Project::state`] keeps.
pub(crate) struct State {
    scene: Scene,
    seq: kiln_ir::seq::Sequence,
    hist: History,
    snaps: VecDeque<Snap>,
    log: Vec<String>,
    findings: Vec<String>,
    unsaved: Option<Unsaved>,
    back: Option<(Arc<str>, bool)>,
    taken: Vec<u64>,
}

/// An open scene file.
pub struct Project {
    pub path: PathBuf,
    pub dir: PathBuf,
    pub scene: Scene,
    /// The video edit next to the scene (`seq`/`strip`/`sound` lines; empty for a plain scene).
    pub seq: kiln_ir::seq::Sequence,
    /// Decoded sound files of the edit (`crate::seqcheck`).
    pub audio: crate::seqcheck::AudioCache,
    pub hist: History,
    snaps: VecDeque<Snap>,
    /// The file as last read or written.
    disk: String,
    /// Revision at which somebody else last changed the file, if only its comments.
    hand: u64,
    /// The file `undo` goes back to, for the next `save`; `true`: nobody else has changed it since.
    back: Option<(Arc<str>, bool)>,
    /// Revisions that somebody else made in the file.
    foreign: Vec<u64>,
    /// Those that the `undo` at work takes back.
    taken: Vec<u64>,
    /// The next `save` may write the whole file.
    anew: bool,
    /// Kiln made this scene and has not said how it gets best quality ([`Project::best`]).
    fresh: bool,
    /// Said what an unknown licence of a picture means.
    licence: bool,
    /// Models from before see-through ones were known, that a reply has named ([`Project::solid`]).
    solid: HashSet<String>,
    /// Said that there is no place for a lock.
    alone: bool,
    /// The revision before the file was last written anew, and where that text is.
    rewrite: Option<(u64, String)>,
    /// Whose edits these are ([`Project::recall`]); empty: no history is kept for a later session.
    who: String,
    /// Outputs of this scene that Kiln named ([`Project::free`]).
    made: Vec<PathBuf>,
    /// Commits that no `save` has written yet.
    unsaved: Option<Unsaved>,
    /// The revision that the last edit, an `undo`, goes back to.
    pub went_to: Option<u64>,
    /// Lines for the end of the reply (`take_said`).
    said: Vec<String>,
    /// `rev N: summary`, oldest first.
    pub log: Vec<String>,
    /// Findings of the last commit (open issues).
    pub findings: Vec<String>,
    cache: MeshCache,
    anims: Vec<(u64, Arc<Anim>)>,
    geos: Vec<(u64, i32, Arc<Geo>)>,
    /// The simulated scene of a revision (`crate::baked`).
    bake: Option<(u64, crate::baked::Bake)>,
    /// Simulations at work, and the one that failed last.
    running: Vec<crate::baked::Running>,
    unbaked: Option<(u64, ToolError)>,
    /// A simulation too slow to run after every edit.
    slow: bool,
    /// What the last dry edit would have made ([`Project::tried`]).
    trial: Option<Scene>,
    /// `save lib=` lines of the last edit: they wait until the scene is saved ([`Project::apply`]).
    puts: Vec<(usize, crate::library::Put)>,
    /// Kinds of lines this scene uses (`guide/first.md`); of a new one none, whatever it starts with.
    kinds: HashSet<String>,
    rigs: crate::riglower::RigCache,
    /// Look presets on edits (`look::preset_stmts`); the server sets it from its config.
    pub looks: bool,
    /// The CC0 asset library (`crate::assets`); the server sets it from its config.
    pub assets: Arc<crate::assets::Lib>,
}

/// Simulations at a time.
const SIMS: usize = 2;

/// How long an edit waits for the simulation of its bodies.
const AFTER_EDIT: Duration = Duration::from_secs(3);

/// Revision of a scene that is only tried out.
const TRIAL: u64 = u64::MAX;

/// A revision: its printed form, and the file as it was then.
#[derive(Clone)]
struct Snap {
    rev: u64,
    text: Arc<str>,
    file: Arc<str>,
}

/// What a `save` that fails goes back to.
#[derive(Clone)]
struct Unsaved {
    scene: Scene,
    seq: kiln_ir::seq::Sequence,
    findings: Vec<String>,
    log: usize,
    sets: Vec<ChangeSet>,
}

/// An `add asset=` waiting for its placement (after the parse).
#[derive(Clone, Debug, Default)]
pub struct AssetAdd {
    name: String,
    id: String,
    title: String,
    at: [f32; 2],
    z: Option<f32>,
    /// `at=` was written.
    put: bool,
    on: Option<String>,
    dims: Vec<f32>,
    new_bytes: u64,
    /// How this copy differs from the first ([`crate::dress`]).
    variant: String,
}

/// Where a model was set down, and the reply line that says so.
struct Placed {
    name: String,
    note: usize,
    bottom: [f32; 3],
    pos: [f32; 3],
    parent: Option<Id>,
}

impl Placed {
    /// A later `obj <Model> pos=..` of the same edit moved it: the line says where it is now.
    fn moved(&self, s: &Scene, notes: &mut [String]) {
        let Some(o) = s.objects.iter().find(|o| o.name == self.name) else {
            return;
        };
        let at = [0, 1, 2].map(|k| self.bottom[k] + o.xf.pos[k] - self.pos[k]);
        let now = if o.parent != self.parent {
            // (in the parent's space)
            String::new()
        } else {
            format!(", bottom at {}", spot(at))
        };
        let was = format!(", bottom at {}", spot(self.bottom));
        notes[self.note] = notes[self.note].replacen(&was, &now, 1);
    }
}

/// `1,2,0.5`.
fn spot(p: [f32; 3]) -> String {
    p.map(|x| report::num(x as f64, 3)).join(",")
}

/// A committed edit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Committed {
    pub rev: u64,
    pub summary: String,
    pub findings: Vec<String>,
    /// Objects whose placement or geometry changed.
    pub touched: Vec<Id>,
    /// Everything that changed, in any way.
    pub changed: Vec<Id>,
    /// Objects added from the parts catalog (`add part=`).
    pub parts: Vec<String>,
    /// What `fit` / `bind` did ([`crate::rigbind`]).
    pub notes: Vec<String>,
}

fn err_open(p: &Path, e: impl std::fmt::Display) -> ToolError {
    ToolError::new(
        "E_OPEN",
        format!("{}: {e}", p.display()),
        "pass a .kiln, .glb or .gltf path (relative to the server's directory)",
    )
}

/// Canonical text as agents read it: no `kiln 1` header, no `rev=` on the scene line (the
/// revision is in every tool header instead).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene a rev=3\n").unwrap();
/// let b = kiln_mcp::project::body(&kiln_lang::print(&s));
/// assert_eq!(b[0], "scene a");
/// assert!(!b.iter().any(|l| l == "kiln 1"));
/// ```
pub fn body(txt: &str) -> Vec<String> {
    kiln_lang::code::fold(txt)
        .lines()
        .filter(|l| !l.is_empty() && *l != "kiln 1")
        .map(|l| {
            if l.starts_with("scene ") {
                l.split(' ')
                    .filter(|w| !w.starts_with("rev="))
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                l.to_string()
            }
        })
        .collect()
}

/// Metres across one whole picture on `o`, when its picture coordinates say so and not its size: `uv=box`, or a shape of
/// `geo` (curve, lathe, loft ..), whose coordinates are metres.
pub(crate) fn picture_metres(o: &Object) -> Option<f32> {
    match o.uv {
        Some(UvMap::Box(size)) => Some(size),
        None => o.geo.as_deref().and_then(kiln_geo::curves::of).map(|_| o.xf.scale.iter().fold(0f32, |m, s| m.max(s.abs()))),
        _ => None,
    }
}

/// Is `mat` the bark of `o`, a tree, bush or trunk? Pictures go round its wood, [`kiln_parts::bark::METRES`] across.
pub(crate) fn is_bark(s: &Scene, o: &Object, mat: Id) -> bool {
    let ObjKind::Mesh(m) = &o.kind else { return false };
    let Some(mesh) = s.mesh(m.mesh) else { return false };
    let part = mesh.extras.get("part").and_then(|v| v.as_str()).unwrap_or("");
    let slots = mesh.extras.get("slots").and_then(|v| v.as_array());
    let mats = if o.mats.is_empty() { &mesh.mats } else { &o.mats };
    ["tree?", "bush?", "trunk?"].iter().any(|p| part.starts_with(p))
        && slots.is_some_and(|l| l.iter().zip(mats).any(|(n, m)| n == "bark" && *m == mat))
}

impl Project {
    /// Open a `.kiln` file, or import a `.glb`/`.gltf` into `<stem>.kiln` next to it (an existing
    /// `<stem>.kiln` is opened instead). Restores the revision from `PROJECT.kiln.md` when the
    /// scene is unchanged since it was written.
    pub fn open(path: &Path) -> Result<(Project, String), ToolError> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let mut note = String::new();
        let mut new = false;
        let kiln = if crate::filein::opens(path) {
            let k = path.with_extension("kiln");
            if k.exists() {
                note = format!(" (opened existing {})", file_name(&k));
            } else {
                let dir = path.parent().unwrap_or(Path::new("."));
                let extras = [
                    dir.join(format!("{}.extras.json", stem(path))),
                    dir.join("extras.json"),
                ]
                .into_iter()
                .find(|p| p.exists())
                .and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|t| serde_json::from_str(&t).ok());
                let opts = kiln_io::import::ImportOpts {
                    asset_ref: file_name(path),
                    extras,
                    base: Some(dir.to_path_buf()),
                    name: None,
                };
                let mut imp =
                    kiln_io::convert::import_file(path, &opts, Default::default()).map_err(|e| err_open(path, e))?;
                let gloss = kiln_io::gloss::after_import(&mut imp);
                std::fs::write(&k, kiln_lang::print(&imp.scene)).map_err(|e| err_open(&k, e))?;
                note = format!(" (imported to {})", file_name(&k));
                note += &dropped_note(&imp.reasons());
                note += &gloss.map_or(String::new(), |g| format!("; {g}"));
            }
            k
        } else {
            // missing for a moment while an editor saves is not missing
            let gone = ext == "kiln" && matches!(filetext::settled(path, ""), Ok(None));
            if gone {
                new = true;
                // a new name starts a scene: camera + key light, so a preview works at once
                let f = std::fs::File::create_new(path);
                f.and_then(|mut f| f.write_all(new_scene(&stem(path)).as_bytes()))
                    .map_err(|e| err_open(path, e))?;
                note = " (new scene: cam + light, fast; add parts with edit `add part=`)".into();
            }
            path.to_path_buf()
        };
        let kept = kept_state(&kiln);
        let known = kept.as_ref().and_then(|k| k["bytes"].as_u64());
        let src = std::fs::read_to_string(&kiln).map_err(|e| err_open(&kiln, e))?;
        let src = match src.trim().is_empty() {
            // somebody may be writing it; a file that Kiln knows with a scene in it is not taken as empty
            true => {
                let was = known.map_or("", |_| "scene");
                let t = filetext::settled(&kiln, was).map_err(|d| denied(&file_name(&kiln), d))?;
                t.unwrap_or_default()
            }
            false => src,
        };
        let kinds = match new {
            true => HashSet::new(),
            false => crate::guide::kinds(&text::statements(&src)),
        };
        let doc = kiln_lang::seq::parse_doc(&src).map_err(|es| {
            let e = &es[0];
            ToolError::new(
                "E_OPEN",
                format!("{}:{}:{}: {}", file_name(&kiln), e.line, e.col, e.msg),
                e.hint.clone(),
            )
        })?;
        // a sequencer-only file edits around an empty scene named after the file
        let mut scene = match doc.scene {
            Some(s) => s,
            None => Scene::new(&stem(&kiln)),
        };
        let seq = doc.seq;
        let dir = kiln
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf();
        let canon = doc_text(&scene, &seq);
        let mut log = vec![];
        let hash = format!("{:016x}", out::fnv(&filetext::plain(&canon)));
        if let Some(k) = &kept {
            scene.rev = k["rev"].as_u64().unwrap_or(0);
            let old = k["log"].as_array().into_iter().flatten();
            log = old.filter_map(|l| l.as_str().map(String::from)).collect();
            if k["hash"].as_str() == Some(hash.as_str()) {
                note += &format!(" (state restored from {STATE})");
            } else {
                scene.rev += 1;
                let what = "changed outside while Kiln did not run";
                log.push(format!("rev {}: {what}", scene.rev));
                note += &format!(" ({what}: now rev {})", scene.rev);
            }
        } else if let Some((rev, l)) = old_state(&dir, &file_name(&kiln), &hash, &canon) {
            (scene.rev, log) = (rev, l);
            note += &format!(" (state restored from {STATE})");
        } else if !new {
            // pictures of an earlier state keep their names
            scene.rev = scene.rev.max(last_render(&dir));
        }
        let made = kept.iter().flat_map(|k| k["made"].as_array()).flatten();
        let made = made.filter_map(|p| Some(dir.join(p.as_str()?))).collect();
        let rewrite = kept.as_ref().and_then(|k| {
            let (r, f) = (&k["rewrite"]["rev"], &k["rewrite"]["file"]);
            Some((r.as_u64()?, f.as_str()?.to_string()))
        });
        kiln_io::tex2d::write_all(&scene, &dir)
            .map_err(|e| ToolError::new("E_TEX", e, "check the scene folder is writable"))?;
        let mut p = Project {
            cache: MeshCache::new(&dir),
            path: kiln,
            dir,
            seq,
            audio: Default::default(),
            hist: History::new(KEEP),
            snaps: VecDeque::new(),
            disk: String::new(),
            hand: 0,
            back: None,
            foreign: vec![],
            taken: vec![],
            anew: false,
            fresh: new || kept.as_ref().is_some_and(|k| k["fresh"] == true),
            licence: false,
            solid: HashSet::new(),
            alone: false,
            rewrite,
            who: String::new(),
            made,
            unsaved: None,
            went_to: None,
            said: vec![],
            log,
            findings: vec![],
            anims: vec![],
            geos: vec![],
            bake: None,
            running: vec![],
            unbaked: None,
            slow: false,
            trial: None,
            puts: vec![],
            kinds,
            rigs: Default::default(),
            looks: false,
            assets: Arc::new(crate::assets::Lib::from_env()),
            scene,
        };
        // as printed now: the state file may have given it a later revision
        let canon = p.text();
        p.keep(canon, src);
        // `undo` of a file that was written anew works in a later session too
        if let Some((rev, f)) = p.rewrite.clone().filter(|r| r.0 < p.scene.rev) {
            let file = std::fs::read_to_string(p.dir.join(f)).ok();
            let text = file.as_ref().and_then(|t| {
                let d = kiln_lang::seq::parse_doc(t).ok()?;
                Some(doc_text(
                    &d.scene.unwrap_or_else(|| Scene::new(&p.scene.name)),
                    &d.seq,
                ))
            });
            if let (Some(file), Some(text)) = (file, text) {
                p.snaps.push_front(Snap {
                    rev,
                    text: text.into(),
                    file: file.into(),
                });
            }
        }
        // a first look at a file writes nothing; one that Kiln knows is known by its new number from now on
        if kept.is_some_and(|k| k["hash"].as_str() != Some(hash.as_str())) {
            p.write_kept();
        }
        Ok((p, note))
    }

    /// The revisions of earlier sessions, for `undo`: from `.kiln/<file>.undo`. The edits of `who` count as the caller's
    /// own, all others as changed outside. Every `save` from now on writes the history.
    pub fn recall(&mut self, who: &str) {
        self.who = who.to_string();
        let now = self.scene.rev;
        let mut past = past(&self.path);
        let anew = match past.last() {
            Some(p) if p.snap.rev == now && *p.snap.text == *self.text() => {
                if *p.snap.file != *self.disk {
                    self.hand = now;
                }
                if p.by != who {
                    self.foreign.push(now);
                }
                past.pop();
                false
            }
            Some(p) if p.snap.rev + 1 == now => {
                self.hand = now;
                self.foreign.push(now);
                true
            }
            _ => return,
        };
        // the file from before a `rewrite`, which `open` found
        let old = (self.snaps.len() > 1).then(|| self.snaps.pop_front()).flatten();
        for p in past.into_iter().rev() {
            if self.snaps.front().is_none_or(|s| s.rev != p.snap.rev + 1) {
                break;
            }
            if p.by != who {
                self.foreign.push(p.snap.rev);
                self.hand = self.hand.max(p.snap.rev);
            }
            self.snaps.push_front(p.snap);
        }
        if let Some(o) = old.filter(|o| o.rev < self.oldest()) {
            self.snaps.push_front(o);
        }
        if anew {
            self.write_past();
        }
    }

    /// The last revisions into `.kiln/<file>.undo`.
    fn write_past(&self) {
        if self.who.is_empty() {
            return;
        }
        let mut size = 0;
        let last: Vec<&Snap> = self
            .snaps
            .iter()
            .rev()
            .enumerate()
            .take_while(|(i, s)| {
                size += s.file.len() + s.text.len();
                *i < 2 || (*i < PAST && size < PAST_BYTES)
            })
            .map(|x| x.1)
            .collect();
        // who made what came from outside may be known there
        let known = match last.iter().any(|s| self.foreign.contains(&s.rev)) {
            true => past(&self.path),
            false => vec![],
        };
        let by = |s: &Snap| match self.foreign.contains(&s.rev) {
            false => self.who.as_str(),
            true => {
                let k = known.iter().rev().find(|k| k.snap.text == s.text);
                k.map_or("", |k| k.by.as_str())
            }
        };
        let all: Vec<serde_json::Value> = last
            .iter()
            .rev()
            .map(|s| {
                let mut v = serde_json::json!({"rev": s.rev, "by": by(s), "file": &*s.file});
                if s.text != s.file {
                    v["text"] = (*s.text).into();
                }
                v
            })
            .collect();
        // without it `undo` ends with this session
        let (Ok(to), Ok(tmp)) = (
            filetext::beside(&self.path, ".undo"),
            filetext::beside(&self.path, ".undo.tmp"),
        ) else {
            return;
        };
        if std::fs::write(&tmp, serde_json::Value::from(all).to_string()).is_ok() {
            let _ = std::fs::rename(tmp, to);
        }
    }

    /// File name of the scene.
    pub fn file(&self) -> String {
        file_name(&self.path)
    }

    /// Canonical text of `rev`, if kept.
    pub fn snapshot(&self, rev: u64) -> Option<Arc<str>> {
        self.snaps
            .iter()
            .find(|x| x.rev == rev)
            .map(|x| x.text.clone())
    }

    /// Oldest kept revision.
    pub fn oldest(&self) -> u64 {
        self.snaps.front().map(|s| s.rev).unwrap_or(self.scene.rev)
    }

    /// Animation tracks of `s` (cached per revision).
    pub fn anim(&mut self, s: &Scene) -> Arc<Anim> {
        if let Some((_, a)) = self.anims.iter().find(|(r, _)| *r == s.rev) {
            return a.clone();
        }
        let a = Arc::new(motion(s, &self.dir, &mut self.cache));
        self.anims.push((s.rev, a.clone()));
        if self.anims.len() > 3 {
            self.anims.remove(0);
        }
        a
    }

    /// Geometry of `s` at `frame` (cached per revision and frame).
    /// The mesh cache (and its glb assets) of the project.
    pub(crate) fn cache_mut(&mut self) -> &mut MeshCache {
        &mut self.cache
    }

    /// Rest meshes of skinned objects (rig lowering and checks).
    pub(crate) fn rigs_mut(&mut self) -> &mut crate::riglower::RigCache {
        &mut self.rigs
    }

    pub fn geo(&mut self, s: &Scene, frame: i32) -> Arc<Geo> {
        if let Some((_, _, g)) = self
            .geos
            .iter()
            .find(|(r, f, _)| *r == s.rev && *f == frame)
        {
            return g.clone();
        }
        let (low, _) = crate::geolower::lowered(s, &self.dir);
        let a = self.anim(&low);
        // rigs: posed at the frame, skinned meshes as deformed copies
        let (low, _) = crate::riglower::lowered(&low, &self.dir, &a, frame as f32, &mut self.rigs);
        let g = Arc::new(Geo::build(&low, &a, &mut self.cache, frame));
        self.geos.push((s.rev, frame, g.clone()));
        if self.geos.len() > 4 {
            self.geos.remove(0);
        }
        g
    }

    /// `s` simulated (cached per revision, on disk as the renderers do), and whether it was done just now. After `wait`
    /// this is an `E_BUSY` and the simulation goes on; a later call for the same revision finds it done.
    pub fn baked(
        &mut self,
        s: &Scene,
        wait: Duration,
    ) -> Result<(&mut crate::baked::Bake, bool), ToolError> {
        let new = !matches!(&self.bake, Some(b) if b.0 == s.rev);
        if new {
            let b = self.simulate(s, wait)?;
            self.bake = Some((s.rev, b));
        }
        self.bake
            .as_mut()
            .map(|b| (&mut b.1, new))
            .ok_or_else(|| ToolError::new("E_PHYS", "no bake", ""))
    }

    fn simulate(&mut self, s: &Scene, wait: Duration) -> Result<crate::baked::Bake, ToolError> {
        // who cannot wait gets the last answer; else once more, a file may have changed
        let known = self.unbaked.as_ref().filter(|x| x.0 == s.rev);
        if let Some((_, e)) = known.filter(|_| wait.is_zero()) {
            return Err(e.clone());
        }
        let till = Instant::now() + wait;
        // simulations of older revisions cannot be stopped: two at a time at most
        self.running.retain(|r| r.rev == s.rev || r.goes_on());
        while self.running.len() >= SIMS && self.running.iter().all(|r| r.rev != s.rev) {
            if self.running[0].wait(till).is_none() {
                let old = self.running[0].rev;
                return Err(ToolError::new(
                    "E_BUSY",
                    format!("the simulation of rev {old} is still running, this one waits for it"),
                    "ask again in a while",
                ));
            }
            self.running.remove(0);
        }
        let at = match self.running.iter().position(|r| r.rev == s.rev) {
            Some(i) => i,
            None => {
                self.running.push(crate::baked::Running::new(s, &self.dir)?);
                self.running.len() - 1
            }
        };
        let r = &self.running[at];
        let Some(done) = r.wait(till) else {
            let t = r.since.elapsed().as_secs();
            return Err(ToolError::new(
                "E_BUSY",
                format!("still simulating ({t} s so far, it goes on)"),
                "ask again in a while; what nothing simulated moves can be asked for with sel=",
            ));
        };
        self.running.remove(at);
        done.inspect_err(|e| self.unbaked = Some((s.rev, e.clone())))
    }

    /// The subject at every asked frame, and what leaves the picture between them (`own`: these things are the subject).
    pub(crate) fn over_time(&mut self, s: &Scene, views: &[View], own: Option<&[Id]>) -> String {
        let (mut t, ids) = crate::view::subject(views, own);
        if !t.is_empty() {
            t.insert(0, '\n');
        }
        let (Some(a), Some(b)) = (views.first(), views.last()) else {
            return t;
        };
        let span = (a.frame.min(b.frame), a.frame.max(b.frame));
        let mut all = ids;
        if own.is_none() {
            let more = crate::view::moving(views);
            all.extend(
                a.geo
                    .insts
                    .iter()
                    .map(|i| i.id)
                    .filter(|i| more.contains(i)),
            );
            let mut seen = std::collections::HashSet::new();
            all.retain(|i| seen.insert(*i));
        }
        let stiff = |id: &Id| s.object(*id).is_none_or(crate::view::rigid);
        let (hard, soft): (Vec<Id>, Vec<Id>) = match crate::view::plain_cams(s) {
            true => all.into_iter().partition(stiff),
            false => (vec![], all),
        };
        let mut left = crate::view::leaves_seen(views, &soft);
        if crate::baked::reached(s).is_empty() {
            let anim = self.anim(s);
            left.extend(crate::view::leaves(s, &anim, &a.geo, &hard, span));
        } else if let Ok((b, _)) = self.baked(s, Duration::ZERO) {
            left.extend(b.leaves(&a.geo, &hard, span));
        }
        t + &crate::view::left_line(left)
    }

    /// Once for each library model that came before Kiln knew what of it is see-through: how to repair it.
    pub(crate) fn solid(&mut self) -> String {
        let new: Vec<_> = crate::seethrough::solid(&self.scene).into_iter().filter(|x| self.solid.insert(x.0.clone())).collect();
        let more = |n: usize| if n > 0 { format!(" (+{n} more)") } else { String::new() };
        let line = |glass: bool, what: &str| {
            let l: Vec<&str> = new.iter().filter(|x| x.1 == glass).map(|x| x.0.as_str()).collect();
            let them = if l.len() == 1 { "it" } else { "them" };
            match l.is_empty() {
                true => String::new(),
                false => format!("\n! {}{}: {what}, from an older Kiln; add {them} again (same name) to repair {them}", l[..l.len().min(6)].join(", "), more(l.len().saturating_sub(6))),
            }
        };
        line(true, "the glass is solid") + &line(false, "leaves, wire or holes are solid")
    }

    /// After an edit: one line for each kind of line (`light`, `mat` ..) this scene uses for the first time.
    pub(crate) fn first_use(&mut self, wrote: &HashSet<String>) -> String {
        crate::guide::first_use(&crate::guide::first(), wrote, &mut self.kinds)
    }

    /// After an edit: the `!` line about simulated bodies that leave the picture. Only the bodies are simulated, and not
    /// at all once that took over a second.
    pub(crate) fn bodies_out(&mut self) -> String {
        let active = |o: &&kiln_ir::Object| {
            let b = o.phys.as_ref().and_then(|p| p.body.as_ref());
            o.visible && b.is_some_and(|b| b.kind == kiln_ir::phys::BodyKind::Active)
        };
        let ids: Vec<Id> = self
            .scene
            .objects
            .iter()
            .filter(active)
            .map(|o| o.id)
            .collect();
        let s = &self.scene;
        let span = (s.timeline.start, s.timeline.end);
        if self.slow || ids.is_empty() || ids.len() > 200 || !crate::view::plain_cams(s) {
            return String::new();
        }
        // as inspect simulates it, scattered things too
        let mut only = crate::geolower::lowered(s, &self.dir).0.into_owned();
        let mut same = true;
        for p in only.objects.iter_mut().filter_map(|o| o.phys.as_mut()) {
            same &= p.cloth.is_none() && p.particles.is_none();
            p.cloth = None;
            p.particles = None;
        }
        // nothing but bodies: the next inspect and render use this one
        let mut own;
        let b = if same {
            match self.baked(&only, AFTER_EDIT).map(|_| ()) {
                Ok(()) => {}
                // the render and inspect say what is wrong with it
                Err(e) => {
                    self.slow = e.code == "E_BUSY";
                    return String::new();
                }
            }
            match &mut self.bake {
                Some((_, b)) => b,
                None => return String::new(),
            }
        } else {
            let r = crate::baked::Running::new(&only, &self.dir);
            match r.map(|r| r.wait(Instant::now() + AFTER_EDIT)) {
                Ok(Some(Ok(b))) => own = b,
                Ok(None) => {
                    self.slow = true;
                    return String::new();
                }
                _ => return String::new(),
            }
            &mut own
        };
        let slow = b.secs > 1.0;
        let geo = b.geo(span.0);
        let t = crate::view::left_line(b.leaves(&geo, &ids, span));
        self.slow = slow;
        t
    }

    /// Active camera of `s` at `frame`.
    pub fn camera(&mut self, s: &Scene, geo: &Geo, frame: i32) -> Option<CamView> {
        let a = self.anim(s);
        CamView::active(s, &a, &geo.world, frame)
    }

    /// `s` in the middle of an edit, as it is drawn at its first frame.
    fn first(&mut self, s: &Scene) -> (Scene, Anim, Geo, Option<CamView>) {
        let low = crate::geolower::lowered(s, &self.dir).0.into_owned();
        let anim = Anim::load(&low, &mut self.cache.assets);
        let geo = Geo::build(&low, &anim, &mut self.cache, s.timeline.start);
        let cam = CamView::active(&low, &anim, &geo.world, s.timeline.start);
        (low, anim, geo, cam)
    }

    /// How far along the view of `cam` the front of what `code` calls `name` lies (no thing of the file).
    fn made_at(&mut self, s: &Scene, name: &str, cam: Id) -> Option<f64> {
        let name = text::unquote(name);
        if s.code.is_empty() || s.objects.iter().any(|o| o.name == name) {
            return None;
        }
        let (low, _, geo, _) = self.first(s);
        let mut ids: HashSet<Id> = crate::roles::things(s, &low, &name).into_iter().collect();
        for o in &low.objects {
            if o.parent.is_some_and(|p| ids.contains(&p)) {
                ids.insert(o.id);
            }
        }
        let own: Vec<usize> = ids.iter().filter_map(|i| geo.inst(*i)).collect();
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for i in &own {
            let b = &geo.insts[*i].bb;
            lo = std::array::from_fn(|k| lo[k].min(b.min[k]));
            hi = std::array::from_fn(|k| hi[k].max(b.max[k]));
        }
        if own.is_empty() {
            return None;
        }
        let mid: [f32; 3] = std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]));
        let m = geo.world.get(&cam)?;
        let from: [f32; 3] = std::array::from_fn(|k| m[k][3] as f32);
        let to: [f32; 3] = std::array::from_fn(|k| mid[k] - from[k]);
        let far = to.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
        let dir = to.map(|x| x / far);
        let hit = own.iter().filter_map(|i| geo.insts[*i].ray(from, dir, far * 2.0, Default::default())).min_by(f32::total_cmp);
        let back = [m[0][2], m[1][2], m[2][2]];
        let len = back.iter().map(|x| x * x).sum::<f64>().sqrt().max(1e-9);
        let along: f64 = (0..3).map(|k| -f64::from(dir[k]) * back[k] / len).sum();
        Some(f64::from(hit.unwrap_or(far)) * along)
    }

    /// Apply edit text as one transaction. `Ok(None)` = nothing changed.
    pub fn edit(&mut self, src: &str) -> Result<Option<Committed>, Vec<ToolError>> {
        self.edit_stmts(text::statements(src))
    }

    /// [`Project::edit`] of split text ([`text::statements`]).
    pub fn edit_stmts(&mut self, st: Vec<Stmt>) -> Result<Option<Committed>, Vec<ToolError>> {
        let made = crate::held::made(&st);
        // a shot of nothing is refused, so the way back is kept
        let keep = st.iter().any(|l| l.1.contains("of")).then(|| self.state());
        // an edit never waits for a long simulation
        self.cache.assets.quick = true;
        let mut r = self.edit_in(st, false);
        self.cache.assets.quick = false;
        if let (Some(keep), Ok(Some(c))) = (keep, &r) {
            if let Some((cam, why)) = crate::views::unfilmed(&self.scene, &self.dir, &c.changed) {
                self.restore(keep);
                r = Err(vec![ToolError::new("E_SHOT", format!("cam {cam}: {why}"), "cam Hero shot=closeup of=<a thing with a mesh>")]);
            }
        }
        if r.is_err() {
            self.puts.clear();
        }
        r.map_err(|v| self.named(v, &made))
    }

    /// What the `code` blocks made that this edit adds or changes, and what any of them says anew. Nothing about how long
    /// it took or whether a bake was kept: the same edit gives the same reply.
    fn code_lines(&self, new: &Scene, st: &[kiln_code::Stat]) -> Vec<String> {
        let block = |s: &Scene, n: &str| s.code.iter().find(|c| c.name == n).cloned();
        let ours = |x: &&kiln_code::Stat| block(new, &x.name) != block(&self.scene, &x.name);
        let mut out: Vec<String> = st.iter().filter(ours).map(|x| crate::geolower::untimed(&x.to_string())).collect();
        let mut others = st.iter().filter(|x| !ours(x) && !x.log.is_empty()).peekable();
        if others.peek().is_some() {
            let was = crate::geolower::code(&self.scene, &self.dir).unwrap_or_default();
            let said = |x: &kiln_code::Stat| was.iter().any(|w| w.name == x.name && w.log == x.log);
            out.extend(others.filter(|x| !said(x)).map(|x| format!("code {}:\n  {}", x.name, x.log.join("\n  "))));
        }
        out
    }

    /// What is wrong with an edit, on a trial run: nothing changes.
    pub(crate) fn mistakes(&mut self, mut st: Vec<Stmt>) -> Vec<ToolError> {
        st.retain(|s| s.1.trim() != "rewrite");
        if st.is_empty() {
            return vec![];
        }
        let made = crate::held::made(&st);
        self.cache.assets.quick = true;
        let r = self.edit_in(st, true);
        self.cache.assets.quick = false;
        self.trial = None;
        self.puts.clear();
        r.err().map_or(vec![], |v| self.named(v, &made))
    }

    /// Errors with the names there are: of the scene, of files, and those the edit gives (`made`).
    fn named(&self, v: Vec<ToolError>, made: &[(usize, &'static str, String)]) -> Vec<ToolError> {
        let said = |e| {
            let mut e = self.made_by_code(e);
            // the statement itself is no answer, and `rm` takes what is in the scene
            let (at, rm) = (e.at.map(|a| a.0), e.msg.starts_with("nothing named '"));
            let made = || made.iter().filter(|m| !rm && Some(m.0) != at);
            crate::near::file(&mut e, &self.dir);
            crate::near::name(&mut e, &|k| {
                let mut all: Vec<(String, String)> = made().filter(|m| m.1 == k).map(|m| (m.2.clone(), String::new())).collect();
                all.extend(self.names_of(k));
                let mut seen = HashSet::new();
                all.retain(|n| seen.insert(n.0.clone()));
                all
            });
            e
        };
        v.into_iter().map(said).collect()
    }

    /// The scene `src` would make, and what an edit with it would say. Nothing changes.
    pub fn trial(&mut self, src: &str) -> Result<(Scene, Option<Committed>), Vec<ToolError>> {
        let (st, brought) = crate::presets::expand(self, text::statements(src)).map_err(|e| vec![e])?;
        let keep = self.state();
        let r = self.edit_stmts(st);
        // a try writes nothing
        let puts = std::mem::take(&mut self.puts);
        let made = std::mem::replace(&mut self.scene, Scene::new(""));
        self.restore(keep);
        // only the files of its `tex` lines, and those are the scene's again
        if made.textures != self.scene.textures {
            let _ = kiln_io::tex2d::write_all(&self.scene, &self.dir);
        }
        r.map(|c| {
            let said = brought.lines().filter(|l| !l.is_empty()).map(str::to_string);
            let c = c.map(|mut c| {
                c.notes.extend(said);
                c.notes.extend(puts.iter().map(|(_, p)| format!("lib={} is saved when you use this version", p.name)));
                c
            });
            (made, c)
        })
    }

    /// Everything an edit changes before [`Project::save`].
    pub(crate) fn state(&self) -> State {
        State {
            scene: self.scene.clone(),
            seq: self.seq.clone(),
            hist: self.hist.clone(),
            snaps: self.snaps.clone(),
            log: self.log.clone(),
            findings: self.findings.clone(),
            unsaved: self.unsaved.clone(),
            back: self.back.clone(),
            taken: self.taken.clone(),
        }
    }

    /// Back to a [`State`]; what was worked out for the revisions that never were goes.
    pub(crate) fn restore(&mut self, k: State) {
        self.scene = k.scene;
        self.seq = k.seq;
        self.hist = k.hist;
        self.snaps = k.snaps;
        self.log = k.log;
        self.findings = k.findings;
        self.unsaved = k.unsaved;
        self.back = k.back;
        self.taken = k.taken;
        self.forget();
    }

    /// Later revisions than this one never were, and the next edit gets the same number: nothing may be left of them.
    fn forget(&mut self) {
        let rev = self.scene.rev;
        self.anims.retain(|x| x.0 <= rev);
        self.geos.retain(|x| x.0 <= rev);
        self.snaps.retain(|x| x.rev <= rev);
        self.bake = self.bake.take().filter(|x| x.0 <= rev);
        self.unbaked = self.unbaked.take().filter(|x| x.0 <= rev);
        // it cannot be stopped, but nobody will ask for it
        for r in self.running.iter_mut().filter(|r| r.rev > rev) {
            r.rev = TRIAL;
        }
    }

    /// The scene of a kept text, as a revision of its own.
    pub(crate) fn back_to(&mut self, txt: &str, label: String) -> Result<Option<Committed>, Vec<ToolError>> {
        let snap = self.snaps.iter().rev().find(|x| *x.text == *txt);
        let file = snap.map(|x| (x.file.clone(), x.rev >= self.hand));
        self.go_back(txt, file, label)
    }

    /// `file`: the scene file of that text, and whether nobody else has changed it since. Comments somebody wrote since
    /// then stay: `save` changes the lines only.
    fn go_back(
        &mut self,
        txt: &str,
        file: Option<(Arc<str>, bool)>,
        label: String,
    ) -> Result<Option<Committed>, Vec<ToolError>> {
        let d = kiln_lang::seq::parse_doc(txt)
            .map_err(|_| vec![ToolError::new("E_UNDO", "snapshot does not parse", "")])?;
        let new = d.scene.unwrap_or_else(|| Scene::new(&self.scene.name));
        self.back = file;
        self.commit(new, Some(d.seq), Some(label))
    }

    /// An `undo` of revision `rev` that would take a change from outside with it.
    fn not_alone(&self, what: &str, rev: u64) -> ToolError {
        ToolError::new(
            "E_CHANGED",
            format!("nothing undone: {what}: somebody else changed that after your rev {rev}"),
            format!("set it by hand, or undo to={} takes both changes back", rev - 1),
        )
    }

    /// Names of the things that `code` blocks make.
    pub(crate) fn made_names(&self) -> Vec<String> {
        if self.scene.code.is_empty() {
            return vec![];
        }
        crate::geolower::lowered(&self.scene, &self.dir).0.objects.iter().map(|o| o.name.clone()).collect()
    }

    /// A name that is missing here may be one that a `code` block makes: say so.
    fn made_by_code(&self, mut e: ToolError) -> ToolError {
        let key = e.msg.starts_with("key: no object '");
        let missing = key || e.msg.starts_with("unknown obj '") || e.msg.starts_with("nothing named '");
        if !missing || self.scene.code.is_empty() {
            return e;
        }
        let n = e.msg.split('\'').nth(1).unwrap_or("").to_string();
        let (low, _) = crate::geolower::lowered(&self.scene, &self.dir);
        if low.objects.iter().any(|o| o.name == n) {
            let by = self.scene.code.iter().find(|c| c.makes(&n));
            let by = by.map_or("a code block".into(), |c| format!("code {}", c.name));
            e.hint = match key {
                true => format!("{by} makes '{n}': in that block it is key({n}, 0, pos=[0, 0, 1], visible=1); or give it its values frame by frame: code Move frame on={n} {{ visible = frame > 12 }}"),
                false => format!("{by} makes '{n}': change that block; lines outside it cannot name it"),
            };
        }
        e
    }

    /// Would `src` apply to the current scene? Nothing is committed (the reply digest checks
    /// its `fix:` block with this).
    pub fn dry_edit(&mut self, src: &str) -> bool {
        let ok = self.edit_in(text::statements(src), true).is_ok();
        self.trial = None;
        ok
    }

    /// The scene as `st` would leave it, under [`TRIAL`] as its revision; `None` if they do not apply. Nothing is
    /// committed.
    pub(crate) fn tried(&mut self, st: &[Stmt]) -> Option<Scene> {
        let mut st = st.to_vec();
        st.retain(|(_, l)| l.trim() != "rewrite");
        if st.is_empty() {
            return Some(self.scene.clone());
        }
        self.trial = None;
        self.edit_in(st, true).ok()?;
        self.forget_trial();
        let mut s = self.trial.take()?;
        s.rev = TRIAL;
        Some(s)
    }

    /// The next trial scene is another one.
    pub(crate) fn forget_trial(&mut self) {
        self.anims.retain(|x| x.0 != TRIAL);
        self.geos.retain(|x| x.0 != TRIAL);
    }

    fn edit_in(
        &mut self,
        stmts: Vec<Stmt>,
        dry: bool,
    ) -> Result<Option<Committed>, Vec<ToolError>> {
        self.puts.clear();
        if stmts.is_empty() {
            return Err(vec![ToolError::new(
                "E_ARG",
                "empty edit",
                "pass .kiln lines, e.g. `obj Cube pos=0,0,1`",
            )]);
        }
        let first = text::tokens(&stmts[0].1);
        if first.first().map(|t| text::keyword(&t.text)).as_deref() == Some("undo") {
            if dry {
                return Ok(None);
            }
            if stmts.len() > 1 {
                return Err(vec![ToolError::new(
                    "E_ARG",
                    "undo must be the only line",
                    "send `undo` or `undo 2` alone",
                )
                .at(stmts[0].0, 1)]);
            }
            let bad = |t: &text::Tok| ToolError::new("E_ARG", format!("bad undo count '{}'", t.text), "undo [n], or undo to=<rev>");
            // `to=3`: the scene as it was then, whoever changed it since
            let (n, to) = match first.get(1).map(|t| (t, text::kv(&t.text))) {
                None => (1, None),
                Some((t, Some(("to", r)))) => (0, Some(r.parse::<u64>().map_err(|_| vec![bad(t)])?)),
                Some((t, _)) => (t.text.parse::<u64>().map_err(|_| vec![bad(t)])?, None),
            };
            let now = self.scene.rev;
            // the caller's last `n` changes; what others changed since stays
            let mine = |r: &u64| !self.foreign.contains(r);
            let own: Vec<u64> = (self.oldest() + 1..=now).rev().filter(mine).take(n as usize).collect();
            let others = own.last().is_some_and(|first| self.foreign.iter().any(|r| r > first));
            if to.is_none() && n > 0 && own.is_empty() && !self.foreign.is_empty() {
                return Err(vec![ToolError::new(
                    "E_UNDO",
                    format!("nothing undone: rev {now} was changed outside or in an earlier session, not by you"),
                    format!("undo to={} takes that change back", self.snaps.iter().map(|s| s.rev).filter(|r| *r < now).max().unwrap_or(now)),
                )]);
            }
            if to.is_none() && others && own.len() < n as usize {
                return Err(vec![ToolError::new("E_UNDO", format!("only {} of the kept changes are yours", own.len()), format!("undo {}", own.len()))]);
            }
            let target = match (to, others) {
                (Some(r), _) => r,
                (_, true) => own[own.len() - 1] - 1,
                _ => now.saturating_sub(n),
            };
            let txt = self.snapshot(target).filter(|_| target <= now).ok_or_else(|| {
                vec![ToolError::new(
                    "E_UNDO",
                    format!("rev {target} is not kept"),
                    {
                        let to = self.snaps.iter().map(|x| x.rev).filter(|r| *r < now);
                        // the one below, or the oldest
                        let to = to.clone().filter(|r| *r < target).max().or(to.min());
                        match to {
                            Some(r) => format!("rev {r} is: undo to={r}"),
                            None => "nothing older is kept from an earlier session".into(),
                        }
                    },
                )]
            })?;
            let snap = self.snaps.iter().find(|x| x.rev == target);
            let file = snap.map(|x| (x.file.clone(), target >= self.hand));
            self.went_to = Some(target);
            if to.is_none() && others {
                let mut left = self.text();
                for r in &own {
                    let (Some(a), Some(b)) = (self.snapshot(r - 1), self.snapshot(*r)) else {
                        return Err(vec![ToolError::new("E_UNDO", format!("rev {} is not kept", r - 1), "undo fewer")]);
                    };
                    left = crate::takeback::without(&a, &b, &left).map_err(|what| vec![self.not_alone(&what, *r)])?;
                }
                if let Err(e) = kiln_lang::seq::parse_doc(&left) {
                    return Err(vec![self.not_alone(e.first().map_or("a line", |e| &e.msg), own[own.len() - 1])]);
                }
                let revs: Vec<String> = own.iter().rev().map(|r| r.to_string()).collect();
                return self.go_back(&left, file, format!("undo of rev {}; what was changed outside stays", revs.join(",")));
            }
            self.taken = self.foreign.clone();
            self.taken.retain(|r| *r > target);
            return self.go_back(&txt, file, format!("undo to rev {target}"));
        }
        if let Some(e) = crate::look::unknown(&stmts) {
            return Err(vec![e]);
        }
        // look presets (crate::look::preset_stmts): new mats/lights/cams/objs get the active
        // preset's keys; `render look=X` switches it and applies it to what exists
        let stmts = if self.looks {
            crate::look::preset_stmts(&stmts, &self.scene, &self.dir).0
        } else {
            stmts
        };
        // what the line of a lamp leaves open, filled in once everything stands
        let mut stmts: Vec<(usize, String)> = stmts;
        let lamps = crate::lamp::taken(&mut stmts, &self.scene);
        // `aim=<obj|x,y,z>` on a light / cam: turned there once everything else of the edit is done
        let mut aims: Vec<(usize, String, String)> = vec![];
        // `pattern=` on a light: the card in front of it, fitted once everything else stands
        let mut cards: Vec<(usize, crate::pattern::Ask)> = vec![];
        let mut wrong = vec![];
        // `world time=` and its like: the sun lamp and the sky, written after the other lines
        let mut skies: Vec<(usize, crate::sun::Ask)> = vec![];
        let stmts: Vec<(usize, String)> = stmts
            .into_iter()
            .map(|(no, st)| match crate::sun::taken(&st) {
                Ok(Some((st, a))) => {
                    skies.push((no, a));
                    (no, st)
                }
                Ok(None) => (no, st),
                Err(e) => {
                    wrong.push(e.at(no, 1));
                    (no, st)
                }
            })
            .collect();
        let stmts: Vec<(usize, String)> = stmts
            .into_iter()
            .map(|(no, st)| match crate::pattern::taken(&st, &self.scene) {
                Ok(Some((st, a))) => {
                    cards.push((no, a));
                    (no, st)
                }
                Ok(None) => (no, st),
                Err(e) => {
                    wrong.push(e.at(no, 1));
                    (no, st)
                }
            })
            .collect();
        if !wrong.is_empty() {
            return Err(wrong);
        }
        let stmts: Vec<(usize, String)> = stmts
            .into_iter()
            .map(|(no, st)| (no, crate::views::by_hand(&st, &self.scene, &self.dir)))
            .map(|(no, st)| match crate::aim::taken(&st) {
                Some((st, name, to)) => {
                    aims.push((no, name, to));
                    (no, st)
                }
                None => (no, st),
            })
            .collect();
        // `focus=` on what a `code` block makes: a distance, measured at the end
        let code_makes = |n: &str| {
            let new = |st: &str| {
                let t = text::tokens(st);
                let c = kiln_ir::Code { name: text::unquote(&t.get(1).filter(|_| t[0].text == "code")?.text), text: st.into(), ..Default::default() };
                Some(c.name == n || c.makes(n))
            };
            !self.scene.objects.iter().any(|o| o.name == n)
                && (self.scene.code.iter().any(|c| c.name == n || c.makes(n)) || stmts.iter().any(|(_, st)| new(st) == Some(true)))
        };
        let mut sharps: Vec<(usize, crate::aim::Sharp)> = vec![];
        let stmts: Vec<(usize, String)> = stmts
            .iter()
            .map(|(no, st)| match crate::aim::sharp(st, &code_makes) {
                Some((st, a)) => {
                    sharps.push((*no, a));
                    (*no, st)
                }
                None => (*no, st.clone()),
            })
            .collect();
        let base = self.text();
        let mut lines: Vec<(String, Option<usize>)> = kiln_lang::code::fold(&base)
            .lines()
            .map(|l| (l.to_string(), None))
            .collect();
        let mut index: HashMap<Key, usize> = HashMap::new();
        for (i, (l, _)) in lines.iter().enumerate() {
            if let Some(k) = text::key(&text::tokens(l)) {
                index.insert(k, i);
            }
        }
        let mut errs = vec![];
        let mut adds: Vec<(usize, Vec<(String, String)>)> = vec![];
        let mut rigops: Vec<(usize, crate::rigbind::Op)> = vec![];
        let mut keys: Vec<(usize, crate::keys::KeyLine)> = vec![];
        let mut amps: Vec<(usize, crate::keys::AmpLine)> = vec![];
        let mut offs: Vec<(String, kiln_ir::Prop, [f32; 3])> = vec![];
        // library assets (crate::assets): models placed after the parse, texture repeats
        let mut asset_adds: Vec<(usize, AssetAdd)> = vec![];
        let mut tex_pend: Vec<(String, f32)> = vec![];
        let mut light_adds: Vec<(usize, crate::parts::Kv)> = vec![];
        let mut role_adds: Vec<(usize, crate::roles::Ask)> = vec![];
        let mut backdrops: Vec<(usize, crate::backdrop::Ask)> = vec![];
        let mut asset_notes: Vec<String> = vec![];
        let mut photos: Vec<crate::web::Near> = vec![];
        // `obj` lines for a part or model this edit adds: they run after the adds, in any order
        let made = made_here(&stmts);
        let has = |n: &str| index.contains_key(&Key::Ent("obj", n.to_string()));
        let waits = waiting(&stmts, made.keys().filter(|n| !has(n)).cloned().collect(), &has);
        let mut placed: HashSet<String> = HashSet::new();
        let mut late: Vec<(usize, String)> = vec![];
        let mut saves: Vec<(usize, crate::parts::Kv)> = vec![];
        for (no, st) in &stmts {
            if text::is_code(st) {
                let k = text::key(&text::tokens(st));
                match k.as_ref().and_then(|k| index.get(k)) {
                    Some(&i) => lines[i] = (kiln_lang::code::merge(&lines[i].0, st), Some(*no)),
                    None => {
                        lines.push((st.clone(), Some(*no)));
                        k.into_iter().for_each(|k| {
                            index.insert(k, lines.len() - 1);
                        });
                    }
                }
                continue;
            }
            // `mat X toon=N`: an N-band ramp fitted to the lights, made on first use
            let preset = crate::look::toon_preset(st, &self.scene);
            let st = match &preset {
                Some((s2, _, ramp)) => {
                    if let Some(k) = text::key(&text::tokens(ramp)) {
                        if let std::collections::hash_map::Entry::Vacant(e) = index.entry(k) {
                            lines.push((ramp.clone(), Some(*no)));
                            e.insert(lines.len() - 1);
                        }
                    }
                    s2
                }
                None => st,
            };
            // `base_tex=` with nothing: that texture (and its _xf/_uv/..) comes off the material
            let cleared = text::cleared_tex(st);
            if let Some((s2, slots)) = &cleared {
                if let Some(&i) = text::key(&text::tokens(s2)).and_then(|k| index.get(&k)) {
                    for slot in slots {
                        for k in ["", "_xf", "_uv", "_wrap", "_filter"] {
                            lines[i].0 = text::drop_key(&lines[i].0, &format!("{slot}_tex{k}"), 1);
                        }
                    }
                }
            }
            let st = cleared.as_ref().map_or(st, |c| &c.0);
            let lib_st;
            let st = if crate::web::mine(st) {
                match crate::web::rewrite(st, &self.assets.net, &self.dir) {
                    Ok(((s2, mut pend, note), near)) => {
                        let was = text::key(&text::tokens(&s2)).and_then(|k| index.get(&k)).map(|&i| crate::web::bare(&lines[i].0));
                        let metres = pend.as_mut().map(|p| &mut p.1);
                        let (s2, more) = crate::relief::photo(st, &was.unwrap_or_default(), s2, metres, &self.assets, &self.dir);
                        tex_pend.extend(pend);
                        photos.extend(near);
                        asset_notes.push(crate::web::once(note, &mut self.licence) + &more);
                        if let Some(&i) = text::key(&text::tokens(&s2)).filter(|_| s2.contains("base_tex=")).and_then(|k| index.get(&k)) {
                            lines[i].0 = crate::web::bare(&lines[i].0);
                        }
                        // another photo was taken with another lens, held in another way
                        if let Some(&i) = text::key(&text::tokens(&s2)).filter(|_| s2.contains(" photo=")).and_then(|k| index.get(&k)) {
                            let file = |t: &str| text::tokens(t).iter().find_map(|t| t.text.strip_prefix("photo=").map(text::unquote));
                            if file(&lines[i].0) != file(&s2) {
                                for k in ["lens", "horizon", "roll", "depth", "depth_ends"] {
                                    lines[i].0 = text::drop_key(&lines[i].0, k, 1);
                                }
                            }
                        }
                        lib_st = s2;
                        &lib_st
                    }
                    Err(e) => {
                        errs.push(e.at(*no, 1));
                        continue;
                    }
                }
            } else if st.contains("polyhaven:")
                && text::keyword(st.split_whitespace().next().unwrap_or("")) != "add"
            {
                match crate::assets::rewrite(st, &self.assets, &self.dir) {
                    Ok((s2, pend, note)) => {
                        tex_pend.extend(pend);
                        let old = text::key(&text::tokens(&s2)).and_then(|k| index.get(&k));
                        if let Some(&i) = old {
                            lines[i].0 = crate::assets::undress(&s2, &lines[i].0);
                        }
                        let old = old.map(|&i| lines[i].0.as_str());
                        let flat = crate::assets::uneven(&s2, old);
                        if !note.is_empty() {
                            asset_notes.push(match flat {
                                Some(_) => note + ", your colour made uneven",
                                None => note,
                            });
                        }
                        lib_st = flat.unwrap_or(s2);
                        &lib_st
                    }
                    Err(e) => {
                        errs.push(e.at(*no, 1));
                        continue;
                    }
                }
            } else {
                st
            };
            let toks = text::tokens(st);
            // `obj Plant_potted_plant_01 ..`: the model Plant, asked for by its asset's name
            let by_asset = match text::key(&toks) {
                // (with a mesh of its own it is a new object)
                Some(Key::Ent("obj", n))
                    if !index.contains_key(&Key::Ent("obj", n.clone()))
                        && !toks
                            .iter()
                            .any(|t| text::kv(&t.text).is_some_and(|(k, _)| k == "mesh")) =>
                {
                    let here = asset_adds
                        .iter()
                        .map(|(_, a)| (&a.name, &a.id))
                        .chain(made.iter().filter_map(|(m, id)| Some((m, id.as_ref()?))))
                        .find(|(m, id)| n == format!("{m}_{id}"))
                        .map(|(m, _)| m.clone());
                    here.or_else(|| {
                        self.model_of(&n)
                            .filter(|m| index.contains_key(&Key::Ent("obj", m.clone())))
                    })
                }
                _ => None,
            };
            let model_st;
            let (st, toks) = match by_asset {
                Some(m) => {
                    let words: Vec<&str> = toks[2..].iter().map(|t| t.text.as_str()).collect();
                    model_st = format!("obj {} {}", text::quote(&m), words.join(" "));
                    (&model_st, text::tokens(&model_st))
                }
                None => (st, toks),
            };
            let Some(kw0) = toks.first() else { continue };
            // `obj X rot+=` on a keyed object moves its keys too (crate::keys::offset)
            if matches!(text::keyword(&kw0.text).as_str(), "obj" | "object") && toks.len() > 1 {
                for t in &toks[2..] {
                    let Some((k, v)) = text::kv(&t.text) else {
                        continue;
                    };
                    let g = match k {
                        "rot+" | "rotation+" => kiln_ir::Prop::Rot,
                        "pos+" | "location+" | "loc+" => kiln_ir::Prop::Pos,
                        _ => continue,
                    };
                    let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if n.len() == 3 {
                        offs.push((text::unquote(&toks[1].text), g, [n[0], n[1], n[2]]));
                    }
                }
            }
            match text::keyword(&kw0.text).as_str() {
                "rm" | "remove" | "delete" | "del" if crate::keep::asked(&toks[1..]).is_some() => match crate::keep::asked(&toks[1..]) {
                    Some(Ok(n)) => rigops.push((*no, crate::rigbind::Op::Keep(n))),
                    Some(Err(e)) => errs.push(e.at(*no, 1)),
                    None => {}
                },
                "rm" | "remove" | "delete" | "del" => {
                    let mut args = toks[1..].to_vec();
                    // a library model goes with its parts (rm8 had to remove each by hand)
                    for t in &toks[1..] {
                        for n in self.model_parts(&text::unquote(&t.text)) {
                            if !args.iter().any(|a| text::unquote(&a.text) == n) {
                                args.push(text::Tok {
                                    text: text::quote(&n),
                                    ..t.clone()
                                });
                            }
                        }
                    }
                    rm(&args, *no, &mut lines, &mut index, &mut errs)
                }
                "import" => match crate::filein::parse(&toks) {
                    // a motion for a character of the scene: after the text lines
                    Ok(a) if a.onto.is_some() => rigops.push((*no, crate::rigbind::Op::Motion(a))),
                    Ok(a) => match self.import(&a, *no, &mut lines, &mut index) {
                        Ok(note) => asset_notes.extend(note),
                        Err(e) => errs.push(e.at(*no, 1)),
                    },
                    Err(e) => errs.push(e.at(*no, 1)),
                },
                // catalog parts: added after the text lines, so they can use this edit's mats
                "add" => match crate::parts::words(&toks[1..], *no) {
                    Ok(kv) if kv.iter().any(|(k, _)| matches!(k.as_str(), "asset" | "lib" | "preset")) => {
                        match self.add_asset(&kv, &mut lines, &mut index) {
                            Ok(a) => {
                                placed.insert(a.name.clone());
                                asset_adds.push((*no, a))
                            }
                            Err(e) => errs.push(e.at(*no, 1)),
                        }
                    }
                    Ok(kv) if kv.iter().any(|(k, _)| k == "photo") => match crate::backdrop::asked(&kv) {
                        Ok(a) => backdrops.push((*no, a)),
                        Err(e) => errs.push(e.at(*no, 1)),
                    },
                    Ok(kv) if kv.iter().any(|(k, _)| k == "lights") => match crate::roles::asked(&kv) {
                        Some(Ok(a)) => role_adds.push((*no, a)),
                        Some(Err(e)) => errs.push(e.at(*no, 1)),
                        None => light_adds.push((*no, kv)),
                    },
                    Ok(kv) => adds.push((*no, kv)),
                    Err(e) => errs.push(e),
                },
                // things for one's own library (crate::library), when the edit is done
                "save" => match crate::parts::words(&toks[1..], *no) {
                    Ok(kv) => saves.push((*no, kv)),
                    Err(e) => errs.push(e),
                },
                // metarigs: `fit Rig`, `bind Body rig=Rig` (after the parts are added)
                "fit" | "bind" => {
                    match crate::rigbind::parse(&text::keyword(&kw0.text), &toks[1..]) {
                        Some(Ok(op)) => rigops.push((*no, op)),
                        Some(Err(e)) => errs.push(e.at(*no, 1)),
                        None => {}
                    }
                }
                // `key Rig.arm frame=N ...`: a bone key line
                "key" | "keyframe" | "kf"
                    if crate::rigedit::key_line(&toks[1..], &index).is_some() =>
                {
                    match crate::rigedit::key_line(&toks[1..], &index) {
                        Some(Ok(l)) => {
                            let k = text::key(&text::tokens(&l));
                            match k.as_ref().and_then(|k| index.get(k)) {
                                Some(&i) => match text::merge(&lines[i].0, &l) {
                                    Ok(m) => lines[i] = (m, Some(*no)),
                                    Err(m) => errs.push(ToolError::new("E_EDIT", m, "").at(*no, 1)),
                                },
                                None => {
                                    lines.push((l, Some(*no)));
                                    if let Some(k) = k {
                                        index.insert(k, lines.len() - 1);
                                    }
                                }
                            }
                        }
                        Some(Err(e)) => errs.push(e.at(*no, 1)),
                        None => {}
                    }
                }
                "key" | "keyframe" | "kf" => match crate::keys::parse(&toks[1..]) {
                    Ok(k) => keys.push((*no, k)),
                    Err(e) => errs.push(e.at(*no, 1)),
                },
                "amp" | "amplitude" => match crate::keys::parse_amp(&toks[1..]) {
                    Ok(a) => amps.push((*no, a)),
                    Err(e) => errs.push(e.at(*no, 1)),
                },
                "undo" => errs.push(
                    ToolError::new("E_ARG", "undo must be the only line", "send `undo` alone")
                        .at(*no, 1),
                ),
                _ => {
                    let plus = toks
                        .iter()
                        .find(|t| text::kv(&t.text).is_some_and(|(k, _)| k.ends_with('+')));
                    // node `bloom`: the `bloom` line and `comp bloom` are one node
                    if let Some(r) = crate::comp::route(st, &lines, &index) {
                        match r {
                            Ok((i, l)) => {
                                index.retain(|_, v| *v != i);
                                if let Some(k) = text::key(&text::tokens(&l)) {
                                    index.insert(k, i);
                                }
                                lines[i] = (l, Some(*no));
                            }
                            Err(m) => errs.push(ToolError::new("E_COMP", m, "").at(*no, 1)),
                        }
                        continue;
                    }
                    let k = text::key(&toks);
                    if let Some(Key::Ent("obj", n)) = &k {
                        let new = !index.contains_key(&Key::Ent("obj", n.clone()));
                        let mesh = toks
                            .iter()
                            .any(|t| text::kv(&t.text).is_some_and(|(k, _)| k == "mesh"));
                        if placed.contains(n) || (new && made.contains_key(n) && !mesh) {
                            late.push((*no, st.clone()));
                            continue;
                        }
                    }
                    if waits.contains(no) {
                        late.push((*no, st.clone()));
                        continue;
                    }
                    match k {
                        Some(k) => match index.get(&k) {
                            Some(&i) => match crate::seqedit::merge(&lines[i].0, st) {
                                Ok(m) => lines[i] = (crate::look::focus_switch(st, m), Some(*no)),
                                Err(m) => errs.push(
                                    ToolError::new("E_EDIT", m, "")
                                        .at(*no, plus.map(|t| t.col).unwrap_or(1)),
                                ),
                            },
                            None => {
                                let of = |w: &str| {
                                    toks.iter()
                                        .find(|t| text::kv(&t.text).is_some_and(|(k, _)| k == w))
                                };
                                let obj = matches!(k, Key::Ent("obj", _));
                                let mut st = st.clone();
                                if let Some(t) = plus {
                                    // a new object with its mesh: += counts from 0 (scale from 1)
                                    let fresh = (obj && of("mesh").is_some())
                                        .then(|| {
                                            let head = format!("obj {}", toks[1].text);
                                            crate::seqedit::merge(&head, &st).ok()
                                        })
                                        .flatten();
                                    match fresh {
                                        Some(l) => st = l,
                                        None => errs.push(
                                            ToolError::new(
                                                "E_EDIT",
                                                format!("'{}' on a new entity", t.text),
                                                format!(
                                                    "+= changes an existing entity; {}check the name or use key=",
                                                    near(&k, &index)
                                                ),
                                            )
                                            .at(*no, t.col),
                                        ),
                                    }
                                } else if let (true, None, Some(t)) = (obj, of("mesh"), of("mat")) {
                                    let hint = near(&k, &index);
                                    if !hint.is_empty() {
                                        errs.push(
                                            ToolError::new(
                                                "E_EDIT",
                                                format!(
                                                    "no object '{}'",
                                                    text::unquote(&toks[1].text)
                                                ),
                                                hint.trim_end_matches("; "),
                                            )
                                            .at(*no, t.col),
                                        );
                                        continue;
                                    }
                                }
                                if let (Key::Ent("tune", n), None) = (&k, of("frames").or(of("range"))) {
                                    match crate::tune::whole(&st, n, &self.scene, &self.path) {
                                        Ok(l) => st = l,
                                        Err(e) => {
                                            errs.push(e.at(*no, 1));
                                            continue;
                                        }
                                    }
                                }
                                lines.push((st, Some(*no)));
                                index.insert(k, lines.len() - 1);
                            }
                        },
                        // forces, rules and moves: several lines each
                        None => match crate::simedit::same(st, &lines) {
                            Some(i) => match crate::simedit::merge(&lines[i].0, st) {
                                Ok(m) => lines[i] = (m, Some(*no)),
                                Err(m) => errs.push(ToolError::new("E_EDIT", m, "").at(*no, 1)),
                            },
                            None => lines.push((st.clone(), Some(*no))),
                        },
                    }
                }
            }
        }
        // a model placed here is turned and sized before it is set down, so that it stands where the reply says
        let mut after = vec![];
        for (no, st) in late {
            let toks = text::tokens(&st);
            let i = text::key(&toks).and_then(|k| index.get(&k)).copied();
            let Some(i) = i.filter(|_| placed.contains(&text::unquote(&toks[1].text))) else {
                after.push((no, st));
                continue;
            };
            let turns = |t: &&text::Tok| {
                text::kv(&t.text).is_some_and(|(k, _)| {
                    matches!(
                        k.trim_end_matches('+'),
                        "rot" | "rotation" | "scale" | "size" | "quat"
                    )
                })
            };
            let (now, rest): (Vec<_>, Vec<_>) = toks[2..].iter().partition(turns);
            let line = |w: &[&text::Tok]| {
                let w: Vec<&str> = w.iter().map(|t| t.text.as_str()).collect();
                format!("obj {} {}", toks[1].text, w.join(" "))
            };
            if !now.is_empty() {
                match crate::seqedit::merge(&lines[i].0, &line(&now)) {
                    Ok(m) => lines[i] = (m, Some(no)),
                    Err(m) => errs.push(ToolError::new("E_EDIT", m, "").at(no, 1)),
                }
            }
            if !rest.is_empty() {
                after.push((no, line(&rest)));
            }
        }
        let late = after;
        if !errs.is_empty() {
            return Err(errs);
        }
        for _ in 0..4 {
            let txt: Vec<&str> = lines.iter().map(|l| l.0.as_str()).collect();
            match kiln_lang::seq::parse_doc(&kiln_lang::code::unfold(&txt.join("\n"))) {
                Ok(doc) => {
                    let seq = doc.seq;
                    let mut s = doc.scene.unwrap_or_else(|| Scene::new(&self.scene.name));
                    let mut added = vec![];
                    let mut notes = asset_notes.clone();
                    let mut set = vec![];
                    // what stands on a thing that this edit adds waits for it
                    let there = |a: &(usize, AssetAdd)| a.1.on.as_ref().is_none_or(|t| s.objects.iter().any(|o| o.name == *t));
                    let (now, wait): (Vec<_>, Vec<_>) = asset_adds.iter().cloned().partition(there);
                    // so does the photo of a part that is not there yet
                    let of_part = |t: &(String, f32)| adds.iter().any(|(_, kv)| kv.iter().any(|(k, v)| k.starts_with("mat") && *v == t.0));
                    let (tex_late, tex_now): (Vec<_>, Vec<_>) = tex_pend.iter().cloned().partition(of_part);
                    if !now.is_empty() || !tex_now.is_empty() {
                        set = self.place_assets(&mut s, &now, &tex_now, &mut notes)?;
                    }
                    for (no, kv) in &adds {
                        let mut kv = kv.clone();
                        self.drop_on(&s, &mut kv).map_err(|e| vec![e.at(*no, 1)])?;
                        let kv = &kv;
                        let name = crate::parts::add(&mut s, &self.dir, kv).map_err(|mut e| {
                            // the clash is with a line of this same edit (adds run after the
                            // text lines): P2 motion r2 wrote `obj X` and `add ... name=X`
                            let n = kv.iter().find(|(k, _)| k == "name").map(|(_, v)| v.as_str());
                            if let Some(n) = n.filter(|n| {
                                e.msg.contains("name_taken")
                                    && !self.scene.objects.iter().any(|o| o.name == *n)
                            }) {
                                e.hint = format!("this edit's own `obj {n}` line made {n} first (add runs after the text lines): drop that line; add takes name=, at=, parent=, mat=");
                            }
                            vec![e.at(*no, 1)]
                        })?;
                        notes.extend(crate::people::note(&s, &name));
                        added.push(name);
                    }
                    // lines about a model that waits itself come after it
                    let on_wait = |l: &(usize, String)| wait.iter().any(|w| crate::held::mentions(&l.1, &w.1.name, ""));
                    let (last, late): (Vec<_>, Vec<_>) = late.iter().cloned().partition(on_wait);
                    s = after_adds(s, &late, &stmts)?;
                    if !wait.is_empty() || !tex_late.is_empty() {
                        set.extend(self.place_assets(&mut s, &wait, &tex_late, &mut notes)?);
                    }
                    s = after_adds(s, &last, &stmts)?;
                    for p in &set {
                        p.moved(&s, &mut notes);
                    }
                    if !photos.is_empty() {
                        let (low, _) = crate::geolower::lowered(&s, &self.dir);
                        let a = Anim::load(&low, &mut self.cache.assets);
                        let g = Geo::build(&low, &a, &mut self.cache, s.timeline.start);
                        notes.extend(photos.iter().filter_map(|p| crate::web::near(p, &s, &a, &g)));
                    }
                    for (no, kv) in &light_adds {
                        let (l, note) = {
                            let (low, _) = crate::geolower::lowered(&s, &self.dir);
                            let a = Anim::load(&low, &mut self.cache.assets);
                            let g = Geo::build(&low, &a, &mut self.cache, s.timeline.start);
                            let bb =
                                |id: Id| g.inst(id).map(|i| (g.insts[i].bb.min, g.insts[i].bb.max));
                            let cam = s
                                .active_camera(s.timeline.start)
                                .and_then(|c| g.world.get(&c))
                                .map(|m| [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32]);
                            crate::lightrig::lines(&s, kv, &bb, cam)
                                .map_err(|e| vec![e.at(*no, 1)])?
                        };
                        s = upsert(&s, &l).map_err(|e| vec![e.at(*no, 1)])?;
                        notes.push(note);
                    }
                    for (no, op) in &rigops {
                        notes.push(
                            crate::rigbind::apply(&mut s, &self.dir, op)
                                .map_err(|e| vec![e.at(*no, 1)])?,
                        );
                    }
                    if !aims.is_empty() {
                        let anim = motion(&s, &self.dir, &mut self.cache);
                        for (no, name, to) in &aims {
                            // a camera is turned for the first frame of its cut, or the one its shot was for
                            let shot = |o: &&kiln_ir::Object| match &o.kind {
                                ObjKind::Camera(c) => c.shot.as_ref()?.at,
                                _ => None,
                            };
                            let was = self.scene.objects.iter().find(|o| o.name == *name).as_ref().and_then(shot);
                            let cam = s.objects.iter().find(|o| o.name == *name && matches!(o.kind, ObjKind::Camera(_)));
                            let f = was.or(cam.map(|c| kiln_io::stage::cut_of(&s, c.id)[0])).unwrap_or(s.timeline.start);
                            let world = anim.pose(&s, f as f32);
                            // the middle of a thing, not its foot; things that code makes too
                            let mid = crate::aim::v3(to).is_none().then(|| {
                                let (low, _) = crate::geolower::lowered(&s, &self.dir);
                                let a = Anim::load(&low, &mut self.cache.assets);
                                let g = Geo::build(&low, &a, &mut self.cache, f);
                                let ids = crate::roles::things(&s, &low, &text::unquote(to));
                                crate::meter::Target::new(&low, &g, &ids).map(|t| t.mid())
                            });
                            crate::aim::turn(&mut s, &world, name, to, mid.flatten())
                                .map_err(|m| vec![ToolError::new("E_EDIT", m, "aim=<object name> or aim=x,y,z").at(*no, 1)])?;
                        }
                    }
                    for (no, a) in &sharps {
                        let from = s.objects.iter().find(|o| o.name == a.cam).map(|o| o.id);
                        let at = from.and_then(|c| self.made_at(&s, &a.to, c));
                        let Some(d) = at.filter(|d| *d > 1e-3) else {
                            let m = format!("focus={}: the code makes nothing of that name in front of {}", a.to, a.cam);
                            return Err(vec![ToolError::new("E_EDIT", m, "focus=<metres>, or aim= at it in the same line").at(*no, 1)]);
                        };
                        a.set(&mut s, d as f32);
                        notes.push(format!("{} focus={} m, the front of {}; write it again when that moves", a.cam, report::num(d, 2), a.to));
                    }
                    for (no, a) in &skies {
                        notes.push(crate::sun::apply(&mut s, &self.scene, a).map_err(|e| vec![e.at(*no, 1)])?);
                    }
                    if skies.is_empty() {
                        crate::sun::follow(&mut s);
                    }
                    // a photo of what is far, where the camera looks
                    for (no, a) in &backdrops {
                        let (low, _, geo, _) = self.first(&s);
                        let t = crate::backdrop::apply(&mut s, (&low, &geo), a, &self.assets.net, &self.dir, &upsert).map_err(|e| vec![e.at(*no, 1)])?;
                        notes.push(crate::web::once(t, &mut self.licence));
                    }
                    // lamps by their roles, once what they light stands
                    for (no, a) in &role_adds {
                        let at = |e: ToolError| vec![e.at(*no, 1)];
                        let new = a.missing(&s, &crate::geolower::lowered(&s, &self.dir).0).map_err(at)?;
                        s = upsert(&s, &new).map_err(at)?;
                        let (low, anim, geo, cam) = self.first(&s);
                        let now = crate::pattern::Now { low: &low, anim: &anim, geo: &geo, cam: cam.as_ref() };
                        let t = crate::roles::apply(&mut s, &now, a).map_err(at)?;
                        notes.extend(t.lines().map(str::to_string));
                        cards.extend(a.cards(&s).into_iter().map(|c| (*no, c)));
                    }
                    // a new hour or new clouds: does the sun still reach what the camera sees
                    let clouds = |s: &Scene| s.world.sky.and_then(|k| k.clouds);
                    if clouds(&s).is_some() && (!skies.is_empty() || clouds(&s) != clouds(&self.scene)) {
                        let (low, _, geo, cam) = self.first(&s);
                        let sun = low.objects.iter().find(|o| matches!(&o.kind, ObjKind::Light(l) if l.sky)).map(|o| o.id);
                        if let (Some(id), Some(cam)) = (sun, &cam) {
                            let r = kiln_oracle::lands(&low, &geo, cam, id, 24);
                            notes.extend(r.and_then(|r| crate::sun::clouded(&low, &geo, id, &r)));
                        }
                    }
                    crate::pattern::tidy(&mut s);
                    if !stmts.iter().any(|(_, st)| names_lamp(st)) {
                        notes.extend(crate::odd::start_lamp(&self.scene, &mut s, role_adds.is_empty()));
                    }
                    if let Some(w) = crate::odd::waits_for_cam(&self.scene, &s) {
                        let (_, _, geo, view) = self.first(&s);
                        let far = view.and_then(|v| crate::odd::whole(&self.scene, &s, &w, &geo, &v));
                        if let Some((far, names, mid)) = far {
                            if let (_, _, _, Some(v)) = self.first(&far) {
                                notes.extend(crate::odd::stand(&mut s, w.0, &v, &names, mid));
                            }
                        }
                    }
                    // what the lamps left open, and what is wrong with them
                    if crate::lamp::busy(&lamps) {
                        let (mut low, anim, mut geo, cam) = self.first(&s);
                        let id = s.active_camera(s.timeline.start);
                        if let Some(t) = crate::meter::shown(&low, &geo, id, &mut self.cache.assets) {
                            notes.extend(crate::lamp::apply(&mut s, &mut low, &mut geo.world, &t, &lamps).map_err(|e| vec![e])?);
                            let now = crate::pattern::Now { low: &low, anim: &anim, geo: &geo, cam: cam.as_ref() };
                            let set: Vec<String> = role_adds.iter().flat_map(|(_, a)| a.names()).collect();
                            notes.extend(crate::lamp::wrong(&s, &now, &t, &lamps, &set));
                        } else if let Some(a) = lamps.iter().find(|a| a.auto()) {
                            let e = ToolError::new("E_EDIT", format!("light {}: power=auto has nothing to light yet", a.name), "a number, or put a thing in first");
                            return Err(vec![e.at(a.no, 1)]);
                        }
                    }
                    for (no, a) in &cards {
                        let f = s.timeline.start;
                        let (low, anim, geo, cam) = self.first(&s);
                        let now = crate::pattern::Now { low: &low, anim: &anim, geo: &geo, cam: cam.as_ref() };
                        let t = crate::pattern::apply(&mut s, &self.dir, &now, a).map_err(|e| vec![e.at(*no, 1)])?;
                        notes.extend(t.lines().map(str::to_string));
                        if let Some(cam) = &cam {
                            let geo = Geo::build(&s, &anim, &mut self.cache, f);
                            notes.extend(crate::pattern::shades(&s, &geo, cam, &a.lamp));
                        }
                    }
                    let leaks = crate::pattern::washed(&self.scene);
                    notes.extend(crate::pattern::washed(&s).into_iter().filter(|n| !leaks.contains(n)));
                    if !keys.is_empty() {
                        let anim = Anim::load(&s, &mut self.cache.assets);
                        for (no, k) in &keys {
                            crate::keys::apply(&mut s, &anim, k).map_err(|e| vec![e.at(*no, 1)])?;
                        }
                    }
                    if !amps.is_empty() {
                        let anim = Anim::load(&s, &mut self.cache.assets);
                        for (no, a) in &amps {
                            crate::keys::amp(&mut s, &anim, a).map_err(|e| vec![e.at(*no, 1)])?;
                        }
                    }
                    if !offs.is_empty() {
                        let anim = Anim::load(&s, &mut self.cache.assets);
                        for (name, g, d) in &offs {
                            crate::keys::offset(&mut s, &anim, name, *g, *d);
                        }
                    }
                    if s.objects.iter().any(|o| {
                        matches!(&o.kind, ObjKind::Camera(c) if c.dof.as_ref().is_some_and(|d| d.focus_obj.is_some()))
                    }) {
                        let anim = Anim::load(&s, &mut self.cache.assets);
                        crate::look::focus_dist(&mut s, &anim);
                    }
                    // code runs before anything is kept: a mistake leaves the scene as it was
                    if !s.code.is_empty() {
                        let st = crate::geolower::code(&s, &self.dir).map_err(|es| {
                            es.iter()
                                .map(|e| map_err(e, &lines, &stmts))
                                .collect::<Vec<_>>()
                        })?;
                        notes.extend(self.code_lines(&s, &st));
                    }
                    if self.looks {
                        notes.extend(crate::odd::blur(&self.scene, &mut s));
                    }
                    // keys this edit added that change nothing
                    let was = kiln_ir::keys::idle(&self.scene);
                    notes.extend(kiln_ir::keys::idle(&s).into_iter().filter(|n| !was.contains(n)));
                    notes.extend(crate::place::camera(&self.scene, &mut s, &self.dir));
                    if s.world.pano != self.scene.world.pano {
                        notes.extend(crate::place::told(&s, &self.dir));
                    }
                    let was = crate::place::wrong(&self.scene, &self.dir);
                    notes.extend(crate::place::wrong(&s, &self.dir).into_iter().filter(|n| !was.contains(n)));
                    let was = crate::odd::lines(&self.scene);
                    notes.extend(crate::odd::lines(&s).into_iter().filter(|n| !was.contains(n)));
                    if dry {
                        self.trial = Some(s);
                        return Ok(None);
                    }
                    for (no, kv) in &saves {
                        let p = crate::library::plan(&s, &self.dir, kv).map_err(|e| vec![e.at(*no, 1)])?;
                        if self.puts.iter().any(|x| x.1.name == p.name) {
                            let e = ToolError::new("E_LIB", format!("lib={} is saved twice in this edit", p.name), "one line, obj=A,B");
                            return Err(vec![e.at(*no, 1)]);
                        }
                        self.puts.push((*no, p));
                    }
                    return self.commit(s, Some(seq), None).map(|c| {
                        let only_saved = || Committed { rev: self.scene.rev, summary: "the scene is as it was".into(), ..Default::default() };
                        c.or_else(|| (!saves.is_empty()).then(only_saved)).map(|mut c| {
                            c.parts = added;
                            c.notes = notes;
                            c
                        })
                    });
                }
                Err(es) => {
                    let mut fixed = false;
                    for e in &es {
                        let at = refold(e.line, &lines).0;
                        let k = e
                            .msg
                            .strip_suffix("' given twice")
                            .and_then(|m| m.strip_prefix('\''));
                        if let (Some(k), Some(l)) = (k, lines.get_mut(at)) {
                            if l.1.is_some() {
                                l.0 = text::drop_key(&l.0, k, 1);
                                fixed = true;
                            }
                        }
                    }
                    if !fixed {
                        return Err(es.iter().map(|e| map_err(e, &lines, &stmts)).collect());
                    }
                }
            }
        }
        Err(vec![ToolError::new(
            "E_PARSE",
            "keys given twice",
            "keep one of each key",
        )])
    }

    fn import(
        &mut self,
        a: &crate::filein::Ask,
        no: usize,
        lines: &mut Vec<(String, Option<usize>)>,
        index: &mut HashMap<Key, usize>,
    ) -> Result<Option<String>, ToolError> {
        let mut a = a.clone();
        let time = index.get(&Key::Single("timeline".into())).map(|i| text::tokens(&lines[*i].0));
        a.how.fps = time.iter().flatten().find_map(|t| text::kv(&t.text).filter(|k| k.0 == "fps")?.1.parse().ok());
        let mut r = crate::filein::read(&self.dir, &a)?;
        let gloss = kiln_io::gloss::after_import(&mut r);
        let note = dropped_note(&r.reasons());
        let note: Vec<String> = (!note.is_empty())
            .then(|| format!("{}:{note}", a.file))
            .into_iter()
            .chain(gloss)
            .collect();
        let note = (!note.is_empty()).then(|| note.join("; "));
        let mut imp = r.scene;
        // rename collisions with the current scene
        let taken: HashSet<Key> = index.keys().cloned().collect();
        let mut renames = vec![];
        for k in Kind::ALL {
            let ns = text::namespace(k.keyword()).unwrap_or("obj");
            let mine: HashSet<String> = imp.entities(k).map(|(_, n)| n.to_string()).collect();
            for (id, n) in imp.entities(k).collect::<Vec<_>>() {
                if taken.contains(&Key::Ent(ns, n.to_string())) {
                    let free = (1..)
                        .map(|i| format!("{n}.{i:03}"))
                        .find(|c| !taken.contains(&Key::Ent(ns, c.clone())) && !mine.contains(c))
                        .unwrap();
                    renames.push((id, free));
                }
            }
        }
        {
            let mut tx = imp.begin();
            for (id, n) in renames {
                tx.rename(id, &n)
                    .map_err(|e| ToolError::new("E_ASSET", e.msg, e.hint).at(no, 1))?;
            }
            tx.commit().map_err(|is| {
                ToolError::new("E_ASSET", is[0].msg.clone(), is[0].hint.clone()).at(no, 1)
            })?;
        }
        for l in kiln_lang::print(&imp).lines() {
            let t = text::tokens(l);
            let Some(k) = text::key(&t) else { continue };
            if matches!(k, Key::Single(_) | Key::Extra(_)) {
                continue;
            }
            lines.push((l.to_string(), Some(no)));
            index.insert(k, lines.len() - 1);
        }
        Ok(note)
    }

    /// Commit a whole new scene (a plugin's result) exactly like an edit.
    pub(crate) fn commit_scene(&mut self, new: Scene) -> Result<Option<Committed>, Vec<ToolError>> {
        self.commit(new, None, None)
    }

    /// Canonical text of the project: the scene, then the video edit lines.
    pub fn text(&self) -> String {
        doc_text(&self.scene, &self.seq)
    }

    /// `!` lines of the video edit (`crate::seqcheck`): static checks, plus the mix when
    /// `audio` (decodes the sound files; cached).
    pub fn seq_items(&mut self, audio: bool) -> Vec<crate::seqcheck::Item> {
        let items = crate::seqcheck::check(&self.scene, &self.seq, &self.dir);
        #[cfg(feature = "render")]
        let items = {
            let mut items = items;
            if audio && !self.seq.sounds.is_empty() && !items.iter().any(|i| i.hard) {
                match self.audio.analyse(&self.scene, &self.seq, &self.dir) {
                    Ok(a) => items.extend(crate::seqcheck::audio_items(
                        &self.seq,
                        crate::seqcheck::fps(&self.scene, &self.seq),
                        &a,
                    )),
                    Err(i) => items.push(i),
                }
            }
            items
        };
        #[cfg(not(feature = "render"))]
        let _ = audio;
        let mut items = items;
        crate::seqcheck::merge_fixes(&mut items);
        items
    }

    fn commit(
        &mut self,
        mut new: Scene,
        seq: Option<kiln_ir::seq::Sequence>,
        label: Option<String>,
    ) -> Result<Option<Committed>, Vec<ToolError>> {
        let seq = seq.unwrap_or_else(|| self.seq.clone());
        let seq_sum = crate::seqedit::summary(&self.seq, &seq);
        let seq_before = std::mem::replace(&mut self.seq, seq);
        new.adopt_ids(&self.scene);
        // `tex` lines: their images exist before anything renders or probes them
        if let Err(e) = kiln_io::tex2d::write_all(&new, &self.dir) {
            self.seq = seq_before;
            return Err(vec![ToolError::new(
                "E_TEX",
                e,
                "check the scene folder is writable",
            )]);
        }
        let before = self.scene.clone();
        let cs = {
            let mut tx = self.scene.begin();
            *tx.scene() = new;
            tx.commit()
        }
        .map_err(|is| {
            is.into_iter()
                .map(|i| ToolError::new("E_TX", i.msg, i.hint))
                .collect::<Vec<_>>()
        });
        let cs = match cs {
            Ok(cs) => cs,
            Err(e) => {
                self.seq = seq_before;
                return Err(e);
            }
        };
        if cs.is_empty() && seq_sum.is_empty() {
            // the order in memory stays that of the file
            self.scene = before;
            self.seq = seq_before;
            if self.unsaved.is_none() {
                self.back = None;
            }
            return Ok(None);
        }
        if cs.is_empty() {
            // only the video edit changed: a revision of its own
            self.scene.rev += 1;
            let summary = label.unwrap_or(seq_sum);
            self.pend(before, seq_before, cs);
            let findings: Vec<String> = self.seq_items(true).iter().map(|i| i.line()).collect();
            self.log.push(format!("rev {}: {summary}", self.scene.rev));
            self.findings = findings.clone();
            return Ok(Some(Committed {
                rev: self.scene.rev,
                summary,
                findings,
                touched: vec![],
                changed: vec![],
                parts: vec![],
                notes: vec![],
            }));
        }
        for c in &cs.changes {
            if let Change::Add(Kind::Mesh, id) | Change::Mesh(id) = c {
                if let Some(m) = self.scene.mesh(*id).cloned() {
                    if let Err(e) = self.cache.get(&m) {
                        self.scene = before;
                        self.seq = seq_before;
                        return Err(vec![ToolError::new(
                            "E_ASSET",
                            e,
                            "check the file and #Node (paths are relative to the .kiln file)",
                        )]);
                    }
                }
            }
        }
        let mut summary = label.unwrap_or_else(|| summary(&cs, &before, &self.scene, 8));
        if !seq_sum.is_empty() {
            summary += &format!(", {seq_sum}");
        }
        let (mut findings, touched) = self.lint(&before, &cs);
        findings.extend(self.keyed_moves(&before, &cs));
        let was = crate::simedit::calm(&before);
        findings.extend(
            crate::simedit::calm(&self.scene)
                .into_iter()
                .filter(|l| !was.contains(l)),
        );
        if !self.seq.strips.is_empty() || !self.seq.sounds.is_empty() {
            let audio = !seq_sum.is_empty() || before.timeline != self.scene.timeline;
            findings.extend(self.seq_items(audio).iter().map(|i| i.line()));
        }
        let ids = cs.changes.iter().filter_map(Change::id);
        let changed = ids.chain(touched.iter().copied()).collect();
        self.pend(before, seq_before, cs);
        self.log.push(format!("rev {}: {summary}", self.scene.rev));
        self.findings = findings.clone();
        Ok(Some(Committed {
            rev: self.scene.rev,
            summary,
            findings,
            changed,
            touched,
            parts: vec![],
            notes: vec![],
        }))
    }

    /// Values an edit changed that keys override: the edit does nothing, so say it.
    fn keyed_moves(&mut self, before: &Scene, cs: &ChangeSet) -> Vec<String> {
        let mut ids: Vec<Id> = vec![];
        for c in &cs.changes {
            if let Change::Transform(id) | Change::Light(id) | Change::Camera(id) | Change::Object(id) = c {
                if !ids.contains(id) {
                    ids.push(*id);
                }
            }
        }
        if ids.is_empty() {
            return vec![];
        }
        let scene = self.scene.clone();
        let anim = self.anim(&scene);
        let mut out = vec![];
        for id in ids {
            let (Some(o), Some(p)) = (scene.object(id), before.object(id)) else {
                continue;
            };
            let keys = |s: &Scene, g: Prop| -> Vec<kiln_ir::Track> {
                let own = |t: &&kiln_ir::Track| t.target == id && t.prop.group() == g;
                s.clips.iter().flat_map(|c| &c.tracks).filter(own).cloned().collect()
            };
            // a camera's shot, any moves and a way over water are worked out from what the edit wrote
            let made = !o.moves.is_empty()
                || scene.floats_on(id).is_some()
                || matches!(&o.kind, ObjKind::Camera(c) if c.shot.is_some() || c.works_out().is_some());
            let mut keyed: Vec<Prop> = vec![];
            for t in anim.tracks.get(&id).into_iter().flatten() {
                let g = t.prop.group();
                let own = keys(&scene, g);
                // `rot+=` / `pos+=` moved the keys too (crate::keys::offset): nothing overrides it
                if !keyed.contains(&g) && value(o, g) != value(p, g) && own == keys(before, g) && !(made && own.is_empty()) {
                    keyed.push(g);
                }
            }
            let place = |g: &Prop| matches!(g, Prop::Pos | Prop::Rot | Prop::Scale);
            let (moved, set): (Vec<Prop>, Vec<Prop>) = keyed.into_iter().partition(place);
            for (v, how) in [(moved, "parent it under an empty and move that".to_string()), (set, format!("change the keys: `key {} frame=<f> …`", text::quote(&o.name)))] {
                if !v.is_empty() {
                    let k: Vec<&str> = v.iter().map(|g| if *g == Prop::Vis { "hide (vis)" } else { g.key() }).collect();
                    out.push(format!("! {}: {} keyed by a clip, which overrides this edit; {how}", o.name, k.join("/")));
                }
            }
        }
        out
    }

    /// Objects moved or reshaped by `cs` (with their descendants).
    pub fn touched(&self, cs: &ChangeSet) -> Vec<Id> {
        let s = &self.scene;
        let meshes: HashSet<Id> = cs
            .changes
            .iter()
            .filter_map(|c| match c {
                Change::Mesh(id) | Change::Add(Kind::Mesh, id) => Some(*id),
                _ => None,
            })
            .collect();
        let mut set: HashSet<Id> = cs
            .changes
            .iter()
            .filter_map(|c| match c {
                Change::Add(Kind::Object, id) | Change::Transform(id) | Change::Object(id) => {
                    Some(*id)
                }
                _ => None,
            })
            .collect();
        for o in &s.objects {
            if let ObjKind::Mesh(mi) = &o.kind {
                if meshes.contains(&mi.mesh) {
                    set.insert(o.id);
                }
            }
        }
        // descendants
        loop {
            let n = set.len();
            for o in &s.objects {
                if o.parent.is_some_and(|p| set.contains(&p)) {
                    set.insert(o.id);
                }
            }
            if set.len() == n {
                break;
            }
        }
        s.objects
            .iter()
            .filter(|o| set.contains(&o.id))
            .map(|o| o.id)
            .collect()
    }

    /// `add ... on=Obj`: drop the part onto Obj (P2 room r1/r2 placed books on shelf boards and
    /// mugs on tables by probing heights with test cubes). x,y from `at=` (Obj's bbox centre when
    /// missing); z = the first surface of Obj straight below at's z (from above Obj when `at=` has
    /// no z). Works on parts added earlier in the same edit.
    /// The objects `add asset=` made under the parent `name` (its own meshes only: things parented
    /// to it later stay).
    fn model_parts(&self, name: &str) -> Vec<String> {
        let s = &self.scene;
        let Some(p) = s
            .objects
            .iter()
            .find(|o| o.name == name && matches!(o.kind, ObjKind::Empty))
        else {
            return vec![];
        };
        let lib = p.tags.iter().any(|t| t == "lib");
        let from_lib = |o: &Object| match &o.kind {
            ObjKind::Mesh(m) => s.mesh(m.mesh).is_some_and(|m| match &m.src {
                MeshSrc::Ref(r) => r.file.contains("assets/polyhaven/"),
                _ => false,
            }),
            ObjKind::Empty => true,
            _ => false,
        } || lib;
        let mut ids = vec![p.id];
        let mut out = vec![];
        let mut i = 0;
        while i < ids.len() {
            let at = ids[i];
            for o in s.objects.iter().filter(|o| {
                o.parent == Some(at) && o.name.starts_with(&format!("{name}_")) && from_lib(o)
            }) {
                ids.push(o.id);
                out.push(o.name.clone());
            }
            i += 1;
        }
        out
    }

    /// `add asset=polyhaven:<id> at=x,y[,z] on=Obj rot= scale= name=` (crate::assets), or `add lib=<name>` with the
    /// same words (crate::library): fetch the
    /// model, import it with every root under one new parent object `name` (default from the id).
    /// The parent's final position (bottom centre on the floor / z / on=) is set by `place_assets`.
    fn add_asset(
        &mut self,
        kv: &[(String, String)],
        lines: &mut Vec<(String, Option<usize>)>,
        index: &mut HashMap<Key, usize>,
    ) -> Result<AssetAdd, ToolError> {
        let usage = "add asset=polyhaven:<id> or lib=<name>, at=x,y[,z] on=Obj rot=rx,ry,rz scale=s name=N";
        let bad = |k: &str, v: &str| ToolError::new("E_EDIT", format!("bad {k}={v}"), usage);
        let mut p = AssetAdd::default();
        let (mut rf, mut lib, mut ready) = (String::new(), String::new(), false);
        let mut rot = [0f32; 3];
        let mut scale = [1f32; 3];
        for (k, v) in kv {
            let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            match k.as_str() {
                "asset" => rf = v.clone(),
                "lib" => lib = v.clone(),
                "preset" => (lib, ready) = (v.clone(), true),
                "at" | "pos" => {
                    p.put = true;
                    match n.as_slice() {
                        [x, y] => p.at = [*x, *y],
                        [x, y, z] => {
                            p.at = [*x, *y];
                            p.z = Some(*z);
                        }
                        _ => return Err(bad(k, v)),
                    }
                }
                "on" => p.on = Some(v.clone()),
                "rot" => match n.as_slice() {
                    [x, y, z] => rot = [*x, *y, *z],
                    [z] => rot = [0.0, 0.0, *z],
                    _ => return Err(bad(k, v)),
                },
                "scale" => match n.as_slice() {
                    [s] => scale = [*s; 3],
                    [x, y, z] => scale = [*x, *y, *z],
                    _ => return Err(bad(k, v)),
                },
                "name" => p.name = v.clone(),
                _ => {
                    return Err(ToolError::new(
                        "E_EDIT",
                        format!("'{k}' in add asset= or lib="),
                        usage,
                    ))
                }
            }
        }
        // one's own library, or Poly Haven's
        let (mut imp, id, title, cats) = if lib.is_empty() {
            let f = self.assets.fetch(crate::assets::Kind::Model, &rf, &self.dir)?;
            let opts = kiln_io::import::ImportOpts {
                asset_ref: f.main.clone(),
                extras: None,
                base: Some(self.dir.clone()),
                name: None,
            };
            let imp = kiln_io::import::import_gltf(&self.dir.join(&f.main), &opts)
                .map_err(|e| ToolError::new("E_ASSET", e.to_string(), "the cached file may be bad"))?;
            p.dims = f.dims;
            p.new_bytes = f.new_bytes;
            p.id = format!("polyhaven:{}", f.id);
            (imp.scene, f.id, f.name, f.cats)
        } else {
            let (it, imp) = if ready { crate::library::preset(&lib)? } else { crate::library::load(&lib, &self.dir)? };
            p.id = format!("{}={}", if ready { "preset" } else { "lib" }, it.name);
            (imp, it.name.rsplit('/').next().unwrap_or("").to_string(), it.about, vec![])
        };
        p.title = title;
        let taken = |n: &str| index.contains_key(&Key::Ent("obj", n.to_string()));
        if p.name.is_empty() {
            let base = crate::assets::obj_name(&id);
            p.name = (1..)
                .map(|i| {
                    if i == 1 {
                        base.clone()
                    } else {
                        format!("{base}{i}")
                    }
                })
                .find(|c| !taken(c))
                .unwrap_or(base);
        } else if taken(&p.name) {
            return Err(ToolError::new(
                "E_EDIT",
                format!("object '{}' already exists", p.name),
                "pick another name=, or omit it",
            ));
        }
        // a library model gets what makes it look right at once; one's own things come as they were kept
        if lib.is_empty() {
            let given = |k: &str| kv.iter().any(|x| x.0 == k);
            crate::dress::leaves(&mut imp, &cats);
            let copy = 1 + crate::dress::copies(lines.iter().map(|l| l.0.as_str()), &id);
            let free = (!given("rot"), !given("scale"));
            let v = crate::dress::vary(&mut imp, &mut self.cache, &id, &cats, copy, free);
            rot[2] += v.turn;
            scale = scale.map(|x| x * v.size);
            p.variant = v.says;
        }
        // every entity becomes `<Name>_<orig>` (unique against the scene)
        crate::library::prefix(&mut imp, &p.name, &|k, n| {
            let ns = text::namespace(k.keyword()).unwrap_or("obj");
            index.contains_key(&Key::Ent(ns, n.to_string()))
        })?;
        {
            let ae = |e: kiln_ir::Issue| ToolError::new("E_ASSET", e.msg, e.hint);
            let mut tx = imp.begin();
            let mut e = Object::new(Id(0), &p.name);
            e.xf.pos = [p.at[0], p.at[1], p.z.unwrap_or(0.0)];
            e.xf.rot = rot.map(|d| d.to_radians());
            e.xf.scale = scale;
            if !lib.is_empty() {
                e.tags.push("lib".into());
            }
            let eid = tx.add_object(e).map_err(ae)?;
            for o in tx
                .scene()
                .objects
                .iter_mut()
                .filter(|o| o.parent.is_none() && o.id != eid)
            {
                o.parent = Some(eid);
            }
            tx.commit()
                .map_err(|is| ToolError::new("E_ASSET", is[0].msg.clone(), is[0].hint.clone()))?;
        }
        let printed = kiln_lang::print(&imp);
        let mut mine: Vec<String> = vec![];
        for l in kiln_lang::code::fold(&printed).lines() {
            let t = text::tokens(l);
            let Some(k) = text::key(&t) else {
                // what a thing can have several of: forces, rules, moves, coats of fur
                if kiln_lang::keys::part(l).is_some() {
                    mine.push(l.to_string());
                }
                continue;
            };
            if matches!(k, Key::Single(_) | Key::Extra(_)) {
                continue;
            }
            // the parent first (children name it)
            if k == Key::Ent("obj", p.name.clone()) {
                let at = mine
                    .iter()
                    .position(|m| matches!(text::key(&text::tokens(m)), Some(Key::Ent("obj", _))))
                    .unwrap_or(mine.len());
                mine.insert(at, l.to_string());
            } else {
                mine.push(l.to_string());
            }
        }
        for l in mine {
            let k = text::key(&text::tokens(&l));
            lines.push((l, None));
            if let Some(k) = k {
                index.insert(k, lines.len() - 1);
            }
        }
        Ok(p)
    }

    /// After the parse: each `add asset=` parent moved so the model's bottom centre sits at its
    /// spot (floor z=0, the given z, or on=), rescaled when the file's size is far from Poly
    /// Haven's real size; `tex=polyhaven:` materials get a repeat from the objects using them.
    /// The library model meant by `<Model>_<asset id>`: its parts are named `<Model>_<asset id>_..`,
    /// and with a single part that name is the object, so agents use it for every model.
    fn model_of(&self, name: &str) -> Option<String> {
        // `Plant_2_<id>` begins with `Plant_` too
        let roots = self.scene.objects.iter().filter(|o| matches!(o.kind, ObjKind::Empty));
        roots
            .filter_map(|o| Some((o.name.as_str(), name.strip_prefix(o.name.as_str())?.strip_prefix('_')?)))
            .find(|(root, id)| self.is_model(root, id))
            .map(|x| x.0.to_string())
    }

    /// Do parts of the thing `root` come from the library model `id`?
    fn is_model(&self, root: &str, id: &str) -> bool {
        // `assets/polyhaven/<id>_<res>/..` of a part's mesh; the whole id, or `Plant_potted` would be the plant
        let parts = self.model_parts(root);
        let s = &self.scene;
        let from = |o: &Object| match &o.kind {
            ObjKind::Mesh(m) => s.mesh(m.mesh).is_some_and(|m| match &m.src {
                MeshSrc::Ref(r) => r
                    .file
                    .split_once("assets/polyhaven/")
                    .and_then(|x| x.1.split('/').next()?.rsplit_once('_'))
                    .is_some_and(|x| x.0 == id),
                _ => false,
            }),
            _ => false,
        };
        s.objects
            .iter()
            .any(|o| parts.contains(&o.name) && from(o))
    }

    fn place_assets(
        &mut self,
        s: &mut Scene,
        adds: &[(usize, AssetAdd)],
        tex: &[(String, f32)],
        notes: &mut Vec<String>,
    ) -> Result<Vec<Placed>, Vec<ToolError>> {
        let mut set = vec![];
        type Bb = ([f32; 3], [f32; 3]);
        let union = |a: Option<Bb>, b: Bb| -> Bb {
            match a {
                None => b,
                Some((lo, hi)) => (
                    [0, 1, 2].map(|i| lo[i].min(b.0[i])),
                    [0, 1, 2].map(|i| hi[i].max(b.1[i])),
                ),
            }
        };
        // the last three: metres of one picture where `uv=box`, a geo shape or a tree says so; only whole numbers of it close
        // round wood; how the reply says it
        type Users = Vec<(String, f32, Option<f32>, bool, String)>;
        let (boxes, mats): (Vec<Option<Bb>>, Vec<Users>) = {
            let (low, _) = crate::geolower::lowered(s, &self.dir);
            let a = Anim::load(&low, &mut self.cache.assets);
            let g = Geo::build(&low, &a, &mut self.cache, s.timeline.start);
            let bb_of = |id: Id| -> Option<Bb> {
                g.inst(id).map(|i| (g.insts[i].bb.min, g.insts[i].bb.max))
            };
            let parent: HashMap<Id, Option<Id>> =
                s.objects.iter().map(|o| (o.id, o.parent)).collect();
            let boxes = adds
                .iter()
                .map(|(_, ad)| {
                    let eid = s.objects.iter().find(|o| o.name == ad.name)?.id;
                    let under = |mut id: Id| loop {
                        match parent.get(&id).copied().flatten() {
                            Some(p) if p == eid => return true,
                            Some(p) => id = p,
                            None => return false,
                        }
                    };
                    let mut bb = None;
                    for o in s.objects.iter().filter(|o| under(o.id)) {
                        if let Some(b) = bb_of(o.id) {
                            bb = Some(union(bb, b));
                        }
                    }
                    bb
                })
                .collect();
            let mats = tex
                .iter()
                .map(|(m, _)| {
                    let Some(mid) = s.materials.iter().find(|x| x.name == *m).map(|x| x.id) else {
                        return vec![];
                    };
                    s.objects
                        .iter()
                        .filter(|o| {
                            o.mats.contains(&mid)
                                || match &o.kind {
                                    ObjKind::Mesh(mi) => {
                                        o.mats.is_empty()
                                            && s.mesh(mi.mesh)
                                                .is_some_and(|me| me.mats.contains(&mid))
                                    }
                                    _ => false,
                                }
                        })
                        .filter_map(|o| {
                            let (lo, hi) = bb_of(o.id)?;
                            let d = [0, 1, 2].map(|i| hi[i] - lo[i]);
                            let size = picture_metres(o);
                            let wood = is_bark(s, o, mid);
                            let size = if wood { Some(kiln_parts::bark::METRES as f32) } else { size };
                            let how = match o.uv {
                                Some(UvMap::Box(s)) => format!("uv=box,{}", report::num(s as f64, 3)),
                                _ => "geo, laid in metres".to_string(),
                            };
                            Some((o.name.clone(), d.into_iter().fold(0f32, f32::max), size, wood, how))
                        })
                        .collect()
                })
                .collect();
            (boxes, mats)
        };
        let n = |x: f32| report::num(x as f64, 3);
        for ((no, ad), bb) in adds.iter().zip(boxes) {
            let Some(i) = s.objects.iter().position(|o| o.name == ad.name) else {
                continue;
            };
            let Some((mut lo, mut hi)) = bb else {
                notes.push(format!("{}: {} has no mesh", ad.name, ad.id));
                continue;
            };
            let e = s.objects[i].xf.pos;
            // real-world size: the file against Poly Haven's dimensions
            let have = [0, 1, 2]
                .map(|k| hi[k] - lo[k])
                .into_iter()
                .fold(0f32, f32::max);
            let want = ad.dims.iter().copied().fold(0f32, f32::max);
            let mut fix = String::new();
            // a scale= that was asked for stays (a row of books made narrower is no wrong unit)
            let asked = s.objects[i].xf.scale.map(|x| x.abs().max(1e-6));
            let least = asked.iter().copied().fold(1f32, f32::min);
            let most = asked.iter().copied().fold(1f32, f32::max);
            let mean = (asked[0] * asked[1] * asked[2]).cbrt();
            if have > 1e-6
                && want > 1e-6
                && !(0.5 * want * least..=2.0 * want * most).contains(&have)
            {
                let f = want * mean / have;
                for k in 0..3 {
                    lo[k] = e[k] + f * (lo[k] - e[k]);
                    hi[k] = e[k] + f * (hi[k] - e[k]);
                    s.objects[i].xf.scale[k] *= f;
                }
                fix = format!(", scaled x{} to real size", n(f));
            }
            let target = match &ad.on {
                Some(t) => {
                    let at = match ad.z {
                        Some(z) => format!("{},{},{z}", ad.at[0], ad.at[1]),
                        None => format!("{},{}", ad.at[0], ad.at[1]),
                    };
                    // without at=: the middle of the top
                    let mut kv = vec![("on".to_string(), t.clone())];
                    kv.extend(ad.put.then(|| ("at".to_string(), at)));
                    self.drop_on(s, &mut kv).map_err(|e| vec![e.at(*no, 1)])?;
                    let at = kv.iter().find(|(k, _)| k == "at").map_or("", |(_, v)| v);
                    let at: Vec<f32> = at.split(',').filter_map(|x| x.parse().ok()).collect();
                    [at[0], at[1], at[2]]
                }
                None => [ad.at[0], ad.at[1], ad.z.unwrap_or(0.0)],
            };
            // a preset is laid out on the ground around its origin: a fire's stones lie a bit in it
            let preset = ad.id.starts_with("preset=");
            let bottom = if preset { e } else { [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]] };
            for k in 0..3 {
                s.objects[i].xf.pos[k] += target[k] - bottom[k];
            }
            set.push(Placed {
                name: ad.name.clone(),
                note: notes.len(),
                bottom: target,
                pos: s.objects[i].xf.pos,
                parent: s.objects[i].parent,
            });
            notes.push(format!(
                "{}: {} \"{}\" {}x{}x{} m, {} at {}{fix}{}{}",
                ad.name,
                ad.id,
                ad.title,
                n(hi[0] - lo[0]),
                n(hi[1] - lo[1]),
                n(hi[2] - lo[2]),
                if preset { "its ground" } else { "bottom" },
                spot(target),
                if preset || ad.id.starts_with("lib=") { String::new() } else { crate::assets::size_note(ad.new_bytes) },
                if ad.variant.is_empty() {
                    String::new()
                } else {
                    format!("; variant: {}", ad.variant)
                }
            ));
        }
        for ((m, tile), users) in tex.iter().zip(mats) {
            let Some(mat) = s.materials.iter_mut().find(|x| x.name == *m) else {
                continue;
            };
            let Some((who, ext, size, wood, how)) = users.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)) else {
                notes.push(format!(
                    "{m}: no object uses it yet, repeat 1 (tile {} m: tex_repeat=<size>/{} for real scale)",
                    n(*tile),
                    n(*tile)
                ));
                continue;
            };
            let r = match size {
                Some(s) if wood => (s / tile.max(0.05)).round().max(1.0),
                Some(s) => s / tile.max(0.05),
                None => ((ext / tile.max(0.05)) * 2.0).round().max(2.0) / 2.0,
            };
            if wood {
                // the slopes of the bark that was there do not belong to the photo
                mat.tex.retain(|t| t.slot != TexSlot::Normal || !t.src.file.starts_with("assets/parts/bark-"));
            }
            for t in mat.tex.iter_mut().filter(|t| {
                matches!(t.slot, TexSlot::Base | TexSlot::Mr | TexSlot::Normal | TexSlot::Height) && t.xf.is_none()
            }) {
                t.xf = Some(TexXf {
                    offset: [0.0, 0.0],
                    rotation: 0.0,
                    scale: [r, r],
                });
            }
            let on = match size {
                Some(s) if wood => format!("bark, {} m round, grain up", n(s)),
                Some(_) => how,
                None => format!("{} m", n(ext)),
            };
            notes.push(format!("{m}: tile {} m, tex_repeat={} ({who} {on})", n(*tile), n(r)));
        }
        Ok(set)
    }

    fn drop_on(&mut self, s: &Scene, kv: &mut Vec<(String, String)>) -> Result<(), ToolError> {
        let Some(i) = kv.iter().position(|(k, _)| k == "on") else {
            return Ok(());
        };
        let target = kv.remove(i).1;
        let hint = "on=<object> with at=x,y (or x,y,z: the first surface below z)";
        if kv.iter().any(|(k, _)| k == "parent") {
            return Err(ToolError::new(
                "E_EDIT",
                "on= takes world x,y; drop parent= here",
                "parent it in a later `obj N parent=P` line",
            ));
        }
        let Some(id) = s.objects.iter().find(|o| o.name == target).map(|o| o.id) else {
            return Err(ToolError::new(
                "E_EDIT",
                format!("on={target}: no such object"),
                hint,
            ));
        };
        let (low, _) = crate::geolower::lowered(s, &self.dir);
        let a = Anim::load(&low, &mut self.cache.assets);
        let g = Geo::build(&low, &a, &mut self.cache, s.timeline.start);
        // an empty parent (an `add asset=` model): its descendants' meshes
        let mut tis: Vec<usize> = g.inst(id).into_iter().collect();
        if tis.is_empty() {
            let par: HashMap<Id, Option<Id>> = s.objects.iter().map(|o| (o.id, o.parent)).collect();
            for o in &s.objects {
                let mut c = o.id;
                while let Some(p) = par.get(&c).copied().flatten() {
                    if p == id {
                        tis.extend(g.inst(o.id));
                        break;
                    }
                    c = p;
                }
            }
        }
        let Some(&ti) = tis.first() else {
            return Err(ToolError::new(
                "E_EDIT",
                format!("on={target}: {target} has no mesh"),
                hint,
            ));
        };
        let mut bb = g.insts[ti].bb;
        for &i in &tis[1..] {
            for k in 0..3 {
                bb.min[k] = bb.min[k].min(g.insts[i].bb.min[k]);
                bb.max[k] = bb.max[k].max(g.insts[i].bb.max[k]);
            }
        }
        let at = kv.iter().position(|(k, _)| k == "at" || k == "pos");
        let n: Vec<f32> = at
            .map(|j| {
                kv[j]
                    .1
                    .split(',')
                    .filter_map(|x| x.trim().parse().ok())
                    .collect()
            })
            .unwrap_or_default();
        let (x, y) = match n.as_slice() {
            [x, y, ..] => (*x, *y),
            _ => ((bb.min[0] + bb.max[0]) * 0.5, (bb.min[1] + bb.max[1]) * 0.5),
        };
        let z0 = match n.as_slice() {
            [_, _, z] => *z,
            _ => bb.max[2] + 0.01,
        };
        let tmax = z0 - bb.min[2] + 0.01;
        let Some(t) = (tmax > 0.0)
            .then(|| {
                tis.iter()
                    .filter_map(|&i| {
                        g.insts[i].ray([x, y, z0], [0.0, 0.0, -1.0], tmax, Default::default())
                    })
                    .min_by(|a, b| a.total_cmp(b))
            })
            .flatten()
        else {
            return Err(ToolError::new(
                "E_EDIT",
                format!(
                    "on={target}: no surface of {target} below {},{},{}",
                    report::num(x as f64, 3),
                    report::num(y as f64, 3),
                    report::num(z0 as f64, 3)
                ),
                format!("{target} {}", report::bbox(&bb)),
            ));
        };
        let v = format!(
            "{},{},{}",
            report::num(x as f64, 4),
            report::num(y as f64, 4),
            report::num((z0 - t) as f64, 4)
        );
        match at {
            Some(j) => kv[j] = ("at".into(), v),
            None => kv.push(("at".into(), v)),
        }
        Ok(())
    }

    /// New problems caused by `cs` (0 lines when clean): touched objects that now float, sink,
    /// intersect something new, or leave the frame; camera changes that cut objects.
    fn lint(&mut self, before: &Scene, cs: &ChangeSet) -> (Vec<String>, Vec<Id>) {
        let after = self.scene.clone();
        let touched = self.touched(cs);
        let f0 = after.timeline.start;
        let cam_id = after.active_camera(f0);
        let cam_changed = cs.changes.iter().any(|c| match c {
            Change::Camera(_) => true,
            Change::Transform(id) | Change::Object(id) => Some(*id) == cam_id,
            _ => false,
        }) || before.active_camera(f0) != cam_id;
        let has_mesh = touched.iter().any(|id| {
            after
                .object(*id)
                .is_some_and(|o| matches!(o.kind, ObjKind::Mesh(_)))
        });
        let coded = after.code != before.code;
        if !has_mesh && !cam_changed && !coded {
            return (vec![], touched);
        }
        let ga = self.geo(&after, f0);
        let gb = self.geo(before, f0);
        let ca = self.camera(&after, &ga, f0);
        let cb = self.camera(before, &gb, f0);
        let mut out: Vec<Finding> = vec![];
        // what `code` blocks make has a new id in every run: found by name
        let made = made_by_blocks(&after, &ga, &gb);
        let step = made.len().div_ceil(LINT_MADE).max(1);
        let checked = made.len().div_ceil(step);
        // objects this edit added: overlaps among them are the agent's own assembly (P2 room r1
        // "fixed" Clock_Body sunk into Clock_Face, r2 a lamp neck sunk into its base), so they
        // are not findings; frame cuts of new objects fold into one line
        let fresh: HashSet<usize> = touched
            .iter()
            .filter(|id| gb.inst(**id).is_none())
            .filter_map(|id| ga.inst(*id))
            .chain(made.iter().map(|m| m.0))
            .collect();
        let mut cut_new: Vec<String> = vec![];
        let written = touched
            .iter()
            .filter_map(|id| Some((ga.inst(*id)?, gb.inst(*id))));
        for (ia, ib) in written.chain(made.iter().step_by(step).copied()).filter(|x| !ga.insts[x.0].unseen) {
            let name = &ga.insts[ia].name;
            let sa = oracle::support(&ga, ia);
            let sb = ib.map(|i| oracle::support(&gb, i));
            let own = |j: usize| fresh.contains(&ia) && fresh.contains(&j);
            let assembly = matches!(sa, Support::Sunk(j, _) if own(j));
            // what is there to stand on needs nothing below
            let ground = matches!(sa, Support::Nothing)
                && self.scene.object(ga.insts[ia].id).is_some_and(|o| crate::view::ground(o, &ga, ia));
            let afloat = crate::view::sea_below(&after, &ga, ia, &sa).is_some();
            // a card, a glowing panel: nobody sees that it hangs in the air
            let helper = after.object(ga.insts[ia].id).is_some_and(|o| !o.camera);
            // hair, skin and clothes of one person lie on each other as they were made
            let one = |j: usize| crate::people::one(&after, ga.insts[ia].id, ga.insts[j].id);
            let worn = matches!(sa, Support::Floats(j, _) | Support::Sunk(j, _) if one(j));
            if !matches!(sa, Support::On(_) | Support::Hangs(..))
                && !assembly
                && !ground
                && !afloat
                && !helper
                && !worn
                && !same_support(&ga, &sa, &gb, sb.as_ref())
            {
                let kind = match sa {
                    Support::Floats(..) => "floats",
                    Support::Sunk(..) => "sunk",
                    _ => "nothing below",
                };
                out.push(Finding::new(kind, name, report::support(&ga, sa.clone())));
            }
            let old: HashSet<String> = ib
                .map(|i| {
                    oracle::intersections(&gb, i)
                        .into_iter()
                        .map(|(j, _)| gb.insts[j].name.clone())
                        .collect()
                })
                .unwrap_or_default();
            let sunk_in = match &sa {
                Support::Sunk(j, _) => Some(*j),
                _ => None,
            };
            let new: Vec<(usize, f32)> = oracle::intersections(&ga, ia)
                .into_iter()
                .filter(|(j, _)| {
                    !old.contains(&ga.insts[*j].name) && Some(*j) != sunk_in && !own(*j) && !one(*j)
                })
                .collect();
            if !new.is_empty() {
                out.push(Finding::new("hits", name, report::hits(&ga, &new)));
            }
            // the ground goes on past the picture
            let whole = !helper && !self.scene.object(ga.insts[ia].id).is_some_and(|o| crate::view::ground(o, &ga, ia));
            if let (Some(ca), true) = (&ca, whole) {
                let fa = oracle::framing(&ga, ca, ia);
                let fb = ib.zip(cb.as_ref()).map(|(i, c)| oracle::framing(&gb, c, i));
                if newly_cut(&fa, fb.as_ref()) {
                    if fresh.contains(&ia) {
                        cut_new.push(name.clone());
                    } else {
                        out.push(Finding::new("frame", name, report::framing(&ga, &fa)));
                    }
                }
            }
        }
        let mut out = folded(out);
        if step > 1 && !out.is_empty() {
            out.push(format!(
                "! {checked} of {} objects made by code were checked",
                made.len()
            ));
        }
        match cut_new.len() {
            0 => {}
            1 | 2 => {
                if let Some(ca) = &ca {
                    for n in &cut_new {
                        if let Some(i) = ga.insts.iter().position(|x| &x.name == n) {
                            out.push(format!(
                                "! {n} {}",
                                report::framing(&ga, &oracle::framing(&ga, ca, i))
                            ));
                        }
                    }
                }
            }
            k => {
                let names = families(&cut_new);
                let n = names.len();
                let names: Vec<String> = names.into_iter().take(6).collect();
                let more = if n > 6 {
                    format!(" +{}", n - 6)
                } else {
                    String::new()
                };
                out.push(format!(
                    "! {k} new objects cut or outside the frame: {}{more} (fine if meant; inspect what=frame)",
                    names.join(" ")
                ));
            }
        }
        if cam_changed {
            if let (Some(ca), Some(cb)) = (&ca, &cb) {
                let mut cut = vec![];
                for (ia, inst) in ga.insts.iter().enumerate() {
                    // most things are wholly in the picture, and their box says so without all their points and rays
                    if touched.contains(&inst.id) || in_picture(ca, &inst.bb) == Some(true) {
                        continue;
                    }
                    let Some(ib) = gb.inst(inst.id) else { continue };
                    if in_picture(cb, &gb.insts[ib].bb) == Some(false) {
                        continue;
                    }
                    let fb = oracle::framing(&gb, cb, ib);
                    if fb.frame_pct < 0.1 {
                        continue;
                    }
                    let fa = oracle::framing(&ga, ca, ia);
                    if newly_cut(&fa, Some(&fb)) {
                        cut.push(format!("! {} {}", inst.name, report::framing(&ga, &fa)));
                    }
                }
                let n = cut.len();
                out.extend(cut.into_iter().take(5));
                if n > 5 {
                    out.push(format!("! +{} more objects newly cut by the camera", n - 5));
                }
            }
        }
        if out.len() > LINT_LINES {
            let n = out.len() - LINT_LINES + 1;
            out.truncate(LINT_LINES - 1);
            out.push(format!(
                "! +{n} more findings; inspect what=contacts,frame for the rest"
            ));
        }
        (out, touched)
    }

    /// `undo` can come back to this revision, though it is not saved: with the file it would have given.
    pub(crate) fn keep_snapshot(&mut self) {
        let text = self.text();
        let (new, name) = (filetext::plain(&text), &self.scene.name);
        let same = |t: &str| filetext::printed(t, name).as_deref() == Some(new.as_str());
        let file = match &self.back {
            Some((t, true)) if same(t) => Ok(t.to_string()),
            b => {
                let was = b.as_ref().map_or("", |b| &b.0);
                filetext::changed(&self.disk, name, &new, was)
            }
        };
        if let Ok(file) = file {
            self.snaps.push_back(Snap {
                rev: self.scene.rev,
                text: text.into(),
                file: file.into(),
            });
        }
    }

    /// Remember what the scene was before the first commit that is not in the file yet.
    fn pend(&mut self, scene: Scene, seq: kiln_ir::seq::Sequence, cs: ChangeSet) {
        let (findings, log) = (self.findings.clone(), self.log.len());
        let u = self.unsaved.get_or_insert_with(|| Unsaved {
            scene,
            seq,
            findings,
            log,
            sets: vec![],
        });
        u.sets.push(cs);
    }

    /// The commits of `unsaved` never happened.
    pub(crate) fn drop_unsaved(&mut self) {
        self.back = None;
        let Some(u) = self.unsaved.take() else { return };
        self.scene = u.scene;
        self.seq = u.seq;
        self.findings = u.findings;
        self.log.truncate(u.log);
        self.forget();
    }

    /// `file` is what the scene file holds now, `text` the printed form of the same.
    fn keep(&mut self, text: String, file: String) {
        let text: Arc<str> = text.into();
        self.snaps.push_back(Snap {
            rev: self.scene.rev,
            file: match *text == *file {
                true => text.clone(),
                false => file.as_str().into(),
            },
            text,
        });
        self.disk = file;
        while self.snaps.len() > KEEP {
            self.snaps.pop_front();
        }
        for cs in self.unsaved.take().into_iter().flat_map(|u| u.sets) {
            self.hist.push(cs);
        }
    }

    /// Take in what somebody else wrote to the scene file: a new revision, or only its comments. The scene stays as it
    /// was, and the file too, when that cannot be read.
    pub fn refresh(&mut self) -> Result<(), ToolError> {
        let read = filetext::settled(&self.path, &self.disk);
        let file = match read.map_err(|d| denied(&self.file(), d))? {
            Some(t) if t == self.disk => return Ok(()),
            Some(t) => t,
            None => {
                let l = format!("! {} is gone; the next edit writes it again", self.file());
                if !self.said.contains(&l) {
                    self.said.push(l);
                }
                return Ok(());
            }
        };
        let d = kiln_lang::seq::parse_doc(&file).map_err(|es| {
            let e = &es[0];
            let hint = "somebody changed the file and this line does not parse: correct it there; nothing is written until then";
            let hint = match e.hint.is_empty() {
                true => hint.to_string(),
                false => format!("{hint} ({})", e.hint),
            };
            ToolError::new("E_CHANGED", format!("{}:{}:{}: {}", self.file(), e.line, e.col, e.msg), hint)
        })?;
        let new = d.scene.unwrap_or_else(|| Scene::new(&self.scene.name));
        let same = filetext::plain(&doc_text(&new, &d.seq)) == filetext::plain(&self.text());
        let done = match same {
            true => None,
            false => self
                .commit(new.clone(), Some(d.seq.clone()), None)
                .map_err(|es| {
                    let mut e =
                        es.into_iter()
                            .next()
                            .unwrap_or(ToolError::new("E_CHANGED", "", ""));
                    e.msg = format!("{} was changed outside: {}", self.file(), e.msg);
                    e
                })?,
        };
        // what somebody wrote with their change stays when the change is taken back
        self.hand = self.scene.rev;
        if done.is_none() {
            self.take_order(new, d.seq);
        }
        let text = self.text();
        match done {
            Some(c) => {
                self.foreign.push(c.rev);
                let what = format!("changed outside: {}", c.summary);
                self.said
                    .push(format!("{} was {what} (rev {})", self.file(), c.rev));
                if let Some(l) = self.log.last_mut() {
                    *l = format!("rev {}: {what}", c.rev);
                }
                self.keep(text, file);
            }
            None => {
                self.said.push(format!(
                    "{} was changed outside: comments or spelling only",
                    self.file()
                ));
                self.snaps.pop_back();
                self.keep(text, file);
            }
        }
        Ok(())
    }

    /// The same scene in the order the file has it.
    fn take_order(&mut self, mut new: Scene, seq: kiln_ir::seq::Sequence) {
        new.adopt_ids(&self.scene);
        new.rev = self.scene.rev;
        self.scene = new;
        self.seq = seq;
    }

    /// The place for an output that nobody named: not over one of another scene or of a state that is gone.
    pub fn free(&mut self, p: PathBuf) -> PathBuf {
        let name = |n: u32| match n {
            1 => p.clone(),
            n => p.with_file_name(format!(
                "{}_{n}.{}",
                stem(&p),
                p.extension().unwrap_or_default().to_string_lossy()
            )),
        };
        let mut all = (1..).map(name);
        let to = all.find(|p| self.made.contains(p) || !p.exists());
        let to = to.unwrap_or(p.clone());
        if !self.made.contains(&to) {
            self.made.push(to.clone());
            self.write_kept();
        }
        to
    }

    /// The lines for the end of the reply, once.
    pub fn take_said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }

    /// Edit the scene and its file. When somebody else changed the file, their change comes in first and the edit is
    /// made to that. A line `rewrite` in the edit: the whole file may be written anew ([`Project::save`]).
    pub fn apply(
        &mut self,
        st: Vec<Stmt>,
        jobs: &[String],
    ) -> Result<Option<Committed>, Vec<ToolError>> {
        let done = self.apply_in(st, jobs);
        self.anew = false;
        done
    }

    fn apply_in(
        &mut self,
        mut st: Vec<Stmt>,
        jobs: &[String],
    ) -> Result<Option<Committed>, Vec<ToolError>> {
        let all = st.len();
        st.retain(|(_, l)| l.trim() != "rewrite");
        self.anew = st.len() < all;
        if self.anew && st.is_empty() {
            return Err(vec![ToolError::new(
                "E_ARG",
                "rewrite needs an edit",
                "send `rewrite` with the lines of the edit that could not be written",
            )]);
        }
        self.went_to = None;
        // `use 2`: the way back to the scene before the sheet comes first, and the two are one edit
        let two = self.unsaved.is_some();
        // held for the writing alone: an edit may download first
        let mut held = None;
        for _ in 0..5 {
            self.taken.clear();
            let mut c = match self.edit_stmts(st.clone()) {
                Ok(None) if !two => return Ok(None),
                Ok(c) => c,
                Err(e) => {
                    self.drop_unsaved();
                    return Err(e);
                }
            };
            if held.is_none() {
                match self.hold() {
                    Ok(l) => held = Some(l),
                    Err(e) => {
                        self.drop_unsaved();
                        return Err(vec![e]);
                    }
                }
            }
            // all that can go wrong with the library goes wrong before the scene is written
            let mut puts = std::mem::take(&mut self.puts);
            for (no, p) in &mut puts {
                if let Err(e) = p.stage() {
                    self.drop_unsaved();
                    return Err(vec![e.at(*no, 1)]);
                }
            }
            // `save lib=` alone: the scene file is not touched
            let alone = !puts.is_empty() && self.unsaved.is_none() && !self.anew;
            match if alone { Ok(()) } else { self.save(jobs) } {
                Ok(()) => {
                    for (i, (no, p)) in puts.into_iter().enumerate() {
                        let name = p.name.clone();
                        let said = match p.put() {
                            Ok(t) => t,
                            Err(e) if alone && i == 0 => return Err(vec![e.at(no, 1)]),
                            Err(e) => format!("! lib={name} is not saved: {} (the rest of the edit is; send only this save line again)", e.msg),
                        };
                        match &mut c {
                            Some(c) => c.notes.push(said),
                            None => self.said.push(said),
                        }
                    }
                    let revs: Vec<String> = self.taken.iter().map(|r| format!("rev {r}")).collect();
                    if !revs.is_empty() {
                        self.said.push(format!(
                            "! this also took back what was changed outside in {}; comments stay",
                            revs.join(", ")
                        ));
                    }
                    return Ok(c);
                }
                Err(e) if e.code == "E_CHANGED" => {
                    self.refresh().map_err(|e| vec![e])?;
                    if two {
                        return Err(vec![e]);
                    }
                }
                Err(e) => return Err(vec![e]),
            }
        }
        Err(vec![denied(&self.file(), filetext::Denied::Changing)])
    }

    /// The names there are of a kind, for an error about one that is not ([`crate::near::name`]).
    pub fn names_of(&self, kind: &str) -> Vec<(String, String)> {
        let own = |n: &String| (n.clone(), String::new());
        match kind {
            "mesh" => self.scene.meshes.iter().map(|m| own(&m.name)).collect(),
            "mat" => self.scene.materials.iter().map(|m| own(&m.name)).collect(),
            "obj" => self.scene.objects.iter().map(|o| own(&o.name)).collect(),
            "part" => kiln_parts::catalog().iter().map(|p| (p.name.into(), p.desc.into())).collect(),
            "preset" => {
                let own = crate::library::READY.iter().map(|p| p.0);
                crate::presets::PRESETS.iter().map(|p| p.name).chain(own).map(|n| (n.into(), String::new())).collect()
            }
            _ => vec![],
        }
    }

    /// The scene for [`crate::words`].
    pub fn things(&self) -> crate::words::Things {
        crate::words::Things::new(self.text())
    }

    /// [`filetext::hold`], and one line when there is no place for a lock.
    pub(crate) fn hold(&mut self) -> Result<Option<std::fs::File>, ToolError> {
        let l = filetext::hold(&self.path).map_err(|d| denied(&self.file(), d))?;
        if l.is_none() && !std::mem::replace(&mut self.alone, true) {
            self.said.push(format!(
                "! no lock can be made next to {}: do not edit it from two programs at once",
                self.file()
            ));
        }
        Ok(l)
    }

    /// Write the scene file, its other lines as they are (atomic), and the state files; remember the snapshot. When that
    /// does not work, or somebody else wrote it since it was read, or lines nobody named would be lost, the scene goes
    /// back to what the file was. Only an edit that says `rewrite` writes the whole file, and keeps the old one.
    pub fn save(&mut self, jobs: &[String]) -> Result<(), ToolError> {
        let new = filetext::plain(&self.text());
        let anew = std::mem::take(&mut self.anew);
        let name = self.scene.name.clone();
        let back = self.back.take();
        let same = |t: &str| filetext::printed(t, &name).as_deref() == Some(new.as_str());
        let done = match &back {
            Some((t, true)) if same(t) => {
                filetext::replace(&self.path, &self.disk, t).map(|_| filetext::Stored {
                    text: t.to_string(),
                    old: None,
                })
            }
            _ => {
                let was = back.as_ref().map_or("", |b| &b.0);
                let how = filetext::How { anew, was };
                filetext::store(&self.path, &self.disk, &name, &new, how)
            }
        };
        let filetext::Stored { text: file, old } = match done {
            Ok(d) => d,
            Err(d) => {
                self.drop_unsaved();
                self.anew = anew;
                return Err(denied(&self.file(), d));
            }
        };
        if let Some(old) = old {
            let was = self.unsaved.as_ref().map(|u| u.scene.rev);
            let was = was.or(self.snaps.back().map(|x| x.rev)).unwrap_or(0);
            let old = format!(".kiln/old/{}", file_name(&old));
            self.said.push(format!(
                "! {} was written anew, without its comments; the old text is in {old} (undo brings it back)",
                self.file()
            ));
            self.rewrite = Some((was, old));
        }
        if filetext::printed(&file, &name).as_deref() != Some(new.as_str()) {
            if let Ok(d) = kiln_lang::seq::parse_doc(&file) {
                let s = d.scene.unwrap_or_else(|| Scene::new(&name));
                self.take_order(s, d.seq);
            }
        }
        let text = self.text();
        self.keep(text.clone(), file);
        self.write_past();
        // the scene is safe: a state file that cannot be written is no reason to say it is not
        if let Err(e) = self.write_state(jobs, &text) {
            self.said.push(format!("! not written: {}", e.msg));
        }
        Ok(())
    }

    /// The `PROJECT.kiln.md` text.
    pub fn state_text(&self, jobs: &[String], canon: &str) -> String {
        let s = &self.scene;
        let count = |f: &dyn Fn(&ObjKind) -> bool| s.objects.iter().filter(|o| f(&o.kind)).count();
        let mesh = count(&|k| matches!(k, ObjKind::Mesh(_)));
        let light = count(&|k| matches!(k, ObjKind::Light(_)));
        let cam = count(&|k| matches!(k, ObjKind::Camera(_)));
        // the route `render` takes by default (tools.rs auto_mode)
        let mode = match s.render.engine {
            _ if s.render.mode == kiln_ir::Mode::Fast => "native fast".into(),
            _ if s.render.mode == kiln_ir::Mode::Pt => match crate::look::fast_look(s) {
                Some(why) => format!("native fast ({why})"),
                None => "native pt".into(),
            },
            kiln_ir::Engine::Eevee | kiln_ir::Engine::Cycles => {
                let t = if s.render.engine == kiln_ir::Engine::Eevee {
                    "fast"
                } else {
                    "pt"
                };
                let d = crate::look::drops(s, &self.dir, t);
                if d.is_empty() {
                    format!("native {t}")
                } else {
                    format!("blender ({t} drops {})", d.len())
                }
            }
            kiln_ir::Engine::Workbench => "blender".into(),
        };
        let mut t = format!(
            "# Kiln project state\nAuto-written on every commit. Read this after context compaction instead of old turns.\n\nfile: {}\nrev {} · hash {:016x}\nscene {}: {} objects ({mesh} mesh, {light} light, {cam} cam), {} materials, frames {}..{} @{}fps, {}x{}, final route {mode}\n",
            self.file(),
            s.rev,
            out::fnv(&filetext::plain(canon)),
            s.name,
            s.objects.len(),
            s.materials.len(),
            s.timeline.start,
            s.timeline.end,
            report::num(s.timeline.fps as f64, 3),
            s.render.res[0],
            s.render.res[1],
        );
        if let Some(r) = self.seq.range() {
            t += &format!(
                "video edit: {} strips, {} sounds, frames {}..{} (inspect what=seq)\n",
                self.seq.strips.len(),
                self.seq.sounds.len(),
                r[0],
                r[1]
            );
        }
        for k in ["goal", "note", "decisions"] {
            if let Some(v) = s.extras.get(k) {
                t += &format!(
                    "{k}: {}\n",
                    v.as_str().map(|x| x.to_string()).unwrap_or(v.to_string())
                );
            }
        }
        t += "\n## Edits (newest first)\n";
        for l in self.log.iter().rev().take(20) {
            t += &format!("- {l}\n");
        }
        if !jobs.is_empty() {
            t += "\n## Jobs\n";
            for j in jobs.iter().rev().take(10) {
                t += &format!("- {j}\n");
            }
        }
        if !self.findings.is_empty() {
            t += "\n## Open findings\n";
            for f in &self.findings {
                t += &format!("- {}\n", crate::digest::split(f).0.trim_start_matches("! "));
            }
        }
        let cr = crate::assets::credits(&self.dir, canon);
        if !cr.is_empty() {
            t += "\n## Assets (CC0, Poly Haven)\n";
            for c in cr {
                t += &format!("- {c}\n");
            }
        }
        let cr = crate::web::credits(&self.dir, canon);
        if !cr.is_empty() {
            t += "\n## Pictures\n";
            for c in cr {
                t += &format!("- {c}\n");
            }
        }
        t += &format!(
            "\n## Resume\n`scene since={}` returns only what changed after this file was written; `edit` takes .kiln lines.\n",
            s.rev
        );
        t
    }

    /// After a finished picture of a new scene, once: how to get best quality and what that takes ([`crate::look::best_line`]).
    pub(crate) fn best(&mut self, takes: impl Fn([u32; 2], u32) -> String) -> Option<String> {
        if !self.fresh {
            return None;
        }
        let r = &self.scene.render;
        let l = crate::look::best_line(&self.scene, &takes(r.res, r.spp))?;
        self.fresh = false;
        self.write_kept();
        Some(l)
    }

    /// `.kiln/<file>.json`: the revision and the edits of this scene, for the next session. PROJECT.kiln.md is for
    /// reading, and for all scenes of the folder.
    fn write_kept(&self) {
        let log = &self.log[self.log.len().saturating_sub(20)..];
        let made = self.made.iter().rev().take(200).rev();
        let made: Vec<&Path> = made
            .map(|p| p.strip_prefix(&self.dir).unwrap_or(p))
            .collect();
        let mut k = serde_json::json!({
            "rev": self.scene.rev,
            "hash": format!("{:016x}", out::fnv(&filetext::plain(&self.text()))),
            "bytes": self.disk.len(),
            "log": log,
            "made": made,
        });
        if let Some((rev, file)) = &self.rewrite {
            k["rewrite"] = serde_json::json!({"rev": rev, "file": file});
        }
        if self.fresh {
            k["fresh"] = true.into();
        }
        // without it the next session starts from the names of the renders
        if let Ok(p) = filetext::beside(&self.path, ".json") {
            let _ = std::fs::write(p, k.to_string());
        }
    }

    fn write_state(&self, jobs: &[String], canon: &str) -> Result<(), ToolError> {
        self.write_kept();
        let p = self.dir.join(STATE);
        std::fs::write(&p, self.state_text(jobs, canon))
            .map_err(|e| ToolError::new("E_IO", format!("{}: {e}", p.display()), ""))
    }

    /// Write only the state file (jobs changed).
    pub fn touch_state(&self, jobs: &[String]) -> Result<(), ToolError> {
        self.write_state(jobs, &self.text())
    }
}

fn denied(file: &str, d: filetext::Denied) -> ToolError {
    let (code, msg, mut hint) = d.says(file);
    if matches!(d, filetext::Denied::Unkept(_)) {
        hint += ". Or, if the user agrees: the same edit with a line `rewrite` writes the whole file anew without its comments and keeps the old one in .kiln/old/";
    }
    ToolError::new(code, msg, hint)
}

/// Revisions kept for `undo` in a later session, and their size together.
const PAST: usize = 20;
const PAST_BYTES: usize = 2 << 20;

/// A revision of an earlier session, and whose edit it was.
struct Past {
    snap: Snap,
    by: String,
}

/// What [`Project::write_past`] wrote about this scene file, oldest first.
fn past(path: &Path) -> Vec<Past> {
    let read = || {
        let t = std::fs::read_to_string(filetext::beside(path, ".undo").ok()?).ok()?;
        serde_json::from_str::<Vec<serde_json::Value>>(&t).ok()
    };
    let one = |v: &serde_json::Value| {
        let file: Arc<str> = v["file"].as_str()?.into();
        Some(Past {
            snap: Snap {
                rev: v["rev"].as_u64()?,
                text: v["text"].as_str().map_or(file.clone(), Into::into),
                file,
            },
            by: v["by"].as_str()?.to_string(),
        })
    };
    let all = read().unwrap_or_default();
    all.iter().map_while(one).collect()
}

/// What [`Project::write_kept`] wrote about this scene file.
fn kept_state(path: &Path) -> Option<serde_json::Value> {
    let real = std::fs::canonicalize(path).ok()?;
    let name = format!("{}.json", file_name(&real));
    let t = std::fs::read_to_string(real.with_file_name(".kiln").join(name)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    v["rev"].is_u64().then_some(v)
}

/// Revision and edits from PROJECT.kiln.md, if it is about this file as it is now.
fn old_state(dir: &Path, file: &str, hash: &str, canon: &str) -> Option<(u64, Vec<String>)> {
    let st = std::fs::read_to_string(dir.join(STATE)).ok()?;
    st.lines()
        .find(|l| l.strip_prefix("file: ") == Some(file))?;
    let l = st.lines().find(|l| l.starts_with("rev "))?;
    let rev = l.split_whitespace().nth(1)?.parse().ok()?;
    let h = l.rsplit("hash ").next()?.trim();
    if h != hash && h != format!("{:016x}", out::fnv(canon)) {
        return None;
    }
    let edits = st.lines().skip_while(|l| *l != "## Edits (newest first)");
    let edits = edits.skip(1).take_while(|l| !l.starts_with("## "));
    let mut log: Vec<String> = edits
        .filter_map(|l| l.strip_prefix("- ").map(String::from))
        .collect();
    log.reverse();
    Some((rev, log))
}

/// The highest revision in the names of renders/ (`r12_pt_f1.png`).
fn last_render(dir: &Path) -> u64 {
    let all = std::fs::read_dir(dir.join("renders"));
    let names = all.into_iter().flatten().flatten().map(|e| e.file_name());
    let rev = |n: std::ffi::OsString| {
        let n = n.to_string_lossy().into_owned();
        n.strip_prefix('r')?.split_once('_')?.0.parse().ok()
    };
    names.filter_map(rev).max().unwrap_or(0)
}

/// Canonical text of a scene and its video edit.
pub fn doc_text(scene: &Scene, seq: &kiln_ir::seq::Sequence) -> String {
    let mut t = kiln_lang::print(scene);
    t += &kiln_lang::seq::print_seq(seq);
    t
}

/// Text of a new scene: a 50 mm camera 4 m in front looking at the origin (+Y), and a key light.
///
/// ```
/// let s = kiln_lang::parse(&kiln_mcp::project::new_scene("shot")).unwrap();
/// assert_eq!((s.name.as_str(), s.objects.len()), ("shot", 2));
/// assert_eq!(s.render.mode, kiln_ir::Mode::Fast); // pt when the user asks for best quality
/// ```
pub fn new_scene(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "kiln 1\nscene {name}\nrender mode=fast res=1280x720\n{}\n{}\n", crate::odd::START_CAM, crate::odd::START
    )
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn same_support(ga: &Geo, a: &Support, gb: &Geo, b: Option<&Support>) -> bool {
    let key = |g: &Geo, s: &Support| -> (u8, String, f32) {
        match s {
            Support::On(v) => (
                0,
                v.first()
                    .map(|j| g.insts[*j].name.clone())
                    .unwrap_or_default(),
                0.0,
            ),
            Support::Floats(j, x) => (1, g.insts[*j].name.clone(), *x),
            Support::Sunk(j, x) => (2, g.insts[*j].name.clone(), *x),
            Support::Nothing => (3, String::new(), 0.0),
            Support::Hangs(j, _) => (4, g.insts[*j].name.clone(), 0.0),
        }
    };
    match b {
        None => false,
        Some(b) => {
            let (ka, kb) = (key(ga, a), key(gb, b));
            ka.0 == kb.0 && ka.1 == kb.1 && (ka.2 - kb.2).abs() <= oracle::TOL
        }
    }
}

/// One finding about one object, before [`folded`].
struct Finding {
    kind: &'static str,
    name: String,
    text: String,
}

impl Finding {
    fn new(kind: &'static str, name: &str, text: String) -> Finding {
        let name = name.to_string();
        Finding { kind, name, text }
    }
}

/// `City.` of `City.12`, `Leaf` of `Leaf07`: what numbered names have in common.
fn family(name: &str) -> &str {
    match name.trim_end_matches(|c: char| c.is_ascii_digit()) {
        "" => name,
        f => f,
    }
}

/// Names with three or more of a family as one: `City.*(40) Lamp`.
fn families(names: &[String]) -> Vec<String> {
    let count = |f: &str| names.iter().filter(|n| family(n) == f).count();
    let mut seen = HashSet::new();
    let mut out = vec![];
    for n in names {
        let f = family(n);
        match count(f) {
            k if k < 3 => out.push(n.clone()),
            k if seen.insert(f) => out.push(format!("{f}*({k})")),
            _ => {}
        }
    }
    out
}

/// Finding lines. The same finding on three or more objects with numbered names is one line that shows the first.
fn folded(v: Vec<Finding>) -> Vec<String> {
    let mut groups: Vec<Vec<&Finding>> = vec![];
    for f in &v {
        let same =
            |g: &&mut Vec<&Finding>| g[0].kind == f.kind && family(&g[0].name) == family(&f.name);
        match groups.iter_mut().find(same) {
            Some(g) => g.push(f),
            None => groups.push(vec![f]),
        }
    }
    let mut out = vec![];
    for g in groups {
        let line = |f: &Finding| format!("{} {}", f.name, f.text);
        if g.len() < 3 {
            out.extend(g.iter().map(|f| format!("! {}", line(f))));
        } else {
            let (n, f) = (g.len(), family(&g[0].name));
            out.push(format!("! {n} of {f}* {}: {}", g[0].kind, line(g[0])));
        }
    }
    out
}

/// Objects that `code` blocks made anew or put elsewhere: place in `ga`, and in `gb` if it was there.
fn made_by_blocks(s: &Scene, ga: &Geo, gb: &Geo) -> Vec<(usize, Option<usize>)> {
    if s.code.is_empty() {
        return vec![];
    }
    let written: HashSet<&str> = s.objects.iter().map(|o| o.name.as_str()).collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let words: HashSet<&str> = s
        .code
        .iter()
        .flat_map(|c| c.text.split(move |x| !word(x)))
        .collect();
    let blocks: HashSet<&str> = s.code.iter().map(|c| c.name.as_str()).collect();
    let by_code = |n: &str| {
        !written.contains(n)
            && (words.contains(n) || n.rsplit_once('.').is_some_and(|(b, _)| blocks.contains(b)))
    };
    let was: HashMap<&str, usize> = gb
        .insts
        .iter()
        .zip(0..)
        .map(|(i, k)| (i.name.as_str(), k))
        .collect();
    ga.insts
        .iter()
        .enumerate()
        .filter(|(_, i)| by_code(&i.name))
        .map(|(k, i)| (k, was.get(i.name.as_str()).copied()))
        .filter(|(k, b)| b.is_none_or(|b| ga.insts[*k].bb != gb.insts[b].bb))
        .collect()
}

/// Whether all of a box is in the picture (true) or nothing of it (false); `None`: only [`oracle::framing`] can tell.
fn in_picture(cam: &CamView, b: &oracle::Aabb) -> Option<bool> {
    // in a panorama the points between the corners may be anywhere
    if cam.pano.is_some() {
        return None;
    }
    let corner = |k: usize| cam.project([0usize, 1, 2].map(|i| if (k >> i) & 1 == 0 { b.min[i] } else { b.max[i] }));
    let p: Vec<_> = (0..8).filter_map(corner).collect();
    let all = |f: &dyn Fn(f64, f64) -> bool| p.iter().all(|q| f(q.0, q.1));
    // rounding moves a point by far less than this
    let (lo, hi) = (1e-3, 1.0 - 1e-3);
    match p.len() {
        0 => Some(false),
        8 if all(&|u, v| u > lo && u < hi && v > lo && v < hi) => Some(true),
        8 if all(&|u, _| u < -lo) || all(&|u, _| u > 1.0 + lo) || all(&|_, v| v < -lo) || all(&|_, v| v > 1.0 + lo) => Some(false),
        _ => None,
    }
}

pub(crate) fn newly_cut(a: &oracle::Framing, b: Option<&oracle::Framing>) -> bool {
    // a floor or wall that the camera stands on or in is not cut, it fills the picture
    let set = |f: &oracle::Framing| f.behind && f.frame_pct >= 20.0;
    let bad = |f: &oracle::Framing| f.hidden || f.cut > 0.5 && !set(f);
    match b {
        None => bad(a),
        Some(b) => bad(a) && (a.cut > b.cut + 5.0 || (a.hidden && !b.hidden)),
    }
}

/// `xf Bottle, mat red_plastic, -obj Lamp` (at most `cap` items).
///
/// ```
/// use kiln_ir::*;
/// let a = kiln_lang::parse("kiln 1\nscene s\nobj A\nobj B\n").unwrap();
/// let mut b = a.clone();
/// b.objects.retain(|o| o.name != "B");
/// b.objects[0].xf.pos = [1.0, 0.0, 0.0];
/// let cs = diff(&a, &b);
/// assert_eq!(kiln_mcp::project::summary(&cs, &a, &b, 8), "-obj B, xf A");
/// let c = kiln_lang::parse("kiln 1\nscene s\nshader wood() { base = #321 }\nobj A\nobj B\n").unwrap();
/// assert_eq!(kiln_mcp::project::summary(&diff(&a, &c), &a, &c, 8), "+shader wood");
/// ```
pub fn summary(cs: &ChangeSet, before: &Scene, after: &Scene, cap: usize) -> String {
    let name = |s: &Scene, id: Id| {
        s.name_of(id)
            .map(|(_, n)| n.to_string())
            .unwrap_or(id.to_string())
    };
    let mut parts: Vec<String> = cs
        .changes
        .iter()
        .take(cap)
        .map(|c| match c {
            // only shaders came, went or changed
            Change::Scene if (&before.name, &before.extras, &before.code) == (&after.name, &after.extras, &after.code) => {
                let of = |s: &Scene, n: &str| s.mat_defs.iter().find(|d| d.name == n).cloned();
                let new = after.mat_defs.iter().filter(|d| of(before, &d.name).as_ref() != Some(d));
                let new = new.map(|d| format!("{}shader {}", if of(before, &d.name).is_none() { "+" } else { "" }, d.name));
                let gone = before.mat_defs.iter().filter(|d| of(after, &d.name).is_none()).map(|d| format!("-shader {}", d.name));
                let all: Vec<String> = new.chain(gone).collect();
                if all.is_empty() { "scene".into() } else { all.join(", ") }
            }
            Change::Add(k, i) => format!("+{} {}", k.keyword(), name(after, *i)),
            Change::Remove(k, i) => format!("-{} {}", k.keyword(), name(before, *i)),
            c => {
                let label = c.to_string();
                let label = label.split('#').next().unwrap_or("").to_string();
                match c.id() {
                    Some(i) => format!("{label} {}", name(after, i)),
                    None => label,
                }
            }
        })
        .collect();
    if cs.changes.len() > cap {
        parts.push(format!("+{} more", cs.changes.len() - cap));
    }
    parts.join(", ")
}

fn rm(
    args: &[text::Tok],
    no: usize,
    lines: &mut [(String, Option<usize>)],
    index: &mut HashMap<Key, usize>,
    errs: &mut Vec<ToolError>,
) {
    if args.is_empty() {
        errs.push(ToolError::new("E_ARG", "rm needs a name", "rm Lamp, rm mat red").at(no, 1));
        return;
    }
    let mut i = 0;
    while i < args.len() {
        let w = text::keyword(&args[i].text);
        if crate::simedit::rm(&w, args, &mut i, no, lines, index) {
            continue;
        }
        if args.len() > i + 1 && crate::rigedit::rm(&w, args, &mut i, no, lines, index, errs) {
            continue;
        }
        // lines that are found by the table alone: `rm bloom`, `rm extra note`, `rm track Go Cam.pos`
        let arg = |k: usize| args.get(i + k).map(|a| text::unquote(&a.text));
        let mut found: Vec<Key> = match kiln_lang::keys::shape(&w) {
            Some(Shape::One) if !matches!(w.as_str(), "kiln" | "scene") => {
                vec![Key::Single(w.clone()), Key::Comp(w.clone())]
            }
            Some(Shape::Extra) => arg(1).into_iter().map(Key::Extra).collect(),
            Some(Shape::Track) => match (arg(1), arg(2)) {
                (Some(c), Some(t)) if index.contains_key(&Key::Track(c.clone(), t.clone())) => {
                    vec![Key::Track(c, t)]
                }
                (Some(c), _) => {
                    let all = index.keys();
                    all.filter(|k| matches!(k, Key::Track(d, _) if *d == c))
                        .cloned()
                        .collect()
                }
                _ => vec![],
            },
            _ => vec![],
        };
        found.retain(|k| index.contains_key(k));
        if !found.is_empty() && !index.contains_key(&Key::Ent("obj", w.clone())) {
            i += match &found[..] {
                [Key::Track(_, t)] if arg(2).as_ref() == Some(t) => 3,
                [Key::Single(_) | Key::Comp(_), ..] => 1,
                _ => 2,
            };
            for j in found.iter().filter_map(|k| index.remove(k)) {
                lines[j].0.clear();
                lines[j].1 = Some(no);
            }
            continue;
        }
        if w == "comp" {
            let Some(n) = args.get(i + 1) else {
                errs.push(
                    ToolError::new("E_ARG", "rm comp needs a node name", "rm comp glow")
                        .at(no, args[i].col),
                );
                return;
            };
            let name = text::unquote(&n.text);
            let k = [Key::Comp(name.clone()), Key::Single("bloom".into())]
                .into_iter()
                .find(|k| index.contains_key(k) && (name == "bloom" || matches!(k, Key::Comp(_))));
            match k.and_then(|k| index.remove(&k)) {
                Some(j) => {
                    lines[j].0.clear();
                    lines[j].1 = Some(no);
                }
                None => {
                    let mut names: Vec<String> = index
                        .keys()
                        .filter_map(|k| match k {
                            Key::Comp(c) => Some(c.clone()),
                            Key::Single(s) if s == "bloom" => Some(s.clone()),
                            _ => None,
                        })
                        .collect();
                    names.sort();
                    errs.push(
                        ToolError::new(
                            "E_EDIT",
                            format!("no comp node '{name}'"),
                            format!("comp nodes: {}", names.join(", ")),
                        )
                        .at(no, n.col),
                    );
                }
            }
            i += 2;
            continue;
        }
        if w == "geo" {
            let Some(n) = args.get(i + 1) else {
                errs.push(
                    ToolError::new("E_ARG", "rm geo needs an object", "rm geo Trees")
                        .at(no, args[i].col),
                );
                return;
            };
            let on = text::unquote(&n.text);
            let ks: Vec<Key> = index
                .keys()
                .filter(|k| matches!(k, Key::Geo(o, _) if *o == on))
                .cloned()
                .collect();
            if ks.is_empty() {
                errs.push(
                    ToolError::new("E_EDIT", format!("'{on}' has no geo lines"), "").at(no, n.col),
                );
            }
            for k in ks {
                if let Some(j) = index.remove(&k) {
                    lines[j].0.clear();
                    lines[j].1 = Some(no);
                }
            }
            i += 2;
            continue;
        }
        let (ns, name, col) = match (text::namespace(&w), args.get(i + 1)) {
            // `rm mat red`: kind word then name
            (Some(ns), Some(n))
                if (w != text::unquote(&args[i].text) || args.len() > 1)
                    && index.contains_key(&Key::Ent(ns, text::unquote(&n.text))) =>
            {
                i += 2;
                (Some(ns), text::unquote(&n.text), n.col)
            }
            // `rm mat Redd`: the slip is in the name, not in the kind
            (Some(ns), Some(n)) if args.len() == 2 && !index.keys().any(|k| matches!(k, Key::Ent(_, x) if *x == text::unquote(&args[i].text) || *x == text::unquote(&n.text))) => {
                let names: Vec<&str> = index.keys().filter_map(|k| if let Key::Ent(s, x) = k { (*s == ns).then_some(x.as_str()) } else { None }).collect();
                let name = text::unquote(&n.text);
                errs.push(ToolError::new("E_EDIT", format!("no {ns} '{name}'"), did_you_mean(&name, &names)).at(no, n.col));
                return;
            }
            _ => {
                i += 1;
                (None, text::unquote(&args[i - 1].text), args[i - 1].col)
            }
        };
        let key = match ns {
            Some(ns) => Key::Ent(ns, name.clone()),
            None => {
                let obj = Key::Ent("obj", name.clone());
                if index.contains_key(&obj) {
                    obj
                } else {
                    match index
                        .keys()
                        .find(|k| matches!(k, Key::Ent(_, n) if *n == name))
                    {
                        Some(k) => k.clone(),
                        None => {
                            let names: Vec<&str> = index
                                .keys()
                                .filter_map(|k| match k {
                                    Key::Ent(_, n) => Some(n.as_str()),
                                    _ => None,
                                })
                                .collect();
                            errs.push(
                                ToolError::new(
                                    "E_EDIT",
                                    format!("nothing named '{name}'"),
                                    did_you_mean(&name, &names),
                                )
                                .at(no, col),
                            );
                            continue;
                        }
                    }
                }
            }
        };
        let Some(li) = index.remove(&key) else {
            errs.push(ToolError::new("E_EDIT", format!("nothing named '{name}'"), "").at(no, col));
            continue;
        };
        lines[li].0.clear();
        lines[li].1 = Some(no);
        if let Key::Ent("clip", n) = &key {
            // a clip's tracks go with it (v7 product r1: `rm focus` left `track focus ...` and
            // the edit failed to parse)
            let tracks: Vec<Key> = index
                .keys()
                .filter(|k| matches!(k, Key::Track(c, _) if c == n))
                .cloned()
                .collect();
            for k in tracks {
                if let Some(j) = index.remove(&k) {
                    lines[j].0.clear();
                }
            }
        }
        if let Key::Ent("obj", n) = &key {
            // its geo lines go with it
            let geos: Vec<Key> = index
                .keys()
                .filter(|k| matches!(k, Key::Geo(o, _) if o == n))
                .cloned()
                .collect();
            for k in geos {
                if let Some(j) = index.remove(&k) {
                    lines[j].0.clear();
                }
            }
        }
        if let Key::Ent("obj", n) = &key {
            // what it does: smoke, liquid, particles, body, ...
            for (l, _) in lines.iter_mut() {
                let k = text::key(&text::tokens(l));
                let its = match &k {
                    // `bone`, `con`, .. have their own rules below
                    Some(Key::Rig(kw, o, _)) => o == n && matches!(kw.as_str(), "smoke" | "liquid" | "particles" | "body" | "cloth"),
                    Some(_) => false,
                    None => kiln_lang::keys::part(l).is_some_and(|p| p.1 == *n),
                };
                if its {
                    k.map(|k| index.remove(&k));
                    l.clear();
                }
            }
            // the paint on it
            let on = |t: &text::Tok| text::kv(&t.text).is_some_and(|(k, v)| k == "on" && text::unquote(v) == *n);
            for (l, _) in lines.iter_mut() {
                let t = text::tokens(l);
                if t.first().is_some_and(|t| text::keyword(&t.text) == "paint") && t.iter().any(on) {
                    text::key(&t).map(|k| index.remove(&k));
                    l.clear();
                }
            }
            // its rig lines and `armature=` / `bone=` uses
            crate::rigedit::rm_obj(n, no, lines, index);
            crate::simedit::rm_obj(n, no, lines, index);
            // and the `sharp=` of cameras that had it in focus
            for (l, _) in lines.iter_mut() {
                let t = text::tokens(l);
                let on = |t: &text::Tok| text::kv(&t.text).is_some_and(|(k, v)| k == "sharp" && text::unquote(v) == *n);
                if t.first().is_some_and(|t| text::keyword(&t.text) == "cam") && t.iter().any(on) {
                    *l = text::drop_key(l, "sharp", 1);
                }
            }
        }
        if let Key::Ent("obj", n) = &key {
            // drop its tracks, unparent its children
            let tracks: Vec<Key> = index
                .keys()
                .filter(
                    |k| matches!(k, Key::Track(_, t) if t.split('.').next() == Some(n.as_str())),
                )
                .cloned()
                .collect();
            for k in tracks {
                if let Some(j) = index.remove(&k) {
                    lines[j].0.clear();
                }
            }
            for l in lines.iter_mut() {
                let t = text::tokens(&l.0);
                if t.iter().any(|x| {
                    text::kv(&x.text).is_some_and(|(k, v)| k == "parent" && text::unquote(v) == *n)
                }) {
                    l.0 = text::drop_key(&l.0, "parent", 1);
                    l.1 = Some(no);
                }
            }
        }
    }
}

/// `did you mean 'X'?` for the closest name (edit distance <= 3).
///
/// ```
/// assert_eq!(kiln_mcp::project::did_you_mean("Botle", &["Bottle", "Glass"]), "did you mean 'Bottle'?");
/// ```
/// `did you mean 'ShadeG'? ` + `; ` when an entity of that kind has nearly this name, else empty.
fn near(k: &Key, index: &HashMap<Key, usize>) -> String {
    let Key::Ent(ns, n) = k else {
        return String::new();
    };
    let mut best: Vec<(usize, &String)> = index
        .keys()
        .filter_map(|x| match x {
            Key::Ent(a, m) if a == ns => Some(m),
            _ => None,
        })
        .map(|m| (lev(m, n), m))
        .filter(|(d, m)| *d * 3 <= n.len().min(m.len()))
        .collect();
    best.sort();
    best.first()
        .map(|(_, m)| format!("did you mean '{m}'?; "))
        .unwrap_or_default()
}

/// Is this a line about the start lamp?
fn names_lamp(st: &str) -> bool {
    let t = text::tokens(st);
    t.first().is_some_and(|w| w.text == "light") && t.get(1).is_some_and(|n| text::unquote(&n.text) == "Key")
}

/// All motion of `s`. With a sea its moves and code come first: what lies on the water goes with it.
fn motion(s: &Scene, dir: &Path, cache: &mut MeshCache) -> Anim {
    match s.has_sea() {
        true => Anim::load(&crate::geolower::lowered(s, dir).0, &mut cache.assets),
        _ => Anim::load(s, &mut cache.assets),
    }
}

/// The names that `add part=.. name=N` and `add asset=.. name=N` lines of one edit give, and the asset's id.
fn made_here(stmts: &[(usize, String)]) -> HashMap<String, Option<String>> {
    let mut out = HashMap::new();
    for (no, st) in stmts {
        let t = text::tokens(st);
        if t.first().map(|t| text::keyword(&t.text)).as_deref() != Some("add") {
            continue;
        }
        let Ok(kv) = crate::parts::words(&t[1..], *no) else {
            continue;
        };
        if kv.iter().any(|(k, _)| k == "part" || k == "asset") {
            let of = |w: &str| kv.iter().find(|(k, _)| k == w).map(|(_, v)| v.clone());
            let id = of("asset").map(|a| a.rsplit(':').next().unwrap_or("").to_string());
            if let Some(n) = of("name") {
                out.insert(n, id);
            }
        }
    }
    out
}

/// The statements that speak of a thing this edit adds, `names`: they run after the adds, wherever they stand. What they
/// make themselves (a lamp with `only=Mug`) is waited for as well, and later lines on the same thing keep their order.
fn waiting(stmts: &[(usize, String)], mut names: HashSet<String>, has: &dyn Fn(&str) -> bool) -> HashSet<usize> {
    const KINDS: &[&str] = &[
        "obj", "cam", "light", "body", "joint", "cloth", "strands", "particles", "force", "rule", "smoke", "liquid", "water", "wave", "float", "geo", "con", "ik",
        "track", "shot", "move", "lineart",
    ];
    let (mut out, mut keys) = (HashSet::new(), HashSet::new());
    if names.is_empty() {
        return out;
    }
    loop {
        let n = out.len();
        for (no, st) in stmts {
            let t = text::tokens(st);
            let kw = t.first().map(|t| text::keyword(&t.text)).unwrap_or_default();
            if out.contains(no) || !KINDS.contains(&kw.as_str()) || text::is_code(st) || t.len() < 2 {
                continue;
            }
            let own = text::unquote(&t[1].text);
            // an object with a shape of its own is no part: a clash
            let shape = kw == "obj" && t.iter().any(|t| text::kv(&t.text).is_some_and(|k| k.0 == "mesh")) && names.contains(&own);
            let key = text::key(&t);
            let same = key.as_ref().is_some_and(|k| keys.contains(k));
            if shape || !(same || names.iter().any(|n| crate::held::mentions(st, n, ""))) {
                continue;
            }
            out.insert(*no);
            keys.extend(key);
            if matches!(kw.as_str(), "obj" | "cam" | "light" | "particles" | "smoke" | "liquid" | "water") && !has(&own) {
                names.insert(own);
            }
        }
        if out.len() == n {
            return out;
        }
    }
}

/// `s` with the lines that waited for the adds of the edit, each merged as if the scene had been there before.
fn after_adds(s: Scene, late: &[(usize, String)], stmts: &[(usize, String)]) -> Result<Scene, Vec<ToolError>> {
    if late.is_empty() {
        return Ok(s);
    }
    let mut lines: Vec<(String, Option<usize>)> = kiln_lang::code::fold(&kiln_lang::print(&s)).lines().map(|l| (l.to_string(), None)).collect();
    let mut index: HashMap<Key, usize> = lines.iter().enumerate().filter_map(|(i, l)| Some((text::key(&text::tokens(&l.0))?, i))).collect();
    let mut errs = vec![];
    for (no, st) in late {
        let k = text::key(&text::tokens(st));
        let at = match &k {
            Some(k) => index.get(k).copied(),
            None => crate::simedit::same(st, &lines),
        };
        let Some(i) = at else {
            index.extend(k.map(|k| (k, lines.len())));
            lines.push((st.clone(), Some(*no)));
            continue;
        };
        let m = match k {
            Some(_) => crate::seqedit::merge(&lines[i].0, st).map(|m| crate::look::focus_switch(st, m)),
            None => crate::simedit::merge(&lines[i].0, st),
        };
        match m {
            Ok(m) => lines[i] = (m, Some(*no)),
            Err(m) => errs.push(ToolError::new("E_EDIT", m, "").at(*no, 1)),
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let txt: Vec<&str> = lines.iter().map(|l| l.0.as_str()).collect();
    kiln_lang::parse(&kiln_lang::code::unfold(&txt.join("\n"))).map_err(|es| es.iter().map(|e| map_err(e, &lines, stmts)).collect())
}

/// What a line is about, to find it again. A coat of hair has no key of its own, as a thing can have several: it goes by
/// the thing and its place on it.
pub(crate) fn about(l: &str) -> Option<String> {
    let key = text::key(&text::tokens(l)).map(|k| format!("{k:?}"));
    key.or_else(|| kiln_lang::keys::part(l).filter(|p| p.0 == "strands").map(|p| format!("{p:?}")))
}

/// `s` with its lines changed by `f`, re-parsed.
pub(crate) fn rewrite(s: &Scene, f: impl FnOnce(&mut Vec<String>) -> Result<(), ToolError>) -> Result<Scene, ToolError> {
    let mut lines: Vec<String> = kiln_lang::code::fold(&kiln_lang::print(s)).lines().map(str::to_string).collect();
    f(&mut lines)?;
    kiln_lang::parse(&kiln_lang::code::unfold(&lines.join("\n"))).map_err(|es| {
        let e = &es[0];
        ToolError::new("E_PARSE", e.msg.clone(), e.hint.clone())
    })
}

/// Statement lines merged into `lines`: known names change only the keys given.
pub(crate) fn merge_in(lines: &mut Vec<String>, new: &[String]) -> Result<(), ToolError> {
    let mut at: HashMap<String, usize> = lines.iter().enumerate().rev().filter_map(|(i, l)| Some((about(l)?, i))).collect();
    for l in new {
        let a = about(l);
        if let Some(i) = a.as_ref().and_then(|a| at.get(a)) {
            lines[*i] = text::merge(&lines[*i], l).map_err(|m| ToolError::new("E_EDIT", m, ""))?;
        } else {
            at.extend(a.map(|a| (a, lines.len())));
            lines.push(l.clone());
        }
    }
    Ok(())
}

/// `s` with statement lines merged in (known names change only the keys given), re-parsed.
pub(crate) fn upsert(s: &Scene, new: &[String]) -> Result<Scene, ToolError> {
    rewrite(s, |lines| merge_in(lines, new))
}

/// What the lines of `o` say for the property group `g`; empty when keys of it have nothing to override.
fn value(o: &kiln_ir::Object, g: Prop) -> Vec<f32> {
    match (&o.kind, g) {
        (_, Prop::Pos) => o.xf.pos.to_vec(),
        (_, Prop::Rot) => o.xf.rot.to_vec(),
        (_, Prop::Scale) => o.xf.scale.to_vec(),
        (_, Prop::Vis) => vec![f32::from(o.visible)],
        (ObjKind::Light(l), Prop::Power) => vec![l.power],
        (ObjKind::Light(l), Prop::Color) => l.color.to_vec(),
        (ObjKind::Light(l), Prop::Radius) => vec![l.radius],
        (ObjKind::Light(l), Prop::Angle) => vec![l.angle],
        (ObjKind::Light(l), Prop::Cone) => vec![l.cone],
        (ObjKind::Light(l), Prop::Size) => l.size.to_vec(),
        (ObjKind::Camera(c), Prop::Lens) => vec![c.lens],
        (ObjKind::Camera(c), Prop::Shift) => c.shift.to_vec(),
        (ObjKind::Camera(c), Prop::Focus) => c.dof.as_ref().map_or(vec![], |d| vec![d.focus]),
        (ObjKind::Camera(c), Prop::Fstop) => c.dof.as_ref().map_or(vec![], |d| vec![d.fstop]),
        _ => vec![],
    }
}

/// Edit distance (case-insensitive).
pub fn lev(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.to_lowercase().chars().collect();
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let c = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + c);
        }
        prev = cur;
    }
    prev[b.len()]
}

pub fn did_you_mean(got: &str, opts: &[&str]) -> String {
    let mut best: Vec<(usize, &str)> = opts.iter().map(|o| (lev(got, o), *o)).collect();
    best.sort();
    match best.first() {
        Some((d, n)) if *d <= 3 => format!("did you mean '{n}'?"),
        _ => String::new(),
    }
}

/// Index of the entry a line of the unfolded text is in, and how many lines into it.
fn refold(line: usize, lines: &[(String, Option<usize>)]) -> (usize, usize) {
    let mut left = line.wrapping_sub(1);
    for (i, l) in lines.iter().enumerate() {
        let n = 1 + l.0.matches(kiln_lang::code::FOLD).count();
        if left < n {
            return (i, left);
        }
        left -= n;
    }
    (usize::MAX, 0)
}

/// A mistake in a `code` block: the place is in the edit text when the block came with it.
fn code_err(
    e: &kiln_lang::Error,
    line: &str,
    down: usize,
    no: Option<usize>,
    stmts: &[(usize, String)],
) -> ToolError {
    let te = ToolError::new("E_CODE", e.msg.clone(), e.hint.clone());
    let st = stmts
        .iter()
        .find(|(n, _)| Some(*n) == no)
        .map_or("", |s| s.1.as_str());
    let body = |s: &str| {
        s.find('{')
            .map(|i| (s[..i].chars().count(), s[i..].to_string()))
    };
    match (body(line), body(st), no) {
        (Some((a, x)), Some((b, y)), Some(no)) if x == y => te.at(
            no + down,
            if down == 0 {
                (e.col + b).saturating_sub(a).max(1)
            } else {
                e.col
            },
        ),
        (.., Some(no)) if down == 0 => te.at(no, 1),
        _ => ToolError::new(
            "E_CODE",
            format!("{} (line {}:{} of the block)", e.msg, down + 1, e.col),
            e.hint.clone(),
        ),
    }
}

fn map_err(
    e: &kiln_lang::Error,
    lines: &[(String, Option<usize>)],
    stmts: &[(usize, String)],
) -> ToolError {
    let (at, down) = refold(e.line, lines);
    if let Some((l, no)) = lines.get(at).filter(|l| text::is_code(&l.0)) {
        return code_err(e, l, down, *no, stmts);
    }
    // `E_COMP_UNSUPPORTED: ...` messages carry their own code
    if let Some((code, msg)) = e
        .msg
        .split_once(": ")
        .filter(|(c, _)| c.starts_with("E_COMP"))
    {
        let code: &'static str = if code == "E_COMP_UNSUPPORTED" {
            "E_COMP_UNSUPPORTED"
        } else {
            "E_COMP"
        };
        let mut te = map_err(
            &kiln_lang::Error::new(e.line, e.col, msg, e.hint.clone()),
            lines,
            stmts,
        );
        te.code = code;
        return te;
    }
    let Some((txt, origin)) = lines.get(at) else {
        return ToolError::new("E_PARSE", e.msg.clone(), e.hint.clone());
    };
    match origin {
        // a line of a block
        Some(no) if down > 0 => ToolError::new("E_PARSE", e.msg.clone(), e.hint.clone()).at(no + down, e.col),
        Some(no) => {
            // locate the offending token of the merged line in the statement
            let tok: String = txt
                .chars()
                .skip(e.col.saturating_sub(1))
                .take_while(|c| !c.is_whitespace())
                .collect();
            let key = tok.split('=').next().unwrap_or("").to_string();
            let has = |s: &str| text::tokens(s).iter().any(|t| t.text == tok || !key.is_empty() && text::kv(&t.text).is_some_and(|k| k.0 == key));
            let last = stmts.iter().find(|(n, _)| n == no);
            // several statements about one thing are one line: the mistake is where the word is
            let of = last.map(|s| text::key(&text::tokens(&s.1)));
            let other = || stmts.iter().rev().find(|s| s.0 < *no && of.as_ref().is_some_and(|k| k.is_some() && text::key(&text::tokens(&s.1)) == *k) && has(&s.1));
            let of = last.filter(|s| has(&s.1)).or_else(other).or(last);
            let (no, st) = of.map_or((no, ""), |s| (&s.0, s.1.as_str()));
            let col = if key.is_empty() {
                1
            } else {
                // the key itself before a name it is a part of
                text::tokens(st)
                    .iter()
                    .find(|t| t.text == tok || text::kv(&t.text).is_some_and(|k| k.0 == key))
                    .map(|t| t.col)
                    .or(st.find(&key).map(|i| st[..i].chars().count() + 1))
                    .unwrap_or(1)
            };
            let mut hint = e.hint.clone();
            if e.msg.starts_with("unknown statement") && hint.contains("statements: kiln") {
                // edit-only statements the .kiln parser does not know
                hint += " key add rm import undo (key <obj> frame=N pos= rot= scale= vis=)";
            }
            ToolError::new("E_PARSE", e.msg.clone(), hint).at(*no, col)
        }
        None => ToolError::new(
            "E_PARSE",
            format!("{} (in scene line `{}`)", e.msg, out::clip(txt, 80)),
            if e.hint.is_empty() {
                "edit or rm that line too".to_string()
            } else {
                e.hint.clone()
            },
        ),
    }
}

/// Lines of `new` that differ from `old`, by line key; removed keys as `rm` lines.
///
/// ```
/// let old = "kiln 1\nscene s\nobj A pos=0,0,1\nobj B\n";
/// let new = "kiln 1\nscene s\nobj A pos=0,0,2\nobj C\n";
/// assert_eq!(kiln_mcp::project::changed_lines(old, new), vec!["obj A pos=0,0,2", "obj C", "rm obj B"]);
/// ```
pub fn changed_lines(old: &str, new: &str) -> Vec<String> {
    let keyed = |t: &str| -> Vec<(Option<Key>, String)> {
        body(t)
            .into_iter()
            .map(|l| (text::key(&text::tokens(&l)), l))
            .collect()
    };
    let o = keyed(old);
    let n = keyed(new);
    let om: HashMap<&Key, &str> = o
        .iter()
        .filter_map(|(k, l)| k.as_ref().map(|k| (k, l.as_str())))
        .collect();
    // lines without a key: each as often as it was there
    let mut left: HashMap<&str, i32> = HashMap::new();
    for (_, l) in o.iter().filter(|x| x.0.is_none()) {
        *left.entry(l).or_default() += 1;
    }
    let nkeys: HashSet<&Key> = n.iter().filter_map(|(k, _)| k.as_ref()).collect();
    let mut out = vec![];
    for (k, l) in &n {
        let same = match k {
            Some(k) => om.get(k) == Some(&l.as_str()),
            None => left.get_mut(l.as_str()).is_some_and(|n| {
                *n -= 1;
                *n >= 0
            }),
        };
        if !same {
            out.push(l.clone());
        }
    }
    let mut gone = vec![];
    for (k, l) in &o {
        match k {
            Some(k) if !nkeys.contains(k) => gone.push(text::rm_line(k)),
            Some(_) => {}
            None => {
                let n = left.entry(l.as_str()).or_default();
                if *n > 0 {
                    *n -= 1;
                    gone.push(match kiln_lang::keys::part(l) {
                        Some((kw, on, which)) => format!("rm {kw} {} {which}", text::quote(&on)),
                        None => format!("rm {l}"),
                    });
                }
            }
        }
    }
    out.extend(gone);
    out
}

/// `; dropped N: what (why), ...` for an import report, first 3 shown, capped near 160 chars.
///
/// ```
/// use kiln_io::import::Dropped;
/// assert_eq!(kiln_mcp::project::dropped_note(&[]), "");
/// let d = vec![Dropped { what: "gltf.ext.X".into(), why: "glTF extension not supported".into() }];
/// assert_eq!(kiln_mcp::project::dropped_note(&d), "; dropped 1: gltf.ext.X (glTF extension not supported)");
/// ```
pub fn dropped_note(d: &[kiln_io::import::Dropped]) -> String {
    if d.is_empty() {
        return String::new();
    }
    let mut s = format!("; dropped {}:", d.len());
    for (i, x) in d.iter().take(3).enumerate() {
        let item = format!("{} {} ({})", if i > 0 { "," } else { "" }, x.what, x.why);
        if s.len() + item.len() > 160 {
            break;
        }
        s += &item;
    }
    if d.len() > 3 {
        s += ", ...";
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera that moves looks closely at few of many things, and leaves out none that it cut.
    #[test]
    fn a_moved_camera_looks_closely_at_few_things() {
        let mut t = String::from("kiln 1\nscene s\nrender res=640x360\nmesh box cube size=0.4\n");
        for i in 0..600 {
            t += &format!("obj T{i} mesh=box pos={},{},0.2\n", (i % 30) as f32 * 0.5 - 7.25, (i / 30) as f32 * 0.5);
        }
        let (anim, mut cache) = (Anim::default(), MeshCache::new("."));
        let mut at = |cam: &str| {
            let s = kiln_lang::parse(&format!("{t}cam Main lens=35 {cam}\n")).unwrap();
            let g = Geo::build(&s, &anim, &mut cache, 0);
            let c = CamView::active(&s, &anim, &g.world, 0).unwrap();
            (g, c)
        };
        let (gb, cb) = at("pos=0,-14,8 rot=65,0,0");
        let (ga, ca) = at("pos=2,-14,8 rot=65,0,0");
        let (mut close, mut named) = (0, 0);
        for (i, inst) in ga.insts.iter().enumerate() {
            let skip = in_picture(&ca, &inst.bb) == Some(true) || in_picture(&cb, &gb.insts[i].bb) == Some(false);
            let (fa, fb) = (oracle::framing(&ga, &ca, i), oracle::framing(&gb, &cb, i));
            let cut = newly_cut(&fa, Some(&fb)) && fb.frame_pct >= 0.1;
            assert!(!(skip && cut), "{}", inst.name);
            close += usize::from(!skip);
            named += usize::from(cut);
        }
        assert!(named > 0 && close * 4 < ga.insts.len(), "{named} cut, {close} looked at");
    }
}
