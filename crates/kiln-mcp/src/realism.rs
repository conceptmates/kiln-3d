//! What looks fake and how to fix it (`kiln-check`), for agents: `inspect what=realism` lists findings, the edit
//! lines `fix=2,5` / `fix=all` apply the offered `.kiln` lines, `ignore=3` keeps one as it is (saved in the scene
//! file), `inspect what=looks sel=<words>` finds a look and `add look=<name>` puts its technique on the scene.
//!
//! A render never writes the scene file. It gives a scene that sets no exposure, and whose light does not fit, the
//! exposure the camera measures ([`State::probe`]), and names the worst other thing with the line that fixes it
//! ([`State::hint`]). `fix=all` changes only small numbers of materials and edges ([`Finding::does`]): whatever moves,
//! turns, swaps, adds or lights something needs its number or its rule.
use crate::backend::{FrameReq, NativeMode};
use crate::expose::{moments, spread, Auto, Known, Probe, Spots};
use crate::out::ToolError;
use crate::project::Project;
use crate::text::{self, Stmt};
use kiln_check::{looks, own_exposure, Checker, Finding, Opts, Report};
use kiln_ir::{Mode, Scene};
use kiln_oracle::checks::Exposure;
use std::sync::{Arc, Mutex};

/// What the last `inspect what=realism` showed, so that `fix=2` means the 2 the agent read.
#[derive(Default)]
pub struct State {
    checker: Checker,
    /// Keys (`rule:Object`) of the findings listed last.
    shown: Vec<String>,
    /// Frame they were asked for.
    frame: Option<i32>,
    /// Findings that render replies have named.
    told: Vec<String>,
    /// Exposures measured in this session, shared with the render thread.
    known: Arc<Mutex<Known>>,
    /// Lines of the last `fix=` and the findings they are of ([`State::blame`]).
    wrote: Vec<(String, String)>,
    /// The light of the last render was measured, or is being measured.
    asked: bool,
    /// There is no Blender here: `mode=blender` renders natively, so the rules for native renders count.
    pub native: bool,
    /// Exposure of the last fast check: scene revision and values.
    pub seen: Option<(u64, Exposure)>,
    /// See [`State::slow`].
    slow: Option<(String, String)>,
}

impl State {
    /// Fresh state; `native` = there is no Blender, `mode=blender` renders with Kiln pt.
    ///
    /// ```
    /// assert!(kiln_mcp::realism::State::new(true).native);
    /// ```
    pub fn new(native: bool) -> State {
        State {
            native,
            ..Default::default()
        }
    }

    fn report(&mut self, pr: &mut Project, frame: Option<i32>, mode: Mode) -> Report {
        let scene = pr.scene.clone();
        let mut r = self.judge(pr, &scene, frame, mode).0;
        // the pictures can be read as they are: no fault
        if self.probe_of(pr, None).known() == Some(Auto::Fine) {
            r.findings.retain(|f| f.rule != LIGHT);
        }
        r
    }

    /// The findings that count for pictures of `scene` in `mode`, and the scene without `geo` graphs and code.
    fn judge(
        &mut self,
        pr: &mut Project,
        scene: &Scene,
        frame: Option<i32>,
        mode: Mode,
    ) -> (Report, Scene) {
        let mut low = crate::geolower::lowered(scene, &pr.dir).0.into_owned();
        low.render.mode = match mode {
            Mode::Blender if self.native => Mode::Pt,
            m => m,
        };
        let anim = pr.anim(&low);
        let seen = self.seen.filter(|x| x.0 == low.rev).map(|x| x.1);
        let o = Opts {
            frame,
            preview: seen.as_ref(),
            anim: Some(&anim),
        };
        let mut r = self.checker.check(&low, pr.cache_mut(), o);
        r.findings.retain_mut(|f| editable(f, &low, scene));
        // what a graph or a code block made has no line to put a photo on
        r.photo = r.photo.filter(|p| scene.materials.iter().any(|m| m.name == p.0));
        self.slow = r.slow.clone();
        (r, low)
    }

    /// The measurement of the scene as it is now, through the camera `cam`; nothing to measure yet.
    fn probe_of(&self, pr: &Project, cam: Option<&str>) -> Probe {
        let (w, h) = crate::tools::thumb(&pr.scene);
        let (mode, spp) = match pr.scene.render.mode {
            Mode::Fast => (NativeMode::Fast, 1),
            _ => (NativeMode::Pt, PROBE_SPP),
        };
        Probe {
            key: crate::out::fnv(&format!("{}\n{}", cam.unwrap_or_default(), pr.text())),
            to: None,
            at: vec![],
            req: FrameReq {
                mode,
                w,
                h,
                spp,
                denoise: pr.scene.render.denoise,
            },
            known: self.known.clone(),
        }
    }

