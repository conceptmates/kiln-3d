//! Reply digest: what a review says once, and one edit that fixes it.
//!
//! Agent test v7 (K7, 8 runs): every Blender check repeated the whole review (colour rows,
//! motion ranges, every `!` line), replies grew, and agents still rendered every final with 1-4
//! items open. Product r2 saw the same glass line 8 times and never acted on it. [`Digest::apply`]
//! rewrites a reply so that:
//! - a `!` item, colour row or motion summary already shown, unchanged, is not repeated (it is
//!   counted in the `open:` line instead); a changed one shows again;
//! - the `⟨fix ...⟩` markers of [`crate::review::fix`] leave the lines and become one `fix:`
//!   block of edit lines, checked to apply, that resolves every open item it can in one `edit`.

use std::collections::HashSet;

const OPEN: &str = "⟨fix ";
const CLOSE: char = '⟩';

/// What earlier replies of this project showed.
#[derive(Debug, Default)]
pub struct Digest {
    seen: HashSet<String>,
    block: String,
}

/// A line without its fix markers, and the edit lines they held.
///
/// ```
/// let (l, f) = kiln_mcp::digest::split("! A swings 9°⟨fix amp A x=2⟩⟨fix amp B x=2⟩");
/// assert_eq!((l.as_str(), f), ("! A swings 9°", vec!["amp A x=2".to_string(), "amp B x=2".into()]));
/// ```
pub fn split(line: &str) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut fixes = vec![];
    let mut rest = line;
    while let Some(i) = rest.find(OPEN) {
        out += &rest[..i];
        let after = &rest[i + OPEN.len()..];
        match after.find(CLOSE) {
            Some(j) => {
                fixes.push(after[..j].trim().to_string());
                rest = &after[j + CLOSE.len_utf8()..];
            }
            None => {
                rest = after;
                break;
            }
        }
    }
    out += rest;
    (out, fixes)
}

/// A colour row's identity: name, colour name and flags, without hexes and saturations, so
/// render noise does not show an unchanged row again.
fn row_key(l: &str) -> String {
    let head = l.split(", col ").next().unwrap_or(l);
    let flags: Vec<&str> = l
        .match_indices(" ! ")
        .map(|(i, _)| &l[i..])
        .take(1)
        .collect();
    format!("{head}{}", flags.join(""))
}

/// The thing an edit line changes (`amp A`, `light Key`, `key Cam frame=59`): one fix per target.
fn target(edit: &str) -> String {
    let w: Vec<&str> = edit.split_whitespace().collect();
    match w.first().copied() {
        Some("key") => w.iter().take(3).copied().collect::<Vec<_>>().join(" "),
        // bone keys: one per bone and frame (an unwrap fix keys several frames of one bone)
        Some("pose") if w.get(2).is_some_and(|x| x.starts_with("frame=")) => {
            w.iter().take(3).copied().collect::<Vec<_>>().join(" ")
        }
        Some("bloom") => "bloom".into(),
        _ => w.iter().take(2).copied().collect::<Vec<_>>().join(" "),
    }
}

impl Digest {
    /// Forget what was shown (a scene was opened).
    pub fn reset(&mut self) {
        self.seen.clear();
        self.block.clear();
    }

