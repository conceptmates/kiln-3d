//! Shape: edges, outlines, contact, copies.
use super::*;
use crate::view::add;
use kiln_oracle::geo::xform;
use kiln_oracle::RayOpts;
use crate::view::{len, unit};
use kiln_oracle::bvh::{cross, dot, sub};
use kiln_oracle::geo::{inverse, xdir};
use kiln_oracle::{support, MeshGeo, Support};

/// Most objects a fix touches one by one.
const EACH: usize = 512;

/// Things people make alike and lay straight. Turned and scaled they are a ruin.
const MADE: &[&str] = &[
    "crate", "plank", "book", "coin", "brick", "candy", "cookie", "bread", "cushion", "pillow",
    "paper", "log", "stick", "cobble",
];

/// Rooted things grow into each other.
const GROWN: &[&str] = &[
    "tree", "pine", "oak", "birch", "palm", "spruce", "bush", "shrub", "grass", "blade", "tuft",
    "plant", "flower", "fern", "reed", "cactus", "mushroom", "coral",
];

/// Things with a face: a crowd looks at the stage, a school of fish swims one way.
const FACES: &[&str] = &[
    "person",
    "people",
    "man",
    "men",
    "woman",
    "women",
    "child",
    "children",
    "sheep",
    "cow",
    "horse",
    "dog",
    "cat",
    "bird",
    "fish",
    "soldier",
    "dancer",
    "spectator",
];

/// Can the thing be turned (`moves`: moved too) without leaving anything it belongs to? It may stand on the ground, on
/// a shelf, among its own kind when it is `grown`; what hangs on it by `parent=` goes with it. A trunk under its crown, a
/// leaf at its stem and a brick in its wall are not loose.
fn loose(v: &View, k: usize, grown: bool, moves: bool) -> bool {
    let o = &v.obs[k];
    let s = o.bb.size();
    let wide = 0.1 * s[0].max(s[1]);
    let mut b = o.bb;
    for a in 0..3 {
        b.min[a] -= wide.max(0.002);
        b.max[a] += wide.max(0.002);
    }
    v.geo.near(&b).into_iter().all(|j| {
        let q = v.geo_ob[j];
        let x = &v.obs[q];
        let kin = x.mesh == o.mesh;
        if q == k || (kin && grown) || v.is_below(x.i, o.i) {
            return true;
        }
        let gap = if kin { wide } else { 0.002 };
        let meet =
            (0..3).all(|a| x.bb.min[a] <= o.bb.max[a] + gap && o.bb.min[a] <= x.bb.max[a] + gap);
        !meet || v.is_set(q) || (!moves && x.bb.max[2] <= o.bb.min[2] + 0.03 * s[2])
    })
}

/// Things that hang in the air by nature.
const FLIES: &[&str] = &[
    "bird",
    "cloud",
    "kite",
    "balloon",
    "plane",
    "drone",
    "moon",
    "sun",
    "star",
    "lamp",
    "light",
    "bulb",
    "lantern",
    "float",
    "floating",
    "hover",
    "ufo",
    "ship",
    "smoke",
    "sign",
    "planet",
    "butterfly",
    "bee",
    "fish",
    "bubble",
    "leaf",
    "petal",
    "snow",
    "rain",
    "drop",
    "dust",
    "particle",
    "spark",
    "wing",
    "rotor",
    "propeller",
    "halo",
    "ring",
    "arrow",
    "text",
    "label",
    "title",
    "jet",
    "rocket",
    "hang",
    "hanging",
    "pendant",
    "ceiling",
    "beam",
    "asteroid",
    "logo",
];
/// Things set into the ground.
const ROOTED: &[&str] = &[
    "rock",
    "stone",
    "boulder",
    "cobble",
    "pebble",
    "tree",
    "pine",
    "trunk",
    "stump",
    "root",
    "post",
    "pole",
    "pile",
    "stake",
    "plant",
    "grass",
    "bush",
    "house",
    "building",
    "tower",
    "wall",
    "foundation",
    "fence",
    "pillar",
    "column",
    "ice",
    "iceberg",
    "boat",
    "ship",
    "buoy",
    "terrain",
    "hill",
    "mountain",
    "cliff",
    "island",
    "road",
    "path",
    "water",
    "pool",
    "sink",
    "drain",
    "handle",
    "screw",
    "bolt",
    "candle",
    "straw",
    "flower",
    "stem",
    "spoon",
    "cushion",
    "pillow",
    "mattress",
    "snow",
    "pin",
    "nail",
    "knob",
    "duck",
];

