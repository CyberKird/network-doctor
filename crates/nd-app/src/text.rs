//! Every word in the window, in English and Romanian, plus how numbers and times are written.

use gpui::{App, Global};
use nd_core::{
    AdapterStatus, Band, DnsProvider, Error, Grade, Language, Link, LinkState, LocalTime, Millis,
    MonitorState, Segment, Target, ToolCost, ToolId, Verdict, WifiUnavailable,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Ro,
}

impl Global for Lang {}

impl Lang {
    pub fn resolve(choice: Language, system: &str) -> Self {
        match choice {
            Language::En => Self::En,
            Language::Ro => Self::Ro,
            Language::System if system.to_ascii_lowercase().starts_with("ro") => Self::Ro,
            Language::System => Self::En,
        }
    }

    pub fn pick<T>(self, en: T, ro: T) -> T {
        match self {
            Self::En => en,
            Self::Ro => ro,
        }
    }
}

pub trait ActiveLang {
    fn lang(&self) -> Lang;
    /// The text for the language in use.
    fn tr(&self, en: &'static str, ro: &'static str) -> &'static str {
        self.lang().pick(en, ro)
    }
}

impl ActiveLang for App {
    fn lang(&self) -> Lang {
        *self.global::<Lang>()
    }
}

/// A number with the decimal mark of the language.
pub fn number(value: f32, decimals: usize, lang: Lang) -> String {
    let text = format!("{value:.decimals$}");
    lang.pick(text.clone(), text.replace('.', ","))
}

pub fn ms(value: f32, lang: Lang) -> String {
    if value < 10.0 && value.fract() >= 0.05 {
        number(value, 1, lang)
    } else {
        number(value, 0, lang)
    }
}

/// A speed in megabits, in the unit that shows it best. A slow line is never "0".
pub fn speed(mbps: f32, lang: Lang) -> (String, &'static str) {
    let kbps = mbps * 1000.0;
    if mbps >= 99.95 {
        (number(mbps, 0, lang), "Mb/s")
    } else if mbps >= 0.995 {
        (number(mbps, 1, lang), "Mb/s")
    } else if kbps >= 99.5 {
        let text = number(mbps, 2, lang);
        // "0.1" reads better than "0.10".
        (
            text.strip_suffix('0').map_or(text.clone(), Into::into),
            "Mb/s",
        )
    } else if kbps >= 0.95 {
        (number(kbps, 0, lang), "kb/s")
    } else if mbps > 0.0 {
        (lang.pick("under 1", "sub 1").into(), "kb/s")
    } else {
        ("0".into(), "Mb/s")
    }
}

pub fn speed_text(mbps: f32, lang: Lang) -> String {
    let (number, unit) = speed(mbps, lang);
    format!("{number} {unit}")
}

pub fn data(bytes: u64, lang: Lang) -> String {
    let (value, decimals, unit) = match bytes as f64 {
        b if b >= 999.5e6 => (b / 1e9, 1, "GB"),
        b if b >= 9.95e6 => (b / 1e6, 0, "MB"),
        b if b >= 999.5e3 => (b / 1e6, 1, "MB"),
        b if b >= 1e3 => (b / 1e3, 0, "KB"),
        b => (b, 0, "B"),
    };
    format!("{} {unit}", number(value as f32, decimals, lang))
}

pub fn clock(at: Millis) -> String {
    let t = LocalTime::new(at);
    format!("{:02}:{:02}", t.hour, t.minute)
}

const MONTHS: [(&str, &str); 12] = [
    ("Jan", "ian."),
    ("Feb", "feb."),
    ("Mar", "mar."),
    ("Apr", "apr."),
    ("May", "mai"),
    ("Jun", "iun."),
    ("Jul", "iul."),
    ("Aug", "aug."),
    ("Sep", "sept."),
    ("Oct", "oct."),
    ("Nov", "nov."),
    ("Dec", "dec."),
];

pub fn day(at: Millis, lang: Lang) -> String {
    let t = LocalTime::new(at);
    let (en, ro) = MONTHS[(t.month.clamp(1, 12) - 1) as usize];
    format!("{} {}", t.day, lang.pick(en, ro))
}

