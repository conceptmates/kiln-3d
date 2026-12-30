//! People by rule, for Kiln.
//!
//! The shape of a person comes from Google's GNM body model (Apache-2.0), fetched once; everything else is made here: the
//! measures ([`fit`]), the skin ([`skin`]), hair on guide curves ([`hair`]) and clothes. What comes out are files a Kiln
//! scene imports, and the lines that go with them ([`person`]).
pub mod age;
pub mod creases;
pub mod fit;
pub mod geo;
pub mod get;
pub mod glb;
pub mod hair;
pub mod hands;
pub mod making;
pub mod model;
pub mod noise;
pub mod npz;
pub mod person;
pub mod rig;
pub mod shoes;
pub mod skin;
pub mod tone;
pub mod wear;
pub mod weave;
pub mod words;
pub mod zones;
