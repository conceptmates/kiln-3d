//! Things built too simply for the room they take in the picture, and materials without the maps their name asks
//! for. The fixes use the CC0 library kiln-mcp fetches from (`add asset=`, `mat tex=`).
use super::*;
use kiln_oracle::Aabb;

/// A library model: id and size (x, y, z) in metres. Fronts look along -y.
type Model = (&'static str, [f32; 3]);

/// How a model is fitted to what it replaces.
#[derive(Clone, Copy, PartialEq)]
enum Fit {
    /// One factor from the height.
    Height,
    /// One factor from the width, near real size.
    Width,
    /// Each side by itself: other things stand on it or it fills a gap.
    Box,
    /// Kiln's own lamp part in the size of the old one.
    Lamp,
}

struct Kind {
    name: &'static str,
    words: &'static [&'static str],
    /// Parts that belong to one when they touch it.
    with: &'static [&'static str],
    /// How badly it looks fake without detail: leaves most, a plain table least.
    need: f32,
    /// Smallest and largest height, m.
    tall: [f32; 2],
    fit: Fit,
    models: &'static [Model],
}

const KINDS: &[Kind] = &[
    Kind {
        name: "armchair",
        words: &["armchair", "recliner"],
        with: &[],
        need: 1.4,
        tall: [0.6, 1.4],
        fit: Fit::Height,
        models: &[
            ("modern_arm_chair_01", [0.82, 0.99, 1.02]),
            ("ArmChair_01", [0.85, 0.77, 1.07]),
        ],
    },
    Kind {
        name: "sofa",
        words: &["sofa", "couch", "settee"],
        with: &[],
        need: 1.3,
        tall: [0.5, 1.3],
        fit: Fit::Width,
        models: &[
            ("sofa_02", [1.81, 0.82, 0.71]),
            ("sofa_03", [2.73, 0.93, 1.12]),
        ],
    },
    Kind {
        name: "chair",
        words: &["chair"],
        with: &[],
        need: 1.0,
        tall: [0.6, 1.3],
        fit: Fit::Height,
        models: &[
            ("painted_wooden_chair_01", [0.43, 0.54, 0.96]),
            ("GreenChair_01", [0.67, 0.66, 1.06]),
        ],
    },
    Kind {
        name: "plant",
        words: &[
            "plant",
            "leaf",
            "leave",
            "leafs",
            "fern",
            "ficus",
            "monstera",
            "succulent",
            "snake",
            "cactus",
            "foliage",
            "houseplant",
        ],
        with: &["pot", "soil", "trunk", "stem", "branch", "planter", "stalk"],
        need: 2.0,
        tall: [0.12, 2.3],
        fit: Fit::Height,
        models: &[
            ("potted_plant_01", [0.59, 0.64, 1.35]),
            ("potted_plant_02", [0.70, 0.66, 0.84]),
            ("potted_plant_04", [0.17, 0.19, 0.27]),
        ],
    },
    Kind {
        name: "books",
        words: &["book"],
        with: &[],
        need: 1.0,
        tall: [0.12, 0.4],
        fit: Fit::Box,
        models: &[("book_encyclopedia_set_01", [0.55, 0.16, 0.24])],
    },
    Kind {
        name: "lamp",
        words: &["lamp", "lampshade"],
        with: &["shade", "bulb"],
        need: 0.8,
        tall: [0.2, 2.4],
        fit: Fit::Lamp,
        models: &[],
    },
    Kind {
        name: "table",
        words: &["table", "coffeetable"],
        with: &[],
        need: 0.6,
        tall: [0.25, 0.9],
        fit: Fit::Box,
        models: &[
            ("modern_coffee_table_01", [0.60, 1.20, 0.39]),
            ("wooden_table_02", [1.13, 0.71, 0.80]),
        ],
    },
    Kind {
        name: "vase",
        words: &["vase", "urn"],
        with: &[],
        need: 1.0,
        tall: [0.12, 0.9],
        fit: Fit::Height,
        models: &[
            ("ceramic_vase_01", [0.20, 0.21, 0.40]),
            ("ceramic_vase_02", [0.22, 0.22, 0.31]),
        ],
    },
    Kind {
        name: "bowl",
        words: &["bowl"],
        with: &[],
        need: 1.0,
        tall: [0.04, 0.25],
        fit: Fit::Width,
        models: &[("wooden_bowl_01", [0.31, 0.31, 0.09])],
    },
    Kind {
        name: "barrel",
        words: &["barrel"],
        with: &["hoop", "lid"],
        need: 1.0,
        tall: [0.5, 1.4],
        fit: Fit::Height,
        models: &[("wine_barrel_01", [0.74, 0.76, 0.87])],
    },
    Kind {
        name: "crate",
        words: &["crate"],
        with: &["lid"],
        need: 1.0,
        tall: [0.2, 1.2],
        fit: Fit::Box,
        models: &[("wooden_crate_01", [0.83, 0.41, 0.35])],
    },
    Kind {
        name: "boulder",
        words: &["boulder", "rock"],
        with: &[],
        need: 1.0,
        tall: [0.3, 3.0],
        fit: Fit::Height,
        models: &[("boulder_01", [1.27, 1.83, 1.00])],
    },
];

/// Index of the lamp in [`KINDS`]: `TableLamp` is no table.
const LAMP: usize = 5;

/// `TableLight` is no table, `Book_Shelf` no book.
const NOT: &[&str] = &[
    "light", "shade", "bulb", "shelf", "case", "stand", "cloth", "end", "tree", "bush",
];

/// Most parts looked at per kind: a forest of leaves is not a pot plant.
const MAX_PARTS: usize = 1500;
/// Things named at most.
const TOP: usize = 3;

/// What a row of books stands in.
const SHELF: &[&str] = &["shelf", "bookshelf", "bookcase", "cabinet", "rack"];

