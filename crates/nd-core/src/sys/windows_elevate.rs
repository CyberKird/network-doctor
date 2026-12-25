//! Repairs that need administrator rights. The app starts itself once more,
//! elevated, for one task: the prompt then names this app, and no script or
//! quoting stands between the request and what gets done.

use std::{
    mem::{size_of, zeroed},
    process::Stdio,
    ptr::{null, null_mut},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError, NO_ERROR, WAIT_OBJECT_0},
    NetworkManagement::IpHelper::{GetInterfaceInfo, IP_INTERFACE_INFO, IpReleaseAddress, IpRenewAddress},
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        Threading::{GetExitCodeProcess, WaitForSingleObject},
    },
    UI::{
        Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_HIDE,
    },
};

use super::{
    windows::{default_route, hidden_command, system_program, wide},
    windows_adapters::{Device, Writer, devices},
};
use crate::{
    Error, log,
    repair::{self, Op, public_servers},
    types::BoostOutcome,
};

const ARGUMENT: &str = "--nd-elevated";
/// A person has to find and answer the prompt, and a renewal alone can take a minute.
const PATIENCE_MS: u32 = 5 * 60_000;

const DONE: BoostOutcome = BoostOutcome { changed: 0, refused: 0 };

/// Exit codes carry the result back. Outcomes start at 1000: 1000 + changed * 100 + refused.
fn to_code(result: Result<BoostOutcome, Error>) -> i32 {
    match result {
        Ok(o) => 1000 + (o.changed.min(99) * 100 + o.refused.min(99)) as i32,
        Err(Error::AdapterMissing) => 10,
        Err(Error::Refused) => 11,
        Err(Error::NoConnection) => 12,
        Err(Error::NoAnswer) => 13,
        Err(_) => 1,
    }
}

fn from_code(code: u32) -> Result<BoostOutcome, Error> {
    match code {
        1000..=10_999 => Ok(BoostOutcome { changed: (code - 1000) / 100, refused: (code - 1000) % 100 }),
        10 => Err(Error::AdapterMissing),
        11 => Err(Error::Refused),
        12 => Err(Error::NoConnection),
        13 => Err(Error::NoAnswer),
        _ => Err(Error::Failed),
    }
}

/// Hex, so that no character of the request means anything to a command line.
fn encode(op: &Op) -> String {
    serde_json::to_vec(op).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect()
}

fn decode(hex: &str) -> Option<Op> {
    let bytes: Option<Vec<u8>> =
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
    serde_json::from_slice(&bytes?).ok()
}

pub fn elevated_entry() -> Option<i32> {
    let mut args = std::env::args().skip(1);
    if args.next()? != ARGUMENT {
        return None;
    }
    // Nobody sees this process, so the log is the only place its errors can go.
    log::init(crate::store::default_dir().join("logs"));
    Some(match args.next().as_deref().and_then(decode) {
        Some(op) => to_code(apply(&op)),
        None => 2,
    })
}

pub fn run_elevated(op: &Op) -> Result<BoostOutcome, Error> {
    let exe = std::env::current_exe().map_err(|_| Error::Failed)?;
    let (verb, file, params) =
        (wide("runas"), wide(&exe.to_string_lossy()), wide(&format!("{ARGUMENT} {}", encode(op))));
    unsafe {
        // The shell may hand the request to an extension that needs COM.
        let com = CoInitializeEx(null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32);
        let mut info: SHELLEXECUTEINFOW = zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_HIDE;
        let started = ShellExecuteExW(&mut info) != 0;
        let error = GetLastError();
        if com >= 0 {
            CoUninitialize();
        }
        if !started || info.hProcess.is_null() {
            return Err(if error == ERROR_CANCELLED { Error::Declined } else { Error::Failed });
        }
        let waited = WaitForSingleObject(info.hProcess, PATIENCE_MS);
        let mut code = 0;
        let known = GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 {
            return Err(Error::TimedOut);
        }
        let result = if known { from_code(code) } else { Err(Error::Failed) };
        if result.is_err() {
            log::line("repair", &format!("{op:?} ended with exit code {code}"));
        }
        result
    }
}

fn find(id: &str) -> Result<Device, Error> {
    devices().into_iter().find(|d| d.id.eq_ignore_ascii_case(id)).ok_or(Error::AdapterMissing)
}

