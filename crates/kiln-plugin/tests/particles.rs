//! Particles driven by plugins: the two examples do what they say, results repeat exactly, and broken or hostile code
//! ends in an error, not in a hang or a crash.
mod common;
use common::*;
use kiln_io::phys::{bake, Cache};
use kiln_phys::arrays::{self, ARRAYS, WIDTH};
use kiln_phys::cloud::Cloud;
use std::path::Path;
use std::time::{Duration, Instant};

const HEAD: &str = "kiln 1\nscene t\ntimeline fps=30 frames=0..FRAMES\n";

/// Bake `body` in `dir` without a cache.
fn run(dir: &Path, frames: u32, body: &str) -> Result<Vec<Cloud>, String> {
    kiln_plugin::particles::register();
    let s = kiln_lang::parse(&(HEAD.replace("FRAMES", &frames.to_string()) + body))
        .map_err(|e| format!("{e:?}"))?;
    let mut a = kiln_io::glb::Assets::new(dir);
    bake(&s, &mut a, Cache::Off)
        .map(|b| b.clouds)
        .map_err(|e| e.to_string())
}

/// A project folder with one of the example plugins in it.
fn with(tag: &str, plugin: &str) -> std::path::PathBuf {
    let d = dir(tag);
    let to = d.join("plugins").join(plugin);
    std::fs::create_dir_all(&to).unwrap();
    for f in ["kiln-plugin.toml".to_string(), format!("{plugin}.wasm")] {
        std::fs::copy(examples().join(plugin).join(&f), to.join(&f)).unwrap();
    }
    d
}

fn same(a: &Cloud, b: &Cloud) {
    for k in 0..a.data.frames() {
        let (x, y) = (a.data.read(k).unwrap(), b.data.read(k).unwrap());
        assert_eq!(x.id, y.id);
        for c in 0..3 {
            let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&x.pos[c]), bits(&y.pos[c]), "frame {k}");
        }
    }
}

#[test]
fn logo_assembles_holds_and_bursts() {
    let d = with("logo", "logo");
    // the letters hang from an object that is lifted 2 m, to check it arrives in the plugin
    let body = "obj Sign pos=0,0,2\nparticles P code=logo args={\"text\":\"I\",\"count\":3000,\"at\":\"Sign\",\"gather\":1.0,\"hold\":0.5,\"height\":0.7} draw=dot gravity=0 max=5000\n";
    let a = run(&d, 130, body).unwrap();
    let f = a[0].data.read(40).unwrap();
    assert_eq!(f.len(), 3000);
    // 5 x 7 squares of 0.1 m: the bars of the I are rows 0 and 6, columns 1..=3, its stem is column 2
    let inside = (0..f.len())
        .filter(|&i| {
            let (x, z) = (f.pos[0][i] / 0.1 + 2.5, (f.pos[2][i] - 2.0) / 0.1);
            let e = 0.02;
            let bar = (1.0 - e..=4.0 + e).contains(&x)
                && ((-e..=1.0 + e).contains(&z) || (6.0 - e..=7.0 + e).contains(&z));
            let stem = (2.0 - e..=3.0 + e).contains(&x) && (-e..=7.0 + e).contains(&z);
            bar || stem
        })
        .count();
    println!("{inside} of 3000 inside the letter [3000]");
    assert_eq!(inside, 3000);
    let spread = |k: usize| {
        let f = a[0].data.read(k).unwrap();
        f.pos[0].iter().map(|x| x.abs()).sum::<f32>() / f.len().max(1) as f32
    };
    println!(
        "mean |x|: {:.3} m at the start, {:.3} standing, {:.3} after the burst",
        spread(0),
        spread(40),
        spread(60)
    );
    assert!(spread(0) > 4.0 * spread(40) && spread(60) > 4.0 * spread(40));
    assert_eq!(a[0].data.counts().last(), Some(0), "the pieces die and stay dead");
    same(&a[0], &run(&d, 130, body).unwrap()[0]);
}

#[test]
fn swirl_is_a_fluid_in_a_disc() {
    let d = with("swirl", "swirl");
    let body = "particles P code=swirl args={\"count\":8000,\"radius\":1.5} draw=dot gravity=0 max=9000\n";
    let a = run(&d, 60, body).unwrap();
    let (f, g) = (a[0].data.read(58).unwrap(), a[0].data.read(60).unwrap());
    assert_eq!((f.len(), g.len()), (8000, 8000));
    let far = (0..g.len())
        .map(|i| g.pos[0][i].hypot(g.pos[1][i]))
        .fold(0.0, f32::max);
    // spin about the axis, and how evenly the disc stays filled (an incompressible flow keeps its density)
    let (mut turn, mut cells) = (0.0, vec![0u32; 100]);
    for i in 0..g.len() {
        let (x, y) = (g.pos[0][i], g.pos[1][i]);
        let (u, v) = ((x - f.pos[0][i]) * 15.0, (y - f.pos[1][i]) * 15.0);
        turn += (x * v - y * u) / g.len() as f32;
        let c = (((x + 1.0) * 5.0) as i32, ((y + 1.0) * 5.0) as i32);
        if (0..10).contains(&c.0) && (0..10).contains(&c.1) {
            cells[(c.1 * 10 + c.0) as usize] += 1;
        }
    }
    let empty = cells.iter().filter(|c| **c == 0).count();
    println!(
        "farthest {far:.2} m [< 1.88], spin {turn:.3} m2/s [> 0.1], {empty} of 100 cells empty [0]"
    );
    assert!(far < 1.88 && turn > 0.1 && empty == 0);
    same(&a[0], &run(&d, 60, body).unwrap()[0]);
}

