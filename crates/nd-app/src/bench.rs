//! `--bench MODE:SECONDS:FILE` plays one kind of use and writes how regular the frames were.
//! Modes: idle, probes, flow, look, scroll, tabs.

use crate::{model::Screen, scene::stage::Flow, shell::Shell};
use gpui::{Context, Window, point, px};
use serde_json::json;
use std::{path::PathBuf, time::Instant};

#[derive(Clone, Debug)]
pub struct Plan {
    pub mode: String,
    pub seconds: f32,
    pub file: PathBuf,
}

impl Plan {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, ':');
        Some(Self {
            mode: parts.next()?.into(),
            seconds: parts.next()?.parse().ok()?,
            file: parts.next()?.into(),
        })
    }
}

/// Time for the first pictures, before anything is counted.
const SETTLE: f32 = 1.5;

pub struct Bench {
    plan: Plan,
    opened: Instant,
    last: Option<Instant>,
    intervals: Vec<f32>,
    began: Option<(f64, f64)>,
    painted: u64,
    tabs: usize,
}

impl Bench {
    pub fn new(plan: Plan) -> Self {
        Self {
            plan,
            opened: Instant::now(),
            last: None,
            intervals: Vec::new(),
            began: None,
            painted: 0,
            tabs: 0,
        }
    }

    pub fn start(window: &mut Window, cx: &mut Context<Shell>) {
        cx.on_next_frame(window, |shell, window, cx| {
            if shell.bench.as_ref().is_some_and(|b| b.plan.mode == "idle") {
                Self::idle(window, cx);
            } else {
                Self::frame(shell, window, cx);
            }
        });
    }

    /// Asks for no frames at all: the point is that nothing happens.
    fn idle(window: &mut Window, cx: &mut Context<Shell>) {
        cx.spawn_in(window, async move |this, cx| {
            let seconds =
                this.read_with(cx, |s, _| s.bench.as_ref().map_or(1.0, |b| b.plan.seconds))?;
            cx.background_executor()
                .timer(std::time::Duration::from_secs_f32(SETTLE + 2.0))
                .await;
            this.update_in(cx, |shell, _, cx| {
                let painted = shell.stage.read(cx).painted();
                if let Some(bench) = &mut shell.bench {
                    bench.began = Some((crate::sys::unix_ms(), crate::sys::cpu_ms()));
                    bench.painted = painted;
                }
            })?;
            cx.background_executor()
                .timer(std::time::Duration::from_secs_f32(seconds))
                .await;
            this.update_in(cx, |shell, window, cx| Self::finish(shell, window, cx))
        })
        .detach();
    }

    fn frame(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
        let now = Instant::now();
        let painted = shell.stage.read(cx).painted();
        let Some(bench) = &mut shell.bench else {
            return;
        };
        let time = bench.opened.elapsed().as_secs_f32();
        let mode = bench.plan.mode.clone();
        if time > SETTLE {
            if bench.began.is_none() {
                bench.began = Some((crate::sys::unix_ms(), crate::sys::cpu_ms()));
                bench.painted = painted;
                shell.stage.update(cx, |s, _| s.log.on = true);
            } else if let Some(last) = bench.last {
                bench.intervals.push((now - last).as_secs_f32() * 1000.0);
            }
            bench.last = Some(now);
        }
        if time > SETTLE + bench.plan.seconds {
            Self::finish(shell, window, cx);
            return;
        }
        match mode.as_str() {
            // The real test reports ten times per second.
            "flow" if (time * 10.0) as usize != bench.tabs => {
                bench.tabs = (time * 10.0) as usize;
                let flow = Flow {
                    mbps: 300.0,
                    down: true,
                };
                shell.stage.update(cx, |s, cx| {
                    s.set_visible(true, window, cx);
                    s.set_flow(Some(flow), window, cx);
                });
            }
            "look" => shell.stage.update(cx, |s, cx| {
                s.set_visible(true, window, cx);
                s.look_at(
                    (time * 1.3).sin() * 0.45,
                    (time * 0.9).cos() * 0.4,
                    window,
                    cx,
                );
            }),
            "probes" => {
                shell.stage.update(cx, |s, cx| {
                    s.set_visible(true, window, cx);
                    if s.is_idle() {
                        s.probe(Some(14.0), window, cx);
                    }
                });
            }
            "scroll" => {
                shell.page.update(cx, |page, cx| {
                    let most = f32::from(page.scroll.max_offset().y).abs();
                    let place = (1.0 - (time * 1.6).cos()) / 2.0 * most;
                    page.scroll.set_offset(point(px(0.), px(-place)));
                    cx.notify();
                });
            }
            "tabs" => {
                let tab = (time / 0.6) as usize;
                if let Some(bench) = &mut shell.bench
                    && bench.tabs != tab
                {
                    bench.tabs = tab;
                    let screen = Screen::ALL[tab % Screen::ALL.len()];
                    shell.model.update(cx, |m, cx| m.go(screen, cx));
                }
            }
            _ => {}
        }
        cx.on_next_frame(window, Self::frame);
    }

    fn finish(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
        let (painted, tier, flat, costs) = {
            let stage = shell.stage.read(cx);
            (
                stage.painted(),
                stage.tier(),
                stage.is_flat(),
                stage.log.costs.clone(),
            )
        };
        let refresh = window
            .refresh_interval(cx)
            .map(|r| r.as_secs_f64() * 1000.0);
        let gpu = window
            .gpu_specs()
            .map(|g| (g.device_name, g.is_software_emulated));
        let Some(bench) = shell.bench.take() else {
            return;
        };
        let (from, cpu) = bench.began.unwrap_or_default();
        let to = crate::sys::unix_ms();
        let result = json!({
            "mode": bench.plan.mode,
            "from_ms": from,
            "to_ms": to,
            "cpu_pct_of_core": (crate::sys::cpu_ms() - cpu) / (to - from).max(1.0) * 100.0,
            "refresh_ms": refresh,
            "intervals": bench.intervals,
            "costs": costs,
            "painted": painted - bench.painted,
            "tier": tier,
            "flat": flat,
            "gpu": gpu,
            "ready_ms": crate::sys::since_start_ms(bench.opened),
            "private_mb": crate::sys::private_mb(),
        });
        std::fs::write(&bench.plan.file, result.to_string()).ok();
        cx.quit();
    }
}
