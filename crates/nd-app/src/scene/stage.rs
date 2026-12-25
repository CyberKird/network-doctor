//! The view that owns the connection map: it moves things in real time, asks for frames only
//! while something moves, and lets the governor decide how the picture is drawn.

use super::{
    flat,
    governor::{Governor, Machine, Preference, Sample, Tier},
    map::{self, Health, LinkKind, MapScene, MapState, Packet},
};
use crate::theme::ActiveTheme as _;
use gpui::{
    App, Bounds, Context, IntoElement, MouseMoveEvent, Pixels, Render, SpringConfig, SpringState,
    Window, canvas, div, point, prelude::*, px,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

#[cfg(windows)]
use super::d3d11::Painter;

/// Links per second at full speed.
const PACE: f32 = 2.9;
const MOVE: (f32, f32) = (150.0, 19.0);
const LOOK: (f32, f32) = (60.0, 14.0);

/// What the engine found out about the line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Line {
    pub health: [Health; 4],
    /// The first link that does not work.
    pub broken: Option<usize>,
    pub first_link: LinkKind,
}

/// Traffic of a speed test, in megabits per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flow {
    pub mbps: f32,
    /// Towards this computer.
    pub down: bool,
}

struct Flight {
    packet: Packet,
    /// Where it ends: 3 is the internet.
    until: f32,
    /// It turns around at the end and comes home.
    returns: bool,
    fading: bool,
}

struct Spring {
    config: SpringConfig,
    state: SpringState,
    target: f32,
}

impl Spring {
    fn new((stiffness, damping): (f32, f32)) -> Self {
        Self {
            config: SpringConfig::new(stiffness, damping, 1.0),
            state: SpringState {
                position: 0.0,
                velocity: 0.0,
            },
            target: 0.0,
        }
    }

    fn jump(&mut self) {
        self.state = SpringState {
            position: self.target,
            velocity: 0.0,
        };
    }

    fn step(&mut self, dt: f32, epsilon: f32) -> bool {
        if self.config.is_settled(self.state, self.target, epsilon) {
            let moved = self.state.position != self.target;
            self.jump();
            return moved;
        }
        self.state = self.config.step(self.state, self.target, dt);
        true
    }
}

/// Counts frames for the performance report.
#[derive(Default)]
pub struct FrameLog {
    pub costs: Vec<f32>,
    pub on: bool,
}

pub struct Stage {
    #[cfg(windows)]
    painter: Arc<Painter<MapScene>>,
    state: MapState,
    governor: Governor,
    line: Line,
    flow: Option<Flow>,
    spawn_in: f32,
    flights: Vec<Flight>,
    plugs: [Spring; 3],
    yaw: Spring,
    pitch: Spring,
    spin: f32,
    last: Option<Instant>,
    scheduled: bool,
    refreshes: u32,
    skipped: f32,
    visible: bool,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pub log: FrameLog,
}

impl Stage {
    pub fn new(
        preference: Preference,
        remembered: Option<Tier>,
        window: &Window,
        cx: &App,
    ) -> Self {
        let machine = machine(window, cx);
        let governor = Governor::new(preference, machine, remembered);
        Self {
            #[cfg(windows)]
            #[allow(clippy::arc_with_non_send_sync)]
            painter: Arc::new(Painter::new(MapScene::default(), governor.tier().quality())),
            state: MapState::default(),
            governor,
            line: Line::default(),
            flow: None,
            spawn_in: 0.0,
            flights: Vec::new(),
            plugs: std::array::from_fn(|_| Spring::new(MOVE)),
            yaw: Spring::new(LOOK),
            pitch: Spring::new(LOOK),
            spin: 0.0,
            last: None,
            scheduled: false,
            refreshes: 0,
            skipped: 0.0,
            visible: true,
            bounds: Rc::default(),
            log: FrameLog::default(),
        }
    }

    pub fn tier(&self) -> Tier {
        self.governor.tier()
    }

    pub fn is_flat(&self) -> bool {
        #[cfg(windows)]
        let failed = self.painter.failed();
        #[cfg(not(windows))]
        let failed = true;
        failed || self.governor.tier() == Tier::Flat
    }

    pub fn set_preference(
        &mut self,
        preference: Preference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.governor.set_preference(preference);
        self.tier_changed(cx);
        self.wake(window, cx);
    }

    pub fn set_saving_power(&mut self, saving: bool, cx: &mut Context<Self>) {
        if self.governor.set_saving_power(saving) {
            self.tier_changed(cx);
        }
    }

