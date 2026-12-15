//! Reflect X for DevX glTF and Bevy. Local scale is unchanged. Both conversions are involutions for unit rotations.
pub fn position([x, y, z]: [f32; 3]) -> [f32; 3] {
    [-x, y, z]
}
pub fn rotation([x, y, z, w]: [f32; 4]) -> [f32; 4] {
    let q = [x, -y, -z, w];
    let length = q.iter().map(|n| n * n).sum::<f32>().sqrt();
    if length > 1e-6 && length.is_finite() {
        q.map(|n| n / length)
    } else {
        [0., 0., 0., 1.]
    }
}
pub fn unity_bindpose_row_major_to_gltf_col_major(m: &[f32; 16]) -> [f32; 16] {
    // `m` is row-major: r*4 + c. Conjugating by S flips sign when (r == 0) ^ (c == 0).
    let mut s = [0.0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            let flip = (r == 0) ^ (c == 0);
            let v = m[r * 4 + c];
            s[r * 4 + c] = if flip { -v } else { v };
        }
    }
    // Transpose row-major -> column-major for glTF.
    [
        s[0], s[4], s[8], s[12], s[1], s[5], s[9], s[13], s[2], s[6], s[10], s[14], s[3], s[7],
        s[11], s[15],
    ]
}
