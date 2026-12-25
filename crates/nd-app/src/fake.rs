//! Trouble on demand, together with `--demo`: `--fake offline`, `--fake speed=0.05` and so on.
//! Nobody has a broken line at hand when a screen needs to be looked at.

use crate::model::Model;
use async_channel::Receiver;
use gpui::Context;
use nd_core::{
    Cancel, Error, Grade, Link, LinkCheck, LinkState, QuickCheck, RepairAction, RepairPlan,
    SpeedPhase, SpeedProgress, SpeedResult, ToolId, Verdict, Wifi, WifiUnavailable, now,
};
use std::{future::Future, pin::Pin, time::Duration};

#[derive(Clone, Debug, PartialEq)]
pub enum Fake {
    Verdict(Verdict),
    /// The test runs at this many megabits per second.
    Speed(f32),
    /// The line drops in the middle of a test.
    Drops(f32),
    Wifi(WifiUnavailable),
}

type SpeedJob = (
    Receiver<SpeedProgress>,
    Cancel,
    Pin<Box<dyn Future<Output = Result<SpeedResult, Error>>>>,
);

impl Fake {
    pub fn parse(text: &str) -> Option<Self> {
        let (name, value) = text.split_once('=').unwrap_or((text, ""));
        Some(match name {
            "offline" => Self::Verdict(Verdict::NoInternet),
            "router" => Self::Verdict(Verdict::RouterSilent),
            "cable" => Self::Verdict(Verdict::NoNetwork),
            "dns" => Self::Verdict(Verdict::DnsDown),
            "login" => Self::Verdict(Verdict::LoginPage),
            "unstable" => Self::Verdict(Verdict::UnstableBeyondRouter),
            "speed" => Self::Speed(value.parse().ok()?),
            "drops" => Self::Drops(value.parse().ok()?),
            "no-wifi" => Self::Wifi(WifiUnavailable::NoAdapter),
            "wifi-location" => Self::Wifi(WifiUnavailable::NeedsLocation),
            _ => return None,
        })
    }

    pub fn quick(&self) -> Option<QuickCheck> {
        let verdict = match self {
            Self::Verdict(verdict) => *verdict,
            Self::Speed(_) | Self::Drops(_) | Self::Wifi(_) => return None,
        };
        let gateway = (verdict != Verdict::NoNetwork).then_some([192, 168, 1, 1].into());
        let online = matches!(
            verdict,
            Verdict::DnsDown | Verdict::UnstableBeyondRouter | Verdict::Good
        );
        Some(QuickCheck {
            at: now(),
            gateway,
            router_ms: gateway
                .filter(|_| verdict != Verdict::RouterSilent)
                .map(|_| 1.0),
            internet_ms: online.then_some(if verdict == Verdict::UnstableBeyondRouter {
                86.0
            } else {
                14.0
            }),
            online,
            verdict,
        })
    }

    pub fn plan(&self) -> Option<RepairPlan> {
        let Self::Verdict(verdict) = self else {
            return None;
        };
        let (broken, state, action) = match verdict {
            Verdict::NoNetwork => (0, LinkState::NotConnected, RepairAction::ConnectNetwork),
            Verdict::RouterSilent => (
                1,
                LinkState::Silent,
                RepairAction::Tool(ToolId::RestartAdapter),
            ),
            Verdict::NoInternet => (2, LinkState::NoInternet, RepairAction::OpenRouter),
            Verdict::LoginPage => (2, LinkState::LoginPage, RepairAction::OpenBrowser),
            _ => (
                3,
                LinkState::NamesFail,
                RepairAction::Tool(ToolId::PublicDns),
            ),
        };
        let links = [Link::Adapter, Link::Router, Link::Internet, Link::Dns];
        let checks = links
            .into_iter()
            .enumerate()
            .map(|(i, link)| LinkCheck {
                link,
                state: match i.cmp(&broken) {
                    std::cmp::Ordering::Less => LinkState::Works,
                    std::cmp::Ordering::Equal => state,
                    std::cmp::Ordering::Greater => LinkState::Skipped,
                },
            })
            .collect();
        Some(RepairPlan {
            checks,
            verdict: *verdict,
            action: Some(action),
        })
    }

    pub fn wifi(&self) -> Option<Wifi> {
        if let Self::Wifi(why) = self {
            Some(Wifi::Unavailable(*why))
        } else {
            None
        }
    }

    pub fn touches_speed(&self) -> bool {
        match self {
            Self::Verdict(verdict) => {
                self.quick().is_some_and(|q| !q.online) && *verdict != Verdict::Good
            }
            Self::Speed(_) | Self::Drops(_) => true,
            Self::Wifi(_) => false,
        }
    }

    pub fn speed_test(&self, cx: &Context<Model>) -> SpeedJob {
        let (report, steps) = async_channel::unbounded();
        let stop = Cancel::default();
        let stopped = stop.clone();
        let timer = cx.background_executor().clone();
        let fake = self.clone();
        let job = async move {
            let (mbps, drops) = match fake {
                Self::Speed(mbps) => (mbps, false),
                Self::Drops(mbps) => (mbps, true),
                Self::Verdict(_) | Self::Wifi(_) => {
                    timer.timer(Duration::from_millis(2_500)).await;
                    drop(report);
                    return Err(Error::Offline);
                }
            };
            // A slow line needs more time for a number worth showing.
            let long = if mbps < 1.0 { 15_000 } else { 6_000 };
            for (phase, total_ms, peak) in [
                (SpeedPhase::Latency, 1_000, 0.0),
                (SpeedPhase::Download, long, mbps),
                (SpeedPhase::Upload, long, mbps * 0.6),
            ] {
                let mut bytes = 0.0;
                for tick in 0..=total_ms / 100 {
                    let lost = drops && phase == SpeedPhase::Download && tick > 40;
                    if stopped.is_cancelled() || lost {
                        return match phase {
                            SpeedPhase::Latency => Err(Error::Cancelled),
                            _ => Ok(SpeedResult {
                                at: now(),
                                download_mbps: mbps,
                                upload_mbps: None,
                                idle_ms: Some(48.0),
                                download_ms: Some(640.0),
                                upload_ms: None,
                                bufferbloat_ms: None,
                                grade: None,
                                interrupted: true,
                            }),
                        };
                    }
                    let i = tick as f32;
                    let now = peak * (1.0 - (-i / 8.0).exp()) * (1.0 + 0.12 * (i / 3.7).sin());
                    bytes += f64::from(now) * 1e6 / 8.0 / 10.0;
                    let step = SpeedProgress {
                        phase,
                        mbps: now,
                        bytes: bytes as u64,
                        elapsed_ms: tick * 100,
                        total_ms,
                    };
                    report.try_send(step).ok();
                    timer.timer(Duration::from_millis(100)).await;
                }
            }
            Ok(SpeedResult {
                at: now(),
                download_mbps: mbps,
                upload_mbps: Some(mbps * 0.6),
                idle_ms: Some(48.0),
                download_ms: Some(640.0),
                upload_ms: Some(910.0),
                bufferbloat_ms: Some(862.0),
                grade: Some(Grade::F),
                interrupted: false,
            })
        };
        // The steps are read while the job runs, so it needs a task of its own.
        let task = cx.foreground_executor().spawn(job);
        (steps, stop, Box::pin(task))
    }
}
