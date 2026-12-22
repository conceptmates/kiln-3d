//! `render` of a project with a video edit (`strip`/`sound` lines): the whole edit goes through
//! kiln-seq, natively (no Blender). Listed frames or `mode=fast` give a contact sheet of the
//! composited timeline (inline, under the GPU lock); otherwise a job renders the MP4 with AAC
//! audio (GPU encode only) and its reply reads the file back: codecs, duration, frame count and
//! the mix peak, then the edit's review items (`crate::seqcheck`) with their fix lines.
use super::*;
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
        mode: &str,
        inline: bool,
        block: bool,
    ) -> R {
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
        let sheet = listed || png || (mode == "fast" && !mp4);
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
        let finish = s(m, "finish")?.map(|f| dir.join(f));
        let doc = kiln_lang::seq::Doc {
            scene: Some(pr.scene.clone()),
            seq: pr.seq.clone(),
        };
        let items: Vec<Item> = items.into_iter().filter(|i| !i.hard).collect();
        let what_frames = if sheet {
            let f = if fr.is_empty() {
                seqcheck::sheet_frames(&doc.seq, 6)
            } else {
                fr
            };
            return self.seq_sheet(&doc, &dir, f, res, out_arg, finish, rev, inline, items);
        } else {
            span
        };
        let out = match out_arg {
            Some(o) => dir.join(o),
            None => dir.join("renders").join(format!("r{rev}_edit.mp4")),
        };
        let spp = if mode == "fast" { 1 } else { FINAL_SPP };
        self.seq_final(&doc, &dir, what_frames, res, out, finish, spp, inline, block, items)
    }
}

/// Scene-strip samples per frame in a final (fast renderer, accumulated).
pub const FINAL_SPP: u32 = 8;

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
        _: [i32; 2],
        _: Option<[u32; 2]>,
        _: PathBuf,
        _: Option<PathBuf>,
        _: u32,
        _: bool,
        _: bool,
        _: Vec<Item>,
    ) -> R {
        Err(no_seq())
    }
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
        res: Option<[u32; 2]>,
        out_arg: Option<String>,
        finish: Option<PathBuf>,
        rev: u64,
        inline: bool,
        mut items: Vec<Item>,
    ) -> R {
        let mut all = show.clone();
        all.extend(seqcheck::title_frames(&doc.seq));
        all.sort();
        all.dedup();
        let opts = kiln_seq::Options {
            spp: 1,
            res,
            ..Default::default()
        };
        let (opts, dim) = finished(opts, finish)?;
        let locks = GpuLocks::from_env();
        let wait = GpuLocks::wait_from_env();
        let t0 = std::time::Instant::now();
        let stills = {
            let _held = locks
                .acquire(Some(wait))
                .ok_or_else(|| vec![ToolError::from(locks.busy(wait))])?;
            kiln_seq::stills(doc, dir, &all, &opts).map_err(|e| vec![seq_err(e)])?
        };
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        items.extend(seqcheck::text::contrast(&doc.seq, dir, &stills));
        let imgs: Vec<Image> = stills
            .iter()
            .filter(|s| show.contains(&s.frame))
            .map(image)
            .collect();
        let sheet = crate::preview::sheet(&imgs, 320);
        let out = match out_arg {
            Some(o) => dir.join(o),
            None => dir.join("renders").join(format!("r{rev}_edit_sheet.png")),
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
        span: [i32; 2],
        res: Option<[u32; 2]>,
        out: PathBuf,
        finish: Option<PathBuf>,
        spp: u32,
        inline: bool,
        block: bool,
        items: Vec<Item>,
    ) -> R {
        let codec = kiln_seq::encode::default_codec().to_string();
        let n = (span[1] - span[0] + 1).max(0) as usize;
        let [w, h] = match (res, &doc.scene) {
            (Some(r), _) => r,
            (None, Some(s)) => seqcheck::res(s, &doc.seq),
            (None, None) => doc.seq.res.unwrap_or([1920, 1080]),
        };
        let what = format!("edit kiln-seq fast ({codec}+aac) {n}f {w}x{h}");
        let id = self.jobs.add(what.clone(), n);
        let jobs = self.jobs.clone();
        let (doc, dir2, out2) = (doc.clone(), dir.to_path_buf(), out.clone());
        let opts = kiln_seq::Options {
            frames: Some(span),
            res,
            spp,
            ..Default::default()
        };
        let (opts, dim) = finished(opts, finish)?;
        std::thread::Builder::new()
            .name("kiln-seq".into())
            .spawn(move || {
                let locks = GpuLocks::from_env();
                let _held = locks.acquire(None);
                jobs.start(id);
                // `wait` shows frames done: poll the encoder's counter while the job runs
                let done = std::sync::atomic::AtomicBool::new(false);
                let r = std::thread::scope(|sc| {
                    sc.spawn(|| {
                        while !done.load(std::sync::atomic::Ordering::Relaxed) {
                            jobs.progress(id, opts.progress.get());
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    });
                    let r = final_job(&doc, &dir2, &out2, &opts, items, inline);
                    done.store(true, std::sync::atomic::Ordering::Relaxed);
                    r
                });
                if let Ok((_, Some(j))) = &r {
                    jobs.set_image(id, j.clone());
                }
                jobs.finish(id, r.map(|(t, _)| t));
            })
            .map_err(|e| e1("E_RENDER", format!("spawn: {e}"), ""))?;
        if block {
            return Ok(self.block_on(id) + &dim);
        }
        Ok(format!(
            "job {id} {what} -> {}; wait jobs={id}{dim}",
            rel(dir, &out)
        ))
    }
}

/// The render thread: MP4, then the review on composited title frames, then the read-back.
#[cfg(feature = "render")]
fn final_job(
    doc: &kiln_lang::seq::Doc,
    dir: &Path,
    out: &Path,
    opts: &kiln_seq::Options,
    mut items: Vec<Item>,
    inline: bool,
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
    let rep = kiln_seq::render(doc, dir, out, &opts).map_err(seq_err)?;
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
        "-> {fs_rel} ({vtxt}; {atxt}; {} s){peak}; {} MB in {} s ({} fps, scene strips spp={}){}",
        secs(dur),
        report::num(rep.bytes as f64 / 1e6, 1),
        secs(rep.wall_ms / 1000.0),
        report::num(rep.encode_fps, 0),
        opts.spp,
        items_text(&items, true)
    );
    Ok((t, jpeg))
}
