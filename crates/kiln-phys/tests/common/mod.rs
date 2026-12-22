//! Simulate `.kiln` text and read the baked tracks back.
#![allow(dead_code)]
use kiln_ir::*;
use kiln_phys::Report;

pub struct Sim {
    pub scene: Scene,
    pub rep: Report,
    pub ms: [f64; 2],
}

pub fn try_sim(src: &str) -> Result<Sim, String> {
    let s = kiln_lang::parse(&format!("kiln 1\nscene t\n{src}")).map_err(|e| e[0].to_string())?;
    let b = kiln_io::phys::bake(
        &s,
        &mut kiln_io::glb::Assets::new("."),
        kiln_io::phys::Cache::Off,
    )
    .map_err(|e| e.to_string())?;
    assert!(!b.scene.has_phys() && b.scene.physics.is_none());
    Ok(Sim {
        scene: b.scene,
        rep: b.report,
        ms: b.ms,
    })
}

pub fn sim(src: &str) -> Sim {
    try_sim(src).unwrap()
}

impl Sim {
    pub fn id(&self, name: &str) -> Id {
        self.scene.find(Kind::Object, name).unwrap()
    }
    pub fn track(&self, name: &str, prop: Prop) -> &Track {
        let id = self.id(name);
        let c = self.scene.clips.iter().flat_map(|c| &c.tracks);
        c.into_iter()
            .find(|t| t.target == id && t.prop == prop)
            .unwrap()
    }
    pub fn pos(&self, name: &str, f: f32) -> [f64; 3] {
        let v = kiln_io::extras::sample(self.track(name, Prop::Pos), f);
        [v[0] as f64, v[1] as f64, v[2] as f64]
    }
    pub fn end(&self) -> f32 {
        self.rep.frames[1] as f32
    }
    /// World matrix at a frame, as every consumer computes it.
    pub fn world(&self, name: &str, f: f32) -> math::Mat4 {
        let mut m = math::IDENTITY;
        let mut at = Some(self.id(name));
        while let Some(i) = at {
            let o = self.scene.object(i).unwrap();
            let d = |v: &[f32]| [v[0] as f64, v[1] as f64, v[2] as f64];
            let (mut t, mut q, mut s) = (
                d(&o.xf.pos),
                math::euler_to_quat(d(&o.xf.rot)),
                d(&o.xf.scale),
            );
            for tr in self
                .scene
                .clips
                .iter()
                .flat_map(|c| &c.tracks)
                .filter(|t| t.target == i)
            {
                let v = kiln_io::extras::sample(tr, f);
                match tr.prop {
                    Prop::Pos => t = d(&v),
                    Prop::Rot => q = math::euler_to_quat(d(&v)),
                    Prop::Quat => q = [v[0] as f64, v[1] as f64, v[2] as f64, v[3] as f64],
                    Prop::Scale => s = d(&v),
                    _ => {}
                }
            }
            m = math::mat4_mul(&math::trs_to_mat4(t, q, s), &m);
            at = o.parent;
        }
        m
    }
    /// World-space vertices of an object's mesh at a frame (morph targets applied).
    pub fn verts(&self, name: &str, f: f32) -> Vec<[f64; 3]> {
        let o = self.scene.object(self.id(name)).unwrap();
        let ObjKind::Mesh(mi) = &o.kind else { panic!() };
        let m = self.scene.mesh(mi.mesh).unwrap();
        let d = match &m.src {
            MeshSrc::Inline(d) => (**d).clone(),
            MeshSrc::Prim(p) => kiln_io::prim::build(p),
            _ => panic!(),
        };
        let w = self
            .scene
            .clips
            .iter()
            .flat_map(|c| &c.tracks)
            .find(|t| t.target == o.id && t.prop == Prop::Morph)
            .map(|t| kiln_io::extras::sample(t, f))
            .unwrap_or_default();
        let x = self.world(name, f);
        let mut out = vec![];
        for p in &d.prims {
            for (i, v) in p.positions.iter().enumerate() {
                let mut q = v.map(|x| x as f64);
                for (t, w) in p.targets.iter().zip(&w) {
                    (0..3).for_each(|k| q[k] += t.positions[i][k] as f64 * *w as f64);
                }
                out.push(math::mat4_point(&x, q));
            }
        }
        out
    }
}
