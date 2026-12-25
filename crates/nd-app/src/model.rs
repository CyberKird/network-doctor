//! Everything the window knows. Work in progress lives here, not in a screen, so changing
//! screens never loses it or starts it twice.

use crate::{
    fake::Fake,
    report,
    scene::governor::{Preference, Tier},
    text::{self, ActiveLang as _},
};
use gpui::{App, AsyncApp, ClipboardItem, Context, EventEmitter, SharedString, WeakEntity, Window};
use nd_core::{
    Adapter, AdapterId, AdapterKind, AdapterStatus, Cancel, Diagnosis, DiagnosisStep, DnsRow,
    Engine, Error, Event, History, Job, LinkCheck, Millis, MonitorStatus, Outage, Password,
    QuickCheck, Range, RepairPlan, Settings, SpeedProgress, SpeedResult, Tool, ToolId, Update,
    Wifi, now,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::PathBuf, rc::Rc, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    Home,
    Diagnostics,
    Repair,
    Speed,
    Wifi,
    History,
    Tools,
    Adapters,
    Settings,
}

impl Screen {
    pub const ALL: [Screen; 9] = [
        Screen::Home,
        Screen::Diagnostics,
        Screen::Repair,
        Screen::Speed,
        Screen::Wifi,
        Screen::History,
        Screen::Tools,
        Screen::Adapters,
        Screen::Settings,
    ];
}

/// Something that is loaded, kept while it is loaded again, and may fail.
#[derive(Debug)]
pub struct Slot<T> {
    pub value: Option<T>,
    pub at: Millis,
    pub busy: bool,
    pub error: Option<Error>,
    /// Only the answer to the latest question counts.
    ticket: u32,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            value: None,
            at: 0,
            busy: false,
            error: None,
            ticket: 0,
        }
    }
}

impl<T> Slot<T> {
    pub fn set(&mut self, value: T) {
        self.value = Some(value);
        self.at = now();
        self.error = None;
    }

    fn begin(&mut self) -> u32 {
        self.ticket += 1;
        self.busy = true;
        self.ticket
    }

    /// False when a newer question was asked meanwhile.
    fn finish(&mut self, ticket: u32, result: Result<T, Error>) -> bool {
        if ticket != self.ticket {
            return false;
        }
        self.busy = false;
        match result {
            Ok(value) => self.set(value),
            Err(error) => self.error = Some(error),
        }
        true
    }

    fn older_than(&self, age: Millis) -> bool {
        self.value.is_none() || now() - self.at > age
    }
}

/// What only the window cares about.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSettings {
    pub graphics: Preference,
    /// The tier that worked last time, to start there.
    pub tier: Option<Tier>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
}

pub struct Toast {
    pub id: u32,
    pub tone: Tone,
    pub text: SharedString,
}

type Act = Rc<dyn Fn(&mut Model, &mut Window, &mut Context<Model>)>;

/// A question before something that interrupts or changes the connection.
#[derive(Clone)]
pub struct Confirm {
    pub title: SharedString,
    pub body: SharedString,
    pub action: SharedString,
    pub danger: bool,
    pub run: Act,
}

/// The typical speed once it stopped climbing.
pub fn settled(trace: &[f32]) -> Option<f32> {
    let mut tail = trace[trace.len() / 3..].to_vec();
    tail.sort_by(f32::total_cmp);
    tail.get(tail.len() / 2).copied().filter(|v| *v > 0.0)
}

#[derive(Default)]
pub struct SpeedRun {
    pub running: bool,
    pub stopping: bool,
    pub now: Option<SpeedProgress>,
    /// Speeds so far, for the line behind the number: download, then upload.
    pub trace: [Vec<f32>; 2],
    pub result: Slot<SpeedResult>,
    pub trouble: Option<Error>,
    stop: Option<Cancel>,
}

#[derive(Default)]
pub struct Diagnosing {
    pub steps: Vec<DiagnosisStep>,
    pub result: Slot<Diagnosis>,
}

