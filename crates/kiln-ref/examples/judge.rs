// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `judge <folder> [sheets]`: how far lens and tilt are off on pictures whose camera is known (the numbers of docs/REF.md). The
//! folder holds `<name>.jpg` and a `truth.json`: `{"<name>": {"fov": degrees wide, "pitch": + looks up, "roll": + leans to the
//! right}}`. `sheets`: a folder for each picture beside its depth and sky; it keeps what the networks said, so that the next time is quick.
use kiln_io::seen::{load, At};
use kiln_ref::eye::{self, Eye};
use kiln_ref::scan::Scan;
use kiln_ref::sheet;
use std::path::Path;
use std::time::Instant;

/// Name, middle, worst tenth and average of these errors.
fn said(name: &str, v: &[f64]) {
    let mut a: Vec<f64> = v.iter().map(|x| x.abs()).collect();
    a.sort_unstable_by(f64::total_cmp);
    let rank = |q: f64| a.get(((a.len().max(1) - 1) as f64 * q).round() as usize).copied().unwrap_or(f64::NAN);
    println!("{name:<34} of {:>3}: {:5.2} in the middle, {:5.2} worst tenth, {:+5.2} on average", v.len(), rank(0.5), rank(0.9), v.iter().sum::<f64>() / v.len().max(1) as f64);
}

fn main() -> Result<(), String> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let dir = Path::new(words.first().ok_or("judge <folder> [sheets]")?);
    let truth: serde_json::Map<String, serde_json::Value> =
        std::fs::read_to_string(dir.join("truth.json")).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))?;
    let mut nets = None;
    let (mut lens, mut tilt, mut roll) = ([vec![], vec![], vec![]], [vec![], vec![], vec![], vec![]], [vec![], vec![], vec![], vec![]]);
    let (mut time, mut asked, mut rows) = (0.0, 0, vec![]);
    let kept = Path::new(words.get(1).map_or(".", String::as_str)).join("raw");
    std::fs::create_dir_all(&kept).map_err(|e| e.to_string())?;
    for (name, t) in &truth {
        let true_ = |k: &str| t[k].as_f64().unwrap_or(f64::NAN);
        let path = dir.join(format!("{name}.jpg"));
        let p = load(&path, At(None))?.remove(0);
        let of = serde_json::json!(name);
        let mut scan = Scan::open(&kept.join(name), &of).map_or_else(|| Scan::new(&path, None, None, &|_| {}), Ok)?;
        if scan.parts[0].raw.is_none() {
            let n = match &mut nets {
                Some(n) => n,
                none => none.insert(eye::nets(&|t| eprintln!("{t}"))?),
            };
            let begin = Instant::now();
            scan.ask(n, std::slice::from_ref(&p), &|_| {})?;
            time += begin.elapsed().as_secs_f64();
            asked += 1;
            scan.save(&kept.join(name), &of)?;
        }
        let raw = scan.parts[0].raw.as_ref().ok_or("no answer")?;
        let [mm, off] = raw.lens(p.w, p.h);
        let both = eye::fov(mm, p.w, p.h);
        let own = raw.sight.stance(None);
        for (v, fov) in lens.iter_mut().zip([own.map(|s| s.fov), Some(raw.depth.fov), Some(both)]) {
            v.extend(fov.map(|f| f64::from(f) - true_("fov")));
        }
        let e = Eye::of(raw, &p, mm)?;
        let ups = [raw.sight.stance(Some(both)).map(|s| s.up), e.floor.map(|f| f.up), Some(e.up), raw.sight.stance(Some(true_("fov") as f32)).map(|s| s.up)];
        let mut line = format!("{name:<28} lens {:5.1} true {:5.1} (off {:2.0}%)", both, true_("fov"), off * 100.0);
        for (i, up) in ups.iter().enumerate() {
            let Some([r, u, a]) = up else { continue };
            let d = [a.asin().to_degrees() - true_("pitch"), (-r).atan2(*u).to_degrees() - true_("roll")];
            tilt[i].push(d[0]);
            roll[i].push(d[1]);
            line += &format!(" | {} {:+.1} {:+.1}", ["lines", "ground", "both", "true lens"][i], d[0], d[1]);
        }
        println!("{line} | sky {:.0}%, ground {:.0}%", e.sky() * 100.0, e.floor.map_or(0.0, |f| f.share) * 100.0);
        if words.len() > 1 {
            let w = 480;
            let h = w * p.h / p.w;
            rows.push((name.to_uppercase().replace('_', " "), vec![sheet::picture(&p, w, h), sheet::depth(&e.deep.z, e.deep.w, e.deep.h, w, h, &e.fields(), sheet::reach(&e.deep.z))]));
        }
    }
    println!("\n{:.2} s a picture for both networks, {asked} asked now", time / f64::from(asked.max(1)));
    for (v, n) in lens.iter().zip(["GeoCalib", "Depth Anything 3", "both"]) {
        said(&format!("degrees wide, {n}"), v);
    }
    for (k, n) in ["lines of the picture (GeoCalib)", "ground in the depth", "both", "lines, true lens"].iter().enumerate() {
        said(&format!("tilt, {n}"), &tilt[k]);
        said(&format!("roll, {n}"), &roll[k]);
    }
    if let Some(to) = words.get(1) {
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        for (i, p) in sheet::pages(&rows).iter().enumerate() {
            std::fs::write(Path::new(to).join(format!("sky_{}.jpg", i + 1)), p.jpeg(85)?).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
