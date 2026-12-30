//! People: `add part=person name=Mia body=woman age=31 hair=bob,brown top=tee,navy at=x,y,z` (kiln-people, `docs/PEOPLE.md`).
//! A root with the bones, and on it skin, eyes, hair and clothes. The files go to `assets/parts/`, the words stay on the root,
//! so the same line with other words changes only those: Mia keeps her face, her place and her keys.
use crate::out::ToolError;
use crate::parts::Kv;
use crate::{project, text};
use kiln_ir::{Id, Object, Scene};
use kiln_parts::AddOpts;
use kiln_people::{get, person, words};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const FOLDER: &str = "assets/parts/";
/// Under this name the words of a person stand in the extras of their root.
const WORDS: &str = "person";

fn bad(m: impl Into<String>, hint: &str) -> ToolError {
    ToolError::new("E_PART", format!("person: {}", m.into()), hint)
}

/// The words `o` was made with, if it is the root of a person.
fn said(o: &Object) -> Option<Kv> {
    let m = o.extras.get(WORDS)?.as_object()?;
    Some(m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
}

/// Whether both are pieces of one person: hair, skin and clothes lie on each other as they were made.
pub fn one(s: &Scene, a: Id, b: Id) -> bool {
    let of = |i: Id| {
        let o = s.object(i)?;
        let p = s.object(o.parent?).filter(|p| p.extras.contains_key(WORDS))?;
        o.name.strip_prefix(&p.name)?.starts_with('_').then_some(p.id)
    };
    of(a).is_some_and(|p| of(b) == Some(p))
}

/// Colours that kiln-people has no word for, as `#rrggbb`.
fn dye(kv: &[(String, String)]) -> Kv {
    let one = |k: &str, w: &str| if words::known(k, w) { w.to_string() } else { crate::words::colour(w).unwrap_or_else(|| w.to_string()) };
    kv.iter().map(|(k, v)| (k.clone(), v.split(',').map(|w| one(k, w.trim())).collect::<Vec<_>>().join(","))).collect()
}

/// The lines of a person of these words.
fn lines(name: &str, dir: &Path, kv: &[(String, String)]) -> Result<Vec<String>, ToolError> {
    let ask = words::ask(name, kv).map_err(|m| bad(m, "inspect what=parts sel=person lists the words"))?;
    let t = person::lines(&ask, &dir.join(FOLDER), FOLDER, || get::model(&mut |l| eprintln!("{l}"))).map_err(|m| bad(m, "docs/PEOPLE.md: the body model"))?;
    Ok(t.replace('%', name).lines().map(str::to_string).collect())
}

/// `s` after the lines `old` have become the lines `new`. Only the words that differ are touched: what was changed by hand
/// since stays.
fn change(s: &Scene, old: &[String], new: &[String]) -> Result<Scene, ToolError> {
    let was: HashMap<String, &String> = old.iter().filter_map(|l| Some((project::about(l)?, l))).collect();
    let has: HashSet<String> = new.iter().filter_map(|l| project::about(l)).collect();
    // the keys a line loses, and what it says anew
    let (mut less, mut more) = (HashMap::new(), vec![]);
    for l in new {
        let a = project::about(l).unwrap_or_default();
        let (o, n) = (was.get(&a).map_or(vec![], |o| text::tokens(o)), text::tokens(l));
        let key = |t: &text::Tok| text::kv(&t.text).map(|k| k.0.to_string());
        less.insert(a, o.iter().filter_map(key).filter(|k| !n.iter().any(|t| key(t).as_ref() == Some(k))).collect::<Vec<_>>());
        if n.iter().any(|t| !o.iter().any(|x| x.text == t.text)) {
            let says = n.iter().filter(|t| key(t).is_none() || !o.iter().any(|x| x.text == t.text));
            more.push(says.map(|t| t.text.as_str()).collect::<Vec<_>>().join(" "));
        }
    }
    project::rewrite(s, |lines| {
        lines.retain(|l| project::about(l).is_none_or(|a| has.contains(&a) || !was.contains_key(&a)));
        for l in lines.iter_mut() {
            let k = project::about(l).and_then(|a| less.get(&a));
            *l = k.into_iter().flatten().fold(std::mem::take(l), |l, k| text::drop_key(&l, k, 1));
        }
        project::merge_in(lines, &more)
    })
}

/// Makes a person, or changes the one of that name; returns the name.
pub fn add(scene: &mut Scene, dir: &Path, kv: &[(String, String)], o: &AddOpts) -> Result<String, ToolError> {
    let free = |n: &String| !scene.objects.iter().any(|o| o.name == *n);
    let name = o.name.clone().unwrap_or_else(|| (1..).map(|i| if i == 1 { "person".into() } else { format!("person_{i}") }).find(free).unwrap_or_default());
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(bad(format!("name={name}"), "letters, digits, _ and -: all pieces are called after it"));
    }
    if !o.mats.is_empty() {
        return Err(bad("clothes and skin are words here", &format!("top=tee,navy pants=chinos,#8a7a5c skin=tan; a material of your own afterwards: `mesh {name}_Top mat=Wool`")));
    }
    let there = scene.objects.iter().find(|x| x.name == name);
    let before = there.map(|x| said(x).ok_or_else(|| bad(format!("name_taken: object '{name}' already exists"), "another name=")));
    let before = before.transpose()?;
    let kv = dye(kv);
    let now = words::over(before.as_deref().unwrap_or_default(), &kv).map_err(|m| bad(m, "inspect what=parts sel=person lists the words"))?;
    // the eyes are parts: they come once the bones stand, and then hang on them
    let sorted = |v: Vec<String>| {
        let (eyes, rest): (Vec<_>, Vec<_>) = v.into_iter().partition(|l| l.starts_with("add "));
        let (hang, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|l| l.starts_with(&format!("obj {name}_Eye")));
        (rest, eyes, hang)
    };
    let (mut rest, eyes, hang) = sorted(lines(&name, dir, &now)?);
    let (had, saw, hung) = sorted(before.map_or(Ok(vec![]), |b| lines(&name, dir, &b))?);
    if there.is_none() {
        // the root comes first
        rest.insert(0, format!("obj {name}"));
    }
    let mut s = change(scene, &had, &rest)?;
    for l in eyes.iter().filter(|l| !saw.contains(l)) {
        let kv = crate::parts::words(&text::tokens(l)[1..], 1)?;
        let (part, params, o) = crate::parts::split(&kv)?;
        if let Some(n) = o.name.as_ref().filter(|n| s.objects.iter().any(|o| o.name == **n)) {
            s = change(&s, &[format!("obj {n}")], &[])?;
        }
        kiln_parts::add_part(&mut s, dir, &part, &params, &o).map_err(crate::parts::tool_error)?;
    }
    // new eyes hang on their bones again
    s = change(&s, if eyes == saw { &hung } else { &[] }, &hang)?;
    let parent = match &o.parent {
        Some(p) => Some(s.objects.iter().find(|x| x.name == *p).map(|x| x.id).ok_or_else(|| bad(format!("no object '{p}'"), "parent=<object>"))?),
        None => None,
    };
    let usual = AddOpts::default();
    if let Some(x) = s.objects.iter_mut().find(|x| x.name == name) {
        x.extras.insert(WORDS.into(), now.iter().map(|(k, v)| (k.clone(), serde_json::Value::from(v.clone()))).collect::<serde_json::Map<_, _>>().into());
        if there.is_none() || o.pos != usual.pos {
            x.xf.pos = o.pos;
        }
        if there.is_none() || o.rot_deg != usual.rot_deg {
            x.xf.rot = o.rot_deg.map(f32::to_radians);
        }
        if there.is_none() || o.scale != usual.scale {
            x.xf.scale = o.scale;
        }
        x.parent = parent.or(x.parent);
    }
    *scene = s;
    Ok(name)
}

