//! A picture from anywhere as a surface or a sky: `mat M tex=https://..` or `tex=photo.jpg`, `world pano=https://..`. The
//! agent searches and decides; Kiln takes the link or file, measures it ([`kiln_io::photo`]) and says what it found.
//!
//! - The file goes to `assets/web/<number>/` with `CREDIT.txt`; `by= licence= page=` on the same line fill it in, and
//!   `PROJECT.kiln.md` lists it. It is kept upright, in sRGB and without what a camera writes into it (the place!). A surface
//!   uses a copy of at most [`USUAL`] pixels, `px=4096` for the one thing near the camera.
//! - `bright=` sets how bright a surface is on average; without it a material with a known word goes halfway to what
//!   that material usually has. It is the plain `base=` factor in the scene, the picture stays.
//! - A surface loses the soft fall-off of its light ([`photo::even`]); `even=off` keeps it. The photo itself stays beside it.
//! - Links: https only, one name with public addresses only, also after a redirect; the addresses that were checked are the
//!   ones that are used. At most [`MAX_BYTES`] and [`kiln_io::photo::MAX_PIXELS`]. The kind comes from the bytes; no name from the net
//!   becomes a path. `KILN_ASSETS_NET=off` turns downloads off.
pub use crate::assets::Net;
use crate::assets::Rewritten;
use crate::out::ToolError;
use crate::text::{keyword, kv, quote, tokens, unquote};
use kiln_io::photo::{self, Evened, Lines, Measured};
use kiln_ir::{ObjKind, Scene, TexSlot};
use kiln_oracle::{geo::RayOpts, report::num, Anim, CamView, Geo};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

/// Largest picture file.
pub const MAX_BYTES: u64 = 32 << 20;
/// Pixels a surface has across when nobody says `px=`: three pictures of it take 64 MB on the card, of 4096 four times that.
pub const USUAL: usize = 2048;
/// Redirects that are followed.
const HOPS: usize = 4;
/// Folder of the pictures, in the project.
pub const DIR: &str = "assets/web/";
const DIRECT: &str = "give the direct link to the picture file (in a browser: right click on the picture, copy its address)";

fn err(msg: impl Into<String>, hint: impl Into<String>) -> ToolError {
    ToolError::new("E_PICTURE", msg, hint)
}

/// Is this an address of the open net? Not of this computer, a home or office network, or one with a special use.
///
/// ```
/// use kiln_mcp::web::public;
/// let p = |a: &str| public(a.parse().unwrap());
/// assert!(p("1.1.1.1") && p("2606:4700::1111") && p("::ffff:1.1.1.1"));
/// for a in ["127.0.0.1", "10.0.0.8", concat!("192", ".168.1.1"), "172.20.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "224.0.0.1",
///     "::1", "fe80::1", "fc00::1", "::ffff:127.0.0.1", "64:ff9b::a00:1", "2002:7f00:1::", "2001:db8::1", "::"] {
///     assert!(!p(a), "{a}");
/// }
/// ```
pub fn public(a: IpAddr) -> bool {
    match a {
        IpAddr::V4(a) => v4(a),
        IpAddr::V6(a) => v6(a),
    }
}

fn v4(a: Ipv4Addr) -> bool {
    let [x, y, z, _] = a.octets();
    let not = matches!(x, 0 | 10 | 127 | 224..)
        || (x == 100 && (64..128).contains(&y))
        || (x == 169 && y == 254)
        || (x == 172 && (16..32).contains(&y))
        || (x == 192 && (y == 168 || (y == 0 && (z == 0 || z == 2)) || (y == 88 && z == 99)))
        || (x == 198 && (y == 18 || y == 19 || (y == 51 && z == 100)))
        || (x == 203 && y == 0 && z == 113);
    !not
}

fn v6(a: Ipv6Addr) -> bool {
    if let Some(a) = a.to_ipv4_mapped() {
        return v4(a);
    }
    let s = a.segments();
    // an old address told in the new form, where the network has no old ones
    if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
        let ([a, b], [c, d]) = (s[6].to_be_bytes(), s[7].to_be_bytes());
        return v4(Ipv4Addr::new(a, b, c, d));
    }
    // 2000::/3 is what is given out; in it tunnels (Teredo, 6to4) and the addresses of books and tests
    s[0] & 0xe000 == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && (s[1] < 0x200 || s[1] == 0xdb8)) && s[0] != 0x3fff
}

/// The name in a link, which must be https on the usual port, without a user and password.
///
/// ```
/// use kiln_mcp::web::host;
/// assert_eq!(host("https://Example.org/a.jpg?x=1").unwrap(), "example.org");
/// for u in ["http://example.org/a.jpg", "file:///etc/passwd", "https://me@example.org/", "https://example.org:8443/",
///     "https://127.0.0.1/a.jpg", "https://[::1]/a.jpg", "https://2130706433/", "https://example.org\\@evil.org/", "https://localhost/"] {
///     assert!(host(u).is_err(), "{u}");
/// }
/// ```
pub fn host(url: &str) -> Result<String, ToolError> {
    let no = |why: &str| err(format!("refused {}: {why}", short(url)), "an https link to a picture on the open web");
    let rest = url.strip_prefix("https://").ok_or_else(|| no("only https links"))?;
    if url.len() > 2000 || url.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return Err(no("not a link"));
    }
    let h = rest.split(['/', '?', '#']).next().unwrap_or("");
    if h.contains('@') {
        return Err(no("a user name in the link"));
    }
    let h = h.strip_suffix(":443").unwrap_or(h).to_ascii_lowercase();
    let word = |c: char| c.is_ascii_alphanumeric() || "-._".contains(c);
    if h.is_empty() || !h.chars().all(word) {
        return Err(no("only names, on the usual port"));
    }
    // `1.2.3.4`, `0x7f.1` and `2130706433` are addresses
    let last = h.trim_end_matches('.').rsplit('.').next().unwrap_or("");
    if !h.contains('.') || last.starts_with(|c: char| c.is_ascii_digit()) {
        return Err(no("an address of a computer, not a name on the web"));
    }
    Ok(h)
}

