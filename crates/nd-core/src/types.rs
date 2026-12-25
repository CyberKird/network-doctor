use std::net::{IpAddr, Ipv4Addr};

use serde::{Deserialize, Serialize};

/// Unix time in milliseconds.
pub type Millis = i64;

/// Why something did not work. The details, for support, are in the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Error {
    Cancelled,
    /// The user dismissed the system's permission prompt.
    Declined,
    /// It may still have been applied.
    TimedOut,
    Unsupported,
    /// No connected interface to act on.
    NoConnection,
    /// Unplugged or removed since the list was read.
    AdapterMissing,
    /// The driver has nothing left to optimise.
    NothingToDo,
    /// The driver or the system refused every change; nothing was modified.
    Refused,
    /// Nothing out there can be reached. Not the same as a slow line.
    Offline,
    /// The internet works, but the speed or update server does not answer.
    NoAnswer,
    /// Too many speed tests in a row.
    TooManyRequests,
    /// The server answered with an error.
    ServerError,
    /// The connection broke in the middle.
    ConnectionLost,
    /// A file could not be read or written.
    Disk,
    /// The downloaded update does not match its published checksum.
    BadChecksum,
    /// A file to import is missing or holds nothing usable.
    NothingToImport,
    Failed,
    /// A bug in the engine.
    Internal,
}

// Settings

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    En,
    Ro,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    System,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowPlacement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorSettings {
    pub enabled: bool,
    pub notify: bool,
    /// Seconds between checks, 15 to 300.
    pub ping_seconds: u32,
    /// Minutes between small speed probes, 5 to 240. 0 means never.
    pub speed_minutes: u32,
    /// No more speed probes after this much data in a day. 0 means no limit.
    pub daily_limit_mb: u32,
}

impl Default for MonitorSettings {
    fn default() -> Self {
        Self { enabled: false, notify: true, ping_seconds: 30, speed_minutes: 10, daily_limit_mb: 500 }
    }
}

/// What the user can change. The engine keeps its own data (boosts, home
/// network, password) apart, so saving these can never lose it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub language: Language,
    pub theme: Theme,
    pub motion: Motion,
    pub check_updates: bool,
    pub monitor: MonitorSettings,
    pub window: Option<WindowPlacement>,
    /// The hint that the app stays in the tray was shown once.
    pub tray_hint_shown: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::System,
            theme: Theme::System,
            motion: Motion::System,
            check_updates: true,
            monitor: MonitorSettings::default(),
            window: None,
            tray_hint_shown: false,
        }
    }
}

// Router

#[derive(Clone, PartialEq, Eq)]
pub enum Password {
    None,
    Saved(String),
    /// Saved, but the system cannot decrypt it any more. Ask for it again.
    Unreadable,
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Saved(_) => "Saved(..)",
            Self::Unreadable => "Unreadable",
        })
    }
}

/// For the main button: open `http://{gateway}` and copy the password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouterAccess {
    pub gateway: Ipv4Addr,
    pub password: Password,
}

// Diagnostics

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Router,
    /// 8.8.8.8
    Google,
    /// 1.1.1.1
    Cloudflare,
    /// google.com, so with a name to look up first
    Website,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub target: Target,
    /// None if the name could not be looked up.
    pub address: Option<IpAddr>,
    /// Average round trip; None if nothing answered.
    pub ms: Option<f32>,
    pub loss_pct: f32,
    /// Mean change between consecutive round trips.
    pub jitter_ms: f32,
}

/// The first broken link from this computer outwards, then the quality.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Verdict {
    NoNetwork,
    /// Hotel or café network that wants a login in the browser first.
    LoginPage,
    RouterSilent,
    NoInternet,
    DnsDown,
    /// Loss or jitter already on the way to the router.
    UnstableToRouter,
    UnstableBeyondRouter,
    HighLatency,
    /// Internet works, but ping is blocked, so there is no quality to report.
    PingBlocked,
    Good,
}

