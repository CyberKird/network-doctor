//! The connection drawn flat: the same four things seen from the front, in a few plain shapes.
//! It is what software rendering, remote desktop and weak graphics get, and it costs next to
//! nothing there.

use super::map::{Health, LinkKind, MapState};
use crate::theme::Theme;
use gpui::{Bounds, Hsla, PathBuilder, Pixels, Point, Window, fill, hsla, point, px, size};
use std::sync::LazyLock;

/// Places in the drawing, in the same units as the 3D.
pub const PLACES: [f32; 4] = [-4.35, -1.5, 1.4, 4.25];
const WIDTH: f32 = 11.2;
const HEIGHT: f32 = 2.25;
/// Where a cable leaves and enters, from the middle of each thing, and how high.
const SOCKETS: [((f32, f32), (f32, f32)); 3] = [
    ((1.0, 0.05), (-0.82, 0.17)),
    ((0.82, 0.17), (-0.56, 0.26)),
    ((0.56, 0.26), (-0.42, 0.06)),
];

struct Pen<'a> {
    window: &'a mut Window,
    origin: Point<Pixels>,
    unit: f32,
}

/// Maps drawing units to the window: x from the middle, y up from the table.
pub fn place(bounds: Bounds<Pixels>, x: f32, y: f32) -> (Point<Pixels>, f32) {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let unit = (w / WIDTH).min(h / HEIGHT);
    let table = f32::from(bounds.origin.y) + h / 2.0 + unit * (HEIGHT / 2.0 - 0.3);
    let middle = f32::from(bounds.origin.x) + w / 2.0;
    (point(px(middle + x * unit), px(table - y * unit)), unit)
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.unit),
            self.origin.y - px(y * self.unit),
        )
    }

    /// A rounded rectangle that stands at height `y`, centered on `x`.
    fn slab(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Hsla) {
        let bounds = Bounds::new(
            self.at(x - w / 2.0, y + h),
            size(px(w * self.unit), px(h * self.unit)),
        );
        self.window
            .paint_quad(fill(bounds, color).corner_radii(px(radius * self.unit)));
    }

    fn dot(&mut self, x: f32, y: f32, r: f32, color: Hsla) {
        self.slab(x, y - r, r * 2.0, r * 2.0, r, color);
    }

    fn polygon(&mut self, points: &[(f32, f32)], color: Hsla) {
        let points: Vec<_> = points.iter().map(|&(x, y)| self.at(x, y)).collect();
        let mut path = PathBuilder::fill();
        path.add_polygon(&points, true);
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }

    fn line(&mut self, points: &[(f32, f32)], width: f32, color: Hsla) {
        let mut path = PathBuilder::stroke(px((width * self.unit).max(1.5)));
        for (i, &(x, y)) in points.iter().enumerate() {
            let p = self.at(x, y);
            if i == 0 {
                path.move_to(p)
            } else {
                path.line_to(p)
            }
        }
        if let Ok(path) = path.build() {
            self.window.paint_path(path, color);
        }
    }
}

struct Paint {
    shell: Hsla,
    soft: Hsla,
    ink: Hsla,
    deep: Hsla,
    cable: Hsla,
}

fn paints(theme: &Theme) -> Paint {
    if theme.dark {
        Paint {
            shell: hsla(0.55, 0.03, 0.66, 1.0),
            soft: hsla(0.55, 0.03, 0.56, 1.0),
            ink: hsla(0.55, 0.05, 0.3, 1.0),
            deep: hsla(0.55, 0.08, 0.1, 1.0),
            cable: hsla(0.55, 0.03, 0.42, 1.0),
        }
    } else {
        Paint {
            shell: hsla(0.12, 0.09, 0.83, 1.0),
            soft: hsla(0.12, 0.08, 0.75, 1.0),
            ink: hsla(0.5, 0.05, 0.27, 1.0),
            deep: hsla(0.5, 0.08, 0.12, 1.0),
            cable: hsla(0.12, 0.05, 0.62, 1.0),
        }
    }
}

fn tone(health: Health, theme: &Theme) -> Hsla {
    match health {
        Health::Unknown => theme.dim,
        Health::Good => theme.series[1],
        Health::Poor => theme.warn,
        Health::Bad => theme.bad,
    }
}

