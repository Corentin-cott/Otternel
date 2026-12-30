//! Reads the stats of the Cobblemon players of a world. No database access here.
//!
//! ```text
//! cobblemonplayerdata/<xx>/<uuid>.json   captures, victories, trades...
//! pokedex/<xx>/<uuid>.nbt                seen and caught species (NBT, not gzipped)
//! stats/<uuid>.json                      Minecraft stats, with `cobblemon:*` counters since 1.7
//! ```

use crate::db::models::{CobblemonPokedex, CobblemonTrainerData, CobblemonTrainerStats};
use crate::playerstats::cobblemon_save::{as_str, compound, child_compounds, int, list_player_files, read_nbt};
use anyhow::Context;
use fastnbt::Value as NbtValue;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Stats of every player of a world.
#[derive(Debug, Default)]
pub struct CobblemonTrainers {
    /// Player UUID -> stats
    pub players: BTreeMap<String, CobblemonTrainerStats>,
    /// What could not be read: the matching stats are `None`
    pub warnings: Vec<String>,
}

/// Reads the stats of every player known by Cobblemon. A source that is missing or unreadable is
/// `None` for the player, and does not prevent from reading the others.
///
/// # Parameters
/// - `cobblemon_dir`: folder containing `cobblemonplayerdata` and `pokedex`
/// - `stats_dir`: `stats` folder of the world
pub fn read_trainers(cobblemon_dir: &Path, stats_dir: &Path) -> CobblemonTrainers {
    let mut trainers = CobblemonTrainers::default();

    match list_player_files(&cobblemon_dir.join("cobblemonplayerdata"), "json") {
        Ok(files) => {
            for (uuid, path) in files {
                let stats = trainers.players.entry(uuid).or_default();
                match read_json(&path).and_then(|json| parse_trainer_data(&json)) {
                    Ok(data) => stats.trainer = Some(data),
                    Err(e) => trainers.warnings.push(format!("{}: {:#}", path.display(), e)),
                }
            }
        }
        Err(e) => trainers.warnings.push(format!("{e:#}")),
    }

    match list_player_files(&cobblemon_dir.join("pokedex"), "nbt") {
        Ok(files) => {
            for (uuid, path) in files {
                let stats = trainers.players.entry(uuid).or_default();
                match read_nbt(&path) {
                    Ok(nbt) => stats.pokedex = Some(parse_pokedex(&nbt)),
                    Err(e) => trainers.warnings.push(format!("{}: {:#}", path.display(), e)),
                }
            }
        }
        Err(e) => trainers.warnings.push(format!("{e:#}")),
    }

    for (uuid, stats) in &mut trainers.players {
        let path = stats_dir.join(format!("{uuid}.json"));
        if !path.exists() {
            continue; // Folder not mounted, or player without stats
        }
        match read_json(&path) {
            Ok(json) => stats.counters = Some(parse_counters(&json)),
            Err(e) => trainers.warnings.push(format!("{}: {:#}", path.display(), e)),
        }
    }

    trainers
}

fn read_json(path: &Path) -> anyhow::Result<Value> {
    serde_json::from_slice(&std::fs::read(path)?).context("invalid JSON")
}

fn parse_trainer_data(json: &Value) -> anyhow::Result<CobblemonTrainerData> {
    let data = json.get("advancementData").and_then(|v| v.as_object()).context("no advancementData")?;
    let count = |key: &str| data.get(key).and_then(|v| v.as_i64()).unwrap_or_default();
    let counts = |key: &str| data.get(key).filter(|v| v.is_object()).cloned().unwrap_or_else(|| json!({}));

    Ok(CobblemonTrainerData {
        captures: count("totalCaptureCount"),
        shiny_captures: count("totalShinyCaptureCount"),
        alpha_captures: count("totalAlphaCaptureCount"),
        evolutions: count("totalEvolvedCount"),
        trades: count("totalTradedCount"),
        eggs_hatched: count("totalEggsHatched"),
        tms_learned: count("totalTMLearnedCount"),
        battles_won: count("totalBattleVictoryCount"),
        battles_won_pvp: count("totalPvPBattleVictoryCount"),
        battles_won_wild: count("totalPvWBattleVictoryCount"),
        battles_won_npc: count("totalPvNBattleVictoryCount"),
        captures_by_type: counts("totalTypeCaptureCounts"),
        defeated_by_species: counts("totalDefeatedCounts"),
    })
}

/// Seen and caught species. A species is caught as soon as one of its forms is.
fn parse_pokedex(nbt: &HashMap<String, NbtValue>) -> CobblemonPokedex {
    let mut species = Map::new();
    let mut caught_count = 0;

    for (id, record) in compound(nbt, "speciesRecords").into_iter().flat_map(child_compounds) {
        let mut forms = Map::new();
        let mut shiny_seen = false;

        for (form, form_record) in compound(record, "formRecords").into_iter().flat_map(child_compounds) {
            let Some(status) = form_record.get("knowledge").and_then(as_str).and_then(pokedex_status) else {
                continue;
            };
            forms.insert(form.to_string(), status.into());
            if let Some(NbtValue::List(states)) = form_record.get("seenShinyStates") {
                shiny_seen |= states.iter().filter_map(as_str).any(|s| s == "shiny");
            }
        }
        if forms.is_empty() {
            continue;
        }

        let caught = forms.values().any(|status| status == "caught");
        caught_count += i64::from(caught);

        let mut entry = json!({
            "status": if caught { "caught" } else { "seen" },
            "shiny_seen": shiny_seen,
            "forms": forms,
        });
        // Since Cobblemon 1.8, -1 when unknown
        let highest_level = int(record, "highestLevel");
        if highest_level > 0 {
            entry["highest_level"] = highest_level.into();
        }
        species.insert(id.to_string(), entry);
    }

    CobblemonPokedex {
        pokedex_seen: species.len() as i64,
        pokedex_caught: caught_count,
        pokedex: Value::Object(species),
    }
}

