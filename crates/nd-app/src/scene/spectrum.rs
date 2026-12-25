//! Who shares the air: each Wi-Fi network is a hill as wide as the channels it uses and as tall
//! as its signal. Hills in the same place are neighbours that talk over each other.

use super::{
    governor::Tier,
    mesh::Mesh,
    render::{
        Camera, DrawSpec, FrameSpec, GroundSpec, LightSpec, MAX_PACKETS, MeshSlot, ObjectSpec,
        Scene, material as m,
    },
};
use crate::theme::{ActiveTheme as _, Theme};
use glam::{Mat4, Vec2, Vec3, Vec4, vec2, vec3, vec4};
use gpui::{
    Bounds, Context, Hsla, IntoElement, PathBuilder, Pixels, Render, SpringConfig, SpringState,
    Window, canvas, point, prelude::*, px,
};
use nd_core::{Band, WifiNetwork};
use std::{
    cell::{Ref, RefCell},
    sync::Arc,
    time::Instant,
};

#[cfg(windows)]
use super::d3d11::Painter;

const HALF: f32 = 5.2;
const MOST: usize = 14;
/// Height of a hill at full signal.
const TALLEST: f32 = 2.5;
pub const NAME_WIDTH: f32 = 118.0;
/// Room below and above the flat drawing for the numbers and the names.
const FLAT_FOOT: f32 = 30.0;
const FLAT_HEAD: f32 = 34.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Hill {
    /// Middle and half width, both on a scale from 0 to 1 across the band.
    pub at: f32,
    pub reach: f32,
    pub signal: f32,
    pub own: bool,
    pub name: String,
}

/// First and last channel shown, and the ones with a label.
pub fn axis(band: Band) -> (f32, f32, &'static [u32]) {
    match band {
        Band::Ghz2 => (-2.0, 16.0, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13]),
        Band::Ghz5 => (27.0, 182.0, &[36, 52, 100, 116, 132, 149, 165]),
        Band::Ghz6 => (-6.0, 240.0, &[1, 33, 65, 97, 129, 161, 193, 225]),
    }
}

pub fn channel_place(band: Band, channel: f32) -> f32 {
    let (from, to, _) = axis(band);
    (channel - from) / (to - from)
}

/// The hills of one band, strongest first, so the small ones stand in front.
pub fn hills(networks: &[WifiNetwork], band: Band) -> Vec<Hill> {
    let (from, to, _) = axis(band);
    let mut hills: Vec<Hill> = networks
        .iter()
        .filter(|n| n.band == band)
        .map(|n| {
            // 20 MHz on the old band, 80 MHz on the others, where the block starts at a
            // multiple of 16 channels.
            let (middle, reach) = match band {
                Band::Ghz2 => (n.channel as f32, 2.2),
                Band::Ghz5 => {
                    let first = if n.channel >= 149 { 149 } else { 36 };
                    let block = (n.channel.saturating_sub(first)) / 16;
                    ((first + block * 16) as f32 + 6.0, 8.0)
                }
                Band::Ghz6 => (((n.channel.saturating_sub(1)) / 16 * 16) as f32 + 7.0, 8.0),
            };
            Hill {
                at: (middle - from) / (to - from),
                reach: reach / (to - from),
                signal: f32::from(n.signal_pct) / 100.0,
                own: n.own,
                name: n.ssid.clone(),
            }
        })
        .collect();
    hills.sort_by(|a, b| b.signal.total_cmp(&a.signal));
    hills.truncate(MOST);
    hills
}

/// Height at `x` from -1 to 1: steep sides, a round top.
fn profile(x: f32) -> f32 {
    (1.0 - x.abs().powf(3.4)).max(0.0).powf(0.62)
}