/// The time today, otherwise the day and the time.
pub fn moment(at: Millis, now: Millis, lang: Lang) -> String {
    let (a, b) = (LocalTime::new(at), LocalTime::new(now));
    if (a.year, a.month, a.day) == (b.year, b.month, b.day) {
        clock(at)
    } else {
        format!("{}, {}", day(at, lang), clock(at))
    }
}

pub fn stamp(at: Millis) -> String {
    let t = LocalTime::new(at);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.year, t.month, t.day, t.hour, t.minute
    )
}

/// Romanian puts "de" between a number and its noun from 20 on, except after 1 to 19 hundreds.
pub fn count(n: i64, en: (&str, &str), ro: (&str, &str), lang: Lang) -> String {
    match lang {
        Lang::En => format!("{n} {}", if n == 1 { en.0 } else { en.1 }),
        Lang::Ro if n == 1 => format!("{n} {}", ro.0),
        Lang::Ro if n == 0 || (1..=19).contains(&(n % 100)) => format!("{n} {}", ro.1),
        Lang::Ro => format!("{n} de {}", ro.1),
    }
}

pub fn duration(ms: i64, lang: Lang) -> String {
    let seconds = (ms + 500) / 1000;
    if seconds < 60 {
        return count(seconds, ("second", "seconds"), ("secundă", "secunde"), lang);
    }
    let minutes = (seconds + 30) / 60;
    if minutes < 60 {
        return count(minutes, ("minute", "minutes"), ("minut", "minute"), lang);
    }
    let (hours, minutes) = (minutes / 60, minutes % 60);
    if hours < 24 {
        return if minutes == 0 {
            format!("{hours} h")
        } else {
            format!("{hours} h {minutes} min")
        };
    }
    count(hours / 24, ("day", "days"), ("zi", "zile"), lang)
}

/// What is wrong in one line, and what to do about it.
pub fn verdict(verdict: Verdict, lang: Lang) -> (&'static str, &'static str) {
    use Verdict::*;
    let (en, ro) = match verdict {
        NoNetwork => (
            (
                "You are not connected to any network",
                "Check the cable or join a Wi-Fi network. The adapter may also be switched off.",
            ),
            (
                "Nu ești conectat la nicio rețea",
                "Verifică dacă e băgat cablul sau pornit Wi-Fi-ul. Adaptorul poate fi și oprit.",
            ),
        ),
        LoginPage => (
            (
                "This network wants you to sign in",
                "Open the browser and accept the page of the hotel, café or company.",
            ),
            (
                "Rețeaua cere autentificare",
                "Deschide browserul și acceptă pagina hotelului, a cafenelei sau a firmei.",
            ),
        ),
        RouterSilent => (
            (
                "The router does not answer",
                "If its own page does not open either, unplug it for 10 seconds and plug it back in.",
            ),
            (
                "Routerul nu răspunde",
                "Dacă nici pagina lui nu se deschide, scoate-l din priză 10 secunde și pornește-l din nou.",
            ),
        ),
        NoInternet => (
            (
                "The router works, the internet does not",
                "Restart the router. If it is not back in a few minutes, the problem is at your provider.",
            ),
            (
                "Routerul merge, internetul nu",
                "Repornește routerul. Dacă nu revine în câteva minute, problema e la furnizor.",
            ),
        ),
        DnsDown => (
            (
                "The internet works, but DNS does not",
                "Sites do not open by name. Clear the DNS cache first, then try public DNS.",
            ),
            (
                "Internetul merge, dar DNS-ul nu",
                "Site-urile nu se deschid după nume. Golește cache-ul DNS, apoi încearcă un DNS public.",
            ),
        ),
        UnstableToRouter => (
            (
                "The link to the router is unstable",
                "Packets get lost inside your home. Move closer to the router or use a cable.",
            ),
            (
                "Legătura cu routerul e instabilă",
                "Se pierd pachete încă din casă. Apropie-te de router sau treci pe cablu.",
            ),
        ),
        UnstableBeyondRouter => (
            (
                "Unstable connection after the router",
                "Packets get lost or arrive unevenly. Restart the router; if it stays like this, send the report to your provider.",
            ),
            (
                "Conexiune instabilă după router",
                "Se pierd pachete sau întârzierea variază. Repornește routerul; dacă rămâne așa, trimite raportul furnizorului.",
            ),
        ),
        HighLatency => (
            (
                "The internet works, but answers slowly",
                "Stop downloads and the VPN, then check again.",
            ),
            (
                "Internetul merge, dar răspunde greu",
                "Oprește descărcările și VPN-ul, apoi verifică din nou.",
            ),
        ),
        PingBlocked => (
            (
                "The internet works",
                "This network blocks ping, so response times are missing. That is not a fault.",
            ),
            (
                "Internetul merge",
                "Rețeaua blochează pingul, așa că lipsesc timpii de răspuns. Nu e o defecțiune.",
            ),
        ),
        Good => (("The internet works", ""), ("Internetul merge", "")),
    };
    lang.pick(en, ro)
}