/// Points of the cable, evenly spaced, so a packet at `t` is easy to find.
fn cable(index: usize, unplugged: f32) -> Vec<(f32, f32)> {
    let ((from_x, from_y), (to_x, to_y)) = SOCKETS[index];
    let (x0, x1) = (PLACES[index] + from_x, PLACES[index + 1] + to_x);
    let end = (x1 - 0.42 * unplugged, to_y + (0.04 - to_y) * unplugged);
    let sag = 0.03;
    (0..=32)
        .map(|i| {
            let t = i as f32 / 32.0;
            let ease = |t: f32| t * t * (3.0 - 2.0 * t);
            let from = from_y + (sag - from_y) * ease((t / 0.3).min(1.0));
            let y = from + (end.1 - sag) * ease(((t - 0.7) / 0.3).max(0.0));
            (x0 + (end.0 - x0) * t, y)
        })
        .collect()
}

fn wireless(t: f32) -> (f32, f32) {
    let (x0, x1) = (PLACES[0] + 0.75, PLACES[1] - 0.75);
    (
        x0 + (x1 - x0) * t,
        1.18 + 0.36 * (1.0 - (2.0 * t - 1.0).powi(2)),
    )
}

fn along(points: &[(f32, f32)], t: f32) -> (f32, f32) {
    let at = t.clamp(0.0, 1.0) * (points.len() - 1) as f32;
    let i = (at as usize).min(points.len() - 2);
    let (a, b, f) = (points[i], points[i + 1], at - i as f32);
    (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f)
}

/// Land on the visible half of the globe, as dots on a grid.
static LAND: LazyLock<Vec<(f32, f32)>> = LazyLock::new(|| {
    let map = include_bytes!("../../assets/scene/land.r8");
    let mut dots = Vec::new();
    const STEP: f32 = 0.105;
    for row in -9..=9 {
        for col in -9..=9 {
            let shift = if row % 2 == 0 { 0.0 } else { 0.5 };
            let (x, y) = ((col as f32 + shift) * STEP, row as f32 * STEP * 0.87);
            let q = x * x + y * y;
            if q > 0.86 {
                continue;
            }
            let latitude = y.asin();
            // Europe and Africa face the viewer.
            let longitude = x.atan2((1.0 - q).sqrt()) + 0.3;
            let u = ((longitude / std::f32::consts::TAU + 0.5) * 512.0) as usize % 512;
            let v = ((0.5 - latitude / std::f32::consts::PI) * 256.0) as usize;
            if map[v.min(255) * 512 + u] > 128 {
                dots.push((x, y));
            }
        }
    }
    dots
});

