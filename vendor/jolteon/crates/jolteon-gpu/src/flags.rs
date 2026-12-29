//! kiln patch k92: every flag bit shared between Rust and `shaders.metal`, in one place. Two patches that take the same
//! bit merge without a conflict in git; here they do not compile. **A new flag goes into these lists first.**

/// `GpuInstance.meta.y` of a mesh copy: the bits from here on number its object (m02). Of anything else: the object's
/// `SceneObject::kiln_vary` (m19).
pub const ROW_SHIFT: u32 = 12;
/// Of `inst::STRANDS` and of nothing else (k224: ask for both bits): the strands are flat blades with the object's material (k87). Bits 12-15 hold their segments.
pub const BLADES: u32 = 1 << (ROW_SHIFT + 4);

/// Mist over water: light goes on through it with little loss (k110). Quads are never a closed body, so the pair is free.
/// The path tracer has it as the number 1056.
pub const MIST: u32 = inst::QUADS | inst::SOLID;

macro_rules! bits {
    ($(#[$m:meta])* $vis:vis mod $name:ident { $($(#[$d:meta])* $id:ident = $bit:expr;)* }) => {
        $(#[$m])*
        $vis mod $name {
            $($(#[$d])* pub const $id: u32 = 1 << $bit;)*
            pub const ALL: &[u32] = &[$($id),*];
            const _: () = assert!(super::distinct(ALL), "two flags share a bit");
        }
    };
}

/// Whether every entry is one bit and no two are the same.
pub(crate) const fn distinct(bits: &[u32]) -> bool {
    let (mut i, mut seen) = (0, 0u32);
    while i < bits.len() {
        if bits[i].count_ones() != 1 || seen & bits[i] != 0 {
            return false;
        }
        seen |= bits[i];
        i += 1;
    }
    true
}

bits! {
    /// `GpuInstance.meta.y`.
    pub mod inst {
        NORMALS = 0;
        TANGENTS = 1;
        /// Some material cuts, blends or culls.
        ALPHA = 2;
        TRANSMISSIVE = 3;
        /// The merged world-space mesh of everything that never moves.
        STATIC = 4;
        /// A particle system's quads (k90).
        QUADS = 5;
        /// A copy of a mesh from the pool (k90).
        COPY = 6;
        /// Quads round and soft at the rim (k90).
        ROUND = 7;
        /// Half of the light passes through (k90).
        SOFT = 8;
        /// Lights carry its glow (k90).
        LIT = 9;
        /// A closed body: translucent light crosses it (k82).
        SOLID = 10;
        /// Fur, hair or grass (k87): bits 12-15 hold the segments per strand, bit 16 = the strands are flat blades with the
        /// object's material.
        STRANDS = 11;
        // Bits 12 to 31 of a COPY: its object's row in the graph table (m02); of a mesh: `SceneObject::kiln_vary` (m19).
        // Both start at `ROW_SHIFT`.
    }
}

bits! {
    /// `GpuFrameParams.opts.x`.
    pub mod frame {
        TRANSMISSIVE = 0;
        ALPHA_MASK = 1;
        AREA_LIGHTS = 2;
        /// Blended materials in their own pass.
        BLEND = 3;
        /// k15
        TEX_LOD = 4;
        /// k16
        WORLD_SH_L1 = 5;
        /// k20
        BLEND_OVERLAP = 6;
        /// k38
        ISOTROPIC = 7;
        /// k39
        SSR = 8;
        SSR_HISTORY = 9;
        /// k52
        CENTRE_SHADOWS = 10;
        /// k90
        PARTICLES = 11;
        /// m17: refracted rays are traced
        REFRACTION = 12;
        /// k97
        QMC = 13;
        /// k98
        AUX_MEAN = 14;
        /// k118: some glass lets light rays through
        CLEAR_GLASS = 15;
        /// k142: `albedo_rough` keeps the hit of the camera ray for the velocity pass
        KEEP_HIT = 16;
        /// k142: nobody reads the history and motion vectors of this sample
        NO_HISTORY = 17;
        /// k142: the see-through pass writes the velocity too
        VEL_TOO = 18;
        /// k142: the alpha groups hold BLEND surfaces only, all left to the see-through pass
        BLEND_ONLY = 19;
        /// k140: another place in every pixel
        SPREAD = 20;
        /// k140: a sample that tiles which need only a few of them leave out
        FEW = 21;
        /// k132: camera rays count as rays that left a surface
        EYE_IS_SURFACE = 22;
        /// k110: some material is water
        WATER = 24;
    }
}

const _: () = {
    let mut i = 0;
    while i < inst::ALL.len() {
        assert!(inst::ALL[i] < 1 << ROW_SHIFT, "an instance flag in the row number of mesh copies");
        i += 1;
    }
    use jolteon_ir::*;
    assert!(
        distinct(&[
            LOBE_METAL,
            LOBE_TRANSMISSION,
            LOBE_THIN_WALLED,
            LOBE_COAT,
            LOBE_FUZZ,
            LOBE_THIN_FILM,
            LOBE_SSS,
            LOBE_EMISSION,
            LOBE_UNLIT,
            LOBE_ANISO,
            LOBE_ALPHA_MASK,
            LOBE_ALPHA_BLEND,
            LOBE_DOUBLE_SIDED,
            LOBE_CULL_BACK,
            LOBE_GLOSSY_TINT,
            LOBE_ASHIKHMIN_VELVET,
            LOBE_MIXED_GLOSSY,
            LOBE_VERTEX_COLOR,
            LOBE_GLASS_TINT,
            LOBE_CLEAR_SHADOW,
            LOBE_FOG_IN,
            LOBE_GRAPH_GLASS,
            LOBE_ALL_GLASS,
            LOBE_OPEN_COAT,
        ]),
        "two material flags share a bit"
    );
};

#[cfg(test)]
mod tests {
    use super::*;

    /// The numbers in `text` right after each `mark`.
    fn after(text: &str, mark: &str) -> Vec<u32> {
        text.split(mark)
            .skip(1)
            .filter_map(|t| t.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok())
            .collect()
    }

    /// The shader tests no bit that is missing from the lists, and the writers use the names.
    #[test]
    fn the_shader_uses_listed_bits_only() {
        let shader = concat!(include_str!("shaders.metal"), include_str!("kiln_mat.metal"), include_str!("kiln_mat_shade.metal"), include_str!("kiln_mat_hits.metal"), include_str!("kiln_mat_path.metal"));
        let used = after(shader, "inst.meta.y & ");
        assert!(used.len() > 10, "{used:?}");
        let all = inst::ALL.iter().fold(BLADES, |a, b| a | b);
        let more = after(shader, "inst_id].meta.y & ");
        for b in used.iter().chain(&more).chain(&after(shader, "ci.meta.y & ")) {
            assert_eq!(b & !all, 0, "instance flag {b} is not in flags::inst");
        }
        let used = after(shader, "fp.opts.x & ");
        assert!(used.len() > 10, "{used:?}");
        let all = frame::ALL.iter().fold(0, |a, b| a | b);
        for b in used {
            assert_eq!(b & !all, 0, "frame flag {b} is not in flags::frame");
        }
        assert!(shader.contains(&format!("#define KILN_WATER {:#x}u", frame::WATER)) && shader.contains(&format!(".meta.y & {MIST}u) != {MIST}u")));
        assert!(!distinct(&[1, 2, 2]) && !distinct(&[3]) && !distinct(&[0]) && distinct(&[1, 4, 2]));
    }
}
