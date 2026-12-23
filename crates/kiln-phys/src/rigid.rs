//! Rigid bodies: a rapier world stepped `substeps` times per frame.
use crate::setup::{pose_of, Setup, V3};
use crate::{BodyReport, Hit, Report};
use kiln_ir::phys::{BodyKind, JointKind};
use rapier3d_f64::prelude::*;
use std::collections::HashMap;

/// Constraint sub-iterations inside one step; rapier integrates velocities at this rate.
const ITER: usize = 4;

/// Rigid result: world poses of every body at every substep (one entry for bodies that never move).
#[derive(Clone)]
pub struct Rigid {
    pub path: Vec<Vec<Pose>>,
    pub shapes: Vec<Vec<(Pose, SharedShape)>>,
    pub report: Report,
}

impl Rigid {
    /// Pose of body `b` at substep `k` (fractions interpolate).
    pub fn pose(&self, b: usize, k: f64) -> Pose {
        let p = &self.path[b];
        let i = (k.max(0.0).floor() as usize).min(p.len() - 1);
        let j = (i + 1).min(p.len() - 1);
        let t = (k - i as f64).clamp(0.0, 1.0);
        if i == j || t == 0.0 {
            p[i]
        } else {
            p[i].lerp(&p[j], t)
        }
    }
}

/// The rigid pose `p` seen from the pose `at`.
fn local(at: &Pose, p: V3, axis: V3) -> Pose {
    let r = Rotation::from_rotation_arc(V3::X, axis.normalize_or(V3::X));
    at.inverse() * Pose::from_parts(p, r)
}

fn joint(set: &Setup, k: usize) -> GenericJoint {
    let j = &set.joints[k];
    let a = set.bodies[j.a].at;
    let b = j.b.map_or(Pose::identity(), |b| set.bodies[b].at);
    let ax = V3::new(
        j.joint.axis[0] as f64,
        j.joint.axis[1] as f64,
        j.joint.axis[2] as f64,
    );
    let mask = match j.joint.kind {
        JointKind::Fixed => JointAxesMask::LOCKED_FIXED_AXES,
        JointKind::Hinge => JointAxesMask::LOCKED_REVOLUTE_AXES,
        JointKind::Ball => JointAxesMask::LOCKED_SPHERICAL_AXES,
        JointKind::Slider => JointAxesMask::LOCKED_PRISMATIC_AXES,
        JointKind::Spring => JointAxesMask::empty(),
    };
    let mut g: GenericJoint = if j.joint.kind == JointKind::Spring {
        let len = j.joint.length.map_or((j.at - j.at2).length(), |l| l as f64);
        SpringJointBuilder::new(len, j.joint.stiffness as f64, j.joint.damping as f64)
            .build()
            .into()
    } else {
        GenericJointBuilder::new(mask).build()
    };
    // rapier: body 1 = `to`, body 2 = the object the line is on, so angles and offsets read as the object's motion
    g.local_frame1 = local(&b, j.at2_or_at(), ax);
    g.local_frame2 = local(&a, j.at, ax);
    if let Some(l) = j.joint.limits {
        let axis = if j.joint.kind == JointKind::Hinge {
            JointAxis::AngX
        } else {
            JointAxis::LinX
        };
        g.set_limits(axis, l.map(|v| v as f64));
    }
    g.contacts_enabled = j.joint.collide;
    g
}

impl crate::setup::JointSet {
    /// Springs hold two separate anchors; every other joint has one point.
    fn at2_or_at(&self) -> V3 {
        if self.joint.kind == JointKind::Spring {
            self.at2
        } else {
            self.at
        }
    }
}

/// Slowest meeting that counts as a hit (m/s), and the time before the same two can hit again (s).
const HIT_SPEED: f64 = 0.2;
const HIT_GAP: f64 = 0.05;

