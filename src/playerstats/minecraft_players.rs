use chrono::{DateTime, Local, NaiveTime, TimeZone, Utc};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use colored::Colorize;
use log::{debug, error, info, trace, warn};
use crate::helper;

/// Récupère les stats des joueurs Minecraft depuis le stockage local
/// # Parameters
/// - `server_id`: l'id du serveur (correspond au nom du dossier dans /stats/)
///
pub async fn fetch_mc_player_stats(
    server_id: &str,
) -> anyhow::Result<HashMap<String, Value>> {
    let local_path = format!("/stats/{}/", server_id);

    if std::path::Path::new(&local_path).exists() {
        return fetch_local_json_files(&local_path).await;
    }

    anyhow::bail!("Aucun dossier local pour ce serveur (Path: {})", local_path)
}

async fn fetch_local_json_files(path: &str) -> anyhow::Result<HashMap<String, Value>> {
    let mut result = HashMap::new();
    let mut entries = tokio::fs::read_dir(path).await?;

    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();

        if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("json") {
            let contents = tokio::fs::read_to_string(&path).await?;
            if let Ok(json) = serde_json::from_str::<Value>(&contents) {
                if let Some(uuid) = path.file_stem().and_then(|s| s.to_str()) {
                    result.insert(uuid.to_string(), json);
                }
            }
        }
    }

    Ok(result)
}

pub async fn sync_mc_stats_to_db() -> anyhow::Result<()> {
    // Load configuration for DB pool before logging player connection
    let db = match helper::open_database::open_db_from_env() {
        Some(db) => db,
        None => {
            warn!("Could not load DB configuration to resolve active server");
            return Ok(());
        }
    };

    // Get all Minecraft servers
    let minecraft_servers = db.get_all_server_by_game("minecraft".into())?;
    if minecraft_servers.is_empty() {
        warn!("No server could be found");
        return Ok(());
    }

    info!(
        "{} {} {}",
        "Starting periodic playerstats fetch for".blue().bold(),
        "Minecraft".green().bold(),
        "players :".blue().bold()
    );

    for server in minecraft_servers {
        info!("{} {} (ID: {})","Stating playerstats fetch for:".to_string().blue(), server.name.green().bold(), server.id );

        // Fetch Minecraft stats ONLY from local storage
        let stats_map: HashMap<String, Value> = match fetch_mc_player_stats(&server.id).await {
            Ok(map) => map,
            Err(_) => {
                info!("{} pour le serveur {}", "Aucun dossier local".yellow(), server.name.yellow().bold());
                continue;
            }
        };

        process_and_save_stats(&db, &server, stats_map).await?;
    }

    Ok(())
}