/// Names a tool gives, which say nothing.
const NAMELESS: &[&str] = &[
    "object",
    "obj",
    "mesh",
    "cube",
    "box",
    "cylinder",
    "cone",
    "sphere",
    "plane",
    "circle",
    "torus",
    "part",
    "geo",
    "geometry",
    "shape",
    "node",
    "group",
    "empty",
    "default",
    "untitled",
    "model",
    "item",
    "thing",
    "prim",
    "poly",
    "surface",
    "polysurface",
    "solid",
    "body",
    "component",
    "instance",
    "icosphere",
    "uv",
    "ico",
    "bezier",
    "curve",
    "nurbs",
    "text",
];

/// Loose parts of the nearest seat.
const SOFT: &[&str] = &["cushion", "pillow", "throw", "blanket"];

/// One thing made of several objects.
struct Thing {
    kind: &'static Kind,
    /// Indices into `View::obs`.
    obs: Vec<usize>,
    bb: Aabb,
    seen: f32,
    /// Share of the frame its outline takes, gaps between leaves included.
    area: f32,
    /// Told by its shape because the names say nothing: which way it faces (degrees about z).
    guess: Option<f32>,
}

impl Thing {
    fn new(v: &View, kind: &'static Kind, mut obs: Vec<usize>) -> Thing {
        obs.sort_unstable();
        let mut bb = Aabb::EMPTY;
        let mut r = [1f32, 1.0, 0.0, 0.0];
        let mut seen = 0.0;
        for &k in &obs {
            let o = &v.obs[k];
            bb.union(&o.bb);
            seen += o.seen;
            if let Some(x) = o.rect.filter(|_| o.seen > 0.0) {
                r = [
                    r[0].min(x[0]),
                    r[1].min(x[1]),
                    r[2].max(x[2]),
                    r[3].max(x[3]),
                ];
            }
        }
        let rect = (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
        Thing {
            kind,
            obs,
            bb,
            seen,
            area: seen.max(0.4 * rect.min(6.0 * seen)),
            guess: None,
        }
    }
}

/// What a name says, worked out once per name without its number.
#[derive(Clone, Copy, Default)]
struct Says {
    kind: Option<usize>,
    /// It is something else for sure.
    not: bool,
    soft: bool,
    /// Nothing at all.
    nameless: bool,
    /// Bit per kind it can be a part of.
    with: u32,
}

type Book<'a> = HashMap<&'a str, Says>;

fn read<'a>(book: &mut Book<'a>, name: &'a str) -> Says {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '_');
    *book.entry(stem).or_insert_with(|| {
        let lamp = says(stem, KINDS[LAMP].words);
        let not = !lamp && says(stem, NOT);
        Says {
            kind: match lamp {
                true => Some(LAMP),
                false if not => None,
                false => KINDS.iter().position(|x| says(stem, x.words)),
            },
            nameless: words(stem).iter().all(|w| NAMELESS.contains(&w.as_str())),
            not,
            soft: says(stem, SOFT),
            with: (0..KINDS.len())
                .filter(|&i| says(stem, KINDS[i].with))
                .fold(0, |a, i| a | 1 << i),
        }
    })
}

/// The kind an object belongs to: by its own name, else by the thing it is a part of.
fn kind_of<'a>(v: &'a View, k: usize, book: &mut Book<'a>) -> Option<usize> {
    let mut o = v.ob(k);
    for up in 0..8 {
        let s = read(book, &o.name);
        if s.kind.is_some() {
            return s.kind;
        }
        if up == 0 && s.not {
            return None;
        }
        o = &v.s.objects[*v.idx.get(&o.parent?)?];
    }
    None
}

fn touch(a: &Aabb, b: &Aabb, gap: f32) -> bool {
    (0..3).all(|k| a.min[k] <= b.max[k] + gap && b.min[k] <= a.max[k] + gap)
}

/// The numbered thing an object is, or is a part of: `chair0` for `Chair0_Back` and for the `Back` of `Chair0`. The `1`
/// of `Chair_Leg1` counts legs.
fn copy_of(v: &View, k: usize, kind: &Kind) -> Option<String> {
    let of = |n: &str| -> Option<String> {
        let a = n.find(|c: char| c.is_ascii_digit())?;
        let b = n[a..]
            .find(|c: char| !c.is_ascii_digit())
            .map_or(n.len(), |x| a + x);
        let last = words(&n[..a]).pop()?;
        // leaves are counted in one plant, books in one row
        let whole = match kind.name {
            "plant" => says(&last, &["plant", "houseplant"]),
            "books" => false,
            _ => says(&last, kind.words),
        };
        whole.then(|| n[..b].to_lowercase())
    };
    let mut o = v.ob(k);
    for _ in 0..8 {
        if let Some(t) = of(&o.name) {
            return Some(t);
        }
        o = &v.s.objects[*v.idx.get(&o.parent?)?];
    }
    None
}

/// Touching parts as single things: chairs side by side are several, by the numbers in their names. A part without a
/// number goes with the nearest.
fn copies(v: &View, kind: &Kind, set: Vec<usize>) -> Vec<Vec<usize>> {
    let tags: Vec<Option<String>> = set.iter().map(|&k| copy_of(v, k, kind)).collect();
    let mut by: std::collections::BTreeMap<&str, (Aabb, Vec<usize>)> = Default::default();
    for (k, t) in set.iter().zip(&tags) {
        if let Some(t) = t {
            let e = by.entry(t).or_insert((Aabb::EMPTY, vec![]));
            e.0.union(&v.obs[*k].bb);
            e.1.push(*k);
        }
    }
    if by.len() < 2 {
        return vec![set];
    }
    let mut out: Vec<(Aabb, Vec<usize>)> = by.into_values().collect();
    let at: Vec<V3> = out.iter().map(|x| x.0.center()).collect();
    for (k, _) in set.iter().zip(&tags).filter(|x| x.1.is_none()) {
        let c = v.obs[*k].bb.center();
        let d = |i: &usize| (0..3).map(|a| (c[a] - at[*i][a]).powi(2)).sum::<f32>();
        if let Some(i) = (0..at.len()).min_by(|a, b| d(a).total_cmp(&d(b))) {
            out[i].1.push(*k);
        }
    }
    out.into_iter().map(|x| x.1).collect()
}