    /// Rewrite reply `text`. `apply(edit)` says whether edit lines apply to the current scene.
    ///
    /// ```
    /// let mut d = kiln_mcp::digest::Digest::default();
    /// let r = "ok rev 2\nreview f0, as rendered (largest first):\n  A: red, col base=#ff0000 rendered=#ee1111 sat .9>.8\nmotion f0..9: A swings 9°\n! A swings 9°; a walk swings 45-60°⟨fix amp A x=5⟩\n! frame is nearly grey\nopen: 2 ! items above; fix them before the final render";
    /// let t = d.apply(r, &mut |_| true);
    /// assert!(t.contains("  A: red") && t.contains("! A swings 9°; a walk swings 45-60°\n"), "{t}");
    /// assert!(t.ends_with("open: 2 ! items; this edit fixes 1:\namp A x=5"), "{t}");
    /// // the same review again (another render, colours a hex apart): only the count
    /// let t = d.apply(&r.replace("#ee1111", "#ef1111"), &mut |_| true);
    /// assert_eq!(t, "ok rev 2\nopen: 2 ! items (2 unchanged, said before); the fix block above still applies");
    /// // a fix that does not apply stays on its line
    /// let mut d = kiln_mcp::digest::Digest::default();
    /// let t = d.apply("! A swings 9°⟨fix amp A x=5⟩", &mut |_| false);
    /// assert_eq!(t, "! A swings 9°; try: amp A x=5");
    /// ```
    pub fn apply(&mut self, text: &str, apply: &mut dyn FnMut(&str) -> bool) -> String {
        if !text.contains("! ") && !text.contains("\n  ") && !text.contains("motion f") {
            return text.to_string();
        }
        let mut out: Vec<String> = vec![];
        let mut fixes: Vec<String> = vec![];
        let (mut open, mut same) = (0, 0);
        let mut rows: Option<(String, Vec<String>)> = None;
        let mut fin = false;
        // an `open:` line only where a review ran (or fixes were found): other `!` lines, like
        // a pt-drop note, are said once without a count
        let reviewed = text
            .lines()
            .any(|l| l.starts_with("open: ") || l.starts_with("motion f"));
        let flush = |rows: &mut Option<(String, Vec<String>)>, out: &mut Vec<String>| {
            if let Some((h, r)) = rows.take() {
                if !r.is_empty() {
                    out.push(h);
                    out.extend(r);
                }
            }
        };
        for line in text.lines() {
            if line.starts_with("open: ") {
                continue;
            }
            if line.starts_with("! before you finish") {
                fin = true;
            }
            let (disp, fx) = split(line);
            if line.starts_with("review f") && line.contains("as rendered") {
                flush(&mut rows, &mut out);
                rows = Some((disp, vec![]));
                continue;
            }
            if let Some((_, r)) = rows.as_mut() {
                if disp.starts_with("  ") {
                    let k = row_key(&disp);
                    if disp.contains(" ! ") {
                        open += 1;
                    }
                    if self.seen.insert(k) {
                        r.push(disp);
                    } else if disp.contains(" ! ") {
                        same += 1;
                    }
                    continue;
                }
                flush(&mut rows, &mut out);
            }
            // per-object check rows flagged `! Name frame=..% .. dist=..` are state, not items
            let row = disp.contains(" frame=") && disp.contains(" dist=");
            let item = disp.starts_with("! ") && !disp.starts_with("! before you finish") && !row;
            let info = [
                "motion f",
                "walk: ",
                "morph ",
                "contact ",
                "subject ",
                "frame luma ",
                "note: ",
            ]
            .iter()
            .any(|p| disp.starts_with(p));
            if !item && !info {
                out.push(disp);
                continue;
            }
            if item {
                open += 1;
                for f in &fx {
                    if !fixes.iter().any(|g| target(g) == target(f)) {
                        fixes.push(f.clone());
                    }
                }
            }
            if !self.seen.insert(line.to_string()) {
                same += item as usize;
                continue;
            }
            let bad: Vec<&String> = fx.iter().filter(|f| !apply(f)).collect();
            let mut d = disp;
            if !bad.is_empty() {
                d += "; try: ";
                d += &bad
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join("; ");
            }
            out.push(d);
        }
        flush(&mut rows, &mut out);
        fixes.retain(|f| apply(f));
        if fixes.len() > 1 && !apply(&fixes.join("\n")) {
            // keep the longest prefix that applies together
            while fixes.len() > 1 && !apply(&fixes.join("\n")) {
                fixes.pop();
            }
        }
        if open > 0 && !fin && (reviewed || !fixes.is_empty()) {
            let mut l = format!("open: {open} ! item{}", if open == 1 { "" } else { "s" });
            if same > 0 {
                l += &format!(" ({same} unchanged, said before)");
            }
            let block = fixes.join("\n");
            if !block.is_empty() {
                if block == self.block {
                    l += "; the fix block above still applies";
                } else {
                    l += &format!("; this edit fixes {}:\n{block}", fixes.len());
                    self.block = block;
                }
            }
            out.push(l);
        } else if fin && !fixes.is_empty() {
            out.push(format!(
                "fix, then render the final again:\n{}",
                fixes.join("\n")
            ));
        }
        out.join("\n")
    }
}
