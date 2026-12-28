//! Render and Blender-bridge backends behind small traits, so the server is testable without a
//! GPU or Blender. Real implementations sit behind cargo features (`render`: `kiln-render`;
//! `bridge`: `kiln-bridge`). Every backend lives on its own worker thread (`kiln-render`'s
//! `Session` is `!Send`), created there by a `Send` factory.
use kiln_ir::{Engine, Scene};
use kiln_oracle::Image;
use std::path::{Path, PathBuf};

/// A backend failure with a stable code (`E_NO_GPU`, `E_RENDER`, `E_NO_BLENDER`, ...).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendError {
    pub code: &'static str,
    pub msg: String,
    pub hint: String,
}

impl BackendError {
    /// New error.
    ///
    /// ```
    /// let e = kiln_mcp::backend::BackendError::new("E_NO_GPU", "no GPU", "use mode=blender");
    /// assert_eq!(e.code, "E_NO_GPU");
    /// ```
    pub fn new(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> Self {
        BackendError {
            code,
            msg: msg.into(),
            hint: hint.into(),
        }
    }
}

impl From<BackendError> for crate::out::ToolError {
    fn from(e: BackendError) -> Self {
        crate::out::ToolError::new(e.code, e.msg, e.hint)
    }
}

/// Native render mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeMode {
    Fast,
    Pt,
}

impl NativeMode {
    /// `fast` / `pt`.
    pub fn as_str(self) -> &'static str {
        match self {
            NativeMode::Fast => "fast",
            NativeMode::Pt => "pt",
        }
    }

    /// The native mode of a scene's or a call's mode; `blender` has none.
    pub fn of(m: kiln_ir::Mode) -> Option<NativeMode> {
        match m {
            kiln_ir::Mode::Fast => Some(NativeMode::Fast),
            kiln_ir::Mode::Pt => Some(NativeMode::Pt),
            kiln_ir::Mode::Blender => None,
        }
    }
}

/// One native frame request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameReq {
    pub mode: NativeMode,
    pub w: u32,
    pub h: u32,
    pub spp: u32,
    /// `pt` denoiser (ignored by fast).
    pub denoise: kiln_ir::Denoise,
    /// `pt`: percent of the moments of the open shutter that Kiln would take.
    pub poses: u16,
    /// `pt`, a frame of a tuned film: it has grain of its own while the camera moves, so that the eye takes the mean of a few
    /// frames. Otherwise every picture has the same.
    pub own_grain: bool,
}

impl FrameReq {
    /// A picture as Kiln takes it by itself.
    pub fn new(mode: NativeMode, [w, h]: [u32; 2], spp: u32, denoise: kiln_ir::Denoise) -> FrameReq {
        FrameReq { mode, w, h, spp, denoise, poses: 100, own_grain: false }
    }
}

/// What a `pt` reply says about its denoiser: the one that `ran`, and in a line of its own why it was not the OIDN
/// that was `asked` for (`why`: what is missing, and what to set).
///
/// ```
/// use kiln_ir::Denoise::*;
/// use kiln_mcp::backend::denoise_txt;
/// assert_eq!(denoise_txt(Oidn, "oidn-cuda", None), "; denoise oidn-cuda");
/// assert_eq!(denoise_txt(Kiln, "kiln", None), "; denoise kiln");
/// assert_eq!(denoise_txt(Oidn, "none", None), "");
/// let why = "Open Image Denoise is not on this computer; to get it, install Blender";
/// let said = denoise_txt(Oidn, "kiln", Some(why));
/// assert_eq!(said, format!("; denoise kiln\nwarn: Kiln's own denoiser ran, which leaves grain in fur, hair and leaves: {why}"));
/// ```
pub fn denoise_txt(asked: kiln_ir::Denoise, ran: &str, why: Option<&str>) -> String {
    match (ran, why) {
        ("none", _) => String::new(),
        ("kiln", Some(w)) if asked == kiln_ir::Denoise::Oidn => {
            let w = crate::out::clip(w, 300);
            format!("; denoise {ran}\nwarn: Kiln's own denoiser ran, which leaves grain in fur, hair and leaves: {w}")
        }
        _ => format!("; denoise {ran}"),
    }
}

