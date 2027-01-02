//! The mod's permission nodes and who holds them.

use mod_api::{
    CommandSource, NodeDefault, PermissionError, PermissionLevel, PermissionNode, PermissionNodes,
    PermissionValue, PermissionValueType, ServerHost,
};

pub const PLAY: &str = "tournament.play";
pub const ADMIN: &str = "tournament.admin";

/// The nodes with the operator level that holds them without a permission handler.
const NODES: [(&str, u8); 2] = [(PLAY, 0), (ADMIN, 2)];

/// The operator level a node's default grants.
pub fn level(name: &str) -> u8 {
    NODES.iter().find(|n| n.0 == name).map_or(4, |n| n.1)
}

pub fn node(name: &str) -> PermissionNode {
    PermissionNode::new(name, PermissionValueType::Boolean)
}

pub fn declare(nodes: &mut dyn PermissionNodes) {
    for (name, level) in NODES {
        let default = NodeDefault::Level(PermissionLevel::from_level(level.into()));
        if let Err(e) = nodes.add(node(name), default) {
            eprintln!("[tournament] could not declare {name}: {e}");
        }
    }
}

/// Whether a command's source holds the node. Without the permission service a player's operator
/// level decides; a handler's failure is never a grant.
pub fn allowed(host: &mut dyn ServerHost, source: &CommandSource, name: &str) -> bool {
    let CommandSource::Player { player, .. } = source else {
        return source.permission().level() >= level(name);
    };
    match host.permission_query(&node(name), player.uuid(), &[]) {
        Ok(PermissionValue::Boolean(granted)) => granted,
        Err(PermissionError::NotInitialized | PermissionError::Unregistered) => {
            host.operator_level(player.uuid()).unwrap_or(0) >= level(name)
        }
        _ => false,
    }
}
