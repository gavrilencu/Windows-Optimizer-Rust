//! The 3D motherboard on the dashboard. Every core is one thread of this PC and rises with its
//! load; the memory and drive lights show how full they are.
//!
//! Drawn into its own picture with the graphics card, then placed on the page.

use std::sync::Arc;

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, ScreenDescriptor};
use eframe::wgpu::{self, util::DeviceExt};

use super::theme::pal;

type V3 = [f32; 3];
const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SHADOW: u32 = 1024;
const CPU: V3 = [-0.6, 0.0, -0.1];
const DIMMS: [f32; 4] = [1.75, 2.2, 2.65, 3.1];
const YAW: f32 = -0.5;
const PITCH: f32 = 0.66;
const DISTANCE: f32 = 17.0;

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn scale(a: V3, k: f32) -> V3 {
    a.map(|v| v * k)
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn unit(a: V3) -> V3 {
    scale(a, 1.0 / dot(a, a).sqrt())
}

/// A colour as light, not as screen values.
fn linear(c: Color32) -> V3 {
    let r = egui::Rgba::from(c);
    [r.r(), r.g(), r.b()]
}

/// The part under the pointer, or named by a figure beside the scene.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Cpu(Option<usize>),
    Memory,
    Drive,
}

impl Part {
    fn index(self) -> usize {
        match self {
            Part::Cpu(_) => 0,
            Part::Memory => 1,
            Part::Drive => 2,
        }
    }
}

/// What the scene shows, each from 0 to 1.
pub struct Live<'a> {
    pub threads: &'a [f32],
    pub memory: f32,
    pub drive: f32,
    pub drive_color: Color32,
}

pub struct Scene {
    /// Seconds of animation shown so far.
    time: f32,
    cores: Vec<f32>,
    memory: f32,
    drive: f32,
    /// Offset from the resting view, by dragging and by where the pointer is.
    turn: Vec2,
    lean: Vec2,
    /// How strongly each part stands out.
    focus: [f32; 3],
    traces: Arc<Vec<f32>>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            time: 0.0,
            cores: Vec::new(),
            memory: 0.0,
            drive: 0.0,
            turn: Vec2::ZERO,
            lean: Vec2::ZERO,
            focus: [1.0; 3],
            traces: Arc::new(traces()),
        }
    }
}

struct Camera {
    eye: V3,
    right: V3,
    up: V3,
    fwd: V3,
    /// Centre and scale in points, relative to the picture.
    at: Vec2,
    focal: f32,
}

impl Camera {
    fn matrix(&self, size: Vec2) -> [f32; 16] {
        let (near, far) = (4.0, 60.0);
        let a = far / (far - near);
        let row = |axis: V3, k: f32, shift: f32| {
            let r = add(scale(axis, k), scale(self.fwd, shift));
            [r[0], r[1], r[2], -dot(r, self.eye)]
        };
        let mut z = row(self.fwd, a, 0.0);
        z[3] -= near * a;
        columns([
            row(self.right, 2.0 * self.focal / size.x, 2.0 * self.at.x / size.x - 1.0),
            row(self.up, 2.0 * self.focal / size.y, 1.0 - 2.0 * self.at.y / size.y),
            z,
            row(self.fwd, 1.0, 0.0),
        ])
    }

    fn ray(&self, p: Vec2) -> V3 {
        let d = (p - self.at) / self.focal;
        add(self.fwd, add(scale(self.right, d.x), scale(self.up, -d.y)))
    }
}

fn columns(rows: [[f32; 4]; 4]) -> [f32; 16] {
    std::array::from_fn(|i| rows[i % 4][i / 4])
}

/// Distance along the ray to a box, if it is hit.
fn hit(eye: V3, ray: V3, centre: V3, half: V3) -> Option<f32> {
    let (mut near, mut far) = (0.0f32, f32::MAX);
    for i in 0..3 {
        let a = (centre[i] - half[i] - eye[i]) / ray[i];
        let b = (centre[i] + half[i] - eye[i]) / ray[i];
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far).then_some(near)
}

/// Cells per side, and the space for one core.
fn grid(threads: usize) -> (usize, usize, f32) {
    let across = (threads as f32).sqrt().ceil().max(1.0) as usize;
    (across, threads.div_ceil(across), 2.1 / across as f32)
}

fn core_box(i: usize, threads: usize, load: f32) -> (V3, V3) {
    let (across, deep, cell) = grid(threads);
    let h = 0.09 + 0.62 * load;
    let x = CPU[0] + (i % across) as f32 * cell - (across - 1) as f32 * cell / 2.0;
    let z = CPU[2] + (i / across) as f32 * cell - (deep - 1) as f32 * cell / 2.0;
    ([x, 0.24 + h, z], [cell * 0.4, h, cell * 0.4])
}

