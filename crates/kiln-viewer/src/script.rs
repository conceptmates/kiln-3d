//! Viewer scripts: one step per line, `#` comments. Agents use them to "look through the viewer" headless.
//!
//! ```text
//! size 1920 1080          render size
//! orbit 90 [pitch]        turn the viewer camera (degrees)
//! spin 360 120            turn 360 degrees over 120 rendered frames
//! pan 40 -10              drag by pixels
//! zoom 1.5                move 1.5x closer
//! frame 30 | step -1      jump / step on the timeline
//! play 60                 render the next 60 frames
//! cam scene|viewer|home   which camera ("home" resets the viewer camera)
//! mode fast | mode pt 64  render mode (pt spp)
//! edit "old" "new"        replace text in the .kiln on disk like an agent save; waits for the live reload
//! click 640 360           select what is at this pixel (nothing there: nothing is selected)
//! select Table            select by name
//! move 0.5 0 0            move the selection by metres in the world; written to the .kiln as one line
//! turn 15 | grow 1.2      turn it by degrees around the vertical axis | size it by a factor
//! tool move|turn|size     what a drag does
//! drag 640 360 700 380 [up]  drag the selection from pixel to pixel (up: up and down)
//! set power 300           set a slider of the selection (its label in the panel)
//! key                     set a key at this frame for what the tool changes (place, turn or size)
//! undo | redo             take back the viewer's last change | make it again
//! wait 500                milliseconds
//! shot [name]             dump a PNG
//! capture file.png         grab the screen after the frame is presented (window: screencapture on macOS,
//!                         `import -window root` on X11; headless: the rendered frame)
//! ```

use crate::edit::Tool;

/// Camera choice of a `cam` step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CamSel {
    Scene,
    Viewer,
    Home,
}

/// One script step.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Size(u32, u32),
    Orbit {
        yaw: f64,
        pitch: f64,
    },
    Spin {
        yaw: f64,
        frames: u32,
    },
    Pan {
        dx: f64,
        dy: f64,
    },
    Zoom(f64),
    Frame(i64),
    Step(i64),
    Play(u32),
    Cam(CamSel),
    /// `None` = fast, `Some(spp)` = pt.
    Mode(Option<u32>),
    Edit {
        old: String,
        new: String,
    },
    Click([f64; 2]),
    Select(String),
    Tool(Tool),
    /// Move by metres, turn by degrees or size by a factor.
    Nudge(Tool, [f64; 3]),
    Drag {
        from: [f64; 2],
        to: [f64; 2],
        up: bool,
    },
    Set(String, f64),
    Key,
    /// `true` = redo.
    Undo(bool),
    Wait(u64),
    Shot(Option<String>),
    Capture(String),
}

impl Step {
    /// The step's keyword.
    ///
    /// ```
    /// assert_eq!(kiln_viewer::script::Step::Zoom(2.0).name(), "zoom");
    /// ```
    pub fn name(&self) -> &'static str {
        match self {
            Step::Size(..) => "size",
            Step::Orbit { .. } => "orbit",
            Step::Spin { .. } => "spin",
            Step::Pan { .. } => "pan",
            Step::Zoom(_) => "zoom",
            Step::Frame(_) => "frame",
            Step::Step(_) => "step",
            Step::Play(_) => "play",
            Step::Cam(_) => "cam",
            Step::Mode(_) => "mode",
            Step::Edit { .. } => "edit",
            Step::Click(_) => "click",
            Step::Select(_) => "select",
            Step::Tool(_) => "tool",
            Step::Nudge(Tool::Move, _) => "move",
            Step::Nudge(Tool::Turn, _) => "turn",
            Step::Nudge(Tool::Size, _) => "grow",
            Step::Drag { .. } => "drag",
            Step::Set(..) => "set",
            Step::Key => "key",
            Step::Undo(false) => "undo",
            Step::Undo(true) => "redo",
            Step::Wait(_) => "wait",
            Step::Shot(_) => "shot",
            Step::Capture(_) => "capture",
        }
    }

    /// Whether the step ends with a dumped PNG (`size`, `tool` and `wait` do not).
    ///
    /// ```
    /// use kiln_viewer::script::Step;
    /// assert!(Step::Frame(3).dumps() && !Step::Wait(10).dumps());
    /// ```
    pub fn dumps(&self) -> bool {
        !matches!(
            self,
            Step::Size(..) | Step::Tool(_) | Step::Wait(_) | Step::Capture(_)
        )
    }
}

