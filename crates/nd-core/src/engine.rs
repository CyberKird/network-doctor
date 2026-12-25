use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use async_channel::{Receiver, Sender};

use crate::{
    Job, autostart, boost,
    demo::Demo,
    diagnose, dns,
    history::Recorder,
    job::spawn,
    log,
    monitor::{self, Control, Records, Tracker},
    repair::{self, Op},
    secret, speed,
    store::{self, Home, Private},
    sys,
    types::*,
    update,
};

#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    /// Where to keep settings, logs and history. None is the normal place.
    pub data_dir: Option<PathBuf>,
}

/// Call first thing in `main`. Repairs that need administrator rights run this
/// same program again, elevated, with a hidden argument. For such a run it does
/// the work and returns the exit code to end the process with.
pub fn elevated_entry() -> Option<i32> {
    sys::elevated_entry()
}

/// Cheap to clone; all clones share one engine. No method blocks: whatever can
/// take more than a moment is a `Job`.
#[derive(Clone)]
pub struct Engine(Inner);

#[derive(Clone)]
enum Inner {
    Real(Arc<Core>),
    Demo(Arc<Demo>),
}

enum Chore {
    SaveSettings,
    NetworkChanged,
    /// Answered once everything before it is done.
    Finish(mpsc::Sender<()>),
}

pub(crate) struct Core {
    dir: PathBuf,
    settings: RwLock<Settings>,
    private: Mutex<Private>,
    history: Mutex<Recorder>,
    tracker: Mutex<Tracker>,
    records: Mutex<Records>,
    status: Mutex<MonitorStatus>,
    subscribers: Mutex<Vec<Sender<Event>>>,
    pub control: Control,
    monitor: Mutex<Option<JoinHandle<()>>>,
    /// Held by the monitor that is running, so that there is never a second one.
    monitor_turn: Mutex<()>,
    pub speed_test_running: AtomicBool,
    /// Boosting and repairing one at a time: two at once would undo each other.
    repairing: Mutex<()>,
    chores: mpsc::Sender<Chore>,
    network: Mutex<Option<sys::NetworkWatch>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Core {
    fn start(options: StartOptions) -> Arc<Self> {
        let own_dir = options.data_dir.is_none();
        let dir = options.data_dir.unwrap_or_else(store::default_dir);
        log::init(dir.join("logs"));

        let saved = store::load::<Settings>(&dir.join("settings.json"));
        let private = store::load::<Private>(&dir.join("data.json"));
        let first_start = saved.is_none() && private.is_none();
        let migrated = (first_start && own_dir).then(|| store::migrate(&store::electron_dir()?)).flatten();
        let (settings, private) = match migrated {
            Some((settings, private)) => {
                if let Err(e) = store::save(&dir.join("data.json"), &private) {
                    log::line("migration", &e.to_string());
                }
                (settings, private)
            }
            None => (saved.unwrap_or_default(), private.unwrap_or_default()),
        };

        let (chores, inbox) = mpsc::channel();
        let core = Arc::new(Self {
            settings: RwLock::new(store::sanitize(settings)),
            private: Mutex::new(private),
            history: Mutex::new(Recorder::new(&dir)),
            tracker: Mutex::new(Tracker::open(dir.join("outages.json"))),
            records: Mutex::new(Records::new(&dir)),
            status: Mutex::default(),
            subscribers: Mutex::default(),
            control: Control::default(),
            monitor: Mutex::default(),
            monitor_turn: Mutex::default(),
            speed_test_running: AtomicBool::new(false),
            repairing: Mutex::default(),
            chores: chores.clone(),
            network: Mutex::default(),
            dir,
        });
        let weak = Arc::downgrade(&core);
        let _ = thread::Builder::new().name("nd-engine".into()).spawn(move || {
            if let Some(core) = weak.upgrade() {
                core.history().compact(now());
            }
            housekeeping(&weak, &inbox);
        });
        *lock(&core.network) = Some(sys::watch_network(move || {
            let _ = chores.send(Chore::NetworkChanged);
        }));
        if first_start {
            core.chore(Chore::SaveSettings);
        }
        core.apply_monitor(core.settings().monitor.enabled);
        core
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn private(&self) -> MutexGuard<'_, Private> {
        lock(&self.private)
    }

    pub fn history(&self) -> MutexGuard<'_, Recorder> {
        lock(&self.history)
    }

