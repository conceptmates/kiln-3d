//! `render` of a project with a video edit (`strip`/`sound` lines): the whole edit goes through
//! kiln-seq, natively (no Blender). Listed frames or `mode=fast` give a contact sheet of the
//! composited timeline (inline, under the GPU lock); otherwise a job renders the MP4 with AAC
//! audio (GPU encode only) and its reply reads the file back: codecs, duration, frame count and
//! the mix peak, then the edit's review items (`crate::seqcheck`) with their fix lines.
use super::*;
use crate::route::Ask;
use crate::seqcheck::{self, Item};

/// Seconds as `10` or `9.97`.
#[cfg(feature = "render")]
fn secs(x: f64) -> String {
    let r = (x * 100.0).round() / 100.0;
    report::num(r, 2)
}

/// The `!` lines of `items`, then the line the digest turns into a fix block.
#[cfg(feature = "render")]
fn items_text(items: &[Item], fin: bool) -> String {
    let mut items = items.to_vec();
    seqcheck::merge_fixes(&mut items);
    let mut t = String::new();
    for i in &items {
        t += "\n";
        t += &i.line();
    }
    if !items.is_empty() {
        if fin {
            t += &format!(
                "\n! before you finish: {} open item{} above; the MP4 is written, fix them and render it again",
                items.len(),
                if items.len() == 1 { "" } else { "s" }
            );
        } else {
            t += &format!(
                "\nopen: {} ! item{} above; fix them before the final render",
                items.len(),
                if items.len() == 1 { "" } else { "s" }
            );
        }
    }
    t
}

impl Server {
    /// `render` when the project has a video edit.
    pub(super) fn render_seq(
        &mut self,
        m: &Map<String, Value>,
        ask: Ask,
        tests: Option<bool>,
        inline: bool,
        block: bool,
    ) -> R {
        if m.contains_key("cam") {
            return Err(e1("E_ARG", "cam= is for a scene, not for a video edit", "its strips name their cameras: strip s1 scene=main cam=Close"));
        }
        let fast = ask.mode == Some(NativeMode::Fast);
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let items = pr.seq_items(true);
        let hard: Vec<ToolError> = items
            .iter()
            .filter(|i| i.hard)
            .map(|i| {
                ToolError::new(
                    i.code,
                    i.text.clone(),
                    "fix the line, then render again (inspect what=seq lists the edit)",
                )
            })
            .collect();
        if !hard.is_empty() {
            return Err(hard);
        }
        let range = pr.seq.range().ok_or_else(|| {
            e1(
                "E_EMPTY",
                "the video edit has no strips or sounds",
                "add e.g. `strip s1 scene=<scene> frames=1..60`",
            )
        })?;
        let fr = match s(m, "frames")? {
            Some(f) => frames(&f).map_err(|e| vec![e])?,
            None => vec![],
        };
        let out_arg = s(m, "out")?;
        let png = out_arg
            .as_deref()
            .is_some_and(|o| o.to_lowercase().ends_with(".png"));
        let mp4 = out_arg
            .as_deref()
            .is_some_and(|o| o.to_lowercase().ends_with(".mp4"));
        let listed = fr.len() == 1 || fr.windows(2).any(|w| w[1] != w[0] + 1);
        if listed && mp4 {
            return Err(e1(
                "E_ARG",
                "an MP4 needs one contiguous frame range",
                "frames=1..300 for the video, or listed frames for a contact sheet",
            ));
        }
        let sheet = listed || png || (fast && !mp4);
        let [w, h] = seqcheck::res(&pr.scene, &pr.seq);
        let res = match s(m, "res")? {
            None => None,
            Some(r) => Some(seq_res([w, h], &r).map_err(|e| vec![e])?),
        };
        let span = match (fr.first(), fr.last()) {
            (Some(a), Some(b)) if !sheet => [*a, *b],
            _ => range,
        };
        let rev = pr.scene.rev;
        let dir = pr.dir.clone();
        let path = pr.path.clone();
        let finish = s(m, "finish")?.map(|f| dir.join(f));
        let doc = kiln_lang::seq::Doc {
            scene: Some(pr.scene.clone()),
            seq: pr.seq.clone(),
        };
        if let Some(again) = tests {
            let span = fr.first().zip(fr.last()).map_or(range, |(a, z)| [*a, *z]);
            return self.seq_tests(doc, dir, path, span, res.unwrap_or([w, h]), ask, again, block);
        }
        let items: Vec<Item> = items.into_iter().filter(|i| !i.hard).collect();
        let what_frames = if sheet {
            let f = if fr.is_empty() {
                seqcheck::sheet_frames(&doc.seq, 6)
            } else {
                fr
            };
            let ask = Ask { draft: true, ..ask };
            return self.seq_sheet(&doc, &dir, f, ask, res, out_arg, finish, rev, inline, items);
        } else {
            span
        };
        let out = match out_arg {
            Some(o) => may(dir.join(o), true)?,
            None => free(self, dir.join("renders").join(format!("r{rev}_edit.mp4"))),
        };
        // a film of an edit says how long it takes, and a fast render of the same frames replaces it
        let film = (path, what_frames[0], what_frames[1]);
        let mut stopped = String::new();
        if fast {
            for id in self.jobs.replace(&film) {
                stopped += &format!("\nstopped job {id}, which rendered these frames");
            }
        }
        // a film goes out: its pictures need a licence
        let own = doc.scene.as_ref().map(kiln_lang::print).unwrap_or_default();
        let rights = crate::web::unknown(&crate::web::strips(&dir, &own, &doc.seq)).map_or(String::new(), |l| format!("\n{l}"));
        let r = self.seq_final(&doc, &dir, film, ask, res, out, finish, inline, block, items)?;
        Ok(r + &stopped + &rights)
    }
}