/// Run the whole range, and the soft bodies with it: their points in the world, per body and frame.
pub fn simulate(set: &Setup) -> (Rigid, Vec<Vec<Vec<V3>>>) {
    let ns = set.world.substeps.max(1) as usize;
    let nf = set.frames();
    let dt = 1.0 / (set.fps * ns as f64);
    let g = V3::new(
        set.world.gravity[0] as f64,
        set.world.gravity[1] as f64,
        set.world.gravity[2] as f64,
    );
    let shapes: Vec<Vec<(Pose, SharedShape)>> = set
        .bodies
        .iter()
        .map(|b| b.geo.iter().map(|g| g.shape()).collect())
        .collect();
    let mut report = Report {
        frames: [set.start, set.end],
        substeps: ns as u32,
        notes: set.notes.clone(),
        ..Report::default()
    };
    let mut path: Vec<Vec<Pose>> = set.bodies.iter().map(|b| vec![b.at]).collect();
    let mut w = PhysicsWorld::new();
    w.gravity = g;
    let p = &mut w.integration_parameters;
    p.dt = dt;
    p.min_ccd_dt = dt / 100.0;
    p.num_solver_iterations = ITER;
    // room scale: 0.1 mm of allowed overlap (rapier's default is 5 mm)
    p.normalized_allowed_linear_error = 1e-4;
    p.normalized_prediction_distance = 0.005;
    p.max_ccd_substeps = 4;
    // Contacts as stiff as the step resolves (a quarter of the solver rate: 240 Hz at 24 fps x 10). Rapier's 30 / 60 Hz
    // let the bottom of a ten-box stack sink 5 mm.
    let hz = 0.25 * ITER as f64 / dt;
    p.contact_softness.natural_frequency = hz;
    p.static_contact_softness.natural_frequency = hz;
    // recycled contacts report stale depths
    p.contact_recycling = false;
    let mut hs = vec![];
    let mut own: HashMap<ColliderHandle, usize> = HashMap::new();
    for (i, b) in set.bodies.iter().enumerate() {
        let kind = match b.body.kind {
            BodyKind::Passive => RigidBodyType::Fixed,
            BodyKind::Active if b.release == 0 => RigidBodyType::Dynamic,
            _ => RigidBodyType::KinematicPositionBased,
        };
        let h = w.insert_body(
            RigidBodyBuilder::new(kind)
                .pose(b.at)
                .linear_damping(b.body.damping[0] as f64)
                .angular_damping(b.body.damping[1] as f64)
                .ccd_enabled(b.body.kind == BodyKind::Active)
                // contacts up to 0.5 m ahead, so that a small fast body cannot slip into a thin wall
                .soft_ccd_prediction(0.5),
        );
        let vol: f64 = shapes[i]
            .iter()
            .map(|s| s.1.mass_properties(1.0).mass())
            .sum();
        let density = match b.body.mass {
            Some(m) if vol > 0.0 => m as f64 / vol,
            _ => b.body.density as f64,
        };
        for (at, s) in &shapes[i] {
            let c = w.insert_collider(
                ColliderBuilder::new(s.clone())
                    .position(*at)
                    .density(density)
                    .friction(b.body.friction as f64)
                    .restitution(b.body.bounce as f64)
                    .friction_combine_rule(CoefficientCombineRule::GeometricMean)
                    .restitution_combine_rule(CoefficientCombineRule::Max),
                Some(h),
            );
            own.insert(c, i);
        }
        if b.body.kind == BodyKind::Active {
            let a = w.bodies[h].activation_mut();
            a.normalized_linear_threshold = 0.01;
            a.angular_threshold = 0.05;
            a.time_until_sleep = 0.5;
        }
        let active = b.body.kind == BodyKind::Active;
        report.bodies.push(BodyReport {
            name: b.name.clone(),
            kind: b.body.kind.name().into(),
            shape: {
                let mut n: Vec<&str> = b.geo.iter().map(|g| g.name()).collect();
                n.dedup();
                n.join("+")
            },
            mass: if active { density * vol } else { 0.0 },
            ..BodyReport::default()
        });
        hs.push(h);
    }
    let ground = w.insert_body(RigidBodyBuilder::fixed());
    for k in 0..set.joints.len() {
        let j = &set.joints[k];
        let data = joint(set, k);
        w.insert_impulse_joint(j.b.map_or(ground, |b| hs[b]), hs[j.a], data);
    }
    // Velocities sit half an integration step before positions, so a ballistic path has no first-order error.
    let half = g * (-dt / ITER as f64 / 2.0);
    let release = |w: &mut PhysicsWorld, i: usize| {
        let b = &set.bodies[i];
        let f3 = |v: [f32; 3]| V3::new(v[0] as f64, v[1] as f64, v[2] as f64);
        let (mut v, mut s) = (f3(b.body.vel), f3(b.body.spin));
        let n = b.path.len();
        if n >= 2 && v == V3::ZERO && s == V3::ZERO {
            // let go in motion: the velocity of the last substep of its tracks
            let (p, q) = (b.path[n - 2], b.path[n - 1]);
            v = (q.translation - p.translation) / dt;
            let d = q.rotation * p.rotation.inverse();
            let d = if d.w < 0.0 { -d } else { d };
            s = d.to_scaled_axis() / dt;
        }
        let r = &mut w.bodies[hs[i]];
        r.set_body_type(RigidBodyType::Dynamic, true);
        // the velocity of the origin, turned into that of the centre of mass
        let com = r.position().rotation * r.mass_properties().local_mprops.local_com;
        r.set_linvel(v + s.cross(com) + half, true);
        r.set_angvel(s, true);
    };
    let mut met: HashMap<(usize, usize), f64> = HashMap::new();
    let mut softs = crate::soft::Softs::new(set, &shapes);
    for f in 0..nf {
        if let Some(s) = &mut softs {
            s.release(set, f);
        }
        #[allow(clippy::needless_range_loop)]
        for i in 0..hs.len() {
            if set.bodies[i].body.kind == BodyKind::Active && set.bodies[i].release == f {
                w.bodies[hs[i]].recompute_mass_properties_from_colliders(&w.colliders);
                release(&mut w, i);
            }
        }
        if f + 1 == nf {
            break;
        }
        for k in 0..ns {
            let at = f * ns + k + 1;
            for (i, b) in set.bodies.iter().enumerate() {
                if !b.path.is_empty() && f < b.release {
                    w.bodies[hs[i]].set_next_kinematic_position(b.path[at.min(b.path.len() - 1)]);
                }
            }
            let poses: Vec<Pose> = match &softs {
                Some(_) => hs.iter().map(|h| *w.bodies[*h].position()).collect(),
                None => vec![],
            };
            // how the bodies move before the step takes it out of them
            let was: Vec<[V3; 3]> = hs
                .iter()
                .map(|h| &w.bodies[*h])
                .map(|r| [r.linvel(), r.angvel(), r.center_of_mass()])
                .collect();
            w.step();
            let now = (f * ns + k) as f64 + 0.5;
            for p in w
                .contact_pairs()
                .filter(|p| p.total_impulse_magnitude() > 0.0)
            {
                let (Some(&a), Some(&b)) = (own.get(&p.collider1), own.get(&p.collider2)) else {
                    continue;
                };
                let Some((m, c)) = p.find_deepest_contact() else {
                    continue;
                };
                let on = m.subshape_pos1().map_or(c.local_p1, |s| *s * c.local_p1);
                let at = *w.colliders[p.collider1].position() * on;
                let speed_of = |i: usize| {
                    let r = &w.bodies[hs[i]];
                    let [v, s, com] = if r.is_dynamic() {
                        was[i]
                    } else {
                        [r.linvel(), r.angvel(), r.center_of_mass()]
                    };
                    v + s.cross(at - com)
                };
                let speed = (speed_of(a) - speed_of(b)).dot(m.data.normal);
                let key = (a.min(b), a.max(b));
                // a contact that rests or rolls is not a hit, nor the rest of one that takes a few steps
                if speed < HIT_SPEED || met.get(&key).is_some_and(|t| now - t < HIT_GAP / dt) {
                    continue;
                }
                met.insert(key, now);
                report.hits.push(Hit {
                    frame: set.start as f64 + now / ns as f64,
                    bodies: [a, b],
                    speed,
                    at: [at.x, at.y, at.z],
                });
            }
            if let Some(s) = &mut softs {
                press(s, &mut w, &hs, &poses, f, &mut report);
            }
            // a bounce can fall between two frames
            for p in w.contact_pairs().filter(|p| p.has_any_active_contact()) {
                for c in [p.collider1, p.collider2] {
                    if let Some(&i) = own.get(&c) {
                        report.bodies[i]
                            .contact
                            .get_or_insert(set.start + f as i32 + 1);
                    }
                }
            }
            for (i, b) in set.bodies.iter().enumerate() {
                if b.body.kind == BodyKind::Active || !b.path.is_empty() {
                    path[i].push(*w.bodies[hs[i]].position());
                }
            }
        }
        if let Some(s) = &mut softs {
            s.end(f + 1, set.start);
        }
        // contacts at the end of the frame
        let frame = set.start + f as i32 + 1;
        (report.contacts, report.rest_depth) = (0, 0.0);
        for p in w.contact_pairs() {
            if !p.has_any_active_contact() {
                continue;
            }
            let (Some(&a), Some(&b)) = (own.get(&p.collider1), own.get(&p.collider2)) else {
                continue;
            };
            let Some((_, c)) = p.find_deepest_contact() else {
                continue;
            };
            if c.dist > 1e-3 {
                continue;
            }
            report.contacts += 1;
            let d = (-c.dist).max(0.0);
            report.rest_depth = report.rest_depth.max(d);
            if d > report.depth {
                report.depth = d;
                report.depth_at = Some((
                    frame,
                    set.bodies[a].name.clone(),
                    set.bodies[b].name.clone(),
                ));
            }
        }
        for (i, b) in set.bodies.iter().enumerate() {
            if b.body.kind == BodyKind::Active && f + 1 > b.release {
                let r = &w.bodies[hs[i]];
                let rep = &mut report.bodies[i];
                if r.is_sleeping() {
                    rep.rest.get_or_insert(frame);
                } else {
                    rep.rest = None;
                }
                rep.speed = r.linvel().length();
            }
        }
    }
    let mut frames = vec![];
    if let Some(s) = softs {
        (frames, report.softs) = (s.frames, s.report);
    }
    let r = Rigid {
        path,
        shapes,
        report,
    };
    (r, frames)
}

