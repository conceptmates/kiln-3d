//! Google's model of the human body: fetched once, when the first person is asked for, and kept as one small file.
//!
//! It lies in the folder `KILN_GNM`, else in `kiln/people` of the user's cache. `KILN_ASSETS_NET=off` forbids fetching.
use crate::model::Model;
use kiln_depth::get::{fetch_to, File};
use std::path::{Path, PathBuf};

macro_rules! gnm {
    ($file:literal) => {
        concat!("https://huggingface.co/google/gnm-v4/resolve/8d61589a34a9d2edbaf29a36bf280421f3aab632/v4_0/", $file)
    };
}

/// GNM v4 (Google, Apache-2.0): the body, and the head alone with the movements of its face.
const FILES: [File; 2] = [
    File { name: "gnm_body.npz", url: gnm!("gnm_body.npz"), bytes: 78_725_750, sha: "262c7a3ff1a3b28926b3b251324a58c465eace7a8d1950c9da28f41db3556353", inside: None },
    File { name: "gnm_openxr_head.npz", url: gnm!("gnm_openxr_head.npz"), bytes: 33_613_623, sha: "92b12b276fa9612c529ff58ff68847691ba31ec3551f498f8f7e32a5dc544229", inside: None },
];
const KEPT: &str = "gnm4.people";

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub fn folder() -> Result<PathBuf, String> {
    let cache = || env("XDG_CACHE_HOME").or_else(|| Some(std::env::home_dir()?.join(".cache")));
    env("KILN_GNM").or_else(|| Some(cache()?.join("kiln/people"))).ok_or_else(|| "no home folder to keep the model in: set KILN_GNM".into())
}

/// Whether the model is on this computer, in words.
pub fn ready() -> Result<String, String> {
    let dir = folder()?;
    Ok(match dir.join(KEPT).exists() {
        true => format!("body model in {}", dir.display()),
        false => format!("the first `add part=person` fetches {} MB into {}", megabytes(&dir), dir.display()),
    })
}

fn megabytes(dir: &Path) -> u64 {
    FILES.iter().filter(|f| !dir.join(f.name).exists()).map(|f| f.bytes).sum::<u64>().div_ceil(1_000_000)
}

/// The model, fetched if it is not here. `say`: a line about how far that is.
pub fn model(say: &mut dyn FnMut(&str)) -> Result<Model, String> {
    let dir = folder()?;
    let kept = dir.join(KEPT);
    if !kept.exists() {
        let all = megabytes(&dir);
        if all > 0 {
            say(&format!("first use: fetching {all} MB once: Google's GNM body model (Apache-2.0)"));
        }
        let mut had = 0;
        for f in FILES.iter().filter(|f| !dir.join(f.name).exists()) {
            let mut last = 0;
            fetch_to(f, &dir, &mut |n| {
                let at = (had + n) / 1_000_000;
                if at >= last + 25 {
                    last = at;
                    say(&format!("fetched {at} of {all} MB"));
                }
            })?;
            had += f.bytes;
        }
        let read = |f: &File| std::fs::read(dir.join(f.name)).map_err(|e| format!("{}: {e}", dir.join(f.name).display()));
        Model::read(&read(&FILES[0])?, &read(&FILES[1])?)?.save(&kept)?;
        // everything needed is in the small file now; a folder the user named is the user's
        if env("KILN_GNM").is_none() {
            FILES.iter().for_each(|f| drop(std::fs::remove_file(dir.join(f.name))));
        }
    }
    Model::open(&kept)
}

/// The model for a test, if it is on this computer: nothing is fetched for one.
#[cfg(test)]
pub fn for_test() -> Option<Model> {
    let kept = folder().ok()?.join(KEPT);
    if !kept.exists() {
        eprintln!("SKIPPED: the body model is not here ({})", kept.display());
        return None;
    }
    Some(Model::open(&kept).expect("the kept model opens"))
}
