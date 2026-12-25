//! What a 3D scene consists of. `d3d11` draws it; nothing here depends on a graphics API.

use super::{governor::Quality, mesh::Mesh};
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4, vec3, vec4};
use std::cell::Ref;

pub const MAX_PACKETS: usize = 8;
const MATERIALS: usize = 16;

/// Indices into the palette below.
pub mod material {
    pub const SHELL: u32 = 0;
    pub const SOFT: u32 = 1;
    pub const GRAPHITE: u32 = 2;
    pub const INLAY: u32 = 3;
    pub const METAL: u32 = 4;
    pub const SCREEN: u32 = 5;
    pub const LED: u32 = 6;
    pub const KEY: u32 = 7;
    pub const CABLE: u32 = 8;
    pub const GLOBE: u32 = 9;
    pub const PLUG: u32 = 10;
    pub const RUBBER: u32 = 11;
    pub const BEAD: u32 = 12;
    pub const LAMP: u32 = 13;
    pub const CONCRETE: u32 = 14;
    pub const TINTED: u32 = 15;
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Material {
    color: Vec4,
    surface: Vec4,
}

type Row = ([f32; 3], [f32; 3], f32, [f32; 4]);

/// Linear color on the light and on the dark theme, roughness, then metal, emission, the kind
/// in the shader and clear coat.
const TABLE: [Row; MATERIALS] = [
    (
        [0.76, 0.745, 0.71],
        [0.36, 0.375, 0.385],
        0.46,
        [0.0, 0.0, 0.0, 0.0],
    ),
    (
        [0.66, 0.645, 0.61],
        [0.29, 0.302, 0.312],
        0.52,
        [0.0, 0.0, 0.0, 0.0],
    ),
    (
        [0.074, 0.078, 0.08],
        [0.062, 0.067, 0.071],
        0.42,
        [0.0, 0.0, 0.0, 0.0],
    ),
    (
        [0.022, 0.024, 0.025],
        [0.012, 0.013, 0.014],
        0.6,
        [0.0, 0.0, 0.0, 0.0],
    ),
    (
        [0.62, 0.61, 0.59],
        [0.5, 0.51, 0.52],
        0.26,
        [1.0, 0.0, 0.0, 0.0],
    ),
    (
        [0.008, 0.009, 0.01],
        [0.006, 0.007, 0.008],
        0.3,
        [0.0, 0.0, 3.0, 0.8],
    ),
    (
        [0.05, 0.05, 0.05],
        [0.05, 0.05, 0.05],
        0.4,
        [0.0, 0.85, 5.0, 0.0],
    ),
    (
        [0.062, 0.065, 0.067],
        [0.05, 0.054, 0.057],
        0.55,
        [0.0, 0.0, 0.0, 0.0],
    ),
    (
        [0.56, 0.55, 0.52],
        [0.24, 0.25, 0.258],
        0.5,
        [0.0, 0.0, 2.0, 0.0],
    ),
    (
        [0.7, 0.69, 0.665],
        [0.115, 0.122, 0.128],
        0.38,
        [0.0, 0.0, 4.0, 0.35],
    ),
    (
        [0.5, 0.51, 0.51],
        [0.42, 0.44, 0.45],
        0.24,
        [0.0, 0.0, 0.0, 0.5],
    ),
    (
        [0.055, 0.056, 0.057],
        [0.04, 0.042, 0.044],
        0.85,
        [0.0, 0.0, 0.0, 0.0],
    ),
    (
        [0.52, 0.51, 0.49],
        [0.27, 0.28, 0.29],
        0.35,
        [0.0, 0.0, 2.0, 0.3],
    ),
    (
        [0.05, 0.05, 0.05],
        [0.05, 0.05, 0.05],
        0.4,
        [0.0, 0.8, 5.0, 0.0],
    ),
    (
        [0.42, 0.41, 0.385],
        [0.15, 0.156, 0.16],
        0.9,
        [0.0, 0.0, 0.0, 0.0],
    ),
    ([0.5, 0.5, 0.5], [0.3, 0.3, 0.3], 0.42, [0.0, 0.0, 1.0, 0.0]),
];

fn palette(dark: f32) -> [Material; MATERIALS] {
    TABLE.map(|(light, night, rough, surface)| Material {
        color: Vec3::from(light).lerp(night.into(), dark).extend(rough),
        surface: surface.into(),
    })
}

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub eye: Vec3,
    pub target: Vec3,
    pub fov: f32,
    pub near: f32,
    pub far: f32,
}

