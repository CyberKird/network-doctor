//! Which driver settings a boost changes, and how to put them back.

use serde::{Deserialize, Serialize};

/// One setting as the driver declares it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Param {
    /// The driver's own name, the same in every language.
    pub keyword: String,
    /// What Device Manager shows, translated.
    pub label: String,
    /// None when the driver runs on its default.
    pub current: Option<String>,
    pub default: Option<String>,
    /// (value, label) pairs of a list setting.
    pub choices: Vec<(String, String)>,
    pub max: Option<String>,
}

impl Param {
    fn effective(&self) -> Option<&str> {
        self.current.as_deref().or(self.default.as_deref())
    }
}

enum Want {
    Value(&'static str),
    Max,
}

struct Rule {
    keywords: &'static [&'static str],
    /// English labels, for drivers with keywords of their own.
    labels: &'static [&'static str],
    want: Want,
}

const fn off(keywords: &'static [&'static str], labels: &'static [&'static str]) -> Rule {
    Rule { keywords, labels, want: Want::Value("0") }
}

/// What the driver does not have is skipped, so one table serves Realtek, Intel
/// and the USB dongles alike. A * marks a keyword standardised by Microsoft.
/// Wake-on-LAN and the offloads that keep it working stay as they are: they
/// cost no performance.
const RULES: &[Rule] = &[
    off(&["*EEE"], &["Energy-Efficient Ethernet", "Energy Efficient Ethernet"]),
    off(&["EnableGreenEthernet", "GreenEthernet"], &["Green Ethernet"]),
    off(&["AdvancedEEE"], &["Advanced EEE"]),
    off(&["PowerSavingMode"], &["Power Saving Mode"]),
    off(&["ULPMode"], &["Ultra Low Power Mode"]),
    off(&["GigaLite"], &["Gigabit Lite"]),
    off(&["AutoDisableGigabit"], &["Auto Disable Gigabit"]),
    off(&["*SelectiveSuspend"], &[]),
    off(&["*DeviceSleepOnDisconnect"], &[]),
    off(&["*PacketCoalescing"], &["Packet Coalescing"]),
    off(&["uAPSDSupport"], &["U-APSD support"]),
    // 0 is "1. Lowest": stay with the access point instead of looking for others.
    off(&["RoamAggressiveness"], &["Roaming Aggressiveness"]),
    Rule { keywords: &["MIMOPowerSaveMode"], labels: &["MIMO Power Save Mode"], want: Want::Value("3") },
    Rule { keywords: &["ThroughputBoosterEnabled"], labels: &["Throughput Booster"], want: Want::Value("1") },
    // Lower latency for a little more CPU.
    off(&["*InterruptModeration"], &["Interrupt Moderation"]),
    Rule { keywords: &["*ReceiveBuffers"], labels: &["Receive Buffers"], want: Want::Max },
    Rule { keywords: &["*TransmitBuffers"], labels: &["Transmit Buffers"], want: Want::Max },
];

/// Switched off together by the boost of version 4, without noting which were on.
const LEGACY_POWER: &[&str] = &[
    "*SelectiveSuspend",
    "*DeviceSleepOnDisconnect",
    "*PacketCoalescing",
    "*WakeOnMagicPacket",
    "*WakeOnPattern",
    "*PMARPOffload",
    "*PMNSOffload",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub keyword: String,
    /// None removes the value, so that the driver runs on its default.
    pub value: Option<String>,
}

/// Values to put back: what each setting was before the first boost.
pub type Undo = Vec<Change>;

fn find<'a>(params: &'a [Param], rule: &Rule) -> Option<&'a Param> {
    let is = |a: &str, list: &[&str]| list.iter().any(|b| a.eq_ignore_ascii_case(b));
    params
        .iter()
        .find(|p| is(&p.keyword, rule.keywords))
        .or_else(|| params.iter().find(|p| is(&p.label, rule.labels)))
}

