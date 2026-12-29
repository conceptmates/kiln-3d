//! `kiln guide` and `inspect what=help sel=guide`: one card for an agent that has never seen Kiln, `guide/card.md`. Beside
//! it what a 3D artist sets and to what, for each help topic (`guide/artist.md`), and one line for the first time a scene
//! uses a kind of line (`guide/first.md`). The texts are files so that they can be written without touching the program;
//! `tests/guide.rs` runs the lines they show and looks up every key, command and word they name.
use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

static CARD: LazyLock<String> = LazyLock::new(|| built(include_str!("guide/card.md"), has_check));
static ARTIST: LazyLock<String> =
    LazyLock::new(|| built(include_str!("guide/artist.md"), has_check));
const FIRST: &str = include_str!("guide/first.md");

/// Words an agent asks with that stand in no row of the card, and what to look for there instead (the first that is found).
pub const SAME: &[(&str, &str)] = &[
    (
        "material metal",
        "colour paint plastic shiny glass transparent bottle crystal",
    ),
    (
        "thing shape",
        "cube box sphere ball cylinder cone torus plane floor ground",
    ),
    (
        "own any",
        "model modelling extrude lathe tube building house tree procedural",
    ),
    ("cut", "boolean subtract difference bevel"),
    ("reference", "recreate remake copy match map graph"),
    ("ready", "chair sofa lamp stairs door phone plant model"),
    (
        "character figure",
        "person people human man woman animal creature robot",
    ),
    ("walk figure", "run running walking mocap"),
    (
        "clones crowd",
        "scatter copies instances grass array repeat",
    ),
    ("light", "lamp bright dark shadow soft"),
    ("sky", "day sunset outdoor clouds"),
    ("mist beams", "smoke air"),
    ("weather rain", "storm shower blizzard"),
    ("sea water liquid", "ocean wave waves surf"),
    ("water liquid", "lake river pool honey"),
    ("fur", "hair beard mane"),
    ("fall", "drop crash break domino throw"),
    ("cloth", "dress towel sail"),
    ("keys key", "motion rotate spin tween path"),
    ("camera", "pan zoom flight fly turntable tracking"),
    ("look", "lookat target aim follow"),
    ("focus", "bokeh sharp depth"),
    ("glow", "film cinematic grading contrast lut"),
    ("cuts", "scenes edit editing sequence"),
    (
        "title",
        "text letters caption subtitle subtitles logo font words",
    ),
    ("sound", "song voice voiceover"),
];

/// Without the lines of a feature that this build has not: `[realism] ..` is shown, without its mark, only where
/// `inspect what=realism` exists.
fn built(text: &str, has: impl Fn(&str) -> bool) -> String {
    let show = |l: &str| -> Option<String> {
        let bullet = if l.starts_with("- [") { "- " } else { "" };
        let mark = l[bullet.len()..]
            .strip_prefix('[')
            .and_then(|m| m.split_once("] "));
        match mark {
            Some((w, rest)) => has(w).then(|| format!("{bullet}{rest}")),
            None => Some(l.to_string()),
        }
    };
    text.lines().filter_map(show).map(|l| l + "\n").collect()
}

fn has_check(name: &str) -> bool {
    let mut l = crate::tools::INSPECT_HELP.lines();
    l.any(|l| l.split([':', ' ']).next() == Some(name))
}

/// The whole card, at most 1,250 tokens.
///
/// ```
/// let t = kiln_mcp::guide::card();
/// assert!(t.contains("kiln edit") && t.lines().count() > 30, "{t}");
/// ```
pub fn card() -> String {
    CARD.trim_end().to_string()
}

/// The rows of the card's table: what one wants, and how.
///
/// ```
/// assert!(kiln_mcp::guide::rows().iter().any(|(want, how)| want.contains("sky") && how.contains("world ")));
/// ```
pub fn rows() -> Vec<(&'static str, &'static str)> {
    rows_of(&CARD)
}

fn rows_of(card: &str) -> Vec<(&str, &str)> {
    let mut l = card.lines();
    l.find(|l| l.to_lowercase().starts_with("you want"));
    l.take_while(|l| !l.trim().is_empty())
        .filter_map(|l| l.split_once(": "))
        .collect()
}

/// The rows a word is found in, for a word that is no help topic: `walk`, `depth of field`.
///
/// ```
/// assert!(kiln_mcp::guide::find("boolean").unwrap().contains("cut"));
/// assert!(kiln_mcp::guide::find("blob").is_none());
/// ```
pub fn find(word: &str) -> Option<String> {
    find_in(&CARD, word)
}