/// A link for a reply: without its query, which can hold keys.
fn short(url: &str) -> String {
    let u: String = url.split(['?', '#']).next().unwrap_or("").chars().filter(|c| !c.is_control()).take(160).collect();
    u
}

/// Why a try to download brought nothing.
pub(crate) enum Miss {
    /// The line failed: the next try may work.
    Lost(String),
    /// An answer that stays the same.
    No(ToolError),
}

impl From<ToolError> for Miss {
    fn from(e: ToolError) -> Miss {
        Miss::No(e)
    }
}

/// Exit codes of curl for a line that failed (not found, refused, cut off, too slow), not for what a server answered.
pub(crate) fn lost(code: Option<i32>) -> bool {
    matches!(code, Some(5 | 6 | 7 | 18 | 28 | 35 | 52 | 55 | 56))
}

/// What curl said, without its number.
pub(crate) fn curl_said(stderr: &str) -> String {
    let l = stderr.lines().find(|l| l.starts_with("curl")).unwrap_or("no answer");
    l.split_once(") ").map_or(l, |x| x.1).chars().filter(|c| !c.is_control()).take(120).collect()
}

/// Times a download is tried, and the wait before the second one (the third waits three times as long).
pub(crate) const TRIES: u32 = 3;
pub(crate) const WAIT: Duration = Duration::from_secs(1);

/// Do `go` until it brings something, at most `most` times: a line at home drops new connections for a moment, and then
/// it works again. A try that itself took long is not done again. `else_`: what works without a net.
pub(crate) fn tries<T>(h: &str, most: u32, wait: Duration, else_: &str, mut go: impl FnMut(u32) -> Result<T, Miss>) -> Result<T, ToolError> {
    let mut n = 0;
    loop {
        n += 1;
        let t0 = Instant::now();
        match go(n) {
            Ok(x) => return Ok(x),
            Err(Miss::No(e)) => return Err(e),
            Err(Miss::Lost(why)) if n >= most || t0.elapsed() > Duration::from_secs(20) => {
                let times = if n == 1 { "once".into() } else { format!("{n} times") };
                let msg = format!("no connection to {h}, tried {times}; the scene is unchanged ({why})");
                return Err(err(msg, format!("send it again in a minute; {else_}")));
            }
            Err(Miss::Lost(_)) => std::thread::sleep(wait * (2 * n - 1)),
        }
    }
}

/// Where the names of the net lead.
fn addresses(h: &str, net: &Net) -> Result<Vec<IpAddr>, Miss> {
    let all: Vec<IpAddr> = match net {
        Net::Local { names, .. } => names.iter().filter(|x| x.0 == h).map(|x| x.1).collect(),
        _ => (h, 443).to_socket_addrs().map(|a| a.map(|a| a.ip()).collect()).unwrap_or_default(),
    };
    if all.is_empty() {
        return Err(Miss::Lost("no such name was found; is the link right?".into()));
    }
    if let Some(a) = all.iter().find(|a| !public(**a)) {
        return Err(err(format!("refused {h}: it leads to {a}, inside a private network"), "a picture on the open web, or a file on this disk").into());
    }
    Ok(all)
}

/// One answer of a server.
struct Answer {
    status: u32,
    to: String,
    kind: String,
    body: Vec<u8>,
}

/// One request, to the addresses that were checked; redirects come back as an answer.
fn ask(url: &str, h: &str, at: &[IpAddr], net: &Net) -> Result<Answer, Miss> {
    let mut c = std::process::Command::new("curl");
    // no settings of the user, no proxy: it would look the name up again
    c.args(["-q", "-sS", "-g", "--noproxy", "*", "--connect-timeout", "8", "--max-time", "90"]);
    c.args(["--max-filesize", &MAX_BYTES.to_string(), "-A", "kiln", "-H", "Accept: image/jpeg,image/png,image/webp,*/*;q=0.5"]);
    c.args(["-w", "%{stderr}\n#%{http_code}\n#%{redirect_url}\n#%{content_type}"]);
    match net {
        Net::Local { at: SocketAddr::V4(a), .. } => {
            c.args(["--proto", "=http", "--connect-to", &format!("::{a}"), "--", &url.replacen("https://", "http://", 1)]);
        }
        _ => {
            let to: Vec<String> = at.iter().map(|a| if a.is_ipv6() { format!("[{a}]") } else { a.to_string() }).collect();
            c.args(["--proto", "=https", "--resolve", &format!("{h}:443:{}", to.join(",")), "--", url]);
        }
    }
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut p = c.spawn().map_err(|e| err(format!("curl: {e}"), "links need curl on PATH"))?;
    let mut body = vec![];
    if let Some(o) = p.stdout.take() {
        // a server need not say how much it sends
        let _ = o.take(MAX_BYTES + 1).read_to_end(&mut body);
    }
    let big = || err(format!("{}: more than {} MB", short(url), MAX_BYTES >> 20), "a smaller size of the same picture");
    if body.len() as u64 > MAX_BYTES {
        let _ = p.kill();
        let _ = p.wait();
        return Err(big().into());
    }
    let o = p.wait_with_output().map_err(|e| err(format!("curl: {e}"), ""))?;
    let said = String::from_utf8_lossy(&o.stderr);
    if !o.status.success() {
        let why = curl_said(&said);
        return Err(match o.status.code() {
            Some(63) => big().into(),
            c if lost(c) => Miss::Lost(why),
            _ => err(format!("{}: {why}", short(url)), "another picture").into(),
        });
    }
    // the marks keep a line that is empty
    let mut l = said.lines().rev().map(|l| l.strip_prefix('#').unwrap_or(l));
    let kind = l.next().unwrap_or("").to_ascii_lowercase();
    let to = l.next().unwrap_or("").to_string();
    let status = l.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    Ok(Answer { status, to, kind, body })
}