async fn process_and_save_stats(db: &crate::db::repository_default::Database, server: &crate::db::models::Server, stats_map: HashMap<String, Value>) -> anyhow::Result<()> {
    trace!("Stats Map : {:?}", stats_map);

    let mut saved_count = 0; // Count number of playerstats saved
    let total_players = stats_map.len();

    // Daily stats: what each player did since the last fetch is added to the current day (local time)
    let day_start = day_start_utc(Local::now());
    let save_daily = match db.check_daily_playerstats() {
        Ok(()) => true,
        Err(e) => {
            warn!("players_stats_daily can't be read, daily stats are skipped : {}", e);
            false
        }
    };

    // Filter and get specific values from the stats. Fallback to 0 if none found
    for (uuid, json) in stats_map {
        // Validate and format UUID
        let formatted_uuid = match helper::minecraft_account_formatter::check_and_format_minecraft_uuid(&uuid) {
            Ok(formatted_uuid) => formatted_uuid,
            Err(e) => {
                warn!(
            "Invalid minecraft UUID : {} ; error: {}",
            uuid.yellow().bold(),
            e
        );
                continue;
            }
        };

        // We add the player in case they're not in the database already
        match db.add_player_if_not_exist("minecraft", formatted_uuid.clone()) {
            Ok(player_id) => {
                debug!("Minecraft player with uuid : {} is in the database with id : {}", formatted_uuid.green().bold(), player_id.to_string().green().bold());
            }
            Err(e) => {
                warn!("Could not check or add minecraft player with uuid : {} ; error: {}", formatted_uuid.yellow().bold(), e);
                continue;
            }
        }

        // Now the stats
        let (
            tmps_jeux,
            nb_mort,
            nb_kills,
            nb_playerkill,
            nb_blocs_detr,
            nb_blocs_pose,
            dist_total,
            dist_pieds,
            dist_elytres,
            dist_vol,
            mob_killed,
            item_crafted,
            item_broken,
            achievement
        ) = extract_player_stats(&json);

        // Stats saved per day. Same names in `players_stats` and `players_stats_daily`
        let current = json!({
            "playtime": tmps_jeux,
            "deaths": nb_mort,
            "mob_kills": nb_kills,
            "player_kills": nb_playerkill,
            "blocks_mined": nb_blocs_detr,
            "blocks_placed": nb_blocs_pose,
            "total_distance": dist_total,
            "distance_walked": dist_pieds,
            "distance_elytra": dist_elytres,
            "distance_fligth": dist_vol, // Misspelled in the PocketBase schema
            "mobs_killed": mob_killed,
            "items_crafted": item_crafted,
            "items_broken": item_broken,
        });

        match db.add_or_update_playerstats(
            &server.id,
            &formatted_uuid,
            tmps_jeux,
            nb_mort,
            nb_kills,
            nb_playerkill,
            mob_killed,
            nb_blocs_detr,
            nb_blocs_pose,
            dist_total,
            dist_pieds,
            dist_elytres,
            dist_vol,
            item_crafted,
            item_broken,
            achievement,
        ) {
            Ok(previous) => {
                saved_count += 1; // Increment if save is successful
                info!("Minecraft playerstats added for player : {}", formatted_uuid.green().bold());

                // Without previous stats, there is nothing to compare to: these ones are the starting point
                let gained = previous.map(|p| stats_gained(&p, &current)).unwrap_or_default();
                if save_daily && gained.values().any(|amount| *amount != json!(0) && *amount != json!({})) {
                    if let Err(e) = db.add_to_daily_playerstats(&server.id, &formatted_uuid, &day_start, &gained) {
                        warn!("Failed to save daily stats for uuid {} : {}", formatted_uuid.yellow().bold(), e);
                    }
                }
            }
            Err(e) => {
                warn!("Failed to add/update player stats for uuid {} : {}", formatted_uuid.yellow().bold(), e);
            }
        }
    }

    // Send validation webhook
    let embed_color = if saved_count == 0 && total_players == 0 {
        "90c480".to_string() // Light green
    } else if saved_count == total_players {
        "126020".to_string() // Green
    } else {
        "601010".to_string() // Red
    };

    // Supertext
    let embed_supertext: String = format!("Enregistrement de {} joueurs sur {}", saved_count, total_players);

    if let Err(e) = helper::webhook_discord::send_discord_embed(
        "otternel",
        "",
        &format!("Playerstats fetch for {}", server.name),
        "",
        &embed_supertext,
        embed_color.into(),
        &*server.image.as_deref().unwrap_or(""),
        "",
        "",
        &format!("{}", server.name),
        Some(chrono::Utc::now().to_rfc3339())
    ) {
        error!("{e}");
    }

    Ok(())
}

/// Start of the day of `now` in its own timezone, as a UTC date in PocketBase's format.
fn day_start_utc<Tz: TimeZone>(now: DateTime<Tz>) -> String {
    now.with_time(NaiveTime::MIN)
        .earliest()
        .unwrap_or(now) // Midnight skipped by a clock change
        .with_timezone(&Utc)
        .format("%Y-%m-%d %H:%M:%S%.3fZ")
        .to_string()
}