/// A parsed step and its 1-based line number.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub line: usize,
    pub step: Step,
}

/// Split a line into words; `"..."` keeps spaces, `\"` and `\\` escape inside quotes.
///
/// ```
/// let t = kiln_viewer::script::tokens(r#"edit "a b" "c\"d""#).unwrap();
/// assert_eq!(t, ["edit", "a b", "c\"d"]);
/// ```
pub fn tokens(line: &str) -> Result<Vec<String>, String> {
    let mut out = vec![];
    let mut it = line.chars().peekable();
    while let Some(&c) = it.peek() {
        if c.is_whitespace() {
            it.next();
        } else if c == '"' {
            it.next();
            let mut s = String::new();
            loop {
                match it.next() {
                    None => return Err("unclosed quote".into()),
                    Some('"') => break,
                    Some('\\') => match it.next() {
                        Some(e) => s.push(e),
                        None => return Err("unclosed quote".into()),
                    },
                    Some(ch) => s.push(ch),
                }
            }
            out.push(s);
        } else {
            let mut s = String::new();
            while let Some(&ch) = it.peek() {
                if ch.is_whitespace() {
                    break;
                }
                s.push(ch);
                it.next();
            }
            out.push(s);
        }
    }
    Ok(out)
}

fn num<T: std::str::FromStr>(t: Option<&String>, what: &str) -> Result<T, String> {
    let s = t.ok_or_else(|| format!("missing {what}"))?;
    s.parse().map_err(|_| format!("bad {what} '{s}'"))
}

fn step(t: &[String]) -> Result<Step, String> {
    let kw = t[0].to_ascii_lowercase();
    let a = t.get(1);
    let b = t.get(2);
    let s = match kw.as_str() {
        "size" | "res" => {
            if let Some((w, h)) = a.and_then(|v| v.split_once('x')) {
                Step::Size(
                    num(Some(&w.to_string()), "width")?,
                    num(Some(&h.to_string()), "height")?,
                )
            } else {
                Step::Size(num(a, "width")?, num(b, "height")?)
            }
        }
        "orbit" => Step::Orbit {
            yaw: num(a, "yaw degrees")?,
            pitch: if b.is_some() {
                num(b, "pitch degrees")?
            } else {
                0.0
            },
        },
        "spin" => Step::Spin {
            yaw: num(a, "yaw degrees")?,
            frames: num::<u32>(b, "frames")?.max(1),
        },
        "pan" => Step::Pan {
            dx: num(a, "dx")?,
            dy: num(b, "dy")?,
        },
        "zoom" => {
            let f: f64 = num(a, "factor")?;
            if !(f > 0.0 && f.is_finite()) {
                return Err("zoom factor must be > 0".into());
            }
            Step::Zoom(f)
        }
        "frame" => Step::Frame(num(a, "frame")?),
        "step" => Step::Step(if a.is_some() { num(a, "frames")? } else { 1 }),
        "play" => Step::Play(num::<u32>(a, "frames")?.max(1)),
        "cam" | "camera" => Step::Cam(match a.map(|s| s.as_str()) {
            Some("scene") => CamSel::Scene,
            Some("viewer") => CamSel::Viewer,
            Some("home") => CamSel::Home,
            _ => return Err("cam needs scene, viewer or home".into()),
        }),
        "mode" => match a.map(|s| s.as_str()) {
            Some("fast") => Step::Mode(None),
            Some("pt") => Step::Mode(Some(if b.is_some() {
                num::<u32>(b, "spp")?.max(1)
            } else {
                64
            })),
            _ => return Err("mode needs fast or pt [spp]".into()),
        },
        "edit" => match (a, b) {
            (Some(o), Some(n)) if !o.is_empty() => Step::Edit {
                old: o.clone(),
                new: n.clone(),
            },
            _ => return Err("edit needs \"old text\" \"new text\"".into()),
        },
        "click" => Step::Click([num(a, "x")?, num(b, "y")?]),
        "select" => Step::Select(a.cloned().ok_or("select needs a name")?),
        "tool" => Step::Tool(match a.map(|s| s.as_str()) {
            Some("move") => Tool::Move,
            Some("turn") => Tool::Turn,
            Some("size") => Tool::Size,
            _ => return Err("tool needs move, turn or size".into()),
        }),
        "move" => Step::Nudge(
            Tool::Move,
            [num(a, "x")?, num(b, "y")?, num(t.get(3), "z")?],
        ),
        "turn" => Step::Nudge(Tool::Turn, [num(a, "degrees")?, 0.0, 0.0]),
        "grow" => {
            let f: f64 = num(a, "factor")?;
            if !(f > 0.0 && f.is_finite()) {
                return Err("grow factor must be > 0".into());
            }
            Step::Nudge(Tool::Size, [f, 0.0, 0.0])
        }
        "drag" => Step::Drag {
            from: [num(a, "x")?, num(b, "y")?],
            to: [num(t.get(3), "x")?, num(t.get(4), "y")?],
            up: match t.get(5).map(|s| s.as_str()) {
                None => false,
                Some("up") => true,
                Some(w) => return Err(format!("drag ends with up or nothing, not '{w}'")),
            },
        },
        "set" => Step::Set(
            a.cloned().ok_or("set needs a slider and a value")?,
            num(b, "value")?,
        ),
        "key" => Step::Key,
        "undo" => Step::Undo(false),
        "redo" => Step::Undo(true),
        "wait" => Step::Wait(num(a, "milliseconds")?),
        "shot" => Step::Shot(a.cloned()),
        "capture" => Step::Capture(a.cloned().ok_or("capture needs a file name")?),
        other => return Err(format!("unknown step '{other}'")),
    };
    Ok(s)
}