    /// Before a render of `scene`, the project's scene through the camera `cam`: what to measure when its light looks
    /// wrong, in the looks `realistic` and `cinematic`. A scene with an exposure of its own keeps it, also 0; it is only
    /// asked whether the picture can be read. The same scene gives the same exposure whichever frames and mode are asked.
    pub fn probe(&mut self, pr: &mut Project, scene: &Scene, cam: Option<&str>) -> Option<Probe> {
        let p = self.prepare(pr, scene, cam);
        self.asked = p.is_some();
        p
    }

    fn prepare(&mut self, pr: &mut Project, scene: &Scene, cam: Option<&str>) -> Option<Probe> {
        if !matches!(crate::look::look_of(scene).0, "realistic" | "cinematic") {
            return None;
        }
        let mut p = self.probe_of(pr, cam);
        let (r, low) = self.judge(pr, scene, None, scene.render.mode);
        r.findings.iter().find(|f| f.rule == LIGHT)?;
        if p.known().is_some() {
            return Some(p);
        }
        let anim = pr.anim(&low);
        let at = moments(&low, !anim.tracks.is_empty());
        if !own_exposure(&low).1 {
            let mut levels = vec![];
            for f in &at {
                levels.push(self.checker.stops(&low, pr.cache_mut(), &anim, *f));
            }
            if spread(&levels).is_none_or(|x| x > 1.0) {
                p.keep(Auto::Differs);
                return Some(p);
            }
            let mean = levels.iter().flatten().sum::<f32>() / levels.len() as f32;
            // a white surface at this brightness is where a picture starts to look right
            let want: f32 = if mean < 0.0 { 0.3 } else { 2.0 };
            p.to = Some(want.log2() - mean);
        }
        for f in at {
            let geo = pr.geo(&low, f);
            let cam = pr.camera(&low, &geo, f)?;
            p.at.push((f, Spots::new(&low, &geo, &cam)));
        }
        Some(p)
    }

    /// The `inspect what=realism` answer: at most 10 findings and about 250 tokens.
    pub fn inspect(&mut self, pr: &mut Project, frame: Option<i32>) -> String {
        let r = self.report(pr, frame, pr.scene.render.mode);
        self.frame = frame;
        self.shown = r.findings[..r.listed()].iter().map(Finding::key).collect();
        r.text()
    }

    /// For the reply of a film: a thing far finer than the picture shows, as the last check saw it. Each thing once.
    pub fn slow(&mut self) -> Option<String> {
        let (name, line) = self.slow.take()?;
        let key = format!("slow:{name}");
        let new = !self.told.contains(&key);
        self.told.push(key);
        new.then_some(line)
    }

    /// A scene file was opened: nothing known about another one counts here.
    pub fn opened(&mut self) {
        *self = State::new(self.native);
    }

    /// The worst thing left in pictures in `mode`, with its fix, at most [`HINT_TOKENS`]. A thing is named once; the next
    /// render names the next one. Light that was measured has its own line.
    pub fn hint(&mut self, pr: &mut Project, frame: Option<i32>, mode: Mode) -> String {
        let r = self.report(pr, frame, mode);
        let new = |f: &&Finding| {
            let k = f.key();
            f.gain >= WORTH
                && !(f.rule == LIGHT && self.asked)
                && !self.told.contains(&k)
                && !self.shown.contains(&k)
        };
        let Some(f) = r.findings.iter().find(new) else {
            return String::new();
        };
        self.told.push(f.key());
        worst(f)
    }

