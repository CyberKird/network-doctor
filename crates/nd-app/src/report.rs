//! Plain text for a chat, a ticket or the provider.

use crate::text::{self, Lang};
use nd_core::{Diagnosis, DnsRow, InterfaceInfo, Report, SpeedResult, SpeedStats};
use std::fmt::Write as _;

/// Columns of one width, so the table survives being pasted.
fn table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|c| {
            rows.iter()
                .filter_map(|r| r.get(c))
                .map(|s| s.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in rows {
        let mut line = String::from(" ");
        for (cell, width) in row.iter().zip(&widths) {
            write!(line, " {cell}{} ", " ".repeat(width - cell.chars().count())).ok();
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

fn system() -> &'static str {
    if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

pub fn interfaces(list: &[InterfaceInfo], lang: Lang) -> String {
    let mut out = String::new();
    for interface in list {
        writeln!(out, "{} ({})", interface.name, interface.description).ok();
        let join = |list: &[std::net::IpAddr]| {
            list.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut rows = Vec::new();
        for (address, prefix) in &interface.addresses {
            rows.push(vec![
                lang.pick("Address", "Adresă").into(),
                format!("{address}/{prefix}"),
            ]);
        }
        if !interface.gateways.is_empty() {
            rows.push(vec!["Router".into(), join(&interface.gateways)]);
        }
        if !interface.dns.is_empty() {
            rows.push(vec!["DNS".into(), join(&interface.dns)]);
        }
        if let Some(dhcp) = interface.dhcp {
            let answer = if dhcp {
                lang.pick("yes", "da")
            } else {
                lang.pick("no", "nu")
            };
            rows.push(vec!["DHCP".into(), answer.into()]);
        }
        if let Some(mac) = &interface.mac {
            rows.push(vec!["MAC".into(), mac.clone()]);
        }
        out.push_str(&table(&rows));
        out.push('\n');
    }
    out.trim_end().to_string()
}

pub fn diagnosis(
    found: &Diagnosis,
    dns: Option<&[DnsRow]>,
    speed: Option<&SpeedResult>,
    lang: Lang,
) -> String {
    let none = lang.pick("no answer", "fără răspuns");
    let mut out = String::new();
    writeln!(
        out,
        "Network Doctor {} ({})",
        env!("CARGO_PKG_VERSION"),
        system()
    )
    .ok();
    writeln!(
        out,
        "{} {}",
        lang.pick("Diagnostic from", "Diagnostic din"),
        text::stamp(found.at)
    )
    .ok();
    writeln!(out).ok();
    writeln!(
        out,
        "{}: {}",
        lang.pick("Result", "Rezultat"),
        text::verdict(found.verdict, lang).0
    )
    .ok();
    let router = found.gateway.map_or_else(
        || lang.pick("not found", "negăsit").into(),
        |g| g.to_string(),
    );
    writeln!(out, "Router: {router}").ok();
    let works = if found.dns_works {
        lang.pick("works", "funcționează")
    } else {
        lang.pick("does not answer", "nu răspunde")
    };
    writeln!(out, "DNS: {works}").ok();
    if let Some(speed) = speed {
        write!(
            out,
            "{}: {}",
            lang.pick("Download", "Descărcare"),
            text::speed_text(speed.download_mbps, lang)
        )
        .ok();
        if let Some(upload) = speed.upload_mbps {
            write!(
                out,
                ", {}: {}",
                lang.pick("upload", "încărcare"),
                text::speed_text(upload, lang)
            )
            .ok();
        }
        writeln!(out).ok();
    }

    writeln!(out, "\n{}", lang.pick("Response times", "Timpi de răspuns")).ok();
    let mut rows = vec![
        ["Target", "Address", "Response", "Loss", "Jitter"]
            .iter()
            .zip(["Țintă", "Adresă", "Răspuns", "Pierderi", "Jitter"])
            .map(|(en, ro)| lang.pick(*en, ro).to_string())
            .collect::<Vec<_>>(),
    ];
    for r in &found.readings {
        rows.push(vec![
            text::target(r.target, lang).into(),
            r.address.map_or_else(|| "-".into(), |a| a.to_string()),
            r.ms.map_or_else(|| none.into(), |v| format!("{} ms", text::ms(v, lang))),
            format!("{}%", text::number(r.loss_pct, 0, lang)),
            if r.ms.is_some() {
                format!("{} ms", text::number(r.jitter_ms, 1, lang))
            } else {
                "-".into()
            },
        ]);
    }
    out.push_str(&table(&rows));

    if let Some(dns) = dns {
        writeln!(out, "\n{}", lang.pick("DNS servers", "Servere DNS")).ok();
        let rows: Vec<_> = dns
            .iter()
            .map(|r| {
                vec![
                    text::dns_provider(r.provider, lang).to_string(),
                    r.server.to_string(),
                    r.ms.map_or_else(|| none.into(), |v| format!("{} ms", text::ms(v, lang))),
                    if r.current {
                        lang.pick("in use", "folosit acum").into()
                    } else {
                        String::new()
                    },
                ]
            })
            .collect();
        out.push_str(&table(&rows));
    }
    writeln!(
        out,
        "\n{}\n",
        lang.pick("IP configuration", "Configurația IP")
    )
    .ok();
    out.push_str(&interfaces(&found.interfaces, lang));
    out.push('\n');
    out
}

pub fn provider(found: &Report, lang: Lang) -> String {
    let mut out = String::new();
    writeln!(
        out,
        "{}",
        lang.pick(
            "Internet connection report",
            "Raport despre conexiunea la internet"
        )
    )
    .ok();
    writeln!(
        out,
        "{} {} {} {}",
        lang.pick("From", "De la"),
        text::stamp(found.from),
        lang.pick("to", "până la"),
        text::stamp(found.to)
    )
    .ok();
    writeln!(out).ok();
    if let Some(uptime) = found.uptime_pct {
        writeln!(
            out,
            "{}: {}%",
            lang.pick("Time without outages", "Timp fără căderi"),
            text::number(uptime, 2, lang)
        )
        .ok();
    }
    let number = text::count(
        found.outages.len() as i64,
        ("outage", "outages"),
        ("cădere", "căderi"),
        lang,
    );
    writeln!(
        out,
        "{}: {number}, {} {}",
        lang.pick("Outages", "Căderi"),
        lang.pick("in total", "în total"),
        text::duration(found.outage_ms, lang)
    )
    .ok();
    for (name, stats) in [("IPv4", found.speed_v4), ("IPv6", found.speed_v6)] {
        if let Some(SpeedStats {
            tests,
            min,
            median,
            max,
        }) = stats
        {
            writeln!(
                out,
                "{} {name}: {} {}, {} {}, {} {} ({})",
                lang.pick("Download over", "Descărcare pe"),
                lang.pick("median", "mediana"),
                text::speed_text(median, lang),
                lang.pick("lowest", "minim"),
                text::speed_text(min, lang),
                lang.pick("highest", "maxim"),
                text::speed_text(max, lang),
                text::count(tests.into(), ("test", "tests"), ("test", "teste"), lang)
            )
            .ok();
        }
    }
    if !found.outages.is_empty() {
        writeln!(out).ok();
        let mut rows = vec![vec![
            lang.pick("Start", "Început").to_string(),
            lang.pick("Duration", "Durată").into(),
            lang.pick("What", "Ce").into(),
            lang.pick("Where", "Unde").into(),
        ]];
        for o in &found.outages {
            rows.push(vec![
                text::stamp(o.start),
                o.end.map_or_else(
                    || lang.pick("still going on", "încă în curs").into(),
                    |end| text::duration(end - o.start, lang),
                ),
                text::outage(o.state, lang).into(),
                o.segment.map_or("", |s| text::segment(s, lang)).into(),
            ]);
        }
        out.push_str(&table(&rows));
    }
    writeln!(
        out,
        "\n{}",
        lang.pick(
            "Measured by Network Doctor. Outages through a VPN are left out.",
            "Măsurat cu Network Doctor. Căderile prin VPN nu sunt incluse."
        )
    )
    .ok();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_line_up_with_romanian_letters() {
        let text = table(&[
            vec!["Țintă".into(), "x".into()],
            vec!["a".into(), "y".into()],
        ]);
        let at: Vec<_> = text
            .lines()
            .map(|l| l.chars().position(|c| c == 'x' || c == 'y'))
            .collect();
        assert_eq!(at[0], at[1]);
        assert!(at[0].is_some());
    }
}