/// Does the work, in a process that already has the rights.
pub fn apply(op: &Op) -> Result<BoostOutcome, Error> {
    match op {
        Op::FlushDns => program("ipconfig.exe", &["/flushdns"])?,
        Op::RenewIp { iface } => renew(*iface)?,
        Op::Restart { adapter: Some(id) } => match find(id) {
            Ok(device) => device.restart()?,
            // The connection can run over a virtual switch, which has no hardware of its own.
            Err(_) => restart_all()?,
        },
        Op::Restart { adapter: None } => restart_all()?,
        Op::SetEnabled { adapter, on } => find(adapter)?.set_enabled(*on)?,
        Op::PublicDns { iface, v6, .. } => {
            for (family, servers) in
                [("ipv4", public_servers(false)), ("ipv6", public_servers(true).split_off(2))]
            {
                if family == "ipv6" && !v6 {
                    continue;
                }
                let index = iface.to_string();
                program(
                    "netsh.exe",
                    &[
                        "interface",
                        family,
                        "set",
                        "dnsservers",
                        &index,
                        "static",
                        &servers[0],
                        "primary",
                        "validate=no",
                    ],
                )?;
                program(
                    "netsh.exe",
                    &[
                        "interface",
                        family,
                        "add",
                        "dnsservers",
                        &index,
                        &servers[1],
                        "index=2",
                        "validate=no",
                    ],
                )?;
            }
            let _ = program("ipconfig.exe", &["/flushdns"]);
        }
        Op::AutomaticDns { iface, .. } => {
            let index = iface.to_string();
            program("netsh.exe", &["interface", "ipv4", "set", "dnsservers", &index, "source=dhcp"])?;
            // Fails where IPv6 is switched off, which is fine.
            let _ = program("netsh.exe", &["interface", "ipv6", "set", "dnsservers", &index, "source=dhcp"]);
            let _ = program("ipconfig.exe", &["/flushdns"]);
        }
        Op::ResetWinsock => program("netsh.exe", &["winsock", "reset"])?,
        Op::ResetNetwork => {
            // Reports an error on most computers, for one key that is protected. Winsock decides.
            let _ = program("netsh.exe", &["interface", "ip", "reset"]);
            let result = program("netsh.exe", &["winsock", "reset"]);
            let _ = program("ipconfig.exe", &["/flushdns"]);
            result?;
        }
        Op::RestartService => return Err(Error::Unsupported),
        Op::Configure { adapter, changes } => {
            let device = find(adapter)?;
            return repair::configure(&mut Writer { device: &device }, changes);
        }
    }
    Ok(DONE)
}

fn program(name: &str, args: &[&str]) -> Result<(), Error> {
    let status = hidden_command(system_program(name))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => Ok(()),
        other => {
            log::line("repair", &format!("{name} {args:?}: {other:?}"));
            Err(Error::Failed)
        }
    }
}

fn restart_all() -> Result<(), Error> {
    let on: Vec<_> = devices().into_iter().filter(|d| !d.disabled).collect();
    if on.is_empty() {
        return Err(Error::AdapterMissing);
    }
    // Every one gets its turn, even if one of them fails.
    let results: Vec<_> = on.iter().map(Device::restart).collect();
    results.into_iter().collect()
}

fn renew(only: Option<u32>) -> Result<(), Error> {
    let mut size = 0;
    let mut buffer: Vec<u64>;
    let adapters = unsafe {
        GetInterfaceInfo(null_mut(), &mut size);
        buffer = vec![0; (size as usize).div_ceil(8).max(1)];
        let info = buffer.as_mut_ptr().cast::<IP_INTERFACE_INFO>();
        if GetInterfaceInfo(info, &mut size) != NO_ERROR {
            return Err(Error::NoConnection);
        }
        std::slice::from_raw_parts((*info).Adapter.as_ptr(), (*info).NumAdapters.max(0) as usize)
    };
    let mut last = NO_ERROR;
    let mut found = false;
    for adapter in adapters.iter().filter(|a| only.is_none_or(|i| i == a.Index)) {
        found = true;
        unsafe {
            // Renewing has to happen whatever releasing says, or the adapter is left without an address.
            IpReleaseAddress(adapter);
            last = IpRenewAddress(adapter);
        }
    }
    match only {
        _ if !found => Err(Error::NoConnection),
        Some(_) if last == NO_ERROR => Ok(()),
        // With all of them at once, the unplugged ones fail. What counts is a way out.
        None if default_route().is_some() => Ok(()),
        _ => {
            log::line("repair", &format!("renew: error {last}"));
            Err(Error::NoAnswer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boost::Change;

    #[test]
    fn a_request_survives_the_command_line() {
        let op = Op::Configure {
            adapter: "{99D2 \"quoted\" & | %PATH%}".into(),
            changes: vec![Change { keyword: "*EEE".into(), value: Some("Rețea".into()) }],
        };
        let hex = encode(&op);
        assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(decode(&hex), Some(op));
        for bad in ["", "zz", "7b7", "7b7d", "é1"] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn results_survive_the_exit_code() {
        let outcome = |changed, refused| Ok(BoostOutcome { changed, refused });
        for r in
            [outcome(0, 0), outcome(4, 0), outcome(3, 2), Err(Error::Refused), Err(Error::AdapterMissing)]
        {
            assert_eq!(from_code(to_code(r) as u32), r);
        }
        // Killed, crashed or blocked by an antivirus.
        assert_eq!(from_code(0xc000_0005), Err(Error::Failed));
        assert_eq!(from_code(0), Err(Error::Failed));
    }

    #[test]
    fn a_normal_start_is_not_an_elevated_one() {
        assert_eq!(elevated_entry(), None);
    }
}
