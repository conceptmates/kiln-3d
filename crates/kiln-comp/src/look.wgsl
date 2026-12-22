
// ---------------------------------------------------------------- lens look

// Blender's Perlin noise (blenlib noise.cc: Jenkins hash, 3D gradient noise, fBM), Copyright Blender Authors,
// GPL-2.0-or-later.
fn rotl(x: u32, k: u32) -> u32 {
    return (x << k) | (x >> (32u - k));
}
fn hash3(k: vec3<i32>) -> u32 {
    let s = 0xdeadbeefu + (3u << 2u) + 13u;
    var a = s + u32(k.x);
    var b = s + u32(k.y);
    var c = s + u32(k.z);
    c = (c ^ b) - rotl(b, 14u);
    a = (a ^ c) - rotl(c, 11u);
    b = (b ^ a) - rotl(a, 25u);
    c = (c ^ b) - rotl(b, 16u);
    a = (a ^ c) - rotl(c, 4u);
    b = (b ^ a) - rotl(a, 14u);
    c = (c ^ b) - rotl(b, 24u);
    return c;
}
fn grad3(k: vec3<i32>, v: vec3<f32>) -> f32 {
    let h = hash3(k) & 15u;
    let u = select(v.y, v.x, h < 8u);
    let vt = select(v.z, v.x, h == 12u || h == 14u);
    let w = select(vt, v.y, h < 4u);
    return select(u, -u, (h & 1u) != 0u) + select(w, -w, (h & 2u) != 0u);
}
fn perlin(at: vec3<f32>) -> f32 {
    let x = at - 100000.0 * trunc(at / 100000.0); // Blender repeats the noise every 100000
    let fl = floor(x);
    let i = vec3<i32>(fl);
    let f = x - fl;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let e = vec2<i32>(0, 1);
    let g = vec2<f32>(0.0, 1.0);
    let y0 = mix(mix(grad3(i, f), grad3(i + e.yxx, f - g.yxx), u.x),
        mix(grad3(i + e.xyx, f - g.xyx), grad3(i + e.yyx, f - g.yyx), u.x), u.y);
    let y1 = mix(mix(grad3(i + e.xxy, f - g.xxy), grad3(i + e.yxy, f - g.yxy), u.x),
        mix(grad3(i + e.xyy, f - g.xyy), grad3(i + e.yyy, f - g.yyy), u.x), u.y);
    return 0.982 * mix(y0, y1, u.z);
}
// Noise Texture `Fac`: 3D fBM, whole `detail`, lacunarity 2, normalized.
fn noise(x: vec3<f32>, detail: i32, rough: f32) -> f32 {
    var amp = 1.0;
    var top = 0.0;
    var sum = 0.0;
    var q = x;
    for (var i = 0; i <= detail; i++) {
        sum += perlin(q) * amp;
        top += amp;
        amp *= rough;
        q *= 2.0;
    }
    return 0.5 * sum / top + 0.5;
}
// Image Coordinates `Uniform`: centred, the longer side from -1 to 1.
fn uniform_uv(t: vec2<i32>) -> vec2<f32> {
    let s = vec2<f32>(p.so);
    return (vec2<f32>(t) + 0.5 - s * 0.5) / (max(s.x, s.y) * 0.5);
}
fn sstep(a: f32, b: f32, x: f32) -> f32 {
    let u = clamp((x - a) / (b - a), 0.0, 1.0);
    return u * u * (3.0 - 2.0 * u);
}

// f0 = (amount, start, end).
@compute @workgroup_size(16, 16)
fn vignette(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let d = length((vec2<f32>(t) + 0.5) / vec2<f32>(p.so) * 2.0 - 1.0);
    let v = ld_a(t);
    st_o(t, vec4<f32>(v.rgb * (1.0 - p.f0.x * sstep(p.f0.y, p.f0.z, d)), v.a));
}

// f0 = (amount in stops, cells per unit, depth, colour).
@compute @workgroup_size(16, 16)
fn grain(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let x = vec3<f32>(uniform_uv(t) * p.f0.y, p.f0.z);
    var n = vec3<f32>(noise(x, 1, 0.6));
    if (p.f0.w > 0.0) {
        n = mix(n, vec3<f32>(n.x, noise(x + p.f1.xyz, 1, 0.6), noise(x + p.f2.xyz, 1, 0.6)), p.f0.w);
    }
    let v = ld_a(t);
    st_o(t, vec4<f32>(v.rgb * pow(vec3<f32>(2.0), (n * 2.0 - 1.0) * p.f0.x), v.a));
}

// b = rows of (centre.xy, radius, 0), (colour, 0); the first one is the glow at the light, the others are ghosts.
@compute @workgroup_size(16, 16)
fn flare(@builtin(global_invocation_id) gid: vec3<u32>) {
    let t = gid2(gid);
    if (!inside(t, p.so)) {
        return;
    }
    let x = uniform_uv(t);
    let g = 1.0 + pow(distance(x, b[0].xy) / b[0].z, 2.0);
    var c = b[1].rgb / (g * g);
    for (var i = 1; i < p.n; i++) {
        let r = b[2 * i].z;
        let q = distance(x, b[2 * i].xy) / r;
        if (q < 1.0) {
            c += b[2 * i + 1].rgb * (1.0 - sstep(0.8, 1.0, q)) * (0.4 + 0.6 * q * q);
        }
    }
    let v = ld_a(t);
    st_o(t, vec4<f32>(v.rgb + c, v.a));
}

// How much a mark on the glass scatters at `t`: f1 = (smudge cells, speck cells, depth).
fn dirt(t: vec2<i32>) -> f32 {
    let x = uniform_uv(t);
    let smudge = noise(vec3<f32>(x * p.f1.x, p.f1.z), 2, 0.6);
    let speck = noise(vec3<f32>(x * p.f1.y, p.f1.z), 0, 0.5);
    return 0.1 + 0.6 * sstep(0.45, 0.7, smudge) + 1.2 * sstep(0.64, 0.74, speck);
}