fn find_in(card: &str, word: &str) -> Option<String> {
    let has = |text: &str, w: &str| {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .any(|x| x == w)
    };
    let rows = rows_of(card);
    let row = |w: &str| -> Option<String> {
        let own = rows.iter().filter(|r| has(r.0, w));
        let v: Vec<String> = own.map(|r| format!("{}: {}", r.0, r.1)).collect();
        let any = || card.lines().find(|l| has(l, w) && l.contains(' '));
        match v.is_empty() {
            false => Some(v.join("\n")),
            true => any().map(str::to_string),
        }
    };
    let asked = word.trim().to_lowercase();
    let asked: Vec<&str> = asked
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .collect();
    let same = |w: &str| {
        let s = SAME.iter().filter(|s| s.1.split(' ').any(|x| x == w));
        s.flat_map(|s| s.0.split(' ')).find_map(row)
    };
    let named = |w: &str| rows.iter().any(|r| has(r.0, w)).then(|| row(w)).flatten();
    let mut v: Vec<String> = vec![];
    for w in asked {
        if let Some(t) = named(w).or_else(|| same(w)) {
            if !v.contains(&t) {
                v.push(t);
            }
        }
    }
    (!v.is_empty()).then(|| v.join("\n"))
}

/// The lines of a text that can be written as they are, also those behind a want (`sky: world ..`), a number (`3 light ..`)
/// or before prose (`.. | behind it`, `.. (note)`, `.., or comp ..`). Lines with something left out (`..`, `<name>`) are
/// for reading.
///
/// ```
/// let t = "3 light Rim area size=0.4 | behind: an edge\nlook: render look=cinematic, or comp Edge vignette amount=0.2\nmusic: yours";
/// assert_eq!(kiln_mcp::guide::lines(t), ["light Rim area size=0.4", "render look=cinematic", "comp Edge vignette amount=0.2"]);
/// ```
pub fn lines(text: &str) -> Vec<String> {
    let words = words();
    let mut out = vec![];
    for l in text.lines() {
        let l = l.trim_start_matches(|c: char| c.is_ascii_digit() || "- ".contains(c));
        let l = l.split(" | ").next().unwrap_or(l);
        let l = match l.split_once(": ") {
            Some((want, how)) if !want.contains('=') => how,
            _ => l,
        };
        for p in pieces(l) {
            let p = p.trim().trim_start_matches("or ").trim_end_matches('.');
            let mut w = p.split(' ');
            let first = w.next().unwrap_or("");
            let more = w.next().is_some();
            let open = p.contains("..") && !p.contains(|c: char| c.is_ascii_digit());
            // tools, not lines
            let call = p.starts_with("scene open=") || p.starts_with("render frames=");
            // `fog = 0.2 / distance`
            let sum = p[first.len()..].starts_with(" = ");
            if words.contains(first)
                && more
                && p.contains(['=', '"'])
                && !open
                && !p.contains('<')
                && !call
                && !sum
            {
                out.push(p.to_string());
            }
        }
    }
    out
}

/// Every word an edit line can start with.
pub fn words() -> BTreeSet<&'static str> {
    crate::topics::INDEX
        .iter()
        .flat_map(|x| x.1.split(' '))
        .collect()
}

/// `a; b, or c and d (note)` in its parts; what stands in quotes or brackets stays whole.
fn pieces(l: &str) -> Vec<&str> {
    let (mut out, mut from, mut quote, mut depth) = (vec![], 0, false, 0);
    for (i, c) in l.char_indices() {
        let end = match c {
            '"' => {
                quote = !quote;
                0
            }
            '(' if !quote && depth == 0 && l[..i].ends_with(' ') => 1,
            _ if quote => 0,
            '(' | '[' | '{' => {
                depth += 1;
                0
            }
            ')' | ']' | '}' => {
                depth -= 1;
                0
            }
            _ if depth > 0 => 0,
            ';' => 1,
            ',' if l[i..].starts_with(", ") => 1,
            ' ' if l[i..].starts_with(" and ") => 5,
            _ => 0,
        };
        if end > 0 && i >= from {
            out.push(&l[from..i]);
            from = i + end;
            if c == '(' {
                // a note: on after its end
                from = l[i..].find(')').map_or(l.len(), |e| i + e + 1);
            }
        }
    }
    out.push(l.get(from..).unwrap_or(""));
    out
}

/// What an artist sets for a topic, or `None`. Also the words that are no line of the language (`portrait`).
///
/// ```
/// assert!(kiln_mcp::guide::artist("blob").is_none());
/// for w in kiln_mcp::guide::artist_words() {
///     assert!(kiln_mcp::guide::artist(w).unwrap().starts_with("- "));
/// }
/// ```
pub fn artist(topic: &str) -> Option<String> {
    artist_in(&ARTIST, topic)
}

fn artist_in(text: &str, topic: &str) -> Option<String> {
    let mut l = text.lines();
    l.find(|l| l.strip_prefix("## ").is_some_and(|w| w.trim() == topic))?;
    let v: Vec<&str> = l
        .take_while(|l| !l.starts_with('#'))
        .filter(|l| l.starts_with("- "))
        .collect();
    (!v.is_empty()).then(|| v.join("\n"))
}

/// The topics that have artist lines.
///
/// ```
/// assert!(kiln_mcp::guide::artist_words().iter().all(|w| !w.contains(' ')));
/// ```
pub fn artist_words() -> Vec<&'static str> {
    let l = ARTIST.lines().filter_map(|l| l.strip_prefix("## "));
    l.map(str::trim).collect()
}