/// One line about a person just made: what was chosen for them, and what they can do.
pub fn note(s: &Scene, name: &str) -> Option<String> {
    let kv = said(s.objects.iter().find(|o| o.name == name)?)?;
    let a = words::ask(name, &kv).ok()?;
    Some(format!("{name}: {}; the same line with other words changes only those; `move {name} walk by=3`", words::says(&a, &kv)))
}

/// `inspect what=parts sel=person`.
///
/// ```
/// let t = kiln_mcp::parts::lookup("person");
/// assert!(t.starts_with("person: ") && t.contains("\nhair=") && t.contains("move Mia walk"), "{t}");
/// assert!(kiln_mcp::parts::lookup("").contains("\nperson: "));
/// assert!(kiln_mcp::parts::named("a woman").unwrap().contains("add part=person"));
/// ```
pub fn describe() -> String {
    let mut t = "person: a grown-up with skin, eyes, hair and clothes on bones, 1.4..2.15 m, front -Y, feet on z=0\n\
        add part=person name=Mia body=woman age=31 hair=bob,brown top=tee,navy pants=jeans at=0,0,0\n\
        a word left out is chosen by the name: Mia is always the same Mia; the same line with other words changes only those"
        .to_string();
    for (k, v) in words::KEYS {
        t += &format!("\n{k}={v}");
    }
    let ready = get::ready().unwrap_or_else(|e| e);
    t + "\npieces: Mia_Skin Mia_Scalp Mia_Top Mia_Pants Mia_Socks Mia_Shoes ..; another colour: `mat Mia_Top base=..`; bones: pelvis spine spine_2 chest neck head eye_L shoulder_L upper_arm_L forearm_L hand_L thigh_L shin_L foot_L toes_L (_R)\n\
         walks: `move Mia walk by=4`; poses: `pose Mia.forearm_R rot=70,0,0`, moving: `key Mia.head frame=1 rot=0,30,0`; in the hand: `obj Cup parent=Mia bone=hand_R`\n"
        + &ready
}