/// The picture behind a link, after its redirects: every step is checked like the first.
pub fn fetch(url: &str, net: &Net) -> Result<Vec<u8>, ToolError> {
    match net {
        Net::Off => return Err(err("downloads are off (KILN_ASSETS_NET=off)", "a picture on this disk: tex=photo.jpg")),
        Net::Fixture(d) => {
            let h = host(url)?;
            let path = short(url)[8 + h.len()..].to_string();
            let ok = !path.split('/').any(|p| p == "..");
            let b = ok.then(|| std::fs::read(d.join(&h).join(path.trim_start_matches('/'))).ok()).flatten();
            return b.ok_or_else(|| err(format!("offline? {} was not found", short(url)), "check the link"));
        }
        _ => {}
    }
    let mut now = url.to_string();
    for _ in 0..=HOPS {
        let h = host(&now)?;
        let wait = if matches!(net, Net::Local { .. }) { WAIT / 100 } else { WAIT };
        // every try looks the name up and checks where it leads
        let a = tries(&h, TRIES, wait, "a picture on this disk works: tex=photo.jpg", |n| {
            let at = addresses(&h, net)?;
            // nobody answered: once more, without the new addresses, which half work in many networks
            let old: Vec<IpAddr> = at.iter().copied().filter(|a| n > 1 && a.is_ipv4()).collect();
            ask(&now, &h, if old.is_empty() { &at } else { &old }, net)
        })?;
        match a.status {
            300..400 if !a.to.is_empty() => {
                now = match net {
                    Net::Local { .. } => a.to.replacen("http://", "https://", 1),
                    _ => a.to,
                };
            }
            200..300 => {
                let page = a.kind.starts_with("text/") || a.body.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'<');
                if page && photo::kind(&a.body).is_none() {
                    return Err(err(format!("{} is a page, not a picture", short(&now)), DIRECT));
                }
                return Ok(a.body);
            }
            s => return Err(err(format!("{}: the server answers {s}", short(&now)), "check the link, or take another picture")),
        }
    }
    Err(err(format!("{}: too many redirects", short(url)), DIRECT))
}

/// Who made a picture and what may be done with it, as the agent wrote it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Credit {
    pub by: String,
    pub licence: String,
    pub page: String,
}

impl Credit {
    fn line(&self, from: &str) -> String {
        let or = |v: &str, no: &str| if v.is_empty() { no.to_string() } else { clean(v, 200) };
        let page = or(&self.page, from);
        format!("photo by {}, {}, {page}", or(&self.by, "unknown"), or(&self.licence, UNKNOWN))
    }
}

const UNKNOWN: &str = "licence unknown";

/// One line, no more than `most` letters.
fn clean(v: &str, most: usize) -> String {
    let t: String = v.chars().map(|c| if c.is_control() { ' ' } else { c }).take(most).collect();
    t.trim().to_string()
}

/// A picture that holds light, not colours to look at: its kind.
fn light(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x76, 0x2f, 0x31, 0x01, ..] => Some("exr"),
        _ => b.starts_with(b"#?").then_some("hdr"),
    }
}

/// A picture in the project.
#[derive(Clone, Debug)]
pub struct Taken {
    /// Its file, relative to the project.
    pub file: String,
    pub is: Measured,
    /// Pixels across of the file that is used, and up to which there is detail in it.
    pub used: usize,
    pub sharp: usize,
    /// Bytes that came over the net now.
    pub new_bytes: u64,
    /// Parts of it are see-through.
    pub cut: bool,
    /// What was done about the light that lies over it, when that was asked for.
    pub light: Light,
}

/// What became of the soft fall-off of the light in a photo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Light {
    #[default]
    Left,
    /// Stops taken out, and how many there were.
    Evened(f32, f32),
    /// A sun shadow or a glare in it.
    Hard,
}

/// Bring the picture `from` (a link or a file) into `dir` as one of a surface, with its credit; `most`: pixels on its
/// longer side; `even`: take out the soft fall-off of its light.
pub fn take(from: &str, credit: &Credit, net: &Net, dir: &Path, most: Option<usize>, even: bool) -> Result<Taken, ToolError> {
    let (file, new_bytes, p, used, light) = bring(from, false, (most, even), credit, net, dir)?;
    let p = p.ok_or_else(|| err(short(from), "a JPEG, PNG or WebP picture"))?;
    let is = photo::measure(&p);
    let sharp = is.sharp.min(used);
    Ok(Taken { file, is, used, sharp, new_bytes, cut: p.cut, light })
}

/// Bring the photo `from` in as it is: its file, the bytes that came over the net now, the photo, and the lens it was taken with
/// when the camera wrote that down (mm, as on a 35 mm camera).
pub(crate) fn whole(from: &str, credit: &Credit, net: &Net, dir: &Path) -> Result<(String, u64, photo::Photo, Option<f32>), ToolError> {
    let (file, new, p, ..) = bring(from, false, (None, false), credit, net, dir)?;
    let p = p.ok_or_else(|| err(short(from), "a JPEG, PNG or WebP picture"))?;
    let lens = std::fs::read_to_string(dir.join(&file).with_file_name(SEEN_BY)).ok().and_then(|t| t.trim().parse().ok());
    Ok((file, new, p, lens))
}

/// Beside a photo: its lens, the one thing that is kept of what the camera wrote into it.
const SEEN_BY: &str = "lens.txt";

/// Its file in the project, the bytes that came over the net now, the picture, how many pixels across the file has, and its light.
type Brought = (String, u64, Option<photo::Photo>, usize, Light);

