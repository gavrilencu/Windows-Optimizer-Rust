struct Globals {
    view: mat4x4f,
    sun: mat4x4f,
    eye: vec4f,     // w: time
    light: vec4f,   // to the light; w: 1 in the light theme
    accent: vec4f,  // linear; w: processor load
    look: vec4f,    // y: brightness of the signals
}
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_cmp: sampler_comparison;

struct BoxIn {
    @location(0) sign: vec3f,
    @location(1) normal: vec3f,
    @location(2) centre: vec4f, // w: edge radius
    @location(3) half: vec4f,   // w: kind (0 plain, 1 core, 2 board)
    @location(4) base: vec4f,   // w: metal
    @location(5) glow: vec4f,   // w: roughness
}
struct BoxOut {
    @builtin(position) clip: vec4f,
    @location(0) pos: vec3f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) base: vec4f,
    @location(3) @interpolate(flat) glow: vec4f,
    @location(4) @interpolate(flat) kind: f32,
    @location(5) up: f32,
}

fn corner(i: BoxIn) -> vec3f {
    return i.centre.xyz + i.sign * (i.half.xyz - i.centre.w) + i.normal * i.centre.w;
}

@vertex fn vs_shadow(i: BoxIn) -> @builtin(position) vec4f {
    return g.sun * vec4f(corner(i), 1.0);
}

@vertex fn vs_box(i: BoxIn) -> BoxOut {
    var o: BoxOut;
    o.pos = corner(i);
    o.clip = g.view * vec4f(o.pos, 1.0);
    o.normal = i.normal;
    o.base = i.base;
    o.glow = i.glow;
    o.kind = i.half.w;
    o.up = clamp((o.pos.y - i.centre.y) / i.half.y * 0.5 + 0.5, 0.0, 1.0);
    return o;
}

fn shade(pos: vec3f, n: vec3f) -> f32 {
    let p = g.sun * vec4f(pos + n * 0.03, 1.0);
    let uv = vec2f(p.x, -p.y) * 0.5 + 0.5;
    var s = 0.0;
    for (var x = -1; x <= 1; x++) {
        for (var y = -1; y <= 1; y++) {
            s += textureSampleCompareLevel(shadow_map, shadow_cmp, uv + vec2f(f32(x), f32(y)) * 1.1 / 1024.0, p.z - 0.002);
        }
    }
    return s / 9.0;
}

// A photo studio: soft overhead panels, a horizon, and a coloured light behind.
fn studio(d: vec3f, rough: f32) -> vec3f {
    let day = g.light.w;
    var c = mix(vec3f(0.035, 0.04, 0.055), vec3f(0.17, 0.19, 0.24), smoothstep(-0.4, 1.0, d.y));
    c = mix(c, mix(vec3f(0.45), vec3f(0.95), smoothstep(-0.4, 0.9, d.y)), day);
    let soft = 0.04 + rough * 0.5;
    let a = smoothstep(0.34 + soft, 0.34 - soft, abs(d.x + 0.35)) * smoothstep(0.35 - soft, 0.35 + soft, d.y);
    let b = smoothstep(0.10 + soft, 0.10 - soft, abs(d.x - 0.62)) * smoothstep(0.1 - soft, 0.1 + soft, d.y);
    c += vec3f(1.0, 1.02, 1.08) * (a * 0.75 + b * 0.9) * mix(1.0, 0.55, day) * (1.0 - rough * 0.6);
    c += g.accent.rgb * smoothstep(0.0, 1.0, -d.z) * smoothstep(-0.3, 0.3, d.y) * 0.5 * (1.0 - day * 0.8);
    return c;
}