/// Called between two frames of a film with the backend itself, so that a check need not wait for the film's end.
/// `true`: something else was drawn, and the film's scene is resident again.
/// An error with the code [`CUT`] ends the file after this frame.
pub type Between<'a> = dyn FnMut(&mut dyn RenderBackend) -> Result<bool, BackendError> + 'a;

/// Not a failure: the film is cut here, and what was drawn so far is a complete file.
pub const CUT: &str = "E_CUT";

/// Memory of the card in MB: held by the renderer, and free (`None`: the driver does not tell).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    pub held: u64,
    pub free: Option<u64>,
}

/// Native renderer (`kiln-render` resident session, or a stub).
pub trait RenderBackend {
    /// Backend name for result labels (`kiln-render`, `stub`).
    fn backend(&self) -> String;
    /// Engine label for a mode (`jolteon-vulkan`, `jolteon-metal`).
    fn engine(&self, mode: NativeMode) -> String;
    /// After the frames of `req`: how they were denoised ([`denoise_txt`]), "" when there is nothing to say.
    fn denoised(&self, _req: &FrameReq) -> String {
        String::new()
    }
    /// What simulations of the synced scene had to say, and which pictures are too small for it, once each, as reply lines.
    fn told(&mut self) -> String {
        String::new()
    }
    /// Of the scene that is synced next only these frames are drawn, in the size of `req`: what they do not show can be left
    /// out. Without it any frame can be asked for.
    fn only(&mut self, _frames: Vec<i32>, _req: &FrameReq) {}
    /// Bring the resident scene up to `scene` (first call loads; later calls apply the diff).
    fn sync(&mut self, scene: &Scene, dir: &Path) -> Result<(), BackendError>;
    /// Render one frame of the synced scene.
    fn frame(&mut self, frame: i32, req: &FrameReq) -> Result<Image, BackendError>;
    /// [`RenderBackend::frame`], after which the scene is not needed any more.
    fn last_frame(&mut self, frame: i32, req: &FrameReq) -> Result<Image, BackendError> {
        self.frame(frame, req)
    }
    /// Several pictures of the synced scene are wanted, and they need less memory when each is a
    /// [`RenderBackend::last_frame`] and the scene is synced again for the next.
    fn one_by_one(&mut self, _req: &FrameReq) -> bool {
        false
    }
    /// The next frame is drawn as if it were the first, with nothing left in it of those before.
    fn afresh(&mut self) {}
    /// Encode frames to an MP4, each as `req` says for it (all of one size), calling `each(frame, image)` once per rendered
    /// frame (progress, stills, inline preview) before it is encoded, and `between` after it.
    fn video(
        &mut self,
        frames: &[i32],
        fps: f32,
        req: &dyn Fn(i32) -> FrameReq,
        out: &Path,
        each: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        between: &mut Between,
    ) -> Result<(), BackendError>;
    /// The frames of a film that is written as pictures: `film_start`, [`RenderBackend::film_frame`] for each of them,
    /// `film_end`. In between [`RenderBackend::frame`] is still one picture alone.
    fn film_start(&mut self, _frames: &[i32], _req: &FrameReq) -> Result<(), BackendError> {
        Ok(())
    }
    /// See [`RenderBackend::film_start`].
    fn film_frame(&mut self, frame: i32, req: &FrameReq) -> Result<Image, BackendError> {
        self.frame(frame, req)
    }
    /// See [`RenderBackend::film_start`]; `ok`: all frames were made.
    fn film_end(&mut self, _ok: bool) {}
    /// Can the test pictures of a tuned film be made here? They need Open Image Denoise.
    fn can_test(&self) -> bool {
        false
    }
    /// What is known of these frames of the synced scene before they are drawn ([`kiln_tune::Ask::Rows`]).
    fn rows(&mut self, _frames: &[i32], _req: &FrameReq) -> Result<Vec<kiln_tune::Row>, BackendError> {
        Err(no_test())
    }
    /// What the search asks for besides the rows, of the synced scene; `req` is what the film is drawn with but for the settings.
    /// A [`kiln_tune::Ask::Film`] that comes again as a [`RenderBackend::film_frame`] is not drawn twice.
    fn test(&mut self, _ask: &kiln_tune::Ask, _req: &FrameReq) -> Result<kiln_tune::Got, BackendError> {
        Err(no_test())
    }
    /// The film is done, or given up: what was kept for it goes.
    fn tested(&mut self) {}
    /// Card and program: in one word, for what was tested, and in a few, for the seconds it took.
    fn machine(&self) -> [String; 2] {
        [self.backend(), self.backend()]
    }
    /// Make these layers with the next frames, or none ([`crate::layerfile`]).
    fn layers(&mut self, ask: Option<&crate::layerfile::Ask>) -> Result<(), BackendError> {
        match ask {
            Some(_) => Err(BackendError::new("E_LAYERS", "this renderer has no picture layers", "leave layers= out")),
            None => Ok(()),
        }
    }
    /// Write the layers of the last frame beside `out`.
    fn save_layers(&self, _size: [u32; 2], _out: &Path, _ask: &crate::layerfile::Ask) -> Result<Vec<PathBuf>, BackendError> {
        Ok(vec![])
    }
    /// The light of the last frame, before exposure and view, when [`RenderBackend::layers`] asked for `picture`.
    fn light(&self) -> Option<Vec<[f32; 4]>> {
        None
    }
    /// Put the parts of a film (file, frames) together as `out`.
    fn join(&self, parts: &[(PathBuf, usize)], _fps: f64, out: &Path) -> std::io::Result<()> {
        let mut all = vec![];
        for (p, _) in parts {
            all.extend(std::fs::read(p)?);
        }
        std::fs::write(out, all)
    }
    /// The memory of the card, when there is one.
    fn card(&self) -> Option<Card> {
        None
    }
    /// PNG bytes of a frame.
    fn png(&self, img: &Image) -> Vec<u8> {
        png_stored(img)
    }
}