/// Points kept of the hard edges of a mesh.
const EDGE_POINTS: usize = 96;

/// Length share of hard convex edges (60 to 120 degrees) of a mesh, and points on them.
fn hard_edges(g: &MeshGeo) -> (f32, std::sync::Arc<[V3]>) {
    let key = |p: V3| p.map(|x| (x * 1e4).round() as i64);
    // edge -> normal and far corner of each face on it
    type Edge = ([i64; 3], [i64; 3]);
    let mut e: HashMap<Edge, Vec<(V3, V3)>> = HashMap::new();
    let mut lens = HashMap::new();
    for t in &g.tris {
        let c = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        if len(c) < 1e-12 {
            continue;
        }
        let nn = unit(c);
        for k in 0..3 {
            let (a, b, o) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            let (ka, kb) = (key(a), key(b));
            let id = if ka < kb { (ka, kb) } else { (kb, ka) };
            e.entry(id).or_default().push((nn, o));
            lens.insert(id, (len(sub(a, b)), a));
        }
    }
    let (mut hard, mut all) = (0.0, 0.0);
    let mut on: Vec<(&Edge, V3)> = vec![];
    for (id, f) in &e {
        let (l, a) = lens[id];
        if f.len() != 2 {
            continue;
        }
        let cos = dot(f[0].0, f[1].0);
        if cos > 0.9 {
            continue;
        }
        all += l;
        // convex: the other face's far corner lies behind this face
        if cos < 0.5 && cos > -0.5 && dot(f[0].0, sub(f[1].1, a)) < 0.0 {
            hard += l;
            let b = [id.0, id.1].map(|k| k.map(|x| x as f32 / 1e4));
            on.extend([0.1, 0.5, 0.9].map(|t| (id, add(b[0], sub(b[1], b[0]), t))));
        }
    }
    // the same ones each time
    on.sort_by(|a, b| a.0.cmp(b.0));
    let step = on.len().div_ceil(EDGE_POINTS).max(1);
    let on = on.into_iter().step_by(step).map(|x| x.1).collect();
    (if all > 0.0 { hard / all } else { 0.0 }, on)
}

/// Does the camera see any of these points of object `k`? What is in front of them, the thing itself too, hides them.
fn sees(v: &View, k: usize, points: &[V3]) -> bool {
    let Some(cam) = &v.cam else { return false };
    let near = v.size(k) * 0.01;
    points.iter().any(|p| {
        let p = xform(&v.obs[k].m, *p);
        let Some((x, y, _)) = cam.project(p) else {
            return false;
        };
        if !(0.0..1.0).contains(&x) || !(0.0..1.0).contains(&y) {
            return false;
        }
        let (o, d) = cam.ray_in(x, y);
        let opts = RayOpts {
            opaque_only: true,
            seen_only: true,
            ..Default::default()
        };
        let far = len(sub(p, o)) - near;
        far <= 0.0 || v.geo.ray(o, unit(d), far, opts).is_none()
    })
}

