//! Your own library: a folder of saved things. `inspect what=assets sel=chair` finds them, `edit add lib=chair at=x,y`
//! brings one into the scene, `edit save lib=chair obj=Chair about="oak, four legs"` puts one there.
//!
//! The folder is `$KILN_LIB` (several with the path separator of the system between them; the first one takes what is
//! saved), else `library` in the Kiln home folder. In it lies whatever belongs together: `.kiln` files and models
//! (glb, gltf, obj, stl, ply, fbx), in folders if you like. The name of a thing is its path without the ending
//! (`furniture/chair`), the comment at the top of a `.kiln` file says what it is. A folder with a `.kiln` file of its own
//! name (`chair/chair.kiln`) is one thing, the files beside it belong to it.
//!
//! What a thing needs (meshes, pictures) is copied into the project, so the project never depends on the library.
use crate::carry;
use crate::out::ToolError;
use kiln_ir::{GeoArg, GeoNode, Id, Kind, ObjKind, Scene};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// `inspect what=help sel=lib`.
pub const HELP: &str = "lib: your own library, a folder of saved things ($KILN_LIB, else ~/.kiln/library): .kiln files and models (glb, gltf, obj, stl, ply, fbx), in folders if you like
  inspect what=assets sel=\"oak chair\" finds them by name and description (sel=lib lists all)
  add lib=chair at=x,y[,z] on=Obj rot=0,0,90 scale=1 name=N brings one in, bottom centre at the spot, its files copied to assets/lib/
  save lib=furniture/chair obj=Chair,Cushion about=\"oak chair, four legs\" [replace=1] keeps objects of this scene with all that hangs on them (children, materials, bones, clips, files)
  add preset=campfire at=x,y does the same with a thing that comes with Kiln: campfire (logs, stones, fire, smoke, sparks and its light)
Example: `save lib=vase obj=Vase about=\"clay vase\"`, in any scene later `add lib=vase at=1,0`";

/// Things that come with Kiln: `add preset=<name>` works like `add lib=<name>`.
pub(crate) const READY: [(&str, &str); 1] = [("campfire", include_str!("../../../presets/smoke/campfire.kiln"))];

/// One of [`READY`].
///
/// ```
/// let (it, s) = kiln_mcp::library::preset("campfire").unwrap();
/// assert!(it.about.starts_with("A camp fire") && s.has_phys());
/// assert!(kiln_mcp::library::preset("fire").unwrap_err().to_string().contains("campfire"));
/// ```
pub fn preset(name: &str) -> Result<(Item, Scene), ToolError> {
    let Some((n, t)) = READY.iter().find(|p| p.0.eq_ignore_ascii_case(name)) else {
        return Err(err(format!("no preset '{name}'"), format!("there is: {}", READY.map(|p| p.0).join(", "))));
    };
    let s = kiln_lang::parse(t).map_err(|e| err(format!("preset {n}: {}", e[0]), ""))?;
    let about = t.lines().find_map(|l| l.strip_prefix("# ")).unwrap_or("").to_string();
    Ok((Item { name: n.to_string(), path: PathBuf::new(), about }, s))
}

/// Where a copy goes in the project.
const DIR: &str = "assets/lib";

/// One thing in the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub path: PathBuf,
    /// The comment at the top of a `.kiln` file.
    pub about: String,
}

fn err(msg: impl Into<String>, hint: impl Into<String>) -> ToolError {
    ToolError::new("E_LIB", msg, hint)
}

/// The library's folders, first the one that things are saved to.
pub fn folders() -> Vec<PathBuf> {
    if let Some(v) = std::env::var_os("KILN_LIB").filter(|v| !v.is_empty()) {
        return std::env::split_paths(&v).collect();
    }
    let home = std::env::var_os("KILN_HOME").map(PathBuf::from);
    let home = home.or_else(|| Some(PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?).join(".kiln")));
    home.map(|h| h.join("library")).into_iter().collect()
}

