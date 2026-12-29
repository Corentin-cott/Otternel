use crate::db::models::{CobblemonPokedex, CobblemonPokemon, CobblemonTrainerData, CobblemonTrainerStats, Server};
use crate::db::repository_default::Database;
use crate::helper;
use crate::playerstats::cobblemon_save::{CobblemonWorld, read_world};
use crate::playerstats::cobblemon_trainer::read_trainers;
use anyhow::{Context, bail};
use colored::Colorize;
use log::{debug, error, info, warn};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Columns without which a Pokemon could not be found again at the next sync, or would be useless
const POKEMON_REQUIRED_FIELDS: &[&str] = &["server", "player", "pokemon_uuid", "species", "level", "location", "box", "slot"];
const STATS_REQUIRED_FIELDS: &[&str] = &["server", "player"];

/// Changes to apply to the `cobblemon_pokemon` records of a server
#[derive(Debug, Default, PartialEq)]
struct SyncPlan {
    create: Vec<Value>,
    /// Record id, changed fields only
    update: Vec<(String, Value)>,
    /// Record ids
    delete: Vec<String>,
}

#[derive(Debug, Default)]
struct SyncReport {
    pokemons: usize,
    trainers: usize,
    created: usize,
    updated: usize,
    deleted: usize,
    failed: usize,
    /// Pokemon not saved because their owner has another one with the same UUID
    duplicates: usize,
    /// `false` if some data could not be read: nothing is deleted in that case
    complete: bool,
}

#[derive(Debug, Default)]
struct StatsReport {
    trainers: usize,
    created: usize,
    updated: usize,
    failed: usize,
    /// Files or folders that could not be read: the stats they contain are left unchanged
    unreadable: usize,
}

/// Enregistre les Pokémon (équipe et PC) et les stats des joueurs de chaque serveur Cobblemon.
///
/// Un serveur est synchronisé si les dossiers `pokemon`, `pokedex` et `cobblemonplayerdata` de son
/// monde sont montés dans `<COBBLEMON_FOLDER>/<server_id>/` (`/cobblemon` par défaut). Les compteurs
/// viennent de `/stats/<server_id>/`, comme pour les stats Minecraft. Bloquant.
pub fn sync_cobblemon_to_db() -> anyhow::Result<()> {
    let Some(db) = helper::open_database::open_db_from_env() else {
        bail!("Could not load DB configuration");
    };
    let root = PathBuf::from(std::env::var("COBBLEMON_FOLDER").unwrap_or_else(|_| "/cobblemon".into()));

    for server in db.get_all_server_by_game("minecraft".into())? {
        let folder = root.join(&server.id);
        if !folder.exists() {
            if is_cobblemon(&server) {
                warn!("No Cobblemon folder for server {} (path: {})", server.name.yellow().bold(), folder.display());
            }
            continue;
        }

        info!("{} {} (ID: {})", "Starting Cobblemon sync for:".blue(), server.name.green().bold(), server.id);
        let result = sync_server(&db, &server, &folder.join("pokemon"));
        match &result {
            Ok(report) => info!("Cobblemon sync of {}: {:?}", server.name.green().bold(), report),
            Err(e) => error!("Cobblemon sync of {} failed: {:#}", server.name.red().bold(), e),
        }

        // Independent from the Pokemon: one can fail without the other
        let stats_result = sync_stats(&db, &server, &folder, &Path::new("/stats").join(&server.id));
        match &stats_result {
            Ok(report) => info!("Cobblemon stats of {}: {:?}", server.name.green().bold(), report),
            Err(e) => error!("Cobblemon stats of {} failed: {:#}", server.name.red().bold(), e),
        }

        send_report(&server, &result, &stats_result);
    }

    Ok(())
}

