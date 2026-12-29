// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `glass <picture>..`: what the lens and the film add to them, in raw numbers. Pictures that Kiln made with a known `comp .. grain` and
//! `comp .. lens` gave the tables in `glass.rs` this way.
use kiln_io::seen::whole;
use kiln_ref::glass::{fringes, said, spread, Glass};

fn main() -> Result<(), String> {
    for f in std::env::args().skip(1) {
        let s = whole(std::path::Path::new(&f))?;
        let g = Glass::of(&s);
        let part = spread(&s).map(|[one, two, four, tint]| format!("{:.4} stops, {:.3} of its power left in 2 x 2, {:.3} in 4 x 4, colours {:.3} of the grey", one.sqrt(), two / one, four / one, tint / two));
        println!("{f}: noise {}; fringes {:.2?}, told {:?}; corners {:?}; {}", part.unwrap_or("unknown".into()), fringes(&s), g.fringe, g.corners, said(&[&g]).join("; "));
    }
    Ok(())
}
