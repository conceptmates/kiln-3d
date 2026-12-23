//! `kiln seq`: render, check and print the sequencer part of a `.kiln` file.
use crate::encode::{self, AudioCodec};
use crate::{Options, SceneRender};
use std::path::Path;
use std::process::ExitCode;

pub const USAGE: &str = "usage:
  kiln seq render <file.kiln|frames_dir|f_####.png> <out.mp4> [--fps N] [--codec h264_nvenc|hevc_nvenc|h264_videotoolbox|...]
                  [--cq N] [--audio aac|opus] [--frames a..b] [--res WxH]
                  [--mode fast|pt] [--spp N] [--denoise oidn|kiln|off]
                                        scene strips (default: as each scene renders on its own;
                                        a quick look: --mode fast --spp 1)
                  [--finish look.kiln]  its comp lines on the light of every frame: grain, vignette, halation,
                                        flares (pass the shot's own .kiln: it places and hides their light)
                  [--comp graph.kiln]   the same on the display values, without a scene (render = the edit)
  kiln seq check <file.kiln>      errors as file:line:col: msg (hint); exit 1 on error
  kiln seq print <file.kiln>      canonical strips and sounds
lines: strip NAME scene=|image=|images=|movie=|color=|text=|adjust frames=a..b ch=N [trim= speed=
       opacity= blend=over|add|mul offset=x,y scale= fade=N fade_in= fade_out= in=/out=wipe|black:N]
       sound NAME file=F frames=a..b [vol=0.8|1:0,30:1 pan= fade= fade_in= fade_out= trim= speed=]
       seq [fps= res=WxH frames=a..b bg=#000000]";

fn range(s: &str) -> Result<[i32; 2], String> {
    let (a, b) = s.split_once("..").ok_or("--frames a..b")?;
    Ok([
        a.parse().map_err(|_| "--frames a..b")?,
        b.parse().map_err(|_| "--frames a..b")?,
    ])
}

fn res(s: &str) -> Result<[u32; 2], String> {
    let (a, b) = s.split_once('x').ok_or("--res WxH")?;
    Ok([
        a.parse().map_err(|_| "--res WxH")?,
        b.parse().map_err(|_| "--res WxH")?,
    ])
}

/// Parse `render` arguments: (file, out, options).
///
/// ```
/// let a: Vec<String> = ["e.kiln", "o.mp4", "--codec", "hevc_nvenc", "--audio", "opus", "--frames", "1..30"]
///     .iter().map(|s| s.to_string()).collect();
/// let (f, o, opts) = kiln_seq::cli::parse_render(&a).unwrap();
/// assert_eq!((f.as_str(), o.as_str()), ("e.kiln", "o.mp4"));
/// assert_eq!(opts.codec.as_deref(), Some("hevc_nvenc"));
/// assert_eq!(opts.frames, Some([1, 30]));
/// assert_eq!((opts.mode, opts.spp), (None, None)); // as each scene says
/// assert!(kiln_seq::cli::parse_render(&["a".into(), "b".into(), "--codec".into(), "libx264".into()]).is_err());
/// ```
pub fn parse_render(a: &[String]) -> Result<(String, String, Options), String> {
    let mut pos = vec![];
    let mut o = Options::default();
    let mut it = a.iter();
    while let Some(x) = it.next() {
        let mut val = |k: &str| it.next().cloned().ok_or(format!("{k} needs a value"));
        match x.as_str() {
            "--codec" => {
                let c = val("--codec")?;
                encode::check_codec(&c).map_err(|e| e.to_string())?;
                o.codec = Some(c)
            }
            "--cq" => o.cq = Some(val("--cq")?.parse().map_err(|_| "--cq N")?),
            "--audio" => o.audio = AudioCodec::parse(&val("--audio")?).ok_or("--audio aac|opus")?,
            "--frames" => o.frames = Some(range(&val("--frames")?)?),
            "--res" => o.res = Some(res(&val("--res")?)?),
            "--spp" => {
                let n = val("--spp")?.parse().ok().filter(|n| *n > 0);
                o.spp = Some(n.ok_or("--spp N, 1 or more")?)
            }
            "--mode" => {
                o.mode = Some(match val("--mode")?.as_str() {
                    "fast" => kiln_ir::Mode::Fast,
                    "pt" => kiln_ir::Mode::Pt,
                    _ => return Err("--mode fast|pt".into()),
                })
            }
            "--denoise" => {
                let d = kiln_ir::Denoise::parse(&val("--denoise")?);
                o.denoise = Some(d.ok_or("--denoise oidn|kiln|off")?)
            }
            "--fps" => {
                let v: f32 = val("--fps")?.parse().map_err(|_| "--fps N")?;
                if !(v.is_finite() && v > 0.0) {
                    return Err("--fps N".into());
                }
                o.fps = Some(v)
            }
            "--finish" => o = o.finish(Path::new(&val("--finish")?)).map_err(|e| e.to_string())?,
            "--comp" => {
                let f = val("--comp")?;
                let t = std::fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?;
                let g = kiln_comp::Graph::parse(&t).map_err(|e| format!("{f}: {}", e.msg))?;
                if g.nodes.is_empty() {
                    return Err(format!("{f}: no comp lines"));
                }
                o.comp = Some(g)
            }
            f if f.starts_with("--") => return Err(format!("unknown flag {f}")),
            _ => pos.push(x.clone()),
        }
    }
    match pos.as_slice() {
        [f, out] => Ok((f.clone(), out.clone(), o)),
        _ => Err("render needs <file.kiln> <out.mp4>".into()),
    }
}

/// The warning for glow that finished frames can't start: nothing in them is brighter than 1.
///
/// ```
/// let g = kiln_comp::Graph::parse("comp a halation\ncomp b halation threshold=0.7").unwrap();
/// assert!(kiln_seq::cli::dim_line(&g).unwrap().starts_with("warn: comp a does nothing here"));
/// ```
pub fn dim_line(g: &kiln_comp::Graph) -> Option<String> {
    let n = g.nodes.iter().find(|n| match &n.op {
        kiln_comp::Op::Glare { glare, .. } => glare.threshold >= 1.0,
        kiln_comp::Op::Dirt { dirt, .. } => dirt.threshold >= 1.0,
        _ => false,
    })?;
    Some(format!(
        "warn: comp {} does nothing here: finished frames have no light above 1; set threshold=0.7",
        n.name
    ))
}

/// `kiln seq <cmd> ...`; `scenes` renders the scene strips.
pub fn run(args: Vec<String>, scenes: &mut dyn SceneRender) -> ExitCode {
    let Some(cmd) = args.first() else {
        println!("{USAGE}");
        return ExitCode::from(2);
    };
    let rest = &args[1..];
    match cmd.as_str() {
        "render" => {
            let (file, out, opts) = match parse_render(rest) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("kiln seq render: {e}\n{USAGE}");
                    return ExitCode::from(2);
                }
            };
            if let Some(l) = opts.comp.as_ref().filter(|_| opts.comp_linear).and_then(dim_line) {
                eprintln!("{l}");
            }
            match crate::render_file(Path::new(&file), Path::new(&out), &opts, scenes) {
                Ok(r) => {
                    println!("{}", r.summary());
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            }
        }
        "check" | "print" => {
            let [file] = rest else {
                eprintln!("kiln seq {cmd} <file.kiln>");
                return ExitCode::from(2);
            };
            let text = match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("{file}: {e}");
                    return ExitCode::from(2);
                }
            };
            match kiln_lang::seq::parse_doc(&text) {
                Ok(d) if cmd == "print" => {
                    print!("{}", kiln_lang::seq::print_seq(&d.seq));
                    ExitCode::SUCCESS
                }
                Ok(d) => {
                    let r = crate::settings(&d, &Default::default());
                    match r {
                        Ok((fps, [w, h], [a, b])) => println!(
                            "ok {} strips, {} sounds, frames {a}..{b} ({} @{fps}fps), {w}x{h}",
                            d.seq.strips.len(),
                            d.seq.sounds.len(),
                            b - a + 1
                        ),
                        Err(e) => println!("ok (no sequence: {})", e.msg),
                    }
                    ExitCode::SUCCESS
                }
                Err(es) => {
                    for e in es.iter().take(20) {
                        eprintln!("{file}:{e}");
                    }
                    ExitCode::FAILURE
                }
            }
        }
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("kiln seq: unknown command '{cmd}'\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
