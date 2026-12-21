//! Structured errors: a stable kind code plus a short message (agent-first output, PLAN §10.1).

use std::fmt;

/// What went wrong, as a stable machine-readable code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// No Vulkan ray-query GPU. Kiln never falls back to the CPU.
    NoGpu,
    /// The scene could not be read or converted.
    Load,
    /// The request is valid but this renderer cannot do it yet.
    Unsupported,
    /// A GPU call failed.
    Gpu,
    /// File or process I/O failed.
    Io,
    /// Video encoding failed.
    Encode,
    /// The caller passed something inconsistent (bad id, wrong array length, empty range).
    InvalidInput,
}

impl ErrorKind {
    /// Stable code, e.g. `E_NO_GPU`.
    pub fn code(self) -> &'static str {
        match self {
            ErrorKind::NoGpu => "E_NO_GPU",
            ErrorKind::Load => "E_LOAD",
            ErrorKind::Unsupported => "E_UNSUPPORTED",
            ErrorKind::Gpu => "E_GPU",
            ErrorKind::Io => "E_IO",
            ErrorKind::Encode => "E_ENCODE",
            ErrorKind::InvalidInput => "E_INPUT",
        }
    }
}

/// A renderer error: kind + message.
///
/// ```
/// use kiln_render::{ErrorKind, RenderError};
/// let e = RenderError::new(ErrorKind::NoGpu, "no Vulkan device");
/// assert_eq!(e.to_string(), "E_NO_GPU: no Vulkan device");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderError {
    pub kind: ErrorKind,
    pub message: String,
}

impl RenderError {
    /// Build an error of `kind`.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.kind.code(), self.message)
    }
}

impl std::error::Error for RenderError {}

/// Result with [`RenderError`].
pub type Result<T> = std::result::Result<T, RenderError>;

pub(crate) fn gpu_err(msg: impl Into<String>) -> RenderError {
    RenderError::new(ErrorKind::Gpu, msg)
}

pub(crate) fn input_err(msg: impl Into<String>) -> RenderError {
    RenderError::new(ErrorKind::InvalidInput, msg)
}

pub(crate) fn load_err(msg: impl Into<String>) -> RenderError {
    RenderError::new(ErrorKind::Load, msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable() {
        assert_eq!(ErrorKind::Gpu.code(), "E_GPU");
        assert_eq!(gpu_err("x").kind, ErrorKind::Gpu);
        assert_eq!(input_err("x").kind, ErrorKind::InvalidInput);
        assert_eq!(load_err("x").to_string(), "E_LOAD: x");
    }
}
