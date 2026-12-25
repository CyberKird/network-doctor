//! Solid shapes with real bevels: a flat edge catches no light and looks like a placeholder.

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, vec2, vec3};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub nrm: [f32; 3],
    /// Meaning depends on the material: position along a cable, or a point on a screen.
    pub uv: [f32; 2],
    pub material: u32,
}

#[derive(Clone, Default)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn add(&mut self, part: &Mesh, transform: Mat4, material: u32) -> &mut Self {
        let first = self.vertices.len() as u32;
        let normals = transform.inverse().transpose();
        self.vertices.extend(part.vertices.iter().map(|v| {
            Vertex {
                pos: transform.transform_point3(v.pos.into()).into(),
                nrm: normals
                    .transform_vector3(v.nrm.into())
                    .normalize_or_zero()
                    .into(),
                uv: v.uv,
                material,
            }
        }));
        let mirrored = transform.determinant() < 0.0;
        for t in part.indices.chunks_exact(3) {
            let t = if mirrored {
                [t[0], t[2], t[1]]
            } else {
                [t[0], t[1], t[2]]
            };
            self.indices.extend(t.map(|i| i + first));
        }
        self
    }

    pub fn append(&mut self, other: &Mesh, transform: Mat4) {
        let first = self.vertices.len();
        self.add(other, transform, 0);
        for (vertex, from) in self.vertices[first..].iter_mut().zip(&other.vertices) {
            vertex.material = from.material;
        }
    }

    fn push(&mut self, pos: Vec3, nrm: Vec3, uv: Vec2) -> u32 {
        self.vertices.push(Vertex {
            pos: pos.into(),
            nrm: nrm.into(),
            uv: uv.into(),
            material: 0,
        });
        self.vertices.len() as u32 - 1
    }

    /// Joins consecutive rings of `n` vertices each. `closed` repeats the first vertex.
    fn stitch(&mut self, first: u32, rings: u32, n: u32, closed: bool) {
        let columns = if closed { n } else { n - 1 };
        for r in 0..rings - 1 {
            for i in 0..columns {
                let j = (i + 1) % n;
                let (a, b) = (first + r * n + i, first + r * n + j);
                let (c, d) = (a + n, b + n);
                self.indices.extend([a, c, b, b, c, d]);
            }
        }
    }
}

/// A rounded rectangle in plan, `corner` steps per corner, counter-clockwise from above.
fn outline(half: Vec2, radius: f32, steps: u32) -> Vec<(Vec2, Vec2)> {
    let radius = radius.min(half.x).min(half.y).max(0.0);
    let mut points = Vec::new();
    for quadrant in 0..4 {
        let start = quadrant as f32 * FRAC_PI_2;
        let mid = start + FRAC_PI_2 / 2.0;
        let center = vec2(mid.cos().signum(), mid.sin().signum()) * (half - Vec2::splat(radius));
        for step in 0..=steps {
            let angle = start + FRAC_PI_2 * step as f32 / steps as f32;
            let out = vec2(angle.cos(), angle.sin());
            points.push((center + out * radius, out));
        }
    }
    points
}

/// A block standing on y = 0: `size` is width, height, depth. `corner` rounds it in plan and
/// `bevel` rounds the top and bottom edges. `taper` shrinks the top by that share.
pub fn block(size: Vec3, corner: f32, bevel: f32, taper: f32) -> Mesh {
    const BEVEL_STEPS: u32 = 4;
    let bevel = bevel.min(size.y / 2.0).min(size.x / 2.0).min(size.z / 2.0);
    let steps = if corner > 0.12 { 8 } else { 4 };
    let mut mesh = Mesh::default();
    let mut rings = 0;
    let mut n = 0;
    let half = vec2(size.x, size.z) / 2.0;
    let mut ring = |mesh: &mut Mesh, inset: f32, y: f32, tilt: f32| {
        let shrink = 1.0 - taper * y / size.y;
        let points = outline(half * shrink - Vec2::splat(inset), corner - inset, steps);
        n = points.len() as u32;
        for (p, out) in points {
            let nrm = vec3(out.x * tilt.cos(), tilt.sin(), -out.y * tilt.cos());
            mesh.push(
                vec3(p.x, y, -p.y),
                nrm,
                vec2(p.x / size.x + 0.5, 0.5 - p.y / size.z),
            );
        }
        rings += 1;
    };
    for s in 0..=BEVEL_STEPS {
        let a = -FRAC_PI_2 + FRAC_PI_2 * s as f32 / BEVEL_STEPS as f32;
        ring(
            &mut mesh,
            bevel * (1.0 - a.cos()),
            bevel * (1.0 + a.sin()),
            a,
        );
    }
    for s in 0..=BEVEL_STEPS {
        let a = FRAC_PI_2 * s as f32 / BEVEL_STEPS as f32;
        ring(
            &mut mesh,
            bevel * (1.0 - a.cos()),
            size.y - bevel * (1.0 - a.sin()),
            a,
        );
    }
    // Rings go up while the outline turns counter-clockwise, so swap to face outwards.
    mesh.stitch(0, rings, n, true);
    for t in mesh.indices.chunks_exact_mut(3) {
        t.swap(1, 2);
    }
    for (ring, up) in [(0, false), (rings - 1, true)] {
        let nrm = if up { Vec3::Y } else { Vec3::NEG_Y };
        let y = if up { size.y } else { 0.0 };
        let center = mesh.push(vec3(0.0, y, 0.0), nrm, vec2(0.5, 0.5));
        for i in 0..n {
            let (a, b) = (ring * n + i, ring * n + (i + 1) % n);
            mesh.indices
                .extend(if up { [center, a, b] } else { [center, b, a] });
        }
    }
    mesh
}