@fragment fn fs_box(i: BoxOut) -> @location(0) vec4f {
    let n = normalize(i.normal);
    let v = normalize(g.eye.xyz - i.pos);
    let l = g.light.xyz;
    let h = normalize(l + v);
    let rough = i.glow.w;
    let metal = i.base.w;
    var base = i.base.rgb;
    if (i.kind == 2.0 && n.y > 0.5) {
        // Copper planes under the lacquer.
        let q = abs(fract(i.pos.xz * 2.5) - 0.5);
        let w = fwidth(i.pos.xz * 2.5);
        let line = max(smoothstep(0.5 - w.x * 1.5, 0.5, q.x), smoothstep(0.5 - w.y * 1.5, 0.5, q.y));
        base *= 1.0 + line * mix(0.35, -0.05, g.light.w);
    }
    let nl = max(dot(n, l), 0.0) * shade(i.pos, n);
    let nh = clamp(dot(n, h), 0.0, 1.0);
    let nv = clamp(dot(n, v), 0.001, 1.0);
    let a2 = pow(max(rough, 0.08), 4.0);
    let d = a2 / (3.14159 * pow(nh * nh * (a2 - 1.0) + 1.0, 2.0));
    let f0 = mix(vec3f(0.04), base, metal);
    let fres = f0 + (max(vec3f(1.0 - rough), f0) - f0) * pow(1.0 - nv, 5.0);
    let day = g.light.w;
    let sun = mix(vec3f(1.9, 1.95, 2.1), vec3f(1.5, 1.47, 1.42), day);
    // Darker where a part meets the board.
    let ao = mix(0.45, 1.0, smoothstep(-0.05, 0.55, i.pos.y + max(n.y, 0.0)));
    var c = base * (1.0 - metal) * (sun * nl * 0.6 + studio(n, 1.0) * ao);
    c += fres * (sun * nl * min(d, 12.0) * 0.18 + studio(reflect(-v, n), rough) * ao);
    // Light the cores throw on what is around them.
    let r = length(i.pos.xz - vec2f(-0.6, -0.1));
    c += g.accent.rgb * base * exp(-max(r - 1.0, 0.0) * 1.5) * (0.25 + g.accent.w) * max(0.35, dot(n, normalize(vec3f(-0.6, 0.8, -0.1) - i.pos))) * mix(1.6, 0.25, day);
    if (i.kind == 1.0) {
        c += i.glow.rgb * (0.10 + 0.9 * pow(clamp(i.up, 0.0, 1.0), 2.0)) * mix(0.75, 1.0, max(n.y, 0.0));
        c += i.glow.rgb * pow(1.0 - nv, 3.0) * 0.5;
    } else {
        c += i.glow.rgb;
    }
    return vec4f(c, 1.0);
}

struct FlatIn {
    @location(0) pos: vec3f,
    @location(1) uv: vec2f,   // across (-1..1), along
    @location(2) seed: vec2f, // seed, kind (0 trace, 1 pad, 2 ground)
}
struct FlatOut {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) seed: vec2f,
}
@vertex fn vs_flat(i: FlatIn) -> FlatOut {
    return FlatOut(g.view * vec4f(i.pos, 1.0), i.uv, i.seed);
}
@fragment fn fs_flat(i: FlatOut) -> @location(0) vec4f {
    let day = g.light.w;
    if (i.seed.y == 2.0) {
        let q = max(abs(i.uv) - vec2f(0.42, 0.34), vec2f(0.0));
        let f = pow(clamp(1.0 - length(q) / 0.55, 0.0, 1.0), 2.2);
        return mix(vec4f(g.accent.rgb * f * 0.055, 0.0), vec4f(0.0, 0.0, 0.0, f * 0.22), day);
    }
    let copper = mix(g.accent.rgb * 0.10 + 0.025, g.accent.rgb * 0.35 + 0.35, day);
    if (i.seed.y == 1.0) {
        let r = length(i.uv);
        let w = fwidth(r);
        let ring = smoothstep(1.0, 1.0 - w, r) * smoothstep(0.42 - w, 0.42, r);
        return vec4f(copper * 1.8, 1.0) * ring;
    }
    let edge = 1.0 - smoothstep(0.7, 1.0, abs(i.uv.x));
    let run = fract(i.uv.y * 0.34 - g.eye.w * (0.22 + 0.16 * fract(i.seed.x * 7.3)) + i.seed.x);
    let comet = pow(run, 14.0) * smoothstep(1.0, 0.985, run);
    let hot = g.accent.rgb * comet * g.look.y;
    return vec4f(copper + mix(hot * 3.2, hot * 0.5 - copper * comet * 0.9, day), 1.0) * edge;
}