impl Scene {
    fn camera(&self, size: Vec2, stage: Rect) -> Camera {
        let sway = vec2((self.time * 0.32).sin() * 0.16, (self.time * 0.23).sin() * 0.025);
        let yaw = YAW + sway.x + self.turn.x + self.lean.x * 0.12;
        let pitch = (PITCH + sway.y + self.turn.y + self.lean.y * 0.06).clamp(0.2, 1.35);
        let target = [0.0, 0.15 + 0.05 * (self.time * 0.8).sin(), 0.0];
        let back = [yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos()];
        let eye = add(target, scale(back, DISTANCE));
        let fwd = scale(back, -1.0);
        let right = unit(cross(fwd, [0.0, 1.0, 0.0]));
        let focal = (stage.width() / 8.9).min(stage.height() / 5.8) * DISTANCE;
        Camera { eye, right, up: cross(right, fwd), fwd, at: stage.center().to_vec2().min(size), focal }
    }

    /// Move everything a little closer to where it belongs. `dt` of zero shows the end state.
    fn advance(&mut self, dt: f32, live: &Live, hot: Option<Part>, lean: Vec2) {
        self.cores.resize(live.threads.len(), 0.0);
        let k = |speed: f32| if dt > 0.0 { 1.0 - (-dt * speed).exp() } else { 1.0 };
        self.time = if dt > 0.0 { self.time + dt } else { self.time.max(6.0) };
        for (c, t) in self.cores.iter_mut().zip(live.threads) {
            *c += (t - *c) * k(5.0);
        }
        self.memory += (live.memory - self.memory) * k(3.0);
        self.drive += (live.drive - self.drive) * k(3.0);
        self.lean += (lean - self.lean) * k(4.0);
        for (i, f) in self.focus.iter_mut().enumerate() {
            let goal = hot.map_or(1.0, |h| if h.index() == i { 1.7 } else { 0.3 });
            *f += (goal - *f) * k(9.0);
        }
    }

