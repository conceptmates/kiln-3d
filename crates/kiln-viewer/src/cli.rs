//! Command line of `kiln-view`.

use crate::viewer::Options;
use kiln_render::Mode;
use std::path::PathBuf;

/// Usage text.
pub const USAGE: &str = "\
kiln-view <scene.kiln> [options]       window: orbit / scrub / play, live reload on save
  --res WxH        render + window size in pixels (default 1280x720; headless 1920x1080)
  --mode fast|pt   start mode (default fast)
  --spp N          pt samples (window: progressive target, default 256; headless default 64)
  --frame N        start frame (default: timeline start)
  --cam scene|viewer   start camera (default scene)
  --env-dir DIR    world HDRI copies (repeatable; default KILN_ENV_DIRS)
  --no-glare       do not map the Glare node to bloom
  --once --out f.png            headless: render one frame and exit
  --script steps.txt --out DIR  headless: replay steps, one PNG per step (see docs/VIEWER.md)
  --window         run --script in the window instead (PNGs still go to --out)
  --exit           close the window when the script ends
  --bench N        window: orbit 360 degrees over N frames, print frame times, exit
  --hud            burn the HUD into dumped PNGs
  --log FILE       JSON lines: every frame's timings and every live edit
keys: drag orbit | shift-drag / right-drag pan | wheel / pinch zoom | c scene/viewer cam | f home
      click select | drag the selection: w move (ctrl/alt: up and down), e turn, t size | k key | z undo, shift-z redo | esc
      space play | left/right step (shift x10) | home/end | 1 fast | 2 pt | h HUD | r reload | s PNG | q quit";

/// Parsed command line.
#[derive(Clone, Debug, PartialEq)]
pub struct Args {
    pub scene: PathBuf,
    /// `--res`, if given.
    pub res: Option<(u32, u32)>,
    pub mode: Mode,
    pub spp: Option<u32>,
    pub frame: Option<i64>,
    pub viewer_cam: bool,
    pub env_dirs: Vec<PathBuf>,
    pub glare: bool,
    pub once: bool,
    pub script: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub window: bool,
    pub exit: bool,
    pub bench: Option<u32>,
    pub hud: bool,
    pub log: Option<PathBuf>,
}

/// `WxH` -> `(W, H)`.
///
/// ```
/// assert_eq!(kiln_viewer::cli::parse_res("1920x1080"), Ok((1920, 1080)));
/// assert!(kiln_viewer::cli::parse_res("0x5").is_err());
/// ```
pub fn parse_res(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("bad size '{s}' (want WxH)"))?;
    let w: u32 = w.parse().map_err(|_| format!("bad width in '{s}'"))?;
    let h: u32 = h.parse().map_err(|_| format!("bad height in '{s}'"))?;
    if w == 0 || h == 0 || w > kiln_render::MAX_SIDE || h > kiln_render::MAX_SIDE {
        return Err(format!("size '{s}' out of range"));
    }
    Ok((w, h))
}