fn no_test() -> BackendError {
    BackendError::new("E_TUNE", "this renderer makes no test pictures", "render tune=off")
}

/// A Blender-identical render request (`mode=blender`).
#[derive(Clone, Debug, PartialEq)]
pub struct BlenderReq {
    pub engine: Engine,
    /// `engine=kiln-cycles`: the standalone Cycles build (`KILN_CYCLES`) and nothing else. False
    /// is always Blender itself, also when that build is configured.
    pub standalone: bool,
    pub frames: Vec<i32>,
    pub res: [u32; 2],
    pub spp: u32,
    /// MP4 when `video`, else a PNG path (`#` replaced by the frame number for sequences).
    pub out: PathBuf,
    pub video: bool,
    /// Also return a small JPEG of the first frame ([`crate::preview`]).
    pub inline: bool,
    /// With `video`: also keep these frames as PNGs (frame, path) from the same pass.
    pub stills: Vec<(i32, PathBuf)>,
    /// Blender's passes of these layers, as an EXR beside every PNG ([`crate::layerfile`]).
    pub layers: Vec<String>,
}

/// What a Blender render reports besides its files.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BridgeDone {
    /// One short line: backend, why it was picked, apply / per-frame times (empty for the stub).
    pub note: String,
    /// Inline JPEG of the first frame when asked.
    pub jpeg: Option<Vec<u8>>,
}

/// The `bpy` bridge: warm headless Blender.
pub trait BlenderBridge {
    /// Backend name (`kiln-bridge`, `stub`, `none`).
    fn backend(&self) -> String;
    /// Render in Blender.
    fn render(
        &mut self,
        scene: &Scene,
        dir: &Path,
        req: &BlenderReq,
        progress: &mut dyn FnMut(usize),
    ) -> Result<BridgeDone, BackendError>;
    /// Run a `bpy` snippet on the scene; returns its output.
    fn run(&mut self, scene: &Scene, dir: &Path, code: &str) -> Result<String, BackendError>;
}

/// Factories, called on the worker threads. This one again for the next job when it fails (a full card).
pub type RenderFactory = Box<dyn FnMut() -> Result<Box<dyn RenderBackend>, BackendError> + Send>;
/// See [`RenderFactory`].
pub type BridgeFactory = Box<dyn FnOnce() -> Result<Box<dyn BlenderBridge>, BackendError> + Send>;