/// (kind, line) of the first-use table.
///
/// ```
/// for (kind, line) in kiln_mcp::guide::first() {
///     assert!(!kind.is_empty() && !line.is_empty());
/// }
/// ```
pub fn first() -> Vec<(&'static str, &'static str)> {
    first_in(FIRST)
}

fn first_in(text: &str) -> Vec<(&str, &str)> {
    let mut l = text.lines().skip_while(|l| !l.starts_with("|---"));
    l.next();
    l.take_while(|l| l.starts_with('|'))
        .filter_map(|l| {
            let mut c = l.trim_matches('|').split(" | ").map(str::trim);
            Some((c.next()?, c.next()?))
        })
        .collect()
}

/// The words the lines of an edit or a file start with.
pub(crate) fn kinds(st: &[crate::text::Stmt]) -> HashSet<String> {
    st.iter()
        .filter_map(|s| crate::text::tokens(&s.1).into_iter().next())
        .map(|t| crate::text::keyword(&t.text))
        .collect()
}

/// The lines of `table` for the kinds that an edit wrote and the scene has not used before (`used` learns them).
pub(crate) fn first_use(
    table: &[(&str, &str)],
    wrote: &HashSet<String>,
    used: &mut HashSet<String>,
) -> String {
    let new = table
        .iter()
        .filter(|(k, _)| wrote.contains(*k) && !used.contains(*k));
    let t: String = new.map(|(_, l)| format!("\n{l}")).collect();
    used.extend(wrote.iter().cloned());
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARTIST: &str = "# head\nnot shown\n\n## light\n- Main light from the side.\n- size=0.5 is soft.\n\n## portrait\n- cam lens=85\n";
    const FIRST: &str = "# head\n\n| kind | line |\n|---|---|\n| light | light: also aim=, size= |\n| mat | mat: also rough= |\n\n| kind | other |\n|---|---|\n| cam | no |\n";

    #[test]
    fn artist_lines_are_read_by_topic() {
        let t = artist_in(ARTIST, "light").unwrap();
        assert_eq!(t, "- Main light from the side.\n- size=0.5 is soft.");
        assert_eq!(artist_in(ARTIST, "portrait").unwrap(), "- cam lens=85");
        assert!(artist_in(ARTIST, "lig").is_none() && artist_in(ARTIST, "head").is_none());
    }

    #[test]
    fn a_line_waits_for_its_feature() {
        let t = "a\n[realism] fake: inspect what=realism\n[looks] look: add look=clay\n- [looks] b\n- c";
        assert_eq!(
            built(t, |w| w == "looks"),
            "a\nlook: add look=clay\n- b\n- c\n"
        );
        assert_eq!(built(t, |_| false), "a\n- c\n");
        assert!(has_check("light") && !has_check("blob"));
        // no mark is left, whatever this build has
        assert!(!card().contains("[realism]") && !card().contains("[looks]"));
        assert_eq!(
            card().contains("what=realism"),
            has_check("realism")
        );
        assert!(!card().contains("add look=") || has_check("looks"));
    }

    #[test]
    fn a_first_use_is_said_once() {
        let table = first_in(FIRST);
        assert_eq!(table.len(), 2, "only the first table: {table:?}");
        let mut used = kinds(&crate::text::statements("cam Cam pos=0,-5,1"));
        let mut say = |l: &str| first_use(&table, &kinds(&crate::text::statements(l)), &mut used);
        assert_eq!(say("obj A pos=0,0,1"), "");
        assert_eq!(
            say("mat M rough=0.3; light Key power=3"),
            "\nlight: also aim=, size=\nmat: also rough="
        );
        assert_eq!(say("light Rim area power=30; mat M rough=0.2"), "");
    }

    #[test]
    fn rows_and_lines_of_another_card() {
        let card = "# T\n1 light Key area power=90 aim=Hero | 45° to the side\n2 scene open=a.kiln. Grey shapes\n\nYOU WANT -> USE\nbeams: world fog=0.1 fog_min=-3,-3,0 and a spot from behind\n\
                    any shape, crowd: code Row n=9 { for i in 0..n { box(pos=[i,0,0.2], size=0.3) } }\ntitle (own file): strip t text=\"THE; END\" size=100; seq, sound\nalso: undo. Not there: cut holes, liquid\n\nEND\nx: y";
        assert_eq!(
            lines(card),
            [
                "light Key area power=90 aim=Hero",
                "world fog=0.1 fog_min=-3,-3,0",
                "code Row n=9 { for i in 0..n { box(pos=[i,0,0.2], size=0.3) } }",
                "strip t text=\"THE; END\" size=100",
            ]
        );
        assert_eq!(rows_of(card).len(), 4);
        assert!(find_in(card, "ocean").unwrap().contains("liquid"));
        assert!(find_in(card, "grass")
            .unwrap()
            .starts_with("any shape, crowd: "));
        assert!(find_in(card, "blob").is_none());
    }
}