    fn pick(&self, cam: &Camera, p: Vec2) -> Option<Part> {
        let ray = cam.ray(p);
        let n = self.cores.len();
        let mut found: Vec<(f32, Part)> = Vec::new();
        let mut test = |c, h, part| found.extend(hit(cam.eye, ray, c, h).map(|d| (d, part)));
        for (i, load) in self.cores.iter().enumerate() {
            let (c, h) = core_box(i, n, *load);
            test(c, h, Part::Cpu(Some(i)));
        }
        test([CPU[0], 0.1, CPU[2]], [1.45, 0.12, 1.45], Part::Cpu(None));
        for x in DIMMS {
            test([x, 0.5, -0.35], [0.2, 0.55, 1.75], Part::Memory);
        }
        test([-3.2, 0.12, -0.1], [0.55, 0.16, 1.3], Part::Drive);
        found.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|f| f.1)
    }

    /// Paint into `rect`, with the board inside `stage`. Returns the part under the pointer.
    /// `named` is a part that the text beside the scene points at.
    pub fn show(&mut self, ui: &mut egui::Ui, rect: Rect, stage: Rect, live: &Live, named: Option<Part>, animate: bool) -> (egui::Response, Option<Part>) {
        let r = ui.interact(stage, ui.scope_id().with("scene"), egui::Sense::click_and_drag());
        let size = rect.size();
        let place = stage.translate(-rect.min.to_vec2());
        if r.dragged() {
            let d = r.drag_delta();
            self.turn.x -= d.x * 0.008;
            self.turn.y = (self.turn.y + d.y * 0.006).clamp(0.2 - PITCH, 1.35 - PITCH);
        }
        if r.double_clicked() {
            self.turn = Vec2::ZERO;
        }
        let pointer = r.hover_pos();
        let part = pointer.filter(|_| !r.dragged()).and_then(|p| self.pick(&self.camera(size, place), p - rect.min));
        let lean = pointer.map_or(Vec2::ZERO, |p: Pos2| (p - stage.center()) / stage.size() * 2.0);
        // After a pause the scene goes on from where it was.
        let dt = if animate { ui.input(|i| i.unstable_dt).clamp(0.001, 0.1) } else { 0.0 };
        self.advance(dt, live, named.or(part), if animate { lean } else { Vec2::ZERO });

        let cam = self.camera(size, place);
        let px = ui.ctx().pixels_per_point();
        let frame = Frame {
            globals: self.globals(&cam, size),
            boxes: self.boxes(live),
            traces: self.traces.clone(),
            size: [(size.x * px).round().clamp(1.0, 4096.0) as u32, (size.y * px).round().clamp(1.0, 4096.0) as u32],
        };
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, frame));
        (r, part)
    }

    fn globals(&self, cam: &Camera, size: Vec2) -> Vec<f32> {
        let to_light = unit([-0.5, 1.0, 0.28]);
        let right = unit(cross([0.0, 0.0, -1.0], to_light));
        let up = cross(to_light, right);
        let flat = |a: V3, k: f32, o: f32| [a[0] * k, a[1] * k, a[2] * k, o];
        let sun = columns([flat(right, 1.0 / 5.6, 0.0), flat(up, 1.0 / 5.6, 0.0), flat(to_light, -1.0 / 20.0, 0.5), [0.0, 0.0, 0.0, 1.0]]);
        let load = self.cores.iter().sum::<f32>() / self.cores.len().max(1) as f32;
        let a = linear(pal().fill);
        let mut g = Vec::with_capacity(48);
        g.extend(cam.matrix(size));
        g.extend(sun);
        g.extend([cam.eye[0], cam.eye[1], cam.eye[2], self.time]);
        g.extend([to_light[0], to_light[1], to_light[2], f32::from(u8::from(pal().light))]);
        g.extend([a[0], a[1], a[2], load * self.focus[0]]);
        g.extend([0.0, smooth((self.time - 1.2) / 0.8) * (0.6 + load), 0.0, 0.0]);
        g
    }

    fn boxes(&self, live: &Live) -> Vec<f32> {
        let light = pal().light;
        let mut out = Parts { data: Vec::with_capacity(4096), drop: 0.0 };
        let tone = |dark: V3, day: V3| if light { day } else { dark };
        let board = tone([0.012, 0.014, 0.019], [0.62, 0.65, 0.70]);
        let black = tone([0.010, 0.011, 0.013], [0.10, 0.11, 0.13]);
        let steel = tone([0.20, 0.215, 0.24], [0.66, 0.68, 0.71]);
        let dim = tone([0.05, 0.054, 0.062], [0.42, 0.44, 0.47]);
        let gold = [0.75, 0.52, 0.22];
        let accent = linear(pal().fill);
        let lamp = |c: V3, k: f32| scale(c, k * if light { 0.45 } else { 1.0 });
        // Unlit lights are dark glass at night and pale by day.
        let lens = |c: V3, lit: f32| if light { add(scale(dim, 1.0 - lit), scale(c, lit)) } else { dim };
        // Parts land one after another when the app opens.
        let fall = |out: &mut Parts, start: f32| {
            let t = 1.0 - ((self.time - start) / 0.75).clamp(0.0, 1.0);
            out.drop = t * t * t * 3.2;
        };

        fall(&mut out, -0.6);
        out.drop = -out.drop;
        out.put([0.0, -0.09, 0.0], [4.1, 0.09, 2.65], 0.08, 2.0, board, 0.0, [0.0; 3], 0.42);
        for (x, z) in [(-3.85, -2.4), (3.85, -2.4), (-3.85, 2.4), (3.85, 2.4)] {
            out.put([x, 0.01, z], [0.11, 0.02, 0.11], 0.02, 0.0, gold, 1.0, [0.0; 3], 0.3);
        }

        fall(&mut out, 0.1);
        // Cooling fins behind the processor, ports in the corner, and slots at the front.
        for i in 0..15 {
            let x = -2.05 + i as f32 * 0.205;
            out.put([x, 0.3, -2.2], [0.07, 0.3, 0.27], 0.025, 0.0, dim, 1.0, [0.0; 3], 0.34);
        }
        out.put([-0.6, 0.06, -2.2], [1.6, 0.06, 0.3], 0.03, 0.0, dim, 1.0, [0.0; 3], 0.4);
        out.put([-3.15, 0.36, -2.12], [0.62, 0.36, 0.4], 0.06, 0.0, dim, 1.0, [0.0; 3], 0.3);
        out.put([-3.15, 0.73, -2.12], [0.4, 0.012, 0.025], 0.01, 0.0, black, 0.0, lamp(accent, 1.3), 0.4);
        for z in [1.72, 2.2] {
            out.put([-1.35, 0.1, z], [2.1, 0.1, 0.085], 0.03, 0.0, black, 0.0, [0.0; 3], 0.35);
            out.put([-1.35, 0.203, z], [2.02, 0.004, 0.02], 0.002, 0.0, gold, 1.0, [0.0; 3], 0.3);
        }
        out.put([2.4, 0.13, 1.95], [0.62, 0.13, 0.48], 0.05, 0.0, dim, 1.0, [0.0; 3], 0.28);
        out.put([2.4, 0.262, 2.2], [0.5, 0.008, 0.018], 0.006, 0.0, black, 0.0, lamp(accent, 1.3), 0.4);
        // Power stages and capacitors around the processor.
        for i in 0..9 {
            let x = -1.8 + i as f32 * 0.3;
            out.put([x, 0.07, -1.78], [0.1, 0.07, 0.09], 0.02, 0.0, black, 0.0, [0.0; 3], 0.4);
        }
        for i in 0..7 {
            out.put([-2.28, 0.13, -1.0 + i as f32 * 0.3], [0.075, 0.13, 0.075], 0.07, 0.0, steel, 1.0, [0.0; 3], 0.25);
        }
        for (x, z) in [(1.2, 1.55), (1.42, 1.55), (1.2, 1.95), (1.42, 1.95), (3.4, 1.7), (3.4, 2.0), (3.6, 1.7), (3.6, 2.0), (1.2, 2.3), (1.42, 2.3)] {
            out.put([x, 0.04, z], [0.065, 0.04, 0.045], 0.012, 0.0, black, 0.0, [0.0; 3], 0.35);
        }

        // Processor.
        fall(&mut out, 0.35);
        let [x, _, z] = CPU;
        out.put([x, 0.06, z], [1.45, 0.06, 1.45], 0.045, 0.0, steel, 1.0, [0.0; 3], 0.32);
        out.put([x, 0.13, z], [1.29, 0.05, 1.29], 0.03, 0.0, black, 0.0, [0.0; 3], 0.25);
        out.put([x, 0.2, z], [1.17, 0.045, 1.17], 0.03, 0.0, dim, 1.0, scale(accent, 0.05 * self.focus[0]), 0.22);
        let n = self.cores.len();
        let grow = smooth((self.time - 0.9) / 0.9);
        for (i, load) in self.cores.iter().enumerate() {
            let (c, h) = core_box(i, n, load * grow);
            // Busy cores turn whiter, like hot metal.
            let hot = add(scale(accent, 0.5 + 1.25 * load), [0.16 * load * load; 3]);
            out.put(c, h, (h[0] * 0.28).min(0.05), 1.0, scale(accent, 0.25), 0.3, lamp(hot, self.focus[0]), 0.2);
        }

        // Memory: each stick has ten lights on top.
        for (s, x) in DIMMS.into_iter().enumerate() {
            fall(&mut out, 0.55 + s as f32 * 0.09);
            out.put([x, 0.07, -0.35], [0.12, 0.07, 1.8], 0.03, 0.0, black, 0.0, [0.0; 3], 0.4);
            out.put([x, 0.5, -0.35], [0.03, 0.42, 1.68], 0.015, 0.0, board, 0.0, [0.0; 3], 0.4);
            out.put([x, 0.52, -0.35], [0.085, 0.34, 1.64], 0.03, 0.0, dim, 1.0, [0.0; 3], 0.27);
            for i in 0..10 {
                let lit = (self.memory * 10.0 - i as f32).clamp(0.0, 1.0);
                let glow = lamp(accent, (0.02 + 1.05 * lit) * self.focus[1]);
                out.put([x, 0.92, 1.12 - i as f32 * 0.327], [0.065, 0.055, 0.148], 0.03, 0.0, lens(accent, lit), 0.0, glow, 0.3);
            }
        }

        // Drive: a strip of lights along the stick.
        fall(&mut out, 0.7);
        out.put([-3.2, 0.1, -0.1], [0.46, 0.028, 1.22], 0.02, 0.0, board, 0.0, [0.0; 3], 0.35);
        out.put([-3.2, 0.05, -1.36], [0.5, 0.09, 0.1], 0.03, 0.0, black, 0.0, [0.0; 3], 0.4);
        for (z, l) in [(-0.92, 0.2), (-0.3, 0.34), (0.5, 0.34)] {
            out.put([-3.11, 0.165, z], [0.3, 0.045, l], 0.02, 0.0, black, 0.0, [0.0; 3], 0.22);
        }
        out.put([-3.2, 0.12, 1.06], [0.1, 0.04, 0.1], 0.03, 0.0, gold, 1.0, [0.0; 3], 0.3);
        let warn = linear(live.drive_color);
        for i in 0..12 {
            let lit = (self.drive * 12.0 - i as f32).clamp(0.0, 1.0);
            let glow = lamp(warn, (0.02 + 1.05 * lit) * self.focus[2]);
            out.put([-3.55, 0.15, 0.92 - i as f32 * 0.17], [0.045, 0.03, 0.068], 0.015, 0.0, lens(warn, lit), 0.0, glow, 0.3);
        }
        out.data
    }
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn vec2(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

struct Parts {
    data: Vec<f32>,
    drop: f32,
}

impl Parts {
    #[expect(clippy::too_many_arguments, reason = "one line per part reads best as a table")]
    fn put(&mut self, c: V3, half: V3, radius: f32, kind: f32, base: V3, metal: f32, glow: V3, rough: f32) {
        let r = radius.min(half[0]).min(half[1]).min(half[2]);
        self.data.extend([c[0], c[1] + self.drop, c[2], r, half[0], half[1], half[2], kind]);
        self.data.extend([base[0], base[1], base[2], metal, glow[0], glow[1], glow[2], rough]);
    }
}

/// Every rounded box is this one: a corner sign and a normal for each point.
fn rounded_box() -> (Vec<f32>, Vec<u16>) {
    const STEPS: [(f32, f32); 8] = [(-1.0, -1.0), (-1.0, -0.6), (-1.0, -0.28), (-1.0, 0.0), (1.0, 0.0), (1.0, 0.28), (1.0, 0.6), (1.0, 1.0)];
    let (mut v, mut idx) = (Vec::new(), Vec::new());
    for axis in 0..3 {
        for side in [-1.0f32, 1.0] {
            let first = (v.len() / 6) as u16;
            for (su, tu) in STEPS {
                for (sv, tv) in STEPS {
                    let (mut sign, mut dir) = ([side; 3], [side; 3]);
                    (sign[(axis + 1) % 3], dir[(axis + 1) % 3]) = (su, tu);
                    (sign[(axis + 2) % 3], dir[(axis + 2) % 3]) = (sv, tv);
                    v.extend(sign);
                    v.extend(unit(dir));
                }
            }
            for a in 0..7u16 {
                for b in 0..7u16 {
                    let i = first + a * 8 + b;
                    let q = [i, i + 8, i + 9, i, i + 9, i + 1];
                    // Keep the outside of all six faces turning the same way.
                    if side > 0.0 { idx.extend(q) } else { idx.extend(q.iter().rev()) }
                }
            }
        }
    }
    (v, idx)
}

/// Lines on the board, the pads at their ends, and the glow under it, as triangles.
fn traces() -> Vec<f32> {
    let mut out = Vec::new();
    let mut seed = 0.13f32;
    let quad = |out: &mut Vec<f32>, p: [([f32; 2], [f32; 2]); 4], y: f32, seed: f32, kind: f32| {
        for i in [0, 1, 2, 2, 1, 3] {
            let ([x, z], uv) = p[i];
            out.extend([x, y, z, uv[0], uv[1], seed, kind]);
        }
    };
    let mut line = |pts: &[[f32; 2]], w: f32| {
        seed = (seed + 0.618).fract();
        let dir = |a: [f32; 2], b: [f32; 2]| {
            let (x, z) = (b[0] - a[0], b[1] - a[1]);
            let l = x.hypot(z);
            [x / l, z / l]
        };
        // Offset at each point, so that corners stay closed.
        let side: Vec<[f32; 2]> = (0..pts.len()).map(|i| {
            let a = dir(pts[i.max(1) - 1], pts[i.max(1)]);
            let j = i.min(pts.len() - 2);
            let b = dir(pts[j], pts[j + 1]);
            let n = [-(a[1] + b[1]), a[0] + b[0]];
            let k = 2.0 * w / (n[0] * n[0] + n[1] * n[1]);
            [n[0] * k, n[1] * k]
        }).collect();
        let mut s = 0.0;
        for i in 0..pts.len() - 1 {
            let (a, b, na, nb) = (pts[i], pts[i + 1], side[i], side[i + 1]);
            let e = s + (b[0] - a[0]).hypot(b[1] - a[1]);
            quad(&mut out, [
                ([a[0] - na[0], a[1] - na[1]], [-1.0, s]),
                ([a[0] + na[0], a[1] + na[1]], [1.0, s]),
                ([b[0] - nb[0], b[1] - nb[1]], [-1.0, e]),
                ([b[0] + nb[0], b[1] + nb[1]], [1.0, e]),
            ], 0.006, seed, 0.0);
            s = e;
        }
        let ([x, z], r) = (pts[pts.len() - 1], w * 2.6);
        quad(&mut out, [([x - r, z - r], [-1.0, -1.0]), ([x + r, z - r], [1.0, -1.0]), ([x - r, z + r], [-1.0, 1.0]), ([x + r, z + r], [1.0, 1.0])], 0.008, 0.0, 1.0);
    };
    // Processor to memory, drive, chipset, slots and power.
    for i in 0..18 {
        let z = -1.35 + i as f32 * 0.145;
        let to = z * 1.22 - 0.22;
        let bend = (to - z).abs();
        line(&[[0.8, z], [1.0, z], [1.0 + bend, to], [1.55, to]], 0.014);
    }
    for i in 0..6 {
        let z = -0.55 + i as f32 * 0.14;
        line(&[[-2.0, z], [-2.42 - i as f32 * 0.03, z], [-2.5 - i as f32 * 0.03, z - 0.08], [-2.68, z - 0.08]], 0.014);
    }
    for i in 0..7 {
        let o = i as f32 * 0.09;
        line(&[[0.2 - o, 1.3], [0.2 - o, 1.42 + o * 0.6], [0.32 - o, 1.54 + o * 0.6], [1.0, 1.54 + o * 0.6 ], [1.0 + 0.1, 1.64 + o * 0.6], [1.72, 1.64 + o * 0.6]], 0.013);
    }
    for i in 0..10 {
        let x = -1.75 + i as f32 * 0.11;
        line(&[[x, 1.3], [x, 1.46 + (i % 3) as f32 * 0.05], [x - 0.1, 1.56 + (i % 3) as f32 * 0.05], [x - 0.1, 1.64]], 0.013);
    }
    for i in 0..12 {
        let x = -1.7 + i as f32 * 0.2;
        line(&[[x, -1.4], [x, -1.66]], 0.024);
    }
    for i in 0..6 {
        let o = i as f32 * 0.1;
        line(&[[-2.68, 0.45 + o], [-2.5, 0.45 + o], [-2.42 + o * 0.2, 0.53 + o], [-2.42 + o * 0.2, 1.05 + o * 0.4], [-3.0, 1.35 + o * 0.6], [-3.7, 1.35 + o * 0.6]], 0.013);
    }
    for i in 0..5 {
        let o = i as f32 * 0.1;
        line(&[[3.05, 1.9 + o * 0.7], [3.2, 1.9 + o * 0.7], [3.3 + o, 1.55 + o], [3.3 + o, 1.35]], 0.013);
    }
    quad(&mut out, [([-5.8, -4.2], [-1.0, -1.0]), ([5.8, -4.2], [1.0, -1.0]), ([-5.8, 4.2], [-1.0, 1.0]), ([5.8, 4.2], [1.0, 1.0])], -0.9, 0.0, 2.0);
    out
}

/// One picture to draw.
struct Frame {
    globals: Vec<f32>,
    boxes: Vec<f32>,
    traces: Arc<Vec<f32>>,
    size: [u32; 2],
}

fn bytes(f: &[f32]) -> Vec<u8> {
    f.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

/// Everything on the graphics card. Made when the dashboard is first drawn.
struct Gpu {
    globals: wgpu::Buffer,
    mesh: wgpu::Buffer,
    index: wgpu::Buffer,
    indices: u32,
    boxes: wgpu::Buffer,
    flat: wgpu::Buffer,
    flats: u32,
    shadow: wgpu::TextureView,
    shadow_pipe: wgpu::RenderPipeline,
    box_pipe: wgpu::RenderPipeline,
    flat_pipe: wgpu::RenderPipeline,
    bright: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    last: wgpu::RenderPipeline,
    shadow_bind: wgpu::BindGroup,
    bind: wgpu::BindGroup,
    post_layout: wgpu::BindGroupLayout,
    linear: wgpu::Sampler,
    target: Option<Target>,
}

struct Target {
    size: [u32; 2],
    light: bool,
    ms: wgpu::TextureView,
    depth: wgpu::TextureView,
    hdr: wgpu::TextureView,
    a: wgpu::TextureView,
    b: wgpu::TextureView,
    bright: wgpu::BindGroup,
    across: wgpu::BindGroup,
    down: wgpu::BindGroup,
    last: wgpu::BindGroup,
}

const MAX_BOXES: u64 = 1024;
const BOX_BYTES: u64 = 64;

fn texture(d: &wgpu::Device, size: [u32; 2], format: wgpu::TextureFormat, samples: u32) -> wgpu::TextureView {
    let sampled = if samples == 1 { wgpu::TextureUsages::TEXTURE_BINDING } else { wgpu::TextureUsages::empty() };
    d.create_texture(&wgpu::TextureDescriptor {
        label: Some("scene"),
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | sampled,
        view_formats: &[],
    }).create_view(&Default::default())
}

impl Gpu {
    fn new(d: &wgpu::Device, traces: &[f32], out: wgpu::TextureFormat) -> Self {
        let buffer = |data: &[u8], usage| d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("scene"), contents: data, usage });
        let (mesh, index) = rounded_box();
        let indices = index.len() as u32;
        let index: Vec<u8> = index.iter().flat_map(|i| i.to_ne_bytes()).collect();
        let empty = |size, usage| d.create_buffer(&wgpu::BufferDescriptor { label: Some("scene"), size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let globals = empty(192, wgpu::BufferUsages::UNIFORM);
        let shadow = texture(d, [SHADOW; 2], DEPTH, 1);
        let main = d.create_shader_module(wgpu::include_wgsl!("scene.wgsl"));
        let post = d.create_shader_module(wgpu::include_wgsl!("scene_post.wgsl"));

        let entry = |binding, ty| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ty, count: None };
        let uniform = wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None };
        let picture = |sample_type| wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false };
        let layout = |entries: &[_]| d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("scene"), entries });
        let shadow_layout = layout(&[entry(0, uniform)]);
        let main_layout = layout(&[
            entry(0, uniform),
            entry(1, picture(wgpu::TextureSampleType::Depth)),
            entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison)),
        ]);
        let film = picture(wgpu::TextureSampleType::Float { filterable: true });
        let post_layout = layout(&[entry(0, film), entry(1, film), entry(2, wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering)), entry(3, uniform)]);

        let compare = d.create_sampler(&wgpu::SamplerDescriptor {
            compare: Some(wgpu::CompareFunction::LessEqual),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let linear = d.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let bound = |layout, entries: &[_]| d.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("scene"), layout, entries });
        let slot = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let shadow_bind = bound(&shadow_layout, &[slot(0, globals.as_entire_binding())]);
        let bind = bound(&main_layout, &[
            slot(0, globals.as_entire_binding()),
            slot(1, wgpu::BindingResource::TextureView(&shadow)),
            slot(2, wgpu::BindingResource::Sampler(&compare)),
        ]);

        const MESH: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];
        const BOX: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4];
        const FLAT: [wgpu::VertexAttribute; 3] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2, 2 => Float32x2];
        let boxes = [
            Some(wgpu::VertexBufferLayout { array_stride: 24, step_mode: wgpu::VertexStepMode::Vertex, attributes: &MESH }),
            Some(wgpu::VertexBufferLayout { array_stride: BOX_BYTES, step_mode: wgpu::VertexStepMode::Instance, attributes: &BOX }),
        ];
        let flats = [Some(wgpu::VertexBufferLayout { array_stride: 28, step_mode: wgpu::VertexStepMode::Vertex, attributes: &FLAT })];

        struct Pipe<'a> {
            layout: &'a wgpu::BindGroupLayout,
            module: &'a wgpu::ShaderModule,
            vs: &'a str,
            fs: Option<&'a str>,
            buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
            format: wgpu::TextureFormat,
            blend: bool,
            /// Whether depth is written, for pipelines that use it.
            depth: Option<bool>,
            samples: u32,
        }
        let pipe = |p: Pipe| {
            let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("scene"), bind_group_layouts: &[Some(p.layout)], immediate_size: 0 });
            let blend = p.blend.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
            let targets = [Some(wgpu::ColorTargetState { format: p.format, blend, write_mask: wgpu::ColorWrites::ALL })];
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("scene"),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: p.module, entry_point: Some(p.vs), compilation_options: Default::default(), buffers: p.buffers },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: p.depth.map(|write| wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: p.samples, ..Default::default() },
                fragment: p.fs.map(|fs| wgpu::FragmentState { module: p.module, entry_point: Some(fs), compilation_options: Default::default(), targets: &targets }),
                multiview_mask: None,
                cache: None,
            })
        };
        let screen = |fs, format, blend| pipe(Pipe { layout: &post_layout, module: &post, vs: "vs_quad", fs: Some(fs), buffers: &[], format, blend, depth: None, samples: 1 });
        Self {
            shadow_pipe: pipe(Pipe { layout: &shadow_layout, module: &main, vs: "vs_shadow", fs: None, buffers: &boxes, format: HDR, blend: false, depth: Some(true), samples: 1 }),
            box_pipe: pipe(Pipe { layout: &main_layout, module: &main, vs: "vs_box", fs: Some("fs_box"), buffers: &boxes, format: HDR, blend: false, depth: Some(true), samples: 4 }),
            flat_pipe: pipe(Pipe { layout: &main_layout, module: &main, vs: "vs_flat", fs: Some("fs_flat"), buffers: &flats, format: HDR, blend: true, depth: Some(false), samples: 4 }),
            bright: screen("fs_bright", HDR, false),
            blur: screen("fs_blur", HDR, false),
            last: screen("fs_final", out, true),
            mesh: buffer(&bytes(&mesh), wgpu::BufferUsages::VERTEX),
            index: buffer(&index, wgpu::BufferUsages::INDEX),
            indices,
            boxes: empty(MAX_BOXES * BOX_BYTES, wgpu::BufferUsages::VERTEX),
            flat: buffer(&bytes(traces), wgpu::BufferUsages::VERTEX),
            flats: (traces.len() / 7) as u32,
            globals,
            shadow,
            shadow_bind,
            bind,
            post_layout,
            linear,
            target: None,
        }
    }

    fn resize(&mut self, d: &wgpu::Device, size: [u32; 2], srgb: bool, light: bool) {
        if self.target.as_ref().is_some_and(|t| t.size == size && t.light == light) {
            return;
        }
        let small = size.map(|s| s.div_ceil(4));
        let (hdr, a, b) = (texture(d, size, HDR, 1), texture(d, small, HDR, 1), texture(d, small, HDR, 1));
        let step = [1.0 / small[0] as f32, 1.0 / small[1] as f32];
        let bind = |one: &wgpu::TextureView, two: &wgpu::TextureView, blur: [f32; 2]| {
            let v = [blur[0], blur[1], f32::from(u8::from(srgb)), if light { 0.0 } else { 0.8 }];
            let u = d.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("scene"), contents: &bytes(&v), usage: wgpu::BufferUsages::UNIFORM });
            d.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("scene"),
                layout: &self.post_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(one) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(two) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear) },
                    wgpu::BindGroupEntry { binding: 3, resource: u.as_entire_binding() },
                ],
            })
        };
        self.target = Some(Target {
            size,
            light,
            ms: texture(d, size, HDR, 4),
            depth: texture(d, size, DEPTH, 4),
            bright: bind(&hdr, &hdr, [0.0; 2]),
            across: bind(&a, &a, [step[0], 0.0]),
            down: bind(&b, &b, [0.0, step[1]]),
            last: bind(&hdr, &a, [0.0; 2]),
            hdr,
            a,
            b,
        });
    }

    fn draw(&self, enc: &mut wgpu::CommandEncoder, count: u32) {
        let Some(t) = &self.target else { return };
        let depth = |view| Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        });
        let color = |view, resolve_target| [Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target,
            depth_slice: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
        })];
        let boxes = |p: &mut wgpu::RenderPass| {
            p.set_vertex_buffer(0, self.mesh.slice(..));
            p.set_vertex_buffer(1, self.boxes.slice(..));
            p.set_index_buffer(self.index.slice(..), wgpu::IndexFormat::Uint16);
            p.draw_indexed(0..self.indices, 0, 0..count);
        };
        {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("shadow"), depth_stencil_attachment: depth(&self.shadow), ..Default::default() });
            p.set_pipeline(&self.shadow_pipe);
            p.set_bind_group(0, &self.shadow_bind, &[]);
            boxes(&mut p);
        }
        {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &color(&t.ms, Some(&t.hdr)),
                depth_stencil_attachment: depth(&t.depth),
                ..Default::default()
            });
            p.set_bind_group(0, &self.bind, &[]);
            p.set_pipeline(&self.box_pipe);
            boxes(&mut p);
            p.set_pipeline(&self.flat_pipe);
            p.set_vertex_buffer(0, self.flat.slice(..));
            p.draw(0..self.flats, 0..1);
        }
        for (pipe, bind, view) in [(&self.bright, &t.bright, &t.a), (&self.blur, &t.across, &t.b), (&self.blur, &t.down, &t.a)] {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some("glow"), color_attachments: &color(view, None), ..Default::default() });
            p.set_pipeline(pipe);
            p.set_bind_group(0, bind, &[]);
            p.draw(0..3, 0..1);
        }
    }
}