/// Deterministic stand-in renderer for tests: a vertical grey ramp, `ms` sleep per frame.
#[derive(Debug, Default)]
pub struct StubRender {
    pub ms: u64,
    pub synced: u64,
}

impl RenderBackend for StubRender {
    fn backend(&self) -> String {
        "stub".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "stub".into()
    }
    fn sync(&mut self, scene: &Scene, _: &Path) -> Result<(), BackendError> {
        self.synced = scene.rev;
        Ok(())
    }
    fn frame(&mut self, _frame: i32, req: &FrameReq) -> Result<Image, BackendError> {
        std::thread::sleep(std::time::Duration::from_millis(self.ms));
        Ok(ramp(req.w, req.h))
    }
    fn video(
        &mut self,
        frames: &[i32],
        _fps: f32,
        req: &dyn Fn(i32) -> FrameReq,
        out: &Path,
        each: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        between: &mut Between,
    ) -> Result<(), BackendError> {
        for f in frames {
            let img = self.frame(*f, &req(*f))?;
            each(*f, &img)?;
            match between(self) {
                Err(e) if e.code == CUT => break,
                r => r?,
            };
        }
        std::fs::write(out, b"stub video\n").map_err(|e| io_err(out, e))
    }
}

/// A vertical ramp, black at the top to white at the bottom.
///
/// ```
/// let i = kiln_mcp::backend::ramp(4, 2);
/// assert_eq!((i.rgba[0], i.rgba[4 * 4]), (0, 255));
/// ```
pub fn ramp(w: u32, h: u32) -> Image {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let v = if h > 1 {
            (y * 255 / (h - 1)) as u8
        } else {
            128
        };
        for _ in 0..w {
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
    }
    Image { w, h, rgba }
}

/// Renderer placeholder when none is built or available: every call fails with the reason.
#[derive(Debug)]
pub struct NoRender(pub BackendError);

impl RenderBackend for NoRender {
    fn backend(&self) -> String {
        "none".into()
    }
    fn engine(&self, _: NativeMode) -> String {
        "none".into()
    }
    fn sync(&mut self, _: &Scene, _: &Path) -> Result<(), BackendError> {
        Err(self.0.clone())
    }
    fn frame(&mut self, _: i32, _: &FrameReq) -> Result<Image, BackendError> {
        Err(self.0.clone())
    }
    fn video(
        &mut self,
        _: &[i32],
        _: f32,
        _: &dyn Fn(i32) -> FrameReq,
        _: &Path,
        _: &mut dyn FnMut(i32, &Image) -> Result<(), BackendError>,
        _: &mut Between,
    ) -> Result<(), BackendError> {
        Err(self.0.clone())
    }
}

/// Bridge stand-in for tests: writes placeholder outputs, echoes code.
#[derive(Debug, Default)]
pub struct StubBridge {
    pub ms: u64,
}

impl BlenderBridge for StubBridge {
    fn backend(&self) -> String {
        "stub".into()
    }
    fn render(
        &mut self,
        _scene: &Scene,
        _dir: &Path,
        req: &BlenderReq,
        progress: &mut dyn FnMut(usize),
    ) -> Result<BridgeDone, BackendError> {
        for i in 0..req.frames.len() {
            std::thread::sleep(std::time::Duration::from_millis(self.ms));
            progress(i + 1);
        }
        if req.video {
            std::fs::write(&req.out, b"stub video\n").map_err(|e| io_err(&req.out, e))?;
            for (_, p) in &req.stills {
                write_file(p, &png_stored(&ramp(8, 8)))?;
            }
        } else {
            for f in &req.frames {
                let p = frame_path(&req.out, *f, req.frames.len() > 1);
                std::fs::write(&p, png_stored(&ramp(8, 8))).map_err(|e| io_err(&p, e))?;
            }
        }
        let jpeg = if req.inline {
            crate::preview::jpeg(&ramp(req.res[0], req.res[1])).ok()
        } else {
            None
        };
        Ok(BridgeDone {
            note: String::new(),
            jpeg,
        })
    }
    fn run(&mut self, scene: &Scene, _dir: &Path, code: &str) -> Result<String, BackendError> {
        Ok(format!(
            "stub bpy: scene {} rev {}, {} lines of code",
            scene.name,
            scene.rev,
            code.lines().count()
        ))
    }
}

