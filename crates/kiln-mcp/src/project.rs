//! A project: one `.kiln` scene file, its IR + history and snapshots, oracle caches, and the
//! `PROJECT.kiln.md` state file written on every commit.
use crate::out::{self, ToolError};
use crate::text::{self, Key};
use kiln_ir::*;
use kiln_oracle::{self as oracle, report, Anim, CamView, Geo, MeshCache, Support};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Snapshots kept for `since` and `undo`.
pub const KEEP: usize = 64;
/// State file name (next to the scene file).
pub const STATE: &str = "PROJECT.kiln.md";
/// Lint lines an `edit` may add (the last one says how many were cut).
pub const LINT_LINES: usize = 6;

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
    snaps: VecDeque<(u64, Arc<str>)>,
    /// `rev N: summary`, oldest first.
    pub log: Vec<String>,
    /// Findings of the last commit (open issues).
    pub findings: Vec<String>,
    cache: MeshCache,
    anims: Vec<(u64, Arc<Anim>)>,
    geos: Vec<(u64, i32, Arc<Geo>)>,
    rigs: crate::riglower::RigCache,
    /// Look presets on edits (`look::preset_stmts`); the server sets it from its config.
    pub looks: bool,
    /// The CC0 asset library (`crate::assets`); the server sets it from its config.
    pub assets: Arc<crate::assets::Lib>,
}

/// An `add asset=` waiting for its placement (after the parse).
#[derive(Clone, Debug, Default)]
pub struct AssetAdd {
    name: String,
    id: String,
    title: String,
    at: [f32; 2],
    z: Option<f32>,
    on: Option<String>,
    dims: Vec<f32>,
    new_bytes: u64,
}

