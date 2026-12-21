//! Structured errors in the kiln-mcp style: `CODE: msg; hint: h`.
use std::fmt;

/// Every error the host returns: a stable code, a message and a fix hint.
///
/// Codes: `E_MANIFEST` `E_NOT_FOUND` `E_ARG` `E_SEL` `E_ABI` `E_LOAD` `E_TIMEOUT` `E_MEMORY`
/// `E_TRAP` `E_CRASH` `E_PLUGIN` `E_OUTPUT` `E_CAP` `E_EDIT` `E_IO` `E_INSTALL`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginError {
    pub code: &'static str,
    pub msg: String,
    pub hint: String,
}

impl PluginError {
    /// New error.
    ///
    /// ```
    /// let e = kiln_plugin::PluginError::new("E_ARG", "count must be >= 1", "pass count=2");
    /// assert_eq!(e.to_string(), "E_ARG: count must be >= 1; hint: pass count=2");
    /// ```
    pub fn new(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> Self {
        PluginError {
            code,
            msg: msg.into(),
            hint: hint.into(),
        }
    }

    /// The error as a JSON object `{code, msg, hint}`.
    ///
    /// ```
    /// let e = kiln_plugin::PluginError::new("E_CAP", "m", "h");
    /// assert_eq!(e.to_json()["code"], "E_CAP");
    /// ```
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({"code": self.code, "msg": self.msg, "hint": self.hint})
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.msg)?;
        if !self.hint.is_empty() {
            write!(f, "; hint: {}", self.hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for PluginError {}

/// A list of errors, rendered one per line, at most 5 then `+N more` (kiln-mcp style).
///
/// ```
/// use kiln_plugin::{PluginError, render_errors};
/// let errs: Vec<_> = (0..7).map(|i| PluginError::new("E_EDIT", format!("bad {i}"), "")).collect();
/// let s = render_errors(&errs);
/// assert_eq!(s.lines().count(), 6);
/// assert!(s.ends_with("+2 more"));
/// ```
pub fn render_errors(errs: &[PluginError]) -> String {
    let mut out: Vec<String> = errs.iter().take(5).map(|e| e.to_string()).collect();
    if errs.len() > 5 {
        out.push(format!("+{} more", errs.len() - 5));
    }
    out.join("\n")
}

/// Shorthand: one error in a vector.
pub(crate) fn e1(
    code: &'static str,
    msg: impl Into<String>,
    hint: impl Into<String>,
) -> Vec<PluginError> {
    vec![PluginError::new(code, msg, hint)]
}