fn things(v: &View) -> Vec<Thing> {
    // parts out of the frame go with the rest
    let mut book = Book::new();
    let own: Vec<Option<usize>> = (0..v.obs.len())
        .map(|k| kind_of(v, k, &mut book).filter(|_| !v.is_set(k)))
        .collect();
    let mut out = vec![];
    for (ki, kind) in KINDS.iter().enumerate() {
        if !(0..own.len()).any(|k| own[k] == Some(ki) && v.obs[k].seen > 0.0) {
            continue;
        }
        let mut ks: Vec<usize> = (0..own.len())
            .filter(|&k| {
                own[k] == Some(ki)
                    || own[k].is_none()
                        && !v.obs[k].bb.is_empty()
                        && read(&mut book, &v.ob(k).name).with >> ki & 1 == 1
            })
            .collect();
        if ks.len() > MAX_PARTS {
            continue;
        }
        ks.sort_by(|a, b| v.obs[*a].bb.min[0].total_cmp(&v.obs[*b].bb.min[0]));
        // parts that touch are one thing (sorted by x: a sweep)
        let mut up: Vec<usize> = (0..ks.len()).collect();
        fn root(up: &mut [usize], mut i: usize) -> usize {
            while up[i] != i {
                up[i] = up[up[i]];
                i = up[i];
            }
            i
        }
        for i in 0..ks.len() {
            let a = &v.obs[ks[i]].bb;
            for (j, k) in ks.iter().enumerate().skip(i + 1) {
                let b = &v.obs[*k].bb;
                if b.min[0] > a.max[0] + 0.03 {
                    break;
                }
                if touch(a, b, 0.03) {
                    let (x, y) = (root(&mut up, i), root(&mut up, j));
                    up[x] = y;
                }
            }
        }
        let mut sets: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, k) in ks.iter().enumerate() {
            let r = root(&mut up, i);
            sets.entry(r).or_default().push(*k);
        }
        for obs in sets.into_values().flat_map(|s| copies(v, kind, s)) {
            if obs.iter().any(|&k| own[k] == Some(ki)) {
                out.push(Thing::new(v, kind, obs));
            }
        }
    }
    // each loose cushion goes with the seat whose middle is nearest
    let mut more: Vec<Vec<usize>> = vec![vec![]; out.len()];
    for (k, has) in own.iter().enumerate() {
        if has.is_some() || !read(&mut book, &v.ob(k).name).soft {
            continue;
        }
        let b = &v.obs[k].bb;
        let c = b.center();
        let near = (0..out.len())
            .filter(|&t| {
                matches!(out[t].kind.name, "sofa" | "armchair" | "chair")
                    && touch(b, &out[t].bb, 0.03)
            })
            .min_by(|&x, &y| {
                let d = |t: usize| {
                    let (a, s) = (out[t].bb.center(), out[t].bb.size());
                    (0..3)
                        .map(|i| ((c[i] - a[i]) / s[i].max(0.05)).powi(2))
                        .sum::<f32>()
                };
                d(x).total_cmp(&d(y))
            });
        if let Some(t) = near {
            more[t].push(k);
        }
    }
    let mut out: Vec<Thing> = out
        .into_iter()
        .zip(more)
        .map(|(t, m)| match m.is_empty() {
            true => t,
            false => Thing::new(v, t.kind, [t.obs, m].concat()),
        })
        .collect();
    out.extend(guesses(v, &own, &mut book));
    out.sort_by(|a, b| b.seen.total_cmp(&a.seen).then(a.obs.cmp(&b.obs)));
    out
}

/// Largest parts without a name looked at, and most parts of one thing.
const GUESSED: (usize, usize) = (24, 90);

/// Things without a telling name (`Object.017`), told by shape and size: parts that touch (or share a parent).
fn guesses<'a>(v: &'a View, own: &[Option<usize>], book: &mut Book<'a>) -> Vec<Thing> {
    let mut seeds: Vec<usize> = (0..own.len())
        .filter(|&k| own[k].is_none() && v.obs[k].seen > 0.001)
        .collect();
    seeds.sort_by(|a, b| v.obs[*b].seen.total_cmp(&v.obs[*a].seen).then(a.cmp(b)));
    let mut free = |k: usize| {
        own[k].is_none()
            // floors and rugs join everything; the back of a sofa may be as wide as the frame
            && !(v.obs[k].flat && v.is_set(k))
            && v.size(k) < 3.2
            && !v.obs[k].skinned
            && read(book, &v.ob(k).name).nameless
    };
    seeds.retain(|&k| free(k));
    seeds.truncate(GUESSED.0);
    let mut had = std::collections::HashSet::new();
    let mut out = vec![];
    for seed in seeds {
        if !had.insert(seed) {
            continue;
        }
        let family = v.ob(seed).parent;
        let (mut obs, mut at) = (vec![seed], 0);
        while at < obs.len() && obs.len() <= GUESSED.1 {
            let mut b = v.obs[obs[at]].bb;
            for i in 0..3 {
                b.min[i] -= 0.01;
                b.max[i] += 0.01;
            }
            at += 1;
            for i in v.geo.near(&b) {
                let k = v.geo_ob[i];
                if v.ob(k).parent == family && !had.contains(&k) && free(k) {
                    had.insert(k);
                    obs.push(k);
                }
            }
        }
        if obs.len() > GUESSED.1 {
            continue;
        }
        if let Some((kind, turn)) = shape_of(v, &obs) {
            if let Some(kind) = KINDS.iter().find(|x| x.name == kind) {
                let mut t = Thing::new(v, kind, obs);
                t.guess = Some(turn);
                out.push(t);
            }
        }
    }
    out
}

