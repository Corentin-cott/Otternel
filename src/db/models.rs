use serde::{Deserialize, Serialize};

// PocketBase record ids are 15-char strings (not auto-increment integers), so
// every id and relation field is a `String`. Datetime-like fields are kept as
// RFC3339 strings: PocketBase accepts that for both `date` and `text` fields,
// which avoids coupling the models to a specific column type.

/// A server (PocketBase `servers` collection).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub r#type: Option<String>,
    /// Relation id pointing to the `platforms` collection.
    pub platform: String,
    /// Resolved platform name (e.g. "minecraft"), populated by the repository
    /// from `?expand=platform`. Not a real `servers` field.
    #[serde(skip)]
    pub platform_name: Option<String>,
    pub version: String,
    pub modpack: Option<String>,
    pub modpack_url: Option<String>,
    pub world_name: Option<String>,
    pub embed_color: Option<String>,
    pub container: Option<String>,
    #[serde(default)]
    pub description: String,
    pub is_enabled: bool,
    pub is_global: bool,
    /// Full file URL built by the repository. PocketBase stores only the
    /// filename, so the repository expands it to
    /// `{base}/api/files/servers/{id}/{filename}`.
    pub image: Option<String>,
}

/// A globally-broadcastable server: a `servers` record that is enabled and
/// global and has a linked `active_servers` entry (RCON creds). Used for
/// cross-server broadcasts.
#[derive(Debug, Clone, Default)]
pub struct ActiveGlobalServer {
    /// `servers` record id (the universal key; RCON is resolved from it).
    pub server_id: String,
    pub name: String,
    pub platform_name: Option<String>,
    pub version: String,
    pub embed_color: Option<String>,
    pub container: Option<String>,
    pub r#type: Option<String>,
}

/// RCON connection parameters from an `active_servers` record.
#[derive(Debug)]
pub struct RconParams {
    pub host: String,
    pub port: String,
    pub password: String,
}

/// A player connection event (PocketBase `player_connections_logs`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerConnectionLog {
    /// Relation id -> `servers`.
    pub server: String,
    /// Relation id -> `players`.
    pub player: String,
    /// RFC3339 UTC timestamp.
    pub logged_at: String,
}

/// Player statistics (PocketBase `players_stats`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PlayerStats {
    pub id: String,
    /// Relation id -> `servers`.
    pub server: String,
    pub account_id: String,
    pub playtime: i64,
    pub deaths: i32,
    pub mob_kills: i32,
    pub player_kills: i32,
    pub blocks_mined: i32,
    pub blocks_placed: i32,
    pub total_distance: i32,
    pub distance_walked: i32,
    pub distance_elytra: i32,
    /// Misspelled in the PocketBase schema (`distance_fligth`); kept as-is so
    /// serde matches the real field name.
    pub distance_fligth: i32,
    pub mobs_killed: Option<serde_json::Value>,
    pub items_crafted: Option<serde_json::Value>,
    pub items_broken: Option<serde_json::Value>,
    pub achievements: Option<serde_json::Value>,
}

/// Palworld player statistics (PocketBase `palworld_stats`), keyed on
/// `(server, player_id)`. `None` values are stored as `null`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PalworldPlayerStats {
    /// Relation id -> `players`. Saves don't contain the platform id, so it is
    /// unknown until the player is seen online; never sent when `None` so an
    /// existing link is not cleared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub player: Option<String>,
    /// Relation id -> `servers`.
    pub server: String,
    /// Palworld `PlayerUid` (32 uppercase hex chars).
    pub player_id: String,
    pub playername: Option<String>,
    pub guild_name: Option<String>,
    pub level: Option<u8>,
    pub nb_catch_pal: Option<u64>,
    pub unlocked_technologies: Option<u32>,
    pub completed_quests: Option<u32>,
    pub species_captured: Option<i32>,
    pub tower_boss_defeated: Option<u32>,
    pub pal_butcher_total: Option<u64>,
    /// Normal + fixed dungeons.
    pub dungeon_clear: Option<i32>,
    pub oilrig_clear: Option<i32>,
    pub fishing_total: Option<u64>,
    pub craft_item_total: Option<u64>,
    pub fast_travel_unlocked: Option<u32>,
    /// Number field in PocketBase: 1 when the game is cleared, else 0.
    pub game_cleared: Option<u8>,
    pub pal_lucky: Option<u32>,
    /// JSON: party pals, in slot order.
    pub pal_team: Option<serde_json::Value>,
    /// JSON: `{ species: count }`.
    pub capture_by_species: Option<serde_json::Value>,
    /// JSON: `{ species: count }`.
    pub butcher_by_species: Option<serde_json::Value>,
    /// JSON: `{ boss: victories }`.
    pub tower_boss_defeats: Option<serde_json::Value>,
    /// JSON: `{ boss: victories }`.
    pub raid_boss_defeats: Option<serde_json::Value>,
    /// JSON: aggregates over the player's pals (total, lucky, alpha, max level…).
    pub pal_summary: Option<serde_json::Value>,
}

