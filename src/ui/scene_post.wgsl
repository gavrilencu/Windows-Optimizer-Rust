// Post-processing: bright parts are blurred at a quarter of the size and added back.
@group(0) @binding(0) var a_tex: texture_2d<f32>;
@group(0) @binding(1) var b_tex: texture_2d<f32>;
@group(0) @binding(2) var lin: sampler;
@group(0) @binding(3) var<uniform> post: vec4f; // xy: blur step, z: sRGB target, w: bloom

struct Quad { @builtin(position) clip: vec4f, @location(0) uv: vec2f }
@vertex fn vs_quad(@builtin(vertex_index) i: u32) -> Quad {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Quad(vec4f(p * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), p);
}
@fragment fn fs_bright(i: Quad) -> @location(0) vec4f {
    let s = 1.0 / vec2f(textureDimensions(a_tex));
    var c = vec3f(0.0);
    for (var k = 0; k < 4; k++) {
        let o = vec2f(f32(k & 1) * 2.0 - 1.0, f32(k >> 1u) * 2.0 - 1.0);
        let t = min(textureSampleLevel(a_tex, lin, i.uv + o * s, 0.0).rgb, vec3f(6.0));
        let m = max(t.r, max(t.g, t.b));
        c += t * smoothstep(0.55, 1.4, m);
    }
    return vec4f(c * 0.25, 1.0);
}
@fragment fn fs_blur(i: Quad) -> @location(0) vec4f {
    var c = vec3f(0.0);
    var sum = 0.0;
    for (var k = -8; k <= 8; k++) {
        let w = exp(-f32(k * k) / 22.0);
        c += textureSampleLevel(a_tex, lin, i.uv + post.xy * f32(k), 0.0).rgb * w;
        sum += w;
    }
    return vec4f(c / sum, 1.0);
}
fn film(x: vec3f) -> vec3f {
    let t = clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3f(0.0), vec3f(1.0));
    return pow(t, vec3f(1.0 / 2.2));
}
@fragment fn fs_final(i: Quad) -> @location(0) vec4f {
    let s = textureSampleLevel(a_tex, lin, i.uv, 0.0);
    let glow = textureSampleLevel(b_tex, lin, i.uv, 0.0).rgb * post.w;
    let solid = film(s.rgb / max(s.a, 0.05) + glow);
    let thin = film(s.rgb + glow);
    let grain = (fract(sin(dot(i.clip.xy, vec2f(12.9898, 78.233))) * 43758.5453) - 0.5) / 255.0;
    var c = mix(thin, solid * s.a + thin * (1.0 - s.a) * step(s.a, 0.99), smoothstep(0.0, 0.05, s.a));
    // Nothing may be cut off at the border of the picture.
    let e = smoothstep(vec2f(0.0), vec2f(0.03, 0.05), i.uv) * smoothstep(vec2f(1.0), vec2f(0.97, 0.95), i.uv);
    c = max(c + grain, vec3f(0.0)) * e.x * e.y;
    if (post.z > 0.5) { c = pow(c, vec3f(2.2)); }
    return vec4f(c, s.a * e.x * e.y);
}