/// Turns a profile of (radius, height) points around the y axis. A repeated point is a hard edge.
pub fn lathe(profile: &[(f32, f32)], segments: u32) -> Mesh {
    let mut mesh = Mesh::default();
    let points: Vec<Vec2> = profile.iter().map(|&(r, y)| vec2(r, y)).collect();
    let edge = |i: usize| {
        let d = points[i + 1] - points[i];
        vec2(d.y, -d.x).normalize_or_zero()
    };
    for (i, p) in points.iter().enumerate() {
        let before = if i > 0 { edge(i - 1) } else { Vec2::ZERO };
        let after = if i + 1 < points.len() {
            edge(i)
        } else {
            Vec2::ZERO
        };
        let n = (before + after).normalize_or_zero();
        for s in 0..=segments {
            let a = TAU * s as f32 / segments as f32;
            let out = vec3(a.cos(), 0.0, -a.sin());
            let uv = vec2(
                s as f32 / segments as f32,
                i as f32 / (points.len() - 1) as f32,
            );
            mesh.push(out * p.x + Vec3::Y * p.y, out * n.x + Vec3::Y * n.y, uv);
        }
    }
    mesh.stitch(0, points.len() as u32, segments + 1, false);
    for t in mesh.indices.chunks_exact_mut(3) {
        t.swap(1, 2);
    }
    mesh
}

/// A closed cylinder on y = 0 with rounded rims.
pub fn cylinder(radius: f32, height: f32, bevel: f32, segments: u32) -> Mesh {
    let mut profile = vec![(0.0, 0.0), (radius - bevel, 0.0)];
    for (center, from) in [(bevel, -FRAC_PI_2), (height - bevel, 0.0)] {
        for s in 0..=3 {
            let a = from + FRAC_PI_2 * s as f32 / 3.0;
            profile.push((radius - bevel + bevel * a.cos(), center + bevel * a.sin()));
        }
    }
    profile.extend([(radius - bevel, height), (0.0, height)]);
    lathe(&profile, segments)
}

pub fn sphere(radius: f32, rings: u32, segments: u32) -> Mesh {
    let profile: Vec<_> = (0..=rings)
        .map(|i| {
            let a = -FRAC_PI_2 + PI * i as f32 / rings as f32;
            (radius * a.cos().max(0.0), radius * a.sin())
        })
        .collect();
    let mut mesh = lathe(&profile, segments);
    for v in &mut mesh.vertices {
        v.nrm = (Vec3::from(v.pos) / radius).into();
    }
    mesh
}

/// A tube along `path`. `uv.x` runs from 0 to 1 by length, which is where packets are drawn.
pub fn tube(path: &[Vec3], radius: f32, sides: u32) -> Mesh {
    let mut mesh = Mesh::default();
    let total: f32 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
    let mut along = 0.0;
    for (i, &p) in path.iter().enumerate() {
        let next = path[(i + 1).min(path.len() - 1)];
        let last = path[i.saturating_sub(1)];
        let forward = (next - last).normalize_or(Vec3::X);
        let side = forward.cross(Vec3::Y).normalize_or(Vec3::Z);
        let up = side.cross(forward);
        if i > 0 {
            along += p.distance(path[i - 1]);
        }
        for s in 0..sides {
            let a = TAU * s as f32 / sides as f32;
            let nrm = side * a.cos() + up * a.sin();
            mesh.push(
                p + nrm * radius,
                nrm,
                vec2(along / total.max(1e-6), s as f32 / sides as f32),
            );
        }
    }
    mesh.stitch(0, path.len() as u32, sides, true);
    mesh
}