/// The format egui draws to, needed when the pipelines are made.
pub struct Format(pub wgpu::TextureFormat);

impl CallbackTrait for Frame {
    fn prepare(&self, d: &wgpu::Device, q: &wgpu::Queue, _: &ScreenDescriptor, enc: &mut wgpu::CommandEncoder, res: &mut CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(&Format(format)) = res.get() else { return Vec::new() };
        if res.get::<Gpu>().is_none() {
            let gpu = Gpu::new(d, &self.traces, format);
            res.insert(gpu);
        }
        if let Some(gpu) = res.get_mut::<Gpu>() {
            // The light theme flag is the fourth value of the light direction.
            gpu.resize(d, self.size, format.is_srgb(), self.globals[39] > 0.5);
            let count = (self.boxes.len() as u64 * 4 / BOX_BYTES).min(MAX_BOXES);
            q.write_buffer(&gpu.globals, 0, &bytes(&self.globals));
            q.write_buffer(&gpu.boxes, 0, &bytes(&self.boxes[..(count * BOX_BYTES / 4) as usize]));
            gpu.draw(enc, count as u32);
        }
        Vec::new()
    }

    fn paint(&self, _: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, res: &CallbackResources) {
        if let Some(gpu) = res.get::<Gpu>()
            && let Some(t) = &gpu.target
        {
            pass.set_pipeline(&gpu.last);
            pass.set_bind_group(0, &t.last, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_finds_the_parts() {
        let mut s = Scene::default();
        let live = Live { threads: &[0.5; 16], memory: 0.5, drive: 0.5, drive_color: Color32::WHITE };
        s.advance(0.0, &live, None, Vec2::ZERO);
        let size = vec2(800.0, 400.0);
        let cam = s.camera(size, Rect::from_min_size(Pos2::ZERO, size));
        // Project a point the way the shader does, then look back through it.
        let look = |p: V3| {
            let m = cam.matrix(size);
            let at = |r: usize| m[r] * p[0] + m[r + 4] * p[1] + m[r + 8] * p[2] + m[r + 12];
            let (x, y, w) = (at(0) / at(3), at(1) / at(3), at(3));
            assert!((0.0..1.0).contains(&(at(2) / w)));
            s.pick(&cam, vec2((x + 1.0) / 2.0 * size.x, (1.0 - y) / 2.0 * size.y))
        };
        for i in [0, 5, 15] {
            let (c, h) = core_box(i, 16, 0.5);
            assert_eq!(look([c[0], c[1] + h[1], c[2]]), Some(Part::Cpu(Some(i))));
        }
        assert_eq!(look([DIMMS[3], 0.95, 0.5]), Some(Part::Memory));
        assert_eq!(look([-3.2, 0.2, 0.3]), Some(Part::Drive));
        assert_eq!(look([3.9, 0.0, 2.5]), None);
    }

    #[test]
    fn any_processor_fits() {
        for n in [1, 2, 6, 16, 24, 64, 128, 256] {
            for i in 0..n {
                let (c, h) = core_box(i, n, 1.0);
                assert!((c[0] - CPU[0]).abs() + h[0] < 1.17 && (c[2] - CPU[2]).abs() + h[2] < 1.17, "{n}");
            }
            let s = Scene { cores: vec![1.0; n], ..Default::default() };
            let live = Live { threads: &[], memory: 0.0, drive: 0.0, drive_color: Color32::WHITE };
            assert!(s.boxes(&live).len() as u64 * 4 <= MAX_BOXES * BOX_BYTES);
        }
    }
}