/// The settings that exist, differ from the target, and accept it.
pub fn plan(params: &[Param]) -> Vec<Change> {
    RULES
        .iter()
        .filter_map(|rule| {
            let p = find(params, rule)?;
            let value = match rule.want {
                Want::Max => p.max.clone()?,
                Want::Value(v) => p.choices.iter().any(|(c, _)| c == v).then(|| v.to_owned())?,
            };
            (p.effective() != Some(&value)).then(|| Change { keyword: p.keyword.clone(), value: Some(value) })
        })
        .collect()
}

/// What to save before applying `plan`. Values saved by an earlier boost win:
/// by now the driver reports the boosted ones.
pub fn undo_for(plan: &[Change], params: &[Param], saved: Option<&Undo>) -> Undo {
    let mut undo = saved.cloned().unwrap_or_default();
    for change in plan {
        if !undo.iter().any(|u| u.keyword == change.keyword) {
            let value = params.iter().find(|p| p.keyword == change.keyword).and_then(|p| p.current.clone());
            undo.push(Change { keyword: change.keyword.clone(), value });
        }
    }
    undo
}

/// Version 4 saved the labels Device Manager shows. `power` is missing in 4.2
/// and older; there every power feature goes back to the driver's default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyBoost {
    pub settings: Vec<(String, String)>,
    pub power: Option<Vec<String>>,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn from_legacy(boost: &LegacyBoost, params: &[Param]) -> Undo {
    let mut undo: Undo = boost
        .settings
        .iter()
        .filter_map(|(label, shown)| {
            let p = params.iter().find(|p| p.label == *label)?;
            // A number is shown as it is stored, a choice by its label.
            let value = match p.choices.iter().find(|(_, l)| l == shown) {
                Some((value, _)) => value.clone(),
                None if p.choices.is_empty() => shown.clone(),
                None => return None,
            };
            Some(Change { keyword: p.keyword.clone(), value: Some(value) })
        })
        .collect();
    let mut add = |keyword: &str, value: Option<String>| {
        if let Some(p) = params.iter().find(|p| p.keyword.eq_ignore_ascii_case(keyword))
            && !undo.iter().any(|u| u.keyword == p.keyword)
        {
            undo.push(Change { keyword: p.keyword.clone(), value: value.or_else(|| p.default.clone()) });
        }
    };
    match &boost.power {
        None => LEGACY_POWER.iter().for_each(|k| add(k, None)),
        Some(on) => {
            for (feature, keyword) in [
                ("SelectiveSuspend", "*SelectiveSuspend"),
                ("DeviceSleepOnDisconnect", "*DeviceSleepOnDisconnect"),
                ("D0PacketCoalescing", "*PacketCoalescing"),
            ] {
                if on.iter().any(|f| f == feature) {
                    add(keyword, Some("1".into()));
                }
            }
        }
    }
    undo
}

/// The elevated helper writes nothing else, whoever starts it: the settings
/// above, by keyword or, as in `plan`, by the label this driver gives them.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn may_write(keyword: &str, params: impl FnOnce() -> Vec<Param>) -> bool {
    let wanted = |label: &str| RULES.iter().any(|r| r.labels.iter().any(|l| l.eq_ignore_ascii_case(label)));
    is_known(keyword) || params().iter().any(|p| p.keyword == keyword && wanted(&p.label))
}