#[derive(Default)]
pub struct Repairing {
    pub checks: Vec<LinkCheck>,
    pub plan: Slot<RepairPlan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterWork {
    TurningOn,
    TurningOff,
    Boosting,
    Reverting,
}

#[derive(Clone, Debug, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    Latest,
    Available(Update),
    Downloading(Update, u8),
    Ready(Update, PathBuf),
    Failed(Error),
}

pub enum ModelEvent {
    Checked(QuickCheck),
    Screen,
    Speed,
    Look,
    Alert {
        title: SharedString,
        body: SharedString,
    },
}

impl EventEmitter<ModelEvent> for Model {}

pub struct Model {
    pub engine: Engine,
    pub demo: bool,
    pub fake: Option<Fake>,
    pub screen: Screen,
    pub settings: Settings,
    pub view: ViewSettings,
    view_file: Option<PathBuf>,
    pub quick: Slot<QuickCheck>,
    pub diagnosing: Diagnosing,
    pub dns: Slot<Vec<DnsRow>>,
    pub dns_rows: Vec<DnsRow>,
    pub repairing: Repairing,
    pub speed: SpeedRun,
    pub wifi: Slot<Wifi>,
    pub scanning: bool,
    pub range: Range,
    pub history: Slot<History>,
    pub monitor: MonitorStatus,
    pub outages: Slot<Vec<Outage>>,
    pub adapters: Slot<Vec<Adapter>>,
    pub adapter_work: Option<(AdapterId, AdapterWork)>,
    pub tools: Vec<Tool>,
    pub tool_running: Option<ToolId>,
    pub tool_results: HashMap<ToolId, (Millis, Result<(), Error>)>,
    pub router_opening: bool,
    /// Whether a password is saved, never the password itself.
    pub password: Option<bool>,
    pub password_unreadable: bool,
    pub update: UpdateState,
    pub autostart: bool,
    pub toasts: Vec<Toast>,
    next_toast: u32,
    pub confirm: Option<Confirm>,
    /// Run a speed test right at the start.
    pub start_test: bool,
}

impl Model {
    pub fn new(engine: Engine, demo: bool, fake: Option<Fake>, cx: &mut Context<Self>) -> Self {
        let view_file = (!demo)
            .then(|| engine.log_dir().parent().map(|dir| dir.join("view.json")))
            .flatten();
        let view = view_file
            .as_ref()
            .and_then(|file| std::fs::read(file).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let events = engine.events();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |this, cx| this.on_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            settings: engine.settings(),
            monitor: engine.monitor(),
            tools: engine.tools(),
            autostart: engine.autostart(),
            engine,
            demo,
            fake,
            screen: Screen::Home,
            view,
            view_file,
            quick: Slot::default(),
            diagnosing: Diagnosing::default(),
            dns: Slot::default(),
            dns_rows: Vec::new(),
            repairing: Repairing::default(),
            speed: SpeedRun::default(),
            wifi: Slot::default(),
            scanning: false,
            range: Range::Day,
            history: Slot::default(),
            outages: Slot::default(),
            adapters: Slot::default(),
            adapter_work: None,
            tool_running: None,
            tool_results: HashMap::new(),
            router_opening: false,
            password: None,
            password_unreadable: false,
            update: UpdateState::Idle,
            toasts: Vec::new(),
            next_toast: 0,
            confirm: None,
            start_test: false,
        }
    }

