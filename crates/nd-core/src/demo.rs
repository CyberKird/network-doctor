//! Made-up but coherent data, with the timing of the real thing.

use std::{
    f32::consts::TAU,
    net::{IpAddr, Ipv4Addr},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use async_channel::{Receiver, Sender};

use crate::{
    Job,
    job::{Worker, spawn},
    types::*,
};

const ROUTER: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 1);
const MINUTE: Millis = 60_000;
const HOUR: Millis = 60 * MINUTE;
const DAY: Millis = 24 * HOUR;

struct State {
    settings: Settings,
    autostart: bool,
    password: Option<String>,
    adapters: Vec<Adapter>,
    imported: bool,
    subscribers: Vec<Sender<Event>>,
}

pub struct Demo {
    state: Arc<Mutex<State>>,
}

fn pause<P>(cx: &Worker<P>, ms: u64) -> Result<(), Error> {
    cx.sleep(Duration::from_millis(ms))
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Smooth variation that is the same on every run.
fn wave(i: usize, base: f32, swing: f32) -> f32 {
    let i = i as f32;
    base + swing * ((i / 17.0 * TAU).sin() * 0.6 + (i / 5.3 * TAU).sin() * 0.4)
}

fn round1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

impl Demo {
    pub fn new() -> Self {
        let adapter = |id: &str, name: &str, description: &str, kind, status| Adapter {
            id: AdapterId(id.into()),
            name: name.into(),
            description: description.into(),
            kind,
            status,
            link_bps: None,
            boosted: false,
            only_connection: false,
        };
        use {AdapterKind::*, AdapterStatus::*};
        let ethernet = Adapter {
            link_bps: Some(1_000_000_000),
            only_connection: true,
            ..adapter("demo-1", "Ethernet", "Intel Ethernet Connection I219-V", Ethernet, Connected)
        };
        let wifi = adapter("demo-2", "Wi-Fi", "Intel Wi-Fi 6 AX201 160MHz", Wifi, Disconnected);
        let usb = adapter("demo-3", "Ethernet 2", "Realtek USB GbE Family Controller", Ethernet, Disabled);

        let mut settings = Settings::default();
        settings.monitor.enabled = true;
        Self {
            state: Arc::new(Mutex::new(State {
                settings,
                autostart: false,
                password: Some("demo-password".into()),
                adapters: vec![ethernet, wifi, usb],
                imported: false,
                subscribers: Vec::new(),
            })),
        }
    }

    pub fn events(&self) -> Receiver<Event> {
        let (tx, rx) = async_channel::unbounded();
        lock(&self.state).subscribers.push(tx);
        rx
    }

    fn send(state: &Mutex<State>, event: Event) {
        lock(state).subscribers.retain(|s| s.try_send(event.clone()).is_ok());
    }

    pub fn settings(&self) -> Settings {
        lock(&self.state).settings.clone()
    }

    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        let mut state = lock(&self.state);
        change(&mut state.settings);
        state.settings.clone()
    }

    pub fn autostart(&self) -> bool {
        lock(&self.state).autostart
    }

    pub fn set_autostart(&self, on: bool) -> Result<(), Error> {
        lock(&self.state).autostart = on;
        Ok(())
    }

    fn password(state: &Mutex<State>) -> Password {
        lock(state).password.clone().map_or(Password::None, Password::Saved)
    }

    pub fn router_access(&self) -> Job<RouterAccess> {
        let state = self.state.clone();
        spawn("demo", move |cx| {
            pause(cx, 60)?;
            Ok(RouterAccess { gateway: ROUTER, password: Self::password(&state) })
        })
    }

    pub fn router_password(&self) -> Job<Password> {
        let state = self.state.clone();
        spawn("demo", move |_| Ok(Self::password(&state)))
    }

    pub fn set_router_password(&self, password: Option<String>) -> Job<()> {
        let state = self.state.clone();
        spawn("demo", move |_| {
            lock(&state).password = password;
            Ok(())
        })
    }

    pub fn quick_check(&self) -> Job<QuickCheck> {
        spawn("demo", |cx| {
            pause(cx, 400)?;
            Ok(QuickCheck {
                at: now(),
                gateway: Some(ROUTER),
                router_ms: Some(1.0),
                internet_ms: Some(14.0),
                online: true,
                verdict: Verdict::Good,
            })
        })
    }

    pub fn diagnose(&self) -> Job<Diagnosis, DiagnosisStep> {
        spawn("demo", |cx| {
            let interfaces = vec![InterfaceInfo {
                name: "Ethernet".into(),
                description: "Intel Ethernet Connection I219-V".into(),
                mac: Some("02:00:5e:10:00:01".into()),
                addresses: vec![
                    (Ipv4Addr::new(192, 168, 1, 23).into(), 24),
                    ("2001:db8::23".parse().expect("a valid address"), 64),
                ],
                gateways: vec![ROUTER.into()],
                dns: vec![ROUTER.into()],
                dhcp: Some(true),
            }];
            pause(cx, 120)?;
            cx.report(DiagnosisStep::IpConfig(interfaces.clone()));
            cx.report(DiagnosisStep::Dns { works: true });
            let mut readings = Vec::new();
            for (target, address, ms, jitter_ms) in [
                (Target::Router, ROUTER, 1.0, 0.2),
                (Target::Cloudflare, Ipv4Addr::new(1, 1, 1, 1), 13.6, 0.8),
                (Target::Google, Ipv4Addr::new(8, 8, 8, 8), 15.2, 1.1),
                (Target::Website, Ipv4Addr::new(142, 250, 184, 206), 16.4, 1.9),
            ] {
                pause(cx, 700)?;
                let reading =
                    Reading { target, address: Some(address.into()), ms: Some(ms), loss_pct: 0.0, jitter_ms };
                cx.report(DiagnosisStep::Reading(reading));
                readings.push(reading);
            }
            Ok(Diagnosis {
                at: now(),
                gateway: Some(ROUTER),
                readings,
                dns_works: true,
                online: true,
                verdict: Verdict::Good,
                interfaces,
            })
        })
    }

    pub fn dns_benchmark(&self) -> Job<Vec<DnsRow>, DnsRow> {
        spawn("demo", |cx| {
            let row = |provider, server: [u8; 4], ms, current| DnsRow {
                provider,
                server: IpAddr::from(server),
                ms: Some(ms),
                current,
            };
            let rows = vec![
                row(DnsProvider::Cloudflare, [1, 1, 1, 1], 14.1, false),
                row(DnsProvider::Google, [8, 8, 8, 8], 17.8, false),
                row(DnsProvider::Quad9, [9, 9, 9, 9], 21.3, false),
                row(DnsProvider::System, ROUTER.octets(), 38.0, true),
                row(DnsProvider::OpenDns, [208, 67, 222, 222], 44.9, false),
            ];
            for row in &rows {
                pause(cx, 250)?;
                cx.report(*row);
            }
            Ok(rows)
        })
    }

    pub fn plan_repair(&self) -> Job<RepairPlan, LinkCheck> {
        spawn("demo", |cx| {
            let mut checks = Vec::new();
            for (link, state) in [
                (Link::Adapter, LinkState::Works),
                (Link::Router, LinkState::Works),
                (Link::Internet, LinkState::Works),
                (Link::Dns, LinkState::NamesFail),
            ] {
                pause(cx, 500)?;
                let check = LinkCheck { link, state };
                cx.report(check);
                checks.push(check);
            }
            Ok(RepairPlan {
                checks,
                verdict: Verdict::DnsDown,
                action: Some(RepairAction::Tool(ToolId::PublicDns)),
            })
        })
    }

    pub fn speed_test(&self) -> Job<SpeedResult, SpeedProgress> {
        spawn("demo", |cx| {
            let result = SpeedResult {
                at: now(),
                download_mbps: 409.0,
                upload_mbps: Some(47.6),
                idle_ms: Some(14.0),
                download_ms: Some(33.0),
                upload_ms: Some(52.0),
                bufferbloat_ms: Some(38.0),
                grade: Some(Grade::B),
                interrupted: false,
            };
            for (phase, total_ms, peak) in [
                (SpeedPhase::Latency, 1_000, 0.0),
                (SpeedPhase::Download, 6_000, 412.0),
                (SpeedPhase::Upload, 6_000, 48.0),
            ] {
                let mut bytes = 0.0;
                let mut so_far = peak * 0.1;
                for i in 0..=total_ms / 100 {
                    let ramp = 1.0 - (-(i as f32) / 6.0).exp();
                    let mbps = peak * ramp * wave(i as usize, 1.0, 0.03);
                    bytes += f64::from(mbps) * 1e6 / 8.0 / 10.0;
                    let elapsed_ms = i * 100;
                    cx.report(SpeedProgress { phase, mbps, bytes: bytes as u64, elapsed_ms, total_ms });
                    if let Err(e) = pause(cx, 100) {
                        // As in the real test, what was measured stays.
                        return match phase {
                            SpeedPhase::Latency => Err(e),
                            SpeedPhase::Download => Ok(SpeedResult {
                                download_mbps: so_far,
                                upload_mbps: None,
                                upload_ms: None,
                                interrupted: true,
                                ..result
                            }),
                            SpeedPhase::Upload => {
                                Ok(SpeedResult { upload_mbps: Some(so_far), interrupted: true, ..result })
                            }
                        };
                    }
                    so_far = mbps;
                }
            }
            Ok(result)
        })
    }

    pub fn wifi(&self, scan: bool) -> Job<Wifi> {
        spawn("demo", move |cx| {
            pause(cx, if scan { 2_500 } else { 80 })?;
            let network = |ssid: &str, n: u8, signal_pct: u8, band, channel, own| WifiNetwork {
                ssid: ssid.into(),
                bssid: format!("02:00:5e:20:00:{n:02x}"),
                signal_pct,
                rssi_dbm: Some(i32::from(signal_pct) / 2 - 100),
                band,
                channel,
                own,
            };
            Ok(Wifi::Available {
                link: Some(WifiLink {
                    ssid: "Home".into(),
                    bssid: "02:00:5e:20:00:01".into(),
                    signal_pct: 82,
                    band: Band::Ghz2,
                    channel: 6,
                    generation: Some(6),
                    down_mbps: Some(286.0),
                    up_mbps: Some(286.0),
                }),
                networks: vec![
                    network("Home", 1, 82, Band::Ghz2, 6, true),
                    network("Neighbour 1", 2, 64, Band::Ghz2, 6, false),
                    network("Neighbour 2", 3, 51, Band::Ghz2, 1, false),
                    network("Neighbour 1", 4, 47, Band::Ghz5, 36, false),
                    network("", 5, 33, Band::Ghz2, 5, false),
                    network("Café", 6, 21, Band::Ghz5, 100, false),
                ],
                advice: Some(WifiAdvice::BetterChannel { current: 6, suggested: 11 }),
            })
        })
    }

    pub fn history(&self, range: Range) -> Job<History> {
        spawn("demo", move |_| {
            let (step, count) = match range {
                Range::Day => (10 * MINUTE, 144),
                Range::Week => (HOUR, 168),
                Range::Month => (3 * HOUR, 240),
                Range::Year => (DAY, 365),
            };
            let start = now() / step * step - step * count as Millis;
            let at = |i: usize| start + step * i as Millis;
            // Evenings are slower, and there is one gap where the computer was off.
            let latency = (0..count).map(|i| {
                let on = !(count / 3..count / 3 + count / 16).contains(&i);
                let busy = if i % 24 > 18 { 9.0 } else { 0.0 };
                LatencyPoint {
                    at: at(i),
                    router_ms: on.then(|| round1(wave(i, 1.4, 0.5))),
                    internet_ms: on.then(|| round1(wave(i, 15.0 + busy, 2.5))),
                    loss_pct: on.then_some(if i % 71 == 70 { 12.0 } else { 0.0 }),
                }
            });
            let mut speed = Vec::new();
            for i in (0..count).step_by(6) {
                let mut add = |source, mbps, upload_mbps| {
                    let download_mbps = round1(mbps);
                    speed.push(SpeedPoint { at: at(i), source, download_mbps, upload_mbps });
                };
                add(SpeedSource::MonitorV4, wave(i, 180.0, 40.0), None);
                add(SpeedSource::MonitorV6, wave(i + 9, 195.0, 30.0), None);
                if i % 48 == 24 {
                    add(SpeedSource::Test, wave(i, 405.0, 20.0), Some(47.6));
                }
            }
            Ok(History { latency: latency.collect(), speed })
        })
    }

    pub fn tools(&self) -> Vec<Tool> {
        crate::repair::tools()
    }

    pub fn run_tool(&self, _id: ToolId) -> Job<()> {
        spawn("demo", |cx| pause(cx, 1_800))
    }

    pub fn adapters(&self) -> Job<Vec<Adapter>> {
        let state = self.state.clone();
        spawn("demo", move |cx| {
            pause(cx, 60)?;
            Ok(lock(&state).adapters.clone())
        })
    }

    fn change_adapter<T: Send + 'static>(
        &self,
        id: AdapterId,
        outcome: T,
        change: impl FnOnce(&mut Adapter) + Send + 'static,
    ) -> Job<T> {
        let state = self.state.clone();
        spawn("demo", move |cx| {
            pause(cx, 1_500)?;
            let mut state = lock(&state);
            let adapter = state.adapters.iter_mut().find(|a| a.id == id);
            change(adapter.ok_or(Error::AdapterMissing)?);
            Ok(outcome)
        })
    }

    pub fn set_adapter_enabled(&self, id: AdapterId, on: bool) -> Job<()> {
        self.change_adapter(id, (), move |a| {
            a.status = if on { AdapterStatus::Disconnected } else { AdapterStatus::Disabled };
            a.link_bps = None;
        })
    }

    pub fn boost(&self, id: AdapterId) -> Job<BoostOutcome> {
        self.change_adapter(id, BoostOutcome { changed: 4, refused: 0 }, |a| a.boosted = true)
    }

    pub fn revert_boost(&self, id: AdapterId) -> Job<BoostOutcome> {
        self.change_adapter(id, BoostOutcome { changed: 4, refused: 0 }, |a| a.boosted = false)
    }

    fn status(enabled: bool) -> MonitorStatus {
        if !enabled {
            return MonitorStatus::default();
        }
        let at = now();
        let hop = |number, address: [u8; 4], ms| Hop {
            number,
            address: address.into(),
            loss_pct: 0.0,
            ms: Some(ms),
        };
        MonitorStatus {
            running: true,
            state: MonitorState::Ok,
            since: Some(at - 5 * HOUR),
            sample: Some(Sample {
                at,
                state: MonitorState::Ok,
                home: true,
                gateway: Some(ROUTER),
                vpn: false,
                v4: StackReading { loss_pct: 0.0, ms: Some(14.3), mbps: None },
                v6: Some(StackReading { loss_pct: 0.0, ms: Some(13.1), mbps: None }),
                router_loss_pct: 0.0,
                router_ms: Some(1.0),
                dns_router_ms: Some(18.0),
                dns_public_ms: Some(15.0),
                hops: vec![hop(2, [203, 0, 113, 1], 8.2), hop(3, [198, 51, 100, 7], 11.9)],
                segment: None,
                probe: ProbeKind::Ping,
            }),
            speed: Some(MeasuredSpeed { at: at - 4 * MINUTE, v4: Some(182.0), v6: Some(201.0) }),
            measuring: false,
            data_today_mb: 64.0,
            home: Some(ROUTER),
            warning: None,
        }
    }

    pub fn monitor(&self) -> MonitorStatus {
        Self::status(lock(&self.state).settings.monitor.enabled)
    }

    pub fn check_monitor_now(&self) {
        let state = self.state.clone();
        let job: Job<()> = spawn("demo", move |cx| {
            let enabled = lock(&state).settings.monitor.enabled;
            let busy = MonitorStatus { measuring: true, ..Self::status(enabled) };
            Self::send(&state, Event::Monitor(busy));
            pause(cx, 1_800)?;
            Self::send(&state, Event::Monitor(Self::status(enabled)));
            Ok(())
        });
        drop(job);
    }

    pub fn use_as_home(&self) -> Job<()> {
        spawn("demo", |cx| pause(cx, 100))
    }

    fn outage_list() -> Vec<Outage> {
        let at = now();
        let outage = |ago: Millis, minutes: Millis, state, segment| Outage {
            start: at - ago,
            end: Some(at - ago + minutes * MINUTE),
            state,
            segment,
            vpn: false,
        };
        vec![
            outage(5 * HOUR + 12 * MINUTE, 12, MonitorState::Down, Some(Segment::FirstHop)),
            outage(DAY + 3 * HOUR, 47, MonitorState::Dslite, None),
            outage(3 * DAY, 4, MonitorState::Loss, Some(Segment::Provider)),
            outage(9 * DAY, 96, MonitorState::Slow, None),
        ]
    }

    pub fn outages(&self) -> Job<Vec<Outage>> {
        spawn("demo", |_| Ok(Self::outage_list()))
    }

    pub fn report(&self, days: u32) -> Job<Report> {
        spawn("demo", move |cx| {
            pause(cx, 100)?;
            let to = now();
            let from = to - Millis::from(days) * DAY;
            let mut outages: Vec<_> = Self::outage_list().into_iter().filter(|o| o.start >= from).collect();
            outages.reverse();
            let outage_ms: i64 = outages.iter().filter_map(|o| Some(o.end? - o.start)).sum();
            let measured_ms = (to - from) * 6 / 10;
            let stats = |min, median, max| Some(SpeedStats { tests: 612, min, median, max });
            Ok(Report {
                from,
                to,
                uptime_pct: Some(100.0 * (1.0 - outage_ms as f32 / measured_ms as f32)),
                measured_ms,
                outage_ms,
                outages,
                speed_v4: stats(0.9, 178.0, 241.0),
                speed_v6: stats(38.0, 196.0, 244.0),
            })
        })
    }

    pub fn export_log(&self) -> Job<PathBuf> {
        spawn("demo", |_| Err(Error::Unsupported))
    }

    pub fn can_import_net_watch(&self) -> bool {
        !lock(&self.state).imported
    }

    pub fn import_net_watch(&self) -> Job<Imported> {
        let state = self.state.clone();
        spawn("demo", move |cx| {
            pause(cx, 900)?;
            lock(&state).imported = true;
            Ok(Imported { rows: 24_310, outages: 17 })
        })
    }

    pub fn check_update(&self) -> Job<Option<Update>> {
        spawn("demo", |cx| {
            pause(cx, 700)?;
            Ok(Some(Update {
                version: "5.1.0".into(),
                installable: true,
                page: "https://github.com/CyberKird/network-doctor/releases".into(),
            }))
        })
    }

    pub fn download_update(&self, _update: &Update) -> Job<PathBuf, DownloadProgress> {
        spawn("demo", |cx| {
            for percent in 0..=100 {
                cx.report(percent);
                pause(cx, 30)?;
            }
            Err(Error::Unsupported)
        })
    }
}