/// The first comment of a scene.
fn about(p: &Path) -> String {
    use std::io::Read;
    let mut b = vec![];
    let read = std::fs::File::open(p).and_then(|f| f.take(4096).read_to_end(&mut b));
    if read.is_err() {
        return String::new();
    }
    let t = String::from_utf8_lossy(&b).into_owned();
    let lines = t.lines().take_while(|l| l.starts_with('#')).map(|l| l.trim_start_matches('#').trim());
    lines.filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

fn walk(root: &Path, at: &Path, deep: usize, out: &mut Vec<Item>) {
    let Ok(rd) = std::fs::read_dir(at) else { return };
    let mut all: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    all.sort();
    let name = |p: &Path| p.strip_prefix(root).unwrap_or(p).with_extension("").to_string_lossy().replace('\\', "/");
    // a thing with its files
    let own = at.file_name().map(|n| at.join(format!("{}.kiln", n.to_string_lossy())));
    if let Some(p) = own.filter(|p| at != root && p.is_file()) {
        out.push(Item { name: at.strip_prefix(root).unwrap_or(at).to_string_lossy().replace('\\', "/"), about: about(&p), path: p });
        return;
    }
    for p in all {
        if p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            continue;
        }
        if p.is_dir() {
            if deep > 0 {
                walk(root, &p, deep - 1, out);
            }
        } else if p.extension().is_some_and(|e| e == "kiln") {
            out.push(Item { name: name(&p), about: about(&p), path: p });
        } else if crate::filein::opens(&p) && !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("bvh")) {
            out.push(Item { name: name(&p), about: String::new(), path: p });
        }
    }
}

/// Everything in the library.
pub fn items(folders: &[PathBuf]) -> Vec<Item> {
    let mut out = vec![];
    for f in folders {
        walk(f, f, 5, &mut out);
    }
    out
}

fn hits<'a>(all: &'a [Item], q: &str) -> Vec<&'a Item> {
    let words: Vec<String> = q.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty() && *w != "lib").map(str::to_lowercase).collect();
    let score = |i: &Item| -> Option<usize> {
        let (n, a) = (i.name.to_lowercase(), i.about.to_lowercase());
        // `chairs` finds `chair`
        let has = |t: &str, w: &str| t.contains(w) || w.strip_suffix('s').is_some_and(|w| w.len() > 2 && t.contains(w));
        words.iter().map(|w| if has(&n, w) { Some(3) } else { has(&a, w).then_some(1) }).sum()
    };
    let mut v: Vec<_> = all.iter().filter_map(|i| Some((score(i)?, i))).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    v.into_iter().map(|x| x.1).collect()
}

/// The things that fit the words `q` (several searches with commas); empty when nothing does.
pub fn search(q: &str) -> String {
    let all = items(&folders());
    let mut out: Vec<String> = vec![];
    for q in q.split(',') {
        let h = hits(&all, q);
        for i in h.iter().take(20) {
            let l = format!("lib={} {}", crate::text::quote(&i.name), i.about);
            if !out.contains(&l) {
                out.push(l);
            }
        }
        if h.len() > 20 {
            out.push(format!("+{} more for {}", h.len() - 20, q.trim()));
        }
    }
    if !out.is_empty() {
        out.insert(0, "your library (edit `add lib=<name> at=x,y`):".into());
    }
    out.join("\n")
}

