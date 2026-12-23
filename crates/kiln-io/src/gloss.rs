//! A guess at the gloss of an imported model whose file says nothing about it.
//!
//! Many downloaded models have a colour picture and nothing else: roughness and metal are the format's (1 and 1) or the
//! exporter's defaults, so skin, boots and buckles shine alike. The names of materials and things usually say what
//! they are made of. The guess is written into the scene as ordinary `rough=` and `metal=`, to be changed like any other.
use kiln_ir::{ObjKind, Scene, TexSlot};

/// Words, metal, roughness, unevenness. The first row with a word of the name wins.
const TABLE: &[(&[&str], f32, f32, f32)] = &[
    (&["rust", "rusty", "rusted", "corroded"], 0.0, 0.85, 0.4),
    (&["chrome", "mirror"], 1.0, 0.05, 0.0),
    (&["gold", "golden", "brass", "copper", "bronze", "silver"], 1.0, 0.25, 0.3),
    (&["metal", "steel", "iron", "aluminium", "aluminum", "alloy", "titanium", "tin", "zipper", "buckle", "rivet", "screw", "bolt", "blade"], 1.0, 0.35, 0.3),
    (&["glass", "window", "windshield", "lens", "crystal", "ice"], 0.0, 0.04, 0.0),
    (&["cornea", "eye", "eyes", "eyeball", "iris", "pupil"], 0.0, 0.06, 0.0),
    (&["tooth", "teeth", "tongue", "lip", "lips", "gum", "gums"], 0.0, 0.25, 0.2),
    (&["skin", "face", "body", "head", "arm", "arms", "hand", "hands", "leg", "legs"], 0.0, 0.48, 0.3),
    (&["hair", "fur", "beard", "brow", "brows", "eyelash", "lashes", "feather", "feathers"], 0.0, 0.45, 0.0),
    (&["rubber", "tire", "tyre", "tires", "tyres", "sole"], 0.0, 0.75, 0.3),
    (&["leather", "boot", "boots", "shoe", "shoes", "belt", "saddle"], 0.0, 0.5, 0.4),
    (&["carpaint", "varnish", "lacquer", "enamel", "gloss", "glossy"], 0.0, 0.15, 0.1),
    (&["cloth", "fabric", "cotton", "wool", "denim", "jeans", "shirt", "pants", "dress", "sock", "socks", "carpet", "rug", "curtain", "towel", "velvet", "canvas", "felt", "linen"], 0.0, 0.9, 0.0),
    (&["water", "wet"], 0.0, 0.05, 0.0),
    (&["ceramic", "porcelain", "tile", "tiles", "marble", "granite"], 0.0, 0.2, 0.2),
    (&["bark", "stone", "rock", "rocks", "concrete", "cement", "brick", "bricks", "plaster", "asphalt", "ground", "dirt", "soil", "sand", "mud", "gravel", "clay", "chalk"], 0.0, 0.9, 0.2),
    (&["wood", "wooden", "oak", "pine", "plank", "planks", "timber", "bamboo"], 0.0, 0.55, 0.4),
    (&["leaf", "leaves", "foliage", "grass", "plant", "petal"], 0.0, 0.5, 0.2),
    (&["paper", "cardboard", "book"], 0.0, 0.8, 0.0),
    (&["plastic", "vinyl", "acrylic"], 0.0, 0.4, 0.2),
];