    /// The statements of an edit with every `fix=`, `ignore=` and `add look=` replaced by the lines it stands for, which
    /// keep its line number, and a note about them for the reply.
    pub fn expand(
        &mut self,
        pr: &mut Project,
        st: Vec<Stmt>,
    ) -> Result<(Vec<Stmt>, String), ToolError> {
        if !st.iter().any(|(_, l)| op(l).is_some()) {
            return Ok((st, String::new()));
        }
        let (mut out, mut notes) = (vec![], vec![]);
        // several `fix=` are one pick, several `ignore=` one list: each would write over what the one before it did
        let mut picks = Picks::default();
        let mut ignores: Option<(usize, Scene)> = None;
        let mut hidden: Vec<String> = vec![];
        let mut at = None;
        for (no, l) in &st {
            let Some((k, v)) = op(l) else {
                out.push((*no, l.clone()));
                continue;
            };
            let bad = |m: String, h: &str| ToolError::new("E_ARG", m, h).at(*no, 1);
            const PICK: &str = "numbers from the last inspect what=realism, or a rule id";
            match k {
                "look" => {
                    let l = looks::use_look(&v, &pr.scene.clone(), pr.cache_mut(), None)
                        .map_err(|e| bad(e, "inspect what=looks sel=<words>"))?;
                    out.extend(l.into_iter().map(|l| (*no, l)));
                    notes.push(format!("look {v}: `undo` takes it back"));
                }
                _ if self.shown.is_empty()
                    && v != "none"
                    && v.split(',')
                        .any(|w| w == "all" || w.parse::<usize>().is_ok()) =>
                {
                    return Err(bad(
                        format!("{k}={v}: no list to pick from"),
                        "inspect what=realism first",
                    ))
                }
                "fix" => {
                    at.get_or_insert((out.len(), *no));
                    picks.all |= v.split(',').any(|w| w == "all");
                    picks.named.extend(self.keys(&v).map_err(|e| bad(e, PICK))?);
                }
                _ => {
                    let keys = match v.as_str() {
                        "none" => vec![],
                        _ => self.keys(&v).map_err(|e| bad(e, PICK))?,
                    };
                    let v = match keys.is_empty() {
                        true => "none".into(),
                        false => keys
                            .iter()
                            .map(|k| k.0.as_str())
                            .collect::<Vec<_>>()
                            .join(","),
                    };
                    hidden.extend(keys.into_iter().map(|k| k.0));
                    let (i, sc) = ignores.get_or_insert_with(|| {
                        out.push((*no, String::new()));
                        (out.len() - 1, pr.scene.clone())
                    });
                    let l = kiln_check::ignore_line(sc, &Report::default(), &v)
                        .map_err(|e| bad(e, "ignore=2, ignore=<rule id> or ignore=none"))?;
                    let list = l.split('"').nth(1).unwrap_or_default();
                    sc.extras.insert(kiln_check::IGNORE_KEY.into(), list.into());
                    out[*i].1 = l;
                    notes.push(if v == "none" {
                        "ignore list emptied".into()
                    } else {
                        format!("ignored from now on: {v} (ignore=none undoes)")
                    });
                }
            }
        }
        self.wrote.clear();
        if let Some((i, no)) = at {
            // what the same edit ignores stays as it is
            let hid = |k: &str| {
                hidden
                    .iter()
                    .any(|h| h == k || k.split(':').next() == Some(h))
            };
            if let Some((k, _)) = picks.named.iter().find(|(k, one)| *one && hid(k)) {
                let m = format!("{k} is in fix= and in ignore=");
                // two lines that contradict each other: no line of the two is the wrong one
                return Err(ToolError::new("E_ARG", m, "name it in one of them"));
            }
            picks.named.retain(|(k, _)| !hid(k));
            let (lines, said) = self.fix(pr, &picks, &hid);
            out.splice(i..i, lines.into_iter().map(|l| (no, l)));
            notes.extend(said);
        }
        Ok((out, format!("\n{}", notes.join("; "))))
    }

    /// The lines that fix what `picks` names, and what to say about them. `hid`: ignored by the same edit.
    fn fix(
        &mut self,
        pr: &mut Project,
        picks: &Picks,
        hid: &dyn Fn(&str) -> bool,
    ) -> (Vec<String>, Vec<String>) {
        let mut notes = vec![];
        let r = self.report(pr, self.frame, pr.scene.render.mode);
        let named = |f: &Finding| picks.named.iter().any(|(k, _)| is(f, k)) && !hid(&f.key());
        let mut gone: Vec<&str> = picks.named.iter().map(|k| k.0.as_str()).collect();
        gone.retain(|k| !r.findings.iter().any(|f| is(f, k)));
        if !gone.is_empty() {
            notes.push(format!("no longer there: {}", gone.join(", ")));
        }
        let listed = |f: &Finding| self.shown.iter().position(|k| *k == f.key());
        let names = |fs: &[&Finding]| -> String {
            fs.iter().map(|f| f.key()).collect::<Vec<_>>().join(", ")
        };
        let (mut fs, mut left): (Vec<&Finding>, Vec<String>) = (vec![], vec![]);
        for f in &r.findings {
            if named(f) {
                fs.push(f);
            } else if let Some(i) = listed(f).filter(|_| picks.all && !hid(&f.key())) {
                // what may be meant needs its number
                match f.does() {
                    None => fs.push(f),
                    Some(does) => {
                        let more = match f.names.len() {
                            0 => " the scene".into(),
                            1 => format!(" {}", f.names[0]),
                            n => format!(" {} +{}", f.names[0], n - 1),
                        };
                        left.push(format!("fix={} ({does}{more})", i + 1));
                    }
                }
            }
        }
        let (lines, not) = kiln_check::merge(&fs);
        let done: Vec<&Finding> = fs.into_iter().filter(|f| !not.contains(f)).collect();
        for f in &done {
            self.wrote
                .extend(f.fix.iter().map(|l| (l.clone(), f.key())));
        }
        if !done.is_empty() {
            notes.push(format!("fixed: {}", names(&done)));
        }
        if !not.is_empty() {
            notes.push(format!(
                "not applied, another fix changes the same (inspect again): {}",
                names(&not)
            ));
        }
        if !left.is_empty() {
            notes.push(format!("left for you: {}", left.join(", ")));
        }
        (lines, notes)
    }