/// What a player did between two fetches, for each field of `current`.
///
/// The playtime can only go down if the world was reset: the current stats then
/// restarted from 0, so they are taken as they are.
fn stats_gained(previous: &Value, current: &Value) -> Map<String, Value> {
    let playtime = |stats: &Value| stats.get("playtime").and_then(|v| v.as_i64()).unwrap_or(0);
    let world_reset = playtime(current) < playtime(previous);

    current
        .as_object()
        .into_iter()
        .flatten()
        .map(|(field, now)| {
            let before = if world_reset { None } else { previous.get(field) };
            (field.clone(), stat_gained(before.unwrap_or(&Value::Null), now))
        })
        .collect()
}

/// Difference between two counters, or between two `{ id: count }` objects id by
/// id. Ids that did not change are left out.
fn stat_gained(before: &Value, now: &Value) -> Value {
    let gained = |before: &Value, now: &Value| (now.as_i64().unwrap_or(0) - before.as_i64().unwrap_or(0)).max(0);

    match now {
        Value::Number(_) => json!(gained(before, now)),
        // `null` when the player never did it
        _ => now
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, count)| (id.clone(), gained(before.get(id).unwrap_or(&Value::Null), count)))
            .filter(|(_, count)| *count > 0)
            .map(|(id, count)| (id, json!(count)))
            .collect::<Map<String, Value>>()
            .into(),
    }
}

fn extract_player_stats(json: &Value) -> (
    i64, i32, i32, i32, i32, i32, i32, i32, i32, i32,
    Option<Value>, Option<Value>, Option<Value>, Option<Value>
) {
    let stats = json.get("stats").unwrap_or(&Value::Null);

    let mob_killed = stats.get("minecraft:killed").cloned();
    let item_crafted = stats.get("minecraft:crafted").cloned();
    let item_broken = stats.get("minecraft:broken").cloned();
    let achievement = stats.get("minecraft:achievements").cloned();

    let custom = stats.get("minecraft:custom").unwrap_or(&Value::Null);

    let tmps_jeux = [
        "minecraft:play_one_minute",
        "minecraft:play_time"
    ].iter()
        .map(|k| custom.get(*k).and_then(|v| v.as_i64()).unwrap_or(0))
        .sum::<i64>() as i32;

    let nb_mort = custom
        .get("minecraft:deaths")
        .and_then(|v| v.as_i64()).unwrap_or(0) as i32;

    let nb_kills = custom
        .get("minecraft:mob_kills")
        .and_then(|v| v.as_i64()).unwrap_or(0) as i32;

    let nb_playerkill = custom
        .get("minecraft:player_kills")
        .and_then(|v| v.as_i64()).unwrap_or(0) as i32;

    let nb_blocs_detr = stats.get("minecraft:mined")
        .map(|custom| sum_stats_by_prefix(custom, "minecraft:"))
        .unwrap_or(0);

    let nb_blocs_pose = stats.get("minecraft:used")
        .map(|custom| sum_stats_by_prefix(custom, "minecraft:"))
        .unwrap_or(0);

    let dist_total = [
        "minecraft:climb_one_cm",
        "minecraft:crouch_one_cm",
        "minecraft:fall_one_cm",
        "minecraft:fly_one_cm",
        "minecraft:sprint_one_cm",
        "minecraft:swim_one_cm",
        "minecraft:walk_one_cm",
        "minecraft:walk_on_water_one_cm",
        "minecraft:walk_under_water_one_cm",
        "minecraft:boat_one_cm",
        "minecraft:aviate_one_cm",
        "minecraft:happy_ghast_one_cm",
        "minecraft:horse_one_cm",
        "minecraft:minecart_one_cm",
        "minecraft:pig_one_cm",
        "minecraft:strider_one_cm"
    ].iter()
        .map(|k| custom.get(*k).and_then(|v| v.as_i64()).unwrap_or(0))
        .sum::<i64>() as i32;

    let dist_pieds = [
        "minecraft:crouch_one_cm",
        "minecraft:sprint_one_cm",
        "minecraft:walk_one_cm",
        "minecraft:walk_on_water_one_cm",
        "minecraft:walk_under_water_one_cm"
    ].iter()
        .map(|k| custom.get(*k).and_then(|v| v.as_i64()).unwrap_or(0))
        .sum::<i64>() as i32;

    let dist_elytres = custom
        .get("minecraft:aviate_one_cm")
        .and_then(|v| v.as_i64()).unwrap_or(0) as i32;

    let dist_vol = custom
        .get("minecraft:fly_one_cm")
        .and_then(|v| v.as_i64()).unwrap_or(0) as i32;

    (
        tmps_jeux as i64,
        nb_mort,
        nb_kills,
        nb_playerkill,
        nb_blocs_detr,
        nb_blocs_pose,
        dist_total,
        dist_pieds,
        dist_elytres,
        dist_vol,
        mob_killed,
        item_crafted,
        item_broken,
        achievement
    )
}

