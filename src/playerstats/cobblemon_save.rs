//! Reads the Pokemon saved by Cobblemon (1.5 to 1.8) in a world folder. No database access here.
//!
//! ```text
//! pokemon/playerpartystore/<xx>/<uuid>.dat   Slot0..Slot5
//! pokemon/pcstore/<xx>/<uuid>.dat            Box0..BoxN -> Slot0..Slot29
//! ```
//! `<xx>` is the first two characters of the player's UUID. The files are gzipped NBT.

use crate::db::models::{CobblemonPokemon, PokemonLocation};
use anyhow::{Context, bail};
use fastnbt::Value as NbtValue;
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

type Compound = HashMap<String, NbtValue>;

/// Pokemon of every player of a world.
#[derive(Debug, Default)]
pub struct CobblemonWorld {
    /// Player UUID -> party, then PC. Players without any Pokemon are not listed.
    pub players: BTreeMap<String, Vec<CobblemonPokemon>>,
    /// Number of store files (party + PC) found.
    pub files: usize,
    /// Pokemon left out because their owner already has one with the same UUID.
    pub duplicates: Vec<String>,
    /// What could not be read. When not empty, a Pokemon missing from `players` may still exist.
    pub warnings: Vec<String>,
}

/// Reads the party and the PC of every player.
///
/// # Parameters
/// - `pokemon_dir`: the `pokemon` folder of the world
///
/// # Errors
/// If one of the two store folders cannot be listed: nothing can then be said about the world.
pub fn read_world(pokemon_dir: &Path) -> anyhow::Result<CobblemonWorld> {
    let mut world = CobblemonWorld::default();

    // Party first: `add_pokemon` keeps the first occurrence
    for (store, location) in [("playerpartystore", PokemonLocation::Party), ("pcstore", PokemonLocation::Pc)] {
        for (player_uuid, path) in list_player_files(&pokemon_dir.join(store), "dat")? {
            world.files += 1;

            let mut warnings = Vec::new();
            match read_nbt(&path) {
                Ok(root) => {
                    let pokemons = match location {
                        PokemonLocation::Party => parse_slots(&root, location, 0, "", &mut warnings),
                        PokemonLocation::Pc => parse_pc(&root, &mut warnings),
                    };
                    world.add_pokemon(&player_uuid, pokemons);
                }
                Err(e) => warnings.push(format!("{e:#}")),
            }
            world.warnings.extend(warnings.into_iter().map(|w| format!("{}: {}", path.display(), w)));
        }
    }

    Ok(world)
}

impl CobblemonWorld {
    /// Adds the Pokemon of a player, without those already known: a Pokemon moved between the reads
    /// of the two files, or copied with commands, has the same UUID twice.
    fn add_pokemon(&mut self, player_uuid: &str, pokemons: Vec<CobblemonPokemon>) {
        if pokemons.is_empty() {
            return;
        }
        let known = self.players.entry(player_uuid.to_string()).or_default();
        let mut seen: HashSet<String> = known.iter().map(|p| p.pokemon_uuid.clone()).collect();

        for p in pokemons {
            if seen.insert(p.pokemon_uuid.clone()) {
                known.push(p);
            } else {
                self.duplicates.push(format!(
                    "{} level {} (box {} slot {}) of player {}, UUID {}",
                    p.species, p.level, p.r#box, p.slot, player_uuid, p.pokemon_uuid
                ));
            }
        }
    }
}

/// Lists `<xx>/<uuid>.<extension>`, ignoring everything else (`.dat.old`, manual backups like
/// `d4_back/`).
pub(super) fn list_player_files(store_dir: &Path, extension: &str) -> anyhow::Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();

    for folder in std::fs::read_dir(store_dir).with_context(|| format!("cannot list {}", store_dir.display()))? {
        let folder = folder?.path();
        let prefix = folder.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if prefix.len() != 2 || !prefix.chars().all(|c| c.is_ascii_hexdigit()) || !folder.is_dir() {
            continue;
        }

        for file in std::fs::read_dir(&folder).with_context(|| format!("cannot list {}", folder.display()))? {
            let path = file?.path();
            if path.extension().and_then(|e| e.to_str()) != Some(extension) {
                continue;
            }
            if let Some(uuid) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| Uuid::parse_str(s).ok()) {
                files.push((uuid.to_string(), path));
            }
        }
    }

    files.sort();
    Ok(files)
}

