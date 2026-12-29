//! Grey frames of a clip through ffmpeg.

use crate::Error;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Longest side the points are followed at, pixels.
const SIDE: usize = 1280;

/// An open clip: size on disk (upright), rate, and the size its frames come in.
pub struct Video {
    pub full: [usize; 2],
    pub fps: f64,
    pub w: usize,
    pub h: usize,
    child: Child,
}

fn run(tool: &str, e: std::io::Error) -> Error {
    Error::new("E_FFMPEG", format!("{tool}: {e}"), "install ffmpeg (kiln doctor)")
}

fn ratio(s: &str) -> Option<f64> {
    let (a, b) = s.split_once('/').unwrap_or((s, "1"));
    let v = a.parse::<f64>().ok()? / b.parse::<f64>().ok()?;
    (v.is_finite() && v > 0.0).then_some(v)
}

/// What a clip says of itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    /// Its size, upright.
    pub full: [usize; 2],
    pub fps: f64,
    /// Seconds, 0 when it does not say.
    pub long: f64,
    /// It has sound.
    pub sound: bool,
}

impl Clip {
    pub fn of(path: &Path) -> Result<Clip, Error> {
        if !path.is_file() {
            return Err(Error::new("E_IO", format!("no file {}", path.display()), ""));
        }
        let entries = "format=duration:stream=codec_type,width,height,avg_frame_rate,r_frame_rate:stream_side_data=rotation:stream_tags=rotate";
        let args = ["-v", "error", "-show_entries", entries, "-of", "json"];
        let o = Command::new("ffprobe").args(args).arg(path).output().map_err(|e| run("ffprobe", e))?;
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
        let first = |kind: &str| v["streams"].as_array().into_iter().flatten().find(|s| s["codec_type"] == kind);
        let s = first("video").unwrap_or(&serde_json::Value::Null);
        let (Some(w), Some(h)) = (s["width"].as_u64(), s["height"].as_u64()) else {
            return Err(Error::new("E_VIDEO", format!("{} has no video", path.display()), ""));
        };
        let rate = |k: &str| s[k].as_str().and_then(ratio);
        let fps = rate("avg_frame_rate").or(rate("r_frame_rate")).unwrap_or(30.0);
        // phones write 29.97 as something close to it when the rate wobbles
        let near = [24000.0 / 1001.0, 24.0, 25.0, 30000.0 / 1001.0, 30.0, 50.0, 60000.0 / 1001.0, 60.0];
        let fps = near.into_iter().find(|n| (n - fps).abs() < 0.012).unwrap_or(fps);
        let turn = s["side_data_list"].as_array().into_iter().flatten().find_map(|d| d["rotation"].as_f64());
        let turn = turn.or(s["tags"]["rotate"].as_str().and_then(|r| r.parse().ok())).unwrap_or(0.0);
        let full = match (turn / 90.0).round() as i64 % 2 {
            0 => [w as usize, h as usize],
            _ => [h as usize, w as usize],
        };
        let long = v["format"]["duration"].as_str().and_then(|t| t.parse().ok()).unwrap_or(0.0);
        Ok(Clip { full, fps, long, sound: first("audio").is_some() })
    }
}

impl Video {
    /// Open the frames `frames` (counted at the clip's rate; `None`: all).
    pub fn open(path: &Path, frames: Option<[usize; 2]>) -> Result<Video, Error> {
        let Clip { full, fps, .. } = Clip::of(path)?;
        let k = (SIDE as f64 / full[0].max(full[1]) as f64).min(1.0);
        let even = |n: usize| ((n as f64 * k / 2.0).round() as usize * 2).max(2);
        let (w, h) = (even(full[0]), even(full[1]));
        let cut = frames.map(|[a, b]| format!("trim=start_frame={a}:end_frame={},setpts=PTS-STARTPTS,", b + 1));
        let vf = format!("fps={fps},{}scale={w}:{h}:flags=area,format=gray", cut.unwrap_or_default());
        let child = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(path)
            .args(["-an", "-sn", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "gray", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| run("ffmpeg", e))?;
        Ok(Video { full, fps, w, h, child })
    }

    /// The next frame, 0..255; `None` at the end.
    pub fn frame(&mut self) -> Option<Vec<f32>> {
        let mut b = vec![0u8; self.w * self.h];
        self.child.stdout.as_mut()?.read_exact(&mut b).ok()?;
        Some(b.into_iter().map(f32::from).collect())
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