/// A smooth curve through control points.
pub fn curve(points: &[Vec3], per_segment: usize) -> Vec<Vec3> {
    let mut out = Vec::new();
    for i in 0..points.len() - 1 {
        let at = |j: isize| points[(i as isize + j).clamp(0, points.len() as isize - 1) as usize];
        let (p0, p1, p2, p3) = (at(-1), at(0), at(1), at(2));
        for s in 0..per_segment {
            let t = s as f32 / per_segment as f32;
            out.push(
                0.5 * ((2.0 * p1)
                    + (p2 - p0) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t * t
                    + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t * t * t),
            );
        }
    }
    out.extend(points.last());
    out
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Every triangle must face the way its normals point, or it disappears when culled.
    pub fn check_winding(mesh: &Mesh) {
        for t in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize]);
            let face = (Vec3::from(b.pos) - Vec3::from(a.pos))
                .cross(Vec3::from(c.pos) - Vec3::from(a.pos));
            if face.length() > 1e-9 {
                let nrm = Vec3::from(a.nrm) + Vec3::from(b.nrm) + Vec3::from(c.nrm);
                assert!(
                    face.normalize().dot(nrm) > 0.0,
                    "inside out: {a:?} {b:?} {c:?}"
                );
            }
        }
    }

    /// Finds triangles of different parts that lie in the same plane and overlap: those flicker.
    pub fn coplanar_overlaps(parts: &[Mesh]) -> Vec<(usize, usize)> {
        struct Face {
            part: usize,
            normal: Vec3,
            offset: f32,
            points: [Vec3; 3],
        }
        let mut faces = Vec::new();
        for (part, mesh) in parts.iter().enumerate() {
            for t in mesh.indices.chunks_exact(3) {
                let points = [t[0], t[1], t[2]].map(|i| Vec3::from(mesh.vertices[i as usize].pos));
                let normal = (points[1] - points[0]).cross(points[2] - points[0]);
                if normal.length() > 1e-6 {
                    let normal = normal.normalize();
                    faces.push(Face {
                        part,
                        normal,
                        offset: normal.dot(points[0]),
                        points,
                    });
                }
            }
        }
        faces.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        let mut found = Vec::new();
        for (i, a) in faces.iter().enumerate() {
            for b in faces[i + 1..]
                .iter()
                .take_while(|b| b.offset - a.offset < 5e-4)
            {
                if a.part != b.part
                    && a.normal.dot(b.normal) > 0.9999
                    && overlap(a.normal, &a.points, &b.points)
                    && !found.contains(&(a.part, b.part))
                {
                    found.push((a.part, b.part));
                }
            }
        }
        found
    }

    fn overlap(normal: Vec3, a: &[Vec3; 3], b: &[Vec3; 3]) -> bool {
        for (from, other) in [(a, b), (b, a)] {
            for i in 0..3 {
                let axis = normal.cross(from[(i + 1) % 3] - from[i]);
                let inside = from.iter().map(|p| axis.dot(*p)).fold(f32::MIN, f32::max);
                let outside = from.iter().map(|p| axis.dot(*p)).fold(f32::MAX, f32::min);
                let low = other.iter().map(|p| axis.dot(*p)).fold(f32::MAX, f32::min);
                let high = other.iter().map(|p| axis.dot(*p)).fold(f32::MIN, f32::max);
                if low >= inside - 1e-6 || high <= outside + 1e-6 {
                    return false;
                }
            }
        }
        true
    }

    #[test]
    fn shapes_face_outwards() {
        check_winding(&block(vec3(1.5, 0.3, 1.0), 0.2, 0.04, 0.05));
        check_winding(&block(vec3(0.1, 0.04, 0.1), 0.0, 0.01, 0.0));
        check_winding(&cylinder(0.3, 0.8, 0.03, 24));
        check_winding(&sphere(0.6, 24, 48));
        check_winding(&tube(
            &curve(&[Vec3::ZERO, vec3(1.0, 0.2, 0.3), vec3(2.0, 0.0, 0.0)], 12),
            0.05,
            12,
        ));
        let mut mirrored = Mesh::default();
        mirrored.add(
            &cylinder(0.3, 0.8, 0.03, 24),
            Mat4::from_scale(vec3(-1.0, 1.0, 1.0)),
            0,
        );
        check_winding(&mirrored);
    }

    #[test]
    fn the_overlap_check_finds_a_sticker_on_a_box() {
        let body = block(vec3(1.0, 1.0, 1.0), 0.1, 0.02, 0.0);
        let mut flush = Mesh::default();
        flush.add(
            &block(vec3(0.4, 0.5, 0.4), 0.0, 0.01, 0.0),
            Mat4::from_translation(vec3(0.0, 0.5, 0.0)),
            0,
        );
        let mut raised = Mesh::default();
        raised.add(
            &block(vec3(0.4, 0.5, 0.4), 0.0, 0.01, 0.0),
            Mat4::from_translation(vec3(0.0, 0.51, 0.0)),
            0,
        );
        assert_eq!(coplanar_overlaps(&[body.clone(), flush]).len(), 1);
        assert!(coplanar_overlaps(&[body, raised]).is_empty());
    }
}