/// The path, when a render may write it.
fn may(p: PathBuf, film: bool) -> Result<PathBuf, Vec<ToolError>> {
    crate::backend::may_write(&p, film).map_err(|e| vec![e.into()])?;
    Ok(p)
}

/// [`crate::project::Project::free`] of the open project.
fn free(s: &mut Server, p: PathBuf) -> PathBuf {
    match &mut s.proj {
        Some(pr) => pr.free(p),
        None => p,
    }
}

/// `res=WxH` or `N%` of the edit's size (even sides).
///
/// ```
/// assert_eq!(kiln_mcp::tools::seq_res([1920, 1080], "50%").unwrap(), [960, 540]);
/// assert_eq!(kiln_mcp::tools::seq_res([1920, 1080], "1280x720").unwrap(), [1280, 720]);
/// assert!(kiln_mcp::tools::seq_res([1920, 1080], "7x3").is_err());
/// ```
pub fn seq_res(full: [u32; 2], r: &str) -> Result<[u32; 2], ToolError> {
    let bad = || {
        ToolError::new(
            "E_ARG",
            format!("res={r}"),
            "res: WxH (even) or N%, e.g. 50%",
        )
    };
    let v = if let Some(p) = r.strip_suffix('%') {
        let p: f64 = p.trim().parse().map_err(|_| bad())?;
        let even = |x: u32| (((x as f64 * p / 100.0) / 2.0).round() as u32 * 2).max(2);
        [even(full[0]), even(full[1])]
    } else {
        let (a, b) = r.split_once(['x', 'X']).ok_or_else(bad)?;
        [
            a.trim().parse().map_err(|_| bad())?,
            b.trim().parse().map_err(|_| bad())?,
        ]
    };
    if v[0] < 2 || v[1] < 2 || v[0] % 2 == 1 || v[1] % 2 == 1 {
        return Err(bad());
    }
    Ok(v)
}

#[cfg(not(feature = "render"))]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn seq_sheet(
        &mut self,
        _: &kiln_lang::seq::Doc,
        _: &Path,
        _: Vec<i32>,
        _: Ask,
        _: Option<[u32; 2]>,
        _: Option<String>,
        _: Option<PathBuf>,
        _: u64,
        _: bool,
        _: Vec<Item>,
    ) -> R {
        Err(no_seq())
    }

    #[allow(clippy::too_many_arguments)]
    fn seq_final(
        &mut self,
        _: &kiln_lang::seq::Doc,
        _: &Path,
        _: (PathBuf, i32, i32),
        _: Ask,
        _: Option<[u32; 2]>,
        _: PathBuf,
        _: Option<PathBuf>,
        _: bool,
        _: bool,
        _: Vec<Item>,
    ) -> R {
        Err(no_seq())
    }

    #[allow(clippy::too_many_arguments)]
    fn seq_tests(&mut self, _: kiln_lang::seq::Doc, _: PathBuf, _: PathBuf, _: [i32; 2], _: [u32; 2], _: Ask, _: bool, _: bool) -> R {
        Err(no_seq())
    }
}

