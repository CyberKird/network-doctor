//! Everything that changes the system. Nothing here runs without a click.

use serde::{Deserialize, Serialize};

use crate::{
    Error,
    boost::Change,
    dns,
    sys::{self, Iface, Route},
    types::{BoostOutcome, Tool, ToolCost, ToolId},
};

/// One change that needs administrator rights, complete enough to be handed to
/// another process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    FlushDns,
    /// None renews every adapter, for when there is no connection to single one out.
    RenewIp {
        iface: Option<u32>,
    },
    /// By `Iface::id`. None restarts every physical adapter that is switched on.
    Restart {
        adapter: Option<String>,
    },
    SetEnabled {
        adapter: String,
        on: bool,
    },
    PublicDns {
        adapter: String,
        iface: u32,
        v6: bool,
    },
    AutomaticDns {
        adapter: String,
        iface: u32,
    },
    ResetWinsock,
    ResetNetwork,
    RestartService,
    /// Writes driver settings, then restarts the adapter once.
    Configure {
        adapter: String,
        changes: Vec<Change>,
    },
}

/// Every tool, on every system, mildest first.
pub fn tools() -> Vec<Tool> {
    const WINDOWS: bool = cfg!(windows);
    let asks = !sys::is_admin();
    let tool = |id, available, elevated, cost| Tool { id, available, elevated: elevated && asks, cost };
    vec![
        // On macOS mDNSResponder has a cache of its own, and only root can signal it.
        tool(ToolId::FlushDns, true, cfg!(target_os = "macos"), ToolCost::None),
        tool(ToolId::RenewIp, true, true, ToolCost::BriefDisconnect),
        tool(ToolId::RestartAdapter, true, true, ToolCost::BriefDisconnect),
        tool(ToolId::RestartService, !WINDOWS, true, ToolCost::BriefDisconnect),
        tool(ToolId::PublicDns, true, true, ToolCost::ChangesDns),
        tool(ToolId::AutomaticDns, true, true, ToolCost::ChangesDns),
        tool(ToolId::ResetWinsock, WINDOWS, true, ToolCost::NeedsReboot),
        tool(ToolId::ResetNetwork, WINDOWS, true, ToolCost::NeedsReboot),
    ]
}

/// What a tool means on this network, right now.
fn op_for(id: ToolId, route: Option<Route>, interfaces: &[Iface]) -> Result<Op, Error> {
    let in_use = route.and_then(|r| interfaces.iter().find(|i| i.index == r.iface));
    let needed = in_use.ok_or(Error::NoConnection);
    Ok(match id {
        ToolId::FlushDns => Op::FlushDns,
        // A fixed address has no lease; asking for permission first would be for nothing.
        ToolId::RenewIp if in_use.is_some_and(|i| i.dhcp == Some(false)) => return Err(Error::NothingToDo),
        ToolId::RenewIp => Op::RenewIp { iface: in_use.map(|i| i.index) },
        ToolId::RestartAdapter => Op::Restart { adapter: in_use.map(|i| i.id.clone()) },
        ToolId::PublicDns => {
            let i = needed?;
            Op::PublicDns { adapter: i.id.clone(), iface: i.index, v6: i.has_public_v6() }
        }
        ToolId::AutomaticDns => {
            let i = needed?;
            Op::AutomaticDns { adapter: i.id.clone(), iface: i.index }
        }
        ToolId::ResetWinsock if cfg!(windows) => Op::ResetWinsock,
        ToolId::ResetNetwork if cfg!(windows) => Op::ResetNetwork,
        ToolId::RestartService if !cfg!(windows) => Op::RestartService,
        ToolId::ResetWinsock | ToolId::ResetNetwork | ToolId::RestartService => {
            return Err(Error::Unsupported);
        }
    })
}

pub fn run_tool(id: ToolId) -> Result<(), Error> {
    let op = op_for(id, sys::default_route(), &sys::interfaces())?;
    run(&op).map(|_| ())
}

/// Runs with the rights it needs, asking for them if necessary.
pub fn run(op: &Op) -> Result<BoostOutcome, Error> {
    let elevated = *op != Op::FlushDns || cfg!(target_os = "macos");
    if elevated && !sys::is_admin() { sys::run_elevated(op) } else { sys::apply(op) }
}

/// Written as a plan, so the order and the outcome can be tested without a driver.
#[cfg_attr(not(windows), allow(dead_code))]
pub trait DriverAccess {
    fn write(&mut self, change: &Change) -> bool;
    fn restart(&mut self) -> Result<(), Error>;
}

