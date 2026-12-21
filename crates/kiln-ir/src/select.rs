//! Selectors shared by `.kiln` and the MCP surface.
//!
//! ```text
//! selector := alt ("," alt)*            union
//! alt      := term+                     intersection
//! term     := "!"? ( glob                name glob: Wheel*, "Front Door"
//!                  | key "=" glob        type= tag= mat= mesh= parent= under= id=
//!                  | "children of" glob  = parent=
//!                  | "descendants of" glob )  = under=
//! ```
//! `type=` takes an object type (`obj empty mesh light sun point spot area cam`) or another entity
//! kind (`mat ramp meshdata skin clip shot lineart`). Without one, terms select objects.
use crate::scene::*;
use crate::tx::Issue;
use std::collections::{HashMap, HashSet};

/// `*` and `?` glob match (case sensitive).
///
/// ```
/// assert!(kiln_ir::glob("Wheel*", "Wheel_FL"));
/// assert!(!kiln_ir::glob("W?eel", "Wheel_FL"));
/// ```
pub fn glob(pat: &str, s: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pat.chars().collect(), s.chars().collect());
    let (mut i, mut j, mut star, mut mark) = (0, 0, None, 0);
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some(i);
            mark = j;
            i += 1;
        } else if let Some(st) = star {
            i = st + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    p[i..].iter().all(|&c| c == '*')
}

#[derive(Clone, Debug, PartialEq)]
enum Filter {
    Name(String),
    Type(String),
    Tag(String),
    Mat(String),
    Mesh(String),
    Parent(String),
    Under(String),
    Id(u64),
}

/// A parsed selector.
#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    alts: Vec<Vec<(bool, Filter)>>,
}

const OBJ_TYPES: [&str; 9] = [
    "obj", "empty", "mesh", "light", "sun", "point", "spot", "area", "cam",
];
const ENT_TYPES: [(&str, Kind); 8] = [
    ("tex", Kind::Texture),
    ("mat", Kind::Material),
    ("ramp", Kind::Ramp),
    ("meshdata", Kind::Mesh),
    ("skin", Kind::Skin),
    ("clip", Kind::Clip),
    ("shot", Kind::Shot),
    ("lineart", Kind::LineArt),
];