/// Always what happened and what to do next.
pub fn error(error: Error, lang: Lang) -> &'static str {
    use Error::*;
    let (en, ro) = match error {
        Cancelled => ("Stopped.", "Oprit."),
        Declined => (
            "Cancelled: the permission prompt was not confirmed.",
            "Anulat: nu ai confirmat cererea de administrator.",
        ),
        TimedOut => (
            "It took too long, and it may still have been applied. Check the result, details are in the log.",
            "A durat prea mult și e posibil să se fi aplicat totuși. Verifică rezultatul, detaliile sunt în jurnal.",
        ),
        Unsupported => (
            "This system does not have that.",
            "Sistemul acesta nu are așa ceva.",
        ),
        NoConnection => (
            "No connected adapter. Plug in the cable or join a Wi-Fi network first.",
            "Niciun adaptor conectat. Bagă întâi cablul sau conectează-te la Wi-Fi.",
        ),
        AdapterMissing => (
            "The adapter is no longer there. Refresh the list.",
            "Adaptorul nu mai e conectat. Reîmprospătează lista.",
        ),
        NothingToDo => (
            "The driver is already set for performance.",
            "Driverul e deja setat pentru performanță.",
        ),
        Refused => (
            "The driver refused the changes. Nothing was modified.",
            "Driverul a refuzat schimbările. Nu s-a modificat nimic.",
        ),
        Offline => ("There is no internet right now.", "Acum nu e internet."),
        NoAnswer => (
            "The server cannot be reached. Check the connection and try again.",
            "Serverul nu poate fi contactat. Verifică conexiunea și încearcă din nou.",
        ),
        TooManyRequests => (
            "Too many tests in a row. Try again in a few minutes.",
            "Prea multe teste la rând. Încearcă din nou peste câteva minute.",
        ),
        ServerError => (
            "The server has a problem. Try again later.",
            "Serverul are o problemă. Încearcă mai târziu.",
        ),
        ConnectionLost => (
            "The connection dropped in the middle. Try again.",
            "Conexiunea a căzut la mijloc. Încearcă din nou.",
        ),
        Disk => (
            "The file could not be written. Check the free space and try again.",
            "Fișierul nu a putut fi scris. Verifică spațiul liber și încearcă din nou.",
        ),
        BadChecksum => (
            "The download is damaged and was discarded. Try again.",
            "Descărcarea e deteriorată și a fost aruncată. Încearcă din nou.",
        ),
        NothingToImport => (
            "There is nothing usable to import.",
            "Nu e nimic de importat.",
        ),
        Failed => (
            "It did not work. Details are in the log.",
            "Nu a mers. Detaliile sunt în jurnal.",
        ),
        Internal => (
            "Something broke in the app. Details are in the log.",
            "S-a stricat ceva în aplicație. Detaliile sunt în jurnal.",
        ),
    };
    lang.pick(en, ro)
}

pub struct ToolText {
    pub name: &'static str,
    pub when: &'static str,
    pub title: &'static str,
    pub body: &'static str,
    pub action: &'static str,
    pub done: &'static str,
}

