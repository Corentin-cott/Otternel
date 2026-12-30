use colored::Colorize;
use log::{debug, info, warn};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::db::models::{PalworldPlayerStats, PlayerConnectionLog};
use crate::helper;

use super::repository_default::{Database, DbError};

impl Database {
    // ===========================
    // platforms (helper)
    // ===========================

    /// Resolves a `platforms` record id by its `name`, case-insensitively
    /// (e.g. "minecraft" matches a record named "Minecraft").
    fn get_platform_id_by_name(&self, name: &str) -> Result<Option<String>, DbError> {
        let items = self.list_records("platforms", &[("perPage", "200")])?;
        Ok(items.into_iter().find_map(|v| {
            let record_name = v.get("name").and_then(|x| x.as_str())?;
            if record_name.eq_ignore_ascii_case(name) {
                v.get("id").and_then(|x| x.as_str()).map(String::from)
            } else {
                None
            }
        }))
    }

    // ===========================
    // players
    // ===========================

    /// Returns `true` if the player's `discord_user` relation is set.
    ///
    /// A missing player (or an empty relation) counts as not linked.
    pub fn is_account_linked_to_user(&self, player_id: &str) -> Result<bool, DbError> {
        match self.get_record("players", player_id) {
            Ok(v) => {
                let linked = v
                    .get("discord_user")
                    .and_then(|x| x.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                Ok(linked)
            }
            Err(DbError::NotFound) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Updates a player's `last_connected_at` to the current UTC time.
    pub fn update_last_connection(&self, player_id: &str) -> Result<(), DbError> {
        let body = json!({ "last_connected_at": chrono::Utc::now().to_rfc3339() });
        self.update_record("players", player_id, &body)?;
        Ok(())
    }

    /// Finds a Minecraft player by `playername`. If the name is unknown, its
    /// UUID is resolved via the Mojang API: a player already registered with
    /// that UUID has been renamed, so their `playername` is updated; otherwise
    /// the player is created. Returns the player record id.
    pub fn add_and_get_minecraft_player_id(
        &self,
        username: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let platform_id = self
            .get_platform_id_by_name("minecraft")?
            .ok_or("No 'minecraft' platform found in PocketBase")?;

        // Names are only unique within a platform (a Steam player can share it)
        let filter = format!("platform='{}' && playername='{}'", platform_id, username);
        if let Some(p) = self.find_first("players", &filter)? {
            if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
                return Ok(id.to_string());
            }
        }

        #[derive(Deserialize)]
        struct MojangResponse {
            id: String,
            name: String,
        }

        let url = format!("https://api.mojang.com/users/profiles/minecraft/{}", username);
        let resp: MojangResponse = ureq::get(&url).call()?.into_json()?;

        let account_id =
            match helper::minecraft_account_formatter::check_and_format_minecraft_uuid(&resp.id) {
                Ok(formatted_uuid) => formatted_uuid,
                Err(e) => {
                    warn!(
                        "Invalid minecraft UUID : {} ; error: {}",
                        &resp.id.yellow().bold(),
                        e
                    );
                    return Err(Box::new(e));
                }
            };

        // Same account under a new name: rename the player instead of duplicating it
        let filter = format!("platform='{}' && account_id='{}'", platform_id, account_id);
        if let Some(p) = self.find_first("players", &filter)? {
            if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
                self.update_record("players", id, &json!({ "playername": resp.name }))?;
                info!(
                    "Minecraft player {} renamed to {}",
                    p.get("playername").and_then(|v| v.as_str()).unwrap_or_default().yellow().bold(),
                    resp.name.green().bold()
                );
                return Ok(id.to_string());
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let body = json!({
            "platform": platform_id,
            "account_id": account_id,
            "playername": resp.name,
            "first_connected_at": now,
            "last_connected_at": now,
        });
        let created = self.create_record("players", &body)?;
        let id = created
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or("created player record is missing an id")?;
        Ok(id.to_string())
    }

    /// Finds a player by `(platform, account_id)`, creating it (via the
    /// Minetools API to resolve the username) if it does not exist. Returns the
    /// player record id.
    pub fn add_player_if_not_exist(
        &self,
        game: &str,
        player_uuid: String,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let platform_id = self
            .get_platform_id_by_name(game)?
            .ok_or_else(|| format!("No '{}' platform found in PocketBase", game))?;

        let filter = format!("platform='{}' && account_id='{}'", platform_id, player_uuid);
        if let Some(p) = self.find_first("players", &filter)? {
            if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
                return Ok(id.to_string());
            }
        }

        #[derive(Deserialize)]
        struct MojangResponse {
            id: String,
            name: String,
        }

        let url = format!("https://api.minetools.eu/uuid/{}", player_uuid);
        let resp: MojangResponse = match ureq::get(&url).call() {
            Ok(r) => match r.into_json() {
                Ok(json) => json,
                Err(_) => MojangResponse {
                    id: player_uuid.clone(),
                    name: "JoueurBedrock".into(),
                },
            },
            Err(ureq::Error::Status(code, _response)) => {
                // Probably a Bedrock or cracked player.
                if code == 204 || code == 404 {
                    MojangResponse {
                        id: player_uuid.clone(),
                        name: "JoueurBedrock".into(),
                    }
                } else {
                    return Err(Box::new(ureq::Error::Status(code, _response)));
                }
            }
            Err(e) => return Err(Box::new(e)),
        };

        let now = chrono::Utc::now().to_rfc3339();
        let body = json!({
            "platform": platform_id,
            // Not `resp.id`: Minetools returns it without dashes, so the lookup
            // above would never match it again
            "account_id": player_uuid,
            "playername": resp.name,
            "first_connected_at": now,
            "last_connected_at": now,
        });
        let created = self.create_record("players", &body)?;
        let id = created
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or("created player record is missing an id")?;

        debug!(
            "Added new player to database : {} with uuid : {}",
            resp.id.green().bold(),
            player_uuid.green().bold()
        );
        Ok(id.to_string())
    }

    /// Finds a Palworld player by `(platform, account_id)`, creating it if it
    /// does not exist. `platform_account` is the Palworld platform id
    /// (`steam_7656…`, `xbox_…`): the prefix selects the `platforms` record
    /// (`steam`, `xbox`) and the rest is stored as `account_id`. Returns the
    /// player record id.
    pub fn add_palworld_player_if_not_exist(
        &self,
        platform_account: &str,
        playername: &str,
    ) -> Result<String, Box<dyn std::error::Error>> {
        let (platform, account_id) = platform_account
            .split_once('_')
            // A malformed id (e.g. a badly parsed log line) must never create a player
            .filter(|(platform, id)| {
                !platform.is_empty() && !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())
            })
            .ok_or_else(|| format!("Invalid palworld platform id '{}'", platform_account))?;

        let platform_id = self
            .get_platform_id_by_name(platform)?
            .ok_or_else(|| format!("No '{}' platform found in PocketBase", platform))?;

        // Public profile infos, refreshed on every call (avatar and profile can change)
        let steam_profile = if platform.eq_ignore_ascii_case("steam") {
            helper::steam_api::fetch_steam_profile(account_id)
        } else {
            None
        };

        let filter = format!("platform='{}' && account_id='{}'", platform_id, account_id);
        if let Some(p) = self.find_first("players", &filter)? {
            if let Some(id) = p.get("id").and_then(|v| v.as_str()) {
                if let Some(profile) = &steam_profile {
                    let body = json!({
                        "avatar_url": profile.avatar_url,
                        "profile_url": profile.profile_url,
                    });
                    if let Err(e) = self.update_record("players", id, &body) {
                        warn!("Failed to update steam profile of player {}: {:?}", playername.yellow().bold(), e);
                    }
                }
                return Ok(id.to_string());
            }
        }

        let now = chrono::Utc::now().to_rfc3339();
        let body = json!({
            "platform": platform_id,
            "account_id": account_id,
            "playername": playername,
            "avatar_url": steam_profile.as_ref().map(|p| p.avatar_url.as_str()),
            "profile_url": steam_profile.as_ref().map(|p| p.profile_url.as_str()),
            "first_connected_at": now,
            "last_connected_at": now,
        });
        let created = self.create_record("players", &body)?;
        let id = created
            .get("id")
            .and_then(|v| v.as_str())
            .ok_or("created player record is missing an id")?;

        debug!(
            "Added new {} player to database : {} with account id : {}",
            platform,
            playername.green().bold(),
            account_id.green().bold()
        );
        Ok(id.to_string())
    }

    // ===========================
    // player_connections_logs
    // ===========================

    /// Inserts a new player connection event.
    pub fn insert_player_connection_log(
        &self,
        log: &PlayerConnectionLog,
    ) -> Result<(), DbError> {
        let body = json!({
            "server": log.server,
            "player": log.player,
            "logged_at": log.logged_at,
        });
        self.create_record("player_connections_logs", &body)?;
        Ok(())
    }

    // ===========================
    // players_stats
    // ===========================

    /// Inserts or updates a player's stats for a server, keyed on
    /// `(server, account_id)`. Returns the record as it was before the update,
    /// or `None` if the player had no stats yet.
    #[allow(clippy::too_many_arguments)]
    pub fn add_or_update_playerstats(
        &self,
        server_id: &str,
        account_id: &str,
        playtime: i64,
        deaths: i32,
        mob_kills: i32,
        player_kills: i32,
        mobs_killed: Option<Value>,
        blocks_mined: i32,
        blocks_placed: i32,
        total_distance: i32,
        distance_walked: i32,
        distance_elytra: i32,
        distance_fligth: i32,
        items_crafted: Option<Value>,
        items_broken: Option<Value>,
        achievements: Option<Value>,
    ) -> Result<Option<Value>, DbError> {
        let body = json!({
            "server": server_id,
            "account_id": account_id,
            "playtime": playtime,
            "deaths": deaths,
            "mob_kills": mob_kills,
            "player_kills": player_kills,
            "mobs_killed": mobs_killed,
            "blocks_mined": blocks_mined,
            "blocks_placed": blocks_placed,
            "total_distance": total_distance,
            "distance_walked": distance_walked,
            "distance_elytra": distance_elytra,
            "distance_fligth": distance_fligth,
            "items_crafted": items_crafted,
            "items_broken": items_broken,
            "achievements": achievements,
        });

        let filter = format!("server='{}' && account_id='{}'", server_id, account_id);
        let previous = self.find_first("players_stats", &filter)?;
        match &previous {
            Some(existing) => {
                let id = existing.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                self.update_record("players_stats", id, &body)?;
            }
            None => {
                self.create_record("players_stats", &body)?;
            }
        }
        Ok(previous)
    }

    // ===========================
    // players_stats_daily
    // ===========================

    /// Checks that the `players_stats_daily` collection can be read and has a
    /// `created` field (PocketBase rejects a filter on an unknown field).
    pub fn check_daily_playerstats(&self) -> Result<(), DbError> {
        self.list_records("players_stats_daily", &[("filter", "created!=''"), ("perPage", "1")])?;
        Ok(())
    }

    /// Adds `gained` to a player's stats of the current day: their record
    /// created since `day_start` (UTC, in PocketBase's date format), or a new
    /// one. Each field is a counter or a `{ id: count }` object.
    pub fn add_to_daily_playerstats(
        &self,
        server_id: &str,
        account_id: &str,
        day_start: &str,
        gained: &Map<String, Value>,
    ) -> Result<(), DbError> {
        let filter = format!(
            "server='{}' && account_id='{}' && created>='{}'",
            server_id, account_id, day_start
        );
        let existing = self.find_first("players_stats_daily", &filter)?;

        let mut body = json!({
            "server": server_id,
            "account_id": account_id,
        });
        for (field, amount) in gained {
            let already = existing.as_ref().and_then(|e| e.get(field)).unwrap_or(&Value::Null);
            body[field] = add_stats(already, amount);
        }

        let saved = match existing.as_ref().and_then(|e| e.get("id")).and_then(|v| v.as_str()) {
            Some(id) => self.update_record("players_stats_daily", id, &body)?,
            None => self.create_record("players_stats_daily", &body)?,
        };

        // PocketBase silently ignores the fields a collection does not have
        for field in gained.keys() {
            if saved.get(field).is_none() {
                warn!("Field '{}' is missing in players_stats_daily: it was not saved", field.yellow().bold());
            }
        }
        Ok(())
    }

    // ===========================
    // palworld_stats
    // ===========================

    /// Inserts or updates a Palworld player's stats for a server, keyed on
    /// `(server, player_id)`.
    pub fn add_or_update_palworld_stats(&self, stats: &PalworldPlayerStats) -> Result<(), DbError> {
        let body = serde_json::to_value(stats).unwrap_or(Value::Null);

        let filter = format!("server='{}' && player_id='{}'", stats.server, stats.player_id);
        match self.find_first("palworld_stats", &filter)? {
            Some(existing) => {
                let id = existing.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                self.update_record("palworld_stats", id, &body)?;
            }
            None => {
                self.create_record("palworld_stats", &body)?;
            }
        }
        Ok(())
    }

    /// Links a Palworld character (`PlayerUid`) to a `players` record on a
    /// server. Creates a minimal `palworld_stats` row if none exists yet; the
    /// next save sync fills in the stats.
    pub fn link_palworld_player(
        &self,
        server_id: &str,
        player_uid: &str,
        player_id: &str,
        playername: &str,
    ) -> Result<(), DbError> {
        let filter = format!("server='{}' && player_id='{}'", server_id, player_uid);
        match self.find_first("palworld_stats", &filter)? {
            Some(existing) => {
                let id = existing.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                self.update_record("palworld_stats", id, &json!({ "player": player_id }))?;
            }
            None => {
                let body = json!({
                    "server": server_id,
                    "player_id": player_uid,
                    "player": player_id,
                    "playername": playername,
                });
                self.create_record("palworld_stats", &body)?;
            }
        }
        Ok(())
    }

    /// Links a Palworld character to a `players` record on a server, matched
    /// on its `playername`. Fallback for log lines without the `Player id`:
    /// the character must already be in `palworld_stats` (from a save sync).
    /// Only unlinked rows are updated.
    ///
    /// Returns `true` if a character was linked.
    pub fn link_palworld_player_by_name(
        &self,
        server_id: &str,
        playername: &str,
        player_id: &str,
    ) -> Result<bool, DbError> {
        let filter = format!(
            "server='{}' && playername='{}' && player=''",
            server_id,
            playername.replace('\'', "\\'")
        );
        match self.find_first("palworld_stats", &filter)? {
            Some(existing) => {
                let id = existing.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                self.update_record("palworld_stats", id, &json!({ "player": player_id }))?;
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

/// Adds two stats: counters, or `{ id: count }` objects id by id.
fn add_stats(already: &Value, gained: &Value) -> Value {
    match gained {
        Value::Object(gained) => {
            let mut total = already.as_object().cloned().unwrap_or_default();
            for (id, count) in gained {
                let sum = add_stats(total.get(id).unwrap_or(&Value::Null), count);
                total.insert(id.clone(), sum);
            }
            Value::Object(total)
        }
        _ => json!(already.as_i64().unwrap_or(0) + gained.as_i64().unwrap_or(0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_counters_and_details() {
        assert_eq!(add_stats(&json!(5), &json!(3)), json!(8));
        assert_eq!(add_stats(&Value::Null, &json!(3)), json!(3));
        assert_eq!(
            add_stats(&json!({ "zombie": 2, "cow": 1 }), &json!({ "zombie": 3, "pig": 4 })),
            json!({ "zombie": 5, "cow": 1, "pig": 4 })
        );
        assert_eq!(add_stats(&Value::Null, &json!({ "pig": 4 })), json!({ "pig": 4 }));
        assert_eq!(add_stats(&json!({ "cow": 1 }), &json!({})), json!({ "cow": 1 }));
    }
}
