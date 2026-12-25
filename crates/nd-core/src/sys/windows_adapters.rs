//! Physical adapters and their driver settings, from the registry. That is
//! where Device Manager and the NetAdapter cmdlets keep them too.

use std::{mem::size_of, mem::zeroed, ptr::null_mut};

use windows_registry::{Key, LOCAL_MACHINE};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

use super::windows::wide;
use crate::{
    Error,
    boost::{Change, Param, may_write},
    repair::DriverAccess,
    types::AdapterKind,
};

const CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";
const CONNECTIONS: &str = r"SYSTEM\CurrentControlSet\Control\Network\{4D36E972-E325-11CE-BFC1-08002BE10318}";
/// NCF_PHYSICAL: real hardware, not a VPN, a virtual switch or a WAN miniport.
const PHYSICAL: u32 = 0x4;
const WIFI_IF_TYPE: u32 = 71;

#[derive(Clone, Debug)]
pub struct Device {
    /// The interface GUID, as in `Iface::id`.
    pub id: String,
    pub name: String,
    pub description: String,
    pub kind: AdapterKind,
    pub disabled: bool,
    instance: String,
    key: String,
}

/// Physical adapters that are plugged in, switched off ones included.
pub fn devices() -> Vec<Device> {
    let Ok(class) = LOCAL_MACHINE.open(CLASS) else { return Vec::new() };
    let Ok(keys) = class.keys() else { return Vec::new() };
    let mut out: Vec<_> = keys.filter_map(|k| device(format!("{CLASS}\\{k}"))).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn device(path: String) -> Option<Device> {
    // Some keys below the class are closed to everyone but the system.
    let key = LOCAL_MACHINE.open(&path).ok()?;
    if key.get_u32("Characteristics").ok()? & PHYSICAL == 0 {
        return None;
    }
    let id = key.get_string("NetCfgInstanceId").ok()?;
    let instance = key.get_string("DeviceInstanceID").ok()?;
    let disabled = problem(&instance)? == CM_PROB_DISABLED;
    let description = key.get_string("DriverDesc").unwrap_or_default();
    let name = LOCAL_MACHINE
        .open(format!("{CONNECTIONS}\\{id}\\Connection"))
        .and_then(|k| k.get_string("Name"))
        .unwrap_or_else(|_| description.clone());
    let wifi = key.get_u32("*IfType").is_ok_and(|t| t == WIFI_IF_TYPE);
    let kind = if wifi { AdapterKind::Wifi } else { AdapterKind::Ethernet };
    Some(Device { id, name, description, kind, disabled, instance, key: path })
}

/// The problem code of Device Manager, 0 when all is well. None when the device
/// is not plugged in.
fn problem(instance: &str) -> Option<u32> {
    let (mut node, mut status, mut problem) = (0, 0, 0);
    unsafe {
        if CM_Locate_DevNodeW(&mut node, wide(instance).as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS
            || CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) != CR_SUCCESS
        {
            return None;
        }
    }
    Some(if status & DN_HAS_PROBLEM != 0 { problem } else { 0 })
}

/// Drivers write numbers as text, but a few use real numbers.
fn text(key: &Key, name: &str) -> Option<String> {
    key.get_string(name).ok().or_else(|| key.get_u32(name).ok().map(|n| n.to_string()))
}

impl Device {
    pub fn params(&self) -> Vec<Param> {
        let (Ok(driver), Ok(list)) =
            (LOCAL_MACHINE.open(&self.key), LOCAL_MACHINE.open(format!("{}\\Ndi\\Params", self.key)))
        else {
            return Vec::new();
        };
        let Ok(keywords) = list.keys() else { return Vec::new() };
        keywords
            .filter_map(|keyword| {
                let p = list.open(&keyword).ok()?;
                let mut choices = Vec::new();
                if let Ok(values) = p.open("enum") {
                    let names: Vec<_> =
                        values.values().map(|v| v.map(|(n, _)| n).collect()).unwrap_or_default();
                    choices.extend(names.into_iter().filter_map(|n| Some((n.clone(), text(&values, &n)?))));
                }
                Some(Param {
                    label: text(&p, "ParamDesc").unwrap_or_default(),
                    current: text(&driver, &keyword),
                    default: text(&p, "default"),
                    choices,
                    max: text(&p, "max"),
                    keyword,
                })
            })
            .collect()
    }

    /// What Device Manager does. Needs administrator rights.
    pub fn set_enabled(&self, on: bool) -> Result<(), Error> {
        self.change_state(if on { DICS_ENABLE } else { DICS_DISABLE })
    }

    pub fn restart(&self) -> Result<(), Error> {
        self.change_state(DICS_PROPCHANGE)
    }

    fn change_state(&self, state: u32) -> Result<(), Error> {
        struct List(HDEVINFO);
        impl Drop for List {
            fn drop(&mut self) {
                unsafe { SetupDiDestroyDeviceInfoList(self.0) };
            }
        }
        let check = |ok: i32, step: &str| {
            if ok != 0 {
                return Ok(());
            }
            crate::log::os_error("adapter", step);
            Err(Error::Failed)
        };
        unsafe {
            let list = SetupDiCreateDeviceInfoList(std::ptr::null(), null_mut());
            if list == -1 {
                return Err(Error::Failed);
            }
            let list = List(list);
            let mut info: SP_DEVINFO_DATA = zeroed();
            info.cbSize = size_of::<SP_DEVINFO_DATA>() as u32;
            check(
                SetupDiOpenDeviceInfoW(list.0, wide(&self.instance).as_ptr(), null_mut(), 0, &mut info),
                "open",
            )?;

            // Enabling has to undo both: a switch for all hardware profiles, and one for this.
            let scopes: &[u32] = match state {
                DICS_ENABLE => &[DICS_FLAG_GLOBAL, DICS_FLAG_CONFIGSPECIFIC],
                DICS_DISABLE => &[DICS_FLAG_GLOBAL],
                _ => &[DICS_FLAG_CONFIGSPECIFIC],
            };
            let mut result = Ok(());
            for &scope in scopes {
                let params = SP_PROPCHANGE_PARAMS {
                    ClassInstallHeader: SP_CLASSINSTALL_HEADER {
                        cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                        InstallFunction: DIF_PROPERTYCHANGE,
                    },
                    StateChange: state,
                    Scope: scope,
                    HwProfile: 0,
                };
                result = check(
                    SetupDiSetClassInstallParamsW(
                        list.0,
                        &info,
                        &params.ClassInstallHeader,
                        size_of::<SP_PROPCHANGE_PARAMS>() as u32,
                    ),
                    "prepare",
                )
                .and_then(|()| check(SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, list.0, &info), "change"));
            }
            result
        }
    }
}

