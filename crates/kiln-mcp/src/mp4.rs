//! Minimal MP4 reader: codec, size, fps, frame count and encoder of the first video track, so a
//! render reply states what it wrote (agent test v2 ran ffprobe after every final render; v7
//! still did, 7 times, for the size and the encoder name the reply left out).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// First video track of an MP4: codec, frames per second, frame count, size and the encoder
/// name ffmpeg stores in the sample entry (what ffprobe shows as the stream's `encoder` tag).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Info {
    pub codec: String,
    pub fps: f64,
    pub frames: u32,
    pub w: u16,
    pub h: u16,
    pub encoder: String,
}

impl Info {
    /// `h264 1920x1080 30fps 60f encoder=h264_nvenc` (size and encoder when the file has them).
    ///
    /// ```
    /// let i = kiln_mcp::mp4::Info { codec: "h264".into(), fps: 30.0, frames: 60, ..Default::default() };
    /// assert_eq!(i.short(), "h264 30fps 60f");
    /// let i = kiln_mcp::mp4::Info { codec: "hevc".into(), fps: 29.97, frames: 60, w: 1920, h: 1080,
    ///     encoder: "Lavc62.11.100 hevc_nvenc".into() };
    /// assert_eq!(i.short(), "hevc 1920x1080 29.97fps 60f encoder=hevc_nvenc");
    /// ```
    pub fn short(&self) -> String {
        let fps = if (self.fps - self.fps.round()).abs() < 0.005 {
            format!("{}", self.fps.round() as i64)
        } else {
            format!("{:.2}", self.fps)
        };
        let size = if self.w > 0 {
            format!(" {}x{}", self.w, self.h)
        } else {
            String::new()
        };
        // `Lavc62.11.100 h264_nvenc`: the encoder is the last word
        let enc = match self.encoder.split_whitespace().last() {
            Some(e) => format!(" encoder={e}"),
            None => String::new(),
        };
        format!("{}{size} {fps}fps {}f{enc}", self.codec, self.frames)
    }
}

/// First audio track of an MP4: codec, sample rate, channels and duration.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AudioInfo {
    pub codec: String,
    pub rate: u32,
    pub channels: u16,
    pub secs: f64,
}

impl AudioInfo {
    /// `aac 48kHz stereo 10s`.
    ///
    /// ```
    /// let a = kiln_mcp::mp4::AudioInfo { codec: "aac".into(), rate: 48000, channels: 2, secs: 10.0 };
    /// assert_eq!(a.short(), "aac 48kHz stereo 10s");
    /// ```
    pub fn short(&self) -> String {
        let ch = match self.channels {
            1 => "mono".to_string(),
            2 => "stereo".to_string(),
            n => format!("{n}ch"),
        };
        let r = self.rate as f64 / 1000.0;
        let rate = if r.fract() == 0.0 {
            format!("{r:.0}")
        } else {
            format!("{r:.1}")
        };
        let s = (self.secs * 100.0).round() / 100.0;
        format!("{} {rate}kHz {ch} {}s", self.codec, s)
    }
}

/// The audio track of an MP4 (reads only the `moov` box).
///
/// ```
/// assert!(kiln_mcp::mp4::audio(std::path::Path::new("no-such.mp4")).is_none());
/// ```
pub fn audio(path: &Path) -> Option<AudioInfo> {
    moov_audio(&read_moov(path)?)
}

fn moov_audio(b: &[u8]) -> Option<AudioInfo> {
    children(b)
        .into_iter()
        .filter(|(t, _)| t == b"trak")
        .find_map(|(_, trak)| {
            let mdia = child(trak, &[b"mdia"])?;
            if child(mdia, &[b"hdlr"])?.get(8..12)? != b"soun" {
                return None;
            }
            let mdhd = child(mdia, &[b"mdhd"])?;
            let (scale, dur) = if mdhd.first()? == &1 {
                (be32(mdhd, 20)?, be64(mdhd, 24)?)
            } else {
                (be32(mdhd, 12)?, u64::from(be32(mdhd, 16)?))
            };
            let stsd = child(mdia, &[b"minf", b"stbl", b"stsd"])?;
            let fourcc = stsd.get(12..16)?;
            // audio sample entry body (from stsd[16]): channel count at 16, rate (16.16) at 24
            let channels = stsd
                .get(16 + 16..16 + 18)
                .map(|x| u16::from_be_bytes([x[0], x[1]]))
                .unwrap_or(0);
            let rate = be32(stsd, 16 + 24).map(|r| r >> 16).unwrap_or(0);
            let codec = match fourcc {
                b"mp4a" => "aac".to_string(),
                b"Opus" => "opus".to_string(),
                b"ac-3" => "ac3".to_string(),
                x => String::from_utf8_lossy(x).into_owned(),
            };
            Some(AudioInfo {
                codec,
                rate: if rate > 0 { rate } else { scale },
                channels,
                secs: dur as f64 / f64::from(scale.max(1)),
            })
        })
}