/// A place on the floor (x, y) and the thing's top and underside there, metres above its foot.
type Cell = (f32, f32, f32, f32);

/// Cells a side of the height map.
const MAP: usize = 14;

/// Which kind a group of parts is by its height map seen from above and below, and the way it faces.
fn shape_of(v: &View, obs: &[usize]) -> Option<(&'static str, f32)> {
    let t = Thing::new(v, &KINDS[0], obs.to_vec());
    let (bb, s) = (t.bb, t.bb.size());
    let (wide, deep, tall) = (s[0].max(s[1]), s[0].min(s[1]), s[2]);
    let sizes: Vec<V3> = obs.iter().map(|&k| v.obs[k].bb.size()).collect();
    // thin upright boxes side by side
    let thin = |a: usize| {
        sizes.len() >= 4
            && sizes
                .iter()
                .all(|s| s[a] < 0.09 && (0.12..0.36).contains(&s[2]) && s[1 - a] > 1.5 * s[a])
    };
    if thin(0) || thin(1) {
        return Some(("books", front(v, &t)));
    }
    // many thin leaves over one solid foot
    let leaves = obs.iter().filter(|&&k| v.obs[k].flat).count();
    let foot = obs
        .iter()
        .filter(|&&k| !v.obs[k].flat)
        .map(|&k| &v.obs[k].bb)
        .min_by(|a, b| a.min[2].total_cmp(&b.min[2]));
    if leaves >= 8 && leaves as f32 > 0.6 * obs.len() as f32 && (0.15..2.3).contains(&tall) {
        let pot = foot.is_some_and(|f| {
            let b = f.size();
            f.max[2] < bb.min[2] + 0.5 * tall && b[2] > 0.25 * b[0] && b[0] < 1.6 * b[1]
        });
        return pot.then_some(("plant", 0.0));
    }
    if !(0.28..1.35).contains(&tall) || !(0.3..3.2).contains(&wide) || deep < 0.25 {
        return None;
    }
    // what a ray meets of this thing, everything else let through
    let cast = |mut p: V3, up: f32| {
        let mut left = tall + 0.02;
        for _ in 0..4 {
            let (i, d) = v.geo.ray(p, [0.0, 0.0, up], left, Default::default())?;
            if obs.contains(&v.geo_ob[i]) {
                return Some(p[2] + up * d - bb.min[2]);
            }
            p[2] += up * (d + 1e-3);
            left -= d + 1e-3;
        }
        None
    };
    let mut cells: Vec<Cell> = vec![];
    for y in 0..MAP {
        for x in 0..MAP {
            let f = |a: usize, i: usize| bb.min[a] + s[a] * (i as f32 + 0.5) / MAP as f32;
            let (px, py) = (f(0, x), f(1, y));
            if let Some(top) = cast([px, py, bb.max[2] + 0.01], -1.0) {
                let low = cast([px, py, bb.min[2] - 0.01], 1.0).unwrap_or(0.0);
                cells.push((px, py, top, low));
            }
        }
    }
    let n = cells.len() as f32;
    let cover = n / (MAP * MAP) as f32;
    if cover < 0.4 {
        return None;
    }
    let share = |f: &dyn Fn(&Cell) -> bool| cells.iter().filter(|c| f(c)).count() as f32 / n;
    // one level top on legs
    if cover > 0.65
        && share(&|c| c.2 > tall - 0.05) > 0.85
        && share(&|c| c.3 > 0.5 * tall) > 0.6
        && tall < 0.95
    {
        return Some(("table", 0.0));
    }
    // a level seat at sitting height with a back along one side
    let seat = (5..14)
        .map(|i| i as f32 * 0.05)
        .map(|h| (h, share(&|c| (c.2 - h).abs() < 0.06)))
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    let high = share(&|c| c.2 > 0.8 * tall);
    if tall < 0.55 || seat.0 > 0.72 * tall || seat.1 < 0.33 || !(0.04..0.45).contains(&high) {
        return None;
    }
    let mid = |f: &dyn Fn(&Cell) -> bool| {
        let k: Vec<_> = cells.iter().filter(|c| f(c)).collect();
        let n = k.len().max(1) as f32;
        [
            k.iter().map(|c| c.0).sum::<f32>() / n,
            k.iter().map(|c| c.1).sum::<f32>() / n,
        ]
    };
    let (a, b) = (
        mid(&|c| (c.2 - seat.0).abs() < 0.06),
        mid(&|c| c.2 > 0.8 * tall),
    );
    let d = [a[0] - b[0], a[1] - b[1], 0.0];
    if d[0].hypot(d[1]) < 0.28 * deep {
        return None;
    }
    let (turn, right) = (yaw(d), (yaw(d) / 90.0).round() * 90.0);
    let turn = if (turn - right).abs() < 9.0 {
        right
    } else {
        turn
    };
    let open = share(&|c| c.3 > 0.2) > 0.5;
    let kind = match () {
        _ if wide > 1.25 && deep < 0.62 * wide.max(1.6) => "sofa",
        _ if wide > 1.25 => return None,
        _ if open || deep < 0.55 => "chair",
        _ => "armchair",
    };
    Some((kind, turn))
}

/// A surface in one flat colour. Relief and gloss alone don't make cloth or wood: a rug with a weave in one colour
/// still looks like painted board.
fn bare(m: &Material) -> bool {
    plain(m) && !m.vertex_color && !sets(m, "base") && !has(m, TexSlot::Base)
}