/// Parse a script. Errors are `line N: message`.
///
/// ```
/// let s = kiln_viewer::script::parse("# demo\norbit 90\nframe 30\nmode pt 16\n").unwrap();
/// assert_eq!(s.len(), 3);
/// assert_eq!(s[1].line, 3);
/// assert!(kiln_viewer::script::parse("fly 3").unwrap_err().starts_with("line 1:"));
/// ```
pub fn parse(src: &str) -> Result<Vec<Line>, String> {
    let mut out = vec![];
    for (i, raw) in src.lines().enumerate() {
        let l = raw.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let t = tokens(l).map_err(|e| format!("line {}: {e}", i + 1))?;
        let s = step(&t).map_err(|e| format!("line {}: {e}", i + 1))?;
        out.push(Line {
            line: i + 1,
            step: s,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_step() {
        let src = "size 640x360\nsize 320 180\norbit 90 -10\nspin 360 12\npan 4 -2\nzoom 1.5\nframe 30\nstep -2\n\
                   step\nplay 5\ncam viewer\nmode pt\nmode fast\nedit \"a=1\" \"a=2\"\nwait 20\nshot hero\ncapture w.png\n";
        let s = parse(src).unwrap();
        let names: Vec<_> = s.iter().map(|l| l.step.name()).collect();
        assert_eq!(
            names,
            [
                "size", "size", "orbit", "spin", "pan", "zoom", "frame", "step", "step", "play",
                "cam", "mode", "mode", "edit", "wait", "shot", "capture"
            ]
        );
        assert_eq!(s[0].step, Step::Size(640, 360));
        assert_eq!(s[8].step, Step::Step(1));
        assert_eq!(s[11].step, Step::Mode(Some(64)));
        assert_eq!(
            s[13].step,
            Step::Edit {
                old: "a=1".into(),
                new: "a=2".into()
            }
        );
    }

    #[test]
    fn parses_the_edit_steps() {
        let src = "click 3 4\nselect \"My Lamp\"\ntool turn\nmove 1 0 -0.5\nturn 15\ngrow 1.2\ndrag 1 2 3 4 up\nset power 300\nkey\nundo\nredo\n";
        let s = parse(src).unwrap();
        let names: Vec<_> = s.iter().map(|l| l.step.name()).collect();
        assert_eq!(
            names,
            [
                "click", "select", "tool", "move", "turn", "grow", "drag", "set", "key", "undo",
                "redo"
            ]
        );
        assert_eq!(s[1].step, Step::Select("My Lamp".into()));
        assert_eq!(s[3].step, Step::Nudge(Tool::Move, [1.0, 0.0, -0.5]));
        assert_eq!(
            s[6].step,
            Step::Drag {
                from: [1.0, 2.0],
                to: [3.0, 4.0],
                up: true
            }
        );
        assert_eq!(parse("move 1 2").unwrap_err(), "line 1: missing z");
    }

    #[test]
    fn errors_name_the_line() {
        assert_eq!(
            parse("\n\nzoom 0").unwrap_err(),
            "line 3: zoom factor must be > 0"
        );
        assert_eq!(parse("edit \"x").unwrap_err(), "line 1: unclosed quote");
        assert_eq!(
            parse("cam left").unwrap_err(),
            "line 1: cam needs scene, viewer or home"
        );
    }
}
