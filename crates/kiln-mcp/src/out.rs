//! Output rules (PLAN 10.1): compact text, capped and paged, structured errors.
use std::fmt;

/// Default output cap, bytes.
pub const CAP: usize = 2048;
/// Scene reads: one page holds a typical small scene (product_pbr is 2.2 KB).
pub const SCENE_CAP: usize = 4096;

/// A structured error: `{code, msg, at line:col, hint}`, printed as one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolError {
    pub code: &'static str,
    pub msg: String,
    pub at: Option<(usize, usize)>,
    pub hint: String,
}

impl ToolError {
    /// New error without a position.
    ///
    /// ```
    /// let e = kiln_mcp::out::ToolError::new("E_ARG", "bad frames '1..'", "use 0..59");
    /// assert_eq!(e.to_string(), "E_ARG: bad frames '1..'; hint: use 0..59");
    /// ```
    pub fn new(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> ToolError {
        ToolError {
            code,
            msg: msg.into(),
            at: None,
            hint: hint.into(),
        }
    }

    /// With a `line:col` position.
    ///
    /// ```
    /// let e = kiln_mcp::out::ToolError::new("E_PARSE", "unknown key 'colour'", "").at(2, 9);
    /// assert_eq!(e.to_string(), "E_PARSE at 2:9: unknown key 'colour'");
    /// ```
    pub fn at(mut self, line: usize, col: usize) -> ToolError {
        self.at = Some((line, col));
        self
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some((l, c)) = self.at {
            write!(f, " at {l}:{c}")?;
        }
        write!(f, ": {}", self.msg)?;
        if !self.hint.is_empty() {
            write!(f, "; hint: {}", self.hint)?;
        }
        Ok(())
    }
}

/// Errors as text: one per line, at most 5, then `+N more`.
///
/// ```
/// use kiln_mcp::out::*;
/// let e: Vec<ToolError> = (0..7).map(|i| ToolError::new("E_X", format!("e{i}"), "")).collect();
/// assert!(errors(&e).ends_with("+2 more"));
/// ```
pub fn errors(e: &[ToolError]) -> String {
    let mut v: Vec<String> = e.iter().take(5).map(|x| x.to_string()).collect();
    if e.len() > 5 {
        v.push(format!("+{} more", e.len() - 5));
    }
    v.join("\n")
}

/// Page `lines` from `cursor` under a byte cap; when lines remain, a last line
/// `more: cursor=N (+M lines)`.
///
/// ```
/// let lines: Vec<String> = (0..100).map(|i| format!("line {i}")).collect();
/// let p = kiln_mcp::out::page(&lines, 0, 60);
/// assert!(p.starts_with("line 0\n") && p.ends_with("more: cursor=8 (+92 lines)"));
/// assert!(kiln_mcp::out::page(&lines, 98, 60).ends_with("line 99"));
/// ```
pub fn page(lines: &[String], cursor: usize, cap: usize) -> String {
    let mut out = String::new();
    let mut i = cursor.min(lines.len());
    while i < lines.len() {
        let l = &lines[i];
        if !out.is_empty() && out.len() + l.len() + 1 > cap {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        if out.is_empty() && l.len() > cap {
            out.push_str(&clip(l, cap));
        } else {
            out.push_str(l);
        }
        i += 1;
    }
    if i < lines.len() {
        out.push_str(&format!("\nmore: cursor={i} (+{} lines)", lines.len() - i));
    }
    out
}

/// Cap text at `cap` bytes keeping head and tail, with a count of what was cut.
///
/// ```
/// let s = "x".repeat(5000);
/// let c = kiln_mcp::out::clip(&s, 100);
/// assert!(c.len() < 140 && c.contains("[4900 bytes cut]"));
/// let l = (0..200).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
/// let c = kiln_mcp::out::clip(&l, 300);
/// assert!(c.lines().all(|x| x.starts_with("line ") || x.ends_with("bytes cut]")), "{c}");
/// ```
pub fn clip(s: &str, cap: usize) -> String {
    if s.len() <= cap {
        return s.to_string();
    }
    let mut head = floor(s, cap * 2 / 3);
    let mut tail_start = ceil(s, s.len() - (cap - head));
    // cut at line ends when one is near, so no half line reads as a line of its own
    if let Some(p) = s[..head].rfind('\n').filter(|&p| p > head / 2) {
        head = p;
    }
    if let Some(q) = s[tail_start..]
        .find('\n')
        .filter(|&q| q < (s.len() - tail_start) / 2)
    {
        tail_start += q + 1;
    }
    format!(
        "{}\n[{} bytes cut]\n{}",
        &s[..head],
        tail_start - head,
        &s[tail_start..]
    )
}

fn floor(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// FNV-1a 64-bit hash (state file check).
///
/// ```
/// assert_eq!(kiln_mcp::out::fnv(""), 0xcbf29ce484222325);
/// ```
pub fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
