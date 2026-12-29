//! Water for Kiln: [`ocean`] is the open sea (a wind spectrum, four FFT bands), [`wave`] the shape of a big wave that
//! rises, throws its lip and closes to a tube, with its foam, [`sheet`] the mesh of both as a camera sees it, and
//! [`spray`] the drops and the mist that fly off. [`ride`] is for things that float on it, [`wake`] for what they leave behind.
//!
//! Everything is a function of time: any frame can be made directly and is the same whichever frame came first.

pub mod fft;
pub mod noise;
pub mod ocean;
pub mod ride;
pub mod sheet;
pub mod spray;
pub mod wake;
pub mod wave;