/// Bring a picture into the project without what a camera wrote into it. `place`: it goes all round and may hold light, then
/// it is not opened here, and it is never made smaller.
fn bring(from: &str, place: bool, (most, even): (Option<usize>, bool), credit: &Credit, net: &Net, dir: &Path) -> Result<Brought, ToolError> {
    let link = from.contains("://");
    let id = |b: &[u8]| format!("{:016x}", crate::out::fnv(&String::from_utf8_lossy(b)));
    let io = |e: std::io::Error| err(e.to_string(), "check that the scene folder can be written");
    let at = |id: &str| dir.join(DIR).join(id);
    let kept = |id: &str| ["jpg", "png", "hdr", "exr"].map(|e| at(id).join(format!("photo.{e}"))).into_iter().find(|p| p.is_file());
    let (name, bytes, new) = match link {
        true => {
            host(from)?;
            let name = id(from.as_bytes());
            match kept(&name).and_then(|p| std::fs::read(p).ok()) {
                Some(b) => (name, b, 0),
                None => {
                    let b = fetch(from, net)?;
                    let n = b.len() as u64;
                    (name, b, n)
                }
            }
        }
        false => {
            let p = dir.join(from);
            let n = std::fs::metadata(&p).map_err(|e| err(format!("{from}: {e}"), "a path from the scene's folder, or an https link"))?.len();
            // a sharp place is large
            let most = if place { 8 * MAX_BYTES } else { MAX_BYTES };
            if n > most {
                return Err(err(format!("{from}: more than {} MB", most >> 20), "a smaller copy"));
            }
            // one that is here already keeps its place, and a smaller copy stands for the whole
            let inside = from.strip_prefix(DIR).and_then(|r| r.split('/').next()).filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric()));
            let p = inside.and_then(kept).unwrap_or(p);
            let b = std::fs::read(&p).map_err(|e| err(format!("{from}: {e}"), ""))?;
            let name = inside.map_or_else(|| format!("{:016x}", b.iter().fold(b.len() as u64, |h, x| (h ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3))), String::from);
            (name, b, 0)
        }
    };
    let holds = light(&bytes).filter(|_| place);
    let mut p = match holds {
        Some(_) => None,
        None => Some(photo::open(&bytes).map_err(|e| err(format!("{}: {e}", short(from)), if link { DIRECT } else { "a JPEG, PNG or WebP picture" }))?),
    };
    // as it is without what a camera wrote into it; or, when that cannot be or the renderers could not read it, anew
    let as_is = p.as_ref().is_none_or(|p| p.plain).then(|| photo::strip(&bytes)).flatten().zip(holds.or(photo::kind(&bytes)));
    let anew = |p: &photo::Photo| match p.cut || photo::kind(&bytes) != Some("jpg") {
        true => photo::png(p).map(|b| (b, "png")),
        false => photo::jpg(p).map(|b| (b, "jpg")),
    };
    let write = |file: &str, data: &[u8]| -> Result<std::path::PathBuf, ToolError> {
        let to = at(&name).join(file);
        if !std::fs::read(&to).is_ok_and(|b| b == data) {
            std::fs::create_dir_all(at(&name)).map_err(io)?;
            let part = at(&name).join(format!("{file}.part"));
            std::fs::write(&part, data).and_then(|()| std::fs::rename(&part, &to)).map_err(io)?;
        }
        Ok(to)
    };
    let (data, ext) = match (as_is, &p) {
        (Some(x), _) => x,
        (None, Some(p)) => anew(p).map_err(|e| err(e, ""))?,
        (None, None) => return Err(err(format!("{}: this file is broken", short(from)), "another copy of it")),
    };
    let mut file = write(&format!("photo.{ext}"), &data)?;
    if let Some(mm) = photo::lens(&bytes).filter(|_| !place) {
        write(SEEN_BY, format!("{mm}\n").as_bytes())?;
    }
    let mut used = p.as_ref().map_or(0, |p| p.w);
    let mut light = Light::Left;
    if let Some(q) = p.as_mut().filter(|p| even && !place && !p.cut) {
        light = match photo::even(q) {
            Evened::Already => Light::Left,
            Evened::Hard => Light::Hard,
            Evened::Done { photo, by, of } => {
                *q = photo;
                Light::Evened(by, of)
            }
        };
    }
    // the photo itself stays beside the one with even light
    let evened = if matches!(light, Light::Evened(..)) { "_even" } else { "" };
    if let Some((s, most)) = most.filter(|_| !place).zip(p.as_ref()).and_then(|(m, p)| photo::smaller(p, m).map(|s| (s, m))) {
        let (data, ext) = anew(&s).map_err(|e| err(e, ""))?;
        file = write(&format!("photo_{most}{evened}.{ext}"), &data)?;
        used = s.w;
    } else if let Some(p) = p.as_ref().filter(|_| !evened.is_empty()) {
        let (data, ext) = anew(p).map_err(|e| err(e, ""))?;
        file = write(&format!("photo{evened}.{ext}"), &data)?;
    }
    let note = at(&name).join("CREDIT.txt");
    // a file is named, not where it lies on this computer
    let source = if link { short(from) } else { clean(&Path::new(from).file_name().unwrap_or_default().to_string_lossy(), 120) };
    if *credit != Credit::default() || !note.is_file() {
        std::fs::write(&note, credit.line(&source) + "\n").map_err(io)?;
    }
    let file = file.strip_prefix(dir).unwrap_or(&file).to_string_lossy().replace('\\', "/");
    Ok((file, new, p, used, light))
}

/// Credit lines of the pictures that `text` (a scene) uses.
pub fn credits(dir: &Path, text: &str) -> Vec<String> {
    let mut ids: Vec<String> = text.match_indices(DIR).map(|(i, _)| text[i + DIR.len()..].chars().take_while(char::is_ascii_alphanumeric).collect()).collect();
    ids.sort();
    ids.dedup();
    let read = |id: &String| std::fs::read_to_string(dir.join(DIR).join(id).join("CREDIT.txt")).ok();
    ids.iter().filter(|i| !i.is_empty()).filter_map(read).map(|c| clean(&c, 400)).collect()
}