    pub fn tracker(&self) -> MutexGuard<'_, Tracker> {
        lock(&self.tracker)
    }

    pub fn records(&self) -> MutexGuard<'_, Records> {
        lock(&self.records)
    }

    /// On disk first: nothing may be called saved that is not.
    pub fn change_private(&self, change: impl FnOnce(&mut Private)) -> Result<(), Error> {
        let mut current = self.private();
        let mut next = current.clone();
        change(&mut next);
        store::save(&self.dir.join("data.json"), &next).map_err(|e| {
            log::line("data", &e.to_string());
            Error::Disk
        })?;
        *current = next;
        Ok(())
    }

    pub fn send(&self, event: Event) {
        lock(&self.subscribers).retain(|s| s.try_send(event.clone()).is_ok());
    }

    pub fn status(&self, change: impl FnOnce(&mut MonitorStatus)) {
        change(&mut lock(&self.status));
    }

    /// Changes the status and tells everyone.
    pub fn publish(&self, change: impl FnOnce(&mut MonitorStatus)) {
        let home = self.private().home.as_ref().map(|h| h.gateway);
        let status = {
            let mut status = lock(&self.status);
            change(&mut status);
            status.home = home;
            status.clone()
        };
        self.send(Event::Monitor(status));
    }

    fn chore(&self, chore: Chore) {
        let _ = self.chores.send(chore);
    }

    fn save_settings(&self) {
        if let Err(e) = store::save(&self.dir.join("settings.json"), &self.settings()) {
            log::line("settings", &e.to_string());
            self.send(Event::SettingsNotSaved);
        }
    }

    fn apply_monitor(self: &Arc<Self>, enabled: bool) {
        let mut running = lock(&self.monitor);
        match (enabled, running.is_some()) {
            (true, false) => {
                let cancel = self.control.start();
                self.status(|s| *s = MonitorStatus { running: true, ..MonitorStatus::default() });
                let core = self.clone();
                *running = thread::Builder::new()
                    .name("nd-monitor".into())
                    .spawn(move || {
                        // One that was just told to stop may still be finishing its last check.
                        let _turn = lock(&core.monitor_turn);
                        monitor::run(&core, cancel);
                    })
                    .ok();
            }
            (false, true) => {
                self.control.stop();
                // It may be in the middle of a check, which is not worth waiting for here.
                let thread = running.take();
                let core = self.clone();
                thread::spawn(move || {
                    let _ = thread.map(JoinHandle::join);
                    if lock(&core.monitor).is_none() {
                        core.publish(|s| *s = MonitorStatus::default());
                    }
                });
            }
            _ => self.control.settings_changed(),
        }
    }

    fn shutdown(&self) {
        *lock(&self.network) = None;
        self.control.stop();
        let thread = lock(&self.monitor).take();
        if let Some(thread) = thread {
            // Long enough for a check, not for a download that crawls. What counts is written below anyway.
            for _ in 0..30 {
                if thread.is_finished() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            if !thread.is_finished() {
                self.records().flush();
                self.tracker().stop();
            }
        }
        self.history().flush();
        let (tx, rx) = mpsc::channel();
        self.chore(Chore::Finish(tx));
        let _ = rx.recv_timeout(Duration::from_secs(2));
    }
}