/// `inspect what=tune` of a video edit, see the other one: without a renderer nobody reads its strips.
#[cfg(not(feature = "render"))]
pub(super) fn seq_told(pr: &Project) -> R {
    Ok(crate::tune::told(&pr.scene, &pr.dir, &pr.path, None))
}

#[cfg(not(feature = "render"))]
fn no_seq() -> Vec<ToolError> {
    e1(
        "E_NO_RENDER",
        "the video edit renders with kiln-seq, not built into this kiln-mcp",
        "rebuild with --features render",
    )
}

#[cfg(feature = "render")]
fn seq_err(e: kiln_seq::Error) -> ToolError {
    ToolError::new(e.code, e.msg, e.hint)
}

/// `finish=shot.kiln`: its comp lines on every frame, and the warning line for a glow that can't start there.
#[cfg(feature = "render")]
fn finished(o: kiln_seq::Options, f: Option<PathBuf>) -> Result<(kiln_seq::Options, String), Vec<ToolError>> {
    let Some(f) = f else {
        return Ok((o, String::new()));
    };
    let o = o.finish(&f).map_err(|e| vec![seq_err(e)])?;
    let dim = o.comp.as_ref().and_then(kiln_seq::cli::dim_line);
    Ok((o, dim.map(|l| l.replacen("warn:", "\n!", 1)).unwrap_or_default()))
}

#[cfg(feature = "render")]
fn image(s: &kiln_seq::Still) -> Image {
    let mut rgba = Vec::with_capacity(s.rgb.len() / 3 * 4);
    for p in s.rgb.chunks(3) {
        rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
    }
    Image {
        w: s.w,
        h: s.h,
        rgba,
    }
}