    fn tier_changed(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            self.painter.set_quality(self.governor.tier().quality());
            if self.governor.tier() == Tier::Flat {
                self.painter.release();
            }
        }
        cx.notify();
    }

    pub fn set_line(&mut self, line: Line, window: &mut Window, cx: &mut Context<Self>) {
        if self.line == line {
            return;
        }
        self.line = line;
        self.state.health = line.health;
        self.state.first_link = line.first_link;
        for (index, plug) in self.plugs.iter_mut().enumerate() {
            plug.target = if line.broken == Some(index) { 1.0 } else { 0.0 };
            // While nobody looks no frames run, so there the plug is simply out or in.
            if cx.reduce_motion() || !self.visible {
                plug.jump();
            }
        }
        self.wake(window, cx);
    }

    /// Shows one probe on its way, and adds its time to the screen of the computer.
    pub fn probe(&mut self, ms: Option<f32>, window: &mut Window, cx: &mut Context<Self>) {
        self.state.bars.rotate_left(1);
        // On a scale where 10 ms and 100 ms both look like something.
        self.state.bars[11] = ms.map_or(-1.0, |ms| {
            ((ms.max(1.0).log10() + 0.25) / 2.75).clamp(0.08, 1.0)
        });
        if self.visible && !cx.reduce_motion() && self.flow.is_none() && self.flights.is_empty() {
            let until = self.line.broken.map_or(3.0, |link| link as f32 + 0.985);
            self.flights.push(Flight {
                packet: Packet {
                    at: 0.0,
                    strength: 0.0,
                    health: Health::Good,
                    direction: 1.0,
                },
                until,
                returns: self.line.broken.is_none(),
                fading: false,
            });
        }
        self.wake(window, cx);
    }

    pub fn set_flow(&mut self, flow: Option<Flow>, window: &mut Window, cx: &mut Context<Self>) {
        self.flow = flow;
        self.wake(window, cx);
    }

    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.wake(window, cx);
            } else {
                // No more frames come, so whatever was on its way arrives now.
                self.flights.clear();
                self.plugs.iter_mut().for_each(Spring::jump);
                self.show(window, cx);
            }
        }
    }

    /// The colors changed.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wake(window, cx);
        cx.notify();
    }

    /// How many times the 3D was drawn.
    pub fn painted(&self) -> u64 {
        #[cfg(windows)]
        return self.painter.painted();
        #[cfg(not(windows))]
        0
    }

    pub fn is_idle(&self) -> bool {
        self.flights.is_empty()
    }

    pub fn release(&self) {
        #[cfg(windows)]
        self.painter.release();
    }

    fn look(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if cx.reduce_motion() || self.is_flat() {
            return;
        }
        let bounds = self.bounds.get();
        if bounds.size.width <= px(0.0) {
            return;
        }
        let x = (event.position.x - bounds.center().x) / bounds.size.width;
        let y = (event.position.y - bounds.center().y) / bounds.size.height;
        self.look_at(x, y, window, cx);
    }

    /// Turns the table a little, `x` and `y` from -0.5 to 0.5.
    pub fn look_at(&mut self, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.yaw.target = -x * 0.1;
        self.pitch.target = y * 0.05;
        self.wake(window, cx);
    }

    /// Applies the current state and keeps frames coming while something moves.
    fn wake(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show(window, cx);
        if self.visible && !self.scheduled {
            self.scheduled = true;
            self.last = None;
            cx.on_next_frame(window, Self::frame);
        }
    }

    /// Hands the state to whatever draws it.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        self.state.dark = if theme.dark { 1.0 } else { 0.0 };
        [self.state.accent, self.state.warn, self.state.bad] = theme.scene_colors();
        self.state.unplugged = [0, 1, 2].map(|i| self.plugs[i].state.position.clamp(0.0, 1.0));
        self.state.yaw = self.yaw.state.position;
        self.state.pitch = self.pitch.state.position;
        self.state.packets.clear();
        self.state
            .packets
            .extend(self.flights.iter().map(|f| f.packet));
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
            }
        }
    }

    fn frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scheduled = false;
        if !self.visible {
            return;
        }
        let now = Instant::now();
        let refresh = window
            .refresh_interval(cx)
            .unwrap_or(Duration::from_micros(16_667));
        let refresh = refresh.as_secs_f32() * 1000.0;
        let interval = self.last.map(|last| (now - last).as_secs_f32() * 1000.0);
        self.last = Some(now);
        if let Some(interval) = interval {
            self.measure(interval, refresh, cx);
        }
        // Without a previous frame, one refresh is the best guess. A long stall must not make
        // everything jump.
        self.skipped += interval.unwrap_or(refresh).min(100.0) / 1000.0;
        self.refreshes = self.refreshes.wrapping_add(1);
        let moving = if self
            .refreshes
            .is_multiple_of(self.governor.divisor(refresh))
        {
            let dt = std::mem::take(&mut self.skipped);
            let moving = self.step(dt);
            self.show(window, cx);
            moving
        } else {
            true
        };
        if moving {
            self.scheduled = true;
            cx.on_next_frame(window, Self::frame);
        } else {
            self.last = None;
        }
    }

    fn measure(&mut self, interval: f32, refresh: f32, cx: &mut Context<Self>) {
        #[cfg(windows)]
        {
            if self.painter.failed() && self.governor.tier() != Tier::Flat {
                self.governor.fail();
                self.tier_changed(cx);
                return;
            }
            let Some(cost) = self.painter.take_cost() else {
                return;
            };
            if self.log.on {
                self.log.costs.push(cost);
            }
            if self
                .governor
                .record(Sample {
                    interval,
                    refresh,
                    cost,
                })
                .is_some()
            {
                self.tier_changed(cx);
            }
        }
        #[cfg(not(windows))]
        let _ = (
            interval,
            refresh,
            cx,
            Sample {
                interval,
                refresh,
                cost: 0.0,
            },
        );
    }

    /// Moves everything by `dt` seconds. Returns whether something is still moving.
    fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for plug in &mut self.plugs {
            moving |= plug.step(dt, 0.002);
        }
        moving |= self.yaw.step(dt, 0.0004);
        moving |= self.pitch.step(dt, 0.0004);

        if let Some(flow) = self.flow {
            moving = true;
            self.spawn_in -= dt;
            let ease = flow_ease(flow.mbps);
            if self.spawn_in <= 0.0 && flow.mbps > 0.0 && self.flights.len() < 24 {
                self.spawn_in = 1.3 * (0.06_f32).powf(ease);
                let (at, direction) = if flow.down { (3.0, -1.0) } else { (0.0, 1.0) };
                self.flights.push(Flight {
                    packet: Packet {
                        at,
                        strength: 0.0,
                        health: Health::Good,
                        direction,
                    },
                    until: 3.0 - at,
                    returns: false,
                    fading: false,
                });
            }
        }

        // On a slow line the packets crawl too.
        let pace = self
            .flow
            .map_or(PACE, |flow| PACE * (0.22 + 0.9 * flow_ease(flow.mbps)));
        let mut arrived = 0.0;
        for flight in &mut self.flights {
            let packet = &mut flight.packet;
            if flight.fading {
                packet.strength -= dt / 0.35;
                continue;
            }
            packet.strength = (packet.strength + dt / 0.12).min(1.0);
            packet.at += packet.direction * pace * dt;
            let done = (packet.at - flight.until) * packet.direction >= 0.0;
            if done {
                packet.at = flight.until;
                if flight.until >= 3.0 {
                    arrived += 1.0;
                }
                if flight.returns {
                    flight.returns = false;
                    flight.until = 0.0;
                    packet.direction = -1.0;
                } else {
                    flight.fading = true;
                    if flight.until > 0.0 && flight.until < 3.0 {
                        packet.health = Health::Bad;
                    }
                }
            }
        }
        self.flights
            .retain(|f| f.packet.strength > 0.0 || !f.fading);
        moving |= !self.flights.is_empty();

        // A packet that reaches the globe gives it a little push.
        self.spin = (self.spin + arrived * 0.16) * (-dt * 1.7).exp();
        if self.spin > 0.004 {
            self.state.globe_turn =
                (self.state.globe_turn + self.spin * dt) % std::f32::consts::TAU;
            moving = true;
        } else {
            self.spin = 0.0;
        }
        moving
    }

    /// Where to put the name of each thing, as a share of the width.
    pub fn label_places(&self, width: f32, height: f32) -> [f32; 4] {
        if self.is_flat() {
            let bounds = Bounds::new(point(px(0.), px(0.)), gpui::size(px(width), px(height)));
            flat::PLACES.map(|x| f32::from(flat::place(bounds, x, 0.0).0.x) / width)
        } else {
            map::PLACES.map(|x| map::project(width / height, glam::vec3(x, 0.0, 0.8)).0)
        }
    }
}

