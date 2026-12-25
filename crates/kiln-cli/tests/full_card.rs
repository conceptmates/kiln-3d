//! A card without room ends a render within seconds, with an exit code and the megabytes. (A Mac has one memory for all: it
//! swaps and refuses nothing.) A program of its own: nothing else draws while the card is full.
#![cfg(target_os = "linux")]
use kiln_comp::{Comp, Graph};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// On a machine with six times more work than cores a refused render took 5 to 13 seconds. One that hangs never ends.
const LIMIT: Duration = Duration::from_secs(60);

const FILE: &str = "kiln 1
scene demo
render mode=pt spp=1 res=1920x1080
timeline fps=24 frames=1..24
mat Red base=0.8,0.1,0.1
mesh box cube size=1
obj Box mesh=box mat=Red pos=0,0,0.5
cam Cam lens=35 pos=0,-6,1.5 rot=80,0,0
light Sun sun strength=3 rot=-50,0,30
comp glow glare type=bloom strength=0.3
comp soft blur size=9 in=glow
";

/// `kiln render` of the scene: did it work, and what it said. Stopped with a panic after `limit`.
fn render(dir: &Path, limit: Duration) -> (bool, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kiln"));
    c.args(["render", "a.kiln", "--frames", "1", "-o", "x.png"]).current_dir(dir).env("KILN_HOME", dir.join("home"));
    let t = Instant::now();
    let mut c = c.env_remove("KILN_KEEP").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    while c.try_wait().unwrap().is_none() {
        if t.elapsed() > limit {
            c.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let o = c.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
    assert!(o.status.code().is_some(), "still there after {limit:?}: {said}");
    (o.status.success(), said)
}

#[test]
fn a_full_card_ends_a_render_with_the_megabytes() {
    if std::env::var("KILN_REQUIRE_GPU").as_deref() != Ok("1") {
        return kiln_skip::skip("set KILN_REQUIRE_GPU=1 to run GPU tests");
    }
    let dir = std::env::temp_dir().join(format!("kiln-full-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("home")).unwrap();
    std::fs::write(dir.join("a.kiln"), FILE).unwrap();
    // with room: this one also prepares the kernels, which takes minutes the first time
    let (ok, said) = render(&dir, Duration::from_secs(1200));
    assert!(ok, "{said}");

    // copies of a picture of 64 MB until there is no room for another
    let mut c = Comp::new().unwrap();
    let one = c.upload(&vec![0.0; 2048 * 2048 * 4], 2048, 2048).unwrap();
    let mut held: Vec<_> = std::iter::from_fn(|| c.run_image(&Graph::default(), &one).ok()).collect();
    // the more is free, the later it ends: while the card is opened, with the scene, the picture, the denoiser, the compositor
    let (mut refused, mut wanted) = (0, 0);
    for free in (0..32).step_by(2) {
        let (ok, said) = render(&dir, LIMIT);
        println!("{} MB free: {ok} {said}", free * 64);
        if ok {
            break;
        }
        assert!(said.contains(" MB of the card free"), "{} MB free: {said}", free * 64);
        refused += 1;
        wanted += u32::from(said.contains(" MB wanted, "));
        held.truncate(held.len().saturating_sub(2));
    }
    assert!(refused > 1 && wanted > 0, "{refused} refused, {wanted} of them with the megabytes that were wanted");
    drop(held);
    assert!(render(&dir, LIMIT).0);
    let _ = std::fs::remove_dir_all(&dir);
}
