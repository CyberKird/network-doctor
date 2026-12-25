use crate::types::{Band, WifiAdvice, WifiLink, WifiNetwork};

pub fn channel_of(mhz: u32) -> Option<(Band, u32)> {
    Some(match mhz {
        2484 => (Band::Ghz2, 14),
        2412..=2472 => (Band::Ghz2, (mhz - 2407) / 5),
        5160..=5885 => (Band::Ghz5, (mhz - 5000) / 5),
        5935 => (Band::Ghz6, 2),
        5955..=7115 => (Band::Ghz6, (mhz - 5950) / 5),
        _ => return None,
    })
}

/// Channels worth moving to. On 2.4 GHz only these three do not overlap. On
/// 5 GHz each stands for the 80 MHz block it begins.
const CLEAN_2: [u32; 3] = [1, 6, 11];
const BLOCKS_5: [(u32, u32); 6] = [(36, 48), (52, 64), (100, 112), (116, 128), (132, 144), (149, 161)];

fn block_5(channel: u32) -> Option<u32> {
    BLOCKS_5.iter().find(|(a, b)| (*a..=*b).contains(&channel)).map(|(a, _)| *a)
}

/// How much the neighbours disturb a channel: their signal, weighted by overlap.
fn noise(networks: &[WifiNetwork], band: Band, channel: u32) -> f32 {
    networks
        .iter()
        .filter(|n| n.band == band && !n.own)
        .map(|n| {
            let overlap = match band {
                Band::Ghz2 => (1.0 - n.channel.abs_diff(channel) as f32 / 5.0).max(0.0),
                _ if block_5(n.channel) == block_5(channel) => 1.0,
                _ => 0.0,
            };
            overlap * f32::from(n.signal_pct)
        })
        .sum()
}

/// One suggestion, and only when it would clearly help.
pub fn advise(link: &WifiLink, networks: &[WifiNetwork]) -> Option<WifiAdvice> {
    let good_5 = |n: &WifiNetwork| n.own && n.band != Band::Ghz2 && n.signal_pct >= 50;
    if link.band == Band::Ghz2 && networks.iter().any(good_5) {
        return Some(WifiAdvice::Use5Ghz);
    }
    let candidates: Vec<u32> = match link.band {
        Band::Ghz2 => CLEAN_2.to_vec(),
        // The last block is not allowed everywhere, so it is never suggested.
        Band::Ghz5 => BLOCKS_5[..5].iter().map(|b| b.0).collect(),
        Band::Ghz6 => return None,
    };
    let now = noise(networks, link.band, link.channel);
    let (suggested, best) = candidates
        .into_iter()
        .map(|c| (c, noise(networks, link.band, c)))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    // A weak neighbour is not worth a trip into the router's settings.
    (now >= 30.0 && best <= now * 0.7)
        .then_some(WifiAdvice::BetterChannel { current: link.channel, suggested })
}

pub fn sort(networks: &mut [WifiNetwork]) {
    networks.sort_by(|a, b| b.signal_pct.cmp(&a.signal_pct).then_with(|| a.ssid.cmp(&b.ssid)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(band: Band, channel: u32, signal_pct: u8, own: bool) -> WifiNetwork {
        WifiNetwork {
            ssid: String::new(),
            bssid: String::new(),
            signal_pct,
            rssi_dbm: None,
            band,
            channel,
            own,
        }
    }

    fn link(band: Band, channel: u32) -> WifiLink {
        WifiLink {
            ssid: "x".into(),
            bssid: String::new(),
            signal_pct: 80,
            band,
            channel,
            generation: None,
            down_mbps: None,
            up_mbps: None,
        }
    }

    #[test]
    fn frequencies_to_channels() {
        for (mhz, expected) in [
            (2412, (Band::Ghz2, 1)),
            (2437, (Band::Ghz2, 6)),
            (2484, (Band::Ghz2, 14)),
            (5180, (Band::Ghz5, 36)),
            (5745, (Band::Ghz5, 149)),
            (5955, (Band::Ghz6, 1)),
            (6135, (Band::Ghz6, 37)),
        ] {
            assert_eq!(channel_of(mhz), Some(expected), "{mhz}");
        }
        assert_eq!(channel_of(900), None);
    }

    #[test]
    fn suggests_the_free_channel() {
        let around = [
            network(Band::Ghz2, 6, 70, false),
            network(Band::Ghz2, 1, 50, false),
            network(Band::Ghz5, 36, 90, false),
        ];
        assert_eq!(
            advise(&link(Band::Ghz2, 6), &around),
            Some(WifiAdvice::BetterChannel { current: 6, suggested: 11 })
        );
        assert_eq!(advise(&link(Band::Ghz2, 11), &around), None);
        assert_eq!(
            advise(&link(Band::Ghz5, 44), &around),
            Some(WifiAdvice::BetterChannel { current: 44, suggested: 52 })
        );
    }

    #[test]
    fn stays_quiet_when_moving_would_not_help() {
        let crowded = CLEAN_2.map(|c| network(Band::Ghz2, c, 60, false));
        assert_eq!(advise(&link(Band::Ghz2, 6), &crowded), None);
        assert_eq!(advise(&link(Band::Ghz2, 6), &[network(Band::Ghz2, 6, 20, false)]), None);
        // The user's own mesh is not a neighbour.
        assert_eq!(advise(&link(Band::Ghz2, 6), &[network(Band::Ghz2, 6, 90, true)]), None);
    }

    #[test]
    fn prefers_the_faster_band_of_the_same_network() {
        let own = |signal| [network(Band::Ghz2, 6, 80, false), network(Band::Ghz5, 36, signal, true)];
        assert_eq!(advise(&link(Band::Ghz2, 6), &own(65)), Some(WifiAdvice::Use5Ghz));
        assert!(matches!(advise(&link(Band::Ghz2, 6), &own(30)), Some(WifiAdvice::BetterChannel { .. })));
    }
}
