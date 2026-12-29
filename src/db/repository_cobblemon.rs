use std::collections::HashSet;

use serde_json::Value;

use super::repository_default::{Database, DbError};

const COLLECTION: &str = "cobblemon_pokemon";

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
}