/// One thread that sleeps until something is to be done. It gathers what comes
/// in quick succession: a slider being dragged, a network coming up in steps.
fn housekeeping(core: &std::sync::Weak<Core>, inbox: &mpsc::Receiver<Chore>) {
    let mut next = inbox.recv();
    while let Ok(chore) = next {
        let (mut save, mut network, mut finish) = (false, false, None);
        let mut take = |chore| match chore {
            Chore::SaveSettings => save = true,
            Chore::NetworkChanged => network = true,
            Chore::Finish(done) => finish = Some(done),
        };
        let quiet = if matches!(chore, Chore::SaveSettings) { 300 } else { 1200 };
        let urgent = matches!(chore, Chore::Finish(_));
        take(chore);
        if !urgent {
            // Bounded, because some networks never come to rest.
            for _ in 0..20 {
                let Ok(more) = inbox.recv_timeout(Duration::from_millis(quiet)) else { break };
                let last = matches!(more, Chore::Finish(_));
                take(more);
                if last {
                    break;
                }
            }
        }
        let Some(core) = core.upgrade() else { return };
        if save {
            core.save_settings();
        }
        if network {
            core.send(Event::NetworkChanged);
            core.control.network_changed();
        }
        if let Some(done) = finish {
            let _ = done.send(());
        }
        drop(core);
        next = inbox.recv();
    }
}

/// Clears the flag even if the test panics.
struct Running<'a>(&'a AtomicBool);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Relaxed);
    }
}

impl Core {
    fn password(&self) -> Password {
        match self.private().password.clone() {
            None => Password::None,
            Some(kept) => secret::load(&kept).map_or(Password::Unreadable, Password::Saved),
        }
    }

    fn set_password(&self, password: Option<String>) -> Result<(), Error> {
        let kept = match password.filter(|p| !p.is_empty()) {
            // Without a keystore we refuse, rather than keep something that only looks encrypted.
            Some(p) => Some(secret::store(&p).ok_or(Error::Unsupported)?),
            None => {
                secret::delete();
                None
            }
        };
        self.change_private(|p| p.password = kept)
    }

    fn remember(&self, router: Option<f32>, internet: Option<f32>, loss: Option<f32>) {
        // The monitor writes its own, at regular intervals.
        if !self.settings().monitor.enabled {
            let mut history = self.history();
            history.add_latency(now(), router, internet, loss);
            history.flush();
        }
    }
}

#[cfg(windows)]
impl Core {
    fn adapters(&self) -> Vec<Adapter> {
        let interfaces = sys::interfaces();
        let private = self.private();
        let mut list: Vec<_> = sys::devices()
            .into_iter()
            .map(|d| {
                let iface = interfaces.iter().find(|i| i.id.eq_ignore_ascii_case(&d.id));
                Adapter {
                    boosted: private.boosts.contains_key(&d.id)
                        || private.legacy_boosts.contains_key(&d.name),
                    id: AdapterId(d.id),
                    name: d.name,
                    description: d.description,
                    kind: d.kind,
                    status: match iface {
                        _ if d.disabled => AdapterStatus::Disabled,
                        Some(_) => AdapterStatus::Connected,
                        None => AdapterStatus::Disconnected,
                    },
                    link_bps: iface.and_then(|i| i.link_bps),
                    only_connection: false,
                }
            })
            .collect();
        let mut connected = list.iter_mut().filter(|a| a.status == AdapterStatus::Connected);
        if let (Some(only), None) = (connected.next(), connected.next()) {
            only.only_connection = true;
        }
        list
    }

    fn device(id: &AdapterId) -> Result<sys::Device, Error> {
        sys::devices().into_iter().find(|d| d.id == id.0).ok_or(Error::AdapterMissing)
    }

    fn undo(&self, device: &sys::Device, params: &[boost::Param]) -> Option<boost::Undo> {
        let private = self.private();
        let own = private.boosts.get(&device.id).cloned();
        own.or_else(|| private.legacy_boosts.get(&device.name).map(|l| boost::from_legacy(l, params)))
    }

    fn boost(&self, id: &AdapterId) -> Result<BoostOutcome, Error> {
        let _one = lock(&self.repairing);
        let device = Self::device(id)?;
        let params = device.params();
        let saved = self.undo(&device, &params);
        let changes = boost::plan(&params);
        if changes.is_empty() {
            return saved.map(|_| BoostOutcome { changed: 0, refused: 0 }).ok_or(Error::NothingToDo);
        }
        // Before anything changes: if it stops halfway, or the app is closed
        // meanwhile, this is the only record of the user's own values.
        let before = self.private().clone();
        let undo = boost::undo_for(&changes, &params, saved.as_ref());
        self.change_private(|p| {
            p.legacy_boosts.remove(&device.name);
            p.boosts.insert(device.id.clone(), undo);
        })?;
        let result = repair::run(&Op::Configure { adapter: device.id.clone(), changes });
        if matches!(result, Err(Error::Declined | Error::AdapterMissing | Error::Refused)) {
            self.change_private(|p| {
                p.boosts = before.boosts;
                p.legacy_boosts = before.legacy_boosts;
            })?;
        }
        result
    }