#[test]
fn the_layout_is_the_documented_one() {
    let names: Vec<&str> = ARRAYS.iter().map(|a| a.name).collect();
    assert_eq!(
        names,
        ["pos", "vel", "age", "life", "spin", "turn", "size", "color", "glow", "opacity", "user"]
    );
    assert_eq!(ARRAYS.iter().map(|a| a.width).sum::<usize>(), WIDTH);
    assert_eq!(arrays::columns().count(), WIDTH);
}

/// A particle plugin in WAT: room for the block at 64 KiB, and `step` as given.
fn wat_step(d: &Path, init: &str, step: &str) {
    let body = format!(
        r#"(module (memory (export "memory") 8)
  (data (i32.const 1024) "{}")
  (func (export "kiln_abi") (result i32) i32.const 1)
  (func (export "kiln_reserve") (param i32) (result i32) i32.const 4096)
  (func (export "kiln_call") (param i32) (result i64) i64.const 0)
  (func (export "kiln_particles_init") (param i32) (result i64)
    (i64.or (i64.shl (i64.const 1024) (i64.const 32)) (i64.const {})))
  (func (export "kiln_particles_block") (param i32) (result i32) i32.const 65536)
  (func (export "kiln_particles_step") (param $n i32) (param $cap i32) (param f64) (param f64) (result i32) {step}))"#,
        init.replace('"', "\\\""),
        init.len()
    );
    plugin(
        &d.join("plugins"),
        "p",
        "wasm",
        "p.wat",
        &body,
        &[],
        "[limits]\ntimeout_ms = 200\n",
    );
}

const P: &str = "particles P code=p.go rate=300 vel=0,0,0 max=500 gravity=0\n";

#[test]
fn hostile_wasm_is_stopped() {
    let small = r#"{"most":500}"#;
    let cases = [
        ("loop", small, "(loop $l (br $l)) unreachable", "E_TIMEOUT"),
        ("trap", small, "unreachable", "E_"),
        (
            "less",
            small,
            "(i32.sub (local.get $n) (i32.const 1))",
            "particles",
        ),
        ("more", small, "i32.const 100000", "has room for 500"),
        ("minus", small, "i32.const -5", "particles"),
        ("huge", r#"{"most":4000000000}"#, "local.get $n", "E_"),
        (
            "object",
            r#"{"objects":["Nope"]}"#,
            "local.get $n",
            "'Nope'",
        ),
    ];
    for (name, init, step, want) in cases {
        let d = dir(&format!("pw-{name}"));
        wat_step(&d, init, step);
        let t = Instant::now();
        let e = run(&d, 10, P)
            .err()
            .unwrap_or_else(|| panic!("{name} was accepted"));
        println!("{name}: {e}");
        assert!(e.contains(want) && e.contains("code=p.go"), "{name}: {e}");
        assert!(t.elapsed() < Duration::from_secs(20));
    }
    let d = dir("pw-none");
    let e = run(&d, 10, P).err().unwrap();
    assert!(e.contains("code=p.go"), "{e}");
}

#[test]
fn not_a_number_is_ignored() {
    let d = dir("pw-nan");
    // every float of the arrays becomes NaN, ids included
    wat_step(
        &d,
        r#"{"most":500}"#,
        "(local $i i32) (loop $l (f32.store (i32.add (i32.const 65536) (local.get $i)) (f32.const nan))
           (br_if $l (i32.lt_u (local.tee $i (i32.add (local.get $i) (i32.const 4))) (i32.mul (local.get $cap) (i32.const 80)))))
         local.get $n",
    );
    let c = run(&d, 10, P).unwrap();
    let f = c[0].data.read(10).unwrap();
    assert!(!f.is_empty() && f.pos.iter().flatten().all(|v| v.is_finite()));
}

#[test]
fn python_emits_kills_and_repeats() {
    let d = dir("pp");
    plugin(
        &d.join("plugins"),
        "py",
        "python",
        "p.py",
        r#"
import kiln_plugin

def go_init(args):
    return {"objects": ["Goal"]}

def go(p, args):
    # one new particle a step, along a line; each is killed at the age of half a second
    if p.time < 1.0:
        p.emit([p.objects["Goal"][3], 0, round(p.time * 60)], life=100.0, size=0.1, color=(1, 0, 0))
    for i in range(p.n):
        p.vel[i] = [0, 1, 0]
        if p.age[i] >= 0.5:
            p.kill(i)
"#,
        &[],
        "",
    );
    let body = "obj Goal pos=3,0,0\nparticles P code=py.go gravity=0 max=500 steps=2 draw=dot\n";
    let a = run(&d, 60, body).unwrap();
    let f = a[0].data.read(30).unwrap();
    println!(
        "{} alive at 1 s [30], last frame {}",
        f.len(),
        a[0].data.counts().last().unwrap()
    );
    assert!((29..=32).contains(&f.len()) && f.pos[0].iter().all(|x| *x == 3.0));
    assert_eq!(a[0].data.counts().last(), Some(0));
    same(&a[0], &run(&d, 60, body).unwrap()[0]);
}