pub(super) fn read_nbt(path: &Path) -> anyhow::Result<Compound> {
    let bytes = std::fs::read(path)?;

    let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decompressed = Vec::new();
        GzDecoder::new(bytes.as_slice()).read_to_end(&mut decompressed).context("invalid gzip")?;
        decompressed
    } else {
        bytes
    };

    match fastnbt::from_bytes(&bytes).context("invalid NBT")? {
        NbtValue::Compound(root) => Ok(root),
        _ => bail!("unexpected NBT root type"),
    }
}

fn parse_pc(root: &Compound, warnings: &mut Vec<String>) -> Vec<CobblemonPokemon> {
    indexed(root, "Box")
        .into_iter()
        .flat_map(|(index, pc_box)| {
            let name = string(pc_box, "BoxName");
            parse_slots(pc_box, PokemonLocation::Pc, index + 1, &name, warnings)
        })
        .collect()
}

/// Parses the `SlotN` of a party or of a PC box. Empty slots are simply absent from the save, so
/// the numbers can have gaps.
fn parse_slots(
    store: &Compound,
    location: PokemonLocation,
    box_number: u32,
    box_name: &str,
    warnings: &mut Vec<String>,
) -> Vec<CobblemonPokemon> {
    let mut pokemons = Vec::new();

    for (index, nbt) in indexed(store, "Slot") {
        if nbt.is_empty() {
            continue;
        }
        match parse_pokemon(nbt) {
            Some(pokemon) => pokemons.push(CobblemonPokemon {
                location,
                r#box: box_number,
                box_name: box_name.to_string(),
                slot: index + 1,
                ..pokemon
            }),
            None => warnings.push(format!("no UUID or species in box {} slot {}", box_number, index + 1)),
        }
    }

    pokemons
}

/// Compounds of the `{prefix}{number}` keys, sorted by number.
fn indexed<'a>(nbt: &'a Compound, prefix: &str) -> Vec<(u32, &'a Compound)> {
    let mut found: Vec<_> = nbt
        .iter()
        .filter_map(|(key, value)| {
            let index = key.strip_prefix(prefix)?.parse().ok()?;
            match value {
                NbtValue::Compound(compound) => Some((index, compound)),
                _ => None,
            }
        })
        .collect();
    found.sort_by_key(|(index, _)| *index);
    found
}

/// Parses a Pokemon, without its position. `None` if it cannot be identified.
fn parse_pokemon(nbt: &Compound) -> Option<CobblemonPokemon> {
    let species = string(nbt, "Species");
    if species.is_empty() {
        return None;
    }

    Some(CobblemonPokemon {
        pokemon_uuid: uuid(nbt.get("UUID")?)?,
        species,
        form: string(nbt, "FormId"),
        gender: string(nbt, "Gender"),
        nickname: nbt.get("Nickname").map(nbt_text).unwrap_or_default(),
        level: int(nbt, "Level"),
        experience: int(nbt, "Experience"),
        friendship: int(nbt, "Friendship"),
        nature: string(nbt, "Nature"),
        minted_nature: string(nbt, "MintedNature"),
        ability: compound(nbt, "Ability").map(|a| string(a, "AbilityName")).unwrap_or_default(),
        ball: string(nbt, "CaughtBall"),
        tera_type: string(nbt, "TeraType"),
        held_item: compound(nbt, "HeldItem").map(|i| string(i, "id")).unwrap_or_default(),
        original_trainer: string(nbt, "PokemonOriginalTrainer"),
        is_shiny: int(nbt, "Shiny") != 0,
        // Only saved when true
        is_alpha: int(nbt, "Alpha") != 0,
        ivs: ivs(compound(nbt, "IVs")),
        evs: stats(compound(nbt, "EVs")),
        moves: moves(nbt),
        marks: json!(list(nbt, "Marks").iter().filter_map(as_str).collect::<Vec<_>>()),
        active_mark: string(nbt, "ActiveMark"),
        ..Default::default()
    })
}

