// `/guide`: the chest menu that explains the SMP. A home page of topics, each opening a page with one item per
// command (its name, then what it does under it). This file holds the text and the layout; the click handling is in
// glue.rs. No game types. Also a module of this crate, for its tests.

/// Rows of the menu, 6: the biggest a chest has.
pub const ROWS: u8 = 6;
pub const SIZE: usize = ROWS as usize * 9;
/// Where the topic's own item (or the guide's book on the home page) sits.
pub const HEAD: usize = 4;
/// The way back on a topic's page.
pub const BACK: usize = 49;
/// Where the items go, in order: three rows of seven, a border of panes around them.
pub const CELLS: [usize; 21] = [
    10, 11, 12, 13, 14, 15, 16, 19, 20, 21, 22, 23, 24, 25, 28, 29, 30, 31, 32, 33, 34,
];

/// One command (or a few that go together) of a topic.
pub struct Entry {
    pub icon: &'static str,
    pub usage: &'static str,
    pub lore: &'static [&'static str],
}

/// A topic of the guide.
pub struct Topic {
    pub icon: &'static str,
    pub name: &'static str,
    pub color: &'static str,
    /// Under its name on the home page, and on its own page.
    pub blurb: &'static [&'static str],
    pub entries: &'static [Entry],
}

const fn e(icon: &'static str, usage: &'static str, lore: &'static [&'static str]) -> Entry {
    Entry { icon, usage, lore }
}