/// A committed edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Committed {
    pub rev: u64,
    pub summary: String,
    pub findings: Vec<String>,
    /// Objects whose placement or geometry changed.
    pub touched: Vec<Id>,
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
        let kiln = if ext == "glb" || ext == "gltf" {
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
                let imp =
                    kiln_io::import::import_gltf(path, &opts).map_err(|e| err_open(path, e))?;
                std::fs::write(&k, kiln_lang::print(&imp.scene)).map_err(|e| err_open(&k, e))?;
                note = format!(" (imported to {})", file_name(&k));
                note += &dropped_note(&imp.reasons());
            }
            k
        } else {
            if ext == "kiln" && !path.exists() {
                // a new name starts a scene: camera + key light, so a preview works at once
                std::fs::write(path, new_scene(&stem(path))).map_err(|e| err_open(path, e))?;
                note = format!(
                    " (new scene: cam + light; add parts with edit `add part=`)\n{}",
                    crate::look::QUALITY
                );
            }
            path.to_path_buf()
        };
        let src = std::fs::read_to_string(&kiln).map_err(|e| err_open(&kiln, e))?;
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
        if let Ok(st) = std::fs::read_to_string(dir.join(STATE)) {
            let same_file = st
                .lines()
                .any(|l| l.strip_prefix("file: ") == Some(file_name(&kiln).as_str()));
            let rev_line = st.lines().find(|l| l.starts_with("rev "));
            if let (true, Some(l)) = (same_file, rev_line) {
                let mut it = l.split_whitespace();
                let rev = it.nth(1).and_then(|r| r.parse::<u64>().ok());
                let hash = l.rsplit("hash ").next().map(|h| h.trim().to_string());
                if let (Some(rev), Some(h)) = (rev, hash) {
                    if h == format!("{:016x}", out::fnv(&canon)) {
                        scene.rev = rev;
                        let mut in_edits = false;
                        for l in st.lines() {
                            if l.starts_with("## ") {
                                in_edits = l == "## Edits (newest first)";
                            } else if in_edits {
                                if let Some(e) = l.strip_prefix("- ") {
                                    log.push(e.to_string());
                                }
                            }
                        }
                        log.reverse();
                        note += &format!(" (state restored from {STATE})");
                    }
                }
            }
        }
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
            log,
            findings: vec![],
            anims: vec![],
            geos: vec![],
            rigs: Default::default(),
            looks: false,
            assets: Arc::new(crate::assets::Lib::from_env()),
            scene,
        };
        p.snaps.push_back((p.scene.rev, canon.into()));
        Ok((p, note))
    }

    /// File name of the scene.
    pub fn file(&self) -> String {
        file_name(&self.path)
    }

    /// Canonical text of `rev`, if kept.
    pub fn snapshot(&self, rev: u64) -> Option<Arc<str>> {
        self.snaps
            .iter()
            .find(|(r, _)| *r == rev)
            .map(|(_, t)| t.clone())
    }

    /// Oldest kept revision.
    pub fn oldest(&self) -> u64 {
        self.snaps.front().map(|s| s.0).unwrap_or(self.scene.rev)
    }

    /// Animation tracks of `s` (cached per revision).
    pub fn anim(&mut self, s: &Scene) -> Arc<Anim> {
        if let Some((_, a)) = self.anims.iter().find(|(r, _)| *r == s.rev) {
            return a.clone();
        }
        let a = Arc::new(Anim::load(s, &mut self.cache.assets));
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

    /// Active camera of `s` at `frame`.
    pub fn camera(&mut self, s: &Scene, geo: &Geo, frame: i32) -> Option<CamView> {
        let a = self.anim(s);
        CamView::active(s, &a, &geo.world, frame)
    }

    /// Apply edit text as one transaction. `Ok(None)` = nothing changed.
    pub fn edit(&mut self, src: &str) -> Result<Option<Committed>, Vec<ToolError>> {
        let r = self.edit_in(src, false);
        r.map_err(|v| v.into_iter().map(|e| self.made_by_code(e)).collect())
    }

    /// A name that is missing here may be one that a `code` block makes: say so.
    fn made_by_code(&self, mut e: ToolError) -> ToolError {
        let missing = e.msg.starts_with("unknown obj '") || e.msg.starts_with("nothing named '");
        if !missing || self.scene.code.is_empty() {
            return e;
        }
        let n = e.msg.split('\'').nth(1).unwrap_or("").to_string();
        let (low, _) = crate::geolower::lowered(&self.scene, &self.dir);
        if low.objects.iter().any(|o| o.name == n) {
            let by = self.scene.code.iter().find(|c| c.makes(&n));
            let by = by.map_or("a code block".into(), |c| format!("code {}", c.name));
            e.hint =
                format!("{by} makes '{n}': change that block; lines outside it cannot name it");
        }
        e
    }

    /// Would `src` apply to the current scene? Nothing is committed (the reply digest checks
    /// its `fix:` block with this).
    pub fn dry_edit(&mut self, src: &str) -> bool {
        self.edit_in(src, true).is_ok()
    }

    fn edit_in(&mut self, src: &str, dry: bool) -> Result<Option<Committed>, Vec<ToolError>> {
        let stmts = text::statements(src);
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
            let n = match first.get(1) {
                None => 1,
                Some(t) => t.text.parse::<u64>().map_err(|_| {
                    vec![ToolError::new(
                        "E_ARG",
                        format!("bad undo count '{}'", t.text),
                        "undo [n]",
                    )]
                })?,
            };
            let target = self.scene.rev.saturating_sub(n);
            let txt = self.snapshot(target).ok_or_else(|| {
                vec![ToolError::new(
                    "E_UNDO",
                    format!("rev {target} is not kept"),
                    format!("oldest kept is rev {}", self.oldest()),
                )]
            })?;
            let d = kiln_lang::seq::parse_doc(&txt)
                .map_err(|_| vec![ToolError::new("E_UNDO", "snapshot does not parse", "")])?;
            let new = d.scene.unwrap_or_else(|| Scene::new(&self.scene.name));
            return self.commit(new, Some(d.seq), Some(format!("undo to rev {target}")));
        }
        // look presets (crate::look::preset_stmts): new mats/lights/cams/objs get the active
        // preset's keys; `render look=X` switches it and applies it to what exists
        let stmts = if self.looks {
            crate::look::preset_stmts(&stmts, &self.scene).0
        } else {
            stmts
        };
        // `aim=<obj|x,y,z>` on a light / cam: the rot= that points it there
        let mut aim_errs = vec![];
        let stmts: Vec<(usize, String)> = stmts
            .into_iter()
            .map(|(no, st)| match crate::aim::rewrite(&st, &self.scene) {
                Ok(s2) => (no, s2),
                Err(m) => {
                    aim_errs.push(
                        ToolError::new("E_EDIT", m, "aim=<object name> or aim=x,y,z").at(no, 1),
                    );
                    (no, st)
                }
            })
            .collect();
        if !aim_errs.is_empty() {
            return Err(aim_errs);
        }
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
        let mut asset_notes: Vec<String> = vec![];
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
            let st = if st.contains("polyhaven:")
                && text::keyword(st.split_whitespace().next().unwrap_or("")) != "add"
            {
                match crate::assets::rewrite(st, &self.assets, &self.dir) {
                    Ok((s2, pend, note)) => {
                        tex_pend.extend(pend);
                        if !note.is_empty() {
                            asset_notes.push(note);
                        }
                        lib_st = s2;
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
                "import" => {
                    if let Err(e) = self.import(&toks, *no, &mut lines, &mut index) {
                        errs.push(e)
                    }
                }
                // catalog parts: added after the text lines, so they can use this edit's mats
                "add" => match crate::parts::words(&toks[1..], *no) {
                    Ok(kv) if kv.iter().any(|(k, _)| k == "asset") => {
                        match self.add_asset(&kv, &mut lines, &mut index) {
                            Ok(a) => asset_adds.push((*no, a)),
                            Err(e) => errs.push(e.at(*no, 1)),
                        }
                    }
                    Ok(kv) if kv.iter().any(|(k, _)| k == "lights") => light_adds.push((*no, kv)),
                    Ok(kv) => adds.push((*no, kv)),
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
                    match text::key(&toks) {
                        Some(k) => match index.get(&k) {
                            Some(&i) => match crate::seqedit::merge(&lines[i].0, st) {
                                Ok(m) => lines[i] = (crate::look::focus_switch(st, m), Some(*no)),
                                Err(m) => errs.push(
                                    ToolError::new("E_EDIT", m, "")
                                        .at(*no, plus.map(|t| t.col).unwrap_or(1)),
                                ),
                            },
                            None => {
                                if let Some(t) = plus {
                                    errs.push(
                                        ToolError::new(
                                            "E_EDIT",
                                            format!("'{}' on a new entity", t.text),
                                            "+= changes an existing entity; check the name or use key=",
                                        )
                                        .at(*no, t.col),
                                    );
                                }
                                lines.push((st.clone(), Some(*no)));
                                index.insert(k, lines.len() - 1);
                            }
                        },
                        None => lines.push((st.clone(), Some(*no))),
                    }
                }
            }
        }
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
                    if !asset_adds.is_empty() || !tex_pend.is_empty() {
                        self.place_assets(&mut s, &asset_adds, &tex_pend, &mut notes)?;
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
                        added.push(name);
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
                        notes.extend(st.iter().filter(|x| !x.kept).map(|x| x.to_string()));
                    }
                    if dry {
                        return Ok(None);
                    }
                    return self.commit(s, Some(seq), None).map(|c| {
                        c.map(|mut c| {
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
        toks: &[text::Tok],
        no: usize,
        lines: &mut Vec<(String, Option<usize>)>,
        index: &mut HashMap<Key, usize>,
    ) -> Result<(), ToolError> {
        let usage = "import \"file.glb\" [at=x,y,z]";
        let Some(f) = toks.get(1).filter(|t| text::kv(&t.text).is_none()) else {
            return Err(ToolError::new("E_ARG", "import needs a file", usage).at(no, 1));
        };
        let rel = text::unquote(&f.text);
        let path = self.dir.join(&rel);
        let mut at = [0f32; 3];
        for t in &toks[2..] {
            match text::kv(&t.text) {
                Some(("at", v)) => {
                    let n: Vec<f32> = v
                        .trim_matches(|c| c == '[' || c == ']')
                        .split(',')
                        .filter_map(|x| x.trim().parse().ok())
                        .collect();
                    if n.len() != 3 {
                        return Err(ToolError::new("E_ARG", "at= needs x,y,z", usage).at(no, t.col));
                    }
                    at = [n[0], n[1], n[2]];
                }
                _ => {
                    return Err(ToolError::new(
                        "E_ARG",
                        format!("unknown import option '{}'", t.text),
                        usage,
                    )
                    .at(no, t.col))
                }
            }
        }
        let opts = kiln_io::import::ImportOpts {
            asset_ref: rel.clone(),
            extras: None,
            base: Some(self.dir.clone()),
            name: None,
        };
        let mut imp = kiln_io::import::import_gltf(&path, &opts)
            .map_err(|e| {
                ToolError::new(
                    "E_ASSET",
                    e.to_string(),
                    "path is relative to the .kiln file",
                )
                .at(no, f.col)
            })?
            .scene;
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
            for o in tx.scene().objects.iter_mut().filter(|o| o.parent.is_none()) {
                for (p, a) in o.xf.pos.iter_mut().zip(at) {
                    *p += a;
                }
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
        Ok(())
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
            return Ok(None);
        }
        if cs.is_empty() {
            // only the video edit changed: a revision of its own
            self.scene.rev += 1;
            let summary = label.unwrap_or(seq_sum);
            let findings: Vec<String> = self.seq_items(true).iter().map(|i| i.line()).collect();
            self.log.push(format!("rev {}: {summary}", self.scene.rev));
            self.findings = findings.clone();
            return Ok(Some(Committed {
                rev: self.scene.rev,
                summary,
                findings,
                touched: vec![],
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
        self.hist.push(cs.clone());
        let mut summary = label.unwrap_or_else(|| summary(&cs, &before, &self.scene, 8));
        if !seq_sum.is_empty() {
            summary += &format!(", {seq_sum}");
        }
        let (mut findings, touched) = self.lint(&before, &cs);
        findings.extend(self.keyed_moves(&before, &cs));
        if !self.seq.strips.is_empty() || !self.seq.sounds.is_empty() {
            let audio = !seq_sum.is_empty() || before.timeline != self.scene.timeline;
            findings.extend(self.seq_items(audio).iter().map(|i| i.line()));
        }
        self.log.push(format!("rev {}: {summary}", self.scene.rev));
        self.findings = findings.clone();
        Ok(Some(Committed {
            rev: self.scene.rev,
            summary,
            findings,
            touched,
            parts: vec![],
            notes: vec![],
        }))
    }

    /// `!` lines for transform edits on objects a clip keys (the keys win at render time, so the
    /// edit looks like it did nothing: agent test v2 moved a keyed camera this way).
    fn keyed_moves(&mut self, before: &Scene, cs: &ChangeSet) -> Vec<String> {
        let moved: Vec<Id> = cs
            .changes
            .iter()
            .filter_map(|c| match c {
                Change::Transform(id) => Some(*id),
                _ => None,
            })
            .collect();
        if moved.is_empty() {
            return vec![];
        }
        let scene = self.scene.clone();
        let anim = self.anim(&scene);
        let mut out = vec![];
        for id in moved {
            let (Some(o), Some(p)) = (scene.object(id), before.object(id)) else {
                continue;
            };
            let changed = |k: &str| match k {
                "pos" => o.xf.pos != p.xf.pos,
                "rot" => o.xf.rot != p.xf.rot,
                _ => o.xf.scale != p.xf.scale,
            };
            let mut keyed: Vec<&str> = anim
                .tracks
                .get(&id)
                .into_iter()
                .flatten()
                .filter_map(|t| match t.prop {
                    Prop::Pos => Some("pos"),
                    Prop::Rot | Prop::Quat => Some("rot"),
                    Prop::Scale => Some("scale"),
                    _ => None,
                })
                .filter(|k| changed(k))
                .collect();
            keyed.dedup();
            // `rot+=` / `pos+=` moved the keys too (crate::keys::offset): nothing overrides it
            let inline = |s: &Scene, g: Prop| -> Vec<kiln_ir::Track> {
                s.clips
                    .iter()
                    .flat_map(|c| &c.tracks)
                    .filter(|t| t.target == id && t.prop.group() == g)
                    .cloned()
                    .collect()
            };
            keyed.retain(|k| {
                let g = match *k {
                    "pos" => Prop::Pos,
                    "rot" => Prop::Rot,
                    _ => Prop::Scale,
                };
                inline(&scene, g) == inline(before, g)
            });
            if !keyed.is_empty() {
                out.push(format!(
                    "! {}: {} keyed by a clip, which overrides this edit; parent it under an empty and move that",
                    o.name,
                    keyed.join("/")
                ));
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
        let from_lib = |o: &Object| match &o.kind {
            ObjKind::Mesh(m) => s.mesh(m.mesh).is_some_and(|m| match &m.src {
                MeshSrc::Ref(r) => r.file.contains("assets/polyhaven/"),
                _ => false,
            }),
            ObjKind::Empty => true,
            _ => false,
        };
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

    /// `add asset=polyhaven:<id> at=x,y[,z] on=Obj rot= scale= name=` (crate::assets): fetch the
    /// model, import it with every root under one new parent object `name` (default from the id).
    /// The parent's final position (bottom centre on the floor / z / on=) is set by `place_assets`.
    fn add_asset(
        &mut self,
        kv: &[(String, String)],
        lines: &mut Vec<(String, Option<usize>)>,
        index: &mut HashMap<Key, usize>,
    ) -> Result<AssetAdd, ToolError> {
        let usage = "add asset=polyhaven:<id> at=x,y[,z] on=Obj rot=rx,ry,rz scale=s name=N";
        let bad = |k: &str, v: &str| ToolError::new("E_EDIT", format!("bad {k}={v}"), usage);
        let mut p = AssetAdd::default();
        let mut rf = String::new();
        let mut rot = [0f32; 3];
        let mut scale = [1f32; 3];
        for (k, v) in kv {
            let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            match k.as_str() {
                "asset" => rf = v.clone(),
                "at" | "pos" => match n.as_slice() {
                    [x, y] => p.at = [*x, *y],
                    [x, y, z] => {
                        p.at = [*x, *y];
                        p.z = Some(*z);
                    }
                    _ => return Err(bad(k, v)),
                },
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
                        format!("'{k}' in add asset="),
                        usage,
                    ))
                }
            }
        }
        let f = self
            .assets
            .fetch(crate::assets::Kind::Model, &rf, &self.dir)?;
        let taken = |n: &str| index.contains_key(&Key::Ent("obj", n.to_string()));
        if p.name.is_empty() {
            let base = crate::assets::obj_name(&f.id);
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
        let opts = kiln_io::import::ImportOpts {
            asset_ref: f.main.clone(),
            extras: None,
            base: Some(self.dir.clone()),
            name: None,
        };
        let mut imp = kiln_io::import::import_gltf(&self.dir.join(&f.main), &opts)
            .map_err(|e| ToolError::new("E_ASSET", e.to_string(), "the cached file may be bad"))?
            .scene;
        // every entity becomes `<Name>_<orig>` (unique against the scene)
        let all: HashSet<Key> = index.keys().cloned().collect();
        let mut renames = vec![];
        for k in Kind::ALL {
            let ns = text::namespace(k.keyword()).unwrap_or("obj");
            let mut mine = HashSet::new();
            for (id, n) in imp.entities(k).collect::<Vec<_>>() {
                let clean: String = n
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                let base = format!("{}_{clean}", p.name);
                let mut cand = base.clone();
                let mut i = 1;
                while all.contains(&Key::Ent(ns, cand.clone())) || mine.contains(&cand) {
                    cand = format!("{base}.{i:03}");
                    i += 1;
                }
                mine.insert(cand.clone());
                renames.push((id, cand));
            }
        }
        {
            let ae = |e: kiln_ir::Issue| ToolError::new("E_ASSET", e.msg, e.hint);
            let mut tx = imp.begin();
            for (id, n) in renames {
                tx.rename(id, &n).map_err(ae)?;
            }
            let mut e = Object::new(Id(0), &p.name);
            e.xf.pos = [p.at[0], p.at[1], p.z.unwrap_or(0.0)];
            e.xf.rot = rot.map(|d| d.to_radians());
            e.xf.scale = scale;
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
        for l in printed.lines() {
            let t = text::tokens(l);
            let Some(k) = text::key(&t) else { continue };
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
        p.id = f.id;
        p.title = f.name;
        p.dims = f.dims;
        p.new_bytes = f.new_bytes;
        Ok(p)
    }

    /// After the parse: each `add asset=` parent moved so the model's bottom centre sits at its
    /// spot (floor z=0, the given z, or on=), rescaled when the file's size is far from Poly
    /// Haven's real size; `tex=polyhaven:` materials get a repeat from the objects using them.
    fn place_assets(
        &mut self,
        s: &mut Scene,
        adds: &[(usize, AssetAdd)],
        tex: &[(String, f32)],
        notes: &mut Vec<String>,
    ) -> Result<(), Vec<ToolError>> {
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
        type Users = Vec<(String, f32)>;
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
                            Some((o.name.clone(), d.into_iter().fold(0f32, f32::max)))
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
                notes.push(format!("{}: polyhaven:{} has no mesh", ad.name, ad.id));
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
            if have > 1e-6 && want > 1e-6 && !(0.5..=2.0).contains(&(want / have)) {
                let f = want / have;
                for k in 0..3 {
                    lo[k] = e[k] + f * (lo[k] - e[k]);
                    hi[k] = e[k] + f * (hi[k] - e[k]);
                    s.objects[i].xf.scale[k] *= f;
                }
                fix = format!(", scaled x{} to real size", n(f));
            }
            let z = match &ad.on {
                Some(t) => {
                    let at = match ad.z {
                        Some(z) => format!("{},{},{z}", ad.at[0], ad.at[1]),
                        None => format!("{},{}", ad.at[0], ad.at[1]),
                    };
                    let mut kv = vec![("on".to_string(), t.clone()), ("at".to_string(), at)];
                    self.drop_on(s, &mut kv).map_err(|e| vec![e.at(*no, 1)])?;
                    kv.iter()
                        .find(|(k, _)| k == "at")
                        .and_then(|(_, v)| v.rsplit(',').next()?.parse().ok())
                        .unwrap_or(0.0)
                }
                None => ad.z.unwrap_or(0.0),
            };
            let target = [ad.at[0], ad.at[1], z];
            let bottom = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, lo[2]];
            for k in 0..3 {
                s.objects[i].xf.pos[k] += target[k] - bottom[k];
            }
            notes.push(format!(
                "{}: polyhaven:{} \"{}\" {}x{}x{} m, bottom at {},{},{}{fix}{}",
                ad.name,
                ad.id,
                ad.title,
                n(hi[0] - lo[0]),
                n(hi[1] - lo[1]),
                n(hi[2] - lo[2]),
                n(target[0]),
                n(target[1]),
                n(target[2]),
                crate::assets::size_note(ad.new_bytes)
            ));
        }
        for ((m, tile), users) in tex.iter().zip(mats) {
            let Some(mat) = s.materials.iter_mut().find(|x| x.name == *m) else {
                continue;
            };
            let Some((who, ext)) = users.into_iter().max_by(|a, b| a.1.total_cmp(&b.1)) else {
                notes.push(format!(
                    "{m}: no object uses it yet, repeat 1 (tile {} m: tex_repeat=<size>/{} for real scale)",
                    n(*tile),
                    n(*tile)
                ));
                continue;
            };
            let r = ((ext / tile.max(0.05)) * 2.0).round().max(2.0) / 2.0;
            for t in mat.tex.iter_mut().filter(|t| {
                matches!(t.slot, TexSlot::Base | TexSlot::Mr | TexSlot::Normal) && t.xf.is_none()
            }) {
                t.xf = Some(TexXf {
                    offset: [0.0, 0.0],
                    rotation: 0.0,
                    scale: [r, r],
                });
            }
            notes.push(format!(
                "{m}: tile {} m, tex_repeat={} ({who} {} m)",
                n(*tile),
                n(r),
                n(ext)
            ));
        }
        Ok(())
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
        if !has_mesh && !cam_changed {
            return (vec![], touched);
        }
        let ga = self.geo(&after, f0);
        let gb = self.geo(before, f0);
        let ca = self.camera(&after, &ga, f0);
        let cb = self.camera(before, &gb, f0);
        let mut out = vec![];
        // objects this edit added: overlaps among them are the agent's own assembly (P2 room r1
        // "fixed" Clock_Body sunk into Clock_Face, r2 a lamp neck sunk into its base), so they
        // are not findings; frame cuts of new objects fold into one line
        let fresh: HashSet<usize> = touched
            .iter()
            .filter(|id| gb.inst(**id).is_none())
            .filter_map(|id| ga.inst(*id))
            .collect();
        let mut cut_new: Vec<String> = vec![];
        for id in &touched {
            let Some(ia) = ga.inst(*id) else { continue };
            let ib = gb.inst(*id);
            let name = &ga.insts[ia].name;
            let sa = oracle::support(&ga, ia);
            let sb = ib.map(|i| oracle::support(&gb, i));
            let own = |j: usize| fresh.contains(&ia) && fresh.contains(&j);
            let assembly = matches!(sa, Support::Sunk(j, _) if own(j));
            if !matches!(sa, Support::On(_) | Support::Hangs(..))
                && !assembly
                && !same_support(&ga, &sa, &gb, sb.as_ref())
            {
                out.push(format!("! {name} {}", report::support(&ga, sa.clone())));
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
                    !old.contains(&ga.insts[*j].name) && Some(*j) != sunk_in && !own(*j)
                })
                .collect();
            if !new.is_empty() {
                out.push(format!("! {name} {}", report::hits(&ga, &new)));
            }
            if let Some(ca) = &ca {
                let fa = oracle::framing(&ga, ca, ia);
                let fb = ib.zip(cb.as_ref()).map(|(i, c)| oracle::framing(&gb, c, i));
                if newly_cut(&fa, fb.as_ref()) {
                    if fresh.contains(&ia) {
                        cut_new.push(name.clone());
                    } else {
                        out.push(format!("! {name} {}", report::framing(&ga, &fa)));
                    }
                }
            }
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
                let names: Vec<&str> = cut_new.iter().take(6).map(|s| s.as_str()).collect();
                let more = if k > 6 {
                    format!(" +{}", k - 6)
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
                    if touched.contains(&inst.id) {
                        continue;
                    }
                    let Some(ib) = gb.inst(inst.id) else { continue };
                    let fa = oracle::framing(&ga, ca, ia);
                    let fb = oracle::framing(&gb, cb, ib);
                    if newly_cut(&fa, Some(&fb)) && fb.frame_pct >= 0.1 {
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

    /// Write the scene file and the state file; keep a snapshot.
    pub fn save(&mut self, jobs: &[String]) -> Result<(), ToolError> {
        let txt = self.text();
        let tmp = self.dir.join(format!(".{}.tmp", self.file()));
        std::fs::write(&tmp, &txt)
            .and_then(|_| std::fs::rename(&tmp, &self.path))
            .map_err(|e| ToolError::new("E_IO", format!("{}: {e}", self.path.display()), ""))?;
        self.snaps.push_back((self.scene.rev, txt.as_str().into()));
        while self.snaps.len() > KEEP {
            self.snaps.pop_front();
        }
        self.write_state(jobs, &txt)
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
            out::fnv(canon),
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
        t += &format!(
            "\n## Resume\n`scene since={}` returns only what changed after this file was written; `edit` takes .kiln lines.\n",
            s.rev
        );
        t
    }

    fn write_state(&self, jobs: &[String], canon: &str) -> Result<(), ToolError> {
        let p = self.dir.join(STATE);
        std::fs::write(&p, self.state_text(jobs, canon))
            .map_err(|e| ToolError::new("E_IO", format!("{}: {e}", p.display()), ""))
    }

    /// Write only the state file (jobs changed).
    pub fn touch_state(&self, jobs: &[String]) -> Result<(), ToolError> {
        self.write_state(jobs, &self.text())
    }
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
/// assert_eq!(s.render.mode, kiln_ir::Mode::Pt); // best quality unless the user wants fast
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
        "kiln 1\nscene {name}\nrender mode=pt res=1280x720\ncam Cam lens=50 pos=0,-4,1.2 rot=80,0,0\nlight Key area power=300 pos=-1.5,-2,3\n"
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

fn newly_cut(a: &oracle::Framing, b: Option<&oracle::Framing>) -> bool {
    let bad = |f: &oracle::Framing| f.hidden || f.cut > 0.5;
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
        if args.len() > i + 1 && crate::rigedit::rm(&w, args, &mut i, no, lines, index, errs) {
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
            // its rig lines and `armature=` / `bone=` uses
            crate::rigedit::rm_obj(n, no, lines, index);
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
/// `s` with statement lines merged in (known names change only the keys given), re-parsed.
fn upsert(s: &Scene, new: &[String]) -> Result<Scene, ToolError> {
    let txt = kiln_lang::print(s);
    let mut lines: Vec<String> = kiln_lang::code::fold(&txt)
        .lines()
        .map(str::to_string)
        .collect();
    for l in new {
        let k = text::key(&text::tokens(l));
        match lines
            .iter()
            .position(|x| k.is_some() && text::key(&text::tokens(x)) == k)
        {
            Some(i) => {
                lines[i] = text::merge(&lines[i], l).map_err(|m| ToolError::new("E_EDIT", m, ""))?
            }
            None => lines.push(l.clone()),
        }
    }
    kiln_lang::parse(&kiln_lang::code::unfold(&lines.join("\n"))).map_err(|es| {
        let e = &es[0];
        ToolError::new("E_PARSE", e.msg.clone(), e.hint.clone())
    })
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
        Some(no) => {
            // locate the offending token of the merged line in the statement
            let tok: String = txt
                .chars()
                .skip(e.col.saturating_sub(1))
                .take_while(|c| !c.is_whitespace())
                .collect();
            let key = tok.split('=').next().unwrap_or("").to_string();
            let st = stmts
                .iter()
                .find(|(n, _)| n == no)
                .map(|(_, s)| s.as_str())
                .unwrap_or("");
            let col = if key.is_empty() {
                1
            } else {
                st.find(&key)
                    .map(|i| st[..i].chars().count() + 1)
                    .unwrap_or(1)
            };
            let mut hint = e.hint.clone();
            if e.msg.starts_with("unknown statement") {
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
    let olines: HashSet<&str> = o.iter().map(|(_, l)| l.as_str()).collect();
    let nkeys: HashSet<&Key> = n.iter().filter_map(|(k, _)| k.as_ref()).collect();
    let mut out = vec![];
    for (k, l) in &n {
        let same = match k {
            Some(k) => om.get(k) == Some(&l.as_str()),
            None => olines.contains(l.as_str()),
        };
        if !same {
            out.push(l.clone());
        }
    }
    for (k, _) in &o {
        if let Some(k) = k {
            if !nkeys.contains(k) {
                out.push(text::rm_line(k));
            }
        }
    }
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