/// `{ base, hyper_trained }`. Before Cobblemon 1.7 the stats were directly in `IVs`; a Pokemon keeps
/// that format until its owner logs in again.
fn ivs(nbt: Option<&Compound>) -> Value {
    let base = nbt.and_then(|n| compound(n, "Base")).or(nbt);
    let hyper_trained = nbt.and_then(|n| compound(n, "HyperTrained"));
    json!({ "base": stats(base), "hyper_trained": stats(hyper_trained) })
}

/// `{ "cobblemon:hp": 31 }` -> `{ "hp": 31 }`
fn stats(nbt: Option<&Compound>) -> Value {
    let stats: serde_json::Map<String, Value> = nbt
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let name = key.strip_prefix("cobblemon:").unwrap_or(key);
            as_int(value).map(|v| (name.to_string(), json!(v)))
        })
        .collect();
    Value::Object(stats)
}

/// Known moves, in order. The remaining PP are left out: they change at every battle.
fn moves(nbt: &Compound) -> Value {
    list(nbt, "MoveSet")
        .iter()
        .filter_map(|m| match m {
            NbtValue::Compound(m) => Some(json!({
                "name": string(m, "MoveName"),
                "raised_pp_stages": int(m, "RaisedPPStages"),
            })),
            _ => None,
        })
        .collect()
}

/// Plain text of a Minecraft text component saved as NBT: a string, or a compound such as
/// `{ translate: "Loulou" }` for a nickname given with a command. Cobblemon 1.5 saved a JSON string.
fn nbt_text(value: &NbtValue) -> String {
    match value {
        NbtValue::String(s) if s.starts_with(['{', '[', '"']) => match serde_json::from_str(s) {
            Ok(component) => json_text(&component),
            Err(_) => s.clone(),
        },
        NbtValue::String(s) => s.clone(),
        NbtValue::List(parts) => parts.iter().map(nbt_text).collect(),
        NbtValue::Compound(c) => ["text", "translate", ""]
            .iter()
            .find_map(|key| c.get(*key))
            .into_iter()
            .chain(c.get("extra"))
            .map(nbt_text)
            .collect(),
        _ => String::new(),
    }
}

fn json_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().map(json_text).collect(),
        Value::Object(o) => ["text", "translate"]
            .iter()
            .find_map(|key| o.get(*key))
            .into_iter()
            .chain(o.get("extra"))
            .map(json_text)
            .collect(),
        _ => String::new(),
    }
}

/// UUID from a string or from the four big-endian ints used by Minecraft.
fn uuid(value: &NbtValue) -> Option<String> {
    match value {
        NbtValue::String(s) => Uuid::parse_str(s).ok(),
        NbtValue::IntArray(ints) if ints.len() == 4 => {
            Some(Uuid::from_u128(ints.iter().fold(0, |acc, i| (acc << 32) | u128::from(*i as u32))))
        }
        _ => None,
    }
    .map(|uuid| uuid.to_string())
}

pub(super) fn as_str(value: &NbtValue) -> Option<&str> {
    match value {
        NbtValue::String(s) => Some(s),
        _ => None,
    }
}

/// Any integer type: Cobblemon 1.5 saved shorts where the next versions save ints.
fn as_int(value: &NbtValue) -> Option<i64> {
    match value {
        NbtValue::Byte(v) => Some((*v).into()),
        NbtValue::Short(v) => Some((*v).into()),
        NbtValue::Int(v) => Some((*v).into()),
        NbtValue::Long(v) => Some(*v),
        _ => None,
    }
}

/// Text of a key, empty if absent (PocketBase has no null text either).
fn string(nbt: &Compound, key: &str) -> String {
    nbt.get(key).and_then(as_str).unwrap_or_default().to_string()
}

/// Integer of a key, 0 if absent (PocketBase has no null number either).
pub(super) fn int(nbt: &Compound, key: &str) -> i64 {
    nbt.get(key).and_then(as_int).unwrap_or_default()
}

pub(super) fn compound<'a>(nbt: &'a Compound, key: &str) -> Option<&'a Compound> {
    match nbt.get(key) {
        Some(NbtValue::Compound(c)) => Some(c),
        _ => None,
    }
}

/// Entries of a compound that are compounds themselves.
pub(super) fn child_compounds(nbt: &Compound) -> impl Iterator<Item = (&str, &Compound)> {
    nbt.iter().filter_map(|(key, value)| match value {
        NbtValue::Compound(c) => Some((key.as_str(), c)),
        _ => None,
    })
}