/// For the list of all parts.
pub const LINE: &str = "person: someone with skin, hair, clothes and bones, who walks: name=Mia body=woman age=31 hair=bob,brown top=tee,navy";

/// Whether a search word means a person.
pub fn means(w: &str) -> bool {
    ["person", "people", "human", "woman", "women", "man", "men", "someone", "pedestrian", "adult", "lady"].contains(&w)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line that has become another says what the other says, one that is gone is gone, hair too; what was changed by hand
    /// in between stays.
    #[test]
    fn only_what_differs_is_touched() {
        let v = |t: &str| t.lines().map(str::to_string).collect::<Vec<_>>();
        let old = v("mat M_Hair base=0.1,0.1,0.1\nmat M_Top base=1,0,0 rough=0.9 sheen=0.5\nmat M_Band base=1,0,0\nmesh M_Top cube mat=M_Top,M_Band\nmesh M_Head sphere mat=M_Top\nobj M_Top mesh=M_Top\nobj M_Head mesh=M_Head\nstrands M_Head count=500 length=0.1 mat=M_Hair curl=0.3 clump=0.5");
        let s = change(&Scene::new("s"), &[], &old).unwrap();
        let by_hand = v("mat M_Top rough=0.4\nobj M_Top pos=0,0,2\nstrands M_Head width=0.0002");
        let s = project::upsert(&s, &by_hand).unwrap();
        // another top, without the band; other hair, without the curls
        let new = v("mat M_Hair base=0.1,0.1,0.1\nmat M_Top base=0,1,0 rough=0.9\nmesh M_Top cube mat=M_Top\nmesh M_Head sphere mat=M_Top\nobj M_Top mesh=M_Top\nobj M_Head mesh=M_Head\nstrands M_Head count=900 length=0.1 mat=M_Hair clump=0.5");
        let two = change(&s, &old, &new).unwrap();
        let t = kiln_lang::print(&two);
        let line = |k: &str| t.lines().filter(|l| l.starts_with(k)).collect::<Vec<_>>().join("|");
        assert_eq!(line("mat M_Top "), "mat M_Top base=0,1,0 rough=0.4", "{t}");
        assert_eq!(line("mat M_Band "), "", "{t}");
        assert!(line("obj M_Top ").contains("pos=0,0,2"), "{t}");
        let hair = line("strands ");
        assert!(hair.contains("count=900") && hair.contains("width=0.0002") && hair.contains("clump=0.5"), "{hair}");
        assert!(!hair.contains("curl") && !hair.contains('|'), "{hair}");
        // bald
        let none: Vec<String> = new.iter().filter(|l| !l.contains("M_Hair") && !l.contains(" M_Head")).cloned().collect();
        let t = kiln_lang::print(&change(&two, &new, &none).unwrap());
        assert!(!t.contains("strands") && !t.contains("M_Hair") && !t.contains("M_Head") && t.contains("obj M_Top "), "{t}");
        // the same line again changes nothing
        assert_eq!(kiln_lang::print(&change(&two, &new, &new).unwrap()), kiln_lang::print(&two));
    }
}