fn hill_mesh(half: f32, height: f32, depth: f32) -> Mesh {
    const STEPS: usize = 56;
    const BEVEL: f32 = 0.022;
    let curve: Vec<Vec2> = (0..=STEPS)
        .map(|i| {
            // Denser near the feet, where the side is steep.
            let x = -(std::f32::consts::PI * i as f32 / STEPS as f32).cos();
            vec2(x * half, profile(x) * height)
        })
        .collect();
    let normals: Vec<Vec2> = (0..=STEPS)
        .map(|i| {
            let d = curve[(i + 1).min(STEPS)] - curve[i.saturating_sub(1)];
            vec2(-d.y, d.x).normalize_or(Vec2::Y)
        })
        .collect();
    let mut mesh = Mesh::default();
    let mut push = |p: Vec3, n: Vec3| {
        mesh.vertices.push(super::mesh::Vertex {
            pos: p.into(),
            nrm: n.normalize().into(),
            uv: [0.0; 2],
            material: m::TINTED,
        });
    };
    let half_depth = depth / 2.0;
    // From front to back: rim, edge, edge, rim.
    for (z, inset, nz) in [
        (half_depth, BEVEL, 1.0),
        (half_depth - BEVEL * 0.3, BEVEL * 0.3, 0.7),
        (half_depth - BEVEL, 0.0, 0.0),
        (-half_depth + BEVEL, 0.0, 0.0),
        (-half_depth, BEVEL, -1.0),
    ] {
        for (p, n) in curve.iter().zip(&normals) {
            let p = *p - *n * inset;
            let flat = 1.0 - f32::abs(nz);
            push(vec3(p.x, p.y.max(0.0), z), vec3(n.x * flat, n.y * flat, nz));
        }
    }
    // The faces reach down to the table.
    for (z, nz) in [(half_depth, 1.0), (-half_depth, -1.0)] {
        for (p, n) in curve.iter().zip(&normals) {
            let p = *p - *n * BEVEL;
            push(vec3(p.x, p.y.max(0.0), z), vec3(0.0, 0.0, nz));
        }
        for (p, n) in curve.iter().zip(&normals) {
            push(vec3(p.x - n.x * BEVEL, 0.0, z), vec3(0.0, 0.0, nz));
        }
    }
    let n = STEPS as u32 + 1;
    for ring in 0..4 {
        for i in 0..n - 1 {
            let (a, b) = (ring * n + i, ring * n + i + 1);
            mesh.indices.extend([a, b, a + n, b, b + n, a + n]);
        }
    }
    for (face, front) in [(5, true), (7, false)] {
        for i in 0..n - 1 {
            let (top, next) = (face * n + i, face * n + i + 1);
            let (low, low_next) = (top + n, next + n);
            if front {
                mesh.indices
                    .extend([top, low, low_next, top, low_next, next]);
            } else {
                mesh.indices
                    .extend([top, low_next, low, top, next, low_next]);
            }
        }
    }
    mesh
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    hills: Vec<Hill>,
    grown: f32,
    dark: f32,
    accent: Vec3,
}

#[derive(Default)]
pub struct SpectrumScene {
    state: RefCell<State>,
    meshes: RefCell<Vec<MeshSlot>>,
    built: RefCell<Vec<Hill>>,
}

fn camera(aspect: f32) -> Camera {
    let fov = 0.36_f32;
    let half_tan = (fov / 2.0).tan();
    let distance = ((HALF + 0.35) / (half_tan * aspect)).max(1.72 / half_tan);
    let target = vec3(0.0, 1.16, 0.0);
    let pitch = 0.27_f32;
    let eye = target + distance * vec3(0.0, pitch.sin(), pitch.cos());
    Camera {
        eye,
        target,
        fov,
        near: distance - 7.0,
        far: distance + 8.0,
    }
}

fn row(index: usize, count: usize) -> f32 {
    let step = (2.6 / count.max(1) as f32).min(0.42);
    (index as f32 - (count.max(1) - 1) as f32 / 2.0) * step
}

fn project(aspect: f32, point: Vec3) -> (f32, f32) {
    let clip = camera(aspect).view_proj(aspect) * vec4(point.x, point.y, point.z, 1.0);
    ((clip.x / clip.w + 1.0) / 2.0, (1.0 - clip.y / clip.w) / 2.0)
}

impl Scene for SpectrumScene {
    fn meshes(&self) -> Ref<'_, Vec<MeshSlot>> {
        let state = self.state.borrow();
        let mut built = self.built.borrow_mut();
        if *built != state.hills {
            let mut meshes = self.meshes.borrow_mut();
            for (index, hill) in state.hills.iter().enumerate() {
                let mesh = hill_mesh(hill.reach * HALF * 2.0, hill.signal * TALLEST, 0.2);
                match meshes.get_mut(index) {
                    Some(slot) => slot.replace(mesh),
                    None => meshes.push(MeshSlot::new(mesh)),
                }
            }
            built.clone_from(&state.hills);
        }
        self.meshes.borrow()
    }

    fn frame(&self, aspect: f32, _: usize) -> FrameSpec {
        let state = self.state.borrow();
        FrameSpec {
            camera: camera(aspect),
            dark: state.dark,
            lights: [LightSpec::default(); MAX_PACKETS],
            ground: GroundSpec {
                half: vec2(6.8, 2.9),
                things: [Vec4::ZERO; 4],
            },
            bars: [0.0; 12],
            shadow_center: vec3(0.0, 1.0, 0.0),
            shadow_half: vec2(5.6, 3.1),
        }
    }

    fn draws(&self, out: &mut Vec<DrawSpec>) {
        let state = self.state.borrow();
        let count = state.hills.len();
        for (index, hill) in state.hills.iter().enumerate() {
            let place = vec3((hill.at * 2.0 - 1.0) * HALF, 0.0, row(index, count));
            let color = if hill.own {
                state.accent
            } else {
                // Farther rows fade a little, which tells them apart without more colors.
                let shade = 0.34 - 0.13 * index as f32 / count as f32;
                Vec3::splat(shade + 0.24 * (1.0 - state.dark)) * vec3(0.96, 1.0, 1.02)
            };
            let mut object = ObjectSpec::tinted(color, false);
            object.tint.w = 0.0;
            out.push(DrawSpec {
                mesh: index,
                model: Mat4::from_translation(place)
                    * Mat4::from_scale(vec3(1.0, state.grown.max(0.01), 1.0)),
                object,
            });
        }
    }
}