/// yt_models: every made edge has a radius that catches a highlight. Only where `mat bevel=` works (pt, Cycles).
pub fn razor(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    if !matches!(
        (v.s.render.mode, v.s.render.engine),
        (Mode::Pt, _) | (Mode::Blender, Engine::Cycles)
    ) {
        return;
    }
    let mut mats: Vec<(usize, f32, f32, f32)> = vec![]; // material, share, smallest side, px of 1 cm
    let mut names = vec![];
    let mut order: Vec<usize> = (0..v.obs.len())
        .filter(|&k| v.obs[k].seen >= 0.02 && !v.obs[k].skinned)
        .collect();
    order.sort_by(|a, b| v.obs[*b].seen.total_cmp(&v.obs[*a].seen).then(a.cmp(b)));
    for k in order.into_iter().take(12) {
        let o = &v.obs[k];
        let me = &v.s.meshes[o.mesh];
        let Some(&mi) = o.mats.first() else { continue };
        let m = &v.s.materials[mi];
        if m.bevel > 0.0
            || !plain(m)
            || has(m, TexSlot::Normal)
            || o.mats.len() > 1
            || m.name.is_empty()
        {
            continue;
        }
        let s = o.bb.size();
        let min = s.iter().fold(f32::MAX, |a, x| a.min(*x));
        let near = (o.dist - v.size(k) / 2.0).max(o.dist * 0.2);
        // under half a pixel for 1/40 of the thing: no one sees the edge
        if min < 1e-3 || v.px_per_m(near) * min / 40.0 < 0.5 {
            continue;
        }
        let id = match &me.src {
            MeshSrc::Ref(x) => x.to_string(),
            MeshSrc::Prim(p) => format!("{p:?}"),
            MeshSrc::Inline(_) => format!("#{}", me.id.0),
        };
        let (hard, edges) = match cx.facts.hard.get(&id) {
            Some(h) => h.clone(),
            None => {
                let big = cx.cache.count(me).is_some_and(|n| n > 50_000);
                let h = (!big)
                    .then(|| cx.cache.get(me).ok())
                    .flatten()
                    .filter(|g| g.tris.len() <= 50_000)
                    .map(|g| hard_edges(&g))
                    .unwrap_or_default();
                cx.facts.hard.insert(id, h.clone());
                h
            }
        };
        // an edge set into its neighbour, or behind it, is no edge in the picture
        if hard < 0.3 || !sees(v, k, &edges) {
            continue;
        }
        names.push(v.ob(k).name.clone());
        match mats.iter_mut().find(|x| x.0 == mi) {
            Some(x) => {
                x.1 += o.seen;
                x.2 = x.2.min(min);
            }
            None => mats.push((mi, o.seen, min, 0.0)),
        }
    }
    if mats.is_empty() {
        return;
    }
    let share: f32 = mats.iter().map(|m| m.1).sum();
    let fix = mats
        .iter()
        .map(|m| {
            format!(
                "mat {} bevel={}",
                q(&v.s.materials[m.0].name),
                n((m.2 / 40.0).clamp(0.0004, 0.02))
            )
        })
        .collect();
    cx.hit(
        r,
        share * 2.0,
        names,
        "edges with no radius, they catch no highlight".into(),
        fix,
    );
}

/// An inverted hull shows only its far side: without `cull=on` the ink paints over the whole object.
pub fn ink(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut seen) = (vec![], vec![], 0.0);
    for (k, o) in v.obs.iter().enumerate() {
        let kiln_ir::ObjKind::Mesh(mi) = &v.ob(k).kind else {
            continue;
        };
        let Some(ol) = mi
            .outline
            .as_ref()
            .filter(|l| l.thickness > 0.0 && !l.baked)
        else {
            continue;
        };
        let Some(m) = ol
            .ink
            .and_then(|id| v.s.materials.iter().find(|m| m.id == id))
        else {
            continue;
        };
        if m.cull || o.rect.is_none() {
            continue;
        }
        let l = format!("mat {} cull=on", q(&m.name));
        if !fix.contains(&l) {
            fix.push(l);
        }
        names.push(v.ob(k).name.clone());
        seen += o.seen;
    }
    if !names.is_empty() {
        cx.hit(
            r,
            seen * 4.0,
            names,
            "outline ink without cull=on paints over the whole object".into(),
            fix,
        );
    }
}

