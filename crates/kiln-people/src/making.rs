//! The files and the lines of one person while they come together.
use crate::geo::V;
use crate::glb::{Glb, Piece};
use crate::rig::Rig;
use std::path::Path;

/// In the lines `%` stands for the name of the person, and `{top}` and such for a colour that is put in last, as is the folder of
/// the files ([`crate::person::lines`]).
pub struct Making<'a> {
    pub lines: String,
    glb: Glb,
    rig: &'a Rig,
    dir: &'a Path,
    stem: &'a str,
}

fn write(p: &Path, b: &[u8]) -> Result<(), String> {
    std::fs::write(p, b).map_err(|e| format!("{}: {e}", p.display()))
}

pub fn rgb(c: V) -> String {
    format!("{:.4},{:.4},{:.4}", c[0], c[1], c[2])
}

/// The light edge of a cloth: its own yarn, thin and lit from behind. White fuzz on a green pullover looks like satin.
pub fn fuzz(c: V) -> V {
    c.map(|c| c.max(0.0).sqrt())
}

impl<'a> Making<'a> {
    /// Files go to `dir` as `stem..`.
    pub fn new(rig: &'a Rig, dir: &'a Path, stem: &'a str) -> Making<'a> {
        let mut glb = Glb::default();
        glb.bones("bones", &rig.bones.iter().map(|b| (b.name.clone(), b.up, b.head)).collect::<Vec<_>>());
        Making { lines: rig.lines(), glb, rig, dir, stem }
    }

    /// Writes a file of this person and says what it is called.
    pub fn save(&self, end: &str, b: &[u8]) -> Result<String, String> {
        let name = format!("{}{end}", self.stem);
        write(&self.dir.join(&name), b)?;
        Ok(name)
    }

    /// A material and more words for it.
    pub fn mat(&mut self, name: &str, colour: V, rough: f32, more: &str) {
        self.mat_as(name, colour, &rgb(colour), rough, more);
    }

    fn mat_as(&mut self, name: &str, colour: V, says: &str, rough: f32, more: &str) {
        self.glb.material(name.trim_start_matches("%_"), colour, rough);
        self.lines += &format!("mat {name} base={says} rough={rough:.2}{}{more}\n", if more.is_empty() { "" } else { " " });
    }

    /// Cloth, leather or rubber: `says` stands in the scene for its colour, `{top}` for one that is put in last, with `{top fuzz}` for
    /// its light edge. The picture of its relief is shared by all people.
    #[allow(clippy::too_many_arguments)]
    pub fn cloth(&mut self, name: &str, colour: V, says: &str, rough: f32, sheen: f32, specular: &str, weave: &str) -> Result<(), String> {
        let file = format!("weave-{weave}.jpg");
        let to = self.dir.join(&file);
        if !to.exists() {
            crate::weave::save(weave, &to)?;
        }
        let edge = if says.starts_with('{') { says.replace('}', " fuzz}") } else { rgb(fuzz(colour)) };
        let sheen = if sheen > 0.0 { format!(" sheen={sheen} sheen_rough=0.5 sheen_color={edge}") } else { String::new() };
        self.mat_as(name, colour, says, rough, &format!("specular={specular}{sheen} normal_tex=\"{file}\""));
        Ok(())
    }

    /// An object of its own that goes with the bones: its pieces, bound to the joints of the model, and their materials.
    pub fn object(&mut self, name: &str, pieces: Vec<(Piece, &str)>) {
        let mut list: Vec<(Piece, usize)> = vec![];
        let mut mats = vec![];
        for (mut p, mat) in pieces {
            if p.f.is_empty() {
                continue;
            }
            p.bind.iter_mut().for_each(|b| *b = self.rig.bind(b));
            list.push((p, self.glb.material(mat.trim_start_matches("%_"), [0.5; 3], 0.5)));
            mats.push(mat);
        }
        self.glb.mesh(name, &list);
        self.lines += &format!("mesh %_{name} from \"{}.glb#mesh:{name}\" mat={}\nobj %_{name} mesh=%_{name} armature=% parent=%\n", self.stem, mats.join(","));
    }

    /// A mesh that lies in the file beside those that are drawn ([`Glb::aside`]); no line names it.
    pub fn aside(&mut self, name: &str, mut p: Piece, cut: &[V]) {
        p.bind.iter_mut().for_each(|b| *b = self.rig.bind(b));
        self.glb.aside(name, &p, cut);
    }

    /// Writes the meshes and gives the lines.
    pub fn finish(self) -> Result<String, String> {
        write(&self.dir.join(format!("{}.glb", self.stem)), &self.glb.finish())?;
        Ok(self.lines)
    }
}
