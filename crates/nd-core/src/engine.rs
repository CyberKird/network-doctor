use std::{path::PathBuf, sync::Arc};

use async_channel::Receiver;

use crate::{Job, demo::Demo, types::*};

#[derive(Clone, Debug, Default)]
pub struct StartOptions {
    /// Where to keep settings, logs and history. None is the normal place.
    pub data_dir: Option<PathBuf>,
}

/// Cheap to clone; all clones share one engine. No method blocks: whatever can
/// take more than a moment is a `Job`.
#[derive(Clone)]
pub struct Engine(Arc<Demo>);

/// Call first thing in `main`. Repairs that need administrator rights run this
/// same program again, elevated, with a hidden argument. For such a run it does
/// the work and returns the exit code to end the process with.
pub fn elevated_entry() -> Option<i32> {
    None
}

impl Engine {
    pub fn start(_options: StartOptions) -> Self {
        Self::demo()
    }

    /// Believable data without touching the network or the disk, for UI work
    /// and screenshots.
    pub fn demo() -> Self {
        Self(Arc::new(Demo::new()))
    }

    /// Every call opens a stream of its own, with everything sent from now on.
    pub fn events(&self) -> Receiver<Event> {
        self.0.events()
    }

    /// Stops the monitor and writes what is still in memory. Call before exit.
    pub fn shutdown(&self) {}

    // Settings

    pub fn settings(&self) -> Settings {
        self.0.settings()
    }

    /// In effect at once, on disk a moment later.
    pub fn update_settings(&self, change: impl FnOnce(&mut Settings)) -> Settings {
        self.0.update_settings(change)
    }

    /// Whether the app starts with the system, hidden in the tray (`--tray`).
    pub fn autostart(&self) -> bool {
        self.0.autostart()
    }

    pub fn set_autostart(&self, on: bool) -> Result<(), Error> {
        self.0.set_autostart(on)
    }

    /// The folder with the error log, for support.
    pub fn log_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }

    /// Adds a line to the error log. Never pass a password.
    pub fn log(&self, _area: &str, _detail: &str) {}

    // Router

    pub fn router_access(&self) -> Job<RouterAccess> {
        self.0.router_access()
    }

    pub fn router_password(&self) -> Job<Password> {
        self.0.router_password()
    }

    /// None deletes it.
    pub fn set_router_password(&self, password: Option<String>) -> Job<()> {
        self.0.set_router_password(password)
    }

    // Checks

    pub fn quick_check(&self) -> Job<QuickCheck> {
        self.0.quick_check()
    }

    pub fn diagnose(&self) -> Job<Diagnosis, DiagnosisStep> {
        self.0.diagnose()
    }

    pub fn dns_benchmark(&self) -> Job<Vec<DnsRow>, DnsRow> {
        self.0.dns_benchmark()
    }

    pub fn plan_repair(&self) -> Job<RepairPlan, LinkCheck> {
        self.0.plan_repair()
    }

    pub fn speed_test(&self) -> Job<SpeedResult, SpeedProgress> {
        self.0.speed_test()
    }

    /// `scan` asks the adapter for a fresh list first, which takes about 4 s.
    pub fn wifi(&self, scan: bool) -> Job<Wifi> {
        self.0.wifi(scan)
    }

    pub fn history(&self, range: Range) -> Job<History> {
        self.0.history(range)
    }

    // Repairs

    /// Mildest first.
    pub fn tools(&self) -> Vec<Tool> {
        self.0.tools()
    }

    pub fn run_tool(&self, id: ToolId) -> Job<()> {
        self.0.run_tool(id)
    }

    pub fn adapters(&self) -> Job<Vec<Adapter>> {
        self.0.adapters()
    }

    pub fn set_adapter_enabled(&self, id: AdapterId, on: bool) -> Job<()> {
        self.0.set_adapter_enabled(id, on)
    }

    pub fn boost(&self, id: AdapterId) -> Job<BoostOutcome> {
        self.0.boost(id)
    }

    /// Puts back the values from before the first boost.
    pub fn revert_boost(&self, id: AdapterId) -> Job<BoostOutcome> {
        self.0.revert_boost(id)
    }

    // Monitor. Switched on and off through the settings.

    pub fn monitor(&self) -> MonitorStatus {
        self.0.monitor()
    }

    /// A full check with a speed probe, right away.
    pub fn check_monitor_now(&self) {
        self.0.check_monitor_now();
    }

    /// True while the monitor screen is on display: speed is then probed every minute.
    pub fn watch_monitor(&self, _visible: bool) {}

    /// Makes the network in use the home one, e.g. after changing the router.
    pub fn use_as_home(&self) -> Job<()> {
        self.0.use_as_home()
    }

    /// Newest first.
    pub fn outages(&self) -> Job<Vec<Outage>> {
        self.0.outages()
    }

    pub fn report(&self, days: u32) -> Job<Report> {
        self.0.report(days)
    }

    /// Copies the raw measurements to a CSV that opens correctly in the user's
    /// spreadsheet program, and returns its path. The live file stays free.
    pub fn export_log(&self) -> Job<PathBuf> {
        self.0.export_log()
    }

    /// The log of the older Net Watch tracker exists and was not imported yet.
    pub fn can_import_net_watch(&self) -> bool {
        self.0.can_import_net_watch()
    }

    pub fn import_net_watch(&self) -> Job<Imported> {
        self.0.import_net_watch()
    }

    // Updates

    /// None when this is the newest version.
    pub fn check_update(&self) -> Job<Option<Update>> {
        self.0.check_update()
    }

    /// Downloads and verifies the installer, and returns its path.
    pub fn download_update(&self, update: &Update) -> Job<PathBuf, DownloadProgress> {
        self.0.download_update(update)
    }
}
