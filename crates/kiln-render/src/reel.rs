//! The film of `world pano=drive.mp4`: the picture of the current frame on the dome and the ground.
use jolteon_gpu::{upload::kiln_with_mips, ResidentScene};
use jolteon_ir::Scene;
use kiln_io::pano::{Reel, SCREENS};
use std::collections::VecDeque;
use std::sync::Arc;
use std::thread::JoinHandle;

/// Sizes and pixels, with their smaller copies, of the two pictures.
type Screens = Result<[([u32; 2], Vec<u8>); 2], String>;

/// So many of the next pictures are read while a frame is drawn: reading one takes longer than a fast frame.
const AHEAD: usize = 2;

/// A film and the textures it is shown in.
pub(crate) struct Bound {
    reel: Arc<Reel>,
    textures: [Option<usize>; 2],
    next: VecDeque<(usize, JoinHandle<Screens>)>,
}

impl Bound {
    pub fn new(reel: Reel, s: &Scene) -> Bound {
        let of = |name: &str| s.materials.iter().find(|m| m.name == name)?.textures.base_color.map(|t| t as usize);
        Bound { reel: Arc::new(reel), textures: SCREENS.map(of), next: VecDeque::new() }
    }

    /// The number of the picture that belongs to a frame.
    pub fn index(&self, frame: f64) -> usize {
        self.reel.index(frame)
    }

    /// Put picture `i` on; `last` was shown before it.
    pub fn show(&mut self, i: usize, last: Option<usize>, to: &mut ResidentScene) -> Result<(), String> {
        let read = |i: usize| {
            let r = self.reel.clone();
            (i, std::thread::spawn(move || {
                let two = r.screens(i)?;
                Ok(two.map(|(w, h, px)| {
                    let size = [w as u32, h as u32];
                    (size, kiln_with_mips(px, size))
                }))
            }))
        };
        while self.next.front().is_some_and(|n| n.0 != i) {
            self.next.pop_front(); // another way through the film than thought
        }
        let (_, now) = self.next.pop_front().unwrap_or_else(|| read(i));
        // one picture says nothing about the next one, two in a row do
        if last.is_some_and(|l| l + 1 == i) {
            for k in i + 1 + self.next.len()..(i + 1 + AHEAD).min(self.reel.len()) {
                self.next.push_back(read(k));
            }
        }
        let now = now.join().map_err(|_| "a picture of the film cannot be read".to_string())??;
        for ((size, px), t) in now.iter().zip(self.textures) {
            if let Some(t) = t {
                to.write_texture(t, *size, px)?;
            }
        }
        Ok(())
    }
}