pub struct Spectrum {
    #[cfg(windows)]
    painter: Arc<Painter<SpectrumScene>>,
    band: Band,
    state: State,
    tier: Tier,
    spring: SpringState,
    last: Option<Instant>,
    scheduled: bool,
}

const GROW: SpringConfig = SpringConfig {
    stiffness: 120.0,
    damping: 20.0,
    mass: 1.0,
};

impl Spectrum {
    pub fn new(tier: Tier) -> Self {
        Self {
            #[cfg(windows)]
            #[allow(clippy::arc_with_non_send_sync)]
            painter: Arc::new(Painter::new(SpectrumScene::default(), tier.quality())),
            band: Band::Ghz2,
            state: State::default(),
            tier,
            spring: SpringState {
                position: 0.0,
                velocity: 0.0,
            },
            last: None,
            scheduled: false,
        }
    }

    fn is_flat(&self) -> bool {
        #[cfg(windows)]
        let failed = self.painter.failed();
        #[cfg(not(windows))]
        let failed = true;
        failed || self.tier == Tier::Flat
    }

    pub fn show(
        &mut self,
        band: Band,
        networks: &[WifiNetwork],
        tier: Tier,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hills = hills(networks, band);
        if self.tier != tier {
            self.tier = tier;
            #[cfg(windows)]
            self.painter.set_quality(tier.quality());
            cx.notify();
        }
        if band != self.band || (self.state.hills.is_empty() && !hills.is_empty()) {
            self.spring = SpringState {
                position: 0.0,
                velocity: 0.0,
            };
        }
        if cx.reduce_motion() {
            self.spring = SpringState {
                position: 1.0,
                velocity: 0.0,
            };
        }
        self.band = band;
        self.state.hills = hills;
        self.apply(window, cx);
        if !self.scheduled {
            self.scheduled = true;
            self.last = None;
            cx.on_next_frame(window, Self::frame);
        }
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        self.state.dark = if theme.dark { 1.0 } else { 0.0 };
        self.state.accent = theme.scene_colors()[0];
        self.state.grown = self.spring.position;
        if self.is_flat() {
            cx.notify();
            return;
        }
        #[cfg(windows)]
        {
            let mut state = self.painter.scene.state.borrow_mut();
            if *state != self.state {
                state.clone_from(&self.state);
                drop(state);
                self.painter.invalidate();
                window.request_present();
                cx.notify();
            }
        }
        #[cfg(not(windows))]
        let _ = window;
    }

    fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduled = false;
        let now = Instant::now();
        let dt = self
            .last
            .map_or(0.008, |last| (now - last).as_secs_f32())
            .min(0.1);
        self.last = Some(now);
        if GROW.is_settled(self.spring, 1.0, 0.002) {
            self.spring = SpringState {
                position: 1.0,
                velocity: 0.0,
            };
            self.apply(window, cx);
            return;
        }
        self.spring = GROW.step(self.spring, 1.0, dt);
        self.apply(window, cx);
        self.scheduled = true;
        cx.on_next_frame(window, Self::frame);
    }

    pub fn release(&self) {
        #[cfg(windows)]
        self.painter.release();
    }

    /// Where the number of a channel goes: on the table, in front of all the hills.
    pub fn channel_spot(&self, channel: u32, width: f32, height: f32) -> (f32, f32) {
        let at = channel_place(self.band, channel as f32);
        if self.is_flat() {
            return ((0.02 + at * 0.96) * width, height - FLAT_FOOT + 4.0);
        }
        let count = self.state.hills.len();
        let front = row(count.max(1) - 1, count) + 0.24;
        let (x, y) = project(width / height, vec3((at * 2.0 - 1.0) * HALF, 0.0, front));
        (x * width, y * height)
    }

    /// Names above the hills, own network first; one that would cover another is left out.
    pub fn names(&self, width: f32, height: f32) -> Vec<(&Hill, f32, f32)> {
        let count = self.state.hills.len();
        let mut order: Vec<usize> = (0..count)
            .filter(|i| !self.state.hills[*i].name.is_empty())
            .collect();
        order.sort_by_key(|i| !self.state.hills[*i].own);
        let mut placed: Vec<(&Hill, f32, f32)> = Vec::new();
        for index in order {
            let hill = &self.state.hills[index];
            let (x, y) = if self.is_flat() {
                let top = height - FLAT_FOOT - (height - FLAT_FOOT - FLAT_HEAD) * hill.signal;
                ((0.02 + hill.at * 0.96) * width, top)
            } else {
                let top = vec3(
                    (hill.at * 2.0 - 1.0) * HALF,
                    hill.signal * TALLEST,
                    row(index, count),
                );
                let (x, y) = project(width / height, top);
                (x * width, y * height)
            };
            if placed
                .iter()
                .all(|(_, px, py)| (px - x).abs() > NAME_WIDTH || (py - y).abs() > 21.0)
            {
                placed.push((hill, x, y));
            }
        }
        placed
    }
}

