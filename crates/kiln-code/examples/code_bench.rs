//! Times of Kiln code. `cargo run --release -p kiln-code --example code_bench`
use kiln_code::*;
use kiln_ir::{MeshSrc, Scene};
use std::time::Instant;

const WAVE: &str = "pos.z += 0.2*sin(pos.x*3 + time*2)*cos(pos.y*2 + time)";

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}
fn times(n: usize, mut f: impl FnMut(usize)) -> f64 {
    median(
        (0..n)
            .map(|i| {
                let t = Instant::now();
                f(i);
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect(),
    )
}
fn low(s: &Scene) -> (Scene, Vec<Stat>) {
    let mut mesh = |m: &kiln_ir::Mesh| match &m.src {
        MeshSrc::Inline(d) => Ok((**d).clone()),
        _ => Err("only arrays here".to_string()),
    };
    let sample = |_: &kiln_ir::Track, _: f32| vec![0.0; 3];
    lower(
        s,
        &mut Host {
            mesh: &mut mesh,
            tracks: vec![],
            sample: &sample,
            dir: None,
            cache: None,
            draw: None,
            frames: None,
        },
    )
    .unwrap_or_else(|e| panic!("{}", e[0]))
}
fn scene(t: &str) -> Scene {
    kiln_lang::parse(t).unwrap_or_else(|e| panic!("{}", e[0]))
}

fn main() {
    let _ = low(&scene("code A { log(1, 2) }")); // the compiler and the library start once
    println!("threads {}", rayon::current_num_threads());

    // smallest block, compiled and kept
    let s: Vec<Scene> = (0..200)
        .map(|i| scene(&format!("code A {{ x = {i} }}")))
        .collect();
    println!(
        "tiny block, new text (type, compile, run): {:.2} ms",
        times(200, |i| drop(low(&s[i])))
    );
    {
        // where the time of a new block goes
        let (mut a, mut b, mut c) = (vec![], vec![], vec![]);
        for i in 0..200 {
            let t = Instant::now();
            let src = kiln_ir::code::parse(&format!("x = {i}")).unwrap();
            let p = check::check(&E, &[], &src, &[]).unwrap();
            a.push(t.elapsed().as_secs_f64() * 1e3);
            let k = Compiled::new(&p, false).unwrap();
            b.push(k.compile_ms);
            let t = Instant::now();
            k.start(Limits::default()).main().unwrap();
            c.push(t.elapsed().as_secs_f64() * 1e3);
        }
        println!(
            "  of it: type {:.3}, compile {:.2}, start and run {:.3} ms",
            median(a),
            median(b),
            median(c)
        );
    }
    println!(
        "tiny block, kept: {:.3} ms",
        times(200, |_| drop(low(&s[199])))
    );

    // a five line edit of a block of 200 things
    let city = |k: usize| {
        scene(&format!(
            "mat Concrete base=0.5,0.5,0.5\ncode City seed=4 {{\n  for i in 0..200 {{\n    h = rand(2, 12)\n    box(pos=[rand(-20, 20), rand(-20, 20), h/2], size=[1, 1, h + {k}*0.01], mat=Concrete)\n  }}\n}}\ncode Vase {{ obj(mesh=lathe([[0.1, 0], [0.4, 0.3], [0.2, 1]])) }}"
        ))
    };
    let s: Vec<Scene> = (0..60).map(city).collect();
    println!(
        "5 line edit of 200 boxes, second block kept: {:.2} ms",
        times(60, |i| drop(low(&s[i])))
    );

    // calls
    for n in [1_000, 100_000] {
        let s = scene(&format!(
            "code A {{ for i in 0..{n} {{ box(pos=[i, 0, 0]) }} }}"
        ));
        let t = times(5, |_| {
            forget();
            drop(low(&s))
        });
        println!(
            "{n} box calls to objects: {t:.1} ms, {:.0} ns each",
            t * 1e6 / n as f64
        );
    }

    // one million triangles
    let s = scene("code Land { fn f(u, v) { return [u*10, v*10, sin(u*20)*cos(v*20)] }\n obj(mesh=surface(f, 1000, 500)) }");
    let mut st = vec![];
    let t = times(5, |_| {
        forget();
        st = low(&s).1;
    });
    println!(
        "surface of {} triangles, normals too: {t:.0} ms",
        st[0].triangles
    );

    // 100k vertices
    let base = low(&scene(
        "timeline fps=30 frames=0..0\ncode Sea { obj(Sea, mesh=grid(10, 316, 316)) }",
    ))
    .0;
    for (frames, label) in [(1, "one frame"), (60, "each of 60 frames")] {
        let mut st = vec![];
        let mut s = base.clone();
        s.timeline.end = frames - 1;
        s.code = scene(&format!(
            "mesh m cube\nobj Sea mesh=m\ncode Wave verts on=Sea {{ {WAVE} }}"
        ))
        .code;
        let t = times(7, |_| {
            forget();
            st = low(&s).1;
        });
        println!(
            "{} vertices, whole bake with normals, {label}: {:.2} ms",
            st[0].verts,
            t / frames as f64
        );
    }

    raw();
}

/// Only the inputs of the wave.
struct E;
impl check::Env for E {
    fn key(&self, _: &str, _: &str) -> Result<(String, check::Want), (String, String)> {
        Err(Default::default())
    }
    fn statement(&self, _: &str) -> bool {
        false
    }
    fn prop(&self, _: &str, _: &str) -> Option<Result<(bool, bool), (String, String)>> {
        None
    }
    fn thing(&self, _: &str) -> bool {
        false
    }
    fn inputs(&self) -> Vec<(&'static str, bool, bool)> {
        vec![("pos", true, true), ("time", false, false)]
    }
    fn frames(&self) -> bool {
        false
    }
    fn names(&self) -> Vec<String> {
        vec![]
    }
}

/// Fastest and middle time: the box is shared, so the fastest shows what the code costs.
fn both(n: usize, mut f: impl FnMut(usize)) -> String {
    let mut v: Vec<f64> = (0..n)
        .map(|i| {
            let t = Instant::now();
            f(i);
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    v.sort_by(f64::total_cmp);
    format!("best {:.2}, median {:.2} ms", v[0], v[n / 2])
}

/// The deform alone: WebAssembly against the bytecode of rule expressions, the same formula and data.
fn raw() {
    use rayon::prelude::*;
    const N: usize = 316 * 316;
    let pos: Vec<f32> = (0..N)
        .flat_map(|i| [(i % 316) as f32 / 31.6, (i / 316) as f32 / 31.6, 0.0])
        .collect();
    let p = check::check(&E, &[], &kiln_ir::code::parse(WAVE).unwrap(), &[]).unwrap();
    let c = Compiled::sandboxed(&p, true).unwrap();
    let q = Compiled::new(&p, true).unwrap();
    println!(
        "compile of the wave line: wasm {:.2} ms, flat {:.3} ms",
        c.compile_ms, q.compile_ms
    );
    let time = c.slots.iter().position(|s| s.key == "time").unwrap();
    let threads = rayon::current_num_threads();
    let mut last = vec![];
    for k in [1, threads] {
        let step = N.div_ceil(k);
        let mut runs: Vec<_> = pos
            .chunks(step * 3)
            .map(|p| {
                let mut r = c.start(Limits::default());
                r.load(p.len() / 3, [p, &[], &[], &[]]).unwrap();
                (r, vec![0.0f32; p.len()])
            })
            .collect();
        let t = both(200, |f| {
            let go = |(r, o): &mut (run::Run, Vec<f32>)| {
                r.set(time, [f as f64 / 30.0; 3]);
                r.verts(0, o.len() as u32 / 3).unwrap();
                r.column(0, o);
            };
            if k == 1 {
                runs.iter_mut().for_each(go)
            } else {
                runs.par_iter_mut().for_each(go)
            }
        });
        println!("wasm, {k} thread(s): {t} per frame of {N} vertices");
        last = runs.into_iter().flat_map(|r| r.1).collect();
    }
    let flat = q.flat.as_ref().unwrap();
    let mut out = vec![];
    for k in [1, threads] {
        let step = N.div_ceil(k);
        out = vec![0.0f32; N * 3];
        let t = both(200, |f| {
            let go = |(i, o): (usize, &mut [f32])| {
                let a = i * step;
                flat.run(
                    a,
                    o.len() / 3,
                    c.slots.len(),
                    |_| [f as f64 / 30.0; 3],
                    [&pos[a * 3..a * 3 + o.len()], &[], &[], &[]],
                    o,
                )
            };
            if k == 1 {
                out.chunks_mut(step * 3).enumerate().for_each(go)
            } else {
                out.par_chunks_mut(step * 3).enumerate().for_each(go)
            }
        });
        println!(
            "flat, {k} thread(s): {t} per frame of {N} vertices, {} operations",
            flat.ops()
        );
    }
    let far = last
        .iter()
        .zip(&out)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    println!("largest difference between the two: {far:e}");
}