/// 0..1: how plain the thing is. All bare surfaces on a few basic shapes = 1, the same with good maps = 0.5.
fn plainness(v: &View, t: &Thing) -> (f32, usize) {
    let (mut flat, mut basic, mut all) = (0.0, 0.0, 0.0);
    let mut shapes: Vec<String> = vec![];
    for &k in &t.obs {
        let o = &v.obs[k];
        let w = o.seen.max(1e-6);
        all += w;
        if o.mats.is_empty() || o.mats.iter().all(|&m| bare(&v.s.materials[m])) {
            flat += w;
        }
        // a cube, a cylinder, a catalog part: maps make it nicer, not less of a box
        let me = &v.s.meshes[o.mesh];
        if matches!(me.src, MeshSrc::Prim(_)) || me.extras.contains_key("part") {
            basic += w;
        }
        let key = match &v.s.meshes[o.mesh].src {
            MeshSrc::Ref(r) => r.to_string(),
            MeshSrc::Prim(p) => format!("{p:?}"),
            MeshSrc::Inline(_) => format!("#{}", o.mesh),
        };
        if !shapes.contains(&key) {
            shapes.push(key);
        }
    }
    let few = (1.15 - shapes.len() as f32 / 25.0).clamp(0.35, 1.0);
    ((flat + basic.max(flat)) / (2.0 * all) * few, shapes.len())
}

/// Turn about z that points a model's front (-y) along `f`.
fn yaw(f: V3) -> f32 {
    f[0].atan2(-f[1]).to_degrees()
}

/// Where the thing looks: away from its back, else as its root is turned, else at the camera (to a right angle).
fn front(v: &View, t: &Thing) -> f32 {
    let mid = t.bb.center();
    let mut back = Aabb::EMPTY;
    for &k in &t.obs {
        if says(&v.ob(k).name, &["back", "backrest"]) {
            back.union(&v.obs[k].bb);
        }
    }
    if !back.is_empty() {
        let b = back.center();
        let f = [mid[0] - b[0], mid[1] - b[1], 0.0];
        if f[0].hypot(f[1]) > 0.02 {
            let (a, right) = (yaw(f), (yaw(f) / 90.0).round() * 90.0);
            return if (a - right).abs() < 6.0 { right } else { a };
        }
    }
    let cam = v.cam.as_ref().map(|c| c.pos()).unwrap_or([0.0, -5.0, 0.0]);
    let a = yaw([cam[0] - mid[0], cam[1] - mid[1], 0.0]);
    (a / 90.0).round() * 90.0
}

/// A lamp's closed shade: a plain cone or drum that lets no light out at its ends.
fn shade(v: &View, t: &Thing) -> Option<usize> {
    t.obs.iter().copied().find(|&k| {
        let me = &v.s.meshes[v.obs[k].mesh];
        let part = me.extras.get("part").and_then(|x| x.as_str()).unwrap_or("");
        let closed = matches!(
            me.src,
            MeshSrc::Prim(kiln_ir::Prim::Cone { .. } | kiln_ir::Prim::Cylinder { .. })
        ) || part.starts_with("cone")
            || part.starts_with("cylinder");
        closed && says(&v.ob(k).name, &["shade", "lampshade"])
    })
}

/// Kiln's lamp part (thin open shade, bulb inside) in the size and materials of the old lamp.
fn lamp(v: &View, t: &Thing, shade: usize) -> String {
    let (b, s) = (&v.obs[shade].bb, v.obs[shade].bb.size());
    let h = t.bb.size()[2];
    let c = b.center();
    let r = s[0] / 2.0;
    let mat = |k: usize| v.obs[k].mats.first().map(|&m| q(&v.s.materials[m].name));
    let foot = t
        .obs
        .iter()
        .copied()
        .filter(|&k| k != shade)
        .min_by(|x, y| v.obs[*x].bb.min[2].total_cmp(&v.obs[*y].bb.min[2]));
    let (part, more) = if h > 0.9 {
        let sh = s[2].clamp(0.08, 0.6).min(h - 0.3);
        (
            "floor_lamp",
            format!(" shade={:.2} shade_h={sh:.2}", r.clamp(0.08, 0.5)),
        )
    } else {
        ("table_lamp", format!(" shade={:.2}", r.clamp(0.05, 0.4)))
    };
    let at = n3([c[0], c[1], t.bb.min[2]]);
    let mut l = format!("add part={part} h={h:.2}{more} at={at}");
    for (slot, k) in [("shade", Some(shade)), ("base", foot)] {
        if let Some(m) = k.and_then(mat) {
            l += &format!(" mat.{slot}={m}");
        }
    }
    l
}

/// Free space along `a` (0 = x, 1 = y) for what stands at `bb`: the inside of the shelf around it, or the gap between
/// the boards beside it.
fn gap(v: &View, t: &Thing, a: usize) -> [f32; 2] {
    let (bb, c) = (&t.bb, t.bb.center());
    let mut r = [f32::MIN, f32::MAX];
    let mut near = *bb;
    near.min[a] -= 1.0;
    near.max[a] += 1.0;
    for i in v.geo.near(&near) {
        let k = v.geo_ob[i];
        if t.obs.contains(&k) || !says(&v.ob(k).name, SHELF) {
            continue;
        }
        let o = &v.obs[k].bb;
        // the boards themselves, met from inside
        let mut from = c;
        from[2] = bb.min[2] + 0.5 * bb.size()[2];
        for (side, sign) in [(0, -1.0f32), (1, 1.0)] {
            let mut d = [0.0; 3];
            d[a] = sign;
            let hit = v.geo.insts[i].ray(from, d, 3.0, Default::default());
            if let Some(x) = hit.map(|x| from[a] + sign * x) {
                r[side] = if side == 0 { r[0].max(x) } else { r[1].min(x) };
            }
        }
        if o.min[a] < c[a] && c[a] < o.max[a] {
            r = [r[0].max(o.min[a]), r[1].min(o.max[a])];
        }
    }
    [r[0] + 0.004, r[1] - 0.004]
}