/// Hovering or sunk things, measured like `contacts`.
pub fn contact(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let mut list: Vec<(usize, usize)> = v
        .geo_ob
        .iter()
        .enumerate()
        .filter(|(_, &k)| {
            let o = &v.obs[k];
            o.seen >= 0.004 && !o.moves && !o.skinned && !v.is_set(k) && !v.ob(k).name.is_empty()
        })
        .map(|(g, &k)| (g, k))
        .collect();
    list.sort_by(|a, b| {
        v.obs[b.1]
            .seen
            .total_cmp(&v.obs[a.1].seen)
            .then(a.0.cmp(&b.0))
    });
    let (mut fix, mut names, mut why, mut seen) = (vec![], vec![], String::new(), 0.0);
    for (g, k) in list.into_iter().take(12) {
        let i = &v.geo.insts[g];
        // each test walks every vertex under the thing: keep to sizes that take under a millisecond
        let mut under = i.bb;
        under.min[2] -= v.size(k) * 2.0;
        let near = v.geo.near(&under);
        if near
            .iter()
            .map(|&j| v.geo.insts[j].mesh.verts.len())
            .sum::<usize>()
            > 60_000
        {
            continue;
        }
        let h = i.bb.size()[2];
        // what it is called, what its mesh is called, what it is made of
        let is = |list: &[&str]| {
            let o = &v.obs[k];
            says(&i.name, list)
                || says(&v.s.meshes[o.mesh].name, list)
                || o.mats.iter().any(|&m| says(&v.s.materials[m].name, list))
        };
        // one mesh as wide as its ground is many things in one, each with its own footing
        let wide = |j: usize| {
            let foot = |b: &kiln_oracle::Aabb| b.size()[0] * b.size()[1];
            foot(&i.bb) > 0.4 * foot(&v.geo.insts[j].bb)
        };
        // held by something else it touches (a shade on its stand, a part of an assembly)
        let held = |by: usize| {
            let mut b = i.bb;
            for a in 0..3 {
                b.min[a] -= 0.002;
                b.max[a] += 0.002;
            }
            v.geo
                .near(&b)
                .into_iter()
                .any(|j| j != g && j != by && !v.is_set(v.geo_ob[j]))
        };
        let px = v.px_per_m(v.obs[k].dist);
        let (up, text) = match support(&v.geo, g) {
            Support::Floats(j, gap)
                if gap > (0.01 * h).max(0.004)
                    && gap < 0.6 * h.max(0.05)
                    && gap * px > 2.0
                    && !is(FLIES)
                    && !wide(j)
                    && !held(j) =>
            {
                (
                    -gap,
                    format!("hovers {} cm over {}", n(gap * 100.0), v.geo.insts[j].name),
                )
            }
            Support::Sunk(j, d)
                if d > (0.12 * h).max(0.01)
                    && d * px > 4.0
                    && h > 0.02
                    && v.is_set(v.geo_ob[j])
                    && !is(ROOTED)
                    && !wide(j)
                    && !held(j) =>
            {
                (
                    d,
                    format!("sinks {} cm into {}", n(d * 100.0), v.geo.insts[j].name),
                )
            }
            _ => continue,
        };
        let o = v.ob(k);
        // the world step in the parent's axes
        let d = match o.parent.and_then(|p| v.idx.get(&p)) {
            Some(&p) => xdir(&inverse(&v.world[p]), [0.0, 0.0, up]),
            None => [0.0, 0.0, up],
        };
        if why.is_empty() {
            why = text;
        }
        fix.push(format!(
            "obj {} pos+={}",
            who(o),
            d.map(|x| kiln_lang::edit::short((x as f64 * 1e4).round() / 1e4))
                .join(",")
        ));
        names.push(o.name.clone());
        seen += v.obs[k].seen;
    }
    if !names.is_empty() {
        cx.hit(r, 0.3 + seen * 3.0, names, why, fix);
    }
}

/// Outline error of a circle of `n` corners, m, for radius `r`.
fn sagitta(r: f32, n: u32) -> f32 {
    r * (1.0 - (std::f32::consts::PI / n as f32).cos())
}