fn is_cobblemon(server: &Server) -> bool {
    [Some(server.name.as_str()), server.modpack.as_deref(), server.r#type.as_deref()]
        .into_iter()
        .flatten()
        .any(|s| s.to_lowercase().contains("cobblemon"))
}

fn sync_server(db: &Database, server: &Server, pokemon_dir: &Path) -> anyhow::Result<SyncReport> {
    let fields = db.get_cobblemon_pokemon_fields().context("collection cobblemon_pokemon")?;
    check_fields("cobblemon_pokemon", POKEMON_REQUIRED_FIELDS, &CobblemonPokemon::default(), &fields)?;

    let world = read_world(pokemon_dir)?;
    for warning in &world.warnings {
        warn!("Cobblemon save of {}: {}", server.name.yellow().bold(), warning);
    }

    for duplicate in &world.duplicates {
        warn!("Cobblemon save of {}: same UUID twice, not saved: {}", server.name.yellow().bold(), duplicate);
    }

    let mut report = SyncReport {
        duplicates: world.duplicates.len(),
        // An empty world is more likely a wrong mount than every player leaving
        complete: world.warnings.is_empty() && world.files > 0,
        ..Default::default()
    };

    let rows = build_rows(db, server, &world, &fields, &mut report);
    let existing = db.get_cobblemon_pokemon(&server.id)?;
    let mut plan = plan_sync(&rows, &existing);

    if !report.complete && !plan.delete.is_empty() {
        warn!(
            "Incomplete Cobblemon data for {}: {} missing Pokemon are kept",
            server.name.yellow().bold(),
            plan.delete.len()
        );
        plan.delete.clear();
    }

    apply(db, &plan, &mut report);
    Ok(report)
}

/// Inserts or updates the stats of every player. Nothing is ever deleted.
fn sync_stats(db: &Database, server: &Server, cobblemon_dir: &Path, stats_dir: &Path) -> anyhow::Result<StatsReport> {
    let fields = db.get_cobblemon_stats_fields().context("collection cobblemon_stats")?;
    check_fields("cobblemon_stats", STATS_REQUIRED_FIELDS, &all_stats(), &fields)?;

    let trainers = read_trainers(cobblemon_dir, stats_dir);
    for warning in &trainers.warnings {
        warn!("Cobblemon stats of {}: {}", server.name.yellow().bold(), warning);
    }

    let mut report = StatsReport { unreadable: trainers.warnings.len(), ..Default::default() };
    let existing = db.get_cobblemon_stats(&server.id)?;

    for (player_uuid, stats) in &trainers.players {
        if *stats == CobblemonTrainerStats::default() {
            continue; // Nothing could be read
        }

        let player_id = match db.add_player_if_not_exist("minecraft", player_uuid.clone()) {
            Ok(id) => id,
            Err(e) => {
                warn!("Could not find or add minecraft player {}: {}", player_uuid.yellow().bold(), e);
                report.failed += 1;
                continue;
            }
        };
        let Some(row) = to_row(&server.id, &player_id, stats, &fields) else { continue };
        report.trainers += 1;

        let result = match existing.iter().find(|record| text(record, "player") == player_id) {
            Some(record) => {
                let changes = changed_fields(&row, record);
                if changes.is_empty() {
                    continue;
                }
                db.update_cobblemon_stats(text(record, "id"), &Value::Object(changes)).map(|_| report.updated += 1)
            }
            None => db.create_cobblemon_stats(&row).map(|_| report.created += 1),
        };
        if let Err(e) = result {
            warn!("Failed to save cobblemon stats of player {}: {}", player_uuid.yellow().bold(), e);
            report.failed += 1;
        }
    }

    Ok(report)
}

/// Stats with every part, to list all the fields.
fn all_stats() -> CobblemonTrainerStats {
    CobblemonTrainerStats {
        trainer: Some(CobblemonTrainerData::default()),
        pokedex: Some(CobblemonPokedex::default()),
        counters: Some(Value::Null),
    }
}

/// Checks that a collection has the required fields, and logs the fields of `model` it does not have.
fn check_fields(collection: &str, required: &[&str], model: &impl Serialize, fields: &HashSet<String>) -> anyhow::Result<()> {
    let missing: Vec<_> = required.iter().copied().filter(|f| !fields.contains(*f)).collect();
    if !missing.is_empty() {
        bail!("missing fields in {}: {}", collection, missing.join(", "));
    }

    if let Ok(Value::Object(all)) = serde_json::to_value(model) {
        let ignored: Vec<_> = all.keys().filter(|f| !fields.contains(*f)).cloned().collect();
        if !ignored.is_empty() {
            warn!("Fields not in {}, not saved: {}", collection, ignored.join(", "));
        }
    }
    Ok(())
}

/// Builds the wanted records. A player who cannot be found or created is skipped.
fn build_rows(db: &Database, server: &Server, world: &CobblemonWorld, fields: &HashSet<String>, report: &mut SyncReport) -> Vec<Value> {
    let mut rows = Vec::new();

    for (player_uuid, pokemons) in &world.players {
        let player_id = match db.add_player_if_not_exist("minecraft", player_uuid.clone()) {
            Ok(id) => id,
            Err(e) => {
                warn!("Could not find or add minecraft player {}: {}", player_uuid.yellow().bold(), e);
                report.complete = false;
                continue;
            }
        };

        report.trainers += 1;
        report.pokemons += pokemons.len();
        rows.extend(pokemons.iter().filter_map(|p| to_row(&server.id, &player_id, p, fields)));
    }

    rows
}

/// Record of a Pokemon or of the stats of a player, with only the fields that exist in the collection.
fn to_row(server_id: &str, player_id: &str, model: &impl Serialize, fields: &HashSet<String>) -> Option<Value> {
    let Ok(Value::Object(mut row)) = serde_json::to_value(model) else {
        return None;
    };
    row.insert("server".into(), server_id.into());
    row.insert("player".into(), player_id.into());
    row.retain(|key, _| fields.contains(key));
    Some(Value::Object(row))
}

/// Compares the wanted records with the existing ones, matched on `(player, pokemon_uuid)`.
fn plan_sync(rows: &[Value], existing: &[Value]) -> SyncPlan {
    let mut plan = SyncPlan::default();

    let mut known: HashMap<(&str, &str), &Value> = HashMap::new();
    for record in existing {
        // Two records for the same Pokemon (no unique index): only one is kept
        if known.contains_key(&key(record)) {
            plan.delete.push(text(record, "id").to_string());
        } else {
            known.insert(key(record), record);
        }
    }

    for row in rows {
        let Some(record) = known.remove(&key(row)) else {
            plan.create.push(row.clone());
            continue;
        };

        let changes = changed_fields(row, record);
        if !changes.is_empty() {
            plan.update.push((text(record, "id").to_string(), Value::Object(changes)));
        }
    }

    // What is left was released or traded
    plan.delete.extend(known.values().map(|record| text(record, "id").to_string()));
    plan
}

/// Fields of `row` that differ in the existing record.
fn changed_fields(row: &Value, record: &Value) -> Map<String, Value> {
    row.as_object()
        .into_iter()
        .flatten()
        .filter(|(field, value)| record.get(field.as_str()) != Some(*value))
        .map(|(field, value)| (field.clone(), value.clone()))
        .collect()
}

fn key(record: &Value) -> (&str, &str) {
    (text(record, "player"), text(record, "pokemon_uuid"))
}

fn text<'a>(record: &'a Value, field: &str) -> &'a str {
    record.get(field).and_then(|v| v.as_str()).unwrap_or_default()
}