#[cfg(feature = "render")]
impl Server {
    /// Contact sheet of composited frames, inline (GPU lock, waited for like a check).
    #[allow(clippy::too_many_arguments)]
    fn seq_sheet(
        &mut self,
        doc: &kiln_lang::seq::Doc,
        dir: &Path,
        show: Vec<i32>,
        ask: Ask,
        res: Option<[u32; 2]>,
        out_arg: Option<String>,
        finish: Option<PathBuf>,
        rev: u64,
        inline: bool,
        mut items: Vec<Item>,
    ) -> R {
        // before the frames are made
        let named = out_arg.map(|o| may(dir.join(o), false)).transpose()?;
        let mut all = show.clone();
        all.extend(seqcheck::title_frames(&doc.seq));
        all.sort();
        all.dedup();
        let opts = kiln_seq::Options { res, ..options(ask) };
        let (opts, dim) = finished(opts, finish)?;
        let locks = GpuLocks::from_env();
        let wait = GpuLocks::wait_from_env();
        let t0 = std::time::Instant::now();
        let stills = {
            let _held = locks
                .acquire(Some(wait))
                .ok_or_else(|| vec![ToolError::from(locks.busy(wait))])?;
            let mut scenes = crate::gpu::EditScenes::default();
            kiln_seq::stills(doc, dir, &all, &opts, &mut scenes).map_err(|e| vec![seq_err(e)])?
        };
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        items.extend(seqcheck::text::contrast(&doc.seq, dir, &stills));
        let imgs: Vec<Image> = stills
            .iter()
            .filter(|s| show.contains(&s.frame))
            .map(image)
            .collect();
        let sheet = crate::preview::sheet(&imgs, 320);
        let out = match named {
            Some(o) => o,
            None => free(self, dir.join("renders").join(format!("r{rev}_edit_sheet.png"))),
        };
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e1("E_IO", e.to_string(), ""))?;
        }
        std::fs::write(&out, crate::backend::png_bytes(&sheet)).map_err(|e| {
            e1(
                "E_IO",
                format!("{}: {e}", out.display()),
                "check the out path",
            )
        })?;
        let mut note = String::new();
        if inline {
            if let Ok(j) = crate::preview::jpeg(&sheet) {
                note = format!(" +jpeg {}KB", j.len().div_ceil(1024));
                self.images.push(j);
            }
        }
        let fs: Vec<String> = show.iter().map(|f| f.to_string()).collect();
        let (w, h) = stills.first().map(|s| (s.w, s.h)).unwrap_or((0, 0));
        Ok(format!(
            "done edit sheet f{} {w}x{h} composited by kiln-seq in {}ms -> {}{note}{dim}{}",
            fs.join(","),
            report::num(ms, 0),
            rel(dir, &out),
            items_text(&items, false)
        ))
    }

    /// The MP4 of the edit, as a job (`wait`, or `wait=true`).
    #[allow(clippy::too_many_arguments)]
    fn seq_final(
        &mut self,
        doc: &kiln_lang::seq::Doc,
        dir: &Path,
        film: (PathBuf, i32, i32),
        ask: Ask,
        res: Option<[u32; 2]>,
        out: PathBuf,
        finish: Option<PathBuf>,
        inline: bool,
        block: bool,
        items: Vec<Item>,
    ) -> R {
        let codec = kiln_seq::encode::default_codec().to_string();
        let span = [film.1, film.2];
        let n = (span[1] - span[0] + 1).max(0) as usize;
        let [w, h] = match (res, &doc.scene) {
            (Some(r), _) => r,
            (None, Some(s)) => seqcheck::res(s, &doc.seq),
            (None, None) => doc.seq.res.unwrap_or([1920, 1080]),
        };
        let scenes = edit_mode(doc, dir, span, &ask)?;
        let mode = scenes.unwrap_or(NativeMode::Fast);
        let what = format!("edit kiln-seq {} ({codec}+aac) {n}f {w}x{h}", mode.as_str());
        let id = self.jobs.add(what.clone(), n);
        let timed = scenes.is_some() && n >= crate::jobs::FILM_MIN;
        let path = film.0.clone();
        if timed {
            self.jobs.film(id, film);
            self.jobs.with_film(id, |f| f.quick = mode == NativeMode::Fast);
        }
        let jobs = self.jobs.clone();
        let (doc, dir2, out2) = (doc.clone(), dir.to_path_buf(), out.clone());
        let opts = kiln_seq::Options {
            frames: Some(span),
            res,
            file: Some(path),
            ..options(ask)
        };
        let mut call = format!("render mode={} frames={}..{} res={w}x{h}", mode.as_str(), span[0], span[1]);
        call += &ask.spp.map(|n| format!(" spp={n}")).unwrap_or_default();
        call += &finish.as_ref().map(|f| format!(" finish={}", rel(dir, f))).unwrap_or_default();
        call += &format!(" out={}", rel(dir, &out));
        let (opts, dim) = finished(opts, finish)?;
        std::thread::Builder::new()
            .name("kiln-seq".into())
            .spawn(move || {
                let locks = GpuLocks::from_env();
                let _held = locks.acquire(None);
                if jobs.stopped(Some(id)).is_err() {
                    return;
                }
                jobs.start(id);
                // `wait` shows frames done: poll the encoder's counter while the job runs
                let done = std::sync::atomic::AtomicBool::new(false);
                let r = std::thread::scope(|sc| {
                    sc.spawn(|| {
                        while !done.load(std::sync::atomic::Ordering::Relaxed) {
                            let kept = jobs.get(&[id]).first().and_then(|j| j.film.as_ref()).map_or(0, |f| f.kept);
                            jobs.progress(id, kept + opts.progress.get());
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    });
                    let r = crate::jobs::caught(|| {
                        let mut scenes = edit_scenes(&jobs, timed.then_some((id, n)));
                        let film = timed.then_some((&*jobs, id, call.as_str()));
                        let made = final_job(&doc, &dir2, &out2, &opts, &mut scenes, items, inline, film);
                        // the program ends with this film, and the card gets its memory back with it: see `jobs::end`
                        if cfg!(target_os = "linux") && jobs.once.load(std::sync::atomic::Ordering::Relaxed) {
                            std::mem::forget(scenes);
                        }
                        Ok(made)
                    });
                    done.store(true, std::sync::atomic::Ordering::Relaxed);
                    r.unwrap_or_else(|e| Err(e.into()))
                });
                if let Ok((_, Some(j))) = &r {
                    jobs.set_image(id, j.clone());
                }
                jobs.finish(id, r.map(|(t, _)| t));
            })
            .map_err(|e| e1("E_RENDER", format!("spawn: {e}"), ""))?;
        let spp = ask.spp.unwrap_or(FAST_FINAL_SPP);
        let again = match mode {
            NativeMode::Pt => "the same frames with mode=fast out=<name>.mp4 stop this one".to_string(),
            NativeMode::Fast if spp > QUICK_SPP => quicker("mode=fast out=<name>.mp4 spp=", spp),
            NativeMode::Fast => String::new(),
        };
        let (est, long) = self.film_time(id, n, timed, block, &again);
        if let Some(l) = long {
            return Ok(l + &est + &dim);
        }
        if block {
            return Ok(self.block_on(id, &dim));
        }
        Ok(format!(
            "job {id} {what} -> {}; wait jobs={id}{est}{dim}",
            rel(dir, &out)
        ))
    }

    /// `kiln tune` for an edit, as a job: its scenes are tested, and nothing is drawn.
    #[allow(clippy::too_many_arguments)]
    fn seq_tests(&mut self, doc: kiln_lang::seq::Doc, dir: PathBuf, path: PathBuf, span: [i32; 2], [w, h]: [u32; 2], ask: Ask, again: bool, block: bool) -> R {
        let n = (span[1] - span[0] + 1).max(0) as usize;
        let what = format!("tests of edit {n}f {w}x{h}");
        let id = self.jobs.add(what.clone(), n);
        self.jobs.film(id, (path.clone(), span[0], span[1]));
        let opts = kiln_seq::Options { frames: Some(span), res: Some([w, h]), file: Some(path), ..options(ask) };
        let jobs = self.jobs.clone();
        let work = move || {
            let locks = GpuLocks::from_env();
            let _held = locks.acquire(None);
            if jobs.stopped(Some(id)).is_err() {
                return;
            }
            jobs.start(id);
            let r = crate::jobs::caught(|| {
                Ok(crate::gpu::EditScenes::alone((jobs.clone(), id), &doc, &dir, &opts, again).map_err(seq_err))
            });
            jobs.finish(id, r.unwrap_or_else(|e| Err(e.into())));
        };
        std::thread::Builder::new().name("kiln-seq".into()).spawn(work).map_err(|e| e1("E_RENDER", format!("spawn: {e}"), ""))?;
        if block {
            return Ok(self.block_on(id, ""));
        }
        Ok(format!("job {id} {what}; wait jobs={id}"))
    }
}

