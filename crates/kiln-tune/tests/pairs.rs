//! The measure on real pictures: one noisy place in each of four frames of a film, 12 samples against 16, two sides each.
//! The numbers are what ColorVideoVDP 0.5.8 itself says of the judged middles.
use kiln_tune::see::{Harm, Numbers, Picture, View};

fn view(name: &str) -> View {
    let file = std::fs::File::open(format!("{}/tests/pairs/{name}.png", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let mut read = png::Decoder::new(std::io::BufReader::new(file)).read_info().unwrap();
    let mut px = vec![0; read.output_buffer_size().unwrap()];
    let info = read.next_frame(&mut px).unwrap();
    let (side, row) = (info.height as usize, info.line_size);
    let piece = |k: usize| Picture { width: side, rgb: (0..side).flat_map(|y| px[y * row + k * side * 3..][..side * 3].iter().copied()).collect() };
    View::of(&(0..info.width as usize / side).map(piece).collect::<Vec<_>>(), 1920)
}

#[test]
fn four_real_pairs() {
    let [a, b, c, d] = ["cheap_a", "cheap_b", "plain_a", "plain_b"].map(view);
    let s = Numbers::of(&[&a, &b], &[&c, &d], &[1.0; 4]).seen();
    // cheap a against plain b, cheap b against plain a, plain a against plain b
    let said = [[7.3216, 7.3354, 7.3811], [7.9549, 7.9950, 8.1494], [7.9668, 8.0787, 8.0653], [7.5127, 7.4560, 7.5586]].map(|[a, b, p]| p - (a + b) / 2.0);
    let [mean, worst] = [said.iter().sum::<f64>() / 4.0, said.into_iter().fold(0.0, f64::max)].map(|v| v * kiln_tune::see::limit::MOVING);
    assert!((s.lost - mean).abs() < 0.006 && (s.worst - worst).abs() < 0.006, "{s:?}, not {mean:.4} and {worst:.4}");
    assert!(s.by == Harm::Detail && s.known && s.bright < 0.2 && s.seen < 0.7, "{s:?}");
}