pub fn tool(id: ToolId, lang: Lang) -> ToolText {
    let t = |name, when, title, body, action, done| ToolText {
        name,
        when,
        title,
        body,
        action,
        done,
    };
    use ToolId::*;
    match (id, lang) {
        (FlushDns, Lang::En) => t(
            "Clear the DNS cache",
            "One site does not open while the rest work.",
            "Clear the DNS cache?",
            "Remembered addresses are deleted and asked for again. The connection stays up.",
            "Clear",
            "The DNS cache is empty.",
        ),
        (FlushDns, Lang::Ro) => t(
            "Golește cache-ul DNS",
            "Un site anume nu se deschide, dar restul merg.",
            "Golești cache-ul DNS?",
            "Adresele memorate se șterg și se cer din nou. Conexiunea nu se întrerupe.",
            "Golește",
            "Cache-ul DNS e gol.",
        ),
        (RenewIp, Lang::En) => t(
            "Renew the IP address",
            "The router is connected, but the internet does not work or two devices share an address.",
            "Ask for a new IP address?",
            "The computer gives up its address and asks the router for another. The network drops for a few seconds, so downloads and calls are cut off.",
            "Renew",
            "The IP address is renewed.",
        ),
        (RenewIp, Lang::Ro) => t(
            "Reînnoiește IP-ul",
            "Ești conectat la router, dar internetul nu merge sau apare un conflict de IP.",
            "Ceri o adresă IP nouă?",
            "Calculatorul renunță la adresa IP și cere alta de la router. Rețeaua cade câteva secunde, iar descărcările și apelurile se întrerup.",
            "Reînnoiește",
            "Adresa IP e reînnoită.",
        ),
        (RestartAdapter, Lang::En) => t(
            "Restart the adapter",
            "The connection hangs or stays at a low speed.",
            "Restart the network adapter?",
            "The adapter in use switches off and on again. The network drops for a few seconds, so downloads and calls are cut off.",
            "Restart",
            "The adapter has restarted.",
        ),
        (RestartAdapter, Lang::Ro) => t(
            "Repornește adaptorul",
            "Conexiunea s-a blocat sau a rămas la o viteză mică.",
            "Repornești adaptorul de rețea?",
            "Adaptorul folosit se oprește și pornește la loc. Rețeaua cade câteva secunde, iar descărcările și apelurile se întrerup.",
            "Repornește",
            "Adaptorul a repornit.",
        ),
        (PublicDns, Lang::En) => t(
            "Use public DNS",
            "Sites open slowly, or the DNS of your provider does not answer.",
            "Switch to public DNS?",
            "The adapter in use will ask 1.1.1.1 (Cloudflare) and 8.8.8.8 (Google) instead of the servers from the router. “Automatic DNS” undoes it.",
            "Switch",
            "DNS is set to 1.1.1.1 and 8.8.8.8.",
        ),
        (PublicDns, Lang::Ro) => t(
            "Folosește un DNS public",
            "Site-urile se deschid greu sau DNS-ul furnizorului nu răspunde.",
            "Treci pe un DNS public?",
            "Adaptorul folosit va întreba 1.1.1.1 (Cloudflare) și 8.8.8.8 (Google) în locul serverelor primite de la router. „DNS automat” anulează schimbarea.",
            "Schimbă DNS-ul",
            "DNS-ul e setat pe 1.1.1.1 și 8.8.8.8.",
        ),
        (AutomaticDns, Lang::En) => t(
            "Automatic DNS",
            "You want to go back to the servers handed out by the router.",
            "Go back to automatic DNS?",
            "The adapter in use will ask the DNS servers it gets from the router. Servers set by hand are removed.",
            "Go back",
            "DNS comes from the router again.",
        ),
        (AutomaticDns, Lang::Ro) => t(
            "DNS automat",
            "Vrei înapoi serverele primite de la router.",
            "Revii la DNS automat?",
            "Adaptorul folosit va întreba serverele DNS primite de la router. Cele setate manual se șterg.",
            "Revino",
            "DNS-ul vine din nou de la router.",
        ),
        (ResetWinsock, Lang::En) => t(
            "Reset Winsock",
            "Only some programs lost the internet, usually after a VPN or an antivirus.",
            "Reset Winsock?",
            "The link between programs and the network goes back to its original state. Some VPN or antivirus programs may need reinstalling. It takes effect after you restart the computer.",
            "Reset",
            "Winsock is reset. Restart the computer to finish.",
        ),
        (ResetWinsock, Lang::Ro) => t(
            "Resetează Winsock",
            "Doar unele programe nu mai au internet, de obicei după un VPN sau un antivirus.",
            "Resetezi Winsock?",
            "Legătura dintre programe și rețea revine la starea inițială. Unele programe VPN sau antivirus pot cere reinstalare. Se aplică abia după ce repornești calculatorul.",
            "Resetează",
            "Winsock e resetat. Repornește calculatorul ca să se aplice.",
        ),
        (ResetNetwork, Lang::En) => t(
            "Reset all network settings",
            "Nothing else helped.",
            "Reset the whole network configuration?",
            "TCP/IP, Winsock and the DNS cache are reset. Addresses and DNS servers set by hand are lost. It takes effect after you restart the computer.",
            "Reset everything",
            "The network is reset. Restart the computer to finish.",
        ),
        (ResetNetwork, Lang::Ro) => t(
            "Resetează toată rețeaua",
            "Nimic altceva nu a ajutat.",
            "Resetezi toată configurația de rețea?",
            "Se resetează TCP/IP, Winsock și cache-ul DNS. Adresele IP și serverele DNS setate manual se pierd. Se aplică abia după ce repornești calculatorul.",
            "Resetează tot",
            "Rețeaua e resetată. Repornește calculatorul ca să se aplice.",
        ),
        (RestartService, Lang::En) => t(
            "Restart the network service",
            "The connection hangs and restarting the adapter did not help.",
            "Restart the network service?",
            "All connections close and come back. The network drops for a few seconds.",
            "Restart",
            "The network service has restarted.",
        ),
        (RestartService, Lang::Ro) => t(
            "Repornește serviciul de rețea",
            "Conexiunea s-a blocat și repornirea adaptorului nu a ajutat.",
            "Repornești serviciul de rețea?",
            "Toate conexiunile se închid și se refac. Rețeaua cade câteva secunde.",
            "Repornește",
            "Serviciul de rețea a repornit.",
        ),
    }
}