/// `inspect what=tune` of a video edit: what is known of every scene that its strips show, each as they play it.
#[cfg(feature = "render")]
pub(super) fn seq_told(pr: &Project) -> R {
    use crate::tune;
    let doc = kiln_lang::seq::Doc { scene: Some(pr.scene.clone()), seq: pr.seq.clone() };
    let err = |e| vec![seq_err(e)];
    let (_, size, [first, last]) = kiln_seq::settings(&doc, &Default::default()).map_err(err)?;
    let shown = kiln_seq::sources::shown(&doc.seq, doc.scene.as_ref(), &pr.dir, first..=last).map_err(err)?;
    let mut all: Vec<(&Path, String)> = vec![];
    for s in shown.iter().filter(|s| !s.pictures.is_empty()) {
        let file = s.file.as_deref().unwrap_or(&pr.path);
        // through a second camera it is the same notebook, which names all it has
        if all.iter().any(|a| a.0 == file) {
            continue;
        }
        let (frames, open) = tune::taken(&s.pictures);
        let way = tune::way(&s.scene, s.scene.render.exposure, tune::played(&s.scene, open));
        let of = (size, s.cam.as_deref().unwrap_or_default(), way, &frames[..]);
        let text = match &s.louder {
            Some(l) => tune::louder(l, s.scene.render.spp),
            None => tune::told(&s.scene, &s.dir, file, Some(of)),
        };
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        all.push((file, if text.starts_with(&format!("tune {name} ")) { text } else { format!("{name}: {text}") }));
    }
    if all.is_empty() {
        return Ok("nothing to tune: this edit shows no scene".into());
    }
    Ok(all.into_iter().map(|a| a.1).collect::<Vec<_>>().join("\n"))
}