/// The line that puts the model that fits best where the thing is. `None`: it is far wider than any model, so it is
/// several things that touch.
fn swap(v: &View, t: &Thing) -> Option<String> {
    if let Some(k) = shade(v, t).filter(|_| t.kind.fit == Fit::Lamp) {
        return Some(lamp(v, t, k));
    }
    let mut s = t.bb.size();
    let foot = s[0].max(s[1]);
    let plant = t.kind.name == "plant";
    let off = |m: &Model| {
        let f = m.1[0].max(m.1[1]);
        match t.kind.fit {
            Fit::Height => (s[2] / m.1[2]).ln().abs() + 0.5 * (foot / f).ln().abs(),
            Fit::Width => (foot / f).ln().abs() + 0.3 * (s[2] / m.1[2]).ln().abs(),
            _ => (foot / f).ln().abs() + (s[2] / m.1[2]).ln().abs(),
        }
    };
    let m = t
        .kind
        .models
        .iter()
        // the first is the plainest design and goes with most rooms
        .enumerate()
        .min_by(|a, b| {
            let o = |x: &(usize, &Model)| off(x.1) + if x.0 > 0 && !plant { 0.35 } else { 0.0 };
            o(a).total_cmp(&o(b))
        })
        .expect("a kind has models")
        .1;
    // a pot stays where it stands, leaves lean
    let mut base = Aabb::EMPTY;
    for &k in &t.obs {
        if says(&v.ob(k).name, &["pot", "planter"]) {
            base.union(&v.obs[k].bb);
        }
    }
    if plant && base.is_empty() {
        // no names: the foot is the lowest part that is no leaf
        let low = |k: &&usize| v.obs[**k].bb.min[2];
        let foot = t.obs.iter().filter(|&&k| !v.obs[k].flat);
        if let Some(&k) = foot.min_by(|a, b| low(a).total_cmp(&low(b))) {
            base = v.obs[k].bb;
        }
    }
    let mut c = if base.is_empty() { &t.bb } else { &base }.center();
    let mut turn = t.guess.unwrap_or_else(|| front(v, t));
    let scale = match t.kind.fit {
        // a plant grown past its size has a giant's pot
        Fit::Height => vec![(s[2] / m.1[2]).clamp(0.6, if plant { 1.1 } else { 1.6 })],
        Fit::Width => vec![(foot / m.1[0]).clamp(0.6, 1.5)],
        Fit::Box | Fit::Lamp => {
            // long side on long side
            if t.kind.name == "books" {
                // spines to the camera, however short the row, and never through the side of the shelf
                let a = ((turn / 90.0).round() as i32 % 2 != 0) as usize;
                let room = gap(v, t, a);
                let wide = (s[a].max(0.35 * m.1[0])).min(room[1] - room[0]);
                c[a] = c[a].clamp(
                    room[0] + 0.5 * wide,
                    (room[1] - 0.5 * wide).max(room[0] + 0.5 * wide),
                );
                s[a] = wide;
            } else if (s[0] > s[1]) != (m.1[0] > m.1[1]) {
                turn = 90.0;
            } else if (turn / 90.0).round() as i32 % 2 != 0 {
                turn = 0.0;
            }
            let (w, d) = if (turn / 90.0).round() as i32 % 2 != 0 {
                (s[1], s[0])
            } else {
                (s[0], s[1])
            };
            let k = [w / m.1[0], d / m.1[1], s[2] / m.1[2]];
            let least = if t.kind.name == "books" { 0.1 } else { 0.35 };
            [
                k[0].clamp(least, 1.8),
                k[1].clamp(0.35, 1.8),
                k[2].clamp(0.35, 1.8),
            ]
            .to_vec()
        }
    };
    // leaves reach beyond the model's, rows of books are made to measure
    if !plant && t.kind.fit != Fit::Box && foot > 1.6 * m.1[0].max(m.1[1]) * scale[0] {
        return None;
    }
    // a stack is no tall crate
    let (lo, hi) = scale
        .iter()
        .fold((f32::MAX, 0f32), |a, x| (a.0.min(*x), a.1.max(*x)));
    let on = |a: &usize| {
        t.obs
            .iter()
            .any(|&b| v.obs[*a].bb.min[2] > v.obs[b].bb.max[2] - 0.01)
    };
    if t.kind.fit == Fit::Box && hi > 1.6 * lo && t.obs.iter().any(on) {
        return None;
    }
    let mut l = format!(
        "add asset=polyhaven:{} at={}",
        m.0,
        n3([c[0], c[1], t.bb.min[2]])
    );
    let r = turn.round();
    if r != 0.0 {
        l += &format!(" rot=0,0,{}", degs(r));
    }
    if scale.iter().any(|x| (x - 1.0).abs() > 0.03) {
        let x: Vec<String> = scale.iter().map(|x| format!("{x:.2}")).collect();
        l += &format!(" scale={}", x.join(","));
    }
    Some(l)
}

fn with_a(kind: &str) -> String {
    match kind {
        "books" => kind.into(),
        "armchair" => format!("an {kind}"),
        _ => format!("a {kind}"),
    }
}