fn apply(db: &Database, plan: &SyncPlan, report: &mut SyncReport) {
    for row in &plan.create {
        match db.create_cobblemon_pokemon(row) {
            Ok(()) => report.created += 1,
            Err(e) => {
                warn!("Failed to add pokemon {} ({}): {}", text(row, "species"), text(row, "pokemon_uuid"), e);
                report.failed += 1;
            }
        }
    }

    for (id, changes) in &plan.update {
        debug!("Updating pokemon {}: {}", id, changes);
        match db.update_cobblemon_pokemon(id, changes) {
            Ok(()) => report.updated += 1,
            Err(e) => {
                warn!("Failed to update pokemon {}: {}", id, e);
                report.failed += 1;
            }
        }
    }

    for id in &plan.delete {
        match db.delete_cobblemon_pokemon(id) {
            Ok(()) => report.deleted += 1,
            Err(e) => {
                warn!("Failed to delete pokemon {}: {}", id, e);
                report.failed += 1;
            }
        }
    }
}

fn send_report(server: &Server, result: &anyhow::Result<SyncReport>, stats_result: &anyhow::Result<StatsReport>) {
    let (mut supertext, mut success) = match result {
        Ok(r) => {
            let mut supertext = format!(
                "{} Pokémon pour {} dresseurs.\n{} ajoutés, {} modifiés, {} supprimés.",
                r.pokemons, r.trainers, r.created, r.updated, r.deleted
            );
            if r.failed > 0 {
                supertext.push_str(&format!("\n{} erreurs d'enregistrement.", r.failed));
            }
            if r.duplicates > 0 {
                supertext.push_str(&format!("\n{} ignorés (UUID en double chez un joueur).", r.duplicates));
            }
            if !r.complete {
                supertext.push_str("\nDonnées incomplètes : aucune suppression effectuée.");
            }
            (supertext, r.failed == 0 && r.complete)
        }
        Err(e) => (format!("Échec : {e}"), false),
    };

    match stats_result {
        Ok(r) => {
            supertext.push_str(&format!("\nStats de {} dresseurs : {} ajoutées, {} modifiées.", r.trainers, r.created, r.updated));
            if r.failed > 0 || r.unreadable > 0 {
                supertext.push_str(&format!("\nStats : {} erreurs, {} fichiers illisibles.", r.failed, r.unreadable));
                success = false;
            }
        }
        Err(e) => {
            supertext.push_str(&format!("\nÉchec des stats : {e}"));
            success = false;
        }
    }

    if let Err(e) = helper::webhook_discord::send_discord_embed(
        "otternel",
        "",
        &format!("Cobblemon fetch for {}", server.name),
        "",
        &supertext,
        Some(if success { "126020" } else { "601010" }.to_string()),
        server.image.as_deref().unwrap_or(""),
        "",
        "",
        &server.name,
        Some(chrono::Utc::now().to_rfc3339()),
    ) {
        error!("{e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn all_fields() -> HashSet<String> {
        let Ok(Value::Object(all)) = serde_json::to_value(CobblemonPokemon::default()) else { unreachable!() };
        all.keys().cloned().chain(["server".into(), "player".into()]).collect()
    }

    fn row(player: &str, uuid: &str, level: i64) -> Value {
        let pokemon = CobblemonPokemon { pokemon_uuid: uuid.into(), level, ..Default::default() };
        to_row("s1", player, &pokemon, &all_fields()).unwrap()
    }

    fn record(id: &str, player: &str, uuid: &str, level: i64) -> Value {
        let mut record = row(player, uuid, level);
        record["id"] = json!(id);
        record["updated"] = json!("2026-01-01 00:00:00.000Z");
        record
    }

    #[test]
    fn only_writes_what_changed() {
        let plan = plan_sync(
            &[row("p1", "same", 5), row("p1", "levelled", 6), row("p1", "new", 1)],
            &[record("r1", "p1", "same", 5), record("r2", "p1", "levelled", 5), record("r3", "p1", "released", 5)],
        );

        assert_eq!(plan.create, [row("p1", "new", 1)]);
        assert_eq!(plan.update, [("r2".to_string(), json!({ "level": 6 }))]);
        assert_eq!(plan.delete, ["r3"]);
    }

    #[test]
    fn same_uuid_for_two_players_is_two_records() {
        let rows = [row("p1", "copy", 5), row("p2", "copy", 5)];
        assert_eq!(plan_sync(&rows, &[]).create.len(), 2);

        let existing = [record("r1", "p1", "copy", 5), record("r2", "p2", "copy", 5)];
        assert_eq!(plan_sync(&rows, &existing), SyncPlan::default());
    }

    #[test]
    fn traded_pokemon_moves_to_its_new_owner() {
        let plan = plan_sync(&[row("p2", "traded", 5)], &[record("r1", "p1", "traded", 5)]);
        assert_eq!(plan.create, [row("p2", "traded", 5)]);
        assert_eq!(plan.delete, ["r1"]);
    }

    #[test]
    fn removes_duplicated_records() {
        let existing = [record("r1", "p1", "a", 5), record("r2", "p1", "a", 5)];
        let plan = plan_sync(&[row("p1", "a", 5)], &existing);
        assert_eq!(plan, SyncPlan { delete: vec!["r2".into()], ..Default::default() });
    }

    #[test]
    fn unknown_stats_are_not_overwritten() {
        let fields = HashSet::from(["server", "player", "captures", "pokedex_seen", "counters"].map(String::from));
        let mut stats = all_stats();
        stats.counters = None;
        stats.trainer.as_mut().unwrap().captures = 12;

        let row = to_row("s1", "p1", &stats, &fields).unwrap();
        let record = json!({
            "id": "r1", "server": "s1", "player": "p1", "captures": 10, "pokedex_seen": 0, "counters": { "released": 7 }
        });
        assert_eq!(Value::Object(changed_fields(&row, &record)), json!({ "captures": 12 }));
    }

    #[test]
    fn checks_the_collection() {
        let mut fields = all_fields();
        let check = |fields: &HashSet<String>| {
            check_fields("cobblemon_pokemon", POKEMON_REQUIRED_FIELDS, &CobblemonPokemon::default(), fields)
        };
        assert!(check(&fields).is_ok());

        // Optional field: accepted, and never sent
        fields.remove("minted_nature");
        assert!(check(&fields).is_ok());
        let row = to_row("s1", "p1", &CobblemonPokemon::default(), &fields).unwrap();
        assert!(row.get("minted_nature").is_none() && row["location"] == "party");

        fields.remove("pokemon_uuid");
        assert!(check(&fields).unwrap_err().to_string().contains("pokemon_uuid"));
    }
}
