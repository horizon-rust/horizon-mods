# Tournament

Tournament is a native mod for Horizon dedicated servers: single-elimination 1v1 PvP tournaments in an arena staff
build. Everyone fights with the same kit and gets their own items back afterwards.

Dedicated servers only. On a LAN or in single player the mod does nothing.

## Setting it up

Build an arena with two starting places and a stand to watch from. Then, once:

1. Fill your own inventory, armour and off hand with what fighters should get, and run `/tournament setkit`.
2. Stand where each fighter starts, looking the way they should look: `/tournament setspawn 1`, `/tournament setspawn 2`.
3. Stand where players wait and watch: `/tournament setspectator`.

`/tournament setup` shows what is set. Fighters stay within 40 blocks of the middle between the two starts;
`/tournament setradius <blocks>` changes that.

For sumo on a platform in the air, `/tournament setminy <y>`: a fighter who falls below that height loses the game at
once. -64 is as good as none.

Fighters can't place or break blocks, so leave blocks and buckets out of the kit.

## Running one

`/tournament open`, wait for players to click the invitation, then `/tournament start`. 2 to 64 players can join. The
bracket is drawn at random, and players without an opponent in the first round go straight to the next.

Matches run one at a time. The two fighters are moved to the arena with the kit and stand still for a 5 second
countdown. The blow that would kill ends the game: nobody really dies. One game decides a match, and the final is best
of three. The winner is announced to the server; there are no prizes.

Whoever leaves the server during their match, or isn't there when it is called, loses it at once. There is no time
limit: `/tournament win <player>` decides a match that doesn't end.

## Commands

| Command | What it does |
|---|---|
| `/tournament join`, `/tournament leave` | Join the open tournament, or leave it (a loss once it runs) |
| `/tournament bracket` | Who fights whom |
| `/tournament spectate` | Go to the stand, and back |
| `/tournament open`, `start`, `cancel` | Let players join, start with who has joined, end it without a winner |
| `/tournament win <player>` | Decide the current match |
| `/tournament setkit`, `setspawn <1 or 2>`, `setspectator`, `setradius <blocks>`, `setminy <y>`, `setup` | Set the arena up |

| Permission node | Default | Gates |
|---|---|---|
| `tournament.play` | everyone | the first three rows |
| `tournament.admin` | level 2 | the rest |

With the `permissions` mod, roles grant these. Without it, operator levels decide.

## How items are kept

Before a player gets the kit, their inventory, armour, health, hunger, experience, effects, game mode and position are
written to `horizon-mod-data/tournament/players/<uuid>.json`. They get all of it back about 21 seconds after their last
hit, so that a combat log doesn't take it for an escape. A player who left, or was on when the server stopped or
crashed, gets it back when they next join. A tournament doesn't survive a restart.

A player with an item on their cursor or in the inventory's crafting grid is asked to close their inventory first, both
before the kit and before they get their things back.

If a player's file is missing or damaged while they hold the kit, they keep waiting and the log says so. Put the file
back (from a backup) and they get their things within a second. If `setup.json` is damaged, no tournament can be opened
until it is fixed and the server restarted, but players still get their things back.

## Limits

- Don't remove the mod while a player's file is still in that folder: only the mod can give the items back.
- Being called to a match takes a player out of whatever they are doing, a fight elsewhere included.
- Items given to a fighter by a command during a match are lost with the kit.
- Arrows and tridents of the kit that stick in the ground stay there. Outsiders can pick them up, so close the arena off.