impl Verdict {
    pub fn severity(self) -> Severity {
        use Verdict::*;
        match self {
            NoNetwork | RouterSilent | NoInternet | DnsDown => Severity::Error,
            LoginPage | UnstableToRouter | UnstableBeyondRouter | HighLatency => Severity::Warning,
            PingBlocked | Good => Severity::Good,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Severity {
    Good,
    Warning,
    Error,
    /// Nothing measured yet, or nothing to judge.
    Neutral,
}

/// What the home screen needs, in well under a second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuickCheck {
    pub at: Millis,
    pub gateway: Option<Ipv4Addr>,
    pub router_ms: Option<f32>,
    pub internet_ms: Option<f32>,
    pub online: bool,
    pub verdict: Verdict,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DiagnosisStep {
    Reading(Reading),
    Dns { works: bool },
    IpConfig(Vec<InterfaceInfo>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnosis {
    pub at: Millis,
    pub gateway: Option<Ipv4Addr>,
    pub readings: Vec<Reading>,
    pub dns_works: bool,
    pub online: bool,
    pub verdict: Verdict,
    pub interfaces: Vec<InterfaceInfo>,
}

/// The useful part of `ipconfig`, for connected interfaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterfaceInfo {
    pub name: String,
    pub description: String,
    pub mac: Option<String>,
    /// With prefix length.
    pub addresses: Vec<(IpAddr, u8)>,
    pub gateways: Vec<IpAddr>,
    pub dns: Vec<IpAddr>,
    /// None where the system does not tell.
    pub dhcp: Option<bool>,
}

// DNS

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DnsProvider {
    Cloudflare,
    Google,
    Quad9,
    OpenDns,
    /// The server in use, when it is none of the above.
    System,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DnsRow {
    pub provider: DnsProvider,
    pub server: IpAddr,
    /// Median answer time; None if it mostly did not answer.
    pub ms: Option<f32>,
    pub current: bool,
}

// Repairs

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolId {
    FlushDns,
    RenewIp,
    RestartAdapter,
    /// 1.1.1.1 and 8.8.8.8, with their IPv6 counterparts where IPv6 is in use.
    PublicDns,
    /// Undoes PublicDns: the servers handed out by the router.
    AutomaticDns,
    ResetWinsock,
    ResetNetwork,
    RestartService,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolCost {
    /// Runs without interrupting anything, no confirmation needed.
    None,
    BriefDisconnect,
    ChangesDns,
    NeedsReboot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool {
    pub id: ToolId,
    /// False where the system has no such thing; show why instead of a button.
    pub available: bool,
    /// The system will ask for permission.
    pub elevated: bool,
    pub cost: ToolCost,
}

// Adapters

/// Stable across renames.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AdapterId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterKind {
    Wifi,
    Ethernet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterStatus {
    Connected,
    Disconnected,
    Disabled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Adapter {
    pub id: AdapterId,
    pub name: String,
    pub description: String,
    pub kind: AdapterKind,
    pub status: AdapterStatus,
    /// Bits per second while connected.
    pub link_bps: Option<u64>,
    pub boosted: bool,
    /// Switching it off leaves the computer without a network.
    pub only_connection: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoostOutcome {
    pub changed: u32,
    /// Settings the driver would not accept. The rest are in effect.
    pub refused: u32,
}

// Guided repair

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Link {
    Adapter,
    Router,
    Internet,
    Dns,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkState {
    Works,
    /// Not reached, because an earlier link is broken.
    Skipped,
    AdapterDisabled,
    /// No cable, or no Wi-Fi network joined.
    NotConnected,
    /// Connected, but the router gave it no address.
    NoAddress,
    /// Neither ping nor any TCP port of the router answers.
    Silent,
    LoginPage,
    NoInternet,
    NamesFail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkCheck {
    pub link: Link,
    pub state: LinkState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepairAction {
    /// Ask first, then `run_tool`.
    Tool(ToolId),
    /// Ask first, then `set_adapter_enabled(id, true)`.
    EnableAdapter(AdapterId),
    /// Plug in the cable or join a Wi-Fi network.
    ConnectNetwork,
    /// The main button: the router's page, to restart it.
    OpenRouter,
    /// Any http page shows the login.
    OpenBrowser,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepairPlan {
    pub checks: Vec<LinkCheck>,
    pub verdict: Verdict,
    /// One step, never run by the engine on its own. None when all is well.
    pub action: Option<RepairAction>,
}

// Speed

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpeedPhase {
    Latency,
    Download,
    Upload,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedProgress {
    pub phase: SpeedPhase,
    /// 0 in the latency phase.
    pub mbps: f32,
    /// Transferred in this phase.
    pub bytes: u64,
    /// 0 until the first byte arrives: "connecting".
    pub elapsed_ms: u32,
    /// Grows on slow lines, which are measured for longer.
    pub total_ms: u32,
}

/// How much calls and games suffer while the line is busy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Grade {
    APlus,
    A,
    B,
    C,
    D,
    F,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedResult {
    pub at: Millis,
    pub download_mbps: f32,
    /// None if it could not be measured; the rest is still valid.
    pub upload_mbps: Option<f32>,
    pub idle_ms: Option<f32>,
    pub download_ms: Option<f32>,
    pub upload_ms: Option<f32>,
    /// Extra delay under load.
    pub bufferbloat_ms: Option<f32>,
    pub grade: Option<Grade>,
    /// Stopped by the user or by the line before the figures had settled. They
    /// are what was measured until then.
    pub interrupted: bool,
}

// Wi-Fi

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Band {
    Ghz2,
    Ghz5,
    Ghz6,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WifiNetwork {
    /// Empty for a hidden network.
    pub ssid: String,
    pub bssid: String,
    pub signal_pct: u8,
    pub rssi_dbm: Option<i32>,
    pub band: Band,
    pub channel: u32,
    /// Same name as the network in use, e.g. another access point.
    pub own: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WifiLink {
    pub ssid: String,
    pub bssid: String,
    pub signal_pct: u8,
    pub band: Band,
    pub channel: u32,
    /// Wi-Fi generation: 4, 5, 6, 7. None for older or unknown.
    pub generation: Option<u8>,
    pub down_mbps: Option<f32>,
    pub up_mbps: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiAdvice {
    /// The same network is in reach on 5 GHz.
    Use5Ghz,
    BetterChannel {
        current: u32,
        suggested: u32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiUnavailable {
    NoAdapter,
    /// Airplane mode, or the adapter is off.
    RadioOff,
    /// Windows hides Wi-Fi data until location access is on. Offer
    /// `ms-settings:privacy-location`.
    NeedsLocation,
    Unsupported,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wifi {
    Unavailable(WifiUnavailable),
    Available {
        link: Option<WifiLink>,
        /// Strongest first.
        networks: Vec<WifiNetwork>,
        advice: Option<WifiAdvice>,
    },
}

// History

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Range {
    Day,
    Week,
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatencyPoint {
    /// Start of the interval this averages.
    pub at: Millis,
    pub router_ms: Option<f32>,
    pub internet_ms: Option<f32>,
    pub loss_pct: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpeedSource {
    /// A test the user ran.
    #[serde(rename = "t")]
    Test,
    /// The monitor's own probes.
    #[serde(rename = "4")]
    MonitorV4,
    #[serde(rename = "6")]
    MonitorV6,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedPoint {
    pub at: Millis,
    pub source: SpeedSource,
    pub download_mbps: f32,
    pub upload_mbps: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// At most a few hundred points, whatever the range. Oldest first.
    pub latency: Vec<LatencyPoint>,
    pub speed: Vec<SpeedPoint>,
}

// Monitor

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MonitorState {
    /// Nothing measured yet.
    #[default]
    Pending,
    Ok,
    /// Speed looks fine, but packets get lost: calls and games suffer.
    Loss,
    /// IPv4 crawls while IPv6 is fast: the provider's IPv4 tunnel (DS-Lite) is overloaded.
    Dslite,
    /// The router stopped answering DNS for every device; traffic still flows.
    Dns,
    Slow,
    Down,
    /// Not even the router can be reached.
    Lan,
    V6only,
    /// This connection has IPv6, but it is dead. Harmless.
    V4only,
    /// Not the home network, so nothing is recorded against the provider.
    Away,
}

impl MonitorState {
    pub fn severity(self) -> Severity {
        use MonitorState::*;
        match self {
            Ok | V4only => Severity::Good,
            Dslite | Dns | V6only | Loss => Severity::Warning,
            Slow | Down | Lan => Severity::Error,
            Pending | Away => Severity::Neutral,
        }
    }
}

/// Where packets start to disappear, from this computer outwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Segment {
    Lan,
    /// The line between the router and the provider.
    FirstHop,
    Provider,
    BeyondProvider,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StackReading {
    pub loss_pct: f32,
    pub ms: Option<f32>,
    /// None when this check had no speed probe, or the probe failed.
    pub mbps: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hop {
    /// 1 is the router.
    pub number: u8,
    pub address: Ipv4Addr,
    pub loss_pct: f32,
    pub ms: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProbeKind {
    /// No speed probe in this check.
    Ping,
    Small,
    /// A small probe looked bad, so a large one checked it.
    Confirmed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub at: Millis,
    pub state: MonitorState,
    pub home: bool,
    pub gateway: Option<Ipv4Addr>,
    /// Measured through a VPN, so it proves nothing about the provider.
    pub vpn: bool,
    pub v4: StackReading,
    /// None when this connection has no IPv6 address.
    pub v6: Option<StackReading>,
    pub router_loss_pct: f32,
    pub router_ms: Option<f32>,
    pub dns_router_ms: Option<f32>,
    pub dns_public_ms: Option<f32>,
    pub hops: Vec<Hop>,
    pub segment: Option<Segment>,
    pub probe: ProbeKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasuredSpeed {
    pub at: Millis,
    pub v4: Option<f32>,
    pub v6: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorWarning {
    /// Another program holds the log. The rows wait in memory.
    LogLocked { waiting: u32 },
    /// No more speed probes today.
    DataLimit,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorStatus {
    /// False when the monitor is off.
    pub running: bool,
    pub state: MonitorState,
    /// When the current state began.
    pub since: Option<Millis>,
    pub sample: Option<Sample>,
    /// Outlives the samples that had no speed probe.
    pub speed: Option<MeasuredSpeed>,
    pub measuring: bool,
    pub data_today_mb: f32,
    /// The learned home router. None before the first check.
    pub home: Option<Ipv4Addr>,
    pub warning: Option<MonitorWarning>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outage {
    pub start: Millis,
    /// None while it is still going on.
    pub end: Option<Millis>,
    /// The worst state it went through.
    pub state: MonitorState,
    pub segment: Option<Segment>,
    pub vpn: bool,
}

/// Facts for the provider. Outages through a VPN are left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub from: Millis,
    pub to: Millis,
    /// Share of the measured time without an outage.
    pub uptime_pct: Option<f32>,
    pub measured_ms: i64,
    pub outage_ms: i64,
    /// Oldest first.
    pub outages: Vec<Outage>,
    pub speed_v4: Option<SpeedStats>,
    pub speed_v6: Option<SpeedStats>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeedStats {
    pub tests: u32,
    pub min: f32,
    pub median: f32,
    pub max: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Imported {
    pub rows: u32,
    pub outages: u32,
}

// Updates

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    /// False where the app cannot install it by itself; open `page` instead.
    pub installable: bool,
    pub page: String,
}

/// Percent, 0 to 100.
pub type DownloadProgress = u8;

// Events

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// An interface, address or route changed. Check again, once things settle.
    NetworkChanged,
    /// After every check, and when measuring starts or stops.
    Monitor(MonitorStatus),
    /// Worth a system notification; only sent when `notify` is on.
    MonitorAlert { from: MonitorState, to: MonitorState, segment: Option<Segment> },
    /// The settings could not be written. They hold until the app closes.
    SettingsNotSaved,
}

/// Wall clock in the user's time zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalTime {
    pub fn new(at: Millis) -> Self {
        let t = jiff::Timestamp::from_millisecond(at)
            .unwrap_or_default()
            .to_zoned_datetime(jiff::tz::TimeZone::system());
        Self {
            year: t.year(),
            month: t.month() as u8,
            day: t.day() as u8,
            hour: t.hour() as u8,
            minute: t.minute() as u8,
            second: t.second() as u8,
        }
    }
}

pub fn now() -> Millis {
    jiff::Timestamp::now().as_millisecond()
}