/// Credit lines of the pictures that the strips of a video edit show: files, this scene (`text`), and scenes in other
/// files, whose pictures lie in the folder of their own.
pub fn strips(dir: &Path, text: &str, q: &kiln_ir::seq::Sequence) -> Vec<String> {
    use kiln_ir::seq::StripKind as K;
    let mut all: Vec<String> = q
        .strips
        .iter()
        .flat_map(|s| match &s.kind {
            K::Scene { scene, .. } if scene.ends_with(".kiln") => {
                let p = dir.join(scene);
                credits(p.parent().unwrap_or(dir), &std::fs::read_to_string(&p).unwrap_or_default())
            }
            K::Scene { .. } => credits(dir, text),
            K::Image { file } | K::Images { pattern: file } | K::Movie { file } => credits(dir, file),
            _ => vec![],
        })
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Of the credit lines of a scene, the pictures nobody knows the licence of: a line for the reply of a film.
///
/// ```
/// let c = ["photo by A, CC0, https://x.org/1".to_string(), "photo by unknown, licence unknown, https://x.org/2".to_string()];
/// assert_eq!(kiln_mcp::web::unknown(&c).unwrap(), "! licence unknown, check before you publish: https://x.org/2");
/// assert_eq!(kiln_mcp::web::unknown(&c[..1]), None);
/// ```
pub fn unknown(credits: &[String]) -> Option<String> {
    let v: Vec<&str> = credits.iter().filter(|c| c.contains(UNKNOWN)).filter_map(|c| c.rsplit(", ").next()).collect();
    (!v.is_empty()).then(|| format!("! {UNKNOWN}, check before you publish: {}", v.join(" ")))
}

/// How bright materials are (linear), by a word in the name: middles of 65 measured CC0 surfaces, 3 to 6 for each.
const USUALLY: &[(&str, f32)] = &[
    ("cobble", 0.23), ("bark", 0.12), ("trunk", 0.12), ("brick", 0.15), ("plank", 0.11), ("parquet", 0.11), ("wood", 0.11), ("oak", 0.11),
    ("walnut", 0.11), ("pine", 0.11), ("rock", 0.16), ("cliff", 0.16), ("litter", 0.11), ("leaves", 0.11), ("sand", 0.41), ("mud", 0.41),
    ("asphalt", 0.09), ("gravel", 0.22), ("concrete", 0.18), ("plaster", 0.27), ("grass", 0.15),
];

/// Words that say the brightness is meant to be as it is.
const MEANT: &[&str] = &[
    "white", "black", "dark", "light", "pale", "bright", "blue", "green", "yellow", "orange", "pink", "purple", "color", "colour", "colored",
    "coloured", "snow", "snowy", "wet",
];

/// The material whose brightness is known, by the name of the surface (or of its file), and how bright that is.
///
/// ```
/// use kiln_mcp::web::usual;
/// assert_eq!(usual("OakTable", "1.jpg"), Some(("oak", 0.11)));
/// assert_eq!(usual("M", "photos/weathered_brick.jpg"), Some(("brick", 0.15)));
/// // the colour is the point
/// assert!(usual("PaintedWood", "a.jpg").is_none() && usual("wood", "white-planks.jpg").is_none() && usual("Label", "a.jpg").is_none());
/// ```
pub fn usual(name: &str, from: &str) -> Option<(&'static str, f32)> {
    let file = short(from).rsplit('/').next().unwrap_or("").to_string();
    let mut words = vec![];
    let mut up = true;
    for c in format!("{name} {file}").chars() {
        // OldOak, old_oak
        if !c.is_alphabetic() || (c.is_uppercase() && !up) {
            words.push(String::new());
        }
        up = c.is_uppercase();
        if let Some(w) = words.last_mut().filter(|_| c.is_alphabetic()) {
            w.extend(c.to_lowercase());
        } else if c.is_alphabetic() {
            words.push(c.to_lowercase().collect());
        }
    }
    if words.iter().any(|w| MEANT.contains(&w.as_str()) || w.starts_with("paint")) {
        return None;
    }
    let find = |t: &str| USUALLY.iter().find(|x| t.to_lowercase().contains(x.0)).copied();
    find(name).or_else(|| find(&file))
}

/// The factor that takes a picture to its brightness, and what to say about it. `want`: `bright=`; `known`: [`usual`].
fn brighten(m: &Measured, want: Option<f32>, known: Option<(&str, f32)>) -> (f32, String) {
    let mean = m.mean.max(0.002);
    let to = match (want, known) {
        (Some(b), _) => b / mean,
        (_, Some((_, b))) => (b / mean).sqrt().clamp(0.5, 2.0),
        _ => return (1.0, String::new()),
    };
    // nothing gives back more light than falls on it
    let k = to.min((0.9 / m.high.max(0.002)).max(1.0));
    if want.is_none() && (0.88..1.14).contains(&k) {
        return (1.0, String::new());
    }
    let why = match (want, known) {
        (Some(_), _) if k < 0.98 * to => ", as far as its bright spots allow".to_string(),
        (None, Some((w, b))) => format!(", halfway to {w} ({}): bright=off keeps it", num(f64::from(b), 2)),
        _ => String::new(),
    };
    (k, format!("; brightness {} -> {}{why}", num(f64::from(mean), 2), num(f64::from(mean * k), 2)))
}

/// Metres across that a photo of a material usually shows, by a word in its name.
const ACROSS: &[(&str, f32)] = &[
    ("brick", 1.5), ("plank", 1.5), ("parquet", 1.5), ("wood", 1.2), ("oak", 1.2), ("walnut", 1.2), ("pine", 1.2), ("bark", 0.6),
    ("trunk", 0.6), ("cliff", 4.0), ("rock", 1.5), ("cobble", 1.5), ("stone", 1.5), ("pebble", 0.6), ("gravel", 0.8), ("sand", 1.0),
    ("grass", 1.0), ("moss", 0.6), ("litter", 1.0), ("leaf", 0.3), ("leaves", 1.0), ("soil", 1.0), ("dirt", 1.0), ("mud", 1.0), ("path", 1.5),
    ("ground", 1.5), ("snow", 1.5), ("asphalt", 1.5), ("road", 2.0), ("concrete", 2.0), ("plaster", 2.0), ("wall", 2.0), ("marble", 1.5),
    ("tile", 1.0), ("roof", 2.0), ("cloth", 0.3), ("fabric", 0.3), ("linen", 0.3), ("wool", 0.3), ("cotton", 0.3), ("denim", 0.3),
    ("leather", 0.4), ("carpet", 0.8), ("rug", 1.0), ("rust", 1.0), ("metal", 1.0), ("paper", 0.3), ("food", 0.3), ("bread", 0.2),
];

/// Metres a photo is across, guessed by the name of its material (or of its file), and the word that says so.
///
/// ```
/// use kiln_mcp::web::guess;
/// assert_eq!(guess("OakTable", "https://x.org/1.jpg"), (1.2, Some("oak")));
/// assert_eq!(guess("M", "photos/old_brick_wall.jpg"), (1.5, Some("brick")));
/// assert_eq!(guess("M", "a.jpg"), (1.0, None));
/// ```
pub fn guess(name: &str, from: &str) -> (f32, Option<&'static str>) {
    let find = |t: &str| ACROSS.iter().find(|x| t.to_lowercase().contains(x.0));
    let file = short(from).rsplit('/').next().unwrap_or("").to_string();
    find(name).or_else(|| find(&file)).map_or((1.0, None), |x| (x.1, Some(x.0)))
}

/// A surface with more of it burnt than this share has lost its colour there.
const BURNT: f32 = 0.01;

/// What the numbers of a surface photo mean, in words: first what is wrong with it.
pub fn says(m: &Measured) -> String {
    let mut bad: Vec<String> = vec![];
    let mut good = vec![];
    if m.w.min(m.h) < 1000 {
        bad.push("small".into());
    }
    if m.sharp < m.w {
        bad.push(format!("soft, detail of {} px", m.sharp));
    } else {
        good.push("sharp");
    }
    match m.lines {
        Lines::Some { part, .. } if part > 4.0 => bad.push(format!("seen at an angle (lines part by {part:.0}°)")),
        Lines::Some { turned, .. } if turned.abs() > 1.5 => bad.push(format!("turned by {:.0}°", turned.abs())),
        Lines::Some { .. } => good.push("straight"),
        Lines::None => {}
    }
    match m.light > 0.6 {
        true => bad.push(format!("uneven light ({} stops)", num(f64::from(m.light), 1))),
        false => good.push("even light"),
    }
    if let Some((at, by)) = m.spot {
        let what = if by < 0.0 { "dark" } else { "bright" };
        bad.push(format!("a {what} spot {:.0}% from the left, {:.0}% down shows in every repeat", at[0] * 100.0, at[1] * 100.0));
    }
    if m.burnt > BURNT {
        bad.push(format!("{}% burnt to white", num(f64::from(m.burnt) * 100.0, 0)));
    }
    if m.blotch > 0.15 {
        bad.push(format!("blotchy ({}%): one sees it repeat", num(f64::from(m.blotch) * 100.0, 0)));
    }
    let seam = m.seam[0].max(m.seam[1]);
    match seam > 1.5 {
        true => bad.push(format!("edges do not meet (step x{})", num(f64::from(seam), 1))),
        false => good.push("edges meet"),
    }
    match (bad.is_empty(), good.is_empty()) {
        (true, _) => good.join(", "),
        (_, true) => format!("! {}", bad.join(", ")),
        _ => format!("{}; ! {}", good.join(", "), bad.join(", ")),
    }
}

/// Is this line one with a picture of the agent's own: `mat .. tex=`, `world .. pano=`, or a link where a file goes?
///
/// ```
/// use kiln_mcp::web::mine;
/// assert!(mine("mat Oak tex=https://x.org/oak.jpg") && mine("mat Oak tex=oak.jpg") && mine("world pano=hall.jpg"));
/// assert!(mine("world photo=beach.jpg") && !mine("world photo=none"));
/// assert!(!mine("world pano=none") && !mine("world pano=place.exr") && !mine("world pano=drive.mp4"));
/// assert!(!mine("mat Oak tex=polyhaven:oak") && !mine("mat Oak base_tex=oak.jpg") && !mine("cam C pano=equirect") && !mine("tex T rect"));
/// ```
pub fn mine(st: &str) -> bool {
    if !st.contains("tex=") && !st.contains("texture=") && !st.contains("pano=") && !st.contains("photo=") && !st.contains("://") {
        return false;
    }
    let t = tokens(st);
    let kw = t.first().map(|t| keyword(&t.text)).unwrap_or_default();
    t.iter().filter_map(|t| kv(&t.text)).any(|(k, v)| takes(&kw, k, &unquote(v)))
}

fn takes(kw: &str, k: &str, v: &str) -> bool {
    let link = v.starts_with("https://") || v.starts_with("http://");
    match (kw, k) {
        _ if v.is_empty() || v.starts_with("polyhaven:") => false,
        ("mat", "tex" | "texture") => true,
        // a file that holds light is used where it lies
        ("world", "pano") => !kiln_io::pano::film(v) && (link || !(v == "none" || v.ends_with(".exr") || v.ends_with(".hdr"))),
        ("world", "photo") => !matches!(v, "none" | "off" | "false"),
        ("mat", "base_tex") | ("world", "hdri" | "env" | "hdr") => link,
        _ => false,
    }
}

/// A surface with a photo of its own, to be held against what the camera needs once everything has its place.
#[derive(Clone, Debug, PartialEq)]
pub struct Near {
    pub mat: String,
    /// Pixels across with detail in the file that is used, and in the whole photo.
    pub sharp: usize,
    pub whole: usize,
}

/// The line with its picture taken in: plain keys, the metres it is across, and what was measured.
pub fn rewrite(st: &str, net: &Net, dir: &Path) -> Result<(Rewritten, Option<Near>), ToolError> {
    let toks = tokens(st);
    let kw = toks.first().map(|t| keyword(&t.text)).unwrap_or_default();
    let name = toks.get(1).filter(|_| kw == "mat").map(|t| unquote(&t.text)).unwrap_or_default();
    let (mut out, mut from, mut size, mut repeat, mut credit) = (vec![], None, None, None, Credit::default());
    // `base_tex=` takes a link as it is
    let (mut plain, mut most, mut bright, mut even) = (false, USUAL, None, None);
    let (mut round, mut one) = (false, false);
    for t in &toks {
        let Some((k, v)) = kv(&t.text) else {
            out.push(t.text.clone());
            continue;
        };
        let v = unquote(v);
        let metres = |v: &str| v.parse::<f32>().ok().filter(|x| *x > 0.0 && x.is_finite()).ok_or_else(|| err(format!("bad {k}={v}"), "size=1.5 (metres across), or tex_repeat=2"));
        match k {
            _ if takes(&kw, k, &v) => (from, plain, round, one) = (Some(v), k == "base_tex", k == "pano", kw == "world" && k == "photo"),
            "px" if kw == "mat" => {
                most = v.parse().ok().filter(|n| (64..=4096).contains(n)).ok_or_else(|| err(format!("bad px={v}"), "px=4096 for the one thing near the camera, 2048 is usual"))?;
            }
            "bright" if kw == "mat" => {
                let b = v.parse::<f32>().ok().filter(|b| (0.01..=0.9).contains(b));
                bright = Some(if v == "off" { None } else { Some(b.ok_or_else(|| err(format!("bad bright={v}"), "bright=0.15 (mean, linear; snow 0.8, wood 0.11, coal 0.04) or bright=off"))?) });
            }
            "even" if kw == "mat" => {
                even = Some(match v.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err(err(format!("bad even={v}"), "even=off leaves the light of the photo as it is, even=on takes its soft fall-off out")),
                });
            }
            "by" => credit.by = clean(&v, 120),
            "licence" | "license" => credit.licence = clean(&v, 80),
            "page" => credit.page = short(&v),
            "size" if kw == "mat" => size = Some(metres(&v)?),
            "tex_repeat" | "repeat" if kw == "mat" => repeat = Some(metres(&v)?),
            _ => out.push(t.text.clone()),
        }
    }
    let from = from.ok_or_else(|| err("no picture in this line", "mat Oak tex=<link or file>"))?;
    let has = |k: &[&str]| toks.iter().filter_map(|t| kv(&t.text)).any(|x| k.contains(&x.0));
    let down = |new: u64| match from.contains("://") {
        true => crate::assets::size_note(new),
        false => String::new(),
    };
    let mut said = String::new();
    if one {
        let (file, new, p, own) = whole(&from, &credit, net, dir)?;
        out.push(format!("photo={}", quote(&file)));
        let mut said = format!("world: photo {}x{} taken in{}", p.w, p.h, down(new));
        if let Some(mm) = own.filter(|_| !has(&["lens"])) {
            out.push(format!("lens={mm}"));
            said += &format!(", lens {mm} mm from the file");
        }
        return Ok(((out.join(" "), None, said + &credit_note(&credit)), None));
    }
    if kw == "world" {
        let (file, new, photo, ..) = bring(&from, true, (None, false), &credit, net, dir)?;
        let down = down(new);
        out.push(format!("{}={}", if round { "pano" } else { "hdri" }, quote(&file)));
        let Some((w, h)) = photo.filter(|_| !round).map(|p| (p.w, p.h)) else {
            // what is in a place is measured with the scene ([`crate::place`])
            return Ok(((out.join(" "), None, format!("world: picture taken in{down}") + &credit_note(&credit)), None));
        };
        let wide = w as f64 / h as f64;
        said += &format!("world: photo {w}x{h}{down}, ");
        said += &match (wide - 2.0).abs() < 0.02 {
            true => "all round (360°)".to_string(),
            false => format!("! {}:1, not all round: a 360° picture is 2:1", num(wide, 2)),
        };
        if w < 4000 {
            said += ", ! soft behind things: 8000 px or more is sharp";
        }
        said += "; its lamps and sun are no brighter than white: add a light where they are";
        return Ok(((out.join(" "), None, said + &credit_note(&credit)), None));
    }
    // a poster has its light painted in: only what is a surface by its name, or by order
    let surface = !plain && (usual(&name, &from).is_some() || guess(&name, &from).1.is_some());
    let p = take(&from, &credit, net, dir, Some(most), even.unwrap_or(surface))?;
    let (w, h, down) = (p.is.w, p.is.h, down(p.new_bytes));
    let known = usual(&name, &from).filter(|_| !plain && !p.cut);
    if let Some((word, _)) = known.filter(|_| p.is.burnt > BURNT) {
        let share = num(f64::from(p.is.burnt) * 100.0, 0);
        return Err(err(format!("{name}: {share}% of this photo is burnt to white, a {word} surface cannot come from it"), "a photo in softer light (cloudy, no glints); base_tex=<link> takes it as it is"));
    }
    out.push(format!("base_tex={}", quote(&p.file)));
    said += &format!("{name}: photo {w}x{h}{down}, {}", says(&p.is));
    match p.light {
        Light::Evened(by, of) => {
            let whole = if of > by + 0.05 { format!(" of {}", num(f64::from(of), 1)) } else { String::new() };
            said += &format!("; evened {}{whole} stops (even=off keeps them)", num(f64::from(by), 1));
        }
        Light::Hard => said += "; ! a sun shadow, a glare or something else covers part of it, that cannot be evened: look for another photo",
        Light::Left if even.is_none() && !surface && !plain && !p.cut && p.is.light > 0.6 => said += "; even=on evens its light",
        Light::Left => {}
    }
    if p.used < w {
        said += &format!("; used at {} px", p.used);
    }
    match (has(&["base", "color"]), bright) {
        (true, Some(Some(_))) => return Err(err("base= and bright= both set how bright it is", "one of them")),
        (true, _) => {}
        (false, b) => {
            let (k, why) = brighten(&p.is, b.flatten(), known.filter(|_| b.is_none()));
            let k = num(f64::from(k), 3);
            out.push(format!("base={k},{k},{k}"));
            said += &why;
        }
    }
    let (metres, word) = match size {
        Some(s) => (s, None),
        None => guess(&name, &from),
    };
    match (repeat, size, word) {
        (Some(r), ..) => out.push(format!("base_tex_xf=0,0,0,{r},{r}")),
        (_, Some(_), _) => {}
        (_, _, Some(w)) => said += &format!("; {metres} m across is a guess ({w}): size= says it"),
        _ => said += "; size=1.5 says how many metres it is across (1 now)",
    }
    if p.cut && !has(&["alpha"]) {
        said += "; parts are see-through: alpha=mask cuts them out";
    }
    let near = Near { mat: name.clone(), sharp: p.sharp, whole: p.is.sharp };
    let pend = repeat.is_none().then_some((name, metres));
    Ok(((out.join(" "), pend, said + &credit_note(&credit)), Some(near)))
}

