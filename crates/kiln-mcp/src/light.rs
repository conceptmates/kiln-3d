//! The path tracer for `bake=light` of a game file ([`kiln_io::game`]), which has no renderer itself.
use kiln_io::game::Trace;

/// Seconds after which no more rays are sent; what is left of the noise is smoothed away.
#[cfg(feature = "render")]
const SECS: f64 = 60.0;

/// `None` in a program without the renderer.
pub fn tracer() -> Option<Box<Trace<'static>>> {
    #[cfg(feature = "render")]
    return Some(Box::new(|scene, frame, beams, assets| {
        use crate::jobs::GpuLocks;
        let _held = GpuLocks::from_env().acquire(Some(GpuLocks::wait_from_env())).ok_or("another program holds the graphics card; try again")?;
        let mut s = kiln_render::Session::new().map_err(|e| e.to_string())?;
        s.along(scene, frame, beams, assets, SECS).map_err(|e| e.to_string())
    }));
    #[cfg(not(feature = "render"))]
    None
}
