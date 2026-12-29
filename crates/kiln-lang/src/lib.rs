//! # kiln-lang: `scene.kiln`
//!
//! A terse, line-oriented text form of the Kiln IR, designed from what agents get wrong:
//! - one statement per line, no nesting or braces to balance;
//! - every value is `key=value` (no positional numbers); only a type word follows the name
//!   (`light Key area`, `mesh ball sphere`);
//! - references are names (`mesh=ball mat=red parent=Rig`), checked with did-you-mean hints;
//! - angles in degrees, colours linear (`#rrggbb` sRGB accepted), sun strength in Blender W/m²;
//! - mesh data is never inline: `mesh X from "scene.glb#Node"` or a primitive.
//!
//! `print(parse(x))` is canonical (fixed order, defaults omitted, shortest exact numbers) and
//! `parse(print(s)) == s`. [`GRAMMAR`] is the GBNF of the canonical form.
//!
//! ```
//! let src = "kiln 1\nscene demo\nmat red base=#ff0000 roughness=0.4\nmesh ball sphere r=0.5 mat=red\nobj Ball mesh=ball location=[0, 0, 1]\n";
//! let canon = kiln_lang::canonical(src).unwrap();
//! assert!(canon.contains("obj Ball mesh=ball pos=0,0,1\n"));
//! assert_eq!(kiln_lang::canonical(&canon).unwrap(), canon);
//! ```
pub mod code;
pub mod comp;
pub mod edit;
pub mod filetext;
mod gbnf;
pub mod geo;
mod guess;
pub mod keys;
mod matgraph;
mod lex;
pub mod looks;
pub mod num;
mod openpbr;
mod parse;
mod many;
mod print;
pub mod rig;
mod schema;
pub mod seq;

pub use gbnf::Grammar;
pub use parse::liquid::HELP as LIQUID_HELP;
pub use parse::smoke::HELP as SMOKE_HELP;
pub use parse::{parse, parse_onto};
pub use print::print;

/// The canonical-form GBNF grammar (`crates/kiln-lang/kiln.gbnf`).
pub const GRAMMAR: &str = include_str!("../kiln.gbnf");

/// Generate the GBNF grammar from the statement schemas (what `kiln.gbnf` must contain).
///
/// ```
/// assert_eq!(kiln_lang::gbnf_generate(), kiln_lang::GRAMMAR);
/// ```
pub fn gbnf_generate() -> String {
    schema::generate()
}

/// A parse error: 1-based line and column, message and fix hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub line: usize,
    pub col: usize,
    pub msg: String,
    pub hint: String,
}

impl Error {
    /// New error.
    ///
    /// ```
    /// let e = kiln_lang::Error::new(3, 7, "bad", "fix");
    /// assert_eq!(e.to_string(), "3:7: bad (fix)");
    /// ```
    pub fn new(line: usize, col: usize, msg: impl Into<String>, hint: impl Into<String>) -> Error {
        Error {
            line,
            col,
            msg: msg.into(),
            hint: hint.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.line, self.col, self.msg)?;
        if !self.hint.is_empty() {
            write!(f, " ({})", self.hint)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// `print(parse(src))`.
///
/// ```
/// assert_eq!(kiln_lang::canonical("scene a\n").unwrap(), kiln_lang::print(&kiln_lang::parse("scene a").unwrap()));
/// ```
pub fn canonical(src: &str) -> Result<String, Vec<Error>> {
    parse(src).map(|s| print(&s))
}