/// Does the photo have the pixels that the camera needs where it is nearest? Looked at through the camera at five moments;
/// things stand as in the first frame.
pub fn near(n: &Near, s: &Scene, a: &Anim, g: &Geo) -> Option<String> {
    let m = s.materials.iter().find(|m| m.name == n.mat)?;
    let times = m.tex.iter().find(|t| t.slot == TexSlot::Base)?.xf.map_or(1.0, |x| x.scale[0].abs()).max(1e-3);
    // metres that the picture is across, on each thing that has it
    let on: Vec<Option<f32>> = g.insts.iter().map(|i| {
        let o = s.object(i.id)?;
        let own = matches!(&o.kind, ObjKind::Mesh(k) if o.mats.is_empty() && s.mesh(k.mesh).is_some_and(|x| x.mats.contains(&m.id)));
        (own || o.mats.contains(&m.id)).then(|| match crate::project::picture_metres(o) {
            Some(size) => size / times,
            _ if crate::project::is_bark(s, o, m.id) => kiln_parts::bark::METRES as f32 / times,
            _ => (0..3).map(|k| i.bb.max[k] - i.bb.min[k]).fold(0f32, f32::max) / times,
        })
    }).collect();
    let (from, to) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    let mut worst: Option<(f64, f64, f64, String)> = None;
    for k in 0..5 {
        let f = from + (to - from) * k / 4;
        if k > 0 && to == from {
            break;
        }
        let Some(c) = CamView::active(s, a, &a.pose(s, f as f32), f).filter(|c| c.pano.is_none()) else { continue };
        for i in 0..24 * 14 {
            let (o, d) = c.ray_in((f64::from(i % 24) + 0.5) / 24.0, (f64::from(i / 24) + 0.5) / 14.0);
            let Some((at, t)) = g.ray(o, d, 1e4, RayOpts::SEEN) else { continue };
            let Some(across) = on[at] else { continue };
            let far = f64::from(t + c.clip[0]);
            let need = f64::from(c.res[0]) / (2.0 * c.half[0] * if c.ortho { 1.0 } else { far });
            let have = n.sharp as f64 / f64::from(across.max(1e-3));
            if worst.as_ref().is_none_or(|w| have / need < w.0 / w.1) {
                worst = Some((have, need, far, c.name.clone()));
            }
        }
    }
    let (have, need, far, cam) = worst?;
    let line = format!("{}: {} px per m, {cam} needs {} ({} m away)", n.mat, num(have, 0), num(need, 0), num(far, 1));
    Some(match have < 0.7 * need {
        false => line,
        true if n.whole > n.sharp && n.sharp < 4096 => format!("! {line}: soft there, px=4096 takes more of the photo"),
        true => format!("! {line}: soft there, a photo with more pixels or of a smaller part"),
    })
}

