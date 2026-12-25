use crate::types::{Tool, ToolCost, ToolId};

/// Every tool, on every system, mildest first.
pub fn list() -> Vec<Tool> {
    const WINDOWS: bool = cfg!(windows);
    let tool = |id, available, elevated, cost| Tool { id, available, elevated, cost };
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
