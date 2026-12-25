//! Charts over time, drawn with plain paths so they are sharp and cheap everywhere.

use crate::{
    text::{self, ActiveLang as _},
    theme::ActiveTheme as _,
    ui::{dim, figures},
};
use gpui::{
    Bounds, Context, Hsla, IntoElement, MouseMoveEvent, PathBuilder, Pixels, Render, Window,
    canvas, div, fill, point, prelude::*, px, size,
};
use nd_core::{Millis, now};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: &'static str,
    pub color: Hsla,
    /// None is a gap: the computer was off or nothing answered.
    pub points: Vec<(Millis, Option<f32>)>,
    pub filled: bool,
    /// Dots for single tests, a line for a steady measurement.
    pub dots: bool,
}

/// Highlighted stretches of time, such as outages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub from: Millis,
    pub to: Millis,
    pub color: Hsla,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChartData {
    pub series: Vec<Series>,
    pub bands: Vec<Band>,
    pub from: Millis,
    pub to: Millis,
    pub unit: &'static str,
    /// The scale never gets smaller than this, so noise does not look like trouble.
    pub least: f32,
}

pub struct Chart {
    data: Rc<ChartData>,
    hover: Option<f32>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

const AXIS: f32 = 22.0;

/// The next round number above `value`, whose half is round too: 1, 2, 4, 6, 10, 20 and so on.
fn round_up(value: f32) -> f32 {
    let power = 10_f32.powf(value.max(1e-3).log10().floor());
    [1.0, 2.0, 4.0, 6.0, 10.0]
        .into_iter()
        .map(|n| n * power)
        .find(|n| *n >= value * 0.999)
        .unwrap_or(value)
}

impl Chart {
    pub fn new() -> Self {
        Self {
            data: Rc::default(),
            hover: None,
            bounds: Rc::default(),
        }
    }

    pub fn show(&mut self, data: ChartData, cx: &mut Context<Self>) {
        if *self.data != data {
            self.data = Rc::new(data);
            cx.notify();
        }
    }

    fn top(&self) -> f32 {
        let mut values: Vec<f32> = self
            .data
            .series
            .iter()
            .flat_map(|s| s.points.iter().filter_map(|p| p.1))
            .collect();
        values.sort_by(f32::total_cmp);
        // One spike should not flatten the rest: it leaves the picture at the top instead.
        let most = values
            .get((values.len().saturating_sub(1)) * 99 / 100)
            .copied()
            .unwrap_or(0.0);
        let last = values.last().copied().unwrap_or(0.0);
        let top = if last > most * 2.5 { most * 1.6 } else { last };
        round_up(top.max(self.data.least) * 1.08)
    }

    fn moved(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.bounds.get();
        let inside = bounds.contains(&event.position) && bounds.size.width > px(0.);
        let hover = inside.then(|| (event.position.x - bounds.origin.x) / bounds.size.width);
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }
}

fn paint(
    data: &ChartData,
    top: f32,
    hover: Option<f32>,
    line: Hsla,
    ink: Hsla,
    area: Bounds<Pixels>,
    window: &mut Window,
) {
    let (w, h) = (
        f32::from(area.size.width),
        f32::from(area.size.height) - AXIS,
    );
    let span = (data.to - data.from).max(1) as f32;
    let x = |at: Millis| (at - data.from) as f32 / span * w;
    let y = |value: f32| h - (value / top).min(1.0) * (h - 6.0);
    let at = |x: f32, y: f32| point(area.origin.x + px(x), area.origin.y + px(y));

    for band in &data.bands {
        let (from, to) = (x(band.from).max(0.0), x(band.to).min(w));
        let width = (to - from).max(2.0);
        let bounds = Bounds::new(at(from, 0.0), size(px(width), px(h)));
        window.paint_quad(fill(bounds, band.color.opacity(0.16)));
        let cap = Bounds::new(at(from, h - 3.0), size(px(width), px(3.)));
        window.paint_quad(fill(cap, band.color));
    }
    for share in [0.0, 0.5, 1.0] {
        let bounds = Bounds::new(at(0.0, y(top * share)), size(px(w), px(1.)));
        window.paint_quad(fill(bounds, line));
    }
    for series in &data.series {
        if series.dots {
            for (time, value) in &series.points {
                if let Some(value) = value {
                    let bounds =
                        Bounds::new(at(x(*time) - 3.0, y(*value) - 3.0), size(px(6.), px(6.)));
                    window.paint_quad(fill(bounds, series.color).corner_radii(px(3.)));
                }
            }
            continue;
        }
        let mut runs: Vec<Vec<(f32, f32)>> = vec![Vec::new()];
        for (time, value) in &series.points {
            match value {
                Some(value) => runs.last_mut().expect("a run").push((x(*time), y(*value))),
                None if runs.last().is_some_and(|r| !r.is_empty()) => runs.push(Vec::new()),
                None => {}
            }
        }
        for run in runs.iter().filter(|r| r.len() > 1) {
            if series.filled {
                let mut path = PathBuilder::fill();
                path.move_to(at(run[0].0, h));
                run.iter().for_each(|&(x, y)| path.line_to(at(x, y)));
                path.line_to(at(run[run.len() - 1].0, h));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, series.color.opacity(0.13));
                }
            }
            let mut path = PathBuilder::stroke(px(1.75));
            for (i, &(x, y)) in run.iter().enumerate() {
                if i == 0 {
                    path.move_to(at(x, y))
                } else {
                    path.line_to(at(x, y))
                }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, series.color);
            }
        }
    }
    if let Some(hover) = hover {
        let bounds = Bounds::new(at(hover * w, 0.0), size(px(1.), px(h)));
        window.paint_quad(fill(bounds, ink.opacity(0.6)));
        for series in &data.series {
            if let Some((time, value)) = nearest(series, data, hover) {
                let bounds = Bounds::new(at(x(time) - 4.0, y(value) - 4.0), size(px(8.), px(8.)));
                window.paint_quad(fill(bounds, series.color).corner_radii(px(4.)));
            }
        }
    }
}