    /// What the first picture needs.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.check(cx);
        self.load_adapters(cx);
        self.load_password(cx);
        if self.settings.check_updates {
            self.check_update(true, cx);
        }
        let screen = std::mem::replace(&mut self.screen, Screen::Home);
        self.go(screen, cx);
        if self.start_test {
            self.toggle_speed(cx);
        }
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::NetworkChanged => {
                self.check(cx);
                self.load_adapters(cx);
                if self.screen == Screen::Wifi {
                    self.load_wifi(false, cx);
                }
            }
            Event::Monitor(status) => {
                let changed = status.state != self.monitor.state;
                self.monitor = status;
                if self.screen == Screen::History {
                    if changed {
                        self.load_outages(cx);
                    }
                    if self.history.older_than(60_000) {
                        self.load_history(cx);
                    }
                }
            }
            Event::MonitorAlert { to, segment, .. } => {
                let lang = cx.lang();
                let (title, mut body) = text::monitor_state(to, lang);
                let mut place = String::new();
                if let Some(segment) = segment {
                    place = format!(
                        "{}: {}.",
                        lang.pick("Where", "Unde"),
                        text::segment(segment, lang)
                    );
                }
                if body.is_empty() {
                    body = lang.pick(
                        "The connection is back to normal.",
                        "Conexiunea a revenit la normal.",
                    );
                }
                cx.emit(ModelEvent::Alert {
                    title: title.into(),
                    body: format!("{body} {place}").trim_end().to_string().into(),
                });
            }
            Event::SettingsNotSaved => self.toast(
                Tone::Bad,
                cx.tr(
                    "The settings could not be saved. They hold until you close the app.",
                    "Setările nu s-au putut salva. Rămân valabile până închizi aplicația.",
                ),
                cx,
            ),
        }
        cx.notify();
    }

    /// Runs a job and puts its answer in a slot.
    fn load<T: 'static>(
        &mut self,
        slot: fn(&mut Self) -> &mut Slot<T>,
        job: Job<T>,
        cx: &mut Context<Self>,
        after: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let ticket = slot(self).begin();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                if slot(this).finish(ticket, result) {
                    after(this, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // Navigation

    pub fn go(&mut self, screen: Screen, cx: &mut Context<Self>) {
        if self.screen == screen {
            return;
        }
        self.engine.watch_monitor(screen == Screen::History);
        self.screen = screen;
        match screen {
            Screen::Home => self.check_if_older(5_000, cx),
            Screen::Diagnostics if self.diagnosing.result.older_than(60_000) => self.diagnose(cx),
            Screen::Repair if self.repairing.plan.older_than(30_000) => self.plan_repair(cx),
            Screen::Wifi => self.load_wifi(self.wifi.older_than(60_000), cx),
            Screen::History => {
                self.load_history(cx);
                self.load_outages(cx);
            }
            Screen::Adapters => self.load_adapters(cx),
            _ => {}
        }
        cx.emit(ModelEvent::Screen);
        cx.notify();
    }

    // Checks

    pub fn check(&mut self, cx: &mut Context<Self>) {
        if let Some(quick) = self.fake.as_ref().and_then(Fake::quick) {
            self.quick.set(quick);
            cx.emit(ModelEvent::Checked(quick));
            cx.notify();
            return;
        }
        self.load(
            |m| &mut m.quick,
            self.engine.quick_check(),
            cx,
            |this, cx| {
                if let Some(quick) = this.quick.value.filter(|_| this.quick.error.is_none()) {
                    cx.emit(ModelEvent::Checked(quick));
                }
            },
        );
    }

    pub fn check_if_older(&mut self, age: Millis, cx: &mut Context<Self>) {
        if !self.quick.busy && !self.speed.running && self.quick.older_than(age) {
            self.check(cx);
        }
    }

    pub fn diagnose(&mut self, cx: &mut Context<Self>) {
        if self.diagnosing.result.busy {
            return;
        }
        self.diagnosing.steps.clear();
        let job = self.engine.diagnose();
        let steps = job.progress();
        let ticket = self.diagnosing.result.begin();
        cx.notify();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = steps.recv().await {
                this.update(cx, |this, cx| {
                    this.diagnosing.steps.push(step);
                    cx.notify();
                })?;
            }
            let result = job.await;
            this.update(cx, |this, cx| {
                this.diagnosing.result.finish(ticket, result);
                cx.notify();
            })
        })
        .detach();
    }

    pub fn benchmark_dns(&mut self, cx: &mut Context<Self>) {
        if self.dns.busy {
            return;
        }
        self.dns_rows.clear();
        let job = self.engine.dns_benchmark();
        let rows = job.progress();
        let ticket = self.dns.begin();
        cx.notify();
        cx.spawn(async move |this, cx| {
            while let Ok(row) = rows.recv().await {
                this.update(cx, |this, cx| {
                    this.dns_rows.push(row);
                    this.dns_rows.sort_by(|a, b| {
                        a.ms.unwrap_or(f32::MAX)
                            .total_cmp(&b.ms.unwrap_or(f32::MAX))
                    });
                    cx.notify();
                })?;
            }
            let result = job.await;
            this.update(cx, |this, cx| {
                if let Ok(rows) = &result {
                    this.dns_rows.clone_from(rows);
                }
                this.dns.finish(ticket, result);
                cx.notify();
            })
        })
        .detach();
    }

    pub fn plan_repair(&mut self, cx: &mut Context<Self>) {
        if self.repairing.plan.busy {
            return;
        }
        self.repairing.checks.clear();
        if let Some(plan) = self.fake.as_ref().and_then(Fake::plan) {
            // Replayed one link at a time, the way a real check arrives.
            let ticket = self.repairing.plan.begin();
            cx.notify();
            cx.spawn(async move |this, cx| {
                for check in plan.checks.clone() {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(800))
                        .await;
                    this.update(cx, |this, cx| {
                        this.repairing.checks.push(check);
                        cx.notify();
                    })?;
                }
                this.update(cx, |this, cx| {
                    this.repairing.plan.finish(ticket, Ok(plan));
                    cx.notify();
                })
            })
            .detach();
            return;
        }
        let job = self.engine.plan_repair();
        let checks = job.progress();
        let ticket = self.repairing.plan.begin();
        cx.notify();
        cx.spawn(async move |this, cx| {
            while let Ok(check) = checks.recv().await {
                this.update(cx, |this, cx| {
                    this.repairing.checks.push(check);
                    cx.notify();
                })?;
            }
            let result = job.await;
            this.update(cx, |this, cx| {
                if let Ok(plan) = &result {
                    this.repairing.checks.clone_from(&plan.checks);
                }
                this.repairing.plan.finish(ticket, result);
                cx.notify();
            })
        })
        .detach();
    }

    // Speed

    pub fn toggle_speed(&mut self, cx: &mut Context<Self>) {
        if self.speed.running {
            if let Some(stop) = &self.speed.stop {
                stop.cancel();
                self.speed.stopping = true;
                cx.notify();
            }
            return;
        }
        let (progress, stop, job) = match self.fake.as_ref().filter(|f| f.touches_speed()) {
            Some(fake) => fake.speed_test(cx),
            None => {
                let job = self.engine.speed_test();
                (job.progress(), job.canceller(), Box::pin(job) as _)
            }
        };
        self.speed.trouble = None;
        self.speed.stop = Some(stop);
        self.speed.running = true;
        self.speed.stopping = false;
        self.speed.now = None;
        self.speed.trace = Default::default();
        let ticket = self.speed.result.begin();
        cx.emit(ModelEvent::Speed);
        cx.notify();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = progress.recv().await {
                this.update(cx, |this, cx| {
                    match step.phase {
                        nd_core::SpeedPhase::Latency => {}
                        nd_core::SpeedPhase::Download => this.speed.trace[0].push(step.mbps),
                        nd_core::SpeedPhase::Upload => this.speed.trace[1].push(step.mbps),
                    }
                    this.speed.now = Some(step);
                    cx.emit(ModelEvent::Speed);
                    cx.notify();
                })?;
            }
            let result = job.await;
            this.update(cx, |this, cx| {
                this.speed.running = false;
                this.speed.stopping = false;
                this.speed.stop = None;
                this.speed.result.finish(ticket, result);
                // Stopping before anything was measured is not a fault.
                this.speed.trouble = this
                    .speed
                    .result
                    .error
                    .take()
                    .filter(|e| *e != Error::Cancelled);
                if this.screen != Screen::Speed && this.screen != Screen::Home {
                    this.announce_speed(cx);
                }
                cx.emit(ModelEvent::Speed);
                cx.notify();
            })
        })
        .detach();
    }

    fn announce_speed(&mut self, cx: &mut Context<Self>) {
        let lang = cx.lang();
        if let Some(error) = self.speed.trouble {
            self.toast(Tone::Bad, text::error(error, lang), cx);
        } else if let Some(result) = self.speed.result.value.filter(|r| !r.interrupted) {
            let speed = text::speed_text(result.download_mbps, lang);
            let text = match lang {
                text::Lang::En => format!("Speed test done: {speed} download."),
                text::Lang::Ro => format!("Testul de viteză e gata: {speed} la descărcare."),
            };
            self.toast(Tone::Good, text, cx);
        }
    }

    // Wi-Fi, history, adapters

    pub fn load_wifi(&mut self, scan: bool, cx: &mut Context<Self>) {
        if self.wifi.busy {
            return;
        }
        if let Some(wifi) = self.fake.as_ref().and_then(Fake::wifi) {
            self.wifi.set(wifi);
            cx.notify();
            return;
        }
        self.scanning = scan;
        self.load(
            |m| &mut m.wifi,
            self.engine.wifi(scan),
            cx,
            |this, _| this.scanning = false,
        );
    }

    pub fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.range = range;
        self.load_history(cx);
    }

    pub fn load_history(&mut self, cx: &mut Context<Self>) {
        self.load(
            |m| &mut m.history,
            self.engine.history(self.range),
            cx,
            |_, _| {},
        );
    }

    pub fn load_outages(&mut self, cx: &mut Context<Self>) {
        self.load(|m| &mut m.outages, self.engine.outages(), cx, |_, _| {});
    }

    pub fn load_adapters(&mut self, cx: &mut Context<Self>) {
        self.load(
            |m| &mut m.adapters,
            self.engine.adapters(),
            cx,
            |_, cx| {
                cx.emit(ModelEvent::Look);
            },
        );
    }

    /// The adapter the connection most likely uses.
    pub fn active_adapter(&self) -> Option<&Adapter> {
        let connected = || {
            self.adapters
                .value
                .iter()
                .flatten()
                .filter(|a| a.status == AdapterStatus::Connected)
        };
        connected()
            .find(|a| a.kind == AdapterKind::Ethernet)
            .or_else(|| connected().next())
    }

    pub fn change_adapter(&mut self, id: AdapterId, work: AdapterWork, cx: &mut Context<Self>) {
        if self.adapter_work.is_some() {
            return;
        }
        self.adapter_work = Some((id.clone(), work));
        cx.notify();
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let (result, refused) = match work {
                AdapterWork::TurningOn => (engine.set_adapter_enabled(id, true).await, 0),
                AdapterWork::TurningOff => (engine.set_adapter_enabled(id, false).await, 0),
                AdapterWork::Boosting => split(engine.boost(id).await),
                AdapterWork::Reverting => split(engine.revert_boost(id).await),
            };
            this.update(cx, |this, cx| {
                this.adapter_work = None;
                let lang = cx.lang();
                match result {
                    Err(error) => this.toast(Tone::Bad, text::error(error, lang), cx),
                    Ok(()) if refused > 0 => {
                        let text = text::count(
                            refused.into(),
                            (
                                "setting was refused by the driver, the rest are in effect.",
                                "settings were refused by the driver, the rest are in effect.",
                            ),
                            (
                                "setare a fost refuzată de driver, restul sunt active.",
                                "setări au fost refuzate de driver, restul sunt active.",
                            ),
                            lang,
                        );
                        this.toast(Tone::Good, text, cx);
                    }
                    Ok(()) => {}
                }
                this.load_adapters(cx);
                cx.notify();
            })
        })
        .detach();
    }

    // Repairs

    pub fn ask_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        if self.tool_running.is_some() {
            return;
        }
        if tool.cost == nd_core::ToolCost::None {
            self.run_tool(tool.id, cx);
            return;
        }
        let lang = cx.lang();
        let words = text::tool(tool.id, lang);
        let mut body = words.body.to_string();
        if tool.elevated {
            body = format!("{body} {}", text::admin_note(lang));
        }
        self.confirm = Some(Confirm {
            title: words.title.into(),
            body: body.into(),
            action: words.action.into(),
            danger: tool.id == ToolId::ResetNetwork,
            run: Rc::new(move |this, _, cx| this.run_tool(tool.id, cx)),
        });
        cx.notify();
    }

    pub fn run_tool(&mut self, id: ToolId, cx: &mut Context<Self>) {
        if self.tool_running.is_some() {
            return;
        }
        self.tool_running = Some(id);
        self.tool_results.remove(&id);
        let job = self.engine.run_tool(id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.tool_running = None;
                this.tool_results.insert(id, (now(), result));
                let lang = cx.lang();
                if !matches!(this.screen, Screen::Tools | Screen::Repair) {
                    match result {
                        Ok(()) => this.toast(Tone::Good, text::tool(id, lang).done, cx),
                        Err(error) => this.toast(Tone::Bad, text::error(error, lang), cx),
                    }
                }
                if result.is_ok() {
                    this.check(cx);
                    this.load_adapters(cx);
                    if this.screen == Screen::Repair {
                        this.plan_repair(cx);
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    // Router

    /// The main button: one press opens the page of the router with the password at hand.
    pub fn open_router(&mut self, cx: &mut Context<Self>) {
        if self.router_opening {
            return;
        }
        self.router_opening = true;
        cx.notify();
        let job = self.engine.router_access();
        cx.spawn(async move |this, cx| {
            let access = job.await;
            this.update(cx, |this, cx| {
                this.router_opening = false;
                match access {
                    Err(error) => {
                        let lang = cx.lang();
                        let text = if error == Error::NoConnection {
                            lang.pick(
                                "No router found on this network. Check the cable or the Wi-Fi.",
                                "Nu găsesc niciun router în rețea. Verifică cablul sau Wi-Fi-ul.",
                            )
                        } else {
                            text::error(error, lang)
                        };
                        this.toast(Tone::Bad, text, cx);
                    }
                    Ok(access) => {
                        let (tone, text) = match access.password {
                            Password::Saved(password) => {
                                if !this.demo {
                                    cx.write_to_clipboard(ClipboardItem::new_string(password));
                                }
                                (
                                    Tone::Good,
                                    cx.tr(
                                        "The password is copied. Paste it on the router's page.",
                                        "Parola e copiată. Lipește-o în pagina routerului.",
                                    ),
                                )
                            }
                            Password::None => (
                                Tone::Good,
                                cx.tr(
                                    "The router's page is open. Save its password in Settings to have it copied next time.",
                                    "Pagina routerului e deschisă. Salvează parola în Setări ca să se copieze data viitoare.",
                                ),
                            ),
                            Password::Unreadable => (
                                Tone::Bad,
                                cx.tr(
                                    "The saved password can no longer be read. Save it again in Settings.",
                                    "Parola salvată nu mai poate fi citită. Salveaz-o din nou în Setări.",
                                ),
                            ),
                        };
                        if !this.demo {
                            cx.open_url(&format!("http://{}", access.gateway));
                        }
                        this.toast(tone, text, cx);
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    pub fn load_password(&mut self, cx: &mut Context<Self>) {
        let job = self.engine.router_password();
        cx.spawn(async move |this, cx| {
            let password = job.await;
            this.update(cx, |this, cx| {
                this.password_unreadable = matches!(password, Ok(Password::Unreadable));
                this.password = Some(matches!(password, Ok(Password::Saved(_))));
                cx.notify();
            })
        })
        .detach();
    }

    pub fn save_password(&mut self, password: Option<String>, cx: &mut Context<Self>) {
        let saved = password.is_some();
        let job = self.engine.set_router_password(password);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        let text = if saved {
                            cx.tr("The password is saved.", "Parola e salvată.")
                        } else {
                            cx.tr("The password is deleted.", "Parola e ștearsă.")
                        };
                        this.toast(Tone::Good, text, cx);
                    }
                    Err(error) => this.toast(Tone::Bad, text::error(error, cx.lang()), cx),
                }
                this.load_password(cx);
            })
        })
        .detach();
    }

    // Settings

    pub fn change_settings(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        self.settings = self.engine.update_settings(change);
        cx.emit(ModelEvent::Look);
        cx.notify();
    }

    pub fn change_view(&mut self, change: impl FnOnce(&mut ViewSettings), cx: &mut Context<Self>) {
        change(&mut self.view);
        if let (Some(file), Ok(bytes)) = (self.view_file.clone(), serde_json::to_vec(&self.view)) {
            cx.background_executor()
                .spawn(async move {
                    let draft = file.with_extension("tmp");
                    std::fs::write(&draft, bytes)
                        .and_then(|()| std::fs::rename(&draft, &file))
                        .ok();
                })
                .detach();
        }
        cx.notify();
    }

    pub fn set_autostart(&mut self, on: bool, cx: &mut Context<Self>) {
        match self.engine.set_autostart(on) {
            Ok(()) => self.autostart = on,
            Err(error) => self.toast(Tone::Bad, text::error(error, cx.lang()), cx),
        }
        cx.notify();
    }

    // Updates

    pub fn check_update(&mut self, quietly: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update,
            UpdateState::Checking | UpdateState::Downloading(..)
        ) {
            return;
        }
        let before = std::mem::replace(&mut self.update, UpdateState::Checking);
        let job = self.engine.check_update();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                this.update = match result {
                    Ok(Some(mut update)) => {
                        // A portable copy is replaced by hand: its page opens instead.
                        update.installable &= this.demo || crate::sys::is_installed();
                        UpdateState::Available(update)
                    }
                    Ok(None) => UpdateState::Latest,
                    Err(_) if quietly => before,
                    Err(error) => UpdateState::Failed(error),
                };
                cx.notify();
            })
        })
        .detach();
    }

    pub fn act_on_update(&mut self, cx: &mut Context<Self>) {
        match &self.update {
            UpdateState::Available(update) if !update.installable => cx.open_url(&update.page),
            UpdateState::Available(update) => {
                let update = update.clone();
                let job = self.engine.download_update(&update);
                let percent = job.progress();
                self.update = UpdateState::Downloading(update.clone(), 0);
                cx.notify();
                cx.spawn(async move |this, cx| {
                    while let Ok(done) = percent.recv().await {
                        this.update(cx, |this, cx| {
                            this.update = UpdateState::Downloading(update.clone(), done);
                            cx.notify();
                        })?;
                    }
                    let result = job.await;
                    this.update(cx, |this, cx| {
                        this.update = match result {
                            Ok(file) => UpdateState::Ready(update, file),
                            Err(error) => UpdateState::Failed(error),
                        };
                        cx.notify();
                    })
                })
                .detach();
            }
            UpdateState::Ready(_, file) if !self.demo => {
                // The installer waits for this program to close, replaces it and starts it again.
                match crate::sys::start_installer(file) {
                    Ok(()) => cx.quit(),
                    Err(error) => {
                        self.engine
                            .log("update", &format!("the installer did not start: {error}"));
                        self.update = UpdateState::Failed(Error::Failed);
                        cx.notify();
                    }
                }
            }
            UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Ready(..) => {}
            _ => self.check_update(false, cx),
        }
    }

    // Report

    pub fn copy_report(&mut self, cx: &mut Context<Self>) {
        if let Some(diagnosis) = &self.diagnosing.result.value {
            let text = report::diagnosis(
                diagnosis,
                self.dns.value.as_deref(),
                self.speed.result.value.as_ref(),
                cx.lang(),
            );
            self.copy(
                text,
                cx.tr("The report is copied.", "Raportul e copiat."),
                cx,
            );
        }
    }

    pub fn copy_provider_report(&mut self, days: u32, cx: &mut Context<Self>) {
        let job = self.engine.report(days);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| match result {
                Ok(found) => {
                    let text = report::provider(&found, cx.lang());
                    this.copy(
                        text,
                        cx.tr(
                            "The report for your provider is copied.",
                            "Raportul pentru furnizor e copiat.",
                        ),
                        cx,
                    );
                }
                Err(error) => this.toast(Tone::Bad, text::error(error, cx.lang()), cx),
            })
        })
        .detach();
    }

    pub fn open_log(&mut self, cx: &mut Context<Self>) {
        let job = self.engine.export_log();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| match result {
                Ok(file) => cx.open_with_system(&file),
                Err(error) => this.toast(Tone::Bad, text::error(error, cx.lang()), cx),
            })
        })
        .detach();
    }

    pub fn import_net_watch(&mut self, cx: &mut Context<Self>) {
        let job = self.engine.import_net_watch();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |this, cx| {
                let lang = cx.lang();
                match result {
                    Ok(found) => {
                        let outages = text::count(
                            found.outages.into(),
                            ("outage", "outages"),
                            ("cădere", "căderi"),
                            lang,
                        );
                        let text = lang.pick("Imported:", "Importat:");
                        this.toast(Tone::Good, format!("{text} {outages}."), cx);
                        this.load_history(cx);
                        this.load_outages(cx);
                    }
                    Err(error) => this.toast(Tone::Bad, text::error(error, lang), cx),
                }
            })
        })
        .detach();
    }

    pub fn copy(&mut self, text: String, said: &'static str, cx: &mut Context<Self>) {
        // The demo leaves the clipboard of whoever tries it alone.
        if !self.demo {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        self.toast(Tone::Good, said, cx);
    }

    // Messages

    pub fn toast(&mut self, tone: Tone, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        let text = text.into();
        self.toasts.retain(|t| t.text != text);
        if self.toasts.len() >= 3 {
            self.toasts.remove(0);
        }
        self.next_toast += 1;
        let id = self.next_toast;
        self.toasts.push(Toast { id, tone, text });
        let time = Duration::from_secs(if tone == Tone::Good { 4 } else { 8 });
        let timer = cx.background_executor().timer(time);
        cx.spawn(async move |this, cx| {
            timer.await;
            this.update(cx, |this, cx| this.close_toast(id, cx))
        })
        .detach();
        cx.notify();
    }

    pub fn close_toast(&mut self, id: u32, cx: &mut Context<Self>) {
        self.toasts.retain(|t| t.id != id);
        cx.notify();
    }

    pub fn answer_confirm(&mut self, yes: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirm) = self.confirm.take()
            && yes
        {
            (confirm.run)(self, window, cx);
        }
        cx.notify();
    }
}