impl Camera {
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        Mat4::perspective_rh(self.fov, aspect, self.near.max(0.5), self.far)
            * Mat4::look_at_rh(self.eye, self.target, Vec3::Y)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LightSpec {
    pub place: Vec3,
    pub color: Vec3,
}

#[derive(Clone, Copy, Debug)]
pub struct GroundSpec {
    pub half: Vec2,
    /// Footprints that darken the table around them: x, z, half width, half depth.
    pub things: [Vec4; 4],
}

pub struct FrameSpec {
    pub camera: Camera,
    pub dark: f32,
    pub lights: [LightSpec; MAX_PACKETS],
    pub ground: GroundSpec,
    pub bars: [f32; 12],
    pub shadow_center: Vec3,
    pub shadow_half: Vec2,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PacketSpec {
    pub at: f32,
    pub strength: f32,
    pub direction: f32,
    pub color: Vec3,
}

#[derive(Clone, Copy, Debug)]
pub struct ObjectSpec {
    pub tint: Vec4,
    pub packets: [PacketSpec; MAX_PACKETS],
}

impl ObjectSpec {
    pub fn tinted(color: Vec3, lit: bool) -> Self {
        Self {
            tint: color.extend(if lit { 1.0 } else { 0.0 }),
            packets: Default::default(),
        }
    }
}

pub struct DrawSpec {
    pub mesh: usize,
    pub model: Mat4,
    pub object: ObjectSpec,
}

pub struct MeshSlot {
    pub mesh: Mesh,
    pub version: u32,
}

impl MeshSlot {
    pub fn new(mesh: Mesh) -> Self {
        Self { mesh, version: 1 }
    }

    pub fn replace(&mut self, mesh: Mesh) {
        self.mesh = mesh;
        self.version += 1;
    }
}

pub trait Scene {
    /// Must be called before the others: it brings the shapes up to date.
    fn meshes(&self) -> Ref<'_, Vec<MeshSlot>>;
    fn frame(&self, aspect: f32, packet_lights: usize) -> FrameSpec;
    fn draws(&self, out: &mut Vec<DrawSpec>);
}

/// Mirrors `Frame` in shaders.hlsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct FrameData {
    view_proj: Mat4,
    shadow_proj: Mat4,
    eye: Vec4,
    shadow: Vec4,
    light_place: [Vec4; MAX_PACKETS],
    light_color: [Vec4; MAX_PACKETS],
    things: [Vec4; 4],
    ground: Vec4,
    bars: [f32; 12],
    screen: Vec4,
    materials: [Material; MATERIALS],
}

/// Mirrors `Object` in shaders.hlsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct ObjectData {
    model: Mat4,
    tint: Vec4,
    packets: [Vec4; MAX_PACKETS],
    packet_color: [Vec4; MAX_PACKETS],
}

const SUN: Vec3 = vec3(-0.42, 1.0, 0.62);

pub fn frame_data(spec: &FrameSpec, aspect: f32, quality: &Quality) -> FrameData {
    let light = Mat4::orthographic_rh(
        -spec.shadow_half.x,
        spec.shadow_half.x,
        -spec.shadow_half.y,
        spec.shadow_half.y,
        1.0,
        20.0,
    ) * Mat4::look_at_rh(
        spec.shadow_center + SUN.normalize() * 10.0,
        spec.shadow_center,
        Vec3::NEG_Z,
    );
    FrameData {
        view_proj: spec.camera.view_proj(aspect),
        shadow_proj: light,
        eye: spec.camera.eye.extend(spec.dark),
        shadow: vec4(
            1.0 / quality.shadow_size as f32,
            quality.shadow_taps as f32,
            // The same softness on the table for every map size.
            quality.shadow_size as f32 / 2048.0 * 11.0,
            quality.packet_lights.min(MAX_PACKETS) as f32,
        ),
        light_place: spec.lights.map(|l| l.place.extend(0.0)),
        light_color: spec.lights.map(|l| l.color.extend(0.0)),
        things: spec.ground.things,
        ground: vec4(
            spec.ground.half.x,
            spec.ground.half.y,
            0.24 + 0.3 * spec.dark,
            0.2 + 0.32 * spec.dark,
        ),
        bars: spec.bars,
        screen: vec4(0.19, 0.72, 0.5, 0.0),
        materials: palette(spec.dark),
    }
}

pub fn object_data(draw: &DrawSpec) -> ObjectData {
    ObjectData {
        model: draw.model,
        tint: draw.object.tint,
        packets: draw
            .object
            .packets
            .map(|p| vec4(p.at, p.strength, p.direction, 0.0)),
        packet_color: draw.object.packets.map(|p| p.color.extend(0.0)),
    }
}