pub fn cost(cost: ToolCost, lang: Lang) -> &'static str {
    let (en, ro) = match cost {
        ToolCost::None => ("No interruption", "Fără întrerupere"),
        ToolCost::BriefDisconnect => ("Short disconnect", "Întrerupe scurt rețeaua"),
        ToolCost::ChangesDns => ("Changes the DNS setting", "Schimbă setarea DNS"),
        ToolCost::NeedsReboot => ("Needs a restart", "Cere repornirea PC-ului"),
    };
    lang.pick(en, ro)
}

/// Said before the click, so the prompt does not look like something went wrong.
pub fn admin_note(lang: Lang) -> &'static str {
    let system = if cfg!(windows) { 0 } else { 1 };
    lang.pick(
        [
            "Windows will ask for permission.",
            "The system will ask for permission.",
        ],
        [
            "Windows îți va cere permisiunea de administrator.",
            "Sistemul îți va cere permisiunea de administrator.",
        ],
    )[system]
}

pub fn target(target: Target, lang: Lang) -> &'static str {
    match target {
        Target::Router => "Router",
        Target::Google => lang.pick("Google DNS", "DNS Google"),
        Target::Cloudflare => "Cloudflare",
        Target::Website => "google.com",
    }
}

pub fn dns_provider(provider: DnsProvider, lang: Lang) -> &'static str {
    match provider {
        DnsProvider::Cloudflare => "Cloudflare",
        DnsProvider::Google => "Google",
        DnsProvider::Quad9 => "Quad9",
        DnsProvider::OpenDns => "OpenDNS",
        DnsProvider::System => lang.pick("Your server", "Serverul tău"),
    }
}

