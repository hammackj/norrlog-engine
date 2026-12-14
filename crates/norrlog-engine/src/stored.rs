//! What a reading produces for keeping: plain rows, with no database behind
//! them. The daemon writes these to its SQLite history; anything else may
//! keep them however it likes.

use serde::{Deserialize, Serialize};

/// One completed fight, kept for per-raid averages.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredEncounter {
    pub start: i64,
    pub end: i64,
    pub title: String,
    pub zone: String,
    pub duration: i64,
    pub your_damage: u64,
    pub your_dps: f64,
    pub total_damage: u64,
    pub kills: u32,
    pub deaths: u32,
    pub build: String,
    /// Instance tier from the zone name, so history can be filtered by it
    /// without re-deriving it from the zone on every query.
    #[serde(default)]
    pub difficulty: u8,
}