pub fn is_known(keyword: &str) -> bool {
    RULES.iter().any(|r| r.keywords.iter().any(|k| k.eq_ignore_ascii_case(keyword)))
        || LEGACY_POWER.iter().any(|k| k.eq_ignore_ascii_case(keyword))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choice(keyword: &str, label: &str, current: &str, choices: &[(&str, &str)]) -> Param {
        Param {
            keyword: keyword.into(),
            label: label.into(),
            current: Some(current.into()),
            default: Some("1".into()),
            choices: choices.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect(),
            max: None,
        }
    }

    fn number(keyword: &str, label: &str, current: Option<&str>, max: &str) -> Param {
        Param {
            keyword: keyword.into(),
            label: label.into(),
            current: current.map(Into::into),
            default: Some("256".into()),
            max: Some(max.into()),
            ..Param::default()
        }
    }

    /// From a Realtek driver on a German Windows.
    fn german() -> Vec<Param> {
        let on_off = [("0", "Deaktiviert"), ("1", "Aktiviert")];
        vec![
            choice("*EEE", "Energieeffizientes Ethernet", "1", &on_off),
            choice("*InterruptModeration", "Interruptüberprüfung", "0", &on_off),
            choice("*WakeOnMagicPacket", "Reaktivierung durch Magic Packet", "0", &on_off),
            choice("*SelectiveSuspend", "Selektives Energiesparen", "1", &on_off),
            number("*ReceiveBuffers", "Empfangspuffer", None, "512"),
            number("*TransmitBuffers", "Übertragungspuffer", Some("128"), "128"),
            choice("*SpeedDuplex", "Geschwindigkeit", "0", &[("0", "Automatisch")]),
        ]
    }

    fn change(keyword: &str, value: Option<&str>) -> Change {
        Change { keyword: keyword.into(), value: value.map(Into::into) }
    }

    #[test]
    fn plans_by_keyword_in_any_language_and_only_what_differs() {
        let plan = plan(&german());
        assert_eq!(
            plan,
            [
                change("*EEE", Some("0")),
                change("*SelectiveSuspend", Some("0")),
                change("*ReceiveBuffers", Some("512"))
            ]
        );
        assert!(plan.iter().all(|c| is_known(&c.keyword)));
        assert!(!is_known("DriverDesc") && !is_known("*SpeedDuplex"));
    }

    #[test]
    fn finds_vendor_settings_by_their_english_label() {
        let p = [choice("RtGreen", "Green Ethernet", "1", &[("0", "Disabled"), ("1", "Enabled")])];
        assert_eq!(plan(&p), [change("RtGreen", Some("0"))]);
        assert!(may_write("RtGreen", || p.to_vec()), "what is planned may also be written");
        assert!(!may_write("*SpeedDuplex", german) && !may_write("DriverDesc", || p.to_vec()));
        let odd = [choice("*EEE", "EEE", "2", &[("1", "On"), ("2", "Auto")])];
        assert_eq!(plan(&odd), [], "no value the driver does not list");
    }

    #[test]
    fn undo_keeps_the_values_from_before_the_first_boost() {
        let params = german();
        let plan = plan(&params);
        let first = undo_for(&plan, &params, None);
        // Not set before means removed on revert, not frozen at today's default.
        assert_eq!(
            first,
            [
                change("*EEE", Some("1")),
                change("*SelectiveSuspend", Some("1")),
                change("*ReceiveBuffers", None)
            ]
        );
        let mut boosted = params.clone();
        boosted[0].current = Some("0".into());
        assert_eq!(undo_for(&plan, &boosted, Some(&first)), first);
    }

    #[test]
    fn reverts_a_boost_of_version_4() {
        let old = LegacyBoost {
            settings: vec![
                ("Interruptüberprüfung".into(), "Aktiviert".into()),
                ("Empfangspuffer".into(), "256".into()),
                ("Gone with the new driver".into(), "x".into()),
            ],
            power: None,
        };
        assert_eq!(
            from_legacy(&old, &german()),
            [
                change("*InterruptModeration", Some("1")),
                change("*ReceiveBuffers", Some("256")),
                change("*SelectiveSuspend", Some("1")),
                change("*WakeOnMagicPacket", Some("1")),
            ]
        );
        let newer = LegacyBoost { settings: vec![], power: Some(vec!["SelectiveSuspend".into()]) };
        assert_eq!(from_legacy(&newer, &german()), [change("*SelectiveSuspend", Some("1"))]);
    }
}