/// Parse arguments (without the program name). `Err("help")` for `-h` / `--help`.
///
/// ```
/// let a = kiln_viewer::cli::parse_args(["s.kiln", "--once", "--out", "f.png"].map(String::from)).unwrap();
/// assert!(a.once && a.headless());
/// assert_eq!(a.options().width, 1920);
/// assert!(kiln_viewer::cli::parse_args(["--once".to_string()]).is_err());
/// ```
pub fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut it = args.into_iter();
    let mut a = Args {
        scene: PathBuf::new(),
        res: None,
        mode: Mode::Fast,
        spp: None,
        frame: None,
        viewer_cam: false,
        env_dirs: vec![],
        glare: true,
        once: false,
        script: None,
        out: None,
        window: false,
        exit: false,
        bench: None,
        hud: false,
        log: None,
    };
    let mut scene = None;
    while let Some(arg) = it.next() {
        let mut val = |name: &str| it.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "-h" | "--help" => return Err("help".into()),
            "--res" => a.res = Some(parse_res(&val("--res")?)?),
            "--mode" => {
                let v = val("--mode")?;
                a.mode = Mode::parse(&v).ok_or_else(|| format!("bad mode '{v}' (fast|pt)"))?;
            }
            "--spp" => {
                let v = val("--spp")?;
                a.spp = Some(v.parse().map_err(|_| format!("bad spp '{v}'"))?);
            }
            "--frame" => {
                let v = val("--frame")?;
                a.frame = Some(v.parse().map_err(|_| format!("bad frame '{v}'"))?);
            }
            "--cam" => match val("--cam")?.as_str() {
                "scene" => a.viewer_cam = false,
                "viewer" => a.viewer_cam = true,
                v => return Err(format!("bad camera '{v}' (scene|viewer)")),
            },
            "--env-dir" => a.env_dirs.push(val("--env-dir")?.into()),
            "--no-glare" => a.glare = false,
            "--once" => a.once = true,
            "--script" => a.script = Some(val("--script")?.into()),
            "--out" => a.out = Some(val("--out")?.into()),
            "--window" => a.window = true,
            "--exit" => a.exit = true,
            "--bench" => {
                let v = val("--bench")?;
                a.bench = Some(v.parse().map_err(|_| format!("bad frame count '{v}'"))?);
            }
            "--hud" => a.hud = true,
            "--log" => a.log = Some(val("--log")?.into()),
            s if s.starts_with('-') => return Err(format!("unknown option '{s}'")),
            s => {
                if scene.replace(PathBuf::from(s)).is_some() {
                    return Err(format!("one scene only (extra '{s}')"));
                }
            }
        }
    }
    a.scene = scene.ok_or("missing <scene.kiln>")?;
    if a.once && a.out.is_none() {
        return Err("--once needs --out f.png".into());
    }
    if a.once && (a.script.is_some() || a.bench.is_some()) {
        return Err("--once cannot be combined with --script or --bench".into());
    }
    if a.script.is_some() && !a.window && a.out.is_none() {
        return Err("headless --script needs --out DIR (or add --window)".into());
    }
    if a.bench.is_some() && a.script.is_some() {
        return Err("--bench and --script are exclusive".into());
    }
    Ok(a)
}

impl Args {
    /// Runs without a window (`--once`, or `--script` without `--window`).
    ///
    /// ```
    /// let a = kiln_viewer::cli::parse_args(["s.kiln".to_string()]).unwrap();
    /// assert!(!a.headless());
    /// ```
    pub fn headless(&self) -> bool {
        self.once || (self.script.is_some() && !self.window)
    }

    /// Viewer options for this command line.
    ///
    /// ```
    /// let a = kiln_viewer::cli::parse_args(["s.kiln", "--res", "640x360", "--spp", "8"].map(String::from)).unwrap();
    /// let o = a.options();
    /// assert_eq!((o.width, o.height, o.pt_spp, o.progressive), (640, 360, 8, true));
    /// ```
    pub fn options(&self) -> Options {
        let headless = self.headless();
        let (width, height) = self
            .res
            .unwrap_or(if headless { (1920, 1080) } else { (1280, 720) });
        let mut o = Options {
            width,
            height,
            glare: self.glare,
            pt_spp: self.spp.unwrap_or(if headless { 64 } else { 256 }),
            progressive: !headless,
            start_frame: self.frame,
            viewer_cam: self.viewer_cam,
            mode: self.mode,
            ..Options::default()
        };
        if !self.env_dirs.is_empty() {
            o.env_dirs.clone_from(&self.env_dirs);
        }
        o
    }
}

/// The `kiln-view` / `kiln view` entry: parse `args` (without the program name), run headless or
/// windowed, print the summary line; returns the exit code (2 on bad arguments).
///
/// ```
/// use std::process::ExitCode;
/// assert_eq!(kiln_viewer::cli::run(vec!["--help".into()]), ExitCode::SUCCESS);
/// assert_eq!(kiln_viewer::cli::run(vec!["--bogus".into()]), ExitCode::from(2));
/// ```
pub fn run(args: Vec<String>) -> std::process::ExitCode {
    use std::process::ExitCode;
    let args = match parse_args(args) {
        Ok(a) => a,
        Err(e) if e == "help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("E_ARG: {e}\n(kiln-view --help for usage)");
            return ExitCode::from(2);
        }
    };
    let r = if args.headless() {
        crate::run::headless(&args)
    } else {
        crate::window::run(&args)
    };
    match r {
        Ok(s) => {
            println!("{}", s.line());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