    /// An error about something from the library: which fix asked for it.
    pub fn blame(&self, errors: &mut [ToolError]) {
        let id = |l: &str| {
            Some(
                l.split("polyhaven:")
                    .nth(1)?
                    .split([' ', '"'])
                    .next()?
                    .to_string(),
            )
        };
        let asks: Vec<(String, &String)> = self
            .wrote
            .iter()
            .filter_map(|(l, k)| Some((id(l)?, k)))
            .collect();
        for e in errors.iter_mut().filter(|e| e.code == "E_ASSET") {
            let by_name = asks.iter().find(|x| e.msg.contains(&x.0));
            let Some((_, k)) = by_name.or(asks.first().filter(|_| asks.len() == 1)) else {
                continue;
            };
            let n = self.shown.iter().position(|s| s == *k);
            let n = n.map(|n| format!("fix={}, ", n + 1)).unwrap_or_default();
            e.msg += &format!(" (asked for by {n}{k}; nothing was changed)");
        }
    }

    /// `fix=2` as `fix=<rule>:<object>`: what a number stands for changes with every list.
    pub fn pinned(&self, l: &str) -> String {
        let Some((k, v)) = op(l).filter(|o| o.0 != "look") else {
            return l.into();
        };
        let mut keys: Vec<String> = self.keys(&v).unwrap_or_default().into_iter().map(|k| k.0).collect();
        if keys.is_empty() || keys.iter().any(|k| k.contains([' ', ','])) {
            return l.into();
        }
        keys.extend(v.split(',').filter(|w| *w == "all").map(String::from));
        format!("{k}={}", keys.join(","))
    }

    /// `2,5` or rule ids as finding keys, and whether the word means one finding only; `all` is left out.
    fn keys(&self, v: &str) -> Result<Vec<(String, bool)>, String> {
        let mut out = vec![];
        for w in v.split(',').filter(|w| !w.is_empty() && *w != "all") {
            if let Ok(n) = w.parse::<usize>() {
                let k = self.shown.get(n.wrapping_sub(1));
                let no = || format!("no finding {n} (the list had {})", self.shown.len());
                out.push((k.ok_or_else(no)?.clone(), true));
                continue;
            }
            let rule = w.split(':').next().unwrap_or(w);
            if !kiln_check::RULES.iter().any(|r| r.id == rule) {
                return Err(format!("{w}: no such rule"));
            }
            out.push((w.to_string(), w.contains(':')));
        }
        Ok(out)
    }
}

/// The findings an edit asks to fix.
#[derive(Default)]
struct Picks {
    /// `fix=all`: every listed one that changes only small numbers.
    all: bool,
    /// Key or rule, and whether it stands for one finding only.
    named: Vec<(String, bool)>,
}

/// The rule whose light is measured.
const LIGHT: &str = "light-level";
/// Samples of a measuring picture.
const PROBE_SPP: u32 = 8;
/// Length of the line about the worst thing left.
const HINT_TOKENS: usize = 30;
/// Gain below which a render reply does not bother an agent.
const WORTH: f32 = 25.0;

/// Is it the finding `k` names: `rule:Object`, or `rule` alone?
fn is(f: &Finding, k: &str) -> bool {
    f.key() == k || f.rule == k
}