    fn revert_boost(&self, id: &AdapterId) -> Result<BoostOutcome, Error> {
        let _one = lock(&self.repairing);
        let device = Self::device(id)?;
        let params = device.params();
        let undo = self.undo(&device, &params).ok_or(Error::NothingToDo)?;
        // A setting that went away with a new driver is not a failure, or this could never finish.
        let changes: Vec<_> =
            undo.into_iter().filter(|u| params.iter().any(|p| p.keyword == u.keyword)).collect();
        let result = if changes.is_empty() {
            Ok(BoostOutcome { changed: 0, refused: 0 })
        } else {
            repair::run(&Op::Configure { adapter: device.id.clone(), changes })
        };
        if matches!(result, Ok(BoostOutcome { refused: 0, .. })) {
            self.change_private(|p| {
                p.boosts.remove(&device.id);
                p.legacy_boosts.remove(&device.name);
            })?;
        }
        result
    }

    fn disabled_adapter() -> Option<AdapterId> {
        sys::devices().into_iter().find(|d| d.disabled).map(|d| AdapterId(d.id))
    }
}

/// Driver settings and switches are Windows things; elsewhere there is nothing to list.
#[cfg(unix)]
impl Core {
    fn adapters(&self) -> Vec<Adapter> {
        Vec::new()
    }

    fn boost(&self, _id: &AdapterId) -> Result<BoostOutcome, Error> {
        let _ = (boost::plan(&[]), boost::undo_for(&[], &[], None));
        Err(Error::Unsupported)
    }

    fn revert_boost(&self, _id: &AdapterId) -> Result<BoostOutcome, Error> {
        Err(Error::Unsupported)
    }

    fn disabled_adapter() -> Option<AdapterId> {
        None
    }
}

/// The same call on the real engine or the demo.
macro_rules! either {
    ($engine:expr, $real:ident => $do:expr, $demo:ident => $show:expr) => {
        match &$engine.0 {
            Inner::Real($real) => $do,
            Inner::Demo($demo) => $show,
        }
    };
}

impl Engine {
    pub fn start(options: StartOptions) -> Self {
        Self(Inner::Real(Core::start(options)))
    }

    /// Believable data without touching the network or the disk, for UI work
    /// and screenshots.
    pub fn demo() -> Self {
        Self(Inner::Demo(Arc::new(Demo::new())))
    }

    /// Every call opens a stream of its own, with everything sent from now on.
    pub fn events(&self) -> Receiver<Event> {
        either!(self, core => {
            let (tx, rx) = async_channel::unbounded();
            lock(&core.subscribers).push(tx);
            rx
        }, demo => demo.events())
    }

    /// Stops the monitor and writes what is still in memory. Call before exit.
    /// Takes up to two seconds if a check is under way.
    pub fn shutdown(&self) {
        either!(self, core => core.shutdown(), _demo => {});
    }

    // Settings

    pub fn settings(&self) -> Settings {
        either!(self, core => core.settings(), demo => demo.settings())
    }