pub fn facets(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let mut done: HashMap<usize, (f32, String)> = HashMap::new();
    let (mut names, mut worst, mut seen, mut corners) = (vec![], 0f32, 0.0, 0);
    let mut order: Vec<usize> = (0..v.obs.len())
        .filter(|&k| v.obs[k].seen > 0.002)
        .collect();
    order.sort_by(|a, b| v.obs[*b].seen.total_cmp(&v.obs[*a].seen).then(a.cmp(b)));
    for k in order.into_iter().take(40) {
        let o = &v.obs[k];
        let me = &v.s.meshes[o.mesh];
        let Some(p) = v.prim(k) else { continue };
        let scale = v.size_scale(k);
        let (rad, now) = match p {
            Prim::Sphere { r, seg, .. } => (*r, *seg),
            Prim::Ico { r, subdiv } => (*r, 5 << (subdiv.max(&1) - 1).min(8)),
            Prim::Cylinder { r, verts, .. } => (*r, *verts),
            Prim::Cone { r1, r2, verts, .. } => (r1.max(*r2), *verts),
            Prim::Torus { r, minor, seg, .. } => (r + minor, *seg),
            _ => continue,
        };
        // 8 corners and fewer are a shape somebody chose
        if now <= 8 || me.name.is_empty() {
            continue;
        }
        let near = (o.dist - v.size(k) / 2.0).max(o.dist * 0.1);
        let px = v.px_per_m(near) * rad * scale;
        let e = sagitta(px, now);
        if e < 1.2 {
            continue;
        }
        let want = (std::f32::consts::PI / (1.0 - 0.35 / px).clamp(-1.0, 1.0).acos()).ceil() as u32;
        let want = want.div_ceil(16).saturating_mul(16).clamp(32, 256);
        if want <= now {
            continue;
        }
        let keys = match p {
            Prim::Sphere { .. } => format!("seg={want} rings={}", want / 2),
            Prim::Ico { subdiv, .. } => format!("subdiv={}", (subdiv + 2).min(6)),
            Prim::Torus { rings, .. } => format!("seg={want} rings={}", (want / 3).max(*rings)),
            _ => format!("verts={want}"),
        };
        names.push(v.ob(k).name.clone());
        seen += o.seen;
        if e > worst {
            worst = e;
            corners = now;
        }
        let line = format!("mesh {} {keys}", q(&me.name));
        match done.get_mut(&o.mesh) {
            Some(d) if d.0 >= e => {}
            _ => {
                done.insert(o.mesh, (e, line));
            }
        }
    }
    if names.is_empty() {
        return;
    }
    let mut fix: Vec<(usize, String)> = done.into_iter().map(|(k, x)| (k, x.1)).collect();
    fix.sort();
    let why = format!(
        "round outline shows its {corners} corners ({} px flat)",
        n(worst)
    );
    cx.hit(
        r,
        0.3 + seen * 3.0,
        names,
        why,
        fix.into_iter().map(|x| x.1).collect(),
    );
}

/// Same-mesh natural things in view that a line can move.
fn groups(v: &View) -> Vec<Vec<usize>> {
    let mut by: HashMap<usize, Vec<usize>> = HashMap::new();
    for (k, o) in v.obs.iter().enumerate() {
        if o.rect.is_some() && !o.skinned {
            by.entry(o.mesh).or_default().push(k);
        }
    }
    let mut g: Vec<Vec<usize>> = by
        .into_values()
        .filter(|g| g.len() >= 4)
        .filter(|g| {
            says(&v.ob(g[0]).name, NATURAL) || says(&v.s.meshes[v.obs[g[0]].mesh].name, NATURAL)
        })
        .collect();
    g.sort_by_key(|g| (std::cmp::Reverse(g.len()), g[0]));
    g.truncate(6);
    g
}

/// A repeatable number in -1..1 for the `i`-th copy.
fn jitter(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9e37_79b9) ^ salt.wrapping_mul(0x85eb_ca6b);
    x = (x ^ (x >> 15)).wrapping_mul(0x2c1b_3c6d);
    x = (x ^ (x >> 12)).wrapping_mul(0x297a_2d39);
    ((x ^ (x >> 15)) % 2001) as f32 / 1000.0 - 1.0
}

