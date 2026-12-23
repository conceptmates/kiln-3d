//! `inspect` reads that answer what agents asked Blender for with bpy `run` calls in agent test v8
//! (11 of 13 calls): `what=keys`, `rot`, `joints`, `mesh`, `planes`, `lineart` ([`crate::probe`]).
use super::*;
use crate::probe;

impl Server {
    /// Objects named by `sel=` (None: no sel).
    fn sel_ids(scene: &Scene, m: &Map<String, Value>) -> Result<Option<Vec<Id>>, Vec<ToolError>> {
        match s(m, "sel")? {
            None => Ok(None),
            Some(q) => Ok(Some(
                kiln_ir::select(scene, &q)
                    .map_err(|i| e1("E_SEL", i.msg, i.hint))?
                    .into_iter()
                    .filter(|id| scene.object(*id).is_some())
                    .collect(),
            )),
        }
    }

    /// The frames a per-frame read samples: `frames=`, else `frame=`, else (`spread`) five
    /// frames across the timeline or its start.
    fn read_frames(
        scene: &Scene,
        m: &Map<String, Value>,
        poses: Option<&[i32]>,
        spread: bool,
    ) -> Result<Vec<i32>, Vec<ToolError>> {
        if let Some(p) = poses {
            return Ok(p.to_vec());
        }
        if let Some(f) = int(m, "frame")? {
            return Ok(vec![f as i32]);
        }
        let (a, b) = (
            scene.timeline.start,
            scene.timeline.end.max(scene.timeline.start),
        );
        if !spread {
            return Ok(vec![a]);
        }
        let mut v: Vec<i32> = (0..5).map(|i| a + (b - a) * i / 4).collect();
        v.dedup();
        Ok(v)
    }

    /// One read (`w`): its reply text.
    pub(super) fn read(&mut self, w: &str, m: &Map<String, Value>, poses: Option<&[i32]>) -> R {
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let scene = Arc::new(pr.scene.clone());
        let ids = Self::sel_ids(&scene, m)?;
        let t = match w {
            "keys" => {
                let clips = probe::load_clips(&scene, &mut pr.cache_mut().assets);
                let t = probe::keys(&scene, &clips, ids.as_deref());
                let r = crate::rigcheck::keys(&scene);
                if r.is_empty() {
                    t
                } else if scene.clips.is_empty() {
                    r.trim_start().to_string()
                } else {
                    t + &r
                }
            }
            "rot" => {
                let anim = pr.anim(&scene);
                let ids = ids.unwrap_or_else(|| {
                    scene
                        .objects
                        .iter()
                        .map(|o| o.id)
                        .filter(|id| {
                            anim.tracks.get(id).is_some_and(|ts| {
                                ts.iter().any(|t| {
                                    matches!(t.prop, kiln_ir::Prop::Rot | kiln_ir::Prop::Quat)
                                })
                            })
                        })
                        .take(12)
                        .collect()
                });
                if ids.is_empty() {
                    return Ok("no object has rotation keys; sel=<names> reads any object".into());
                }
                let f = Self::read_frames(&scene, m, poses, true)?;
                probe::rot(&scene, &anim, &ids, &f)
            }
            "joints" => {
                let anim = pr.anim(&scene);
                let f = Self::read_frames(&scene, m, poses, false)?;
                if scene.objects.iter().any(|o| !o.rig.is_empty()) {
                    // rig lines: bones posed by kiln-rig (as Blender's armature), then the checks
                    let names: Option<Vec<String>> =
                        s(m, "sel")?.map(|q| q.split(',').map(|x| x.trim().to_string()).collect());
                    let mut t = String::new();
                    if !scene.skins.is_empty() {
                        t += &probe::joints(&scene, &anim, ids.as_deref(), &f);
                    }
                    let dir = pr.dir.clone();
                    let (low, _) = crate::rigcheck::walked(&scene, &dir);
                    t += &crate::rigcheck::joints(&low, &anim, names.as_deref(), &f);
                    t += &crate::rigcheck::lines(&scene, &anim, &dir, pr.rigs_mut());
                    t.trim_start().to_string()
                } else {
                    probe::joints(&scene, &anim, ids.as_deref(), &f)
                }
            }
            "mesh" | "planes" => {
                let f = Self::read_frames(&scene, m, None, false)?[0];
                let geo = pr.geo(&scene, f);
                let planes = w == "planes" || ids.as_ref().is_some_and(|v| v.len() <= 4);
                let ids = ids.unwrap_or_else(|| scene.objects.iter().map(|o| o.id).collect());
                probe::meshes(&scene, &geo, &ids, planes)
            }
            "lineart" => probe::lineart(&scene),
            _ => return Err(e1("E_ARG", format!("unknown read '{w}'"), "what=help")),
        };
        if t.contains("⟨fix ") {
            // rig checks: their fix markers become one checked `fix:` block, as in edit replies
            let mut dg = std::mem::take(&mut self.digest);
            let proj = &mut self.proj;
            let t = dg.apply(&t, &mut |e| proj.as_mut().is_some_and(|p| p.dry_edit(e)));
            self.digest = dg;
            return Ok(t);
        }
        Ok(t)
    }
}