pub fn adapter_status(status: AdapterStatus, link_bps: Option<u64>, lang: Lang) -> String {
    match status {
        AdapterStatus::Disconnected => lang.pick("Not connected", "Neconectat").into(),
        AdapterStatus::Disabled => lang.pick("Off", "Oprit").into(),
        AdapterStatus::Connected => {
            let connected = lang.pick("Connected", "Conectat");
            match link_bps {
                Some(bps) if bps >= 1_000_000_000 => {
                    let gbps = bps as f32 / 1e9;
                    let decimals = if gbps.fract() > 0.05 { 1 } else { 0 };
                    format!("{connected}, {} Gb/s", number(gbps, decimals, lang))
                }
                Some(bps) => format!("{connected}, {} Mb/s", bps / 1_000_000),
                None => connected.into(),
            }
        }
    }
}

pub fn link(link: Link, lang: Lang) -> &'static str {
    match link {
        Link::Adapter => lang.pick("This computer", "Calculatorul"),
        Link::Router => lang.pick("The router", "Routerul"),
        Link::Internet => lang.pick("The internet", "Internetul"),
        Link::Dns => lang.pick("Site names (DNS)", "Numele site-urilor (DNS)"),
    }
}

pub fn link_state(link: Link, state: LinkState, lang: Lang) -> &'static str {
    use LinkState::*;
    let (en, ro) = match (state, link) {
        (Works, Link::Adapter) => ("Connected to the network", "Conectat la rețea"),
        (Works, Link::Router) => ("Answers", "Răspunde"),
        (Works, Link::Internet) => ("Reachable", "Se ajunge la el"),
        (Works, Link::Dns) => ("Are found", "Se găsesc corect"),
        (Skipped, _) => (
            "Not checked, an earlier link is broken",
            "Neverificat, o verigă dinainte e ruptă",
        ),
        (AdapterDisabled, _) => ("The adapter is switched off", "Adaptorul e oprit"),
        (NotConnected, _) => (
            "No cable and no Wi-Fi network",
            "Fără cablu și fără rețea Wi-Fi",
        ),
        (NoAddress, _) => (
            "The router gave it no address",
            "Nu a primit adresă de la router",
        ),
        (Silent, _) => ("Does not answer", "Nu răspunde"),
        (LoginPage, _) => ("Wants you to sign in first", "Cere întâi autentificare"),
        (NoInternet, _) => ("Cannot be reached", "Nu se ajunge la el"),
        (NamesFail, _) => ("Are not found", "Nu se găsesc"),
    };
    lang.pick(en, ro)
}

pub fn monitor_state(state: MonitorState, lang: Lang) -> (&'static str, &'static str) {
    use MonitorState::*;
    let (en, ro) = match state {
        Pending => (
            ("Measuring for the first time", ""),
            ("Se măsoară pentru prima dată", ""),
        ),
        Ok => (("Everything works", ""), ("Totul merge", "")),
        Loss => (
            (
                "Packets get lost",
                "The speed looks fine, but calls and games suffer.",
            ),
            (
                "Se pierd pachete",
                "Viteza pare bună, dar apelurile și jocurile suferă.",
            ),
        ),
        Dslite => (
            (
                "Old addresses (IPv4) are slow",
                "The provider's IPv4 tunnel is overloaded. IPv6 sites are fast.",
            ),
            (
                "Adresele vechi (IPv4) merg greu",
                "Tunelul IPv4 al furnizorului e supraîncărcat. Site-urile cu IPv6 merg repede.",
            ),
        ),
        Dns => (
            (
                "The DNS of the router stopped answering",
                "Traffic still flows. Restart the router or use public DNS.",
            ),
            (
                "DNS-ul routerului nu mai răspunde",
                "Traficul încă merge. Repornește routerul sau folosește un DNS public.",
            ),
        ),
        Slow => (
            (
                "The connection is very slow",
                "It was measured twice. Check that nothing at home is downloading.",
            ),
            (
                "Conexiunea e foarte lentă",
                "S-a măsurat de două ori. Verifică dacă nu descarcă ceva în casă.",
            ),
        ),
        Down => (
            (
                "The internet is down",
                "The router works. If it is not back in a few minutes, call the provider.",
            ),
            (
                "Internetul a căzut",
                "Routerul merge. Dacă nu revine în câteva minute, sună la furnizor.",
            ),
        ),
        Lan => (
            (
                "The router cannot be reached",
                "Check the cable, the Wi-Fi and the power of the router.",
            ),
            (
                "Nu se ajunge la router",
                "Verifică cablul, Wi-Fi-ul și alimentarea routerului.",
            ),
        ),
        V6only => (
            (
                "Only IPv6 works",
                "Many sites do not open. The problem is at the provider.",
            ),
            (
                "Merge doar IPv6",
                "Multe site-uri nu se deschid. Problema e la furnizor.",
            ),
        ),
        V4only => (
            (
                "Everything works",
                "IPv6 does not answer, which does no harm.",
            ),
            ("Totul merge", "IPv6 nu răspunde, ceea ce nu încurcă."),
        ),
        Away => (
            (
                "Another network",
                "This is not your home network, so nothing is recorded.",
            ),
            (
                "Altă rețea",
                "Nu e rețeaua de acasă, așa că nu se înregistrează nimic.",
            ),
        ),
    };
    lang.pick(en, ro)
}