/// yt_nature: every copy gets its own turn and 10..30 % of size.
pub fn clones(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut count, mut seen) = (vec![], vec![], 0, 0.0);
    // copies a graph makes: one line changes them all
    for o in &v.s.objects {
        let Some(g) = &o.geo else { continue };
        let line = kiln_lang::geo::print(&o.name, g);
        let Some(first) = line
            .lines()
            .next()
            .filter(|l| l.contains(" scatter ") && line.lines().count() == 1)
        else {
            continue;
        };
        if first.contains("rot_z=") || !(says(first, NATURAL) || says(&o.name, NATURAL)) {
            continue;
        }
        let add = if first.contains("scale=") {
            "rot_z=rand"
        } else {
            "scale=0.8..1.2 rot_z=rand"
        };
        fix.push(format!("{first} {add}"));
        names.push(o.name.clone());
        count = count.max(
            v.s.objects
                .iter()
                .filter(|x| x.name.starts_with(&format!("{}.", o.name)))
                .count(),
        );
    }
    for g in groups(v) {
        let is = |list: &[&str]| {
            says(&v.ob(g[0]).name, list) || says(&v.s.meshes[v.obs[g[0]].mesh].name, list)
        };
        // laid or stacked, they fall apart when turned
        if is(MADE) {
            continue;
        }
        let (grown, faces) = (is(GROWN), is(FACES));
        // around the world's up axis, in the axes of the parent
        let upright = |k: usize| match v.ob(k).parent.and_then(|p| v.idx.get(&p)) {
            Some(&p) => unit(xdir(&v.world[p], [0.0, 0.0, 1.0]))[2] > 0.999,
            None => true,
        };
        let yaw = |k: usize| {
            let m = &v.obs[k].m;
            (m[1][0] as f32).atan2(m[0][0] as f32)
        };
        let size = |k: usize| v.size_scale(k);
        let mut kinds: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for &k in &g {
            kinds
                .entry((
                    (yaw(k) * 57.3).round() as i32,
                    (size(k) * 100.0).round() as i32,
                ))
                .or_default()
                .push(k);
        }
        let Some(same) = kinds
            .into_values()
            .max_by_key(|x| (x.len(), std::cmp::Reverse(x[0])))
        else {
            continue;
        };
        let mut free: Vec<usize> = same
            .iter()
            .copied()
            .filter(|&k| v.editable(k) && upright(k) && loose(v, k, grown, false))
            .collect();
        free.sort_by(|a, b| {
            v.obs[*b]
                .seen
                .total_cmp(&v.obs[*a].seen)
                .then(v.obs[*a].dist.total_cmp(&v.obs[*b].dist))
        });
        if same.len() < 4 || same.len() * 2 < g.len() || free.len() * 2 < same.len() {
            continue;
        }
        for (j, &k) in free.iter().enumerate().take(EACH) {
            let o = v.ob(k);
            let turn = match faces {
                true => degs(jitter(j, 1) * 10.0),
                false => degs(((j as f32 * 137.5) % 360.0) + jitter(j, 1) * 10.0),
            };
            // a child stands on its parent in the parent's units: it is only turned
            if o.parent.is_some() {
                fix.push(format!("obj {} rot+=0,0,{turn}", who(o)));
                continue;
            }
            let s = 1.0 + if faces { 0.05 } else { 0.15 } * jitter(j, 2);
            let sc = o.xf.scale.map(|x| n(x * s)).join(",");
            // what stands on the ground stays on it, wherever its origin is
            let z = o.xf.scale[2];
            let grown = n(z * s).parse::<f32>().unwrap_or(z) / z - 1.0;
            let up = (crate::view::at(&v.obs[k].m)[2] - v.obs[k].bb.min[2]) * grown;
            let up = match up.abs() > 5e-4 {
                true => format!(" pos+=0,0,{}", n3([up; 3]).split(',').next().unwrap_or("0")),
                false => String::new(),
            };
            fix.push(format!("obj {} rot+=0,0,{turn} scale={sc}{up}", who(o)));
        }
        seen += free.iter().map(|&k| v.obs[k].seen).sum::<f32>();
        names.extend(v.names(&free));
        count = count.max(same.len());
    }
    if !names.is_empty() {
        cx.hit(
            r,
            0.3 + seen * 2.0,
            names,
            format!("{count} copies, same turn and size"),
            fix,
        );
    }
}