/// Samples of a fast film, or of a small fast still, that are fine for a look.
pub(crate) const QUICK_SPP: u32 = 8;

/// What fewer samples save: the time of a fast picture goes with its samples.
#[cfg(feature = "render")]
pub(crate) fn quicker(arg: &str, spp: u32) -> String {
    let times = f64::from(spp) / f64::from(QUICK_SPP);
    format!("{arg}{QUICK_SPP} is about {} times quicker", report::num(times, 1))
}

/// What the call says about the scene strips.
#[cfg(feature = "render")]
fn options(ask: Ask) -> kiln_seq::Options {
    kiln_seq::Options {
        mode: ask.mode.map(|m| match m {
            NativeMode::Fast => kiln_ir::Mode::Fast,
            NativeMode::Pt => kiln_ir::Mode::Pt,
        }),
        spp: ask.spp,
        denoise: ask.denoise,
        draft: ask.draft,
        ..Default::default()
    }
}

/// `pt` when a scene strip in `span` renders with pt, `None` without scene strips; the first strip whose scene is missing
/// is an error.
#[cfg(feature = "render")]
fn edit_mode(doc: &kiln_lang::seq::Doc, dir: &Path, span: [i32; 2], ask: &Ask) -> Result<Option<NativeMode>, Vec<ToolError>> {
    let mut mode = None;
    for st in &doc.seq.strips {
        let seen = st.frames[0] <= span[1] && st.frames[1] >= span[0];
        if !seen || !matches!(st.kind, kiln_ir::seq::StripKind::Scene { .. }) {
            continue;
        }
        let (scene, _) =
            kiln_seq::sources::strip_scene(st, doc.scene.as_ref(), dir).map_err(|e| vec![seq_err(e)])?;
        if mode != Some(NativeMode::Pt) {
            mode = Some(crate::route::native(&scene, ask, [16, 16]).mode);
        }
    }
    Ok(mode)
}

/// The renderer of the scene strips; for a film (job, frames) it keeps the time estimate.
#[cfg(feature = "render")]
fn edit_scenes(jobs: &Arc<crate::jobs::Jobs>, film: Option<(u32, usize)>) -> crate::gpu::EditScenes {
    let Some((id, n)) = film else {
        return Default::default();
    };
    let all = jobs.clone();
    let mut scenes = crate::gpu::EditScenes::telling(Box::new(move |c| {
        all.with_film(id, |f| {
            // the pictures counted are those of the frames that are left
            let n = (n - f.kept.min(n)).max(1) as f64;
            f.frame = Some((c.secs / n, c.done));
            f.fast = c.fast.map(|s| s / n);
            f.tuning = None;
        });
        Ok(())
    }));
    scenes.job = Some((jobs.clone(), id));
    scenes
}

/// The parts of the film `out`. The render that this one replaces may still be at its last frame.
#[cfg(feature = "render")]
fn parts_of(
    doc: &kiln_lang::seq::Doc,
    dir: &Path,
    out: &Path,
    opts: &kiln_seq::Options,
    call: &str,
) -> Result<Option<kiln_io::film::Parts>, ToolError> {
    let scene = doc.scene.as_ref().map(|s| {
        let mut s = s.clone();
        s.rev = 0;
        kiln_lang::print(&s)
    });
    let text = scene.unwrap_or_default() + &kiln_lang::seq::print_seq(&doc.seq);
    let t = std::time::Instant::now();
    loop {
        match kiln_seq::kept(doc, &text, dir, out, opts, call) {
            Err(e) if e.code == "E_BUSY" && t.elapsed() < Duration::from_secs(60) => {
                std::thread::sleep(Duration::from_millis(200));
            }
            r => return r.map_err(seq_err),
        }
    }
}