fn list<'a>(nbt: &'a Compound, key: &str) -> &'a [NbtValue] {
    match nbt.get(key) {
        Some(NbtValue::List(l)) => l,
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    const PLAYER: &str = "ab000000-0000-4000-8000-000000000001";

    /// Temporary `pokemon` folder, deleted at the end of the test.
    struct TestWorld(PathBuf);

    impl TestWorld {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("otternel-test-{}", Uuid::new_v4()));
            std::fs::create_dir_all(dir.join("playerpartystore")).unwrap();
            std::fs::create_dir_all(dir.join("pcstore")).unwrap();
            Self(dir)
        }

        fn write(&self, path: &str, bytes: &[u8]) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }

        fn write_nbt(&self, path: &str, nbt: &NbtValue) {
            let mut gz = GzEncoder::new(Vec::new(), Compression::default());
            gz.write_all(&fastnbt::to_bytes(nbt).unwrap()).unwrap();
            self.write(path, &gz.finish().unwrap());
        }
    }

    impl Drop for TestWorld {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn pokemon(id: i32, species: &str) -> NbtValue {
        nbt!({ "UUID": [I; 0, 0, 0, id], "Species": species, "Level": 5 })
    }

    fn parse(value: NbtValue) -> CobblemonPokemon {
        match value {
            NbtValue::Compound(c) => parse_pokemon(&c).unwrap(),
            _ => panic!("not a compound"),
        }
    }

    #[test]
    fn parses_a_1_8_pokemon() {
        let p = parse(nbt!({
            "UUID": [I; -1190394492, 95505839, -1548234475, -1895995088],
            "Species": "cobblemon:eevee", "FormId": "normal", "Gender": "FEMALE",
            "Level": 40, "Experience": 64000, "Friendship": 51, "Shiny": 1i8, "Alpha": 1i8,
            "Nature": "cobblemon:timid", "Ability": { "AbilityName": "runaway", "AbilityIndex": 0 },
            "CaughtBall": "cobblemon:poke_ball", "TeraType": "cobblemon:normal",
            "HeldItem": { "id": "cobblemon:leftovers", "count": 1 },
            "PokemonOriginalTrainer": PLAYER,
            "IVs": { "Base": { "cobblemon:hp": 31, "cobblemon:defence": 4 }, "HyperTrained": { "cobblemon:defence": 31 } },
            "EVs": { "cobblemon:speed": 3 },
            "MoveSet": [{ "MoveName": "tackle", "MovePP": 34, "RaisedPPStages": 0 }],
            "Marks": ["cobblemon:mark_alpha", "cobblemon:mark_curry"], "ActiveMark": "cobblemon:mark_alpha"
        }));

        assert_eq!(p.pokemon_uuid, "b90c0584-05b1-4daf-a3b7-d1158efd6930");
        assert_eq!((p.species.as_str(), p.form.as_str(), p.gender.as_str()), ("cobblemon:eevee", "normal", "FEMALE"));
        assert_eq!((p.level, p.experience, p.friendship), (40, 64000, 51));
        assert!(p.is_shiny && p.is_alpha);
        assert_eq!((p.ability.as_str(), p.held_item.as_str()), ("runaway", "cobblemon:leftovers"));
        assert_eq!(p.original_trainer, PLAYER);
        assert_eq!(p.ivs, json!({ "base": { "hp": 31, "defence": 4 }, "hyper_trained": { "defence": 31 } }));
        assert_eq!(p.evs, json!({ "speed": 3 }));
        assert_eq!(p.moves, json!([{ "name": "tackle", "raised_pp_stages": 0 }]));
        assert_eq!(p.marks, json!(["cobblemon:mark_alpha", "cobblemon:mark_curry"]));
        assert_eq!(p.active_mark, "cobblemon:mark_alpha");
    }

    #[test]
    fn parses_older_formats() {
        // 1.6: IVs without `Base`. 1.5: level saved as a short, nickname as JSON
        let p = parse(nbt!({
            "UUID": [I; 0, 0, 0, 1], "Species": "cobblemon:eevee", "Level": 12i16,
            "Nickname": "{\"text\":\"Lou\",\"extra\":[{\"text\":\"lou\"}]}",
            "IVs": { "cobblemon:hp": 10 }
        }));

        assert_eq!(p.level, 12);
        assert_eq!(p.nickname, "Loulou");
        assert_eq!(p.ivs, json!({ "base": { "hp": 10 }, "hyper_trained": {} }));
        assert!(!p.is_shiny && !p.is_alpha);
        assert_eq!((p.moves, p.marks), (json!([]), json!([])));
    }

    #[test]
    fn reads_every_nickname_format() {
        assert_eq!(nbt_text(&nbt!("Subaru")), "Subaru");
        assert_eq!(nbt_text(&nbt!({ "translate": "Loulou" })), "Loulou");
        assert_eq!(nbt_text(&nbt!({ "text": "Lou", "extra": [{ "text": "lou" }], "color": "red" })), "Loulou");
        assert_eq!(nbt_text(&nbt!("[not json")), "[not json");
    }

    #[test]
    fn keeps_pokemon_after_an_empty_slot() {
        let world = TestWorld::new();
        world.write_nbt(
            &format!("playerpartystore/ab/{PLAYER}.dat"),
            &nbt!({ "SlotCount": 6, "Slot0": pokemon(1, "a:a"), "Slot3": pokemon(2, "a:b") }),
        );
        world.write_nbt(
            &format!("pcstore/ab/{PLAYER}.dat"),
            &nbt!({
                "BoxCount": 40i16,
                "Box0": { "BoxName": "Test Loutre", "Slot0": pokemon(3, "a:c"), "Slot29": pokemon(4, "a:d") },
                "Box1": {},
                "Box10": { "Slot1": pokemon(5, "a:e") },
                "BackupStore": { "Slot0": pokemon(6, "a:f") }
            }),
        );

        let read = read_world(&world.0).unwrap();
        let positions: Vec<_> = read.players[PLAYER]
            .iter()
            .map(|p| (p.species.as_str(), p.location, p.r#box, p.box_name.as_str(), p.slot))
            .collect();
        assert_eq!(positions, [
            ("a:a", PokemonLocation::Party, 0, "", 1),
            ("a:b", PokemonLocation::Party, 0, "", 4),
            ("a:c", PokemonLocation::Pc, 1, "Test Loutre", 1),
            ("a:d", PokemonLocation::Pc, 1, "Test Loutre", 30),
            ("a:e", PokemonLocation::Pc, 11, "", 2),
        ]);
        assert_eq!((read.files, read.warnings.len()), (2, 0));
    }

    #[test]
    fn ignores_backups_and_duplicates() {
        let world = TestWorld::new();
        let party = nbt!({ "Slot0": pokemon(1, "a:a") });
        world.write_nbt(&format!("playerpartystore/ab/{PLAYER}.dat"), &party);
        world.write_nbt(&format!("playerpartystore/ab/{PLAYER}.dat.old"), &party);
        world.write_nbt(&format!("playerpartystore/ab_back/{PLAYER}.dat"), &party);
        world.write_nbt(&format!("pcstore/ab/{PLAYER}.dat"), &nbt!({ "Box0": { "Slot0": pokemon(1, "a:a") } }));

        let read = read_world(&world.0).unwrap();
        assert_eq!(read.files, 2);
        assert_eq!(read.players[PLAYER].len(), 1);
        assert_eq!(read.players[PLAYER][0].location, PokemonLocation::Party);
        assert_eq!((read.duplicates.len(), read.warnings.len()), (1, 0));
    }

    #[test]
    fn reports_what_cannot_be_read() {
        let world = TestWorld::new();
        world.write(&format!("playerpartystore/ab/{PLAYER}.dat"), &[0x1f, 0x8b, 0, 1, 2]);
        world.write_nbt(
            &format!("pcstore/ab/{PLAYER}.dat"),
            &nbt!({ "Box0": { "Slot0": { "Level": 5 }, "Slot1": pokemon(1, "a:a") } }),
        );

        let read = read_world(&world.0).unwrap();
        assert_eq!(read.warnings.len(), 2, "{:?}", read.warnings);
        assert_eq!(read.players[PLAYER].len(), 1);

        std::fs::remove_dir_all(world.0.join("pcstore")).unwrap();
        assert!(read_world(&world.0).is_err());
    }
}
