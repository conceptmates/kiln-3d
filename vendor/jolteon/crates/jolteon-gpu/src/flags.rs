//! kiln patch k92: every flag bit shared between Rust and `shaders.metal`, in one place. Two patches that take the same
//! bit merge without a conflict in git; here they do not compile. **A new flag goes into these lists first.**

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
    }
}

const _: () = {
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
        let shader = include_str!("shaders.metal");
        let used = after(shader, "inst.meta.y & ");
        assert!(used.len() > 10, "{used:?}");
        let all = inst::ALL.iter().fold(0, |a, b| a | b);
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
        assert!(!distinct(&[1, 2, 2]) && !distinct(&[3]) && !distinct(&[0]) && distinct(&[1, 4, 2]));
    }
}
