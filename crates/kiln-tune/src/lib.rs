//! # kiln-tune
//!
//! Finds, for each stretch of a film, the cheapest settings that people hardly tell from the plain ones. Knows no renderer and
//! no other Kiln crate: whoever draws implements [`Bench`].
//!
//! - [`knobs`]: what can be turned, how far, and what it may spoil
//! - [`people`]: how much worse people find one picture than another
//! - [`see`]: the measure, may a film frame be made this way
//! - [`stretch`]: which frames behave alike and get one setting
//! - [`places`]: which squares of a picture are judged
//! - [`steps`]: where one setting may change to the next without a jump
//! - [`notebook`]: `film.tune`, the result as text beside the scene
//! - [`time`]: seconds of a frame; tells them and chooses nothing
//! - [`search`]: all of it together
pub mod bench;
#[cfg(test)]
mod fake;
pub mod knobs;
pub mod notebook;
pub mod people;
pub mod places;
pub mod search;
pub mod see;
pub mod steps;
pub mod stretch;
pub mod time;

pub use bench::{Ask, Bench, Film, Got, Secs};
pub use knobs::{Facts, Knob, Set, KNOBS};
pub use notebook::Notebook;
pub use search::{ByHand, Plan};
pub use stretch::Row;

/// Goes up when the knobs, a limit, the measure or the look of a plain picture change: older notebooks are not used then.
pub const TUNE_VERSION: u32 = 2;

/// FNV-1a: stays the same in every build and on every machine.
pub fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
}

/// The `n`-th random number of a row that begins with `key`.
pub(crate) fn dice(key: u64, n: u64) -> u64 {
    let mut z = key.wrapping_add(n.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}
