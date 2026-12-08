//! The mod's permission nodes (phase 0's list), who holds them, time caps and rank protection.

use mod_api::{
    CommandSource, NodeDefault, PermissionError, PermissionLevel, PermissionNode, PermissionNodes,
    PermissionValue, PermissionValueType, ServerHost,
};

pub const WARN: &str = "punishments.warn";
pub const MUTE: &str = "punishments.mute";
pub const UNMUTE: &str = "punishments.unmute";
pub const MUTELIST: &str = "punishments.mutelist";
pub const KICK: &str = "punishments.kick";
pub const BAN: &str = "punishments.ban";
pub const BAN_IP: &str = "punishments.ban.ip";
pub const UNBAN: &str = "punishments.unban";
pub const UNBAN_IP: &str = "punishments.unban.ip";
pub const BANLIST: &str = "punishments.banlist";
pub const HISTORY: &str = "punishments.history";
pub const PUNISH: &str = "punishments.punish";
pub const NOTIFY: &str = "punishments.notify";
pub const SILENT: &str = "punishments.silent";
pub const PURGE: &str = "punishments.purge";
pub const MAX_BAN: &str = "punishments.max-ban";
pub const MAX_MUTE: &str = "punishments.max-mute";
/// The `permissions` mod's weight: rank protection compares it.
const WEIGHT: &str = "permissions.weight";

/// The Boolean nodes with the operator level that holds them without a permission handler.
pub const NODES: [(&str, u8); 15] = [
    (WARN, 3),
    (MUTE, 3),
    (UNMUTE, 3),
    (MUTELIST, 3),
    (KICK, 3),
    (BAN, 3),
    (BAN_IP, 3),
    (UNBAN, 3),
    (UNBAN_IP, 3),
    (BANLIST, 3),
    (HISTORY, 3),
    (PUNISH, 3),
    (NOTIFY, 3),
    (SILENT, 3),
    (PURGE, 4),
];

/// The operator level a node's default grants.
pub fn level(name: &str) -> u8 {
    NODES.iter().find(|n| n.0 == name).map_or(4, |n| n.1)
}

pub fn node(name: &str) -> PermissionNode {
    PermissionNode::new(name, PermissionValueType::Boolean)
}

fn integer(name: &str) -> PermissionNode {
    PermissionNode::new(name, PermissionValueType::Integer)
}

pub fn declare(nodes: &mut dyn PermissionNodes) {
    for (name, level) in NODES {
        let default = NodeDefault::Level(PermissionLevel::from_level(level.into()));
        if let Err(e) = nodes.add(node(name), default) {
            log::warn!("[punishments] could not declare {name}: {e}");
        }
    }
    for name in [MAX_BAN, MAX_MUTE] {
        let default = NodeDefault::Value(PermissionValue::Integer(-1));
        if let Err(e) = nodes.add(integer(name), default) {
            log::warn!("[punishments] could not declare {name}: {e}");
        }
    }
}

/// Whether the player `uuid` holds the node. Without the permission service their operator level
/// decides, as the node's default; a handler's failure is never a grant.
pub fn has(host: &mut dyn ServerHost, uuid: u128, name: &str) -> bool {
    match host.permission_query(&node(name), uuid, &[]) {
        Ok(PermissionValue::Boolean(granted)) => granted,
        Err(PermissionError::NotInitialized | PermissionError::Unregistered) => {
            host.operator_level(uuid).unwrap_or(0) >= level(name)
        }
        _ => false,
    }
}

/// Whether a command's source holds the node: a player through `has`, anyone else (console,
/// command blocks, functions) by their permission level.
pub fn allowed(host: &mut dyn ServerHost, source: &CommandSource, name: &str) -> bool {
    match source {
        CommandSource::Player { player, .. } => has(host, player.uuid(), name),
        other => other.permission().level() >= level(name),
    }
}

/// The online players holding the node.
pub fn holders(host: &mut dyn ServerHost, name: &str) -> Vec<u128> {
    let online: Vec<u128> = host
        .players()
        .server_players()
        .iter()
        .map(|p| p.uuid())
        .collect();
    online.into_iter().filter(|&u| has(host, u, name)).collect()
}

/// A player's time cap in seconds (`max-ban` / `max-mute`); -1 for none. The console and the rest
/// have none.
pub fn cap(host: &mut dyn ServerHost, source: &CommandSource, name: &str) -> i64 {
    let CommandSource::Player { player, .. } = source else {
        return -1;
    };
    match host.permission_query(&integer(name), player.uuid(), &[]) {
        Ok(PermissionValue::Integer(v)) => v,
        _ => -1,
    }
}

/// A player's rank: `permissions.weight` when the `permissions` mod declares it, else their
/// operator level. None when the handler fails.
fn rank(host: &mut dyn ServerHost, uuid: u128) -> Option<i64> {
    match host.permission_query(&integer(WEIGHT), uuid, &[]) {
        Ok(PermissionValue::Integer(w)) => Some(w),
        Err(PermissionError::Unregistered | PermissionError::NotInitialized) => {
            Some(i64::from(host.operator_level(uuid).unwrap_or(0)))
        }
        _ => None,
    }
}

/// Rank protection: whether `source` may punish the player `target`. The console, command blocks,
/// functions and level-4 operators always may; a player by `model::may_punish`. A rank that
/// can't be read refuses.
pub fn may_punish(host: &mut dyn ServerHost, source: &CommandSource, target: u128) -> bool {
    let CommandSource::Player { player, permission } = source else {
        return true;
    };
    let actor = player.uuid();
    if permission.level() >= 4 || host.operator_level(actor).unwrap_or(0) >= 4 {
        return true;
    }
    match (rank(host, actor), rank(host, target)) {
        (Some(a), Some(t)) => crate::model::may_punish(a, t),
        _ => false,
    }
}

/// Rank protection over several players at once (everyone on an address): the name of the first
/// whose rank isn't below the actor's, None when the actor may punish them all. Bypassing actors
/// (the console, level-4 operators) always may; a rank that can't be read counts as protected.
pub fn protected_among(
    host: &mut dyn ServerHost,
    source: &CommandSource,
    targets: &[(u128, String)],
) -> Option<String> {
    let CommandSource::Player { player, permission } = source else {
        return None;
    };
    let actor = player.uuid();
    if permission.level() >= 4 || host.operator_level(actor).unwrap_or(0) >= 4 {
        return None;
    }
    let Some(mine) = rank(host, actor) else {
        return targets.first().map(|(_, name)| name.clone());
    };
    let ranked: Vec<(String, Option<i64>)> = targets
        .iter()
        .map(|(uuid, name)| (name.clone(), rank(host, *uuid)))
        .collect();
    crate::model::first_protected(mine, &ranked).map(str::to_owned)
}