/// Short name of an outage, for tables and the report.
pub fn outage(state: MonitorState, lang: Lang) -> &'static str {
    use MonitorState::*;
    let (en, ro) = match state {
        Loss => ("Packet loss", "Pierderi de pachete"),
        Dslite => ("Slow IPv4", "IPv4 lent"),
        Dns => ("DNS not answering", "DNS fără răspuns"),
        Slow => ("Very slow", "Foarte lent"),
        Down => ("No internet", "Fără internet"),
        Lan => ("Router unreachable", "Router inaccesibil"),
        V6only => ("IPv4 down", "IPv4 căzut"),
        Pending | Ok | V4only | Away => return monitor_state(state, lang).0,
    };
    lang.pick(en, ro)
}

pub fn segment(segment: Segment, lang: Lang) -> &'static str {
    let (en, ro) = match segment {
        Segment::Lan => ("at home", "în casă"),
        Segment::FirstHop => ("line to the provider", "linia până la furnizor"),
        Segment::Provider => ("provider's network", "rețeaua furnizorului"),
        Segment::BeyondProvider => ("beyond the provider", "dincolo de furnizor"),
    };
    lang.pick(en, ro)
}

/// What the grade means for a person.
pub fn grade(grade: Grade, lang: Lang) -> (&'static str, &'static str) {
    let (en, ro) = match grade {
        Grade::APlus => (
            ("A+", "Calls and games do not notice a download."),
            ("A+", "Apelurile și jocurile nu simt o descărcare."),
        ),
        Grade::A => (
            ("A", "Calls and games stay smooth during a download."),
            (
                "A",
                "Apelurile și jocurile rămân fluide în timpul unei descărcări.",
            ),
        ),
        Grade::B => (
            ("B", "Fast games may feel a download."),
            ("B", "Jocurile rapide pot simți o descărcare."),
        ),
        Grade::C => (
            ("C", "Games stutter while something downloads."),
            ("C", "Jocurile se sacadează când se descarcă ceva."),
        ),
        Grade::D => (
            ("D", "Calls break up while something downloads."),
            ("D", "Apelurile se întrerup când se descarcă ceva."),
        ),
        Grade::F => (
            ("F", "One download makes everything else wait."),
            ("F", "O singură descărcare ține totul în loc."),
        ),
    };
    lang.pick(en, ro)
}

pub fn band(band: Band, lang: Lang) -> &'static str {
    match band {
        Band::Ghz2 => lang.pick("2.4 GHz", "2,4 GHz"),
        Band::Ghz5 => "5 GHz",
        Band::Ghz6 => "6 GHz",
    }
}

