# Chat Guard

A native mod for Horizon dedicated servers that moderates what players write. Vanilla 26.3 clients join without
installing anything. It takes over from Horizon's built-in chat filter, which
[horizon-rust/horizon#21257](https://github.com/horizon-rust/horizon/pull/21257) removes: the same word list,
matcher and escalation, and checks the old filter did not have. Mutes and bans are the server's own, so `/mutelist`,
`/unmute`, `/banlist` and `/pardon` manage what it hands out.

It is on as soon as it is installed. `config/chat_guard.toml` changes or turns off anything
([examples/chat_guard.toml.example](examples/chat_guard.toml.example) shows every setting at its default).

## What it checks

| Check | Where | What happens |
|---|---|---|
| Slurs (built-in list) and your `block` lists | chat, message commands, signs, books and their titles, anvil names, player names | refused; a hit (not for anvil names and player names) |
| Your `censor` lists | chat and signs | sent with `***`; refused where the text can't be changed |
| Your `alert` lists | everything but anvil names | sent; staff are told, with the text, and it is logged |
| Rate | chat and message commands | a token bucket (5 at once, refilled over 5 s); a hit |
| Repeats | chat and message commands | alike the player's own last lines (trigram similarity), or the same line from 4 players; a hit |
| Advertising | chat, message commands, signs, books | IPs and domains, also `(dot)`, `[.]`, spaced dots and full-width characters; `ads.allow` passes; a hit |
| Capitals, held-down characters | chat | sent in lower case, or cut short |
| Zalgo, direction overrides, private-use characters | chat and signs (stripped), message commands (refused) | |
| Newcomers | chat and message commands for 3 s; any address for 60 s | refused |

The message commands are `/msg`, `/tell`, `/w`, `/me`, `/say`, `/teammsg` and `/tm` (`commands.messages` changes the
list). Operators of level 2 and above (`staff.bypass_level`) skip every check but the words.

## Hits

Each kind of hit has its own level, which falls back to nothing once `window_minutes` pass without a hit; time
muted doesn't count. An operator who lifts one of these mutes with `/unmute` gives the player a clean start at their
next hit.

| `[punish.*]` | Window | Warning from | Mute | Temporary ban | Staff alert from |
|---|---|---|---|---|---|
| `words` | 10 min | 1st hit | 2nd hit, 10 min | 3rd hit, 24 h | 2nd hit |
| `spam` | 2 min | 2nd | 5th, 5 min | never | 5th |
| `ads` | 10 min | 1st | 3rd, 30 min | never | 1st |

`kick` is a further threshold, off by default. The `words` defaults are the old filter's.

## Commands

- Operator level 3: `/slowmode <seconds>` (0: off), `/chatlock` (locks or opens chat), `/clearchat`,
  `/chatguard reload`.
- Everyone: `/ignore <player>` (`/ignore` alone lists them), `/unignore <player>`.

An ignored player's chat, `/say` and `/me` are not sent to who ignores them, and their `/msg` to them is refused.
Slow mode counts from a player's last message, also one sent before it was turned on. Slow mode and the lock are not
kept over a restart.

## Files

- `config/chat_guard.toml`: settings. Your own word lists are paths relative to the server folder, in the format
  the top of [src/rules/slurs.rs](src/rules/slurs.rs) explains.
- `logs/chat-guard.log`: one line per refused text (and per `alert` match), with its wording, for operators:
  `2026-12-02T18:05:39Z <name> <uuid> chat slur hit 2 muted: <text>`. An anvil name typed over writes one line.
  The console names who was muted, kicked or banned, never the text.
- `horizon-mod-data/chat_guard/ignores.json`: the ignore lists.
- Mutes are in the server's `chat-filter-mutes.json` and bans in `banned-players.json`, with `chat_guard` as who.

A file the mod refuses at start is logged and the defaults apply, so a typo does not leave the server unfiltered;
a refused `/chatguard reload` keeps the running settings. A list it can't read turns the built-in one on.

## Moving from `[chat_filter]`

The old section of `server.toml` does nothing now; delete it. `mute_after`, `tempban_after`, `window_minutes`,
`mute_minutes` and `tempban_hours` are `[punish.words]`' `mute`, `ban`, `window_minutes`, `mute_minutes` and
`ban_hours`. A `words_file` is a `block` list with `words.default_list = false`.

Differences from the old filter: book pages are checked too, not only titles; player names are checked; there is no
`chat_filtered` event in horizon-server's event stream.

## Limits

- Dedicated servers only. LAN worlds and single player are not moderated, as before.
- Anvil names are checked as they are typed: the server gives no result for a refused one. A vanilla client may
  still show its own predicted result in the slot; it can't be taken.
- `/teammsg` is checked, but `/ignore` does not hide it: the server asks mods about each receiver for public chat
  only. A `/msg` to a selector, a UUID or a nickname is refused while anyone online ignores the sender, since it
  could reach them.
- Only the message of the commands in `commands.messages` is checked. An operator's `/execute ... run say`, and
  `/kick` or `/ban` reasons, are not (a mute still refuses them).
- Censor lists don't apply to player names, which can't be rewritten: use a `block` list for names.
- A word or address split across book pages is not seen. On a sign it is, when the lines read as separate words.
- The address check looks for the endings in `ads.tlds`; endings that are also English words are left out. It will
  sometimes read an innocent `word . net` as an address.
- Hit levels are kept in memory: a restart forgets them (mutes and bans stay).

## Licence

LGPL-3.0-or-later ([LICENSE](LICENSE), with the [GPL-3.0](COPYING.GPL-3.0) it builds on). `src/rules/words.rs`,
`src/rules/normalize.rs`, their tests, the line format in `src/log.rs` and the list in `src/rules/slurs.rs` are ported from Horizon's
`horizon-chat-filter`, Copyright (C) the Horizon contributors, LGPL-3.0-or-later.

The list holds slurs. They are written there only so that they can be recognised.

## Build

The mod needs a Horizon build with the `player_edit_book_text` hook and `PlayerRef`'s `mute_until`, `muted` and
`ban_until` ([horizon-rust/horizon#21257](https://github.com/horizon-rust/horizon/pull/21257)). The commit it
targets is `[native] horizon` in `horizon-mod.toml`. That pull request is not merged, so no signed SDK exists for it
yet.

For plain Cargo, the SDK API sources under `.horizon/sdk/api/` can be a worktree of a Horizon checkout:

```sh
git -C /path/to/horizon worktree add --detach "$PWD/.horizon/sdk/api" <the pinned commit>
cargo test
cargo clippy --all-targets -- -D warnings
```

To build the server engine against the unmerged commit, from a checkout of it with the game files prepared
(Linux; `SDK` and `OUT` are new folders, and the launcher homes are scratch ones):

```sh
python3 tools/prebuilt_game.py build SDK --server
for p in horizon-game horizon-prepare horizon-server; do cargo build --profile fast -p $p; done
cargo build --profile fast -p horizon-client-lib --bin horizon-ctl
cargo run --profile fast -p cargo-horizon-mod -- wasm-std target/fast/horizon-wasm-std.wasm
target/fast/horizon-prepare compile-exporters --root .   # then copy .local/exporters/<hash>/* to exporters/
horizon-launcher developer-install . --program target/fast/horizon-client --trust-unsigned
horizon-launcher prepare --version developer-...
HORIZON_LAUNCHER_DEVELOPER_SDK=SDK horizon-launcher native-build /path/to/chat-guard \
    --server-output OUT --version developer-... --trust-native-code
```

`native-build` works from a copy of this folder with the game's own `Cargo.lock`, extended by
`cargo metadata --offline`, when the checked-in lock doesn't match the engine's dependencies.

Then point the server at `OUT/horizon-engine` (`horizon-server config set engine.path=...`) and start it.

## Verify

`tests/dedicated.py` starts the exported engine as a dedicated server in a fresh folder (offline mode, a flat world)
and drives it with bare protocol clients:

```sh
python3 tests/dedicated.py --engine /path/to/horizon --binary OUT/horizon-engine \
    --resources /path/to/horizon-client/26.3 --out "$(mktemp -d)"
```

## Tried on a server

Engine `fc4b429515`, on one Linux machine over loopback, an offline-mode flat world, no config file (the defaults)
until the reload step. `tests/dedicated.py` passed:

| What | Result |
|---|---|
| A name holding a slur | refused at login |
| A slur in chat, then in `/msg` | neither reaches anyone; a warning, then a 10 minute mute in `/mutelist`, with one notice |
| 12 chat lines at once | 5 sent, the rest refused; muted 5 minutes for spamming |
| A slur on a sign, in a book, on a sign again | sign and book unchanged; warned, muted, banned for 24 hours |
| A slur typed into an anvil | no result, nothing to take, one log line, no hit |
| An address, a `censor` list after `/chatguard reload`, `/ignore`, `/chatlock`, `/slowmode`, `/clearchat` | as above |
| A restart | both mutes still listed and enforced; `/unmute` lifts |

Not tried: a Mojang (Java) client, online mode (signed chat), a server behind a proxy, many players, Windows or
macOS.