fn find(all: &[Item], name: &str) -> Result<Item, ToolError> {
    let leaf = |i: &Item| i.name.rsplit('/').next().unwrap_or("").to_lowercase();
    let want = name.trim_matches('/').to_lowercase();
    let same: Vec<_> = all.iter().filter(|i| i.name.to_lowercase() == want).collect();
    let ends: Vec<_> = all.iter().filter(|i| leaf(i) == want).collect();
    match (&same[..], &ends[..]) {
        ([a, ..], _) | ([], [a]) => Ok((*a).clone()),
        ([], []) => {
            let near = hits(all, name);
            let near: Vec<_> = near.iter().take(5).map(|i| i.name.as_str()).collect();
            let hint = if near.is_empty() { "inspect what=assets sel=lib lists the library".into() } else { format!("there is {}", near.join(", ")) };
            Err(err(format!("nothing called '{name}' in the library"), hint))
        }
        ([], many) => Err(err(format!("'{name}' is there {} times", many.len()), many.iter().take(5).map(|i| i.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// Letters, digits, `-`, `_` and `/` of a name; no way out of the folder.
fn slug(name: &str) -> Option<String> {
    let parts: Vec<String> = name
        .split(['/', '\\'])
        .map(|p| p.trim().chars().map(|c| if c.is_alphanumeric() || "-_".contains(c) { c } else { '_' }).collect::<String>())
        .collect();
    (!parts.is_empty() && parts.iter().all(|p| !p.is_empty())).then(|| parts.join("/"))
}

/// The thing `name` as a scene of its own, its files copied below `dir` and named from there.
pub fn load(name: &str, dir: &Path) -> Result<(Item, Scene), ToolError> {
    let it = find(&items(&folders()), name)?;
    let s = read(&it, dir)?;
    Ok((it, s))
}

fn read(it: &Item, dir: &Path) -> Result<Scene, ToolError> {
    let bad = |m: String| err(format!("{}: {m}", it.name), "the file in the library has to be put right");
    let ext = it.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let base = std::path::absolute(&it.path).map_err(|e| bad(e.to_string()))?;
    let there = base.parent().unwrap_or(Path::new("/")).to_path_buf();
    if ext != "kiln" && ext != "glb" && ext != "gltf" {
        // these become one .glb with everything in it, next to the scene
        let a = crate::filein::Ask { file: base.to_string_lossy().into_owned(), ..Default::default() };
        return Ok(crate::filein::read(dir, &a)?.scene);
    }
    let file = base.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let text = if ext == "kiln" { std::fs::read_to_string(&base).map_err(|e| bad(e.to_string()))? } else { format!("mesh M from \"{file}\"\n") };
    let main = there.join(if ext == "kiln" { file.clone() } else { "x.kiln".into() });
    let set = carry::collect(&main, &text).map_err(bad)?;
    let leaf = slug(it.name.rsplit('/').next().unwrap_or("x")).unwrap_or_else(|| "x".into());
    let to = format!("{DIR}/{leaf}-{:08x}", set.hash("") as u32);
    // the copy without the scene itself; an earlier copy is the same
    let (sub, text) = set.main();
    if set.count() > 1 && !dir.join(&to).exists() {
        // whole or not at all
        let part = dir.join(format!("{to}.part"));
        let _ = std::fs::remove_dir_all(&part);
        set.write_files(&part).map_err(bad)?;
        std::fs::rename(&part, dir.join(&to)).map_err(|e| bad(e.to_string()))?;
    }
    let home = Path::new(&to).join(&sub);
    if ext != "kiln" {
        let a = crate::filein::Ask { file: home.join(&file).to_string_lossy().replace('\\', "/"), ..Default::default() };
        return Ok(crate::filein::read(dir, &a)?.scene);
    }
    let text = carry::rename(&text, &dir.join(&home), |f| Some(format!("{}/{f}", home.to_string_lossy().replace('\\', "/"))));
    let mut s = kiln_lang::parse(&text).map_err(|e| {
        let e = &e[0];
        bad(format!("line {}: {}; {}", e.line, e.msg, e.hint))
    })?;
    // its own camera, sun and cuts stay behind
    let gone: Vec<Id> = s
        .objects
        .iter()
        .filter(|o| match &o.kind {
            ObjKind::Camera(_) => true,
            ObjKind::Light(l) => l.kind == kiln_ir::LightKind::Sun,
            _ => false,
        })
        .map(|o| o.id)
        .collect();
    let all: HashSet<Id> = s.objects.iter().map(|o| o.id).filter(|i| !gone.contains(i)).collect();
    s = only(&s, &all);
    if s.objects.is_empty() {
        return Err(bad("no object in it".into()));
    }
    Ok(s)
}

/// Objects that a node of a `geo` graph names.
fn geo_names(n: &GeoNode) -> Vec<String> {
    if kiln_geo::curves::is(&n.kind) {
        return kiln_geo::kiln_curves::names(n);
    }
    let mut v = kiln_geo::place::names(n);
    if let Some(GeoArg::Text(o)) = n.arg("obj") {
        v.push(o.clone());
    }
    v
}

/// After objects were renamed: the names inside `geo` lines.
pub fn rename_geo(s: &mut Scene, new: &HashMap<String, String>) {
    for n in s.objects.iter_mut().filter_map(|o| o.geo.as_mut()).flat_map(|g| &mut g.nodes) {
        let used = geo_names(n);
        if used.is_empty() {
            continue;
        }
        for (_, a) in n.args.iter_mut().filter(|(k, _)| matches!(k.as_str(), "obj" | "on" | "inst" | "avoid" | "path" | "near")) {
            let GeoArg::Text(t) = a else { continue };
            // `Oak:3,Birch`
            let part = |p: &str| {
                let (n, rest) = p.split_once(':').map_or((p, ""), |(n, _)| (n, &p[n.len()..]));
                match new.get(n.trim()).filter(|_| used.iter().any(|u| u == n.trim())) {
                    Some(x) => format!("{x}{rest}"),
                    None => p.to_string(),
                }
            };
            *t = t.split(',').map(part).collect::<Vec<_>>().join(",");
        }
    }
}

/// `s` with the objects `keep` and what they use, nothing else.
fn only(s: &Scene, keep: &HashSet<Id>) -> Scene {
    let refs = s.refs();
    let mut have = keep.clone();
    let mut todo: Vec<Id> = keep.iter().copied().collect();
    while let Some(id) = todo.pop() {
        for (_, to, _) in refs.iter().filter(|r| r.0 == id && r.2 != "parent") {
            if have.insert(*to) {
                todo.push(*to);
            }
        }
    }
    let mut n = Scene::new(&s.name);
    n.next_id = s.next_id;
    let is = |id: Id| have.contains(&id);
    n.objects = s.objects.iter().filter(|o| is(o.id)).cloned().collect();
    for o in &mut n.objects {
        o.parent = o.parent.filter(|p| is(*p));
    }
    n.materials = s.materials.iter().filter(|m| is(m.id)).cloned().collect();
    n.meshes = s.meshes.iter().filter(|m| is(m.id)).cloned().collect();
    n.ramps = s.ramps.iter().filter(|m| is(m.id)).cloned().collect();
    n.skins = s.skins.iter().filter(|m| is(m.id)).cloned().collect();
    n.clips = s.clips.clone();
    for c in &mut n.clips {
        c.bind.retain(|b| is(b.1));
        c.tracks.retain(|t| is(t.target));
    }
    n.clips.retain(|c| !c.bind.is_empty() || !c.tracks.is_empty());
    if n.objects.iter().any(|o| o.phys.is_some()) {
        n.physics = s.physics.clone();
    }
    // generated pictures and shaders are used by name
    let text = kiln_lang::print(&n);
    let named = |x: &str| text.contains(x);
    n.textures = s.textures.iter().filter(|t| named(&t.name)).cloned().collect();
    n.mat_defs = s.mat_defs.iter().filter(|t| named(&t.name)).cloned().collect();
    n
}

const ELSEWHERE: &str = "the folder must be writable (KILN_LIB)";

/// A thing on its way into the library. [`plan`] only looks, [`Put::stage`] copies it into a hidden folder beside its
/// place, [`Put::put`] moves it there. Dropped before that, it leaves nothing behind.
pub(crate) struct Put {
    pub(crate) name: String,
    lib: PathBuf,
    replace: bool,
    set: carry::Set,
    text: String,
    objects: usize,
    part: Option<PathBuf>,
}

impl Drop for Put {
    fn drop(&mut self) {
        if let Some(p) = self.part.take() {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

impl Put {
    fn leaf(&self) -> &str {
        self.name.rsplit('/').next().unwrap_or(&self.name)
    }

    fn io(&self, e: std::io::Error) -> ToolError {
        err(format!("{}: {e}", self.lib.display()), ELSEWHERE)
    }

    /// A hidden folder that nothing else uses.
    fn hidden(&self) -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.lib.join(format!(".{}-{}-{n}", self.leaf(), std::process::id()))
    }

    /// May it go to its place?
    fn free(&self) -> Result<PathBuf, ToolError> {
        let to = self.lib.join(&self.name);
        if (to.exists() || self.lib.join(format!("{}.kiln", self.name)).exists()) && !self.replace {
            return Err(err(format!("'{}' is already in the library", self.name), "replace=1 puts this one in its place"));
        }
        // a thing we saved before; anything else in its place stays
        if to.exists() && !to.join(format!("{}.kiln", self.leaf())).is_file() {
            return Err(err(format!("{} is a folder with other things", to.display()), "take another name"));
        }
        // inside another thing nobody finds it, and it would go when that one is replaced
        for (i, _) in self.name.match_indices('/') {
            let up = &self.name[..i];
            let own = up.rsplit('/').next().unwrap_or(up);
            if self.lib.join(up).join(format!("{own}.kiln")).is_file() {
                return Err(err(format!("'{up}' is a thing in the library, not a folder"), "take another name"));
            }
        }
        Ok(to)
    }

    /// Copy everything next to its place.
    pub(crate) fn stage(&mut self) -> Result<(), ToolError> {
        let part = self.hidden();
        self.part = Some(part.clone());
        self.set.write_files(&part).map_err(|m| err(m, ELSEWHERE))?;
        let main = part.join(format!("{}.kiln", self.leaf()));
        std::fs::create_dir_all(&part).and_then(|()| std::fs::write(main, &self.text)).map_err(|e| self.io(e))
    }

    /// Move it to its place: the reply line. What it replaces goes when the new one is there.
    pub(crate) fn put(mut self) -> Result<String, ToolError> {
        if self.part.is_none() {
            self.stage()?;
        }
        let to = self.free()?;
        let part = self.part.clone().unwrap_or_default();
        std::fs::create_dir_all(to.parent().unwrap_or(&self.lib)).map_err(|e| self.io(e))?;
        let old = to.exists().then(|| self.hidden());
        if let Some(o) = &old {
            std::fs::rename(&to, o).map_err(|e| self.io(e))?;
        }
        if let Err(e) = std::fs::rename(&part, &to) {
            if let Some(o) = &old {
                std::fs::rename(o, &to).map_err(|b| err(format!("{e}; the old one is in {}: {b}", o.display()), "move it back by hand"))?;
            }
            return Err(self.io(e));
        }
        self.part = None;
        if let Some(o) = old {
            let _ = std::fs::remove_dir_all(o);
        }
        let (name, n, files) = (&self.name, self.objects, self.set.count() - 1);
        let s = |n: usize| if n == 1 { "" } else { "s" };
        Ok(format!("saved lib={name}: {n} object{}, {files} file{} (add lib={name} at=x,y)", s(n), s(files)))
    }
}

/// `save lib=<name> obj=A,B about="..." [replace=1]`, looked at and not written yet.
pub(crate) fn plan(s: &Scene, dir: &Path, kv: &[(String, String)]) -> Result<Put, ToolError> {
    let first = folders().into_iter().next().ok_or_else(|| err("no library folder", "set KILN_LIB to a folder"))?;
    plan_to(s, dir, kv, &first)
}

fn plan_to(s: &Scene, dir: &Path, kv: &[(String, String)], lib: &Path) -> Result<Put, ToolError> {
    let usage = "save lib=<name> obj=A,B about=\"what it is\" [replace=1]";
    let (mut name, mut objs, mut what, mut replace) = (String::new(), None, String::new(), false);
    for (k, v) in kv {
        match k.as_str() {
            "lib" => name = v.clone(),
            "obj" | "objs" | "sel" => objs = Some(v.clone()),
            "about" => what = v.replace(['\n', '\r'], " "),
            "replace" => replace = matches!(v.as_str(), "1" | "true" | "on" | "yes"),
            _ => return Err(err(format!("'{k}' in save lib="), usage)),
        }
    }
    let Some(name) = slug(&name) else { return Err(err("save needs a name", usage)) };
    let leaf = name.rsplit('/').next().unwrap_or(&name).to_string();
    let want = objs.unwrap_or_else(|| leaf.clone());
    let mut top = vec![];
    for o in want.split(',').map(str::trim).filter(|o| !o.is_empty()) {
        let hit = s.objects.iter().find(|x| x.name == o).or_else(|| s.objects.iter().find(|x| x.name.eq_ignore_ascii_case(o)));
        top.push(hit.ok_or_else(|| err(format!("no object '{o}' to save"), usage))?.id);
    }
    // everything under them, and what a `geo` line of theirs names
    let mut keep: HashSet<Id> = top.iter().copied().collect();
    loop {
        let n = keep.len();
        for o in &s.objects {
            if o.parent.is_some_and(|p| keep.contains(&p)) {
                keep.insert(o.id);
            }
            if keep.contains(&o.id) {
                let named = o.geo.iter().flat_map(|g| &g.nodes).flat_map(geo_names);
                let named: Vec<String> = named.collect();
                keep.extend(s.objects.iter().filter(|x| named.contains(&x.name)).map(|x| x.id));
                // bones stand under their rig
                keep.extend(o.armature);
            }
        }
        for (from, to, why) in s.refs() {
            if keep.contains(&from) && s.object(to).is_some() && why != "parent" {
                keep.insert(to);
            }
        }
        for sk in &s.skins {
            let worn = |o: &kiln_ir::Object| keep.contains(&o.id) && matches!(&o.kind, ObjKind::Mesh(m) if m.skin == Some(sk.id));
            if !s.objects.iter().any(worn) {
                continue;
            }
            keep.extend(sk.joints.iter().copied().chain(sk.root));
            // a joint is where its parents put it
            for j in &sk.joints {
                let mut at = s.object(*j).and_then(|o| o.parent);
                while let Some(p) = at {
                    keep.insert(p);
                    at = s.object(p).and_then(|o| o.parent);
                }
            }
        }
        if keep.len() == n {
            break;
        }
    }
    let world = s.world_matrices();
    let mut n = only(s, &keep);
    n.name = leaf.clone();
    let loose: Vec<Id> = n.objects.iter().filter(|o| o.parent.is_none()).map(|o| o.id).collect();
    for o in n.objects.iter_mut().filter(|o| loose.contains(&o.id)) {
        if s.object(o.id).is_some_and(|x| x.parent.is_some()) {
            if let Some(m) = world.get(&o.id) {
                o.xf = kiln_io::rig::transform_of(m);
            }
        }
    }
    let dir = std::path::absolute(dir).map_err(|e| err(format!("{}: {e}", dir.display()), usage))?;
    let (objects, text) = (n.objects.len(), kiln_lang::print(&n));
    // files above the scene's folder: by their whole path, so that they are copied too
    let text = carry::rename(&text, &dir, |f| f.starts_with("..").then(|| dir.join(f).to_string_lossy().into_owned()));
    let set = carry::collect(&dir.join(format!("{leaf}.kiln")), &text).map_err(|m| err(m, usage))?;
    let head = if what.is_empty() { String::new() } else { format!("# {what}\n") };
    let text = head + &set.main().1;
    let put = Put { name, lib: lib.to_path_buf(), replace, set, text, objects, part: None };
    put.free()?;
    Ok(put)
}

/// Everything a scene can name, renamed with `name_` in front, free of the names in `taken`.
pub fn prefix(s: &mut Scene, name: &str, taken: &dyn Fn(Kind, &str) -> bool) -> Result<(), ToolError> {
    let mut objs = HashMap::new();
    let mut all = vec![];
    for k in Kind::ALL {
        let mut mine = HashSet::new();
        for (id, n) in s.entities(k) {
            let clean: String = n.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let base = format!("{name}_{clean}");
            let mut c = base.clone();
            for i in 1.. {
                if !taken(k, &c) && !mine.contains(&c) {
                    break;
                }
                c = format!("{base}.{i:03}");
            }
            mine.insert(c.clone());
            if k == Kind::Object {
                objs.insert(n.to_string(), c.clone());
            }
            all.push((id, c));
        }
    }
    let bad = |e: kiln_ir::Issue| ToolError::new("E_ASSET", e.msg, e.hint);
    rename_geo(s, &objs);
    let mut tx = s.begin();
    for (id, n) in all {
        tx.rename(id, &n).map_err(bad)?;
    }
    tx.commit().map_err(|mut e| bad(e.remove(0)))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kiln-lib-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn kv(l: &str) -> Vec<(String, String)> {
        crate::parts::words(&crate::text::tokens(l)[1..], 1).unwrap()
    }

    #[test]
    fn a_thing_is_saved_found_and_brought_back_with_its_files() {
        let (home, lib, other) = (tmp("home"), tmp("lib"), tmp("other"));
        std::fs::create_dir_all(home.join("tex")).unwrap();
        std::fs::write(home.join("tex/wood.png"), b"not a picture").unwrap();
        let src = "mat Wood tex=base:\"tex/wood.png\"\nmat Red base=1,0,0\nmesh Box cube size=1\nobj Room rot=0,0,90\n\
            obj Table mesh=Box mat=Wood parent=Room pos=2,0,0.5\nobj Cup mesh=Box mat=Red parent=Table pos=0,0,1 scale=0.1\n\
            obj Wall mesh=Box mat=Red\nobj Post pos=0,3,0\ngeo Rope curve path=Cup,Post shape=round:0.01\nobj Rope parent=Table\n\
            cam Cam pos=0,-5,1\n";
        let s = kiln_lang::parse(src).or_else(|_| kiln_lang::parse(&src.replace("tex=base:", "base_tex="))).unwrap();
        let save = |l: &str| plan_to(&s, &home, &kv(l), &lib).and_then(Put::put);
        let r = save("save lib=furniture/table obj=Table about=\"oak table with a cup\"").unwrap();
        assert!(r.contains("4 objects, 1 file"), "{r}");
        assert!(save("save lib=furniture/table obj=Table").unwrap_err().hint.contains("replace=1"));
        save("save lib=furniture/table obj=Table replace=1 about=\"oak table with a cup\"").unwrap();
        assert!(save("save lib=x obj=Nobody").unwrap_err().msg.contains("Nobody"));
        assert!(save("save lib=../x obj=Table").unwrap().contains("lib=__/x"), "stays in the library");

        let all = items(std::slice::from_ref(&lib));
        assert_eq!(all.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["__/x", "furniture/table"]);
        assert_eq!(hits(&all, "oak tables")[0].name, "furniture/table");
        assert!(hits(&all, "chair").is_empty() && find(&all, "tabel").is_err());

        let mut t = read(&find(&all, "table").unwrap(), &other).unwrap();
        let mut names: Vec<_> = t.objects.iter().map(|o| o.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Cup", "Post", "Rope", "Table"], "no wall, no camera");
        let table = t.objects.iter().find(|o| o.name == "Table").unwrap();
        assert!((table.xf.pos[1] - 2.0).abs() < 1e-5 && table.parent.is_none(), "stands as it stood in the room: {:?}", table.xf);
        let text = kiln_lang::print(&t);
        let file = text.split('"').find(|w| w.ends_with("wood.png")).unwrap();
        assert!(file.starts_with("assets/lib/table-") && other.join(file).is_file(), "{text}");
        prefix(&mut t, "T", &|_, n| n == "T_Cup").unwrap();
        assert!(kiln_lang::print(&t).contains("path=T_Cup.001,T_Post"), "{}", kiln_lang::print(&t));
        for d in [home, lib, other] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// Nothing is in the library before [`Put::put`], nothing is left of what was given up, and the old one stays when
    /// the new one cannot come.
    #[test]
    fn a_thing_goes_in_whole_or_not_at_all() {
        let (home, lib) = (tmp("whole"), tmp("whole-lib"));
        let s = kiln_lang::parse("mesh Box cube size=1\nobj A mesh=Box\nobj B mesh=Box\n").unwrap();
        let plan = |l: &str| plan_to(&s, &home, &kv(l), &lib);
        let left = || std::fs::read_dir(&lib).unwrap().count();
        let mut p = plan("save lib=box obj=A").unwrap();
        assert_eq!(left(), 0, "only looked");
        p.stage().unwrap();
        assert!(left() == 1 && items(std::slice::from_ref(&lib)).is_empty(), "hidden");
        drop(p);
        assert_eq!(left(), 0, "given up");

        plan("save lib=box obj=A about=old").unwrap().put().unwrap();
        let text = || std::fs::read_to_string(lib.join("box/box.kiln")).unwrap();
        let old = text();
        let mut p = plan("save lib=box obj=A,B about=new replace=1").unwrap();
        p.stage().unwrap();
        // the copy is gone: the move fails
        std::fs::remove_dir_all(p.part.as_ref().unwrap()).unwrap();
        assert!(p.put().is_err());
        assert_eq!((text(), left()), (old, 1), "the old one is back");
        plan("save lib=box obj=A,B about=new replace=1").unwrap().put().unwrap();
        assert!(text().starts_with("# new") && left() == 1, "{}", text());
        assert!(plan("save lib=box/lid obj=B").err().unwrap().msg.contains("not a folder"));
        for d in [home, lib] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// Every word of a `geo` line that names objects follows them to their new names.
    #[test]
    fn geo_lines_follow_renamed_objects() {
        let src = "mesh Box cube size=1\nobj Hill mesh=Box\nobj Oak mesh=Box\nobj Trunk mesh=Box\nobj Road mesh=Box\n\
            geo Twigs place on=Hill inst=Oak:3 density=1 avoid=Road:1.5 near=Trunk:0.8\n";
        let mut s = kiln_lang::parse(src).unwrap();
        prefix(&mut s, "W", &|_, _| false).unwrap();
        let t = kiln_lang::print(&s);
        for w in ["on=W_Hill", "inst=W_Oak:3", "avoid=W_Road:1.5", "near=W_Trunk:0.8"] {
            assert!(t.contains(w), "no {w}: {t}");
        }
    }

    #[test]
    fn models_lie_in_the_library_too() {
        let (lib, other) = (tmp("lib2"), tmp("other2"));
        std::fs::write(lib.join("Tri.obj"), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
        std::fs::write(lib.join("notes.txt"), "x").unwrap();
        let all = items(std::slice::from_ref(&lib));
        assert_eq!(all.len(), 1);
        let s = read(&all[0], &other).unwrap();
        assert!(s.objects.iter().any(|o| matches!(o.kind, ObjKind::Mesh(_))));
        for d in [lib, other] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}
