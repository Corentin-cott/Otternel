# Otternel

Successor of [ServerSentinel](https://github.com/Corentin-cott/ServerSentinel). Otternel is a Rust service that stores player game data and monitors server logs.

## Cobblemon

The Pokemon of every player (party and PC) are saved in the PocketBase collection `cobblemon_pokemon`, one record per Pokemon, at each periodic player stats fetch (Cobblemon 1.5 to 1.8, default `nbt` storage).

To enable it for a Minecraft server, mount the `pokemon` folder of its world, read only, in `/cobblemon/<server_id>/pokemon` (see `docker-compose.yml`). `<server_id>` is the id of the server in PocketBase. The `/cobblemon` root can be changed with `COBBLEMON_FOLDER`.

- `box` and `slot` start at 1, as in game. `box` is 0 for the party.
- Released Pokemon are deleted, unless some of the server's files could not be read.
- The unique key is `(server, player, pokemon_uuid)`: a copied Pokemon keeps its UUID, so it can belong to several players.
