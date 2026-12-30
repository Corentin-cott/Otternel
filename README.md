# Otternel

Successor of [ServerSentinel](https://github.com/Corentin-cott/ServerSentinel). Otternel is a Rust service that stores player game data and monitors server logs.

## Cobblemon

The Pokemon of every player (party and PC) are saved in the PocketBase collection `cobblemon_pokemon`, one record per Pokemon, at each periodic player stats fetch (Cobblemon 1.5 to 1.8, default `nbt` storage).

The stats of every player (captures, victories, Pokedex...) are saved in `cobblemon_stats`, one record per player and server.

To enable it for a Minecraft server, mount the `pokemon`, `pokedex` and `cobblemonplayerdata` folders of its world, read only, in `/cobblemon/<server_id>/` (see `docker-compose.yml`). The `counters` of the stats also need the `stats` folder of the world in `/stats/<server_id>/`. `<server_id>` is the id of the server in PocketBase. The `/cobblemon` root can be changed with `COBBLEMON_FOLDER`.

- `box` and `slot` start at 1, as in game. `box` is 0 for the party.
- Released Pokemon are deleted, unless some of the server's files could not be read.
- The unique key is `(server, player, pokemon_uuid)`: a copied Pokemon keeps its UUID, so it can belong to several players.
- The unique key of the stats is `(server, player)`. A file that cannot be read never resets the stats already saved.
- `counters` only exist since Cobblemon 1.7: they can be lower than the totals, which start at the first connection.

## Daily Minecraft stats

`players_stats` keeps the totals of every player. At each periodic player stats fetch, what a player did since the previous fetch (new totals - saved totals) is also added to their record of the day in the PocketBase collection `players_stats_daily`.

The collection must be created by hand. Until it exists, daily stats are skipped and the totals are saved as usual.

| Field | Type | Content |
|---|---|---|
| `server` | Relation to `servers` | |
| `account_id` | Plain text | Minecraft UUID, as in `players_stats` |
| `created` | Autodate, on create only | Gives the day of the record, stored in UTC |
| `playtime` | Number | In ticks (20 = 1 second) |
| `deaths`, `mob_kills`, `player_kills` | Number | |
| `blocks_mined`, `blocks_placed` | Number | |
| `total_distance`, `distance_walked`, `distance_elytra`, `distance_fligth` | Number | In cm |
| `mobs_killed`, `items_crafted`, `items_broken` | JSON | `{ id: count }`, only what was done that day |

The number and JSON fields must not be required (`Nonempty`), as `0` and `{}` are normal values. Add an index on `(server, account_id, created)`: it can't be unique per day, as `created` contains the time.

- `created` must be converted to local time to get the day: `2026-12-29 23:30:00Z` is December 30 in France.
- The day is the local one at the time of the fetch (`TZ` in `docker-compose.yml`): what is done around midnight can be saved on the next day. If Otternel was stopped, everything done meanwhile is saved on the day it restarts.
- The first fetch of a player is only a starting point: it creates their totals, but no daily record.
- If the playtime went down, the world was reset: the new totals are taken as they are.