pub(crate) fn credit_note(c: &Credit) -> String {
    if c.licence.is_empty() { format!("; {UNKNOWN}") } else { String::new() }
}

/// The note of [`rewrite`] with what an unknown licence means, or without a word of it when that was `said` before.
///
/// ```
/// use kiln_mcp::web::once;
/// let mut said = false;
/// assert_eq!(once("A: photo; licence unknown".into(), &mut said), "A: photo; licence unknown: fine for tests, check before you publish (by= licence= page=)");
/// assert_eq!(once("B: photo; licence unknown".into(), &mut said), "B: photo");
/// ```
pub fn once(note: String, said: &mut bool) -> String {
    match note.strip_suffix(UNKNOWN).and_then(|n| n.strip_suffix("; ")) {
        None => note,
        Some(n) if std::mem::replace(said, true) => n.to_string(),
        Some(_) => note + ": fine for tests, check before you publish (by= licence= page=)",
    }
}

/// The material line `old` before a photo goes on: the pictures that Kiln put there leave with their size, a metal that
/// came with them too.
///
/// ```
/// let old = "mat Oak base=1,1,1 rough=0.4 metal=1 base_tex=assets/polyhaven/a_2k/c.jpg base_tex_xf=0,0,0,2,2 mr_tex=assets/polyhaven/a_2k/m.jpg";
/// assert_eq!(kiln_mcp::web::bare(old), "mat Oak base=1,1,1 rough=0.4");
/// assert_eq!(kiln_mcp::web::bare("mat Oak metal=1 normal_tex=mine/n.jpg"), "mat Oak metal=1 normal_tex=mine/n.jpg");
/// assert_eq!(kiln_mcp::web::bare("mat Oak relief=0.02 height_tex=assets/web/1/h.png"), "mat Oak");
/// ```
pub fn bare(old: &str) -> String {
    let t = tokens(old);
    let all: Vec<(&str, &str)> = t.iter().filter_map(|t| kv(&t.text)).collect();
    let ours: Vec<&str> = all.iter().filter(|x| unquote(x.1).starts_with("assets/")).filter_map(|x| x.0.strip_suffix("_tex")).collect();
    let gone = |k: &str| {
        let slot = k.split_once("_tex").map(|x| x.0);
        // the place of a photo is worked out anew
        slot.is_some_and(|s| ours.contains(&s) || (s == "base" && k.ends_with("_xf"))) || (k == "metal" && ours.contains(&"mr")) || (k == "relief" && ours.contains(&"height"))
    };
    t.iter().filter(|t| !kv(&t.text).is_some_and(|x| gone(x.0))).map(|t| t.text.as_str()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_line_is_tried_again_and_an_answer_is_not() {
        let go = |good: u32| {
            let mut n = 0;
            let r = tries("open.org", TRIES, Duration::ZERO, "", |k| {
                n = k;
                if k < good { Err(Miss::Lost("cut off".into())) } else { Ok(k) }
            });
            (r.map_err(|e| e.msg), n)
        };
        assert_eq!(go(3), (Ok(3), 3));
        assert_eq!(go(4), (Err("no connection to open.org, tried 3 times; the scene is unchanged (cut off)".into()), 3));
        let mut n = 0;
        let r: Result<(), _> = tries("open.org", TRIES, Duration::ZERO, "", |k| {
            n = k;
            Err(err("404", "").into())
        });
        assert_eq!((r.unwrap_err().msg.as_str(), n), ("404", 1));
        assert_eq!(curl_said("x\ncurl: (7) Failed to connect\n#000"), "Failed to connect");
    }
}
