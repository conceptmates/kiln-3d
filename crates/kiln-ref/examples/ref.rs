// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `kiln ref` without the rest of Kiln: `cargo run --release -p kiln-ref --example ref -- real.mp4 [vs=mine.mp4]`.

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let t = std::time::Instant::now();
    let say = |s: &str| eprintln!("{:5.1} s  {s}", t.elapsed().as_secs_f32());
    match kiln_ref::Ask::parse(&words).and_then(|a| kiln_ref::run(&a, std::path::Path::new("."), &say)) {
        Ok(a) => println!("{}", a.text),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
