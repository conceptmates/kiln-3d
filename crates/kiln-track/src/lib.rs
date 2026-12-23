//! `kiln track`: how the camera of a real clip moved and which lens it had, as a `.kiln` camera with keys. The way it works is
//! in `DESIGN.md` next to this crate. CPU only; ffmpeg reads the clip.
//!
//! A clip that cannot be solved gives an error that says why, never a camera.

#![deny(unsafe_code)]

pub mod ba;
pub mod cli;
pub mod klt;
pub mod solve;
pub mod video;
pub mod world;

use std::fmt;

/// An error with a stable code; Display is `E_CODE: message; hint: ...`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub msg: String,
    pub hint: String,
}

impl Error {
    /// A new error.
    ///
    /// ```
    /// let e = kiln_track::Error::new("E_TRACK", "cannot solve, because it is dark", "film by day");
    /// assert_eq!(e.to_string(), "E_TRACK: cannot solve, because it is dark; hint: film by day");
    /// ```
    pub fn new(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> Error {
        Error { code, msg: msg.into(), hint: hint.into() }
    }

    /// The clip cannot be solved.
    pub fn no(because: impl fmt::Display, hint: impl Into<String>) -> Error {
        Error::new("E_TRACK", format!("cannot solve, because {because}"), hint)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.msg)?;
        match self.hint.is_empty() {
            true => Ok(()),
            false => write!(f, "; hint: {}", self.hint),
        }
    }
}

impl std::error::Error for Error {}