/// `ENCOUNTERED` and `CAUGHT` became `SEEN` and `OWNED` in Cobblemon 1.8.
fn pokedex_status(knowledge: &str) -> Option<&'static str> {
    match knowledge {
        "SEEN" | "ENCOUNTERED" => Some("seen"),
        "OWNED" | "CAUGHT" => Some("caught"),
        _ => None,
    }
}

/// `cobblemon:*` counters of the Minecraft stats: `{ "cobblemon:released": 7 }` -> `{ "released": 7 }`
fn parse_counters(json: &Value) -> Value {
    json.pointer("/stats/minecraft:custom")
        .and_then(|v| v.as_object())
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| Some((key.strip_prefix("cobblemon:")?.to_string(), value.clone())))
        .collect::<Map<_, _>>()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    fn pokedex(nbt: NbtValue) -> CobblemonPokedex {
        match nbt {
            NbtValue::Compound(c) => parse_pokedex(&c),
            _ => panic!("not a compound"),
        }
    }

    #[test]
    fn parses_trainer_data() {
        let data = parse_trainer_data(&json!({ "advancementData": {
            "totalCaptureCount": 494, "totalShinyCaptureCount": 17, "totalPvPBattleVictoryCount": 14,
            "totalTypeCaptureCounts": { "normal": 58 }, "totalDefeatedCounts": { "cobblemon:zubat": 5 }
        }}))
        .unwrap();

        assert_eq!((data.captures, data.shiny_captures, data.battles_won_pvp), (494, 17, 14));
        assert_eq!(data.alpha_captures, 0); // Absent before 1.8
        assert_eq!(data.captures_by_type, json!({ "normal": 58 }));
        assert_eq!(data.defeated_by_species, json!({ "cobblemon:zubat": 5 }));
        assert!(parse_trainer_data(&json!({})).is_err());
    }

    #[test]
    fn counts_species_and_not_forms() {
        let dex = pokedex(nbt!({ "speciesRecords": {
            // 1.7
            "cobblemon:geodude": { "formRecords": {
                "alola": { "knowledge": "ENCOUNTERED", "seenShinyStates": ["normal"] },
                "normal": { "knowledge": "CAUGHT", "seenShinyStates": ["shiny", "normal"] }
            }},
            "cobblemon:zubat": { "formRecords": { "normal": { "knowledge": "ENCOUNTERED" } } },
            // 1.8
            "cobblemon:eevee": { "highestLevel": 40, "formRecords": { "normal": { "knowledge": "OWNED" } } },
            "cobblemon:ditto": { "highestLevel": (-1), "formRecords": { "normal": { "knowledge": "SEEN" } } },
            "cobblemon:mew": { "formRecords": { "normal": { "knowledge": "UNREGISTERED" } } }
        }}));

        assert_eq!((dex.pokedex_seen, dex.pokedex_caught), (4, 2));
        assert_eq!(dex.pokedex["cobblemon:geodude"], json!({
            "status": "caught", "shiny_seen": true, "forms": { "alola": "seen", "normal": "caught" }
        }));
        assert_eq!(dex.pokedex["cobblemon:eevee"]["highest_level"], 40);
        assert!(dex.pokedex["cobblemon:ditto"].get("highest_level").is_none());
        assert!(dex.pokedex.get("cobblemon:mew").is_none());
    }

    #[test]
    fn keeps_only_cobblemon_counters() {
        let stats = json!({ "stats": { "minecraft:custom": { "cobblemon:released": 7, "minecraft:jump": 3 } } });
        assert_eq!(parse_counters(&stats), json!({ "released": 7 }));
        assert_eq!(parse_counters(&json!({})), json!({}));
    }

    #[test]
    fn an_unreadable_source_leaves_the_others() {
        let dir = std::env::temp_dir().join(format!("otternel-test-{}", uuid::Uuid::new_v4()));
        let player = "ab000000-0000-4000-8000-000000000001";
        let write = |path: String, content: &[u8]| {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        };
        write(format!("cobblemonplayerdata/ab/{player}.json"), br#"{ "advancementData": { "totalCap"#);
        write(format!("pokedex/ab/{player}.nbt"), &fastnbt::to_bytes(&nbt!({ "speciesRecords": {} })).unwrap());
        write(format!("stats/{player}.json"), br#"{ "stats": {} }"#);

        let read = read_trainers(&dir, &dir.join("stats"));
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(read.warnings.len(), 1, "{:?}", read.warnings);
        let stats = &read.players[player];
        assert!(stats.trainer.is_none() && stats.pokedex.is_some() && stats.counters.is_some());
        // Unknown stats are not sent, so the ones already saved are kept
        let row = serde_json::to_value(stats).unwrap();
        assert!(row.get("captures").is_none() && row["pokedex_seen"] == 0);
    }
}