/// 0 at 10 kb/s, 1 at a gigabit. Every tenfold step looks the same size, so 0.05, 0.5 and 5 Mb/s
/// are told apart just like 50 and 500.
fn flow_ease(mbps: f32) -> f32 {
    ((mbps.max(1e-4).log10() + 2.0) / 5.0).clamp(0.0, 1.0)
}

fn machine(window: &Window, cx: &App) -> Machine {
    let gpu = window.gpu_specs();
    Machine {
        software_gpu: gpu.is_none_or(|gpu| gpu.is_software_emulated),
        remote_session: crate::sys::is_remote_session(),
        dedicated_memory: crate::sys::dedicated_video_memory(),
        saving_power: cx.power_mode() == gpui::PowerMode::LowPower,
    }
}

impl Render for Stage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bounds = self.bounds.clone();
        let picture = if self.is_flat() {
            let (state, theme) = (self.state.clone(), cx.theme());
            canvas(
                move |area, _, _| bounds.set(area),
                move |area, _, window, _| flat::paint(&state, &theme, area, window),
            )
            .size_full()
            .into_any_element()
        } else {
            #[cfg(windows)]
            {
                let source = gpui::D3d11Surface::new(self.painter.clone());
                div()
                    .size_full()
                    .relative()
                    .child(gpui::surface(source).size_full())
                    .child(
                        canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    )
                    .into_any_element()
            }
            #[cfg(not(windows))]
            div().into_any_element()
        };
        div()
            .id("map")
            .size_full()
            .on_mouse_move(cx.listener(Self::look))
            .child(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_and_fast_lines_look_different_over_the_whole_range() {
        let steps = [0.02, 0.05, 0.1, 0.5, 2.0, 10.0, 50.0, 200.0, 900.0].map(flow_ease);
        assert!(steps.windows(2).all(|s| s[1] - s[0] > 0.05), "{steps:?}");
        assert!(steps[0] > 0.0 && steps[8] < 1.0);
    }
}