fn split(result: Result<nd_core::BoostOutcome, Error>) -> (Result<(), Error>, u32) {
    match result {
        Ok(outcome) => (Ok(()), outcome.refused),
        Err(error) => (Err(error), 0),
    }
}

/// Runs `act` every `period` for as long as the model lives.
pub fn every(
    model: WeakEntity<Model>,
    period: Duration,
    cx: &App,
    act: impl Fn(&mut AsyncApp) + 'static,
) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(period).await;
            if model.upgrade().is_none() {
                break;
            }
            act(cx);
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_answer_counts() {
        let mut slot = Slot::default();
        let first = slot.begin();
        let second = slot.begin();
        assert!(slot.finish(second, Ok("new")));
        assert!(!slot.finish(first, Ok("old")));
        assert_eq!(slot.value, Some("new"));
        assert!(!slot.busy);
    }

    #[test]
    fn a_short_slow_test_still_has_a_result() {
        assert_eq!(settled(&[]), None);
        assert_eq!(settled(&[0.0, 0.0]), None);
        assert_eq!(settled(&[0.02, 0.05, 0.05, 0.05]), Some(0.05));
    }

    #[test]
    fn a_failure_keeps_the_last_good_answer() {
        let mut slot = Slot::default();
        let ticket = slot.begin();
        slot.finish(ticket, Ok(1));
        let ticket = slot.begin();
        slot.finish(ticket, Err(Error::Failed));
        assert_eq!((slot.value, slot.error), (Some(1), Some(Error::Failed)));
    }
}
