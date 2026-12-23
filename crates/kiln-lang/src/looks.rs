//! Look presets as scene lines. kiln-mcp's `render look=<name>` applies them; the lines only fill in what the scene
//! leaves at its defaults, so earlier choices stay.

use kiln_ir::Scene;

/// Prefix of the comp nodes the cinematic look adds.
pub const CINE: &str = "cine_";

/// `look=cinematic`: soft bloom, a grade (warm lights, cool shadows), a slight colour fringe at the frame's edge, a light
/// vignette and fine grain, ahead of the AgX view. A scene with animation also gets a 180 degree shutter (motion blur).
///
/// A scene with `comp` lines of its own keeps its graph as it is, and a `bloom` line keeps its values. Depth of field is
/// the camera's: `cam Cam focus=<obj>` switches it on, whatever the look.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\n").unwrap();
/// let l = kiln_lang::looks::cinematic(&s);
/// assert_eq!(l[0], "bloom threshold=1 smooth=0.5 strength=0.2 size=0.6");
/// assert_eq!(l.len(), 5);
/// let s = kiln_lang::parse(&format!("kiln 1\nscene s\n{}\n", l.join("\n"))).unwrap();
/// assert!(kiln_lang::looks::cinematic(&s).is_empty(), "applied once");
/// let s = kiln_lang::parse("kiln 1\nscene s\nbloom strength=1\n").unwrap();
/// assert_eq!(kiln_lang::looks::cinematic(&s).len(), 4);
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh c cube\nobj A mesh=c\nclip go\ntrack go A.pos linear 0:0,0,0 9:1,0,0\n");
/// assert_eq!(kiln_lang::looks::cinematic(&s.unwrap())[0], "render shutter=0.5");
/// ```
pub fn cinematic(s: &Scene) -> Vec<String> {
    let mut out = vec![];
    // Volumetric haze joins here once the renderer has it.
    if s.shutter() == 0.0 && !s.render.shutter_set && !s.clips.is_empty() {
        out.push("render shutter=0.5".into());
    }
    if !s.render.comp.is_empty() {
        return out;
    }
    if s.render.bloom.is_none() {
        out.push("bloom threshold=1 smooth=0.5 strength=0.2 size=0.6".into());
    }
    out.push(format!(
        "comp {CINE}grade color_balance mode=cdl slope_color=1.05,1,0.95 power_color=1.04,1,0.97"
    ));
    out.push(format!("comp {CINE}edge lens dispersion=0.008"));
    out.push(format!("comp {CINE}vignette vignette amount=0.25"));
    out.push(format!("comp {CINE}grain grain amount=0.12"));
    out
}