/// Nothing natural keeps its distance to the millimetre.
pub fn spacing(cx: &mut Cx, r: &Rule) {
    let v = cx.v;
    let (mut fix, mut names, mut why) = (vec![], vec![], String::new());
    for g in groups(v) {
        let is = |list: &[&str]| {
            says(&v.ob(g[0]).name, list) || says(&v.s.meshes[v.obs[g[0]].mesh].name, list)
        };
        // a fence, a wall and rows of people are even on purpose
        if g.len() < 6 || g.len() > 2000 || is(MADE) || is(FACES) {
            continue;
        }
        let p: Vec<V3> = g.iter().map(|&k| crate::view::at(&v.obs[k].m)).collect();
        let mut by: Vec<usize> = (0..p.len()).collect();
        by.sort_by(|a, b| p[*a][0].total_cmp(&p[*b][0]));
        let near = |x: usize| {
            let me = p[by[x]];
            let mut best = f32::MAX;
            for dir in [-1isize, 1] {
                let mut j = x as isize + dir;
                while j >= 0
                    && (j as usize) < by.len()
                    && (p[by[j as usize]][0] - me[0]).abs() < best
                {
                    best = best.min(len(sub(p[by[j as usize]], me)));
                    j += dir;
                }
            }
            best
        };
        let d: Vec<f32> = (0..by.len()).map(near).collect();
        let mean = d.iter().sum::<f32>() / d.len() as f32;
        let sd = (d.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / d.len() as f32).sqrt();
        // touching things (a wall of bricks, books in a shelf) are laid, not grown
        let wide = g
            .iter()
            .map(|&k| v.obs[k].bb.size())
            .fold(0f32, |a, s| a.max(s[0].min(s[1])));
        if mean < 1e-3 || sd / mean > 0.03 || mean < wide * 1.15 {
            continue;
        }
        let mut free: Vec<usize> = g
            .iter()
            .copied()
            .filter(|&k| v.editable(k) && v.ob(k).parent.is_none() && loose(v, k, false, true))
            .collect();
        free.sort_by(|a, b| {
            v.obs[*b]
                .seen
                .total_cmp(&v.obs[*a].seen)
                .then(v.obs[*a].dist.total_cmp(&v.obs[*b].dist))
        });
        if free.len() * 2 < g.len() {
            continue;
        }
        let room = ((mean - wide) * 0.45).min(mean * 0.3);
        for (j, &k) in free.iter().enumerate().take(EACH) {
            let (dx, dy) = (jitter(j, 3) * room, jitter(j, 4) * room);
            fix.push(format!("obj {} pos+={},{},0", who(v.ob(k)), n(dx), n(dy)));
        }
        names.extend(v.names(&free));
        why = format!("{} copies exactly {} m apart", g.len(), n(mean));
    }
    if !names.is_empty() {
        cx.hit(r, 0.5, names, why, fix);
    }
}

impl View<'_> {
    /// Is object `x` the object `top`, or does it hang below it?
    pub fn is_below(&self, mut x: usize, top: usize) -> bool {
        for _ in 0..64 {
            if x == top {
                return true;
            }
            match self.s.objects[x].parent.and_then(|p| self.idx.get(&p)) {
                Some(&p) => x = p,
                None => return false,
            }
        }
        false
    }

    /// Mean scale of the object's world matrix.
    pub fn size_scale(&self, k: usize) -> f32 {
        let m = &self.obs[k].m;
        let l = |a: V3| len(xdir(m, a));
        (l([1.0, 0.0, 0.0]) + l([0.0, 1.0, 0.0]) + l([0.0, 0.0, 1.0])) / 3.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubes_are_hard_and_spheres_are_not() {
        let g = |p: Prim| hard_edges(&MeshGeo::from_data(&kiln_io::prim::build(&p))).0;
        assert!(g(Prim::Cube { size: 1.0 }) > 0.99);
        assert!(
            g(Prim::Sphere {
                r: 1.0,
                seg: 32,
                rings: 16
            }) < 0.01
        );
        assert!(
            g(Prim::Cylinder {
                r: 0.5,
                depth: 1.0,
                verts: 48
            }) > 0.4
        );
        assert_eq!(g(Prim::Plane { size: 1.0 }), 0.0);
    }

    #[test]
    fn jitter_is_spread_and_repeats() {
        let v: Vec<f32> = (0..200).map(|i| jitter(i, 1)).collect();
        assert!(v.iter().all(|x| x.abs() <= 1.0) && (v.iter().sum::<f32>() / 200.0).abs() < 0.15);
        assert_eq!(jitter(7, 1), jitter(7, 1));
    }
}