fn nearest(series: &Series, data: &ChartData, hover: f32) -> Option<(Millis, f32)> {
    let wanted = data.from + ((data.to - data.from) as f32 * hover) as Millis;
    let (time, value) = series
        .points
        .iter()
        .min_by_key(|(at, _)| (at - wanted).abs())?;
    let close = (data.to - data.from) / 40;
    ((time - wanted).abs() <= close).then_some((*time, (*value)?))
}

impl Render for Chart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (t, lang) = (cx.theme(), cx.lang());
        let data = self.data.clone();
        let (top, hover, bounds) = (self.top(), self.hover, self.bounds.clone());
        let days = (data.to - data.from) / 86_400_000;
        let ticks = if days <= 1 { 6 } else { 5 };
        let label = |at: Millis| {
            if days <= 1 {
                text::clock(at)
            } else {
                text::day(at, lang)
            }
        };
        let decimals = if top < 0.5 { 2 } else { usize::from(top < 5.0) };
        let scale = |share: f32| {
            format!(
                "{} {}",
                text::number(top * share, decimals, lang),
                data.unit
            )
        };
        let tip = hover.map(|hover| {
            let at = data.from + ((data.to - data.from) as f32 * hover) as Millis;
            let on_left = hover > 0.6;
            div()
                .absolute()
                .top(px(4.))
                .when(on_left, |d| {
                    d.right(gpui::relative(1.0 - hover)).mr(px(10.))
                })
                .when(!on_left, |d| d.left(gpui::relative(hover)).ml(px(10.)))
                .px(px(11.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(t.raised)
                .text_size(px(13.))
                .line_height(px(19.))
                .whitespace_nowrap()
                .child(dim(text::moment(at, now(), lang), cx))
                .children(data.series.iter().filter_map(|series| {
                    let (_, value) = nearest(series, &data, hover)?;
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .child(div().size(px(8.)).rounded_full().bg(series.color))
                            .child(series.name)
                            .child(
                                figures(reading(value, data.unit, lang))
                                    .ml_auto()
                                    .pl(px(10.)),
                            ),
                    )
                }))
        });
        let shown = data.clone();
        div()
            .id("chart")
            .relative()
            .size_full()
            .on_mouse_move(cx.listener(Self::moved))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .child(
                canvas(
                    move |area, _, _| bounds.set(area),
                    move |area, _, window, _| {
                        paint(&shown, top, hover, t.line, t.dim, area, window)
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children([(1.0, 0.0), (0.5, 0.5)].map(|(value, place)| {
                div()
                    .absolute()
                    .left(px(0.))
                    .top(gpui::relative(place))
                    .mt(px(if place == 0.0 { 8. } else { -AXIS * 0.5 + 6. }))
                    // Readable also where the line runs through it.
                    .pr(px(5.))
                    .rounded(px(4.))
                    .bg(t.panel.opacity(0.85))
                    .text_size(px(12.5))
                    .text_color(t.dim)
                    .child(figures(scale(value)))
            }))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(AXIS - 5.))
                    .flex()
                    .justify_between()
                    .children((0..ticks).map(|i| {
                        let at = data.from + (data.to - data.from) * i / (ticks - 1);
                        div()
                            .text_size(px(12.5))
                            .line_height(px(16.))
                            .text_color(t.dim)
                            .child(figures(label(at)))
                    })),
            )
            .children(tip)
    }
}

fn reading(value: f32, unit: &str, lang: text::Lang) -> String {
    if unit == "Mb/s" {
        text::speed_text(value, lang)
    } else {
        format!("{} {unit}", text::ms(value, lang))
    }
}

/// A small area without axes: the speeds of a running test. It scales to what it shows, so a
/// line of 0.05 Mb/s has a shape too, and makes room as a slow test goes on.
pub fn trace(values: Vec<f32>, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |area, _, window, _| {
            if values.len() < 2 {
                return;
            }
            let (w, h) = (f32::from(area.size.width), f32::from(area.size.height));
            let top = values.iter().copied().fold(1e-3, f32::max) * 1.08;
            let room = values.len().next_multiple_of(60);
            let at = |i: usize| {
                let x = i as f32 / (room - 1) as f32 * w;
                point(
                    area.origin.x + px(x),
                    area.origin.y + px(h - values[i] / top * (h - 2.0)),
                )
            };
            let mut line = PathBuilder::stroke(px(2.));
            let mut under = PathBuilder::fill();
            under.move_to(point(area.origin.x, area.origin.y + px(h)));
            for i in 0..values.len() {
                if i == 0 {
                    line.move_to(at(i))
                } else {
                    line.line_to(at(i))
                }
                under.line_to(at(i));
            }
            under.line_to(point(at(values.len() - 1).x, area.origin.y + px(h)));
            under.close();
            if let Ok(path) = under.build() {
                window.paint_path(path, color.opacity(0.16));
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_end_on_round_numbers() {
        for (value, top) in [
            (0.9, 1.0),
            (13.0, 20.0),
            (21.0, 40.0),
            (47.0, 60.0),
            (430.0, 600.0),
            (100.0, 100.0),
        ] {
            assert!(
                (round_up(value) - top).abs() < top * 1e-3,
                "{value}: {}",
                round_up(value)
            );
        }
    }
}