fn paint_flat(state: &State, theme: &Theme, bounds: Bounds<Pixels>, window: &mut Window) {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let base = h - FLAT_FOOT;
    let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
    for share in [0.25, 0.5, 0.75, 1.0] {
        let line = Bounds::new(
            at(0.0, base - (base - FLAT_HEAD) * share),
            gpui::size(px(w), px(1.)),
        );
        window.paint_quad(gpui::fill(line, theme.line));
    }
    for hill in &state.hills {
        let color: Hsla = if hill.own { theme.series[1] } else { theme.dim };
        let (middle, half) = (w * (0.02 + hill.at * 0.96), w * 0.96 * hill.reach);
        let height = (base - FLAT_HEAD) * hill.signal * state.grown;
        let points: Vec<_> = (0..=48)
            .map(|i| {
                let x = -(std::f32::consts::PI * i as f32 / 48.0).cos();
                at(middle + x * half, base - profile(x) * height)
            })
            .collect();
        let mut fill = PathBuilder::fill();
        fill.add_polygon(&points, true);
        if let Ok(path) = fill.build() {
            window.paint_path(path, color.opacity(if hill.own { 0.3 } else { 0.12 }));
        }
        let mut stroke = PathBuilder::stroke(px(if hill.own { 2.5 } else { 1.5 }));
        stroke.add_polygon(&points, false);
        if let Ok(path) = stroke.build() {
            window.paint_path(path, color.opacity(if hill.own { 1.0 } else { 0.7 }));
        }
    }
    window.paint_quad(gpui::fill(
        Bounds::new(at(0.0, base), gpui::size(px(w), px(1.))),
        theme.dim.opacity(0.6),
    ));
}

impl Render for Spectrum {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_flat() {
            let (state, theme) = (self.state.clone(), cx.theme());
            return canvas(
                |_, _, _| {},
                move |area, _, window, _| paint_flat(&state, &theme, area, window),
            )
            .size_full()
            .into_any_element();
        }
        #[cfg(windows)]
        return gpui::surface(gpui::D3d11Surface::new(self.painter.clone()))
            .size_full()
            .into_any_element();
        #[cfg(not(windows))]
        div().into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::super::mesh::tests::check_winding;
    use super::*;

    fn network(band: Band, channel: u32, signal_pct: u8, own: bool) -> WifiNetwork {
        WifiNetwork {
            ssid: String::new(),
            bssid: String::new(),
            signal_pct,
            rssi_dbm: None,
            band,
            channel,
            own,
        }
    }

    #[test]
    fn hills_face_outwards() {
        check_winding(&hill_mesh(0.8, 1.6, 0.2));
        check_winding(&hill_mesh(0.4, 0.3, 0.2));
    }

    #[test]
    fn small_hills_stand_in_front_of_tall_ones() {
        let all = [
            network(Band::Ghz2, 1, 20, false),
            network(Band::Ghz2, 6, 90, true),
            network(Band::Ghz5, 36, 50, false),
        ];
        let hills = hills(&all, Band::Ghz2);
        assert_eq!(hills.len(), 2);
        assert!(hills[0].own && row(0, 2) < row(1, 2));
    }

    #[test]
    fn every_channel_is_on_the_axis() {
        for (band, channels) in [
            (Band::Ghz2, vec![1, 6, 13]),
            (Band::Ghz5, vec![36, 64, 100, 144, 149, 165]),
            (Band::Ghz6, vec![1, 117, 233]),
        ] {
            for channel in channels {
                let hill = &hills(&[network(band, channel, 50, false)], band)[0];
                assert!(
                    hill.at - hill.reach >= -0.001 && hill.at + hill.reach <= 1.001,
                    "{band:?} {channel}"
                );
            }
        }
    }
}