/// Reads only the `moov` box of the file (seeking past the media data).
///
/// ```
/// assert!(kiln_mcp::mp4::info(std::path::Path::new("no-such.mp4")).is_none());
/// ```
pub fn info(path: &Path) -> Option<Info> {
    moov(&read_moov(path)?)
}

fn read_moov(path: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let mut pos = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos)).ok()?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8]).ok()?;
        let (mut size, mut hl) = (u64::from(be32(&h, 0)?), 8u64);
        if size == 1 {
            f.read_exact(&mut h[8..16]).ok()?;
            size = u64::from_be_bytes(h[8..16].try_into().ok()?);
            hl = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < hl {
            return None;
        }
        if &h[4..8] == b"moov" {
            if size > 64 << 20 {
                return None;
            }
            let mut b = vec![0u8; (size - hl) as usize];
            f.read_exact(&mut b).ok()?;
            return Some(b);
        }
        pos += size;
    }
    None
}

/// The same from the bytes of a whole file.
///
/// ```
/// assert!(kiln_mcp::mp4::parse(b"not an mp4").is_none());
/// ```
pub fn parse(file: &[u8]) -> Option<Info> {
    children(file)
        .into_iter()
        .find(|(t, _)| t == b"moov")
        .and_then(|(_, b)| moov(b))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// `(type, payload)` of the boxes in `b`.
fn children(b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = vec![];
    let mut p = 0usize;
    while p + 8 <= b.len() {
        let Some(size) = be32(b, p) else { break };
        let t: [u8; 4] = b[p + 4..p + 8].try_into().unwrap_or_default();
        let (size, hl) = match size {
            0 => (b.len() - p, 8),
            1 => match be64(b, p + 8) {
                Some(s) => (s as usize, 16),
                None => break,
            },
            s => (s as usize, 8),
        };
        if size < hl || p + size > b.len() {
            break;
        }
        out.push((t, &b[p + hl..p + size]));
        p += size;
    }
    out
}

fn child<'a>(b: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    let mut cur = b;
    for t in path {
        cur = children(cur).into_iter().find(|(x, _)| x == *t)?.1;
    }
    Some(cur)
}

