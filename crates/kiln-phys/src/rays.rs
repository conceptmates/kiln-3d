//! Which mesh a line meets first, for finding places to put a camera.
use crate::setup::{vec, V3};
use rapier3d_f64::parry::query::{Ray, RayCast};
use rapier3d_f64::parry::shape::{CompositeShapeRef, TriMesh};

/// A mesh that answers rays, in its own axes.
pub struct Solid(TriMesh);

impl Solid {
    /// `None` without triangles.
    pub fn new(points: &[[f32; 3]], tris: Vec<[u32; 3]>) -> Option<Solid> {
        let p: Vec<V3> = points.iter().map(|p| vec(p.map(f64::from))).collect();
        (!tris.is_empty()).then(|| TriMesh::new(p, tris).ok().map(Solid)).flatten()
    }

    /// Part of the way from `a` to `b` at which the line meets the mesh, from either side.
    ///
    /// ```
    /// let s = kiln_phys::rays::Solid::new(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], vec![[0, 1, 2]]).unwrap();
    /// assert!((s.hit([0.2, 0.2, 1.0], [0.2, 0.2, -3.0]).unwrap() - 0.25).abs() < 1e-9);
    /// assert!(s.hit([0.2, 0.2, 1.0], [0.2, 0.2, 0.5]).is_none());
    /// ```
    pub fn hit(&self, a: [f64; 3], b: [f64; 3]) -> Option<f64> {
        let d = std::array::from_fn(|i| b[i] - a[i]);
        self.0.cast_local_ray(&Ray::new(vec(a), vec(d)), 1.0, true)
    }

    /// [`Solid::hit`], going through the faces it meets from behind; `flip`: the mesh is mirrored.
    ///
    /// ```
    /// let s = kiln_phys::rays::Solid::new(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], vec![[0, 1, 2]]).unwrap();
    /// let (up, down) = ([0.2, 0.2, 1.0], [0.2, 0.2, -1.0]);
    /// assert!(s.front(up, down, false).is_some() && s.front(down, up, false).is_none());
    /// assert!(s.front(up, down, true).is_none() && s.front(down, up, true).is_some());
    /// ```
    pub fn front(&self, a: [f64; 3], b: [f64; 3], flip: bool) -> Option<f64> {
        let d = vec(std::array::from_fn(|i| b[i] - a[i]));
        let mut from = 0.0;
        for _ in 0..64 {
            let ray = Ray::new(vec(a) + d * from, d);
            let (i, t) = CompositeShapeRef(&self.0).cast_local_ray(&ray, 1.0 - from, true)?;
            let t = from + t;
            let n = self.0.triangle(i).scaled_normal();
            if (n.dot(d) < 0.0) != flip {
                return Some(t);
            }
            from = t + 1e-6;
            if from >= 1.0 {
                return None;
            }
        }
        None
    }
}