/// The driver settings of one device, open for writing.
pub struct Writer<'a> {
    pub device: &'a Device,
}

impl DriverAccess for Writer<'_> {
    fn write(&mut self, change: &Change) -> bool {
        if !may_write(&change.keyword, || self.device.params()) {
            return false;
        }
        let Ok(key) = LOCAL_MACHINE.options().read().write().open(&self.device.key) else { return false };
        let done = match &change.value {
            Some(value) => key.set_string(&change.keyword, value),
            None if text(&key, &change.keyword).is_none() => Ok(()),
            None => key.remove_value(&change.keyword),
        };
        if let Err(e) = &done {
            crate::log::line("driver", &format!("{}: {e}", change.keyword));
        }
        done.is_ok()
    }

    fn restart(&mut self) -> Result<(), Error> {
        // Restarting would switch a disabled adapter back on. It reads the settings when it starts.
        if self.device.disabled { Ok(()) } else { self.device.restart() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "reads the real adapters"]
    fn show_devices() {
        for d in devices() {
            let params = d.params();
            println!(
                "{} | {} | {:?} disabled={} | {} settings",
                d.name,
                d.description,
                d.kind,
                d.disabled,
                params.len()
            );
            println!("  plan: {:?}", crate::boost::plan(&params));
            for p in params.iter().filter(|p| crate::boost::is_known(&p.keyword)) {
                println!(
                    "  {} = {:?} (default {:?}, max {:?}) {:?}",
                    p.keyword, p.current, p.default, p.max, p.choices
                );
            }
        }
    }
}