/// The words of a name: `LeatherBoots_01.001` is `leather boots`.
fn words(name: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut low = false;
    for c in name.chars() {
        if !c.is_alphabetic() || (c.is_uppercase() && low) {
            out.push(String::new());
        }
        low = c.is_lowercase();
        if c.is_alphabetic() {
            out.last_mut().expect("word").extend(c.to_lowercase());
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn row(name: &str) -> Option<(f32, f32, f32)> {
    let w = words(name);
    TABLE.iter().find(|r| w.iter().any(|w| r.0.contains(&w.as_str()))).map(|r| (r.1, r.2, r.3))
}

/// [`guess`] for an import, unless Kiln wrote the file.
pub fn after_import(i: &mut crate::import::Imported) -> Option<String> {
    if i.own { None } else { guess(&mut i.scene) }
}

/// Give materials without gloss a likely one, by their name or that of the things that wear them; what was changed, as
/// a line for the reply. Materials with a roughness picture, a graph, glass, or numbers somebody chose stay.
///
/// ```
/// let mut s = kiln_lang::parse("kiln 1\nscene s\nmat Boot_Leather metal=1 rough=1\nmat Mat.003 metal=1 rough=1\nmat Mine rough=0.3\n").unwrap();
/// let t = kiln_io::gloss::guess(&mut s).unwrap();
/// assert_eq!(t, "gloss guessed, the file has none: Boot_Leather rough=0.5, Mat.003 rough=0.6");
/// assert_eq!((s.materials[0].metal, s.materials[0].rough, s.materials[2].rough), (0.0, 0.5, 0.3));
/// assert!(kiln_io::gloss::guess(&mut s).is_none());
/// ```
pub fn guess(s: &mut Scene) -> Option<String> {
    let mut said = vec![];
    for i in 0..s.materials.len() {
        let m = &s.materials[i];
        // glTF without numbers; exporters that write a metal of 0 and leave the rest; Blender's untouched material
        let bare = m.metal == 1.0 && m.rough == 1.0;
        let unset = bare || (m.metal == 0.0 && (m.rough == 1.0 || m.rough == 0.5));
        let own = m.graph.is_some() || m.unlit || m.toon.is_some() || m.volume.is_some() || m.transmission > 0.0 || m.tex.iter().any(|t| t.slot == TexSlot::Mr);
        if !unset || own {
            continue;
        }
        let of_things = || {
            s.objects.iter().filter(|o| s.obj_mats(o).contains(&m.id)).find_map(|o| {
                let mesh = match &o.kind {
                    ObjKind::Mesh(mi) => s.mesh(mi.mesh).map(|m| m.name.as_str()),
                    _ => None,
                };
                row(&o.name).or_else(|| mesh.and_then(row))
            })
        };
        let Some((metal, rough, vary)) = row(&m.name).or_else(of_things).or(bare.then_some((0.0, 0.6, 0.3))) else { continue };
        if (metal, rough) == (m.metal, m.rough) {
            continue;
        }
        let m = &mut s.materials[i];
        (m.metal, m.rough) = (metal, rough);
        if m.vary == 0.0 {
            m.vary = vary;
        }
        said.push(format!("{}{} rough={rough}", m.name, if metal > 0.0 { " metal=1" } else { "" }));
    }
    let n = said.len();
    if n == 0 {
        return None;
    }
    said.truncate(4);
    let more = if n > 4 { format!(" and {} more", n - 4) } else { String::new() };
    Some(format!("gloss guessed, the file has none: {}{more}", said.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_say_what_a_thing_is_made_of() {
        assert_eq!(words("LeatherBoots_01.001"), ["leather", "boots"]);
        assert_eq!(words("MAT_steel-Door"), ["mat", "steel", "door"]);
        assert_eq!((row("RustyMetal").unwrap().0, row("Rim_Chrome").unwrap().1), (0.0, 0.05));
        // whole words only: no ice in Office, no tin in Testing
        assert!(row("Office").is_none() && row("Testing").is_none());
        let t = "kiln 1\nscene s\nmat A metal=1 rough=1\nmat B metal=0 rough=0.5\nmat C metal=0 rough=0.5\nmesh c cube mat=A\nmesh d cube mat=B\nobj Tyre mesh=c\nobj Thing mesh=d\n";
        let mut s = kiln_lang::parse(t).unwrap();
        // by the object that wears it; a grey default without a hint stays
        assert_eq!(guess(&mut s).unwrap(), "gloss guessed, the file has none: A rough=0.75");
        assert_eq!((s.materials[1].rough, s.materials[1].vary), (0.5, 0.0));
    }
}