pub const TOPICS: [Topic; 12] = [
    Topic {
        icon: "minecraft:gold_ingot",
        name: "Economy",
        color: "gold",
        blurb: &[
            "Coins are the server's money.",
            "You earn them selling items and",
            "spend them in the shop and /ah.",
        ],
        entries: &[
            e(
                "minecraft:gold_nugget",
                "/balance [player]",
                &[
                    "Shows your balance, or the",
                    "balance of another player.",
                    "Short form: /bal",
                ],
            ),
            e(
                "minecraft:emerald",
                "/pay <player> <amount>",
                &[
                    "Gives coins to a player.",
                    "They need an account: anyone who",
                    "has played here has one.",
                ],
            ),
            e(
                "minecraft:gold_block",
                "/baltop [page]",
                &["The richest players, 10 a page."],
            ),
            e(
                "minecraft:spyglass",
                "/worth [item]",
                &[
                    "An item's price. It is the same",
                    "to buy and to sell.",
                    "With no name: the item in your hand.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:emerald",
        name: "Shop & market",
        color: "green",
        blurb: &[
            "Prices move with what players buy",
            "and sell. The market only trades",
            "plain items (not worn, named or",
            "enchanted), in survival or adventure.",
        ],
        entries: &[
            e(
                "minecraft:chest",
                "/shop  or  /market [item]",
                &[
                    "The market as a chest menu:",
                    "categories, each item's price, its",
                    "move over 1 h and 24 h and its volume.",
                    "An item's page buys or sells 1, 16",
                    "or 64, sells all you carry, and gives",
                    "its price chart as a map.",
                    "Lists filter, sort and search by name.",
                ],
            ),
            e(
                "minecraft:hopper",
                "/sell",
                &[
                    "Opens an empty chest. Click stacks of",
                    "your inventory to put them in (click one",
                    "in the menu to take it back).",
                    "When you close it, what the market buys",
                    "is sold; the rest comes back to you.",
                ],
            ),
            e(
                "minecraft:gold_nugget",
                "/buy <item> [count]",
                &[
                    "Buys from the market, only as much",
                    "as fits in your inventory.",
                ],
            ),
            e(
                "minecraft:spyglass",
                "/worth [item]",
                &[
                    "An item's price, or the one in your",
                    "hand when you give no name.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:barrel",
        name: "Auction house",
        color: "yellow",
        blurb: &[
            "Sell anything to other players:",
            "enchantments, names and contents",
            "are kept. Listing is free.",
        ],
        entries: &[
            e(
                "minecraft:barrel",
                "/ah",
                &[
                    "Opens every listing. The bottom bar",
                    "has a category filter and a sort",
                    "(click: next, right click: before).",
                    "Click a listing to buy it or bid.",
                    "Your listings and your mail are there.",
                ],
            ),
            e(
                "minecraft:name_tag",
                "/ah sell <price> [count]",
                &[
                    "Lists the stack in your hand (or part",
                    "of it) at a fixed price. It runs for",
                    "48 hours.",
                ],
            ),
            e(
                "minecraft:clock",
                "/ah auction <start> [hours]",
                &[
                    "Auctions the stack in your hand from a",
                    "starting bid, for 1 to 24 hours (12).",
                    "Bids are held until someone bids more.",
                ],
            ),
            e(
                "minecraft:gold_ingot",
                "/ah buy <id>  /ah bid <id> <amount>",
                &["Buys a fixed-price listing, or bids", "on an auction."],
            ),
            e(
                "minecraft:ender_chest",
                "/ah mine  /ah mail  /ah claim",
                &[
                    "Your listings, your mail, and taking",
                    "your mail into your inventory.",
                    "Click a listing of yours to take it",
                    "back if nobody bid on it.",
                ],
            ),
            e(
                "minecraft:compass",
                "/ah search <words>",
                &["The menu filtered to your words."],
            ),
        ],
    },
    Topic {
        icon: "minecraft:golden_shovel",
        name: "Land claims",
        color: "aqua",
        blurb: &[
            "Claim the chunk you stand in to keep",
            "others from building, breaking or",
            "opening things there. You get a few",
            "chunks to start and one more for every",
            "hour you play (by default).",
        ],
        entries: &[
            e(
                "minecraft:grass_block",
                "/claim",
                &[
                    "Claims the chunk you stand in, all its",
                    "height. Free land only.",
                ],
            ),
            e(
                "minecraft:barrier",
                "/unclaim",
                &["Frees the chunk you stand in, if it is", "yours."],
            ),
            e(
                "minecraft:spyglass",
                "/claim info",
                &["Says whose land the chunk is."],
            ),
            e(
                "minecraft:filled_map",
                "/claims  /claims map",
                &[
                    "Your claims, how many chunks you may",
                    "hold and who you trust. The map shows",
                    "11 by 11 chunks around you in chat.",
                ],
            ),
            e(
                "minecraft:glass",
                "/claim show",
                &[
                    "Toggles walls only you see on every",
                    "border near you: green is yours, red is",
                    "someone else's.",
                ],
            ),
            e(
                "minecraft:comparator",
                "/claim settings",
                &[
                    "A menu of 20 toggles for all your land:",
                    "what visitors may do, what the world",
                    "may do there, and PvP. Click to flip.",
                ],
            ),
            e(
                "minecraft:player_head",
                "/trust <player>  /untrust <player>",
                &[
                    "Lets a player build and use things on",
                    "all your land, or stops them.",
                ],
            ),
            e(
                "minecraft:white_banner",
                "/claim trust-team true|false",
                &[
                    "Whether your whole team may build on",
                    "your land. Off by default.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:red_bed",
        name: "Homes & warps",
        color: "red",
        blurb: &[
            "Places you can teleport to. A",
            "teleport may have a short warmup:",
            "stand still until it finishes.",
        ],
        entries: &[
            e(
                "minecraft:red_bed",
                "/sethome [name]",
                &[
                    "Sets a home where you stand, or moves",
                    "it. Without a name, it is called",
                    "\"home\".",
                ],
            ),
            e(
                "minecraft:ender_pearl",
                "/home [name]",
                &["Takes you to one of your homes."],
            ),
            e(
                "minecraft:book",
                "/homes",
                &["Lists your homes. Click one to go there."],
            ),
            e("minecraft:barrier", "/delhome [name]", &["Deletes a home."]),
            e(
                "minecraft:lodestone",
                "/warp <name>  /warps",
                &["Goes to a server warp; lists them all."],
            ),
            e(
                "minecraft:beacon",
                "/spawn",
                &["Takes you to a safe spot near the", "server's spawn."],
            ),
        ],
    },
    Topic {
        icon: "minecraft:ender_pearl",
        name: "Teleporting",
        color: "light_purple",
        blurb: &[
            "Visit friends, get a fresh start in",
            "the wild or go back where you were.",
        ],
        entries: &[
            e(
                "minecraft:ender_pearl",
                "/tpa <player>",
                &[
                    "Asks to teleport to a player. They have",
                    "60 seconds to answer.",
                ],
            ),
            e(
                "minecraft:ender_eye",
                "/tpahere <player>",
                &[
                    "Asks a player to teleport to you.",
                    "They have 60 seconds to answer.",
                ],
            ),
            e(
                "minecraft:lime_dye",
                "/tpaccept [player]",
                &["Accepts a request sent to you."],
            ),
            e(
                "minecraft:red_dye",
                "/tpdeny [player]",
                &["Turns a request down."],
            ),
            e(
                "minecraft:compass",
                "/rtp  or  /wild",
                &[
                    "Opens a menu: near the spawn (within",
                    "500 blocks) or spread out (500 to",
                    "10,000 blocks, the default).",
                    "A random safe spot in the Overworld,",
                    "once every 10 seconds.",
                    "/rtp near and /rtp spread skip the menu.",
                ],
            ),
            e(
                "minecraft:recovery_compass",
                "/back",
                &[
                    "Back to where you died, or where your",
                    "last teleport took you from.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:white_banner",
        name: "Teams",
        color: "white",
        blurb: &[
            "Play with your friends: a shared chat,",
            "shared homes and, if you want, shared",
            "trust on your land. You are in at most",
            "one team.",
        ],
        entries: &[
            e(
                "minecraft:white_banner",
                "/team create <name>",
                &[
                    "Founds a team for free and makes you its",
                    "owner. /team rename <name> renames it.",
                ],
            ),
            e(
                "minecraft:writable_book",
                "/team invite <player>",
                &[
                    "The owner asks a player to join (60 s).",
                    "They answer with /team accept [team] or",
                    "/team deny [team].",
                ],
            ),
            e(
                "minecraft:oak_door",
                "/team leave  /team kick <player>",
                &[
                    "Leave your team (the owner first hands it",
                    "over or disbands it), or the owner",
                    "removes a member.",
                ],
            ),
            e(
                "minecraft:crown_pottery_sherd",
                "/team transfer <player>  /team disband",
                &[
                    "The owner hands the team over, or ends it",
                    "(asks to confirm within 15 seconds).",
                ],
            ),
            e(
                "minecraft:book",
                "/team info [team]  /team list",
                &[
                    "Who owns a team and who is in it; every",
                    "team, the biggest first.",
                ],
            ),
            e(
                "minecraft:red_bed",
                "/team home  /team sethome <name>",
                &[
                    "The team's homes: /team home [name],",
                    "/team homes, /team sethome <name> (any",
                    "member) and /team delhome <name>.",
                ],
            ),
            e(
                "minecraft:diamond_sword",
                "/team pvp on|off",
                &[
                    "The owner decides whether teammates'",
                    "melee hits hurt each other. Off by",
                    "default.",
                ],
            ),
            e(
                "minecraft:oak_sign",
                "/tc  /tc <message>",
                &[
                    "/tc <message> writes once to your team.",
                    "/tc alone switches your chat between",
                    "your team and everyone.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:villager_spawn_egg",
        name: "Trading",
        color: "dark_green",
        blurb: &[
            "A safe swap of items and coins with",
            "another player, survival or adventure.",
        ],
        entries: &[
            e(
                "minecraft:villager_spawn_egg",
                "/trade <player>",
                &["Asks a player to trade. They have 60", "seconds to answer."],
            ),
            e(
                "minecraft:lime_dye",
                "/trade accept [player]",
                &[
                    "Accepts a request and opens the menu.",
                    "/trade deny [player] turns it down.",
                ],
            ),
            e(
                "minecraft:chest",
                "The trade menu",
                &[
                    "Your offer is on the left, theirs on the",
                    "right. Click a stack in your inventory to",
                    "add it and in your offer to take it back.",
                    "Any change clears both confirmations.",
                    "When both confirm, everything swaps at",
                    "once, or nothing does.",
                ],
            ),
            e(
                "minecraft:gold_nugget",
                "/trade money <amount>",
                &["The coins you add to your offer", "(0 for none)."],
            ),
            e(
                "minecraft:barrier",
                "/trade cancel",
                &[
                    "Ends your trade or withdraws your request.",
                    "Closing the menu does the same.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:diamond",
        name: "Games of chance",
        color: "light_purple",
        blurb: &[
            "Only on servers that turn gambling on.",
            "A limit applies to every bet. Play for",
            "fun and never with coins you need.",
        ],
        entries: &[
            e(
                "minecraft:gold_nugget",
                "/coinflip <amount> [player]",
                &[
                    "Stakes an amount for anyone (or one",
                    "player) to match. A fair coin decides and",
                    "the winner takes both stakes.",
                ],
            ),
            e(
                "minecraft:lime_dye",
                "/coinflip accept <player>",
                &[
                    "Takes an offer. /coinflip cancel",
                    "withdraws yours and /coinflip list shows",
                    "those waiting for you.",
                ],
            ),
            e(
                "minecraft:paper",
                "/lottery  /lottery buy <tickets>",
                &[
                    "The pot, your tickets and the time to the",
                    "draw; buys tickets.",
                ],
            ),
            e(
                "minecraft:note_block",
                "/casino",
                &[
                    "The lobby menu: roulette, slots, crash and",
                    "blackjack. /casino <game> opens a table.",
                ],
            ),
            e(
                "minecraft:book",
                "/casino help  top  stats",
                &[
                    "Every game's odds and house edge and the",
                    "limits; today's biggest wins; what you",
                    "bet and won today.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:oak_sign",
        name: "Chat & extras",
        color: "blue",
        blurb: &[
            "Talk to people near you, see your time",
            "played and shape your screen.",
        ],
        entries: &[
            e(
                "minecraft:oak_sign",
                "/pc <message>",
                &[
                    "Proximity chat: only you and the players",
                    "within 64 blocks of you, in your",
                    "dimension, read it.",
                ],
            ),
            e(
                "minecraft:bell",
                "/pingsound [on|off]",
                &[
                    "Whether you hear a ding when someone names",
                    "you in chat or messages you.",
                ],
            ),
            e(
                "minecraft:clock",
                "/playtime [player]",
                &[
                    "How long you (or a player who is on) have",
                    "played here. Your time grows your claims.",
                ],
            ),
            e(
                "minecraft:item_frame",
                "/sidebar [on|off]",
                &[
                    "Hides or shows the scoreboard sidebar with",
                    "your balance and playtime. Remembered.",
                ],
            ),
            e(
                "minecraft:name_tag",
                "/nick  /realname <nick>",
                &[
                    "Nicknames are for those who may use them.",
                    "/realname tells who goes by a nickname.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:writable_book",
        name: "Rules & reports",
        color: "red",
        blurb: &["Keep the server fun for everyone."],
        entries: &[
            e(
                "minecraft:written_book",
                "/rules",
                &[
                    "Reads the server's rules. Break them and",
                    "the staff can mute, kick or ban you.",
                ],
            ),
            e(
                "minecraft:target",
                "/report <player> <reason>",
                &[
                    "Tells the staff about a player who is",
                    "griefing, cheating or being abusive. Say",
                    "what happened so they can act on it.",
                ],
            ),
            e(
                "minecraft:shield",
                "Claims protect you",
                &[
                    "Claim your base: nobody else can break,",
                    "build or open things there unless you",
                    "trust them.",
                ],
            ),
        ],
    },
    Topic {
        icon: "minecraft:knowledge_book",
        name: "Getting started",
        color: "green",
        blurb: &["Five steps for a new player."],
        entries: &[
            e(
                "minecraft:oak_log",
                "1. Gather",
                &[
                    "Mine, farm and explore. Use /rtp to get",
                    "away from the spawn.",
                ],
            ),
            e(
                "minecraft:gold_ingot",
                "2. Earn",
                &[
                    "/sell your spare items. Check /worth and",
                    "/shop for prices.",
                ],
            ),
            e(
                "minecraft:golden_shovel",
                "3. Claim",
                &["Stand in your base and run /claim."],
            ),
            e(
                "minecraft:red_bed",
                "4. Set a home",
                &["/sethome, then /home to come back."],
            ),
            e(
                "minecraft:player_head",
                "5. Make friends",
                &[
                    "/tpa to visit, /trust to let them build,",
                    "/team create to play together.",
                ],
            ),
        ],
    },
];

/// The topic whose item sits in home-page `slot`.
pub fn topic_at(slot: usize) -> Option<usize> {
    CELLS
        .iter()
        .position(|&s| s == slot)
        .filter(|&i| i < TOPICS.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_fits_a_page() {
        assert!(TOPICS.len() <= CELLS.len());
        for t in &TOPICS {
            assert!(
                !t.entries.is_empty() && t.entries.len() <= CELLS.len(),
                "{}",
                t.name
            );
        }
    }

    #[test]
    fn cells_are_inside_the_border() {
        for &c in &CELLS {
            assert!(c < SIZE && (1..8).contains(&(c % 9)) && c >= 9 && c < SIZE - 9);
        }
    }

    #[test]
    fn a_click_on_a_cell_picks_its_topic() {
        assert_eq!(topic_at(10), Some(0));
        assert_eq!(topic_at(CELLS[TOPICS.len() - 1]), Some(TOPICS.len() - 1));
        assert_eq!(topic_at(CELLS[TOPICS.len()]), None);
        assert_eq!(topic_at(0), None);
    }
}