/// The render thread: MP4, then the review on composited title frames, then the read-back. `film`: the job and the call
/// of one that keeps its finished frames and can be stopped.
#[cfg(feature = "render")]
#[allow(clippy::too_many_arguments)]
fn final_job(
    doc: &kiln_lang::seq::Doc,
    dir: &Path,
    out: &Path,
    opts: &kiln_seq::Options,
    scenes: &mut crate::gpu::EditScenes,
    mut items: Vec<Item>,
    inline: bool,
    film: Option<(&crate::jobs::Jobs, u32, &str)>,
) -> Result<(String, Option<Vec<u8>>), ToolError> {
    if let Some(p) = out.parent() {
        std::fs::create_dir_all(p).map_err(|e| ToolError::new("E_IO", e.to_string(), ""))?;
    }
    // titles are read on the frames the encoder got (contrast), and the sheet for inline
    let span = opts.frames.unwrap_or([i32::MIN, i32::MAX]);
    let mut grab: Vec<i32> = seqcheck::title_frames(&doc.seq);
    let show: Vec<i32> = if inline {
        seqcheck::sheet_frames(&doc.seq, 6)
    } else {
        vec![]
    };
    grab.extend(&show);
    grab.retain(|f| *f >= span[0] && *f <= span[1]);
    let opts = kiln_seq::Options {
        grab,
        ..opts.clone()
    };
    let parts = match film {
        Some((_, _, call)) => parts_of(doc, dir, out, &opts, call)?,
        None => None,
    };
    if let (Some((jobs, id, _)), Some(p)) = (film, &parts) {
        jobs.with_film(id, |f| f.kept = p.done());
    }
    let stop = || film.is_some_and(|(jobs, id, _)| jobs.stopped(Some(id)).is_err());
    let keep = parts.map(|parts| kiln_seq::Keep { parts, stop: &stop });
    let rep = kiln_seq::render_kept(doc, dir, out, &opts, scenes, keep).map_err(|e| {
        let mut t = seq_err(e);
        // whose place it left: a fast render, or nobody
        if let (Some((jobs, id, _)), "E_STOPPED") = (film, t.code) {
            if let Err(why) = jobs.stopped(Some(id)) {
                t.msg = format!("{}; {}", why.msg, t.msg);
            }
        }
        t
    })?;
    items.extend(seqcheck::text::contrast(&doc.seq, dir, &rep.stills));
    let mut jpeg = None;
    if inline {
        let imgs: Vec<Image> = rep
            .stills
            .iter()
            .filter(|s| show.contains(&s.frame))
            .map(image)
            .collect();
        jpeg = crate::preview::jpeg(&crate::preview::sheet(&imgs, 320)).ok();
    }
    let v = crate::mp4::info(out);
    let a = crate::mp4::audio(out);
    let vtxt = v
        .as_ref()
        .map(|v| v.short())
        .unwrap_or_else(|| "video ?".into());
    let atxt = match &a {
        Some(a) => a.short(),
        None if doc.seq.sounds.is_empty() => "no audio".into(),
        None => "audio missing".into(),
    };
    let dur = v
        .as_ref()
        .filter(|v| v.fps > 0.0)
        .map(|v| v.frames as f64 / v.fps)
        .unwrap_or(rep.frames as f64 / rep.fps.max(1.0) as f64);
    let peak = if doc.seq.sounds.is_empty() {
        String::new()
    } else {
        format!(
            "; audio peak {} dBFS",
            report::num(seqcheck::db(rep.peak), 1)
        )
    };
    let fs_rel = out
        .strip_prefix(dir)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| out.display().to_string());
    let t = format!(
        "-> {fs_rel} ({vtxt}; {atxt}; {} s){peak}; {} MB in {} s ({} fps){}{}",
        secs(dur),
        report::num(rep.bytes as f64 / 1e6, 1),
        secs(rep.wall_ms / 1000.0),
        report::num(rep.encode_fps, 0),
        if rep.scenes.is_empty() {
            String::new()
        } else {
            format!("; scene strips {}", rep.scenes)
        },
        scenes.said() + &items_text(&items, true)
    );
    Ok((t, jpeg))
}
