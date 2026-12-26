// Logo rasteriser, shared by the app window and build.rs (which writes the .ico).

/// Distance from a point to a line segment.
fn seg(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dy).powi(2)).sqrt()
}

/// RGBA pixels: a blue rounded square with a white lightning bolt.
pub fn render(size: u32) -> Vec<u8> {
    const BOLT: [(f32, f32); 6] =
        [(0.56, 0.14), (0.26, 0.55), (0.47, 0.55), (0.43, 0.86), (0.74, 0.44), (0.53, 0.44)];
    let px = 1.0 / size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) * px, (y as f32 + 0.5) * px);
            let q = ((p.0 - 0.5).abs() - 0.26, (p.1 - 0.5).abs() - 0.26);
            let outside = (q.0.max(0.0).powi(2) + q.1.max(0.0).powi(2)).sqrt() + q.0.max(q.1).min(0.0);
            let alpha = ((0.22 - outside) / px + 0.5).clamp(0.0, 1.0);
            let (mut inside, mut edge) = (false, f32::MAX);
            for i in 0..BOLT.len() {
                let (a, b) = (BOLT[i], BOLT[(i + 1) % BOLT.len()]);
                edge = edge.min(seg(p, a, b));
                if (a.1 > p.1) != (b.1 > p.1) && p.0 < (b.0 - a.0) * (p.1 - a.1) / (b.1 - a.1) + a.0 {
                    inside = !inside;
                }
            }
            let signed = if inside { edge } else { -edge };
            let bolt = (signed / px + 0.5).clamp(0.0, 1.0);
            let mix = |bg: f32| (bg + (255.0 - bg) * bolt) as u8;
            out.extend([mix(64.0 + 24.0 * p.0), mix(112.0 - 20.0 * p.1), mix(255.0 - 30.0 * p.1), (alpha * 255.0) as u8]);
        }
    }
    out
}