fn moov(b: &[u8]) -> Option<Info> {
    children(b)
        .into_iter()
        .filter(|(t, _)| t == b"trak")
        .find_map(|(_, trak)| {
            let mdia = child(trak, &[b"mdia"])?;
            if child(mdia, &[b"hdlr"])?.get(8..12)? != b"vide" {
                return None;
            }
            let mdhd = child(mdia, &[b"mdhd"])?;
            let (scale, dur) = if mdhd.first()? == &1 {
                (be32(mdhd, 20)?, be64(mdhd, 24)?)
            } else {
                (be32(mdhd, 12)?, u64::from(be32(mdhd, 16)?))
            };
            let stbl = child(mdia, &[b"minf", b"stbl"])?;
            let stsd = child(stbl, &[b"stsd"])?;
            let fourcc = stsd.get(12..16)?;
            // visual sample entry body (from stsd[16]): width at 24, height at 26, compressor
            // name at 42 (length byte, then up to 31 bytes)
            let wh = |o: usize| {
                stsd.get(16 + o..18 + o)
                    .map(|x| u16::from_be_bytes([x[0], x[1]]))
            };
            let (w, h) = (wh(24).unwrap_or(0), wh(26).unwrap_or(0));
            let encoder = stsd
                .get(16 + 42)
                .and_then(|n| stsd.get(16 + 43..16 + 43 + (*n as usize).min(31)))
                .map(|x| String::from_utf8_lossy(x).trim().to_string())
                .unwrap_or_default();
            let frames = be32(child(stbl, &[b"stsz"])?, 8)?;
            let codec = match fourcc {
                b"avc1" | b"avc3" => "h264".to_string(),
                b"hvc1" | b"hev1" => "hevc".to_string(),
                b"av01" => "av1".to_string(),
                b"mp4v" => "mpeg4".to_string(),
                x => String::from_utf8_lossy(x).into_owned(),
            };
            // fps from the dominant frame delta (stts): the media duration also counts the edit
            // list and the last frame, so frames / duration read 29.03 for a 30 fps file
            let stts = child(stbl, &[b"stts"]);
            let mut best = (0u32, 0u32);
            if let Some(st) = stts {
                for i in 0..be32(st, 4).unwrap_or(0) as usize {
                    let (Some(c), Some(d)) = (be32(st, 8 + i * 8), be32(st, 12 + i * 8)) else {
                        break;
                    };
                    if c > best.0 {
                        best = (c, d);
                    }
                }
            }
            let secs = dur as f64 / f64::from(scale.max(1));
            let fps = if best.1 > 0 {
                f64::from(scale) / f64::from(best.1)
            } else if secs > 0.0 {
                f64::from(frames) / secs
            } else {
                0.0
            };
            Some(Info {
                codec,
                fps,
                frames,
                w,
                h,
                encoder,
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(t: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(t);
        v.extend_from_slice(body);
        v
    }

    fn track(handler: &[u8; 4], scale: u32, dur: u32, frames: u32) -> Vec<u8> {
        track_with(handler, scale, dur, frames, &[0u8; 8])
    }

    /// The visual sample entry ffmpeg writes: size at 24/26, compressor name at 42.
    fn avc1(w: u16, h: u16, name: &str) -> Vec<u8> {
        let mut b = vec![0u8; 24];
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([0u8; 14]);
        b.push(name.len() as u8);
        let mut n = name.as_bytes().to_vec();
        n.resize(31, 0);
        b.extend(n);
        b.extend([0u8; 4]);
        b
    }

    fn track_with(handler: &[u8; 4], scale: u32, dur: u32, frames: u32, entry: &[u8]) -> Vec<u8> {
        let mut mdhd = vec![0u8; 12];
        mdhd.extend(scale.to_be_bytes());
        mdhd.extend(dur.to_be_bytes());
        mdhd.extend([0u8; 4]);
        let mut hdlr = vec![0u8; 8];
        hdlr.extend(handler);
        hdlr.extend([0u8; 12]);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(bx(b"avc1", entry));
        let mut stsz = vec![0u8; 8];
        stsz.extend(frames.to_be_bytes());
        // one run of `frames` samples, each scale/30 long (30 fps), as ffmpeg writes it
        let mut stts = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stts.extend(frames.to_be_bytes());
        stts.extend((scale / 30).to_be_bytes());
        let stbl = bx(
            b"stbl",
            &[bx(b"stsd", &stsd), bx(b"stts", &stts), bx(b"stsz", &stsz)].concat(),
        );
        let mdia = [bx(b"mdhd", &mdhd), bx(b"hdlr", &hdlr), bx(b"minf", &stbl)].concat();
        bx(b"trak", &bx(b"mdia", &mdia))
    }

    #[test]
    fn reads_the_video_track_after_mdat() {
        let moov = bx(
            b"moov",
            &[
                track(b"soun", 48000, 96000, 94),
                // media duration 31744 = 62 frames' worth (padding): frames/duration = 29.03
                track(b"vide", 15360, 31744, 60),
            ]
            .concat(),
        );
        let file = [bx(b"ftyp", b"isom"), bx(b"mdat", &[7u8; 100]), moov].concat();
        let i = parse(&file).unwrap();
        assert_eq!(i.short(), "h264 30fps 60f");
        let m = children(&file)
            .into_iter()
            .find(|(t, _)| t == b"moov")
            .unwrap()
            .1;
        let a = moov_audio(m).unwrap();
        assert_eq!((a.secs, a.rate), (2.0, 48000));
        assert!(parse(&file[..40]).is_none());
    }

    /// v7: agents ran ffprobe 7 times for the size and encoder the reply left out.
    #[test]
    fn reads_size_and_encoder() {
        let e = avc1(1920, 1080, "Lavc62.11.100 h264_nvenc");
        let moov = bx(b"moov", &track_with(b"vide", 15360, 30720, 60, &e));
        let i = parse(&[bx(b"ftyp", b"isom"), moov].concat()).unwrap();
        assert_eq!(
            (i.w, i.h, i.encoder.as_str()),
            (1920, 1080, "Lavc62.11.100 h264_nvenc")
        );
        assert_eq!(i.short(), "h264 1920x1080 30fps 60f encoder=h264_nvenc");
    }
}
