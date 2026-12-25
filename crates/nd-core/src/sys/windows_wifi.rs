use std::{
    mem::size_of,
    ptr::{null, null_mut},
    time::Duration,
};

use windows_sys::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE},
        NetworkManagement::WiFi::*,
    },
    core::GUID,
};

use super::{Mac, windows_adapters::devices};
use crate::{
    Error,
    job::Worker,
    types::{AdapterKind, Wifi, WifiLink, WifiNetwork, WifiUnavailable},
    wifi::{advise, channel_of, sort},
};

struct Client(HANDLE);

impl Drop for Client {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, null()) };
    }
}

/// Memory the service allocated for an answer.
struct Answer<T>(*mut T);

impl<T> Drop for Answer<T> {
    fn drop(&mut self) {
        unsafe { WlanFreeMemory(self.0.cast()) };
    }
}

impl Client {
    fn open() -> Option<Self> {
        let (mut version, mut handle) = (0, null_mut());
        // Fails where the Wi-Fi service is not installed or not running.
        (unsafe { WlanOpenHandle(2, null(), &mut version, &mut handle) } == ERROR_SUCCESS)
            .then_some(Self(handle))
    }

    fn interfaces(&self) -> Vec<(GUID, bool)> {
        let mut list = null_mut::<WLAN_INTERFACE_INFO_LIST>();
        unsafe {
            if WlanEnumInterfaces(self.0, null(), &mut list) != ERROR_SUCCESS {
                return Vec::new();
            }
            let list = Answer(list);
            let items = &raw const (*list.0).InterfaceInfo;
            std::slice::from_raw_parts(
                items.cast::<WLAN_INTERFACE_INFO>(),
                (*list.0).dwNumberOfItems as usize,
            )
            .iter()
            .map(|i| (i.InterfaceGuid, i.isState == wlan_interface_state_connected))
            .collect()
        }
    }

    fn query<T: Copy>(&self, interface: &GUID, what: WLAN_INTF_OPCODE) -> Result<T, u32> {
        let (mut size, mut data) = (0, null_mut());
        unsafe {
            let code = WlanQueryInterface(self.0, interface, what, null(), &mut size, &mut data, null_mut());
            if code != ERROR_SUCCESS {
                return Err(code);
            }
            let data = Answer(data.cast::<T>());
            if (size as usize) < size_of::<T>() { Err(0) } else { Ok(data.0.read_unaligned()) }
        }
    }

    fn radio_off(&self, interface: &GUID) -> bool {
        self.query::<WLAN_RADIO_STATE>(interface, wlan_intf_opcode_radio_state).is_ok_and(|s| {
            let radios = &s.PhyRadioState[..(s.dwNumberOfPhys as usize).min(s.PhyRadioState.len())];
            !radios.is_empty()
                && radios.iter().all(|r| {
                    r.dot11SoftwareRadioState == dot11_radio_state_off
                        || r.dot11HardwareRadioState == dot11_radio_state_off
                })
        })
    }

    fn networks(&self, interface: &GUID) -> Result<Vec<WifiNetwork>, u32> {
        let mut list = null_mut::<WLAN_BSS_LIST>();
        unsafe {
            let code =
                WlanGetNetworkBssList(self.0, interface, null(), dot11_BSS_type_any, 0, null(), &mut list);
            if code != ERROR_SUCCESS {
                return Err(code);
            }
            let list = Answer(list);
            let items = &raw const (*list.0).wlanBssEntries;
            let items = std::slice::from_raw_parts(
                items.cast::<WLAN_BSS_ENTRY>(),
                (*list.0).dwNumberOfItems as usize,
            );
            Ok(items
                .iter()
                .filter_map(|b| {
                    let (band, channel) = channel_of(b.ulChCenterFrequency / 1000)?;
                    Some(WifiNetwork {
                        ssid: ssid(&b.dot11Ssid),
                        bssid: Mac(b.dot11Bssid).to_string(),
                        signal_pct: b.uLinkQuality.min(100) as u8,
                        rssi_dbm: Some(b.lRssi),
                        band,
                        channel,
                        own: false,
                    })
                })
                .collect())
        }
    }
}

fn ssid(s: &DOT11_SSID) -> String {
    let name = &s.ucSSID[..(s.uSSIDLength as usize).min(s.ucSSID.len())];
    String::from_utf8_lossy(name).trim_end_matches('\0').to_owned()
}

#[allow(non_upper_case_globals)]
fn generation(phy: DOT11_PHY_TYPE) -> Option<u8> {
    match phy {
        dot11_phy_type_ht => Some(4),
        dot11_phy_type_vht => Some(5),
        dot11_phy_type_he => Some(6),
        dot11_phy_type_eht => Some(7),
        _ => None,
    }
}

pub fn wifi(cx: &Worker<()>, scan: bool) -> Result<Wifi, Error> {
    let unavailable = |why| Ok(Wifi::Unavailable(why));
    let client = Client::open();
    let interfaces = client.as_ref().map(Client::interfaces).unwrap_or_default();
    // The one in use, if there are several.
    let Some((client, &(interface, connected))) =
        client.as_ref().zip(interfaces.iter().find(|i| i.1).or(interfaces.first()))
    else {
        let off = devices().iter().any(|d| d.kind == AdapterKind::Wifi && d.disabled);
        return unavailable(if off { WifiUnavailable::RadioOff } else { WifiUnavailable::NoAdapter });
    };
    if client.radio_off(&interface) {
        return unavailable(WifiUnavailable::RadioOff);
    }
    if scan {
        unsafe { WlanScan(client.0, &interface, null(), null(), null()) };
        // Windows promises an answer within four seconds, and announces it no earlier.
        cx.sleep(Duration::from_secs(4))?;
    }

    let mut networks = match client.networks(&interface) {
        Ok(n) => n,
        Err(ERROR_ACCESS_DENIED) => return unavailable(WifiUnavailable::NeedsLocation),
        Err(code) => {
            crate::log::line("wifi", &format!("list: error {code}"));
            Vec::new()
        }
    };
    let link = if connected {
        match client.query::<WLAN_CONNECTION_ATTRIBUTES>(&interface, wlan_intf_opcode_current_connection) {
            Ok(c) => {
                let a = c.wlanAssociationAttributes;
                let bssid = Mac(a.dot11Bssid).to_string();
                let place = networks.iter().find(|n| n.bssid == bssid).map(|n| (n.band, n.channel));
                place.map(|(band, channel)| WifiLink {
                    ssid: ssid(&a.dot11Ssid),
                    bssid,
                    signal_pct: a.wlanSignalQuality.min(100) as u8,
                    band,
                    channel,
                    generation: generation(a.dot11PhyType),
                    // In kbit/s.
                    down_mbps: (a.ulRxRate > 0).then_some(a.ulRxRate as f32 / 1000.0),
                    up_mbps: (a.ulTxRate > 0).then_some(a.ulTxRate as f32 / 1000.0),
                })
            }
            Err(ERROR_ACCESS_DENIED) => return unavailable(WifiUnavailable::NeedsLocation),
            Err(_) => None,
        }
    } else {
        None
    };
    if let Some(link) = &link {
        for n in &mut networks {
            n.own = n.ssid == link.ssid;
        }
    }
    sort(&mut networks);
    let advice = link.as_ref().and_then(|l| advise(l, &networks));
    Ok(Wifi::Available { link, networks, advice })
}
