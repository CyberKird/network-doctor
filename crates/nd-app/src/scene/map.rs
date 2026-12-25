//! The connection as four things on a table and the cable between them.
//!
//! Each real probe sends one packet of light down the cable. Where the line is broken the plug
//! is out of its socket and the packet stops there.

use super::{
    mesh::{Mesh, block, curve, cylinder, lathe, sphere, tube},
    render::{
        Camera, DrawSpec, FrameSpec, GroundSpec, LightSpec, MAX_PACKETS, MeshSlot, ObjectSpec,
        PacketSpec, Scene, material as m,
    },
};
use glam::{EulerRot, Mat4, Quat, Vec3, vec2, vec3, vec4};
use std::{
    cell::{Cell, RefCell},
    f32::consts::PI,
};

const INTERNET: usize = 3;
/// Where each thing stands, left to right.
pub const PLACES: [f32; 4] = [-4.35, -1.55, 1.35, 4.25];
const GLOBE: usize = 4;
const LINKS: usize = 5;
const CABLE_RADIUS: f32 = 0.034;
const BARS: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Health {
    #[default]
    Unknown,
    Good,
    Poor,
    Bad,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkKind {
    #[default]
    Cable,
    Wireless,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Packet {
    /// 0 to 3 along the whole way: 1.5 is halfway between the router and the provider.
    pub at: f32,
    pub strength: f32,
    pub health: Health,
    /// 1 on the way out, -1 on the way back.
    pub direction: f32,
}

/// Everything the picture depends on. Same values, same picture.
#[derive(Clone, Debug, PartialEq)]
pub struct MapState {
    pub dark: f32,
    pub health: [Health; 4],
    pub first_link: LinkKind,
    /// 0 is plugged in, 1 is lying on the table.
    pub unplugged: [f32; 3],
    pub packets: Vec<Packet>,
    /// Recent latencies on the screen of the computer, 0 to 1. Negative is a lost packet.
    pub bars: [f32; BARS],
    pub globe_turn: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub accent: Vec3,
    pub warn: Vec3,
    pub bad: Vec3,
}

impl Default for MapState {
    fn default() -> Self {
        Self {
            dark: 1.0,
            health: [Health::Unknown; 4],
            first_link: LinkKind::Cable,
            unplugged: [0.0; 3],
            packets: Vec::new(),
            bars: [0.0; BARS],
            globe_turn: 3.35,
            yaw: 0.0,
            pitch: 0.0,
            accent: vec3(0.19, 0.64, 0.45),
            warn: vec3(0.86, 0.55, 0.12),
            bad: vec3(0.82, 0.16, 0.12),
        }
    }
}

impl MapState {
    pub fn color(&self, health: Health) -> Vec3 {
        match health {
            Health::Unknown => vec3(0.42, 0.44, 0.44),
            Health::Good => self.accent,
            Health::Poor => self.warn,
            Health::Bad => self.bad,
        }
    }
}

fn at(x: f32, y: f32, z: f32) -> Mat4 {
    Mat4::from_translation(vec3(x, y, z))
}

fn turned(x: f32, y: f32, z: f32, rx: f32, ry: f32, rz: f32) -> Mat4 {
    Mat4::from_rotation_translation(Quat::from_euler(EulerRot::YXZ, ry, rx, rz), vec3(x, y, z))
}

/// One part of a thing, kept apart so tests can look for faces that would flicker.
type Part = (Mesh, Mat4, u32);

const LID: f32 = -0.33;

fn computer() -> Vec<Part> {
    let mut parts = vec![
        (
            block(vec3(1.78, 0.075, 1.2), 0.1, 0.026, 0.0),
            at(0.0, 0.028, 0.0),
            m::SHELL,
        ),
        // The well the keys sit in, a hair above the deck.
        (
            block(vec3(1.5, 0.008, 0.5), 0.03, 0.003, 0.0),
            at(0.0, 0.0985, -0.17),
            m::INLAY,
        ),
        (
            block(vec3(0.54, 0.008, 0.33), 0.03, 0.003, 0.0),
            at(0.0, 0.0985, 0.35),
            m::SOFT,
        ),
        (
            block(vec3(1.3, 0.05, 0.05), 0.02, 0.018, 0.0),
            at(0.0, 0.082, -0.588),
            m::GRAPHITE,
        ),
    ];
    for x in [-0.74, 0.74] {
        for z in [-0.48, 0.48] {
            parts.push((cylinder(0.05, 0.034, 0.008, 16), at(x, 0.0, z), m::RUBBER));
        }
    }
    let key = |w: f32| block(vec3(w, 0.022, 0.078), 0.014, 0.007, 0.06);
    for row in 0..5 {
        let z = -0.375 + row as f32 * 0.1;
        let y = 0.1035;
        if row == 4 {
            for (x, w) in [
                (-0.65, 0.14),
                (-0.48, 0.14),
                (0.0, 0.76),
                (0.48, 0.14),
                (0.65, 0.14),
            ] {
                parts.push((key(w), at(x, y, z), m::KEY));
            }
        } else {
            for col in 0..14 {
                parts.push((key(0.084), at(-0.67 + col as f32 * 0.103, y, z), m::KEY));
            }
        }
    }
    let lid = turned(0.0, 0.115, -0.6, LID, 0.0, 0.0);
    parts.push((
        block(vec3(1.78, 1.14, 0.05), 0.02, 0.018, 0.0),
        lid,
        m::SHELL,
    ));
    let face = lid
        * Mat4::from_rotation_translation(Quat::from_rotation_x(PI / 2.0), vec3(0.0, 0.585, 0.022));
    parts.push((
        block(vec3(1.68, 0.012, 1.02), 0.04, 0.004, 0.0),
        face,
        m::GRAPHITE,
    ));
    parts.push((
        block(vec3(1.6, 0.012, 0.93), 0.025, 0.003, 0.0),
        face * at(0.0, 0.004, 0.0),
        m::SCREEN,
    ));
    // The network port, on the right.
    parts.push((
        block(vec3(0.02, 0.05, 0.13), 0.0, 0.004, 0.0),
        at(0.884, 0.04, -0.18),
        m::INLAY,
    ));
    parts
}

fn router() -> Vec<Part> {
    let mut parts = vec![
        (
            block(vec3(1.62, 0.15, 1.02), 0.2, 0.045, 0.05),
            at(0.0, 0.05, 0.0),
            m::GRAPHITE,
        ),
        // The upper shell floats over a shadow gap.
        (
            block(vec3(1.4, 0.05, 0.86), 0.14, 0.01, 0.0),
            at(0.0, 0.185, 0.0),
            m::INLAY,
        ),
        (
            block(vec3(1.6, 0.085, 1.0), 0.2, 0.04, 0.02),
            at(0.0, 0.222, 0.0),
            m::SHELL,
        ),
        (
            block(vec3(0.02, 0.09, 0.17), 0.0, 0.004, 0.0),
            at(-0.796, 0.075, 0.0),
            m::INLAY,
        ),
        (
            block(vec3(0.02, 0.09, 0.17), 0.0, 0.004, 0.0),
            at(0.796, 0.075, 0.0),
            m::INLAY,
        ),
    ];
    for x in [-0.6, 0.6] {
        for z in [-0.34, 0.34] {
            parts.push((cylinder(0.07, 0.056, 0.01, 16), at(x, 0.0, z), m::RUBBER));
        }
    }
    for i in 0..13 {
        let x = -0.42 + i as f32 * 0.07;
        parts.push((
            block(vec3(0.026, 0.01, 0.44), 0.012, 0.003, 0.0),
            at(x, 0.302, -0.1),
            m::INLAY,
        ));
    }
    for i in 0..4 {
        let place = turned(
            -0.18 + i as f32 * 0.12,
            0.128,
            0.497,
            PI / 2.0 - 0.04,
            0.0,
            0.0,
        );
        parts.push((
            block(vec3(0.055, 0.012, 0.022), 0.01, 0.004, 0.0),
            place,
            m::LED,
        ));
    }
    for (x, lean) in [(-0.62, 0.2), (-0.21, 0.065), (0.21, -0.065), (0.62, -0.2)] {
        let hinge = turned(x, 0.215, -0.5, 0.0, 0.0, 0.0);
        parts.push((cylinder(0.058, 0.13, 0.014, 20), hinge, m::GRAPHITE));
        let paddle = turned(x, 0.33, -0.5, -0.1, 0.0, lean);
        parts.push((
            block(vec3(0.125, 0.98, 0.05), 0.024, 0.018, 0.22),
            paddle,
            m::GRAPHITE,
        ));
    }
    parts
}

/// The cabinet at the corner of the street: where the line of the house meets the provider.
fn provider() -> Vec<Part> {
    let mut parts = vec![
        (
            block(vec3(1.2, 0.13, 0.74), 0.03, 0.016, 0.0),
            at(0.0, 0.0, 0.0),
            m::CONCRETE,
        ),
        (
            block(vec3(1.1, 1.36, 0.64), 0.035, 0.018, 0.0),
            at(0.0, 0.126, 0.0),
            m::SHELL,
        ),
        (
            block(vec3(1.2, 0.09, 0.76), 0.04, 0.03, 0.12),
            at(0.0, 1.482, 0.0),
            m::GRAPHITE,
        ),
        (
            block(vec3(0.02, 0.09, 0.17), 0.0, 0.004, 0.0),
            at(-0.546, 0.2, 0.0),
            m::INLAY,
        ),
        (
            block(vec3(0.02, 0.09, 0.17), 0.0, 0.004, 0.0),
            at(0.546, 0.2, 0.0),
            m::INLAY,
        ),
        // The gap between the doors.
        (
            block(vec3(0.014, 1.2, 0.012), 0.0, 0.002, 0.0),
            at(0.0, 0.2, 0.333),
            m::INLAY,
        ),
        (
            block(vec3(0.034, 0.22, 0.045), 0.012, 0.01, 0.0),
            at(-0.075, 0.72, 0.352),
            m::METAL,
        ),
        (
            block(vec3(0.13, 0.034, 0.01), 0.01, 0.003, 0.0),
            at(0.27, 1.36, 0.34),
            m::LAMP,
        ),
    ];
    for (side, x) in [(-1.0_f32, -0.272_f32), (1.0, 0.272)] {
        parts.push((
            block(vec3(0.5, 1.2, 0.02), 0.014, 0.008, 0.0),
            at(x, 0.2, 0.322),
            m::SOFT,
        ));
        for slat in 0..6 {
            let place = turned(x, 0.27 + slat as f32 * 0.05, 0.334, 0.5, 0.0, 0.0);
            parts.push((
                block(vec3(0.34, 0.012, 0.03), 0.005, 0.004, 0.0),
                place,
                m::GRAPHITE,
            ));
        }
        for y in [0.36, 1.18] {
            parts.push((
                cylinder(0.018, 0.09, 0.005, 12),
                at(side * 0.545, y, 0.325),
                m::METAL,
            ));
        }
    }
    parts
}

const GLOBE_CENTER: Vec3 = vec3(0.0, 0.98, 0.0);
const GLOBE_RADIUS: f32 = 0.62;
const AXIS_TILT: f32 = -0.41;

fn stand() -> Vec<Part> {
    let foot = [
        (0.0, 0.0),
        (0.43, 0.0),
        (0.43, 0.0),
        (0.455, 0.012),
        (0.465, 0.034),
        (0.455, 0.056),
        (0.43, 0.07),
        (0.34, 0.08),
        (0.2, 0.094),
        (0.1, 0.125),
        (0.062, 0.18),
        (0.052, 0.24),
        (0.052, 0.26),
        (0.0, 0.26),
    ];
    let mut parts = vec![(lathe(&foot, 56), Mat4::IDENTITY, m::GRAPHITE)];
    // The meridian: an arc behind the axis that carries the globe at both poles.
    let axis = Mat4::from_translation(GLOBE_CENTER) * Mat4::from_rotation_z(AXIS_TILT);
    let radius = GLOBE_RADIUS + 0.085;
    let arc: Vec<Vec3> = (0..=48)
        .map(|i| {
            let a = -PI / 2.0 - PI * i as f32 / 48.0;
            vec3(a.cos() * radius, a.sin() * radius, 0.0)
        })
        .collect();
    parts.push((tube(&arc, 0.024, 14), axis, m::METAL));
    for end in [-1.0, 1.0] {
        let pin = axis * at(0.0, end * (GLOBE_RADIUS + 0.045) - 0.05, 0.0);
        parts.push((cylinder(0.034, 0.1, 0.01, 18), pin, m::METAL));
    }
    parts.push((
        block(vec3(0.02, 0.09, 0.17), 0.0, 0.004, 0.0),
        at(-0.462, 0.0, 0.0),
        m::INLAY,
    ));
    parts
}

fn merge(parts: &[Part]) -> Mesh {
    let mut mesh = Mesh::default();
    for (part, transform, material) in parts {
        mesh.add(part, *transform, *material);
    }
    mesh
}

/// Where a cable leaves one thing and enters the next: x from the middle of each, and height.
const SOCKETS: [((f32, f32), (f32, f32)); 3] = [
    ((0.9, 0.066), (-0.81, 0.12)),
    ((0.81, 0.12), (-0.56, 0.245)),
    ((0.56, 0.245), (-0.475, 0.046)),
];
const PLUG: f32 = 0.17;

struct Link {
    path: Vec<Vec3>,
    /// Position and turn of the plug at the far end.
    plug: Mat4,
    near: Mat4,
}

fn link(index: usize, unplugged: f32) -> Link {
    let ((from_x, from_y), (to_x, to_y)) = SOCKETS[index];
    let z = if index == 0 { -0.18 } else { 0.0 };
    let start = vec3(PLACES[index] + from_x, from_y, z);
    let socket = vec3(PLACES[index + 1] + to_x, to_y, 0.0);
    // Out of the socket first, then down onto the table and a little to the side.
    let out = (unplugged * 2.0).min(1.0);
    let down = ((unplugged - 0.35) / 0.65).clamp(0.0, 1.0);
    let down = down * down * (3.0 - 2.0 * down);
    let lying = vec3(socket.x - 0.5, 0.042, 0.2);
    let end = socket
        .lerp(vec3(socket.x - 0.34, socket.y, 0.0), out)
        .lerp(lying, down);
    let turn = -0.42 * down;
    let plug = Mat4::from_rotation_translation(Quat::from_rotation_y(turn), end);
    let near = Mat4::from_translation(start) * Mat4::from_rotation_y(PI);
    let tail = plug.transform_point3(vec3(-PLUG, 0.0, 0.0));
    let head = start + vec3(PLUG, 0.0, 0.0);
    let floor = CABLE_RADIUS + 0.004;
    let span = tail.x - head.x;
    let side = [0.3, 0.26, 0.3][index];
    let behind = plug.transform_vector3(Vec3::NEG_X);
    let points = [
        head,
        head + vec3(span * 0.09, -(head.y - floor) * 0.35, 0.0),
        vec3(head.x + span * 0.27, floor, z * 0.6 + side * 0.75),
        vec3(head.x + span * 0.5, floor, side),
        vec3(head.x + span * 0.74, floor, side * 0.62 + down * 0.16),
        tail + behind * span * 0.08 + vec3(0.0, -(tail.y - floor).max(0.0) * 0.35, 0.0),
        tail,
    ];
    let mut path = curve(&points, 14);
    for p in &mut path {
        p.y = p.y.max(floor);
    }
    Link { path, plug, near }
}

fn wireless_point(t: f32) -> Vec3 {
    let start = vec3(PLACES[0] + 0.55, 1.12, -0.7);
    let end = vec3(PLACES[1] - 0.5, 1.3, -0.45);
    start.lerp(end, t) + Vec3::Y * 0.42 * (1.0 - (2.0 * t - 1.0).powi(2))
}

fn plug_mesh() -> Mesh {
    let mut mesh = Mesh::default();
    let lying = Mat4::from_rotation_z(-PI / 2.0);
    mesh.add(
        &block(vec3(0.07, 0.12, 0.1), 0.012, 0.008, 0.0),
        lying * at(0.0, -0.075, 0.0),
        m::PLUG,
    );
    mesh.add(
        &block(vec3(0.02, 0.075, 0.04), 0.006, 0.005, 0.0),
        lying * at(-0.04, -0.06, 0.0),
        m::PLUG,
    );
    mesh.add(
        &cylinder(0.05, 0.11, 0.014, 18),
        lying * at(0.0, -0.18, 0.0),
        m::RUBBER,
    );
    mesh
}

fn link_mesh(index: usize, kind: LinkKind, unplugged: f32) -> Mesh {
    let mut mesh = Mesh::default();
    if index == 0 && kind == LinkKind::Wireless {
        let bead = sphere(0.036, 10, 16);
        let count = 17;
        for i in 0..count {
            let t = i as f32 / (count - 1) as f32;
            let gone = ((t - 0.45) * 6.0).clamp(0.0, 1.0) * unplugged;
            let size = (0.75 + 0.45 * (1.0 - (2.0 * t - 1.0).abs())) * (1.0 - gone);
            if size > 0.02 {
                let first = mesh.vertices.len();
                let place = Mat4::from_scale_rotation_translation(
                    Vec3::splat(size),
                    Quat::IDENTITY,
                    wireless_point(t),
                );
                mesh.add(&bead, place, m::BEAD);
                mesh.vertices[first..]
                    .iter_mut()
                    .for_each(|v| v.uv = [t, 0.0]);
            }
        }
        return mesh;
    }
    let link = link(index, unplugged);
    mesh.add(
        &tube(&link.path, CABLE_RADIUS, 14),
        Mat4::IDENTITY,
        m::CABLE,
    );
    let plug = plug_mesh();
    mesh.append(&plug, link.near);
    mesh.append(&plug, link.plug);
    mesh
}

pub struct MapScene {
    pub state: RefCell<MapState>,
    meshes: RefCell<Vec<MeshSlot>>,
    links: Cell<([u32; 3], LinkKind)>,
}

impl Default for MapScene {
    fn default() -> Self {
        let mut meshes: Vec<MeshSlot> = [computer(), router(), provider(), stand()]
            .iter()
            .map(|parts| MeshSlot::new(merge(parts)))
            .collect();
        let mut ball = Mesh::default();
        ball.add(&sphere(GLOBE_RADIUS, 48, 96), Mat4::IDENTITY, m::GLOBE);
        meshes.push(MeshSlot::new(ball));
        for index in 0..3 {
            meshes.push(MeshSlot::new(link_mesh(index, LinkKind::Cable, 0.0)));
        }
        Self {
            state: RefCell::default(),
            meshes: RefCell::new(meshes),
            links: Cell::new(([0; 3], LinkKind::Cable)),
        }
    }
}

/// Fits all four things for a view of this shape.
fn camera(aspect: f32, yaw: f32, pitch: f32) -> Camera {
    const HALF_WIDTH: f32 = 5.75;
    const HALF_HEIGHT: f32 = 1.5;
    let fov = 0.33_f32;
    let half_tan = (fov / 2.0).tan();
    let distance = (HALF_WIDTH / (half_tan * aspect)).max(HALF_HEIGHT / half_tan);
    let target = vec3(0.0, 0.56, 0.0);
    let (yaw, pitch) = (0.0 + yaw, 0.36 + pitch);
    let eye = target
        + distance
            * vec3(
                yaw.sin() * pitch.cos(),
                pitch.sin(),
                yaw.cos() * pitch.cos(),
            );
    Camera {
        eye,
        target,
        fov,
        near: distance - 8.0,
        far: distance + 9.0,
    }
}

/// Where a point of the table lands in the view, both 0 to 1 from the top left.
pub fn project(aspect: f32, point: Vec3) -> (f32, f32) {
    let clip = camera(aspect, 0.0, 0.0).view_proj(aspect) * vec4(point.x, point.y, point.z, 1.0);
    ((clip.x / clip.w + 1.0) / 2.0, (1.0 - clip.y / clip.w) / 2.0)
}

fn packet_place(kind: LinkKind, paths: &[Vec<Vec3>; 3], at: f32) -> Vec3 {
    let index = (at as usize).min(2);
    let t = (at - index as f32).clamp(0.0, 1.0);
    if index == 0 && kind == LinkKind::Wireless {
        return wireless_point(t);
    }
    let path = &paths[index];
    let total: f32 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
    let mut left = total * t;
    for p in path.windows(2) {
        let step = p[0].distance(p[1]);
        if left <= step {
            return p[0].lerp(p[1], left / step.max(1e-6));
        }
        left -= step;
    }
    path.last().copied().unwrap_or_default()
}

impl Scene for MapScene {
    fn meshes(&self) -> std::cell::Ref<'_, Vec<MeshSlot>> {
        let state = self.state.borrow();
        let wanted = (state.unplugged.map(f32::to_bits), state.first_link);
        let (had, kind) = self.links.get();
        if wanted != (had, kind) {
            let mut meshes = self.meshes.borrow_mut();
            for index in 0..3 {
                if had[index] != wanted.0[index] || (index == 0 && kind != wanted.1) {
                    meshes[LINKS + index].replace(link_mesh(
                        index,
                        wanted.1,
                        state.unplugged[index],
                    ));
                }
            }
            self.links.set(wanted);
        }
        drop(state);
        self.meshes.borrow()
    }

    fn frame(&self, aspect: f32, packet_lights: usize) -> FrameSpec {
        let state = self.state.borrow();
        let mut lights = [LightSpec::default(); MAX_PACKETS];
        let loose = state.unplugged.iter().position(|out| *out > 0.0);
        if packet_lights > 0 && (loose.is_some() || !state.packets.is_empty()) {
            let paths: [Vec<Vec3>; 3] = std::array::from_fn(|i| link(i, state.unplugged[i]).path);
            let mut free = lights.iter_mut().take(packet_lights);
            // The break has its own light, so the eye finds it first.
            if let Some((index, light)) = loose.zip(free.next()) {
                *light = LightSpec {
                    place: packet_place(state.first_link, &paths, index as f32 + 0.98)
                        + Vec3::Y * 0.12,
                    color: state.color(Health::Bad) * state.unplugged[index] * 1.5,
                };
            }
            for (light, packet) in free.zip(&state.packets) {
                *light = LightSpec {
                    place: packet_place(state.first_link, &paths, packet.at) + Vec3::Y * 0.09,
                    color: state.color(packet.health) * packet.strength,
                };
            }
        }
        FrameSpec {
            camera: camera(aspect, state.yaw, state.pitch),
            dark: state.dark,
            lights,
            ground: GroundSpec {
                half: vec2(7.4, 3.0),
                things: [
                    vec4(PLACES[0], -0.05, 0.89, 0.62),
                    vec4(PLACES[1], 0.0, 0.8, 0.5),
                    vec4(PLACES[2], 0.0, 0.6, 0.37),
                    vec4(PLACES[3], 0.0, 0.44, 0.44),
                ],
            },
            bars: state.bars,
            shadow_center: vec3(0.0, 0.6, 0.0),
            shadow_half: vec2(5.9, 2.0),
        }
    }

    fn draws(&self, out: &mut Vec<DrawSpec>) {
        let state = self.state.borrow();
        for (index, x) in PLACES.iter().enumerate() {
            out.push(DrawSpec {
                mesh: index,
                model: at(*x, 0.0, 0.0),
                object: ObjectSpec::tinted(
                    state.color(state.health[index]),
                    state.health[index] != Health::Unknown,
                ),
            });
        }
        let ball = Mat4::from_translation(vec3(PLACES[INTERNET], 0.0, 0.0) + GLOBE_CENTER)
            * Mat4::from_rotation_z(AXIS_TILT)
            * Mat4::from_rotation_y(state.globe_turn);
        out.push(DrawSpec {
            mesh: GLOBE,
            model: ball,
            object: ObjectSpec::tinted(
                state.accent,
                state.health[INTERNET] == Health::Good || state.health[INTERNET] == Health::Poor,
            ),
        });
        for index in 0..3 {
            let mut object = ObjectSpec::tinted(Vec3::ONE, true);
            let near = state
                .packets
                .iter()
                .filter(|p| p.at > index as f32 - 0.2 && p.at < index as f32 + 1.2);
            for (slot, packet) in object.packets.iter_mut().zip(near) {
                let color = state.color(packet.health);
                *slot = PacketSpec {
                    at: packet.at - index as f32,
                    strength: packet.strength,
                    direction: packet.direction,
                    color,
                };
            }
            out.push(DrawSpec {
                mesh: LINKS + index,
                model: Mat4::IDENTITY,
                object,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::mesh::tests::coplanar_overlaps;
    use super::*;

    #[test]
    fn no_faces_flicker_against_each_other() {
        for (name, parts) in [
            ("computer", computer()),
            ("router", router()),
            ("provider", provider()),
            ("stand", stand()),
        ] {
            let placed: Vec<Mesh> = parts
                .iter()
                .map(|part| merge(std::slice::from_ref(part)))
                .collect();
            assert_eq!(coplanar_overlaps(&placed), [], "{name}");
        }
    }

    #[test]
    fn nothing_sinks_into_the_table() {
        for parts in [computer(), router(), provider(), stand()] {
            let lowest = merge(&parts)
                .vertices
                .iter()
                .map(|v| v.pos[1])
                .fold(f32::MAX, f32::min);
            assert!(lowest > -1e-4, "{lowest}");
        }
        for index in 0..3 {
            for step in 0..=10 {
                let mesh = link_mesh(index, LinkKind::Cable, step as f32 / 10.0);
                let lowest = mesh
                    .vertices
                    .iter()
                    .map(|v| v.pos[1])
                    .fold(f32::MAX, f32::min);
                assert!(lowest > -0.012, "link {index} at {step}: {lowest}");
            }
        }
    }

    #[test]
    fn all_things_stay_in_view_on_every_shape() {
        for aspect in [1.6, 2.2, 2.9, 4.0, 6.0] {
            for (x, y) in [
                (-5.3, 0.0),
                (5.0, 1.7),
                (1.35, 1.6),
                (-4.35, 1.3),
                (0.0, 0.0),
            ] {
                let (u, v) = project(aspect, vec3(x, y, 0.0));
                assert!(
                    (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v),
                    "{aspect}: {x},{y} at {u},{v}"
                );
            }
        }
    }
}