/// The soft bodies' share of a rigid step, and what they do to the rigid ones.
fn press(
    s: &mut crate::soft::Softs,
    w: &mut PhysicsWorld,
    hs: &[RigidBodyHandle],
    was: &[Pose],
    f: usize,
    report: &mut Report,
) {
    let meet: Vec<_> = hs
        .iter()
        .zip(was)
        .map(|(h, from)| {
            let b = &w.bodies[*h];
            let mass = if b.is_dynamic() { b.mass() } else { 0.0 };
            let i = &b.mass_properties().effective_world_inv_inertia;
            let col = |x, y, z| {
                if mass > 0.0 {
                    V3::new(x, y, z)
                } else {
                    V3::ZERO
                }
            };
            crate::soft::Meet {
                from: *from,
                to: *b.position(),
                w: if mass > 0.0 { 1.0 / mass } else { 0.0 },
                com: b.position().inverse_transform_point(b.center_of_mass()),
                inv: [
                    col(i.m11, i.m12, i.m13),
                    col(i.m12, i.m22, i.m23),
                    col(i.m13, i.m23, i.m33),
                ],
            }
        })
        .collect();
    let frame = report.frames[0] + f as i32 + 1;
    let felt = s.step(&meet, f);
    for (((p, m), h), r) in felt.iter().zip(&meet).zip(hs).zip(&mut report.bodies) {
        if p.impulse != V3::ZERO {
            r.contact.get_or_insert(frame);
            let b = &mut w.bodies[*h];
            b.set_position(m.moved(m.to, p), true);
            b.apply_impulse(p.impulse, true);
            b.apply_torque_impulse(p.torque, true);
        }
    }
}

impl Rigid {
    /// Per active body, the pose at every frame: `[x, y, z, qx, qy, qz, qw]`.
    pub fn frames(&self, set: &Setup) -> Vec<Vec<[f64; 7]>> {
        let ns = set.world.substeps.max(1) as usize;
        set.actives()
            .map(|(i, _)| {
                let mut last: Option<Rotation> = None;
                (0..set.frames())
                    .map(|f| {
                        let p = self.path[i][(f * ns).min(self.path[i].len() - 1)];
                        let mut q = p.rotation;
                        // neighbouring keys in the same hemisphere, so linear keys never take the long way
                        if last.is_some_and(|l| l.dot(q) < 0.0) {
                            q = -q;
                        }
                        last = Some(q);
                        let t = p.translation;
                        [t.x, t.y, t.z, q.x, q.y, q.z, q.w]
                    })
                    .collect()
            })
            .collect()
    }
}

/// Pose from a [`crate::Motion::bodies`] entry.
pub fn unpack(k: &[f64; 7]) -> Pose {
    pose_of([k[0], k[1], k[2]], [k[3], k[4], k[5], k[6]])
}