/// Bridge placeholder for builds without the `bridge` feature.
#[derive(Debug)]
pub struct NoBridge;

fn no_bridge() -> BackendError {
    BackendError::new(
        "E_NO_BLENDER",
        "Blender bridge not available in this build",
        "use mode=fast or mode=pt, or rebuild kiln-mcp with --features bridge",
    )
}

impl BlenderBridge for NoBridge {
    fn backend(&self) -> String {
        "none".into()
    }
    fn render(
        &mut self,
        _: &Scene,
        _: &Path,
        _: &BlenderReq,
        _: &mut dyn FnMut(usize),
    ) -> Result<BridgeDone, BackendError> {
        Err(no_bridge())
    }
    fn run(&mut self, _: &Scene, _: &Path, _: &str) -> Result<String, BackendError> {
        Err(no_bridge())
    }
}

/// `out` with `#` (or `####`) replaced by the frame number, or `_<frame>` before the extension
/// for multi-frame sequences without a `#`.
///
/// ```
/// use std::path::Path;
/// assert_eq!(kiln_mcp::backend::frame_path(Path::new("r/f_####.png"), 7, true), Path::new("r/f_0007.png"));
/// assert_eq!(kiln_mcp::backend::frame_path(Path::new("r/a.png"), 7, true), Path::new("r/a_0007.png"));
/// assert_eq!(kiln_mcp::backend::frame_path(Path::new("r/a.png"), 7, false), Path::new("r/a.png"));
/// ```
pub fn frame_path(out: &Path, frame: i32, many: bool) -> PathBuf {
    let s = out.to_string_lossy();
    if let Some(i) = s.find('#') {
        let n = s[i..].chars().take_while(|c| *c == '#').count();
        return PathBuf::from(format!("{}{:0n$}{}", &s[..i], frame, &s[i + n..]));
    }
    if !many {
        return out.to_path_buf();
    }
    let stem = out
        .file_stem()
        .map(|x| x.to_string_lossy())
        .unwrap_or_default();
    let ext = out
        .extension()
        .map(|x| x.to_string_lossy())
        .unwrap_or_default();
    out.with_file_name(format!("{stem}_{frame:04}.{ext}"))
}

/// May a render write `path`? Only a `.png` (a picture) or an `.mp4` (`film`), and never over a file that is
/// neither picture nor film by its first bytes, whatever its name or the link to it says: a scene stays whole.
///
/// ```
/// let d = std::env::temp_dir().join(format!("kiln-out-{}", std::process::id()));
/// std::fs::create_dir_all(&d).unwrap();
/// let may = |f: &str, film| kiln_mcp::backend::may_write(&d.join(f), film);
/// assert!(may("new.png", false).is_ok() && may("new.MP4", true).is_ok());
/// assert!(may("s.kiln", false).is_err() && may("new.png", true).is_err());
/// std::fs::write(d.join("text.png"), "kiln 1\n").unwrap();
/// assert_eq!(may("text.png", false).unwrap_err().code, "E_KEEP");
/// std::fs::remove_dir_all(d).unwrap();
/// ```
pub fn may_write(path: &Path, film: bool) -> Result<(), BackendError> {
    use std::io::Read;
    let name = path.display();
    let end = if film { "mp4" } else { "png" };
    let what = if film { "a film is" } else { "a picture is" };
    let has = path.extension().map(|x| x.to_string_lossy().to_lowercase());
    if has.as_deref() != Some(end) {
        let to = path.with_extension(end);
        let to = to.file_name().unwrap_or_default().to_string_lossy();
        return Err(BackendError::new(
            "E_ARG",
            format!("out={name}: {what} written as .{end} only"),
            format!("out={to}"),
        ));
    }
    let Ok(at) = std::fs::metadata(path) else {
        return Ok(()); // nothing there
    };
    let mut head = vec![];
    if at.is_file() {
        let mut f = std::fs::File::open(path).map_err(|e| io_err(path, e))?;
        f.by_ref()
            .take(12)
            .read_to_end(&mut head)
            .map_err(|e| io_err(path, e))?;
    }
    let starts = |m: &[&[u8]]| m.iter().any(|m| head.starts_with(m));
    let picture = starts(&[
        b"\x89PNG",
        b"\xff\xd8\xff",
        b"GIF8",
        b"RIFF",
        b"II*\0",
        b"MM\0*",
        b"BM",
        b"v/1\x01",
    ]);
    let movie = head.get(4..8) == Some(b"ftyp") || starts(&[b"\x1a\x45\xdf\xa3", b"stub video"]);
    if at.is_file() && (head.is_empty() || picture || movie) {
        return Ok(());
    }
    let is = if at.is_file() {
        "a file that is no picture or film"
    } else {
        "a folder"
    };
    Err(BackendError::new(
        "E_KEEP",
        format!("out={name} is {is}: nothing written"),
        format!("another name, e.g. out=renders/new.{end}"),
    ))
}

