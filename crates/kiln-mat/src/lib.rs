//! # kiln-mat
//!
//! Material graphs: any surface look as short text on a `.kiln` material.
//!
//! ```
//! let g = kiln_mat::graph("n = noise(obj, scale=4, detail=5)\nbase = ramp(n, #2b1a10, #8a6a4a)\nbump = n*0.02", &[]).unwrap();
//! assert_eq!(g.nodes.iter().map(|n| n.kind.as_str()).collect::<Vec<_>>(), ["obj", "noise", "ramp", "mul"]);
//! ```
//!
//! [`graph`] parses and type-checks the text into a [`kiln_ir::MatGraph`]; [`compile()`] turns that into the bytecode
//! the native renderers interpret; `kiln-bridge` builds Blender's node of the same name for every graph node.
#![forbid(unsafe_code)]

pub mod compile;
mod cpu;
mod fold;
pub mod ops;
mod own;
pub mod parse;
pub mod ramp;
pub mod spec;

pub use cpu::{object_random, At, Look, Voronoi};
pub use compile::{compile, emits, is_vec, vecs, whole, Image, Program};
pub use own::{own_slot, with_pictures};
pub use parse::{graph, squeeze, MatError};
pub use spec::help;

use kiln_ir::MatDef;
use std::sync::OnceLock;

/// The starter library: `mat Trunk bark(scale=2)`.
///
/// ```
/// assert!(kiln_mat::library().iter().any(|d| d.name == "bark"));
/// ```
pub fn library() -> &'static [MatDef] {
    static L: OnceLock<Vec<MatDef>> = OnceLock::new();
    L.get_or_init(|| {
        include_str!("library.kiln")
            .split("\nshader ")
            .skip(1)
            .filter_map(|b| {
                let (name, rest) = b.split_once('(')?;
                let (params, rest) = rest.split_once(") {")?;
                let (body, _) = rest.rsplit_once('}')?;
                Some(MatDef { name: name.trim().into(), params: parse::squeeze(params), src: parse::squeeze(body) })
            })
            .collect()
    })
}

/// Where a `shader` statement is wrong; the error's offset counts from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Name,
    Params,
    Body,
}

/// Check a `shader` statement: its parameters, and its body with the defaults.
///
/// ```
/// let d = kiln_mat::def("dots", "scale=4", "base = voronoi(obj, scale).color", &[]).unwrap();
/// assert_eq!(d.name, "dots");
/// let e = kiln_mat::def("dots", "scale=4", "base = voronoy(obj)", &[]).unwrap_err();
/// assert_eq!((e[0].0, e[0].1.at), (kiln_mat::Part::Body, 7));
/// ```
pub fn def(name: &str, params: &str, body: &str, defs: &[MatDef]) -> Result<MatDef, Vec<(Part, MatError)>> {
    if spec::fun(name).is_some() || spec::CHANNELS.iter().any(|c| c.0 == name) || spec::INPUTS.iter().any(|i| i.0 == name) {
        return Err(vec![(Part::Name, MatError { at: 0, msg: format!("'{name}' is taken"), hint: "a shader needs its own name".into() })]);
    }
    let given = parse::params(params).map_err(|e| vec![(Part::Params, e)])?;
    let d = MatDef { name: name.into(), params: parse::squeeze(params), src: parse::squeeze(body) };
    let mut all = defs.to_vec();
    all.push(d.clone());
    let errs = parse::check_body(&given, body, &all);
    if !errs.is_empty() {
        return Err(errs.into_iter().map(|e| (Part::Body, e)).collect());
    }
    let probe = if body.contains("out") { format!("{name}(); base = {name}()") } else { format!("{name}()") };
    match graph(&format!("{name}()"), &all).or_else(|e| if probe.contains("base =") { graph(&format!("base = {name}()"), &all) } else { Err(e) }) {
        Ok(_) => Ok(d),
        Err(e) => Err(e.into_iter().take(1).map(|e| (Part::Name, MatError { at: 0, ..e })).collect()),
    }
}

#[cfg(test)]
mod tests;
