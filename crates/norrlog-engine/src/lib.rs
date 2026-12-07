//! The engine behind Norrlog: feed it an EverQuest log a line at a time and
//! ask it what happened.
//!
//! [`norrlog_core`] turns a line into an [`Event`](norrlog_core::Event) and
//! keeps the separate trackers (fights, experience, tasks, lockouts and so
//! on). This crate wires them together into one [`Engine`], the same one the
//! Norrlog daemon runs, so that anything else reading the same logs gets the
//! same answers.
//!
//! ```no_run
//! use norrlog_core::{Game, Parser, SpellDb};
//! use norrlog_engine::Engine;
//! use std::path::Path;
//!
//! # fn main() -> std::io::Result<()> {
//! let path = "eqlog_Tharn_bertox.txt";
//! let player = Parser::player_from_filename(path).unwrap();
//! // Which game the log is from decides the rules: level cap, classes,
//! // what experience and buffs mean. The log's folder usually says.
//! let game = Game::from_path(Path::new(path));
//! let mut engine = Engine::with_game(player, SpellDb::empty(), game);
//! engine.push_reader(std::io::BufReader::new(std::fs::File::open(path)?))?;
//! for fight in engine.encounters().iter().chain(engine.current_encounter()) {
//!     let s = engine.summarise(fight, false);
//!     println!("{}: {} damage, {:.0} dps", s.title, s.your_damage, s.your_dps);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! The game decides the level cap, the classes and how one is told, what an
//! experience line is worth, what the class panels track and which features
//! exist (missions, quest lines, Plane of Sky); damage, healing and fights do
//! not depend on it. [`Engine::new`] is [`Game::Unknown`](norrlog_core::Game),
//! read with Legends' rules, so pick the game when you know it.
//!
//! Without the game's `spells_us.txt` ([`SpellDb::load`](norrlog_core::SpellDb::load))
//! damage and fights still come out; spell names, buff durations and the
//! class guesses that rest on them do not. `examples/fights.rs` is the same
//! program, runnable.

mod engine;
pub mod record;
mod settings;
pub mod stored;

pub use engine::*;

/// A fingerprint of the code that decides what reading a log leaves in an
/// [`Engine`]: this crate, `norrlog-core` and `norrlog-api`, each one's
/// sources, assets and manifest, and in a checkout the workspace manifest
/// their dependency versions come from. Anything saved from an engine (a
/// snapshot, a cache) is only safe to reuse by a build with the same value.
///
/// It is the engine's half of a compatibility key, not all of it. What a
/// program that saves an engine must add to its own key:
///
/// - **The resolved dependencies.** Only the program building a binary
///   knows the versions Cargo picked (serde, regex and the rest decide what
///   is read and written too), so hash its `Cargo.lock`.
/// - **The spell files**, or anything else passed in to read with: the
///   same line resolves to another spell under another `spells_us.txt`.
///   Their size and modification time are enough.
///
/// The player's settings (marks, classes, task and Sky definitions) need
/// not be in the key: [`Engine::adopt`] keeps the ones loaded now over the
/// checkpoint's, the same as an edit made while running.
pub const FINGERPRINT: u64 = {
    let own = match u64::from_str_radix(env!("NORRLOG_SOURCE_HASH"), 16) {
        Ok(h) => h,
        Err(_) => panic!("build.rs writes NORRLOG_SOURCE_HASH as hex"),
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let parts = [own, norrlog_core::SOURCE_HASH, norrlog_api::SOURCE_HASH];
    let mut i = 0;
    while i < parts.len() {
        h ^= parts[i];
        h = h.wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    h
};
