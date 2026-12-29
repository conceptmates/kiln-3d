//! What people who know Blender or three.js write first, and the Kiln way. A long list of valid words does not lead there:
//! `fog` is a key of the world, a shape needs a mesh and an obj.

/// (statement, words, hint); the statement is empty for a word at the start of a line.
const GUESSES: &[(&str, &[&str], &str)] = &[
    ("", &["fog", "mist", "haze"], "fog belongs to the world: world fog=0.05"),
    ("", &["background", "sky", "environment", "hdri", "ambient"], "world color=0.5,0.6,0.8 strength=0.6"),
    ("", &["text", "title", "caption"], "a title: strip Title text=\"Hello\" frames=1..48 ch=2"),
    ("", &["music", "audio", "song"], "sound Song file=\"song.wav\" frames=1..96"),
    ("", &["animate", "animation", "anim", "keyframe"], "clip Go, then track Go Ball.pos linear 1:0,0,0 24:1,0,0"),
    ("", &["group", "empty", "node"], "an obj without mesh=: obj Group pos=0,0,0, then parent=Group on the others"),
    ("", &["glass", "metal"], "a material: mat Glass transmission=1 rough=0"),
    ("", &["ocean", "sea", "lake", "river", "surf"], "water Sea wind=8 makes a sea, wave Sea height=5 a breaking wave on it; water in a glass: liquid Drink in=Glass fill=0.7"),
    ("", &["import_model", "model", "load"], "import \"model.glb\" at=0,0,0 (in an edit)"),
    ("", &["effect", "effects", "postprocess", "grain", "vignette"], "comp film grain amount=0.1"),
    ("cam", &["lookat", "look_at", "target", "aim", "look"], "move Cam look of=Ball keeps it on a thing; in an edit look_at=Ball or x,y,z sets rot= once"),
    ("light", &["lookat", "look_at", "target", "aim", "look"], "con Lamp track_to target=Ball track=-z up=y; in an edit aim=Ball or x,y,z sets rot= once"),
    ("cam", &["dof", "aperture", "f_stop", "bokeh"], "fstop=2.8 focus_obj=Ball"),
    ("light", &["intensity", "brightness", "watts", "lumens"], "power= in W (an area lamp 3 m away: 300), for a sun strength=3"),
    ("track", &["lookat", "look_at", "target", "aim", "look", "to", "of"], "to look at a thing: move Cam look of=Ball for a camera, con Lamp track_to target=Ball track=-z up=y for a lamp, without track= and up= a thing turns its +y side"),
    ("world", &["sun", "time", "place", "date"], "worked out by an edit, not in a file: there `world time=golden` writes light Sun and world sky=true"),
    ("mesh", &["height", "length"], "h="),
    ("mesh", &["width"], "w="),
    ("mesh", &["scale", "rot", "position", "location"], "the place, turn and scale belong to the obj line"),
    ("obj", &["r", "radius", "size", "w", "h", "width", "height"], "the size belongs to its mesh line, or scale= here"),
    ("obj", &["color", "colour", "base", "rough", "metal"], "a material: mat Red base=0.6,0.05,0.03, then mat=Red"),
    ("render", &["quality", "noise_threshold", "adaptive", "adaptive_sampling", "preset", "auto"], "spp= is the number of samples; a pt film without it finds its own"),
    ("timeline", &["duration", "length", "seconds", "end"], "frames=1..96 at fps=24 is 4 s"),
];

/// The Kiln way for a word that is no statement (`kw` empty) or no key of `kw`.
pub(crate) fn guess(kw: &str, word: &str) -> Option<&'static str> {
    let w = word.to_lowercase();
    let g = GUESSES
        .iter()
        .find(|g| g.0 == kw && g.1.contains(&w.as_str()))?;
    Some(g.2)
}
