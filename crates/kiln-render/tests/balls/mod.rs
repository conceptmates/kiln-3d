/// Two balls on the same spot, `n` x `n` corners each, each with a bone of its own, as a `.glb`.
pub fn glb(n: u32) -> Vec<u8> {
    use serde_json::json;
    let (mut bin, mut views, count) = (Vec::<u8>::new(), vec![], 2 * n * n);
    let mut add = |bytes: Vec<u8>| {
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend(bytes);
    };
    let at = |i: u32| {
        let (r, s) = (i / n % n, i % n);
        let (a, b) = (std::f32::consts::PI * r as f32 / (n - 1) as f32, std::f32::consts::TAU * s as f32 / (n - 1) as f32);
        [a.sin() * b.cos(), a.cos(), -a.sin() * b.sin()]
    };
    let le = |scale: f32| (0..count).flat_map(at).flat_map(|x| (x * scale).to_le_bytes()).collect::<Vec<u8>>();
    add(le(0.5));
    add(le(1.0));
    add((0..count).flat_map(|i| [(i / (n * n)) as u8, 0, 0, 0]).collect());
    add((0..count).flat_map(|_| [1.0f32, 0.0, 0.0, 0.0]).flat_map(f32::to_le_bytes).collect());
    let quads = (0..2).flat_map(|b| (0..n - 1).flat_map(move |r| (0..n - 1).map(move |s| b * n * n + r * n + s)));
    add(quads.flat_map(|i| [i, i + n, i + n + 1, i, i + n + 1, i + 1]).flat_map(u32::to_le_bytes).collect());
    let part = |v: u32, c: u32, n: u32, t: &str| json!({"bufferView": v, "componentType": c, "count": n, "type": t});
    let mut pos = part(0, 5126, count, "VEC3");
    (pos["min"], pos["max"]) = (json!([-0.5, -0.5, -0.5]), json!([0.5, 0.5, 0.5]));
    let mut j = serde_json::to_vec(&json!({
        "asset": {"version": "2.0"}, "buffers": [{"byteLength": bin.len()}], "bufferViews": views,
        "accessors": [pos, part(1, 5126, count, "VEC3"), part(2, 5121, count, "VEC4"), part(3, 5126, count, "VEC4"),
            part(4, 5125, 12 * (n - 1) * (n - 1), "SCALAR")],
        "meshes": [{"name": "Balls", "primitives": [{"indices": 4,
            "attributes": {"POSITION": 0, "NORMAL": 1, "JOINTS_0": 2, "WEIGHTS_0": 3}}]}],
        "nodes": [{"mesh": 0, "name": "Balls"}], "scenes": [{"nodes": [0]}], "scene": 0
    }))
    .unwrap();
    j.resize(j.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    [2, (28 + j.len() + bin.len()) as u32, j.len() as u32].iter().for_each(|v| out.extend(v.to_le_bytes()));
    out.extend(b"JSON".iter().chain(&j).copied().chain((bin.len() as u32).to_le_bytes()));
    out.extend(b"BIN\0".iter().chain(&bin));
    out
}