pub fn paint(state: &MapState, theme: &Theme, bounds: Bounds<Pixels>, window: &mut Window) {
    let (origin, unit) = place(bounds, 0.0, 0.0);
    let mut pen = Pen {
        window,
        origin,
        unit,
    };
    let paint = paints(theme);
    let tones = state.health.map(|h| tone(h, theme));
    let dark = &paint.deep;

    pen.slab(0.0, -0.022, WIDTH - 0.5, 0.02, 0.01, theme.line);

    let paths: [Vec<(f32, f32)>; 3] = std::array::from_fn(|i| {
        if i == 0 && state.first_link == LinkKind::Wireless {
            (0..=32).map(|i| wireless(i as f32 / 32.0)).collect()
        } else {
            cable(i, state.unplugged[i])
        }
    });
    for (index, path) in paths.iter().enumerate() {
        if index == 0 && state.first_link == LinkKind::Wireless {
            for i in 0..15 {
                let t = i as f32 / 14.0;
                let gone = ((t - 0.45) * 6.0).clamp(0.0, 1.0) * state.unplugged[0];
                let (x, y) = wireless(t);
                pen.dot(x, y, 0.034 * (1.0 - gone), paint.cable);
            }
            continue;
        }
        pen.line(path, 0.06, paint.cable);
        let (x, y) = path[path.len() - 1];
        pen.slab(x - 0.05, y - 0.05, 0.2, 0.1, 0.02, paint.ink);
        if state.unplugged[index] > 0.5 {
            let (to_x, to_y) = SOCKETS[index].1;
            pen.slab(
                PLACES[index + 1] + to_x,
                to_y - 0.06,
                0.05,
                0.12,
                0.01,
                theme.bad,
            );
        }
    }

    // The computer.
    let x = PLACES[0];
    pen.slab(x, 0.09, 1.78, 1.16, 0.08, paint.ink);
    pen.slab(x, 0.17, 1.62, 1.0, 0.04, *dark);
    for (i, &value) in state.bars.iter().enumerate() {
        let left = x - 0.66 + i as f32 * 0.12;
        let age = 0.4 + 0.6 * i as f32 / 11.0;
        if value < 0.0 {
            pen.slab(left, 0.3, 0.075, 0.05, 0.01, theme.bad.opacity(age));
        } else {
            let color = if value == 0.0 {
                paint.ink
            } else {
                theme.series[1].opacity(age)
            };
            pen.slab(left, 0.3, 0.075, 0.05 + value.min(1.0) * 0.62, 0.015, color);
        }
    }
    pen.slab(x, 0.0, 2.06, 0.1, 0.05, paint.shell);
    pen.slab(x, 0.06, 0.42, 0.04, 0.02, paint.soft);

    // The router.
    let x = PLACES[1];
    for (dx, lean) in [(-0.6, -0.13), (-0.2, -0.04), (0.2, 0.04), (0.6, 0.13)] {
        let (foot, top) = (0.055, 0.042);
        pen.polygon(
            &[
                (x + dx - foot, 0.33),
                (x + dx + foot, 0.33),
                (x + dx + lean + top, 1.24),
                (x + dx + lean - top, 1.24),
            ],
            paint.ink,
        );
    }
    for dx in [-0.58, 0.58] {
        pen.slab(x + dx, 0.0, 0.16, 0.08, 0.03, *dark);
    }
    pen.slab(x, 0.05, 1.62, 0.19, 0.07, paint.ink);
    pen.slab(x, 0.2, 1.62, 0.17, 0.08, paint.shell);
    for i in 0..4 {
        pen.dot(x - 0.18 + i as f32 * 0.12, 0.125, 0.026, tones[1]);
    }

    // The cabinet of the provider.
    let x = PLACES[2];
    pen.slab(x, 0.0, 1.2, 0.12, 0.02, paint.soft);
    pen.slab(x, 0.1, 1.1, 1.38, 0.03, paint.shell);
    pen.slab(x, 1.45, 1.22, 0.1, 0.04, paint.ink);
    for dx in [-0.27, 0.27] {
        pen.slab(x + dx, 0.18, 0.49, 1.2, 0.02, paint.soft);
        for slat in 0..5 {
            pen.slab(
                x + dx,
                0.27 + slat as f32 * 0.06,
                0.33,
                0.022,
                0.01,
                paint.ink,
            );
        }
    }
    pen.slab(x - 0.09, 0.74, 0.04, 0.22, 0.015, paint.ink);
    pen.slab(x + 0.27, 1.24, 0.15, 0.045, 0.02, tones[2]);

    // The globe.
    let x = PLACES[3];
    pen.slab(x, 0.0, 0.84, 0.08, 0.04, paint.ink);
    pen.slab(x, 0.05, 0.12, 0.34, 0.02, paint.ink);
    let (center, radius) = (0.98, 0.62);
    pen.dot(x, center, radius + 0.07, paint.ink);
    pen.dot(
        x,
        center,
        radius,
        if theme.dark { *dark } else { theme.panel },
    );
    let land = if state.health[3] == Health::Good {
        theme.series[1]
    } else {
        tones[3]
    };
    for &(dx, dy) in LAND.iter() {
        pen.dot(x + dx * radius, center + dy * radius, 0.024, land);
    }

    for packet in &state.packets {
        let index = (packet.at.max(0.0) as usize).min(2);
        let (x, y) = along(&paths[index], packet.at - index as f32);
        let color = tone(packet.health, theme);
        pen.dot(x, y, 0.1, color.opacity(0.25 * packet.strength));
        pen.dot(x, y, 0.055, color.opacity(packet.strength));
    }
}