fn sum_stats_by_prefix(stats_obj: &Value, prefix: &str) -> i32 {
    if let Some(map) = stats_obj.as_object() {
        map.iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(_, v)| {
                match v {
                    Value::Number(num) => num.as_i64().unwrap_or(0),
                    _ => 0
                }
            })
            .sum::<i64>() as i32
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gains_are_the_difference_with_the_previous_fetch() {
        let previous = json!({ "id": "abc", "playtime": 72000, "blocks_mined": 1000, "deaths": 3 });
        let current = json!({ "playtime": 108000, "blocks_mined": 1250, "deaths": 3 });

        assert_eq!(
            Value::Object(stats_gained(&previous, &current)),
            json!({ "playtime": 36000, "blocks_mined": 250, "deaths": 0 })
        );
    }

    #[test]
    fn details_are_compared_id_by_id() {
        let previous = json!({
            "mobs_killed": { "minecraft:zombie": 10, "minecraft:cow": 4 },
            "items_crafted": null,
        });
        let current = json!({
            "mobs_killed": { "minecraft:zombie": 13, "minecraft:cow": 4, "minecraft:pig": 2 },
            "items_crafted": { "minecraft:torch": 8 },
            "items_broken": null,
        });

        assert_eq!(
            Value::Object(stats_gained(&previous, &current)),
            json!({
                "mobs_killed": { "minecraft:zombie": 3, "minecraft:pig": 2 },
                "items_crafted": { "minecraft:torch": 8 },
                "items_broken": {},
            })
        );
    }

    #[test]
    fn day_starts_at_local_midnight() {
        let start = |now: &str| day_start_utc(DateTime::parse_from_rfc3339(now).unwrap());

        // Just after midnight in France, it is still the day before in UTC
        assert_eq!(start("2026-12-30T00:30:00+01:00"), "2026-12-29 23:00:00.000Z");
        assert_eq!(start("2026-12-30T23:59:59+01:00"), "2026-12-29 23:00:00.000Z");
        assert_eq!(start("2026-07-14T12:00:00+02:00"), "2026-07-13 22:00:00.000Z");
    }

    #[test]
    fn nothing_is_gained_without_playing() {
        let stats = json!({ "playtime": 72000, "mobs_killed": { "minecraft:cow": 4 } });
        assert_eq!(
            Value::Object(stats_gained(&stats, &stats)),
            json!({ "playtime": 0, "mobs_killed": {} })
        );
    }

    #[test]
    fn world_reset_takes_the_current_stats() {
        let previous = json!({ "playtime": 72000, "deaths": 3, "mobs_killed": { "minecraft:cow": 4 } });
        let current = json!({ "playtime": 1200, "deaths": 5, "mobs_killed": { "minecraft:cow": 6 } });
        assert_eq!(Value::Object(stats_gained(&previous, &current)), current);
    }
}