/// Where a Pokemon is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PokemonLocation {
    #[default]
    Party,
    Pc,
}

/// A Pokemon owned by a Cobblemon player (PocketBase `cobblemon_pokemon`), without its `server` and
/// `player` relations: those are added by the repository. One record per Pokemon.
///
/// Field names are the column names. Nothing is optional because PocketBase stores an absent text,
/// number or bool as `""`, `0` or `false`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CobblemonPokemon {
    /// Unique for a player, but not for a server: copied Pokemon keep the same UUID.
    pub pokemon_uuid: String,
    /// Namespaced id, e.g. `cobblemon:pikachu`.
    pub species: String,
    pub form: String,
    /// `MALE`, `FEMALE` or `GENDERLESS`.
    pub gender: String,
    pub nickname: String,
    pub level: i64,
    pub experience: i64,
    pub friendship: i64,
    pub location: PokemonLocation,
    /// PC box, from 1 as displayed in game. 0 for the party.
    pub r#box: u32,
    /// Empty when the box was never renamed.
    pub box_name: String,
    /// Slot in the party or in the box, from 1.
    pub slot: u32,
    pub nature: String,
    /// Nature given by a mint, which replaces the effects of `nature`.
    pub minted_nature: String,
    pub ability: String,
    pub ball: String,
    pub tera_type: String,
    pub held_item: String,
    /// UUID of the first owner (or a name for a non-player trainer).
    pub original_trainer: String,
    pub is_shiny: bool,
    pub is_alpha: bool,
    /// JSON: `{ base: { stat: value }, hyper_trained: { stat: value } }`.
    pub ivs: serde_json::Value,
    /// JSON: `{ stat: value }`.
    pub evs: serde_json::Value,
    /// JSON: `[{ name, raised_pp_stages }]`.
    pub moves: serde_json::Value,
    /// JSON: `[mark id]`.
    pub marks: serde_json::Value,
    pub active_mark: String,
}

/// Stats of a Cobblemon player on a server (PocketBase `cobblemon_stats`), without its `server` and
/// `player` relations: those are added by the repository.
///
/// Each part comes from a different file. The fields of a `None` part are not serialized, so an
/// unreadable file never resets what is already saved.
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct CobblemonTrainerStats {
    #[serde(flatten)]
    pub trainer: Option<CobblemonTrainerData>,
    #[serde(flatten)]
    pub pokedex: Option<CobblemonPokedex>,
    /// JSON: `{ counter: value }`, the `cobblemon:*` Minecraft stats. They only exist since
    /// Cobblemon 1.7, so they can be lower than the totals of `trainer`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counters: Option<serde_json::Value>,
}

/// Totals since the player's first connection.
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct CobblemonTrainerData {
    pub captures: i64,
    pub shiny_captures: i64,
    /// Since Cobblemon 1.8.
    pub alpha_captures: i64,
    pub evolutions: i64,
    pub trades: i64,
    pub eggs_hatched: i64,
    /// Since Cobblemon 1.8.
    pub tms_learned: i64,
    pub battles_won: i64,
    pub battles_won_pvp: i64,
    pub battles_won_wild: i64,
    pub battles_won_npc: i64,
    /// JSON: `{ type: count }`.
    pub captures_by_type: serde_json::Value,
    /// JSON: `{ species: count }`.
    pub defeated_by_species: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct CobblemonPokedex {
    /// Number of species seen, caught ones included.
    pub pokedex_seen: i64,
    pub pokedex_caught: i64,
    /// JSON: `{ species: { status, shiny_seen, forms: { form: status }, highest_level? } }`, where
    /// `status` is `seen` or `caught`.
    pub pokedex: serde_json::Value,
}

/// A player account (PocketBase `players` collection).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Player {
    pub id: String,
    pub account_id: String,
    pub playername: String,
    /// Relation id -> `discord_users`; empty/absent when not linked.
    pub discord_user: Option<String>,
    /// Relation id -> `platforms`. Required (Nonempty) — every player must
    /// have a platform.
    pub platform: String,
    /// Public profile infos, only filled for Steam players.
    pub avatar_url: Option<String>,
    pub profile_url: Option<String>,
    /// RFC3339 UTC timestamps.
    pub first_connected_at: Option<String>,
    pub last_connected_at: Option<String>,
}

/// A Discord-account linking code (PocketBase `linking_codes` collection).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LinkingCode {
    pub id: String,
    /// Relation id -> `players`.
    pub player: String,
    pub linking_code: String,
    /// RFC3339 UTC timestamps.
    pub created_at: Option<String>,
    pub expires_at: Option<String>,
    pub used_at: Option<String>,
}