/// The three plainest big things, each with a library model in its place. Offered, never part of `fix=all`.
pub fn simple_object(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let mut hits: Vec<(f32, usize, Thing)> = vec![];
    for t in things(v) {
        let h = t.bb.size()[2];
        let least = if t.kind.name == "books" { 0.001 } else { 0.006 };
        if t.seen < least || h < t.kind.tall[0] || h > t.kind.tall[1] {
            continue;
        }
        // nothing outside may hang on a part that goes, nothing keyed, a row of books is more than two
        let part = |id| t.obs.iter().any(|&k| v.ob(k).id == id);
        if !t.obs.iter().all(|&k| v.editable(k))
            || t.obs.iter().any(|&k| v.ob(k).parent.is_some_and(|p| !part(p)))
            || v.s
                .objects
                .iter()
                .any(|o| o.parent.is_some_and(part) && !part(o.id))
            || t.kind.name == "books" && t.obs.len() < 4
            // the rest of it is not to be seen as one (a table top the camera nearly lies on)
            || t.obs.iter().all(|&k| says(&v.ob(k).name, &["leg", "foot", "feet", "knob"]))
            // an open shade is fine, a hanging lamp or one without a foot is no part Kiln has
            || t.kind.fit == Fit::Lamp
                && shade(v, &t).is_none_or(|k| {
                    t.obs.len() < 2 || v.obs[k].bb.center()[2] < t.bb.center()[2]
                })
            // leaves without a pot are a hedge, a tree or a salad
            || t.kind.name == "plant"
                && t.guess.is_none()
                && !t.obs.iter().any(|&k| {
                    says(&v.ob(k).name, &["pot", "planter", "soil", "plant", "houseplant"])
                })
        {
            continue;
        }
        let (p, shapes) = plainness(v, &t);
        // a table or crate with a wood map is fine, a sofa of boxes is not
        if p < if t.kind.need > 1.0 { 0.33 } else { 0.55 } {
            continue;
        }
        hits.push((t.area * p * t.kind.need, shapes, t));
    }
    // rows of books are one thing to swap
    let (rows, mut hits): (Vec<_>, Vec<_>) =
        hits.into_iter().partition(|h| h.2.kind.name == "books");
    let mut hits: Vec<(f32, usize, Vec<Thing>)> =
        hits.drain(..).map(|h| (h.0, h.1, vec![h.2])).collect();
    if !rows.is_empty() {
        let (big, n) = (
            rows.iter().map(|h| h.0).sum(),
            rows.iter().map(|h| h.1).sum(),
        );
        hits.push((big, n, rows.into_iter().map(|h| h.2).collect()));
    }
    hits.retain(|h| h.2.iter().map(|t| t.seen).sum::<f32>() >= 0.006);
    hits.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.2[0].obs.cmp(&b.2[0].obs)));
    for (big, shapes, ts) in hits.into_iter().take(TOP) {
        let obs: Vec<usize> = ts.iter().flat_map(|t| t.obs.iter().copied()).collect();
        let names = v.names(&obs);
        let rm: Vec<String> = {
            let mut k: Vec<&str> = obs.iter().map(|&k| v.ob(k).name.as_str()).collect();
            k.sort_unstable();
            k.into_iter().map(q).collect()
        };
        let shape = if shapes == 1 { "shape" } else { "shapes" };
        let Some(models) = ts.iter().map(|t| swap(v, t)).collect::<Option<Vec<_>>>() else {
            continue;
        };
        cx.hit(
            r,
            (big * 10.0).min(1.0),
            names,
            format!(
                "{} {:.1}% of the picture, {shapes} plain {shape}",
                // a guess is a question
                match ts.iter().all(|t| t.guess.is_some()) {
                    true => format!("looks like {}? on", with_a(ts[0].kind.name)),
                    false => format!("{} on", ts[0].kind.name),
                },
                ts.iter().map(|t| t.area).sum::<f32>() * 100.0
            ),
            models
                .into_iter()
                .chain([format!("rm {}", rm.join(" "))])
                .collect(),
        );
        if let Some(f) = cx.out.last_mut() {
            f.swap = true;
        }
    }
}

/// A library surface: words that ask for it, id, its mean colour (`None`: use its relief and roughness only),
/// size of one tile in metres.
type Cloth = (&'static [&'static str], &'static str, Option<[f32; 3]>, f32);

/// First match wins. Mean colours measured from the 1k maps (linear).
const SURFACES: &[Cloth] = &[
    (
        &["leather"],
        "brown_leather",
        Some([0.082, 0.027, 0.005]),
        0.4,
    ),
    (
        &["denim", "jeans"],
        "denim_fabric",
        Some([0.078, 0.168, 0.272]),
        0.1,
    ),
    (
        &["knit", "knitted", "wool", "fleece"],
        "knitted_fleece",
        None,
        0.3,
    ),
    (&["rug", "carpet"], "wool_boucle", None, 0.31),
    (
        &[
            "linen", "curtain", "cotton", "bedding", "sheet", "duvet", "napkin", "towel",
        ],
        "rough_linen",
        None,
        0.27,
    ),
    (
        &[
            "fabric",
            "sofa",
            "couch",
            "upholstery",
            "cushion",
            "pillow",
            "cloth",
            "textile",
        ],
        "poly_wool_herringbone",
        None,
        0.27,
    ),
    (
        &["parquet", "floorboard"],
        "wood_floor",
        Some([0.217, 0.117, 0.055]),
        1.7,
    ),
    (
        &["walnut"],
        "walnut_veneer_02",
        Some([0.4, 0.253, 0.168]),
        1.0,
    ),
    (
        &[
            "oak", "wood", "wooden", "timber", "plank", "teak", "birch", "maple",
        ],
        "oak_veneer_01",
        Some([0.359, 0.21, 0.097]),
        1.83,
    ),
    (&["terracotta"], "clay_plaster", None, 1.0),
    (&["stucco"], "painted_plaster_wall", None, 2.0),
    (
        &["concrete", "cement"],
        "concrete_floor_02",
        Some([0.193, 0.162, 0.108]),
        2.0,
    ),
    (&["brick"], "red_brick", Some([0.276, 0.137, 0.085]), 1.4),
    (&["marble"], "marble_01", Some([0.443, 0.337, 0.194]), 1.5),
    (&["bark"], "bark_brown_02", Some([0.124, 0.101, 0.06]), 1.0),
    (
        &["asphalt", "tarmac"],
        "asphalt_02",
        Some([0.105, 0.103, 0.092]),
        3.0,
    ),
    (
        &["rust", "rusty"],
        "rust_coarse_01",
        Some([0.128, 0.043, 0.015]),
        2.2,
    ),
];

