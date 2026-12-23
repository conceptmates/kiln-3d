//! Which native renderer a scene gets, with how many samples and which denoiser: one answer for `render` of a scene
//! and for the same scene as a strip of a video edit.
use crate::backend::{FrameReq, NativeMode};
use kiln_ir::{Denoise, Engine, Mode, Scene};

/// What the call says; the scene decides the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ask {
    pub mode: Option<NativeMode>,
    pub spp: Option<u32>,
    pub denoise: Option<Denoise>,
    /// A quick look at work in progress: fast, one sample.
    pub draft: bool,
}

/// The mode a scene's `render mode=` asks for (`None`: Blender, or nothing said), and why a pt scene goes fast all the
/// same: pt has no use for its look, or it is a `small` still.
///
/// ```
/// use kiln_mcp::{backend::NativeMode, route::own_mode};
/// let s = |t: &str| kiln_lang::parse(&format!("kiln 1\nscene s\n{t}\n")).unwrap();
/// assert_eq!(own_mode(&s("render mode=pt"), false), Some((NativeMode::Pt, None)));
/// assert_eq!(own_mode(&s("render mode=pt\nextra look \"toon\""), false).unwrap().0, NativeMode::Fast);
/// assert_eq!(own_mode(&s(""), false), None);
/// ```
pub fn own_mode(s: &Scene, small: bool) -> Option<(NativeMode, Option<String>)> {
    match s.render.mode {
        Mode::Fast => Some((NativeMode::Fast, None)),
        Mode::Blender => None,
        Mode::Pt => {
            let why = crate::look::fast_look(s)
                .map(|w| format!("{w}; mode=pt forces pt"))
                .or(small.then(|| "small still; full size renders pt".to_string()));
            let m = if why.is_some() { NativeMode::Fast } else { NativeMode::Pt };
            Some((m, why))
        }
    }
}

/// The request for `s` at `size`. A scene that names no native mode goes by its engine: Cycles pt, EEVEE fast.
///
/// ```
/// use kiln_mcp::{backend::NativeMode::*, route::{native, Ask}};
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender mode=pt spp=200 denoise=kiln\n").unwrap();
/// let r = native(&s, &Ask::default(), [64, 32]);
/// assert_eq!((r.mode, r.spp, r.denoise), (Pt, 200, kiln_ir::Denoise::Kiln));
/// let r = native(&s, &Ask { mode: Some(Fast), ..Default::default() }, [64, 32]); // the call wins
/// assert_eq!((r.mode, r.spp), (Fast, kiln_mcp::tools::FAST_FINAL_SPP));
/// let r = native(&s, &Ask { draft: true, ..Default::default() }, [64, 32]);
/// assert_eq!((r.mode, r.spp), (Fast, 1));
/// ```
pub fn native(s: &Scene, ask: &Ask, [w, h]: [u32; 2]) -> FrameReq {
    let mode = ask.mode.unwrap_or_else(|| match own_mode(s, false) {
        _ if ask.draft => NativeMode::Fast,
        Some((m, _)) => m,
        None if s.render.engine == Engine::Cycles => NativeMode::Pt,
        None => NativeMode::Fast,
    });
    let spp = ask.spp.unwrap_or(match mode {
        NativeMode::Pt => s.render.spp,
        NativeMode::Fast if ask.draft => 1,
        NativeMode::Fast => crate::tools::FAST_FINAL_SPP,
    });
    FrameReq {
        mode,
        w,
        h,
        spp: spp.max(1),
        denoise: ask.denoise.unwrap_or(s.render.denoise),
    }
}
