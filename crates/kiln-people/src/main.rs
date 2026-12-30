//! `kiln-people NAME DIR key=value..`: one person, for trials; prints the lines of the scene. The model lies in `KILN_GNM`.
use kiln_people::{get, person, words};
use std::path::Path;

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [name, dir, rest @ ..] = &args[..] else { return Err("kiln-people NAME DIR key=value..".into()) };
    let kv: Vec<(String, String)> = rest.iter().filter_map(|a| a.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
    let ask = words::ask(name, &kv)?;
    print!("obj {name}\n{}", person::lines(&ask, Path::new(dir), "", || get::model(&mut |s| eprintln!("{s}")))?.replace('%', name));
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