/// `fake: dark-leaves Leaf: leaves block all light from behind (edit mat Leaf translucency=0.4)`, or with `fix=<rule>`
/// when the lines are long.
fn worst(f: &Finding) -> String {
    let name = f.names.first().map(|n| format!(" {n}")).unwrap_or_default();
    let does = f.does().map(|d| format!(": {d} it")).unwrap_or_default();
    let line = |why: &str, fix: &str| {
        let why = match why {
            "" => String::new(),
            w => format!(": {w}"),
        };
        format!("fake: {}{name}{why} (edit {fix})", f.rule)
    };
    let fits = |t: &str| kiln_check::tokens(t) <= HINT_TOKENS;
    let by_name = format!("fix={}{does}", f.rule);
    let fix = match f.fix.as_slice() {
        [l] if fits(&line("", l)) => l,
        _ => &by_name,
    };
    // whole clauses only: "4 plain shapes" cut in the middle says nothing
    let mut why = f.why.as_str();
    while !why.is_empty() && !fits(&line(why, fix)) {
        why = why.rfind([',', ':']).map_or("", |i| why[..i].trim_end());
    }
    format!("\n{}", line(why, fix))
}

/// Things a `geo` graph or a `code` block made have no line of their own to change. Lines about such a material leave
/// the finding; any other such line takes the finding with it. `false`: nothing is left to fix.
fn editable(f: &mut Finding, low: &Scene, s: &Scene) -> bool {
    let made = |l: &String| -> Option<(bool, String)> {
        let t = text::tokens(l);
        let n = text::unquote(&t.get(1)?.text);
        let both = |low: bool, own: bool| low && !own;
        let mat = t[0].text == "mat";
        let made = match t[0].text.as_str() {
            "mat" => both(
                low.materials.iter().any(|x| x.name == n),
                s.materials.iter().any(|x| x.name == n),
            ),
            "mesh" => both(
                low.meshes.iter().any(|x| x.name == n),
                s.meshes.iter().any(|x| x.name == n),
            ),
            "obj" | "light" | "cam" | "track" | "rm" => both(
                low.objects.iter().any(|x| x.name == n),
                s.objects.iter().any(|x| x.name == n),
            ),
            _ => false,
        };
        made.then_some((mat, n))
    };
    let gone: Vec<(bool, String)> = f.fix.iter().filter_map(made).collect();
    if gone.is_empty() {
        return true;
    }
    if gone.iter().any(|x| !x.0) {
        return false;
    }
    f.fix.retain(|l| made(l).is_none());
    f.names.retain(|n| !gone.iter().any(|x| x.1 == *n));
    !f.fix.is_empty() && !f.names.is_empty()
}

/// `fix=2,5`, `ignore=1`, `add look=clay` (also with a space for the `=`, and a comment behind it).
fn op(l: &str) -> Option<(&'static str, String)> {
    let l = l.split(" #").next().unwrap_or(l).trim();
    for (k, head) in [("fix", "fix"), ("ignore", "ignore"), ("look", "add look")] {
        let Some(v) = l.strip_prefix(head) else {
            continue;
        };
        let Some(v) = v.strip_prefix(['=', ' ']) else {
            continue;
        };
        let v: String = v
            .trim()
            .trim_matches('"')
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(",");
        if !v.is_empty() && !v.contains('=') {
            return Some((k, v));
        }
    }
    None
}

/// The `inspect what=looks` answer: three looks for `words`, or the card of the look named.
///
/// ```
/// assert!(kiln_mcp::realism::looks_text("rainy city neon").contains("neon-night"));
/// assert!(kiln_mcp::realism::looks_text("clay").contains("\nKEEP "));
/// ```
pub fn looks_text(words: &str) -> String {
    let w = words.trim();
    match looks::card(w) {
        Ok(c) if !w.is_empty() => c,
        _ => looks::find_text(w),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_worst_thing_is_named_in_whole_clauses() {
        let f = |why: &str, swap| kiln_check::Finding {
            rule: "simple-object",
            names: vec!["Pot1".into()],
            why: why.into(),
            fix: vec![],
            gain: 90.0,
            swap,
        };
        assert_eq!(
            super::worst(&f("plant on 2.3% of the picture, 4 plain shapes and a pot", true)),
            "\nfake: simple-object Pot1: plant on 2.3% of the picture (edit fix=simple-object: swaps it)"
        );
        let long =
            "one clause without any mark that goes on and on until it is far too long for a line";
        assert_eq!(
            super::worst(&f(long, false)),
            "\nfake: simple-object Pot1 (edit fix=simple-object)"
        );
        let mut leaf = f("leaves block all light from behind", false);
        leaf.fix = vec!["mat Leaf translucency=0.4".into()];
        assert_eq!(
            super::worst(&leaf),
            "\nfake: simple-object Pot1: leaves block all light from behind (edit mat Leaf translucency=0.4)"
        );
    }
}