const GLAZED: &[&str] = &["ceramic", "porcelain", "glazed", "glaze", "enamel", "china"];

fn textured(m: &Material) -> bool {
    [TexSlot::Base, TexSlot::Mr, TexSlot::Normal]
        .iter()
        .any(|s| has(m, *s))
}

/// A lamp shade: linen that the lamp inside shines through, not a glowing solid.
fn shade_cloth(v: &View, m: &Material, obs: &[usize]) -> Vec<String> {
    let n = q(&m.name);
    let lit = obs.iter().any(|&k| {
        let b = &v.obs[k].bb;
        v.lamps
            .iter()
            .any(|l| (0..3).all(|a| b.min[a] <= l.pos[a] && l.pos[a] <= b.max[a]))
    });
    let glow = match lit {
        true if glows(m) => format!(
            " translucency=0.5 emit_strength={:.2}",
            0.3 * m.emit_strength
        ),
        _ => " translucency=0.5".into(),
    };
    let c = base(m, [m.base[0], m.base[1], m.base[2]]);
    vec![
        format!("mat {n} tex=polyhaven:rough_linen {c}{glow}"),
        format!("mat {n} base_tex="),
    ]
}

/// A material the library has maps for: index, share of the picture, line(s).
type Hit = (usize, f32, Vec<String>);

/// Materials the library has maps for.
pub fn library(v: &View) -> Vec<Hit> {
    let mut out = vec![];
    for (i, (share, obs)) in v.mat_use().into_iter().enumerate() {
        let m = &v.s.materials[i];
        if share < 0.0004 || m.name.is_empty() || m.metal > 0.5 {
            continue;
        }
        let on = |list: &[&str]| {
            says(&m.name, list) || !obs.is_empty() && obs.iter().all(|&k| says(&v.ob(k).name, list))
        };
        if on(&["shade", "lampshade"])
            && !textured(m)
            && !has(m, TexSlot::Emit)
            && (bare(m) || !m.unlit && m.toon.is_none() && glows(m))
        {
            out.push((i, share, shade_cloth(v, m, &obs)));
            continue;
        }
        if !bare(m) {
            continue;
        }
        if says(&m.name, GLAZED) {
            if m.clearcoat < 0.1 {
                // a glaze runs: waves a hair high under a clear coat, more and less gloss
                let n = q(&m.name);
                let c = base(m, [m.base[0], m.base[1], m.base[2]]);
                let r = m.rough.max(0.3);
                out.push((
                    i,
                    share,
                    vec![
                        format!("mat {n} tex=polyhaven:clay_plaster {c} rough={r:.2} normal_scale=0.12 clearcoat=0.7 clearcoat_rough=0.05"),
                        format!("mat {n} base_tex="),
                    ],
                ));
            }
            continue;
        }
        if share < 0.004 {
            continue;
        }
        let Some((_, id, mean, tile)) = SURFACES.iter().find(|x| on(x.0)) else {
            continue;
        };
        // too far off to see a weave or a grain
        let near = obs.iter().map(|&k| v.obs[k].near).fold(f32::MAX, f32::min);
        if v.px_per_m(near) * tile < 40.0 {
            continue;
        }
        // a tile repeated over a field shows as a grid; meshes without texture coordinates can't take maps
        let big = obs.iter().map(|&k| v.size(k)).fold(0.0, f32::max);
        let no_uv = obs.iter().any(|&k| match &v.s.meshes[v.obs[k].mesh].src {
            MeshSrc::Inline(d) => d.prims.iter().any(|p| p.uv0.is_empty()),
            _ => false,
        });
        if big / tile > 40.0 || no_uv {
            continue;
        }
        let c = [m.base[0], m.base[1], m.base[2]];
        let tint = mean.map(|x| [0, 1, 2].map(|k| c[k] / x[k]));
        let name = q(&m.name);
        let fix = match tint.filter(|t| t.iter().all(|x| *x <= 1.3)) {
            Some(t) => {
                let t = t.map(|x| x.min(1.0));
                vec![format!("mat {name} tex=polyhaven:{id} {}", base(m, t))]
            }
            // and a program makes the colour uneven
            None => {
                let Some(line) = shader_line(m, &mottled(v.px_per_m(near))) else {
                    continue;
                };
                let rest = line.split_once(" x=").map_or("", |x| x.1);
                match (v.native(), has(m, TexSlot::Normal)) {
                    (true, true) => vec![line],
                    (false, true) => continue,
                    (native, false) => vec![
                        format!("mat {name} tex=polyhaven:{id} {}", base(m, c)),
                        match native {
                            true => format!("mat {name} base_tex= x={rest}"),
                            false => format!("mat {name} base_tex="),
                        },
                    ],
                }
            }
        };
        // wet, polished or varnished: the map's gloss is that of a dry one, so only its relief comes
        let mut fix = fix;
        if m.rough < 0.35 && fix[0].contains(" tex=") {
            fix[0] += &format!(" rough={}", n(m.rough));
            fix.push(format!("mat {name} mr_tex="));
        }
        out.push((i, share, fix));
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out.truncate(10);
    out
}

/// Leather, wood, cloth, glaze by name, one flat value by content.
pub fn bare_material(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let hits = library(v);
    let sum: f32 = hits.iter().map(|h| h.1).sum();
    if sum < 0.02 {
        return;
    }
    let names = hits
        .iter()
        .map(|h| v.s.materials[h.0].name.clone())
        .collect();
    cx.hit(
        r,
        (sum * 3.0).min(1.0),
        names,
        format!("no grain, weave or wear on {} of the picture", pct(sum)),
        hits.iter().flat_map(|h| h.2.clone()).collect(),
    );
}
