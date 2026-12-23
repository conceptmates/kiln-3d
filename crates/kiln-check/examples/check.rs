//! `check <scene.kiln> [frame] [-v] [-o fixed.kiln]`: findings, all fix lines, the time taken; `-o` writes the scene
//! with every fix applied and checks it again.
use kiln_check::{Checker, Opts};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let p = std::path::Path::new(&a[0]);
    let s = kiln_lang::parse(&std::fs::read_to_string(p).expect("read"))
        .unwrap_or_else(|e| panic!("{e:?}"));
    let mut cache = kiln_oracle::MeshCache::new(p.parent().expect("dir"));
    let mut c = Checker::default();
    let frame = a.get(1).and_then(|x| x.parse().ok());
    let t = Instant::now();
    let r = c.check(
        &s,
        &mut cache,
        Opts {
            frame,
            ..Default::default()
        },
    );
    let cold = t.elapsed();
    let mut warm = vec![];
    for _ in 0..30 {
        let t = Instant::now();
        c.check(
            &s,
            &mut cache,
            Opts {
                frame,
                ..Default::default()
            },
        );
        warm.push(t.elapsed());
    }
    warm.sort();
    let text = r.text();
    println!(
        "{text}\n-- cold {cold:.1?}, warm {:.1?} (best {:.1?}), {} objects, ~{} tokens",
        warm[15],
        warm[0],
        s.objects.len(),
        kiln_check::tokens(&text)
    );
    if a.iter().any(|x| x == "-v") {
        c.time = true;
        c.check(
            &s,
            &mut cache,
            Opts {
                frame,
                ..Default::default()
            },
        );
        c.time = false;
        let v = c.look(&s, &mut cache, frame);
        println!("{v}");
        for f in &r.findings {
            println!(
                "[{:.0}] {} {:?}: {}",
                f.gain,
                f.rule,
                f.names.iter().take(6).collect::<Vec<_>>(),
                f.why
            );
            f.fix
                .iter()
                .take(6)
                .for_each(|l| println!("    {}", l.chars().take(220).collect::<String>()));
        }
    }
    if let Some(i) = a.iter().position(|x| x == "-o") {
        let all = kiln_check::pick(&r, "all").expect("all");
        let t = kiln_check::apply(&s, &kiln_check::lines(&all)).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(&a[i + 1], kiln_lang::print(&t)).expect("write");
        println!(
            "after: {}",
            c.check(
                &t,
                &mut cache,
                Opts {
                    frame,
                    ..Default::default()
                }
            )
            .text()
        );
    }
}