/// One restart at the end, and none at all if the driver took nothing.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn configure(driver: &mut dyn DriverAccess, changes: &[Change]) -> Result<BoostOutcome, Error> {
    let changed = changes.iter().filter(|c| driver.write(c)).count() as u32;
    let refused = changes.len() as u32 - changed;
    if changed == 0 && refused > 0 {
        return Err(Error::Refused);
    }
    driver.restart()?;
    Ok(BoostOutcome { changed, refused })
}

/// For servers as command arguments.
pub fn public_servers(v6: bool) -> Vec<String> {
    let v6 = dns::PUBLIC_V6.iter().filter(|_| v6);
    dns::PUBLIC_V4.iter().chain(v6).map(ToString::to_string).collect()
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;
    use crate::sys::IfaceKind;

    fn iface(index: u32, id: &str, dhcp: bool, address: &str) -> Iface {
        Iface {
            index,
            id: id.into(),
            name: format!("Rețea [{id}]"),
            description: String::new(),
            mac: None,
            kind: IfaceKind::Ethernet,
            addresses: vec![(address.parse().unwrap(), 64)],
            gateways: vec![],
            dns: vec![],
            dhcp: Some(dhcp),
            link_bps: None,
        }
    }

    #[test]
    fn acts_on_the_adapter_in_use_only() {
        let interfaces = [iface(1, "vpn", true, "10.8.0.2"), iface(2, "lan", true, "2a02::1")];
        let route = Route { iface: 2, gateway: Ipv4Addr::new(192, 168, 0, 1), metric: 1, tunnel: false };
        let op = |id| op_for(id, Some(route), &interfaces);
        assert_eq!(op(ToolId::RestartAdapter), Ok(Op::Restart { adapter: Some("lan".into()) }));
        assert_eq!(op(ToolId::PublicDns), Ok(Op::PublicDns { adapter: "lan".into(), iface: 2, v6: true }));
        assert_eq!(op(ToolId::AutomaticDns), Ok(Op::AutomaticDns { adapter: "lan".into(), iface: 2 }));
        assert_eq!(op(ToolId::RenewIp), Ok(Op::RenewIp { iface: Some(2) }));
    }

    #[test]
    fn works_without_a_connection_where_that_makes_sense() {
        let op = |id| op_for(id, None, &[]);
        assert_eq!(op(ToolId::RenewIp), Ok(Op::RenewIp { iface: None }));
        assert_eq!(op(ToolId::RestartAdapter), Ok(Op::Restart { adapter: None }));
        assert_eq!(op(ToolId::PublicDns), Err(Error::NoConnection));
    }

    #[test]
    fn a_fixed_address_has_nothing_to_renew() {
        let route = Route { iface: 2, gateway: Ipv4Addr::new(192, 168, 0, 1), metric: 1, tunnel: false };
        assert_eq!(
            op_for(ToolId::RenewIp, Some(route), &[iface(2, "a", false, "10.0.0.2")]),
            Err(Error::NothingToDo)
        );
    }

    struct Fake {
        refuses: &'static [&'static str],
        log: Vec<String>,
    }

    impl DriverAccess for Fake {
        fn write(&mut self, c: &Change) -> bool {
            let ok = !self.refuses.contains(&c.keyword.as_str());
            if ok {
                self.log.push(c.keyword.clone());
            }
            ok
        }

        fn restart(&mut self) -> Result<(), Error> {
            self.log.push("restart".into());
            Ok(())
        }
    }

    #[test]
    fn restarts_once_after_all_changes_and_counts_refusals() {
        let changes = ["a", "b"].map(|k| Change { keyword: k.into(), value: None });
        let mut fake = Fake { refuses: &[], log: vec![] };
        assert_eq!(configure(&mut fake, &changes), Ok(BoostOutcome { changed: 2, refused: 0 }));
        assert_eq!(fake.log, ["a", "b", "restart"]);

        let mut fake = Fake { refuses: &["a"], log: vec![] };
        assert_eq!(configure(&mut fake, &changes), Ok(BoostOutcome { changed: 1, refused: 1 }));

        let mut fake = Fake { refuses: &["a", "b"], log: vec![] };
        assert_eq!(configure(&mut fake, &changes), Err(Error::Refused));
        assert_eq!(fake.log, [""; 0], "no restart for nothing");
    }

    #[test]
    fn offers_the_same_tools_everywhere_and_says_what_is_missing() {
        let tools = tools();
        assert_eq!(tools.len(), 8);
        assert_eq!(tools[0].cost, ToolCost::None);
        for t in &tools {
            assert_eq!(op_for(t.id, None, &[]) != Err(Error::Unsupported), t.available, "{t:?}");
        }
    }
}