fn words(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut q) = (vec![], String::new(), false);
    for c in s.chars() {
        match c {
            '"' => q = !q,
            c if c.is_whitespace() && !q => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

impl Selector {
    /// Parse a selector.
    ///
    /// ```
    /// let s = kiln_ir::Selector::parse("type=light !tag=fill, children of Rig").unwrap();
    /// assert!(kiln_ir::Selector::parse("colour=red").is_err());
    /// # let _ = s;
    /// ```
    pub fn parse(src: &str) -> Result<Selector, Issue> {
        let mut alts = vec![];
        for alt in split_top(src) {
            let w = words(&alt);
            let mut terms = vec![];
            let mut i = 0;
            while i < w.len() {
                let (neg, t) = match w[i].strip_prefix('!') {
                    Some(r) => (true, r.to_string()),
                    None => (false, w[i].clone()),
                };
                let rel = |k: &str| -> Result<String, Issue> {
                    match (w.get(i + 1).map(String::as_str), w.get(i + 2)) {
                        (Some("of"), Some(g)) => Ok(g.clone()),
                        _ => Err(Issue::new(
                            format!("'{k}' needs 'of <name>'"),
                            format!("write `{k} of Car`"),
                        )),
                    }
                };
                let f = if t == "children" || t == "descendants" {
                    let g = rel(&t)?;
                    i += 2;
                    if t == "children" {
                        Filter::Parent(g)
                    } else {
                        Filter::Under(g)
                    }
                } else if let Some((k, v)) = t.split_once('=') {
                    let v = v.trim_matches('"').to_string();
                    match k {
                        "name" => Filter::Name(v),
                        "type" => {
                            if !OBJ_TYPES.contains(&v.as_str())
                                && !ENT_TYPES.iter().any(|e| e.0 == v)
                                && v != "camera"
                            {
                                return Err(Issue::new(
                                    format!("unknown type '{v}'"),
                                    "use obj empty mesh light sun point spot area cam mat ramp meshdata skin clip shot lineart",
                                ));
                            }
                            Filter::Type(if v == "camera" { "cam".into() } else { v })
                        }
                        "tag" => Filter::Tag(v),
                        "mat" | "material" => Filter::Mat(v),
                        "mesh" => Filter::Mesh(v),
                        "parent" => Filter::Parent(v),
                        "under" => Filter::Under(v),
                        "id" => Filter::Id(
                            v.trim_start_matches('#')
                                .parse()
                                .map_err(|_| Issue::new(format!("bad id '{v}'"), "id=12"))?,
                        ),
                        _ => {
                            return Err(Issue::new(
                                format!("unknown selector key '{k}'"),
                                "keys: name type tag mat mesh parent under id; or `children of X`",
                            ))
                        }
                    }
                } else {
                    Filter::Name(t)
                };
                terms.push((neg, f));
                i += 1;
            }
            if terms.is_empty() {
                return Err(Issue::new(
                    "empty selector",
                    "e.g. `Wheel*` or `type=light`",
                ));
            }
            alts.push(terms);
        }
        if alts.is_empty() {
            return Err(Issue::new(
                "empty selector",
                "e.g. `Wheel*` or `type=light`",
            ));
        }
        Ok(Selector { alts })
    }

    /// Matching ids, in scene order, without duplicates.
    ///
    /// ```
    /// use kiln_ir::*;
    /// let mut s = Scene::new("s");
    /// let a = s.add_object(Object::new(Id(0), "Wheel_FL"));
    /// s.add_object(Object::new(Id(0), "Door"));
    /// assert_eq!(Selector::parse("Wheel*").unwrap().eval(&s), vec![a]);
    /// ```
    pub fn eval(&self, s: &Scene) -> Vec<Id> {
        let byid: HashMap<Id, &Object> = s.objects.iter().map(|o| (o.id, o)).collect();
        let mut hit: HashSet<Id> = HashSet::new();
        for alt in &self.alts {
            let kind = alt.iter().find_map(|(neg, f)| match f {
                Filter::Type(t) if !neg => ENT_TYPES.iter().find(|e| e.0 == t).map(|e| e.1),
                _ => None,
            });
            match kind {
                Some(k) => {
                    for (id, name) in s.entities(k) {
                        let ok = alt.iter().all(|(neg, f)| {
                            let m = match f {
                                Filter::Name(g) => glob(g, name),
                                Filter::Id(n) => id.0 == *n,
                                Filter::Type(t) => ENT_TYPES.iter().any(|e| e.0 == t && e.1 == k),
                                _ => false,
                            };
                            m != *neg
                        });
                        if ok {
                            hit.insert(id);
                        }
                    }
                }
                None => {
                    for o in &s.objects {
                        if alt.iter().all(|(neg, f)| obj_match(s, &byid, o, f) != *neg) {
                            hit.insert(o.id);
                        }
                    }
                }
            }
        }
        let mut out = vec![];
        for k in Kind::ALL {
            out.extend(
                s.entities(k)
                    .map(|(id, _)| id)
                    .filter(|id| hit.contains(id)),
            );
        }
        out
    }
}

fn split_top(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut q) = (vec![], String::new(), false);
    for c in s.chars() {
        match c {
            '"' => {
                q = !q;
                cur.push(c)
            }
            ',' if !q => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out.into_iter().filter(|a| !a.trim().is_empty()).collect()
}

fn obj_match(s: &Scene, byid: &HashMap<Id, &Object>, o: &Object, f: &Filter) -> bool {
    match f {
        Filter::Name(g) => glob(g, &o.name),
        Filter::Id(n) => o.id.0 == *n,
        Filter::Tag(g) => o.tags.iter().any(|t| glob(g, t)),
        Filter::Type(t) => match (&o.kind, t.as_str()) {
            (_, "obj") => true,
            (ObjKind::Empty, "empty")
            | (ObjKind::Mesh(_), "mesh")
            | (ObjKind::Light(_), "light")
            | (ObjKind::Camera(_), "cam") => true,
            (ObjKind::Light(l), t) => matches!(
                (l.kind, t),
                (LightKind::Sun, "sun")
                    | (LightKind::Point, "point")
                    | (LightKind::Spot, "spot")
                    | (LightKind::Area, "area")
            ),
            _ => false,
        },
        Filter::Mesh(g) => match &o.kind {
            ObjKind::Mesh(mi) => s.mesh(mi.mesh).is_some_and(|m| glob(g, &m.name)),
            _ => false,
        },
        Filter::Mat(g) => s
            .obj_mats(o)
            .iter()
            .any(|id| s.material(*id).is_some_and(|mat| glob(g, &mat.name))),
        Filter::Parent(g) => o
            .parent
            .and_then(|p| byid.get(&p))
            .is_some_and(|p| glob(g, &p.name)),
        Filter::Under(g) => {
            let mut cur = o.parent;
            let mut n = 0;
            while let Some(p) = cur.and_then(|p| byid.get(&p)) {
                if glob(g, &p.name) {
                    return true;
                }
                cur = p.parent;
                n += 1;
                if n > byid.len() {
                    break;
                }
            }
            false
        }
    }
}

/// Parse and evaluate in one call.
///
/// ```
/// let s = kiln_ir::Scene::new("s");
/// assert!(kiln_ir::select(&s, "type=cam").unwrap().is_empty());
/// ```
pub fn select(scene: &Scene, selector: &str) -> Result<Vec<Id>, Issue> {
    Ok(Selector::parse(selector)?.eval(scene))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig() -> (Scene, Vec<Id>) {
        let mut s = Scene::new("s");
        let mut tx = s.begin();
        let glass = tx.add_material(Material::new(Id(0), "glass")).unwrap();
        let mesh = tx
            .add_mesh(Mesh {
                id: Id(0),
                name: "bottle".into(),
                src: MeshSrc::Prim(Prim::default_of("cylinder").unwrap()),
                mats: vec![glass],
                targets: vec![],
                extras: Extras::new(),
            })
            .unwrap();
        let car = tx.add_object(Object::new(Id(0), "Car")).unwrap();
        let mut w = Object::new(Id(0), "Wheel FL");
        w.parent = Some(car);
        w.tags = vec!["hero".into()];
        let w = tx.add_object(w).unwrap();
        let mut b = Object::new(Id(0), "Bolt");
        b.parent = Some(w);
        b.kind = ObjKind::Mesh(MeshInst {
            mesh,
            skin: None,
            morph: vec![],
            outline: None,
        });
        let b = tx.add_object(b).unwrap();
        let mut sun = Object::new(Id(0), "Sun");
        sun.kind = ObjKind::Light(Light::new(LightKind::Sun));
        let sun = tx.add_object(sun).unwrap();
        tx.commit().unwrap();
        (s, vec![glass, car, w, b, sun])
    }

    #[test]
    fn relations_and_types() {
        let (s, ids) = rig();
        let q = |x: &str| select(&s, x).unwrap();
        assert_eq!(q("children of Car"), vec![ids[2]]);
        assert_eq!(q("descendants of Car"), vec![ids[2], ids[3]]);
        assert_eq!(q("mat=gla*"), vec![ids[3]]);
        assert_eq!(q("type=sun, tag=hero"), vec![ids[2], ids[4]]);
        assert_eq!(q("\"Wheel FL\""), vec![ids[2]]);
        assert_eq!(q("type=mat"), vec![ids[0]]);
        assert_eq!(q("type=obj !type=light !under=Car"), vec![ids[1]]);
        assert!(select(&s, "children Car").is_err());
    }
}