/// Write `data` to `p`, creating its directory.
pub(crate) fn write_file(p: &Path, data: &[u8]) -> Result<(), BackendError> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| io_err(d, e))?;
    }
    std::fs::write(p, data).map_err(|e| io_err(p, e))
}

/// Deflate-compressed PNG of an RGBA8 image (`png` crate, fast compression); falls back to
/// [`png_stored`].
///
/// ```
/// let i = kiln_mcp::backend::ramp(64, 64);
/// let p = kiln_mcp::backend::png_bytes(&i);
/// assert!(p.len() < kiln_mcp::backend::png_stored(&i).len());
/// assert_eq!(kiln_mcp::preview::decode_png(&p).unwrap().rgba, i.rgba);
/// ```
pub fn png_bytes(img: &Image) -> Vec<u8> {
    let mut out = vec![];
    let ok = (|| {
        let mut e = png::Encoder::new(&mut out, img.w, img.h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.set_compression(png::Compression::Fast);
        let mut w = e.write_header().ok()?;
        w.write_image_data(&img.rgba).ok()?;
        w.finish().ok()
    })();
    match ok {
        Some(()) => out,
        None => png_stored(img),
    }
}

pub(crate) fn io_err(p: &Path, e: std::io::Error) -> BackendError {
    BackendError::new(
        "E_IO",
        format!("{}: {e}", p.display()),
        "check the out path",
    )
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (n, t) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB88320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *t = c;
    }
    let mut c = 0xFFFF_FFFFu32;
    for b in data {
        c = table[((c ^ *b as u32) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

/// Uncompressed (stored-deflate) PNG of an RGBA8 image: no dependency, any viewer reads it.
///
/// ```
/// let p = kiln_mcp::backend::png_stored(&kiln_mcp::backend::ramp(3, 2));
/// assert_eq!(&p[1..4], b"PNG");
/// ```
pub fn png_stored(img: &Image) -> Vec<u8> {
    let mut raw = Vec::with_capacity((img.w * 4 + 1) as usize * img.h as usize);
    for y in 0..img.h as usize {
        raw.push(0);
        let row = img.w as usize * 4;
        raw.extend_from_slice(&img.rgba[y * row..(y + 1) * row]);
    }
    let mut z = vec![0x78, 0x01];
    let mut chunks = raw.chunks(65535).peekable();
    if chunks.peek().is_none() {
        z.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    while let Some(c) = chunks.next() {
        z.push(if chunks.peek().is_none() { 1 } else { 0 });
        let n = c.len() as u16;
        z.extend_from_slice(&n.to_le_bytes());
        z.extend_from_slice(&(!n).to_le_bytes());
        z.extend_from_slice(c);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for x in &raw {
        a = (a + *x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |ty: &[u8], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = ty.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc32(&c).to_be_bytes());
    };
    let mut ihdr = vec![];
    ihdr.extend_from_slice(&img.w.to_be_bytes());
    ihdr.extend_from_slice(&img.h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}
