//! # kiln-oracle
//!
//! Text oracles for agents: everything an agent would otherwise check with a screenshot, as
//! numbers. Computed from the IR plus mesh data (`kiln-io`), on the CPU, deterministic, no GPU:
//!
//! - bounds and size ([`Geo`], [`report::bbox`]);
//! - contacts: what each object rests on, floating gaps, sinking depth ([`support`]) and surface
//!   intersections ([`intersections`]), from a two-level BVH (per-mesh BVHs placed by world
//!   matrices; moving an object never rebuilds geometry);
//! - framing through the active camera: % of frame, centre, cut-off edges, distance, and
//!   occlusion (visible share and the main occluder) from primary rays ([`framing`]);
//! - exposure from a rendered frame: luma percentiles, clipped and crushed % ([`exposure`]);
//! - animation extents: keys, motion range, path length ([`motion`]).
//!
//! ```
//! use kiln_oracle::*;
//! let s = kiln_lang::parse("kiln 1\nscene s\nmesh box cube size=1\nobj Floor mesh=box pos=0,0,-0.5 scale=4,4,1\nobj Box mesh=box pos=0,0,0.52\ncam C pos=0,-8,1 rot=85,0,0\n").unwrap();
//! let anim = Anim::default();
//! let geo = Geo::build(&s, &anim, &mut MeshCache::new("."), 0);
//! let b = geo.inst(s.find(kiln_ir::Kind::Object, "Box").unwrap()).unwrap();
//! assert_eq!(report::support(&geo, support(&geo, b)), "floats 0.02 above Floor");
//! let cam = CamView::active(&s, &anim, &geo.world, 0).unwrap();
//! assert!(framing(&geo, &cam, b).vis_pct > 99.0);
//! ```
pub mod bvh;
pub mod camera;
pub mod checks;
pub mod geo;
pub mod lands;
pub mod report;

pub use bvh::{Aabb, Bvh};
pub use camera::CamView;
pub use checks::{
    exposure, frame_warning, framing, intersections, motion, subject, subject_lines, subject_of,
    support, Exposure, Framing, Image, Motion, Subject, Support, TOL,
};
pub use geo::{Anim, Geo, Inst, MeshCache, MeshGeo, RayOpts};
pub use lands::{lands, lands_text, Lands, LitObj};
