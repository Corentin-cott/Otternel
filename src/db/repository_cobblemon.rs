use std::collections::HashSet;

use serde_json::Value;

use super::repository_default::{Database, DbError};

const COLLECTION: &str = "cobblemon_pokemon";
const STATS_COLLECTION: &str = "cobblemon_stats";

impl Database {
    /// Column names of the `cobblemon_pokemon` collection.
    pub fn get_cobblemon_pokemon_fields(&self) -> Result<HashSet<String>, DbError> {
        self.get_collection_fields(COLLECTION)
    }

    /// Every Pokemon recorded for a server.
    pub fn get_cobblemon_pokemon(&self, server_id: &str) -> Result<Vec<Value>, DbError> {
        self.list_all_records(COLLECTION, &format!("server='{}'", server_id))
    }

    pub fn create_cobblemon_pokemon(&self, body: &Value) -> Result<(), DbError> {
        self.create_record(COLLECTION, body).map(|_| ())
    }

    pub fn update_cobblemon_pokemon(&self, id: &str, body: &Value) -> Result<(), DbError> {
        self.update_record(COLLECTION, id, body).map(|_| ())
    }

    pub fn delete_cobblemon_pokemon(&self, id: &str) -> Result<(), DbError> {
        self.delete_record(COLLECTION, id)
    }

    /// Column names of the `cobblemon_stats` collection.
    pub fn get_cobblemon_stats_fields(&self) -> Result<HashSet<String>, DbError> {
        self.get_collection_fields(STATS_COLLECTION)
    }

    /// Stats of every player recorded for a server.
    pub fn get_cobblemon_stats(&self, server_id: &str) -> Result<Vec<Value>, DbError> {
        self.list_all_records(STATS_COLLECTION, &format!("server='{}'", server_id))
    }

    pub fn create_cobblemon_stats(&self, body: &Value) -> Result<(), DbError> {
        self.create_record(STATS_COLLECTION, body).map(|_| ())
    }

    pub fn update_cobblemon_stats(&self, id: &str, body: &Value) -> Result<(), DbError> {
        self.update_record(STATS_COLLECTION, id, body).map(|_| ())
    }
}