    /// In effect at once, on disk a moment later.
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        either!(self, core => {
            let (before, after) = {
                let mut settings = core.settings.write().unwrap_or_else(PoisonError::into_inner);
                let before = settings.clone();
                let mut next = before.clone();
                change(&mut next);
                *settings = store::sanitize(next);
                (before, settings.clone())
            };
            if before != after {
                core.chore(Chore::SaveSettings);
            }
            if before.monitor != after.monitor {
                core.apply_monitor(after.monitor.enabled);
            }
            after
        }, demo => demo.update_settings(change))
    }

    /// Whether the app starts with the system, hidden in the tray (`--tray`).
    pub fn autostart(&self) -> bool {
        either!(self, _core => autostart::enabled(), demo => demo.autostart())
    }

    pub fn set_autostart(&self, on: bool) -> Result<(), Error> {
        either!(self, _core => autostart::set(on).map_err(|e| {
            log::line("autostart", &e.to_string());
            Error::Failed
        }), demo => demo.set_autostart(on))
    }

    /// The folder with the error log, for support.
    pub fn log_dir(&self) -> PathBuf {
        either!(self, core => core.dir.join("logs"), _demo => std::env::temp_dir())
    }

    /// Adds a line to the error log. Never pass a password.
    pub fn log(&self, area: &str, detail: &str) {
        either!(self, _core => log::line(area, detail), _demo => {});
    }

    // Router

    pub fn router_access(&self) -> Job<RouterAccess> {
        either!(self, core => {
            let core = core.clone();
            spawn("router", move |_| {
                let route = sys::default_route().ok_or(Error::NoConnection)?;
                Ok(RouterAccess { gateway: route.gateway, password: core.password() })
            })
        }, demo => demo.router_access())
    }

    pub fn router_password(&self) -> Job<Password> {
        either!(self, core => {
            let core = core.clone();
            spawn("password", move |_| Ok(core.password()))
        }, demo => demo.router_password())
    }

    /// None deletes it.
    pub fn set_router_password(&self, password: Option<String>) -> Job<()> {
        either!(self, core => {
            let core = core.clone();
            spawn("password", move |_| core.set_password(password))
        }, demo => demo.set_router_password(password))
    }

    // Checks

    pub fn quick_check(&self) -> Job<QuickCheck> {
        either!(self, core => {
            let core = core.clone();
            spawn("quick", move |_| {
                let result = diagnose::quick(sys::default_route());
                core.remember(result.router_ms, result.internet_ms, None);
                Ok(result)
            })
        }, demo => demo.quick_check())
    }

    pub fn diagnose(&self) -> Job<Diagnosis, DiagnosisStep> {
        either!(self, core => {
            let core = core.clone();
            spawn("diagnose", move |cx| {
                let d = diagnose::full(cx, sys::default_route())?;
                let of = |t| d.readings.iter().find(move |r| r.target == t);
                // Either may be blocked on its own.
                let public = [Target::Cloudflare, Target::Google]
                    .into_iter()
                    .filter_map(of)
                    .min_by_key(|r| r.ms.is_none());
                let loss = public.filter(|r| r.ms.is_some() || !d.online).map(|r| r.loss_pct);
                core.remember(of(Target::Router).and_then(|r| r.ms), public.and_then(|r| r.ms), loss);
                Ok(d)
            })
        }, demo => demo.diagnose())
    }

    pub fn dns_benchmark(&self) -> Job<Vec<DnsRow>, DnsRow> {
        either!(self, _core => spawn("dns", dns::benchmark), demo => demo.dns_benchmark())
    }

    pub fn plan_repair(&self) -> Job<RepairPlan, LinkCheck> {
        either!(self, _core => spawn("plan", |cx| {
            diagnose::plan_repair(cx, sys::default_route(), Core::disabled_adapter)
        }), demo => demo.plan_repair())
    }

    pub fn speed_test(&self) -> Job<SpeedResult, SpeedProgress> {
        either!(self, core => {
            let core = core.clone();
            spawn("speed", move |cx| {
                core.speed_test_running.store(true, Relaxed);
                let _running = Running(&core.speed_test_running);
                let r = speed::test(cx).inspect_err(|e| {
                    if *e != Error::Cancelled {
                        log::line("speed", &format!("{e:?}"));
                    }
                })?;
                core.history().add_speed(SpeedPoint {
                    at: r.at,
                    source: SpeedSource::Test,
                    download_mbps: r.download_mbps,
                    upload_mbps: r.upload_mbps,
                });
                Ok(r)
            })
        }, demo => demo.speed_test())
    }

    /// `scan` asks the adapter for a fresh list first, which takes about 4 s.
    pub fn wifi(&self, scan: bool) -> Job<Wifi> {
        either!(self, _core => spawn("wifi", move |cx| sys::wifi(cx, scan)), demo => demo.wifi(scan))
    }

    pub fn history(&self, range: Range) -> Job<History> {
        either!(self, core => {
            let core = core.clone();
            spawn("history", move |_| Ok(core.history().load(range, now())))
        }, demo => demo.history(range))
    }

    // Repairs

    /// Mildest first.
    pub fn tools(&self) -> Vec<Tool> {
        either!(self, _core => repair::tools(), demo => demo.tools())
    }

    pub fn run_tool(&self, id: ToolId) -> Job<()> {
        either!(self, core => {
            let core = core.clone();
            spawn("repair", move |cx| {
                let _one = lock(&core.repairing);
                cx.check()?;
                repair::run_tool(id)
            })
        }, demo => demo.run_tool(id))
    }

    /// Windows only, empty elsewhere.
    pub fn adapters(&self) -> Job<Vec<Adapter>> {
        either!(self, core => {
            let core = core.clone();
            spawn("adapters", move |_| Ok(core.adapters()))
        }, demo => demo.adapters())
    }

    pub fn set_adapter_enabled(&self, id: AdapterId, on: bool) -> Job<()> {
        either!(self, core => {
            let core = core.clone();
            spawn("adapter", move |cx| {
                let _one = lock(&core.repairing);
                cx.check()?;
                if !cfg!(windows) {
                    return Err(Error::Unsupported);
                }
                repair::run(&Op::SetEnabled { adapter: id.0, on }).map(|_| ())
            })
        }, demo => demo.set_adapter_enabled(id, on))
    }

    pub fn boost(&self, id: AdapterId) -> Job<BoostOutcome> {
        either!(self, core => {
            let core = core.clone();
            spawn("boost", move |_| core.boost(&id))
        }, demo => demo.boost(id))
    }

    /// Puts back the values from before the first boost.
    pub fn revert_boost(&self, id: AdapterId) -> Job<BoostOutcome> {
        either!(self, core => {
            let core = core.clone();
            spawn("boost", move |_| core.revert_boost(&id))
        }, demo => demo.revert_boost(id))
    }

    // Monitor. Switched on and off through the settings.

    pub fn monitor(&self) -> MonitorStatus {
        either!(self, core => lock(&core.status).clone(), demo => demo.monitor())
    }

    /// A full check with a speed probe, right away.
    pub fn check_monitor_now(&self) {
        either!(self, core => core.control.check_now(), demo => demo.check_monitor_now());
    }

    /// True while the monitor screen is on display: speed is then probed every minute.
    pub fn watch_monitor(&self, visible: bool) {
        either!(self, core => core.control.watch(visible), _demo => { let _ = visible; });
    }

    /// Makes the network in use the home one, e.g. after changing the router.
    pub fn use_as_home(&self) -> Job<()> {
        either!(self, core => {
            let core = core.clone();
            spawn("home", move |_| {
                let route = sys::default_route().filter(|r| !r.tunnel).ok_or(Error::NoConnection)?;
                let mac = sys::router_mac(&route).map(|m| m.to_string());
                core.change_private(|p| p.home = Some(Home { gateway: route.gateway, mac, has_dns: false }))?;
                core.control.check_now();
                Ok(())
            })
        }, demo => demo.use_as_home())
    }

    /// Newest first.
    pub fn outages(&self) -> Job<Vec<Outage>> {
        either!(self, core => {
            let core = core.clone();
            spawn("outages", move |_| Ok(core.tracker().list().iter().rev().copied().collect()))
        }, demo => demo.outages())
    }

    pub fn report(&self, days: u32) -> Job<Report> {
        either!(self, core => {
            let core = core.clone();
            spawn("report", move |_| {
                let to = now();
                let from = to - Millis::from(days.clamp(1, 400)) * 24 * 3_600_000;
                let speed = core.history().speed_since(from);
                Ok(core.tracker().report(from, to, &speed))
            })
        }, demo => demo.report(days))
    }

    /// Copies the raw measurements to a CSV that opens correctly in the user's
    /// spreadsheet program, and returns its path. The live file stays free.
    pub fn export_log(&self) -> Job<PathBuf> {
        either!(self, core => {
            let core = core.clone();
            spawn("export", move |_| {
                let t = LocalTime::new(now());
                let name = format!(
                    "network-doctor-{:04}-{:02}-{:02}-{:02}{:02}{:02}.csv",
                    t.year, t.month, t.day, t.hour, t.minute, t.second
                );
                let target = std::env::temp_dir().join(name);
                core.records().export(&target)?;
                Ok(target)
            })
        }, demo => demo.export_log())
    }

    /// The log of the older Net Watch tracker exists and was not imported yet.
    pub fn can_import_net_watch(&self) -> bool {
        either!(self, core => {
            !core.private().net_watch_imported && monitor::net_watch_log().is_some()
        }, demo => demo.can_import_net_watch())
    }

    pub fn import_net_watch(&self) -> Job<Imported> {
        either!(self, core => {
            let core = core.clone();
            spawn("import", move |_| {
                if core.private().net_watch_imported {
                    return Err(Error::NothingToDo);
                }
                let source = monitor::net_watch_log().ok_or(Error::NothingToImport)?;
                let done = {
                    let (mut history, mut tracker) = (core.history(), core.tracker());
                    monitor::import(&source, &core.dir, &mut history, &mut tracker)?
                };
                core.change_private(|p| p.net_watch_imported = true)?;
                core.history().compact(now());
                Ok(done)
            })
        }, demo => demo.import_net_watch())
    }

    // Updates

    /// None when this is the newest version.
    pub fn check_update(&self) -> Job<Option<Update>> {
        either!(self, _core => spawn("update", |_| update::check()), demo => demo.check_update())
    }

    /// Downloads and verifies the installer, and returns its path.
    pub fn download_update(&self, update: &Update) -> Job<PathBuf, DownloadProgress> {
        either!(self, _core => {
            let version = update.version.clone();
            spawn("update", move |cx| update::download(cx, &version))
        }, demo => demo.download_update(update))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{job::block_on, test_dir};

    fn engine(dir: &std::path::Path) -> Engine {
        Engine::start(StartOptions { data_dir: Some(dir.to_owned()) })
    }

    #[test]
    fn keeps_settings_and_password_across_a_restart() {
        let dir = test_dir("engine");
        let e = engine(&dir);
        e.update_settings(|s| s.theme = Theme::Dark);
        e.update_settings(|s| s.language = Language::Ro);
        #[cfg(windows)]
        block_on(e.set_router_password(Some("parolă".into()))).unwrap();
        e.shutdown();
        drop(e);

        let e = engine(&dir);
        assert_eq!((e.settings().theme, e.settings().language), (Theme::Dark, Language::Ro));
        #[cfg(windows)]
        {
            assert_eq!(block_on(e.router_password()), Ok(Password::Saved("parolă".into())));
            block_on(e.set_router_password(None)).unwrap();
            assert_eq!(block_on(e.router_password()), Ok(Password::None));
        }
        e.shutdown();
    }

    #[test]
    fn an_unknown_adapter_changes_nothing() {
        let dir = test_dir("engine-adapter");
        let e = engine(&dir);
        let nobody = AdapterId("{none}".into());
        let expected = Err(if cfg!(windows) { Error::AdapterMissing } else { Error::Unsupported });
        assert_eq!(block_on(e.boost(nobody.clone())), expected);
        assert_eq!(block_on(e.revert_boost(nobody)), expected);
        e.shutdown();
    }

    #[test]
    fn the_demo_answers_everything() {
        let e = Engine::demo();
        assert!(block_on(e.quick_check()).unwrap().online);
        assert_eq!(block_on(e.adapters()).unwrap().len(), 3);
        assert!(!block_on(e.history(Range::Week)).unwrap().latency.is_empty());
        assert!(block_on(e.report(30)).unwrap().uptime_pct.is_some());
    }
}