pub fn wifi_unavailable(why: WifiUnavailable, lang: Lang) -> (&'static str, &'static str) {
    let (en, ro) = match why {
        WifiUnavailable::NoAdapter => (
            (
                "This computer has no Wi-Fi",
                "No Wi-Fi adapter was found. Everything else in the app works over the cable.",
            ),
            (
                "Calculatorul acesta nu are Wi-Fi",
                "Nu s-a găsit niciun adaptor Wi-Fi. Restul aplicației merge normal prin cablu.",
            ),
        ),
        WifiUnavailable::RadioOff => (
            (
                "Wi-Fi is off",
                "Turn it on in the system, or leave airplane mode, then look again.",
            ),
            (
                "Wi-Fi-ul e oprit",
                "Pornește-l din sistem sau ieși din modul avion, apoi caută din nou.",
            ),
        ),
        WifiUnavailable::NeedsLocation => (
            (
                "Windows hides Wi-Fi details",
                "It shows networks nearby only to apps that may use the location. Nothing leaves this computer.",
            ),
            (
                "Windows ascunde datele Wi-Fi",
                "Arată rețelele din jur doar aplicațiilor cu acces la locație. Nimic nu pleacă din calculator.",
            ),
        ),
        WifiUnavailable::Unsupported => (
            (
                "Wi-Fi details are not available here",
                "This system does not offer them to apps.",
            ),
            (
                "Datele Wi-Fi nu sunt disponibile aici",
                "Sistemul acesta nu le oferă aplicațiilor.",
            ),
        ),
    };
    lang.pick(en, ro)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanian_counts_use_de_from_twenty() {
        let zile = |n| count(n, ("day", "days"), ("zi", "zile"), Lang::Ro);
        assert_eq!(zile(1), "1 zi");
        assert_eq!(zile(0), "0 zile");
        assert_eq!(zile(19), "19 zile");
        assert_eq!(zile(20), "20 de zile");
        assert_eq!(zile(100), "100 de zile");
        assert_eq!(zile(101), "101 zile");
        assert_eq!(zile(121), "121 de zile");
    }

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(ms(0.7, Lang::Ro), "0,7");
        assert_eq!(ms(0.7, Lang::En), "0.7");
        assert_eq!(ms(12.4, Lang::Ro), "12");
        assert_eq!(speed_text(93.24, Lang::Ro), "93,2 Mb/s");
        assert_eq!(speed_text(412.6, Lang::En), "413 Mb/s");
        assert_eq!(duration(3_600_000 + 720_000, Lang::Ro), "1 h 12 min");
        assert_eq!(duration(45_000, Lang::Ro), "45 de secunde");
    }

    #[test]
    fn slow_lines_never_read_as_zero() {
        for (mbps, text) in [
            (0.9, "0,9 Mb/s"),
            (0.25, "0,25 Mb/s"),
            (0.1, "0,1 Mb/s"),
            (0.0999, "0,1 Mb/s"),
            (0.05, "50 kb/s"),
            (0.0012, "1 kb/s"),
            (0.0001, "sub 1 kb/s"),
            (0.999, "1,0 Mb/s"),
        ] {
            assert_eq!(speed_text(mbps, Lang::Ro), text);
        }
        for i in 1..20_000 {
            let mbps = i as f32 * 0.0001;
            let (number, _) = speed(mbps, Lang::En);
            assert!(
                !matches!(number.as_str(), "0" | "0.0" | "0.00"),
                "{mbps} became {number}"
            );
        }
        assert_eq!(data(12_300, Lang::Ro), "12 KB");
        assert_eq!(data(400, Lang::Ro), "400 B");
        assert_eq!(data(1_260_000, Lang::Ro), "1,3 MB");
        assert_eq!(data(500_000_000, Lang::Ro), "500 MB");
    }

    #[test]
    fn the_language_follows_the_system_until_chosen() {
        assert_eq!(Lang::resolve(Language::System, "ro-RO"), Lang::Ro);
        assert_eq!(Lang::resolve(Language::System, "de-DE"), Lang::En);
        assert_eq!(Lang::resolve(Language::En, "ro-RO"), Lang::En);
    }

    /// The font has no cedilla letters, and texts must not need them.
    #[test]
    fn romanian_uses_comma_below_and_no_long_dashes() {
        let source = include_str!("text.rs");
        for wrong in [
            '\u{15f}', '\u{163}', '\u{15e}', '\u{162}', '\u{2013}', '\u{2014}',
        ] {
            assert!(!source.contains(wrong), "{wrong:?}");
        }
    }
}
